//! Loop do nucleo: sobe store, TLS e servidores, atende comandos da UI e eventos do servidor,
//! e publica o snapshot a cada mudanca.

use std::collections::BTreeSet;
use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::{Duration, SystemTime};

use time::OffsetDateTime;
use tokio::sync::{mpsc, watch};

use super::dashboard::{DashboardState, REFRESH_DEBOUNCE};
use super::snapshot::{
    ActivityKind, DeviceView, IpChange, PairingView, Snapshot, Status, UpdateStatus,
};
use super::{AssistantCommand, Command, UpdateCommand};
use crate::assistant::AssistantError;
use crate::assistant::destination::Destination;
use crate::assistant::provider::ChatOutcome;
use crate::assistant::service::{AssistantService, Job};
use crate::config::Config;
use crate::desktop::secret::SecretStore;
use crate::pairing::token::TokenBook;
use crate::server::ca_http::{CaState, ca_router};
use crate::server::router::full_api;
use crate::server::serve::{Servers, bind_servers_on};
use crate::server::state::{AppState, ServerEvent, rfc3339};
use crate::store::erase::{AreaSet, DeviceData};
use crate::store::{Store, StoreError};
use crate::tls::server_cert::{ServerCert, needs_reissue};
use crate::tls::{self, lan};
use crate::update::client::{Ready, Updater, auto_check_allowed};
use crate::update::install::{FailMark, apply_mark};

/// Quando a proxima consulta automatica roda depois de `SetAuto`/boot. Pura para ser testavel
/// sem relogio: desligada ou em desenvolvimento nunca agenda; ja agendada, mantem.
fn schedule_after_set(
    auto: bool,
    dev: bool,
    current: Option<tokio::time::Instant>,
    started: tokio::time::Instant,
) -> Option<tokio::time::Instant> {
    if !auto_check_allowed(auto, dev) {
        None
    } else {
        // 60 s depois do boot; se o boot ja passou disso, na hora.
        current.or(Some(started + FIRST_UPDATE_CHECK))
    }
}

/// Reagendamento depois de uma consulta terminar: 6 h, so enquanto a automatica puder rodar.
fn schedule_after_done(
    auto: bool,
    dev: bool,
    now: tokio::time::Instant,
) -> Option<tokio::time::Instant> {
    auto_check_allowed(auto, dev).then(|| now + UPDATE_EVERY)
}

/// Primeira consulta automatica depois do boot, e o intervalo entre as seguintes.
// Nos testes encurtada para 1 s: os testes de ponta a ponta observam a consulta de verdade.
const FIRST_UPDATE_CHECK: Duration = if cfg!(test) {
    Duration::from_secs(1)
} else {
    Duration::from_secs(60)
};
const UPDATE_EVERY: Duration = Duration::from_secs(6 * 60 * 60);

/// Do `spawn_blocking` da consulta de volta ao laco.
enum UpdateEvent {
    Progress(UpdateStatus),
    Done(UpdateStatus, Option<Ready>),
}

/// Vigia de IP e de expiracao: 30 s e o atraso maximo para a janela mostrar o IP novo.
const TICK: Duration = Duration::from_secs(30);

struct Hub {
    store: Arc<Store>,
    tokens: Arc<Mutex<TokenBook>>,
    primary_ip: Arc<RwLock<Option<Ipv4Addr>>>,
    events: mpsc::UnboundedReceiver<ServerEvent>,
    /// Para religar o servidor sem refazer o boot: as rotas novas precisam dos mesmos pedacos.
    events_tx: mpsc::UnboundedSender<ServerEvent>,
    now: Arc<dyn Fn() -> SystemTime + Send + Sync>,
    config: Config,
    /// `None` com o servidor parado (`Status::Off`) ou que nao voltou (`Failed`): o processo,
    /// o banco e o assistente seguem de pe.
    servers: Option<Servers>,
    tls_dir: PathBuf,
    ca: tls::ca::Ca,
    server_cert: ServerCert,
    snap: Snapshot,
    dashboard: DashboardState,
    /// Quando o dashboard deve recarregar; `None` = nada pendente. Cada push com linha aceita
    /// empurra o prazo (debounce).
    refresh_due: Option<tokio::time::Instant>,
    assistant: AssistantService,
    /// Do `spawn_blocking` do modelo de volta ao laco. O `Hub` guarda os dois lados: o laco
    /// nunca ve o canal fechar, e cada job leva um clone do remetente.
    assistant_tx: mpsc::UnboundedSender<WorkerEvent>,
    assistant_rx: mpsc::UnboundedReceiver<WorkerEvent>,
    updater: Arc<Updater>,
    update_tx: mpsc::UnboundedSender<UpdateEvent>,
    update_rx: mpsc::UnboundedReceiver<UpdateEvent>,
    started: tokio::time::Instant,
    /// "Atualizar automaticamente". Comeca desligado: sem `SetAuto(true)` o nucleo nunca
    /// consulta sozinho.
    auto_update: bool,
    /// Quando a proxima consulta automatica roda; `None` = nenhuma agendada.
    update_due: Option<tokio::time::Instant>,
    /// O instalador baixado e conferido; o caminho vai ao `Snapshot` (`update_setup`).
    update_ready: Option<Ready>,
    /// Ultimo resultado de uma consulta: a de 6 h so loga quando o resultado muda, senao um
    /// hub sem internet (ou com a mesma versao nova a espera) enche a atividade de repeticoes.
    last_update_result: Option<UpdateStatus>,
    /// Versao e motivo de uma entrega ao auxiliar que falhou nesta execucao: enquanto a mesma
    /// versao seguir pronta, o estado mostrado e `Failed`, nao `Ready`.
    install_failure: Option<(String, String)>,
    /// O primeiro de `snap.addresses` veio da rota padrao (`lan::discover_routed`).
    primary_routed: bool,
    /// A ultima conferencia do IP falhou na store: o proximo tick tenta de novo mesmo sem troca
    /// de endereco, senao o aviso so voltaria com outra troca ou reinicio.
    ip_check_pending: bool,
}

/// So guarda o instalador se a consulta terminou em `Ready`: uma consulta
/// seguinte que falha esquece o anterior, para "Instalar" nunca rodar um
/// instalador de uma verificacao ja superada.
fn ready_after(status: &UpdateStatus, ready: Option<Ready>) -> Option<Ready> {
    match status {
        UpdateStatus::Ready(_) => ready,
        _ => None,
    }
}

/// Estado mostrado depois de uma consulta: a marca do auxiliar e a falha de entrega desta
/// execucao so valem enquanto a mesma versao seguir `Ready`; uma versao mais nova volta a `Ready`.
fn shown_after_check(
    status: UpdateStatus,
    mark: Option<&FailMark>,
    install_failure: &Option<(String, String)>,
) -> UpdateStatus {
    let shown = apply_mark(status, mark);
    match (&shown, install_failure) {
        (UpdateStatus::Ready(v), Some((failed, reason))) if v == failed => {
            UpdateStatus::Failed(reason.clone())
        }
        _ => shown,
    }
}

/// Falha na entrega ao auxiliar: guarda (versao, motivo) so se havia um `Ready` e devolve o
/// estado `Failed`. O instalador (`update_ready`) nao e tocado: "Reiniciar e atualizar" segue valendo.
fn after_install_failed(
    shown: &UpdateStatus,
    reason: &str,
    install_failure: &mut Option<(String, String)>,
) -> UpdateStatus {
    if let UpdateStatus::Ready(version) = shown {
        *install_failure = Some((version.clone(), reason.to_string()));
    }
    UpdateStatus::Failed(reason.to_string())
}

/// Falha de entrega: estado `Failed` e a linha de aviso na atividade, juntos, para que o motivo
/// apareca para a pessoa (o `update.log` do %TEMP% ela nao ve).
fn record_install_failure(
    snap: &mut Snapshot,
    install_failure: &mut Option<(String, String)>,
    reason: &str,
) {
    snap.update = after_install_failed(&snap.update, reason, install_failure);
    snap.log(
        ActivityKind::Warning,
        format!("Não foi possível instalar a atualização: {reason}"),
    );
}

/// Boot com a marca do auxiliar: mesma saida de uma falha na sessao (estado e linha).
fn boot_with_mark(
    snap: &mut Snapshot,
    install_failure: &mut Option<(String, String)>,
    mark: &FailMark,
) {
    snap.update = UpdateStatus::Ready(mark.version.to_string());
    record_install_failure(snap, install_failure, &mark.reason);
}

/// Se o resultado de uma consulta merece linha na atividade: so quando difere do anterior.
fn update_result_changed(last: &Option<UpdateStatus>, new: &UpdateStatus) -> bool {
    last.as_ref() != Some(new)
}

/// Do `spawn_blocking` do modelo de volta ao laco: pedacos e o fim.
enum WorkerEvent {
    Delta(String),
    Done {
        reply_id: String,
        result: Result<ChatOutcome, AssistantError>,
    },
    /// Com o destino que foi listado: se o usuario mudou de provedor no meio, a lista e velha.
    Models(Destination, Result<Vec<String>, AssistantError>),
    /// Quanto o mesmo teste levou ("Respondeu em 1,2 s"); chega antes de `Models`.
    ModelsTook(Destination, std::time::Duration),
}

/// Roda o modelo fora do laco e devolve cada pedaco e o fim. Um panico do provedor vira erro
/// na conversa: sem isso o `Done` nunca chegaria e `busy` ficaria ligado para sempre, com o
/// botao "Parar" no lugar de "Enviar".
fn run_job(job: Job, tx: &mpsc::UnboundedSender<WorkerEvent>) {
    let result = guarded(|| {
        job.provider.chat(
            &job.request,
            &mut |d| {
                let _ = tx.send(WorkerEvent::Delta(d.to_string()));
            },
            &job.cancel,
        )
    });
    let _ = tx.send(WorkerEvent::Done {
        reply_id: job.reply_id,
        result,
    });
}

fn guarded<T>(f: impl FnOnce() -> Result<T, AssistantError>) -> Result<T, AssistantError> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).unwrap_or_else(|_| {
        tracing::error!("o provedor do assistente entrou em panico");
        Err(AssistantError::Other("Falha interna do assistente.".into()))
    })
}

pub(super) async fn run(
    config: Config,
    secrets: Box<dyn SecretStore>,
    updater: Arc<Updater>,
    mut commands: mpsc::UnboundedReceiver<Command>,
    snapshot: watch::Sender<Snapshot>,
) {
    let mut snap = Snapshot {
        status: Status::Starting,
        data_dir: config.data_dir.clone(),
        https_port: config.https_port,
        http_port: config.http_port,
        ..Snapshot::default()
    };
    snapshot.send_replace(snap.clone());

    // O `SecretStore` so e consumido no fim do boot bem-sucedido: um `Restart` depois de `Failed`
    // precisa dele de novo.
    let mut secrets = Some(secrets);
    // A escolha vive aqui, fora do `Hub`: o `SetAuto` do `main` chega uma vez so, e se o boot
    // falha o `Restart` cria um `Hub` novo que, sem isso, nasceria desligado pelo resto da sessao.
    let mut auto_update = false;
    loop {
        match boot(&config, &mut secrets, &updater, &mut snap, auto_update).await {
            Ok(hub) => {
                hub.serve(&mut commands, &snapshot).await;
                return;
            }
            Err(msg) => {
                // Uma entrada por tentativa: a UI (e os testes) veem que "Tentar de novo" rodou.
                snap.log(ActivityKind::Error, msg.clone());
                snap.status = Status::Failed(msg);
                snapshot.send_replace(snap.clone());
                // Sem servidores nao ha o que fazer alem de mostrar o erro e esperar o
                // "Tentar de novo" ou o fim da janela.
                let retry = loop {
                    match commands.recv().await {
                        Some(Command::Restart | Command::StartServer) => break true,
                        None | Some(Command::Shutdown) => break false,
                        Some(Command::Update(UpdateCommand::SetAuto(auto))) => auto_update = auto,
                        Some(_) => {}
                    }
                };
                if !retry {
                    snap.status = Status::Stopped;
                    snapshot.send_replace(snap);
                    return;
                }
                snap.status = Status::Starting;
                snapshot.send_replace(snap.clone());
            }
        }
    }
}

async fn boot(
    config: &Config,
    secrets: &mut Option<Box<dyn SecretStore>>,
    updater: &Arc<Updater>,
    snap: &mut Snapshot,
    auto_update: bool,
) -> Result<Hub, String> {
    let store = Store::open(&config.db_path()).map_err(|e| {
        format!(
            "nao foi possivel abrir o banco em {}: {e}",
            config.db_path().display()
        )
    })?;
    let store = Arc::new(store);

    let (ips, routed) = lan::discover_routed();
    let tls_dir = config.tls_dir();
    let material = tls::load_or_create(&tls_dir, &ips, OffsetDateTime::now_utc())
        .map_err(|e| format!("falha ao preparar o certificado: {e}"))?;

    let tokens = Arc::new(Mutex::new(TokenBook::default()));
    let primary_ip = Arc::new(RwLock::new(ips.first().copied()));
    let (events_tx, events) = mpsc::unbounded_channel();
    let now: Arc<dyn Fn() -> SystemTime + Send + Sync> = Arc::new(SystemTime::now);
    let servers = bind(
        config,
        &store,
        &tokens,
        &events_tx,
        &now,
        &primary_ip,
        &material,
    )
    .await?;

    snap.epoch = store.epoch().to_string();
    snap.https_port = servers.https_addr.port();
    snap.http_port = servers.http_addr.port();
    snap.ca_fingerprint = tls::ca::fingerprint(&material.ca.cert_pem);
    snap.addresses = ips;
    snap.status = network_status(&snap.addresses);
    let (assistant_tx, assistant_rx) = mpsc::unbounded_channel();
    let (update_tx, update_rx) = mpsc::unbounded_channel();
    let started = tokio::time::Instant::now();
    let mut hub = Hub {
        store,
        tokens,
        primary_ip,
        events,
        events_tx,
        now,
        config: config.clone(),
        servers: Some(servers),
        tls_dir,
        ca: material.ca,
        server_cert: material.server,
        snap: snap.clone(),
        dashboard: DashboardState::default(),
        refresh_due: None,
        // Ultimo passo que pode falhar ja passou: so agora o armazem de segredos sai do `Option`.
        assistant: AssistantService::open(
            &config.data_dir,
            secrets
                .take()
                .ok_or_else(|| "armazem de segredos indisponivel".to_string())?,
            Box::new(history_clock),
        ),
        assistant_tx,
        assistant_rx,
        updater: updater.clone(),
        update_tx,
        update_rx,
        started,
        auto_update,
        update_due: schedule_after_set(auto_update, updater.dev, None, started),
        update_ready: None,
        last_update_result: None,
        install_failure: None,
        primary_routed: routed,
        ip_check_pending: false,
    };
    hub.snap.assistant = hub.assistant.view().clone();
    // O auxiliar da atualizacao anterior falhou e reabriu este hub: mostra o motivo desde o boot.
    if let Some(mark) = &updater.fail_mark {
        boot_with_mark(&mut hub.snap, &mut hub.install_failure, mark);
    }
    hub.reload_devices().await;
    // Falha aqui vira linha de erro na atividade; o hub sobe mesmo assim, com dataset vazio.
    hub.refresh_dashboard().await;
    hub.snap.log(ActivityKind::Info, "Hub ligado");
    hub.check_ip_change().await;
    if hub.snap.addresses.is_empty() {
        hub.snap.log(ActivityKind::Warning, "Sem rede local");
    }
    Ok(hub)
}

/// Rotas e portas: usada no boot e a cada `StartServer`. Porta ocupada vira `Err` com o texto que
/// a janela de erro reconhece ("Porta N em uso").
async fn bind(
    config: &Config,
    store: &Arc<Store>,
    tokens: &Arc<Mutex<TokenBook>>,
    events_tx: &mpsc::UnboundedSender<ServerEvent>,
    now: &Arc<dyn Fn() -> SystemTime + Send + Sync>,
    primary_ip: &Arc<RwLock<Option<Ipv4Addr>>>,
    material: &tls::TlsMaterial,
) -> Result<Servers, String> {
    let api = full_api(AppState {
        store: Arc::clone(store),
        tokens: Arc::clone(tokens),
        events: events_tx.clone(),
        now: Arc::clone(now),
    });
    let ca = ca_router(CaState {
        ca_pem: Arc::new(material.ca.cert_pem.clone()),
        tokens: Arc::clone(tokens),
        primary_ip: Arc::clone(primary_ip),
        // Porta configurada: nas portas fixas de producao e a real. So os testes usam 0.
        https_port: config.https_port,
        now: Arc::clone(now),
        events: events_tx.clone(),
    });
    bind_servers_on(
        config.bind_ip,
        config.https_port,
        config.http_port,
        api,
        ca,
        material,
    )
    .await
    .map_err(|e| match e {
        crate::server::serve::ServeError::Bind(port, _) => format!("Porta {port} em uso"),
        other => other.to_string(),
    })
}

/// Hora (UTC, com milissegundos) que o historico do assistente grava para exibir; o relogio de
/// parede entra aqui e so aqui, o servico o recebe injetado.
fn history_clock() -> String {
    const FMT: &[time::format_description::FormatItem<'static>] = time::macros::format_description!(
        "[year]-[month]-[day]T[hour]:[minute]:[second].[subsecond digits:3]Z"
    );
    OffsetDateTime::now_utc().format(FMT).unwrap_or_default()
}

/// Linha da atividade so quando o aviso passa a existir ou muda de valor: a conferencia roda a
/// cada troca de endereco e a cada nova tentativa, e repetir a mesma frase so enche a lista.
fn ip_change_notice(prev: Option<IpChange>, new: Option<IpChange>) -> Option<String> {
    let c = new.filter(|n| Some(*n) != prev)?;
    Some(format!(
        "O IP deste computador mudou de {} para {}",
        c.from, c.to
    ))
}

fn network_status(ips: &[Ipv4Addr]) -> Status {
    if ips.is_empty() {
        Status::NoNetwork
    } else {
        Status::Running
    }
}

/// URL do QR: o guia da CA com o token, no IP principal. Sem rede, `127.0.0.1` (o QR nao
/// serve a um celular, mas o endereco continua valido na propria maquina).
///
/// O guia ignora a query; o leitor de QR do app le `https` para montar o endereco sem supor
/// 7777 (hub com `HUBFINANCE_PORT` trocada). Vai sempre, mesmo na 7777: o QR se descreve
/// sozinho e nao depende de o padrao dos dois lados continuar igual; o modulo continua em 4 px
/// (ver `gui/screens/connection.rs`).
fn qr_url(primary: Option<Ipv4Addr>, http_port: u16, https_port: u16, token: &str) -> String {
    let host = primary.map_or_else(|| "127.0.0.1".to_string(), |ip| ip.to_string());
    format!("http://{host}:{http_port}/p/{token}?https={https_port}")
}

/// A linha de Atividade quando o dashboard ignora linhas fora do contrato de campos: uma frase
/// sem nome de tabela, que a pessoa entende sem conhecer o modelo do app. A causa e quase sempre
/// uma versao do app mais nova que este hub.
fn ignored_rows_notice(total: usize) -> String {
    if total == 1 {
        "1 linha ignorada: veio de uma versão mais nova do app".to_string()
    } else {
        format!(
            "{} ignoradas: vieram de uma versão mais nova do app",
            plural(total, "linha", "linhas")
        )
    }
}

/// `reserveMovements: 1, reserves: 1`: o detalhe por tabela, so para o log em arquivo.
fn ignored_tables_detail(ignored: &std::collections::BTreeMap<String, BTreeSet<String>>) -> String {
    ignored
        .iter()
        .map(|(table, ids)| format!("{table}: {}", ids.len()))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Um push vira linha na atividade e conta como sync (`last_sync_at`), mesmo rejeitado: o
/// celular esteve ali e a instalacao ociosa nao pode reiniciar o hub no meio disso.
fn note_pushed(snap: &mut Snapshot, name: &str, accepted: usize, ignored: usize, rejected: usize) {
    let total = accepted + ignored + rejected;
    let mut details = Vec::new();
    if ignored > 0 {
        details.push(plural(ignored, "ignorada", "ignoradas"));
    }
    if rejected > 0 {
        details.push(plural(rejected, "rejeitada", "rejeitadas"));
    }
    let mut text = format!("{name} enviou {}", plural(total, "linha", "linhas"));
    if !details.is_empty() {
        text.push_str(&format!(" ({})", details.join(", ")));
    }
    // Rejeitada continua aviso (cor e nivel do log); ainda assim e sync.
    let kind = if rejected > 0 {
        ActivityKind::Warning
    } else {
        ActivityKind::Sync
    };
    snap.log(kind, text);
    snap.last_sync_at = Some(std::time::SystemTime::now());
}

/// Um pull conta como sync mesmo vazio (e o celular conferindo), mas so loga quando trouxe
/// linhas: registrar cada conferencia afogaria o resto da atividade.
fn note_pulled(snap: &mut Snapshot, name: &str, rows: usize) {
    snap.last_sync_at = Some(std::time::SystemTime::now());
    if rows > 0 {
        snap.log(
            ActivityKind::Sync,
            format!("{name} recebeu {}", plural(rows, "linha", "linhas")),
        );
    }
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// "128 lançamentos, 3 metas e 1 transferência": so o que foi apagado, so contagens. Vem de
/// `DeviceData::summary`, a mesma redacao do resumo do modal: o log nao pode dizer "51
/// lançamentos" onde o dialogo disse "50 lançamentos e 1 transferência".
fn erased_summary(report: &DeviceData) -> String {
    report.summary()
}

impl Hub {
    async fn serve(
        mut self,
        commands: &mut mpsc::UnboundedReceiver<Command>,
        snapshot: &watch::Sender<Snapshot>,
    ) {
        snapshot.send_replace(self.snap.clone());
        let mut tick = tokio::time::interval_at(tokio::time::Instant::now() + TICK, TICK);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

        loop {
            tokio::select! {
                cmd = commands.recv() => match cmd {
                    // UI caiu sem mandar Shutdown: desliga do mesmo jeito.
                    None | Some(Command::Shutdown) => break,
                    Some(Command::IssuePairingToken) => self.issue_token(),
                    Some(Command::CancelPairingToken) => self.cancel_token(),
                    Some(Command::RemoveDevice { device_id, erase }) => {
                        self.remove_device(device_id, erase).await;
                    }
                    Some(Command::EraseDeviceData { device_id, areas }) => {
                        self.erase_device_data(device_id, areas).await;
                    }
                    Some(Command::KeepDeviceData(id)) => self.keep_device_data(id).await,
                    Some(Command::DismissIpChange) => self.dismiss_ip_change().await,
                    Some(Command::Assistant(c)) => self.on_assistant(c),
                    Some(Command::Update(c)) => self.on_update_command(c),
                    Some(Command::StopServer) => self.stop_server(snapshot).await,
                    Some(Command::StartServer | Command::Restart) => {
                        self.start_server(snapshot).await;
                    }
                },
                Some(ev) = self.assistant_rx.recv() => self.on_worker(ev),
                Some(ev) = self.update_rx.recv() => self.on_update_event(ev),
                _ = tokio::time::sleep_until(
                    self.update_due.unwrap_or_else(tokio::time::Instant::now)
                ), if self.update_due.is_some() => {
                    self.update_due = None;
                    self.start_update_check();
                }
                Some(event) = self.events.recv() => self.on_event(event).await,
                _ = tick.tick() => self.on_tick().await,
                _ = tokio::time::sleep_until(
                    self.refresh_due.unwrap_or_else(tokio::time::Instant::now)
                ), if self.refresh_due.is_some() => {
                    self.refresh_due = None;
                    self.refresh_dashboard().await;
                }
            }
            snapshot.send_replace(self.snap.clone());
        }

        // O `spawn_blocking` nao e abortavel e o runtime espera por ele ao ser descartado:
        // "Parar" faz a leitura do stream acabar em ate 100 ms.
        self.assistant.cancel();
        self.snap.status = Status::Stopping;
        self.snap.pairing = None;
        snapshot.send_replace(self.snap.clone());
        let mut snap = self.snap;
        if let Some(servers) = self.servers.take() {
            servers.shutdown().await;
        }
        // Os routers (e com eles as copias da store) morreram com os servidores; esta e a
        // ultima referencia, e solta-la fecha o SQLite antes de anunciar `Stopped`.
        drop(self.store);
        snap.status = Status::Stopped;
        snapshot.send_replace(snap);
    }

    /// Fecha os listeners e segue vivo: banco, assistente e dashboard continuam. O codigo de
    /// pareamento pendente morre junto, porque ninguem consegue usa-lo com a porta fechada.
    async fn stop_server(&mut self, snapshot: &watch::Sender<Snapshot>) {
        let Some(servers) = self.servers.take() else {
            return;
        };
        self.snap.status = Status::Stopping;
        self.cancel_token();
        snapshot.send_replace(self.snap.clone());
        servers.shutdown().await;
        self.snap.status = Status::Off;
        self.snap.log(ActivityKind::Info, "Hub desligado");
    }

    /// `StartServer` e `Restart` (depois de `Failed` no meio da sessao) fazem o mesmo; com o
    /// servidor de pe nao ha o que religar.
    async fn start_server(&mut self, snapshot: &watch::Sender<Snapshot>) {
        if self.servers.is_some() {
            return;
        }
        self.snap.status = Status::Starting;
        snapshot.send_replace(self.snap.clone());
        let material = tls::TlsMaterial {
            ca: self.ca.clone(),
            server: self.server_cert.clone(),
        };
        let bound = bind(
            &self.config,
            &self.store,
            &self.tokens,
            &self.events_tx,
            &self.now,
            &self.primary_ip,
            &material,
        )
        .await;
        match bound {
            Ok(servers) => {
                self.snap.https_port = servers.https_addr.port();
                self.snap.http_port = servers.http_addr.port();
                self.servers = Some(servers);
                self.snap.status = network_status(&self.snap.addresses);
                self.snap.log(ActivityKind::Info, "Hub ligado");
            }
            Err(msg) => {
                self.snap.log(ActivityKind::Error, msg.clone());
                self.snap.status = Status::Failed(msg);
            }
        }
    }

    fn issue_token(&mut self) {
        // Com o servidor parado nao ha porta para o celular usar o codigo: emitir deixaria um
        // token vivo no livro que sobreviveria ao proximo `StartServer`.
        if self.servers.is_none() {
            return;
        }
        let token = self
            .tokens
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .issue(SystemTime::now());
        self.snap.pairing = Some(PairingView {
            display: token.display(),
            qr_url: qr_url(
                self.snap.addresses.first().copied(),
                self.snap.http_port,
                self.snap.https_port,
                &token.value,
            ),
            token: token.value,
            expires_at: token.expires_at,
        });
    }

    /// Fechar o fluxo de pareamento na janela: o livro esquece o token (o servidor passa a
    /// responder `Missing`) e o snapshot tira o QR.
    fn cancel_token(&mut self) {
        self.tokens
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .revoke();
        self.snap.pairing = None;
    }

    fn on_assistant(&mut self, c: AssistantCommand) {
        use AssistantCommand as A;
        match c {
            A::Configure { settings, key } => self
                .assistant
                .configure(settings, key.as_ref().map(|k| k.expose())),
            A::SaveKey(k) => self.assistant.save_key(k.expose()),
            A::ListModels(port) => {
                if let Some((p, d)) = self.assistant.begin_listing(port) {
                    let tx = self.assistant_tx.clone();
                    tokio::task::spawn_blocking(move || {
                        let started = std::time::Instant::now();
                        let r = guarded(|| p.list_models());
                        let _ = tx.send(WorkerEvent::ModelsTook(d.clone(), started.elapsed()));
                        let _ = tx.send(WorkerEvent::Models(d, r));
                    });
                }
            }
            A::NewConversation {
                book,
                title,
                envelope,
            } => self.assistant.new_conversation(book, title, envelope),
            A::Open(id) => self.assistant.open_conversation(&id),
            A::Close => self.assistant.close_conversation(),
            A::Send(text) => {
                self.assistant.push_user(&text);
                self.spawn_chat();
            }
            A::Resend => {
                self.assistant.drop_last_error();
                self.spawn_chat();
            }
            A::ApproveCloudSend(id) => {
                if self.assistant.grant_cloud_consent(&id)
                    && self.assistant.has_unanswered_question()
                {
                    self.spawn_chat();
                }
            }
            A::Cancel => self.assistant.cancel(),
            A::Delete(id) => self.assistant.delete_conversation(&id),
            A::DeleteAll => self.assistant.delete_all(),
        }
        self.snap.assistant = self.assistant.view().clone();
    }

    fn on_update_command(&mut self, command: UpdateCommand) {
        match command {
            UpdateCommand::Check => self.start_update_check(),
            UpdateCommand::SetAuto(auto) => {
                self.auto_update = auto;
                self.update_due =
                    schedule_after_set(auto, self.updater.dev, self.update_due, self.started);
            }
            UpdateCommand::InstallFailed(reason) => {
                record_install_failure(&mut self.snap, &mut self.install_failure, &reason);
            }
        }
    }

    /// Consulta em `spawn_blocking` (rede e disco bloqueiam). Uma por vez: com uma em curso o
    /// pedido some, para o estado `Downloading` nao ser pisado por um `Checking` novo.
    fn start_update_check(&mut self) {
        if matches!(
            self.snap.update,
            UpdateStatus::Checking | UpdateStatus::Downloading(_)
        ) {
            return;
        }
        self.snap.update = UpdateStatus::Checking;
        let updater = self.updater.clone();
        let tx = self.update_tx.clone();
        tokio::task::spawn_blocking(move || {
            let progress = tx.clone();
            let (status, ready) = updater.checker.run(&|status| {
                let _ = progress.send(UpdateEvent::Progress(status));
            });
            let _ = tx.send(UpdateEvent::Done(status, ready));
        });
    }

    fn on_update_event(&mut self, event: UpdateEvent) {
        match event {
            UpdateEvent::Progress(status) => self.snap.update = status,
            UpdateEvent::Done(status, ready) => {
                let changed = update_result_changed(&self.last_update_result, &status);
                self.last_update_result = Some(status.clone());
                match &status {
                    _ if !changed => {}
                    UpdateStatus::Failed(reason) => self.snap.log(
                        ActivityKind::Warning,
                        format!("Não foi possível atualizar: {reason}"),
                    ),
                    UpdateStatus::Ready(v) | UpdateStatus::Available(v) => self
                        .snap
                        .log(ActivityKind::Info, format!("Versão {v} disponível")),
                    _ => {}
                }
                // O instalador e decidido pelo resultado real da consulta; so o estado mostrado
                // leva a marca de uma instalacao que ja falhou (ver `apply_mark`).
                self.update_ready = ready_after(&status, ready);
                self.snap.update = shown_after_check(
                    status,
                    self.updater.fail_mark.as_ref(),
                    &self.install_failure,
                );
                self.snap.update_setup = self.update_ready.as_ref().map(|r| r.installer.clone());
                // Reagenda a automatica a cada 6 h, so enquanto ela puder rodar.
                self.update_due = schedule_after_done(
                    self.auto_update,
                    self.updater.dev,
                    tokio::time::Instant::now(),
                );
            }
        }
    }

    fn spawn_chat(&mut self) {
        if let Some(job) = self.assistant.prepare_send() {
            self.spawn_job(job);
        }
    }

    fn spawn_job(&self, job: Job) {
        let tx = self.assistant_tx.clone();
        tokio::task::spawn_blocking(move || run_job(job, &tx));
    }

    fn on_worker(&mut self, ev: WorkerEvent) {
        match ev {
            WorkerEvent::Delta(d) => self.assistant.delta(&d),
            WorkerEvent::Done { reply_id, result } => {
                if let Some(next) = self.assistant.finish(reply_id, result) {
                    self.spawn_job(next);
                }
            }
            WorkerEvent::Models(d, r) => self.assistant.set_models(&d, r),
            WorkerEvent::ModelsTook(d, took) => self.assistant.set_models_took(&d, took),
        }
        self.snap.assistant = self.assistant.view().clone();
    }

    fn device_name(&self, device_id: &str) -> String {
        self.snap
            .devices
            .iter()
            .find(|d| d.device_id == device_id)
            .map_or_else(|| device_id.to_string(), |d| d.name.clone())
    }

    /// Revoga e, se o usuario marcou areas, apaga na mesma transacao (ver `Store::remove_device`).
    /// A atividade (e o arquivo de log que a espelha) so leva contagens, nunca ids de linha,
    /// valores nem nomes de categoria.
    async fn remove_device(&mut self, device_id: String, erase: AreaSet) {
        let now = rfc3339(SystemTime::now());
        let name = self.device_name(&device_id);
        let id = device_id.clone();
        match self
            .blocking(move |store| store.remove_device(&id, erase, &now))
            .await
        {
            Ok(Some(report)) => {
                let mut text = format!("Removido: {name}");
                if !report.is_empty() {
                    text.push_str(&format!("; apagado: {}", erased_summary(&report)));
                } else if erase.is_empty() {
                    text.push_str("; dados mantidos");
                }
                self.snap.log(ActivityKind::Info, text);
                self.after_erase(&report).await;
            }
            Ok(None) => self.not_found(&device_id),
            Err(e) => self
                .snap
                .log(ActivityKind::Error, format!("Erro ao remover: {e}")),
        }
        self.reload_devices().await;
    }

    async fn erase_device_data(&mut self, device_id: String, areas: AreaSet) {
        let name = self.device_name(&device_id);
        let id = device_id.clone();
        match self
            .blocking(move |store| store.erase_device_rows(&id, areas))
            .await
        {
            Ok(Some(report)) => {
                self.snap.log(
                    ActivityKind::Info,
                    format!("Dados apagados de {name}: {}", erased_summary(&report)),
                );
                self.after_erase(&report).await;
            }
            Ok(None) => self.not_found(&device_id),
            Err(e) => self
                .snap
                .log(ActivityKind::Error, format!("Erro ao apagar dados: {e}")),
        }
        self.reload_devices().await;
    }

    async fn keep_device_data(&mut self, device_id: String) {
        let now = rfc3339(SystemTime::now());
        let name = self.device_name(&device_id);
        let id = device_id.clone();
        match self
            .blocking(move |store| store.keep_device_data(&id, &now))
            .await
        {
            Ok(true) => self
                .snap
                .log(ActivityKind::Info, format!("Dados mantidos: {name}")),
            Ok(false) => self.not_found(&device_id),
            Err(e) => self
                .snap
                .log(ActivityKind::Error, format!("Erro ao manter os dados: {e}")),
        }
        self.reload_devices().await;
    }

    fn not_found(&mut self, device_id: &str) {
        self.snap.log(
            ActivityKind::Warning,
            format!("Aparelho nao encontrado: {device_id}"),
        );
    }

    /// O tombstone entra no dashboard na hora (e nao pelo debounce do push): quem apagou esta
    /// olhando a tela e espera ver os totais mudarem.
    async fn after_erase(&mut self, report: &DeviceData) {
        if !report.is_empty() {
            self.refresh_dashboard().await;
        }
    }

    async fn on_event(&mut self, event: ServerEvent) {
        match event {
            ServerEvent::Paired { device } => {
                self.snap.pairing = None;
                self.snap
                    .log(ActivityKind::Info, format!("Pareado: {}", device.name));
                self.reload_devices().await;
                self.confirm_if_only_device().await;
            }
            ServerEvent::Pushed {
                name,
                accepted,
                ignored,
                rejected,
                ..
            } => {
                note_pushed(&mut self.snap, &name, accepted, ignored, rejected);
                self.reload_devices().await;
                // Pull nao muda o banco; so push com linha aceita pede refresh.
                if accepted > 0 {
                    self.refresh_due = Some(tokio::time::Instant::now() + REFRESH_DEBOUNCE);
                }
            }
            ServerEvent::Pulled { name, rows, .. } => {
                note_pulled(&mut self.snap, &name, rows);
                self.reload_devices_keeping_counts().await;
            }
            ServerEvent::TokenExhausted => {
                self.snap.pairing = None;
                self.snap.log(
                    ActivityKind::Warning,
                    "Código invalidado após tentativas demais",
                );
            }
            ServerEvent::RevokedAttempt { name } => self.snap.log(
                ActivityKind::Warning,
                format!("Tentativa com aparelho revogado: {name}"),
            ),
            ServerEvent::Failure(msg) => self.snap.log(ActivityKind::Error, format!("Erro: {msg}")),
        }
    }

    async fn on_tick(&mut self) {
        // Push gravado cujo evento se perdeu: o dashboard alcanca o banco aqui. Com um refresh
        // ja agendado, ele mesmo resolve.
        if self.refresh_due.is_none() {
            match self.dashboard.is_behind(&self.store).await {
                Ok(true) => self.refresh_dashboard().await,
                Ok(false) => {}
                Err(e) => self.snap.log(
                    ActivityKind::Error,
                    format!("Erro ao atualizar o dashboard: {e}"),
                ),
            }
        }
        if self
            .snap
            .pairing
            .as_ref()
            .is_some_and(|p| SystemTime::now() >= p.expires_at)
        {
            self.snap.pairing = None;
        }

        let (ips, routed) = match tokio::task::spawn_blocking(lan::discover_routed).await {
            Ok(found) => found,
            Err(e) => {
                self.snap
                    .log(ActivityKind::Error, format!("Erro ao ler a rede: {e}"));
                return;
            }
        };
        let now = OffsetDateTime::now_utc();
        if needs_reissue(&self.server_cert, &ips, now) {
            self.reissue(&ips, now).await;
        }
        let changed = ips.iter().collect::<BTreeSet<_>>()
            != self.snap.addresses.iter().collect::<BTreeSet<_>>()
            || ips.first() != self.snap.addresses.first();
        if changed {
            *self
                .primary_ip
                .write()
                .unwrap_or_else(PoisonError::into_inner) = ips.first().copied();
            self.snap.addresses = ips;
            // O QR na tela aponta para o IP antigo: com o IP novo, o mesmo token ganha o
            // endereco certo (o celular que ler o QR depois da troca acha o hub).
            if let Some(pairing) = self.snap.pairing.as_mut() {
                pairing.qr_url = qr_url(
                    self.snap.addresses.first().copied(),
                    self.snap.http_port,
                    self.snap.https_port,
                    &pairing.token,
                );
            }
            if matches!(self.snap.status, Status::Running | Status::NoNetwork) {
                self.snap.status = network_status(&self.snap.addresses);
            }
        }
        let routed_changed = routed != self.primary_routed;
        self.primary_routed = routed;
        if changed || routed_changed || self.ip_check_pending {
            self.check_ip_change().await;
        }
    }

    /// Compara o IP confirmado em `meta` com os IPs da maquina e publica o aviso. Sem IP da rota
    /// padrao (rede caiu, so adaptador virtual) nada muda: o aviso que ja estava fica, sem nova
    /// linha na atividade. IP de LAN nao e dado sensivel: e o que a tela ja mostra.
    async fn check_ip_change(&mut self) {
        let primary = self
            .primary_routed
            .then(|| self.snap.addresses.first().copied())
            .flatten();
        let Some(to) = primary else {
            self.ip_check_pending = false;
            return;
        };
        let all = self.snap.addresses.clone();
        match self
            .blocking(move |store| store.confirmed_ip_missing(Some(to), &all))
            .await
        {
            Ok(missing) => {
                self.ip_check_pending = false;
                let change = missing.map(|from| IpChange { from, to });
                if let Some(text) = ip_change_notice(self.snap.ip_changed, change) {
                    self.snap.log(ActivityKind::Warning, text);
                }
                self.snap.ip_changed = change;
            }
            Err(e) => {
                self.ip_check_pending = true;
                self.snap
                    .log(ActivityKind::Error, format!("Erro ao conferir o IP: {e}"));
            }
        }
    }

    /// Pareou o unico aparelho ativo: ele acabou de aprender o IP atual, entao nao ha celular no
    /// endereco antigo e o aviso nao tem para quem falar.
    async fn confirm_if_only_device(&mut self) {
        let primary = self
            .primary_routed
            .then(|| self.snap.addresses.first().copied())
            .flatten();
        let Some(ip) = primary else {
            return;
        };
        let result = self
            .blocking(move |store| {
                if store.active_devices()? == 1 {
                    store.confirm_primary_ip(ip)?;
                    return Ok(true);
                }
                Ok(false)
            })
            .await;
        match result {
            Ok(true) => self.snap.ip_changed = None,
            Ok(false) => {}
            Err(e) => self.snap.log(
                ActivityKind::Error,
                format!("Erro ao gravar o IP confirmado: {e}"),
            ),
        }
    }

    async fn dismiss_ip_change(&mut self) {
        let Some(change) = self.snap.ip_changed else {
            return;
        };
        let to = change.to;
        match self
            .blocking(move |store| store.confirm_primary_ip(to))
            .await
        {
            Ok(()) => self.snap.ip_changed = None,
            Err(e) => self.snap.log(
                ActivityKind::Error,
                format!("Erro ao gravar o IP confirmado: {e}"),
            ),
        }
    }

    /// Mesma CA, certificado novo: o celular nao reinstala nada e as conexoes abertas seguem.
    async fn reissue(&mut self, ips: &[Ipv4Addr], now: OffsetDateTime) {
        let issued = tls::reissue_server(&self.tls_dir, &self.ca, ips, now);
        let cert = match issued {
            Ok(cert) => cert,
            Err(e) => {
                self.snap.log(
                    ActivityKind::Error,
                    format!("Falha ao reemitir o certificado: {e}"),
                );
                return;
            }
        };
        // Servidor parado: o arquivo novo ja esta no disco e `server_cert` e o que o proximo
        // `StartServer` carrega; nao ha configuracao viva para recarregar.
        let reload = match self.servers.as_ref() {
            Some(servers) => {
                servers
                    .tls_config
                    .reload_from_pem(
                        cert.cert_pem.clone().into_bytes(),
                        cert.key_pem.clone().into_bytes(),
                    )
                    .await
            }
            None => Ok(()),
        };
        match reload {
            Ok(()) => {
                let list: Vec<String> = ips.iter().map(Ipv4Addr::to_string).collect();
                self.snap.log(
                    ActivityKind::Info,
                    format!("Certificado reemitido: {}", list.join(", ")),
                );
                self.server_cert = cert;
            }
            Err(e) => self.snap.log(
                ActivityKind::Error,
                format!("Falha ao recarregar o certificado: {e}"),
            ),
        }
    }

    async fn refresh_dashboard(&mut self) {
        let ignored_before = self.snap.dashboard.ignored_total();
        match self.dashboard.refresh(&self.store, SystemTime::now()).await {
            Ok(report) => {
                self.snap.dashboard = Arc::clone(&self.dashboard.dataset);
                if report.ignored_total > ignored_before {
                    // A tela mostra so a frase; as tabelas (jargao do app) vao para o log, sem id
                    // de linha.
                    tracing::warn!(
                        ignored = report.ignored_total,
                        tables = %ignored_tables_detail(&self.dashboard.dataset.ignored),
                        "linhas fora do contrato de campos ignoradas no dashboard"
                    );
                    self.snap.log(
                        ActivityKind::Warning,
                        ignored_rows_notice(report.ignored_total),
                    );
                }
            }
            Err(e) => self.snap.log(
                ActivityKind::Error,
                format!("Erro ao atualizar o dashboard: {e}"),
            ),
        }
    }

    async fn reload_devices(&mut self) {
        self.reload(true).await;
    }

    /// Pull nao muda `rows`: so `last_*` mudou, entao a contagem por area (cara: varre linhas)
    /// fica a do ultimo carregamento. Push, remocao e apagar sempre recontam.
    async fn reload_devices_keeping_counts(&mut self) {
        self.reload(false).await;
    }

    async fn reload(&mut self, recount: bool) {
        // A contagem por area sai junto da lista: e dela que o aviso de aparelho removido com
        // dados e o modal tiram os numeros, e a UI so le o snapshot.
        let loaded = self
            .blocking(move |store| {
                let data = if recount {
                    Some(store.devices_data()?)
                } else {
                    None
                };
                Ok((store.list_devices()?, data))
            })
            .await;
        match loaded {
            Ok((devices, mut data)) => {
                let previous = std::mem::take(&mut self.snap.devices);
                self.snap.devices = devices
                    .into_iter()
                    .map(|device| {
                        let mut view = DeviceView::from(device);
                        view.data = match data.as_mut() {
                            Some(data) => data.remove(&view.device_id).unwrap_or_default(),
                            None => previous
                                .iter()
                                .find(|p| p.device_id == view.device_id)
                                .map(|p| p.data.clone())
                                .unwrap_or_default(),
                        };
                        view
                    })
                    .collect();
            }
            Err(e) => self.snap.log(
                ActivityKind::Error,
                format!("Erro ao ler os aparelhos: {e}"),
            ),
        }
    }

    /// Erro da store vira linha vermelha na atividade, nunca queda do loop: o hub fica de pe
    /// para o usuario ver o que houve.
    async fn blocking<T, F>(&self, f: F) -> Result<T, String>
    where
        T: Send + 'static,
        F: FnOnce(&Store) -> Result<T, StoreError> + Send + 'static,
    {
        let store = Arc::clone(&self.store);
        match tokio::task::spawn_blocking(move || f(&store)).await {
            Ok(Ok(value)) => Ok(value),
            Ok(Err(e)) => Err(e.to_string()),
            Err(e) => Err(e.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn aviso_de_ip_repetido_nao_loga_de_novo() {
        use super::{IpChange, ip_change_notice as notice};
        use std::net::Ipv4Addr;
        let a = IpChange {
            from: Ipv4Addr::new(192, 168, 0, 5),
            to: Ipv4Addr::new(192, 168, 0, 6),
        };
        let b = IpChange {
            to: Ipv4Addr::new(192, 168, 0, 7),
            ..a
        };
        assert_eq!(
            notice(None, Some(a)).as_deref(),
            Some("O IP deste computador mudou de 192.168.0.5 para 192.168.0.6")
        );
        assert_eq!(notice(Some(a), Some(a)), None);
        assert_eq!(notice(Some(a), None), None);
        assert_eq!(notice(None, None), None);
        assert!(notice(Some(a), Some(b)).unwrap().ends_with("192.168.0.7"));
    }

    #[test]
    fn consulta_repetida_com_mesmo_resultado_nao_loga_de_novo() {
        use super::update_result_changed as changed;
        let ready = UpdateStatus::Ready("1.2.0".into());
        assert!(changed(&None, &ready));
        assert!(!changed(&Some(ready.clone()), &ready));
        assert!(changed(&Some(ready), &UpdateStatus::Ready("1.3.0".into())));
        let failed = UpdateStatus::Failed("sem conexão com o GitHub".into());
        assert!(!changed(&Some(failed.clone()), &failed));
        // Voltou a falhar depois de um intervalo em dia: e uma passagem nova.
        assert!(changed(&Some(UpdateStatus::UpToDate), &failed));
    }

    #[test]
    fn aviso_de_linhas_ignoradas_e_uma_frase_sem_nome_de_tabela() {
        assert_eq!(
            ignored_rows_notice(3),
            "3 linhas ignoradas: vieram de uma versão mais nova do app"
        );
        // Singular concorda: "1 linhas" seria erro de portugues na Atividade.
        assert_eq!(
            ignored_rows_notice(1),
            "1 linha ignorada: veio de uma versão mais nova do app"
        );
        for n in [1, 2, 1_500] {
            let text = ignored_rows_notice(n);
            assert!(!text.contains("contrato"), "{text}");
            assert!(
                !text.contains("reserve") && !text.contains("transaction"),
                "{text}"
            );
            assert!(!text.contains('('), "{text}");
        }
    }

    #[test]
    fn detalhe_por_tabela_fica_so_para_o_log_e_sem_ids() {
        let mut ignored = std::collections::BTreeMap::new();
        ignored.insert("reserves".to_string(), BTreeSet::from(["01HX".to_string()]));
        ignored.insert(
            "reserveMovements".to_string(),
            BTreeSet::from(["A".to_string(), "B".to_string()]),
        );
        let detail = ignored_tables_detail(&ignored);
        assert_eq!(detail, "reserveMovements: 2, reserves: 1");
        assert!(!detail.contains("01HX"));
        assert_eq!(ignored_tables_detail(&Default::default()), "");
    }

    #[test]
    fn pull_vazio_e_push_rejeitado_contam_como_sync() {
        let mut snap = Snapshot::default();
        note_pulled(&mut snap, "Pixel", 0);
        assert!(snap.last_sync_at.is_some(), "pull vazio e sync");
        assert!(snap.activity.is_empty(), "pull vazio nao enche a atividade");
        let mut snap = Snapshot::default();
        note_pushed(&mut snap, "Pixel", 0, 0, 2);
        assert!(snap.last_sync_at.is_some(), "push rejeitado e sync");
        assert_eq!(snap.activity.len(), 1);
        assert_eq!(snap.activity[0].kind, ActivityKind::Warning);
    }

    #[test]
    fn consulta_que_falha_esquece_o_instalador_guardado() {
        let ready = || {
            Some(Ready {
                version: crate::update::release::Version::parse("1.6.0").unwrap(),
                installer: "a.exe".into(),
                signature: "a.sig".into(),
            })
        };
        assert!(ready_after(&UpdateStatus::Ready("1.6.0".into()), ready()).is_some());
        assert!(ready_after(&UpdateStatus::Failed("rede".into()), ready()).is_none());
        assert!(ready_after(&UpdateStatus::UpToDate, ready()).is_none());
    }

    use super::*;

    fn mark(v: &str, reason: &str) -> FailMark {
        FailMark {
            version: crate::update::release::Version::parse(v).unwrap(),
            reason: reason.into(),
        }
    }

    #[test]
    fn entrega_falha_publica_failed_e_uma_linha_de_aviso() {
        let mut failure = None;
        let shown = after_install_failed(
            &UpdateStatus::Ready("1.6.0".into()),
            "sem disco",
            &mut failure,
        );
        assert_eq!(shown, UpdateStatus::Failed("sem disco".into()));
        assert_eq!(failure, Some(("1.6.0".into(), "sem disco".into())));
        // Caminho real do `on_update_command`: estado e linha pela mesma funcao.
        let mut snap = Snapshot {
            update: UpdateStatus::Ready("1.6.0".into()),
            ..Snapshot::default()
        };
        let mut f = None;
        record_install_failure(&mut snap, &mut f, "sem disco");
        assert_eq!(snap.update, UpdateStatus::Failed("sem disco".into()));
        assert_eq!(snap.activity.len(), 1);
        assert_eq!(snap.activity[0].kind, ActivityKind::Warning);
        assert!(snap.activity[0].text.contains("sem disco"));
        // Caminho do boot com a marca do auxiliar.
        let mut boot = Snapshot::default();
        let mut f2 = None;
        boot_with_mark(&mut boot, &mut f2, &mark("1.6.0", "setup falhou"));
        assert_eq!(boot.update, UpdateStatus::Failed("setup falhou".into()));
        assert_eq!(boot.activity.len(), 1);
        assert_eq!(boot.activity[0].kind, ActivityKind::Warning);
        assert!(boot.activity[0].text.contains("setup falhou"));
        // Fora de Ready nada e guardado.
        let mut none = None;
        after_install_failed(&UpdateStatus::UpToDate, "x", &mut none);
        assert!(none.is_none());
    }

    #[test]
    fn mesma_versao_pronta_segue_failed_e_o_instalador_fica() {
        let failure = Some(("1.6.0".to_string(), "sem disco".to_string()));
        let status = UpdateStatus::Ready("1.6.0".into());
        let ready = Some(Ready {
            version: crate::update::release::Version::parse("1.6.0").unwrap(),
            installer: "a.exe".into(),
            signature: "a.sig".into(),
        });
        let kept = ready_after(&status, ready);
        assert_eq!(
            shown_after_check(status, None, &failure),
            UpdateStatus::Failed("sem disco".into())
        );
        assert!(kept.is_some(), "update_setup continua Some");
    }

    #[test]
    fn versao_mais_nova_limpa_a_falha_e_volta_a_ready() {
        let failure = Some(("1.6.0".to_string(), "sem disco".to_string()));
        assert_eq!(
            shown_after_check(UpdateStatus::Ready("1.7.0".into()), None, &failure),
            UpdateStatus::Ready("1.7.0".into())
        );
    }

    #[test]
    fn marca_do_auxiliar_mostra_failed_desde_o_boot() {
        let m = mark("1.6.0", "setup falhou");
        let boot = apply_mark(UpdateStatus::Ready(m.version.to_string()), Some(&m));
        assert_eq!(boot, UpdateStatus::Failed("setup falhou".into()));
        // Depois de uma consulta que reencontra a mesma versao, segue Failed.
        assert_eq!(
            shown_after_check(UpdateStatus::Ready("1.6.0".into()), Some(&m), &None),
            UpdateStatus::Failed("setup falhou".into())
        );
    }

    use crate::assistant::provider::{CancelFlag, ChatRequest, Provider};

    #[test]
    fn agendamento_da_automatica_e_pura_e_respeita_desligado_e_dev() {
        let t0 = tokio::time::Instant::now();
        let later = t0 + Duration::from_secs(500);
        // Desligada ou em dev: nunca agenda, mesmo com algo agendado antes.
        assert_eq!(schedule_after_set(false, false, Some(later), t0), None);
        assert_eq!(schedule_after_set(true, true, None, t0), None);
        assert_eq!(schedule_after_set(false, true, Some(later), t0), None);
        // Ligada: 60 s depois do boot; se ja havia agendamento, mantem.
        assert_eq!(
            schedule_after_set(true, false, None, t0),
            Some(t0 + Duration::from_secs(if cfg!(test) { 1 } else { 60 }))
        );
        assert_eq!(
            schedule_after_set(true, false, Some(later), t0),
            Some(later)
        );
        // Depois do Done: 6 h so se puder rodar.
        assert_eq!(
            schedule_after_done(true, false, t0),
            Some(t0 + UPDATE_EVERY)
        );
        assert_eq!(schedule_after_done(false, false, t0), None);
        assert_eq!(schedule_after_done(true, true, t0), None);
    }

    #[test]
    fn relogio_do_historico_tem_milissegundos_em_utc() {
        let t = history_clock();
        // AAAA-MM-DDTHH:MM:SS.mmmZ: largura fixa, para o texto tambem ordenar por hora.
        assert_eq!(t.len(), 24, "{t}");
        assert!(t.ends_with('Z') && t.as_bytes()[10] == b'T' && t.as_bytes()[19] == b'.');
    }

    struct Panicking;

    impl Provider for Panicking {
        fn list_models(&self) -> Result<Vec<String>, AssistantError> {
            panic!("de proposito");
        }
        fn chat(
            &self,
            _: &ChatRequest,
            _: &mut dyn FnMut(&str),
            _: &CancelFlag,
        ) -> Result<ChatOutcome, AssistantError> {
            panic!("de proposito");
        }
    }

    #[test]
    fn panico_do_provedor_vira_erro_e_o_fim_sempre_chega() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let job = Job {
            request: ChatRequest {
                model: "m".into(),
                messages: Vec::new(),
                max_tokens: 1,
            },
            provider: Box::new(Panicking),
            cancel: CancelFlag::default(),
            reply_id: "r".into(),
        };
        run_job(job, &tx);
        match rx.try_recv() {
            Ok(WorkerEvent::Done { reply_id, result }) => {
                assert_eq!(reply_id, "r");
                assert_eq!(
                    result,
                    Err(AssistantError::Other("Falha interna do assistente.".into()))
                );
            }
            _ => panic!("faltou o Done"),
        }
        assert_eq!(
            guarded(|| Panicking.list_models()),
            Err(AssistantError::Other("Falha interna do assistente.".into()))
        );
    }

    #[test]
    fn resumo_do_que_foi_apagado_so_tem_contagens() {
        let report = DeviceData {
            transactions: 128,
            budgets: 1,
            reserves: 2,
            reserve_movements: 14,
            ..DeviceData::default()
        };
        assert_eq!(
            erased_summary(&report),
            "128 lançamentos, 2 reservas, 14 movimentos e 1 meta"
        );
        assert_eq!(erased_summary(&DeviceData::default()), "");
    }

    #[test]
    fn resumo_do_que_foi_apagado_conta_pagamentos_de_fatura() {
        let report = DeviceData {
            transactions: 2,
            invoice_payments: 3,
            ..DeviceData::default()
        };
        assert_eq!(
            erased_summary(&report),
            "2 lançamentos e 3 pagamentos de fatura"
        );
    }

    #[test]
    fn resumo_do_que_foi_apagado_conta_ajustes_de_saldo() {
        let report = DeviceData {
            transactions: 2,
            balance_adjustments: 1,
            ..DeviceData::default()
        };
        assert_eq!(erased_summary(&report), "2 lançamentos e 1 ajuste de saldo");
    }

    #[test]
    fn resumo_do_log_tira_as_transferencias_internas_dos_lancamentos_e_agrupa_o_milhar() {
        // 4.689 em `transactions` inclui 1 transferencia interna: o modal diz "4.688
        // lançamentos ... 1 transferência", e o log tem de dizer o mesmo.
        let report = DeviceData {
            transactions: 4_689,
            internal_transfers: 1,
            recurrences: 2,
            adjustments: 1,
            ..DeviceData::default()
        };
        assert_eq!(
            erased_summary(&report),
            "4.688 lançamentos, 2 recorrências, 1 reajuste e 1 transferência"
        );
    }

    #[test]
    fn url_do_qr_segue_o_ip_principal() {
        assert_eq!(
            qr_url(Some(Ipv4Addr::new(192, 168, 0, 5)), 7778, 7777, "ABCDEF"),
            "http://192.168.0.5:7778/p/ABCDEF?https=7777"
        );
        assert_eq!(
            qr_url(Some(Ipv4Addr::new(10, 0, 0, 7)), 7778, 7777, "ABCDEF"),
            "http://10.0.0.7:7778/p/ABCDEF?https=7777"
        );
        assert_eq!(
            qr_url(None, 7778, 7777, "ABCDEF"),
            "http://127.0.0.1:7778/p/ABCDEF?https=7777"
        );
    }

    #[test]
    fn url_do_qr_leva_a_porta_https() {
        let ip = Some(Ipv4Addr::new(192, 168, 0, 5));
        assert_eq!(
            qr_url(ip, 7778, 7777, "ABCDEF"),
            "http://192.168.0.5:7778/p/ABCDEF?https=7777"
        );
        // Porta nao padrao: e o caso que o parametro existe para resolver.
        assert_eq!(
            qr_url(ip, 47778, 47777, "ABCDEF"),
            "http://192.168.0.5:47778/p/ABCDEF?https=47777"
        );
    }
}
