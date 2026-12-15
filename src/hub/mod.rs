//! Nucleo do hub: thread com runtime tokio, loop de comandos e snapshot para a UI.

use std::time::Duration;

use tokio::sync::{mpsc, watch};

use crate::config::Config;
use crate::desktop::secret::SecretStore;

pub mod dashboard;
mod run;
pub mod snapshot;

use crate::store::erase::AreaSet;
use snapshot::{Snapshot, Status};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    IssuePairingToken,
    /// O "Conectar um celular" fechou: o codigo pendente deixa de valer no `TokenBook` (que e
    /// o que o servidor confere), nao so some da tela. Sem codigo, nada.
    CancelPairingToken,
    /// Remove (revoga) o aparelho e apaga as `erase` areas na mesma transacao. `erase` vazio e
    /// "Manter tudo": remove e grava a decisao de manter os dados.
    RemoveDevice {
        device_id: String,
        erase: AreaSet,
    },
    /// Aparelho ja removido que ainda tem dados: apaga as areas sem mexer na revogacao.
    EraseDeviceData {
        device_id: String,
        areas: AreaSet,
    },
    /// "Manter tudo" de um aparelho ja removido.
    KeepDeviceData(String),
    /// "Entendi" do aviso de troca de IP: o IP principal atual vira o confirmado.
    DismissIpChange,
    Assistant(AssistantCommand),
    Update(UpdateCommand),
    /// Fecha os listeners HTTPS/HTTP e mantem banco, dashboard e assistente: `Status::Off`.
    StopServer,
    /// Religa o servidor parado (`Starting` -> `Running`/`NoNetwork`).
    StartServer,
    /// "Tentar de novo" depois de `Failed`: refaz o boot com a mesma configuracao.
    Restart,
    /// O unico que termina a thread do nucleo.
    Shutdown,
}

/// Pedidos da atualizacao. O estado volta por `Snapshot.update`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateCommand {
    /// Consulta agora, mesmo com a opcao desligada (acao explicita da pessoa).
    Check,
    /// Liga/desliga a consulta automatica. Sem `SetAuto(true)` o nucleo nunca consulta sozinho.
    SetAuto(bool),
    /// A janela nao conseguiu entregar o instalador ao auxiliar (motivo ja em portugues): o
    /// nucleo mostra `Failed(motivo)`, escreve na atividade e nao volta a `Ready` por essa
    /// versao ate uma consulta nova trazer outra. So o nucleo publica o estado de atualizacao.
    InstallFailed(String),
}

/// Pedidos da tela Analise. O nucleo executa; o estado volta por `Snapshot.assistant`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AssistantCommand {
    /// O ultimo botao do dialogo "Configurar assistente": a configuracao inteira e, se a pessoa
    /// digitou uma, a chave nova (`Secret`: o `Debug` nunca a mostra). Um comando so para uma
    /// gravacao nao apagar o erro da outra.
    Configure {
        settings: crate::assistant::settings::Settings,
        key: Option<crate::assistant::secret::Secret>,
    },
    /// Vazio apaga a chave. `Secret`: o `Debug` do comando (um `{:?}` esquecido, uma falha de
    /// `assert_eq!`) nunca mostra a chave.
    SaveKey(crate::assistant::secret::Secret),
    /// "Testar conexao" no Ollama desta porta (a do dialogo, ainda nao gravada).
    ListModels(u16),
    /// O envelope vem pronto da UI (`App::current_envelope`): e o mesmo texto da previa.
    NewConversation {
        book: crate::dashboard::contract::Book,
        title: String,
        envelope: String,
    },
    Open(String),
    Close,
    Send(String),
    /// Envia o que ja esta na conversa (abertura, ou "Tentar de novo").
    Resend,
    /// O usuario viu a previa da conversa `id`: libera o envio dela para a nuvem e envia. Leva o
    /// id porque a conversa aberta pode ter mudado entre o clique e o comando.
    ApproveCloudSend(String),
    Cancel,
    Delete(String),
    DeleteAll,
}

#[derive(Clone)]
pub struct HubHandle {
    pub commands: mpsc::UnboundedSender<Command>,
    pub snapshot: watch::Receiver<Snapshot>,
}

/// Cria a thread "nucleo" com um runtime tokio proprio e devolve os dois canais. A thread
/// termina quando `Shutdown` e processado; `join` e opcional.
///
/// Runtime proprio, e nao o executor da janela: o servidor nao deve depender do ciclo de vida
/// da UI, e o desligamento ordenado fica explicito. `tokio::sync` funciona de qualquer
/// executor, entao a ponte e so um canal.
pub fn start(
    config: Config,
    secrets: Box<dyn SecretStore>,
) -> (HubHandle, std::thread::JoinHandle<()>) {
    // Mesmo criterio de desenvolvimento do `main`: nunca consulta sozinho nesses casos.
    let dev = cfg!(debug_assertions) || std::env::var_os("HUBFINANCE_DATA_DIR").is_some();
    let updater = crate::update::client::Updater::system(&config.data_dir, dev);
    start_with(config, secrets, updater)
}

/// `start` com o atualizador de fora: os testes passam um `fetch` em memoria, sem rede.
pub fn start_with(
    config: Config,
    secrets: Box<dyn SecretStore>,
    updater: crate::update::client::Updater,
) -> (HubHandle, std::thread::JoinHandle<()>) {
    let updater = std::sync::Arc::new(updater);
    let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel();
    let (snap_tx, snap_rx) = watch::channel(Snapshot {
        data_dir: config.data_dir.clone(),
        ..Snapshot::default()
    });
    let join = std::thread::spawn(move || {
        match tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .thread_name("nucleo")
            .build()
        {
            Ok(runtime) => {
                runtime.block_on(run::run(config, secrets, updater, cmd_rx, snap_tx));
                // Descartar o runtime espera todo `spawn_blocking`; um `ListModels` preso numa
                // conexao nao pode segurar a thread do nucleo depois do `Stopped`.
                runtime.shutdown_timeout(Duration::from_secs(2));
            }
            Err(e) => {
                snap_tx.send_modify(|s| {
                    s.status = Status::Failed(format!("nao foi possivel iniciar o runtime: {e}"));
                });
                while let Some(cmd) = cmd_rx.blocking_recv() {
                    if matches!(cmd, Command::Shutdown) {
                        break;
                    }
                }
                snap_tx.send_modify(|s| s.status = Status::Stopped);
            }
        }
    });
    (
        HubHandle {
            commands: cmd_tx,
            snapshot: snap_rx,
        },
        join,
    )
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;
    use crate::desktop::secret::FakeSecretStore;

    fn config(dir: &std::path::Path) -> Config {
        Config {
            data_dir: dir.to_path_buf(),
            https_port: 0,
            http_port: 0,
            // Loopback: o padrao (0.0.0.0) acenderia o alerta do Firewall a cada binario de teste.
            bind_ip: std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
        }
    }

    /// Espera o snapshot satisfazer `pred`, com prazo; devolve o snapshot que satisfez.
    fn wait_for(
        rx: &mut watch::Receiver<Snapshot>,
        limit: Duration,
        pred: impl FnMut(&Snapshot) -> bool,
    ) -> Snapshot {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        rt.block_on(async {
            // Folga: com ~1500 testes em paralelo o boot de varios hubs (certificados) disputa a CPU.
            tokio::time::timeout(limit * 6, rx.wait_for(pred))
                .await
                .expect("prazo esgotado esperando o snapshot")
                .expect("nucleo terminou antes")
                .clone()
        })
    }

    fn up(snap: &Snapshot) -> bool {
        matches!(snap.status, Status::Running | Status::NoNetwork)
    }

    #[test]
    fn sobe_pareia_revoga_e_desliga() {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let dir = tempfile::tempdir().unwrap();
        // Banco com dado antes de subir: o primeiro `Running` ja tem que trazer o dataset.
        {
            let store = crate::store::Store::open(&dir.path().join("hub.sqlite")).unwrap();
            store
                .apply_batch(
                    "01HZZZZZZZZZZZZZZZZZZZZZZA",
                    &[dashboard::tests::push_entry(
                        "transactions",
                        "01HZZZZZZZZZZZZZZZZZZZZZT1",
                        1000,
                        false,
                        dashboard::tests::tx(serde_json::json!(100)),
                    )],
                )
                .unwrap();
        }
        let (mut handle, join) = start(config(dir.path()), Box::new(FakeSecretStore::default()));

        let snap = wait_for(&mut handle.snapshot, Duration::from_secs(10), |s| {
            up(s) || matches!(s.status, Status::Failed(_))
        });
        assert!(up(&snap), "{:?}", snap.status);
        assert_eq!(snap.dashboard.alive_transactions().count(), 1);
        assert_eq!(snap.epoch.len(), 26);
        assert_ne!(snap.https_port, 0);
        assert_ne!(snap.http_port, 0);
        assert!(snap.devices.is_empty());
        assert!(dir.path().join("hub.sqlite").exists());
        assert!(dir.path().join("tls").join("ca.crt").exists());

        handle.commands.send(Command::IssuePairingToken).unwrap();
        let snap = wait_for(&mut handle.snapshot, Duration::from_secs(15), |s| {
            s.pairing.is_some()
        });
        let pairing = snap.pairing.unwrap();
        assert_eq!(pairing.token.len(), 6);
        assert!(pairing.qr_url.starts_with("http://"), "{}", pairing.qr_url);
        // A porta em que o hub de fato escuta: com `?https=0` o app recusaria o QR em silencio.
        assert!(
            pairing
                .qr_url
                .ends_with(&format!("/p/{}?https={}", pairing.token, snap.https_port)),
            "{}",
            pairing.qr_url
        );

        handle.commands.send(Command::CancelPairingToken).unwrap();
        let snap = wait_for(&mut handle.snapshot, Duration::from_secs(15), |s| {
            s.pairing.is_none()
        });
        assert!(up(&snap));

        handle
            .commands
            .send(Command::RemoveDevice {
                device_id: "inexistente".into(),
                erase: AreaSet::default(),
            })
            .unwrap();
        let snap = wait_for(&mut handle.snapshot, Duration::from_secs(15), |s| {
            s.activity.iter().any(|a| a.text.contains("inexistente"))
        });
        assert!(up(&snap));

        let started = Instant::now();
        handle.commands.send(Command::Shutdown).unwrap();
        wait_for(&mut handle.snapshot, Duration::from_secs(15), |s| {
            s.status == Status::Stopped
        });
        join.join().unwrap();
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    fn fake_updater(
        dir: &std::path::Path,
        dev: bool,
        calls: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    ) -> crate::update::client::Updater {
        use crate::update::client::{Checker, Updater};
        Updater {
            checker: Checker {
                api: "https://api.test/latest".into(),
                folder: dir.join("updates"),
                current: crate::update::release::Version::current(),
                public_key: None,
                can_install: true,
                fetch: Box::new(move |_, _| {
                    calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    Ok(br#"{"tag_name":"v0.0.1","assets":[]}"#.to_vec())
                }),
            },
            dev,
            fail_mark: None,
        }
    }

    fn count(calls: &std::sync::Arc<std::sync::atomic::AtomicUsize>) -> usize {
        calls.load(std::sync::atomic::Ordering::SeqCst)
    }

    #[test]
    fn automatica_desligada_nunca_chama_fetch_e_so_o_check_explicito_consulta() {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let dir = tempfile::tempdir().unwrap();
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (mut handle, join) = start_with(
            config(dir.path()),
            Box::new(FakeSecretStore::default()),
            fake_updater(dir.path(), false, calls.clone()),
        );
        wait_for(&mut handle.snapshot, Duration::from_secs(10), up);
        // Nunca ligada, e depois desligada de forma explicita: a primeira consulta automatica
        // (1 s nos testes) passaria bem dentro desta janela.
        std::thread::sleep(Duration::from_millis(2500));
        handle
            .commands
            .send(Command::Update(UpdateCommand::SetAuto(false)))
            .unwrap();
        std::thread::sleep(Duration::from_millis(2500));
        assert_eq!(count(&calls), 0);
        // O pedido explicito funciona mesmo desligada.
        handle
            .commands
            .send(Command::Update(UpdateCommand::Check))
            .unwrap();
        wait_for(&mut handle.snapshot, Duration::from_secs(10), |s| {
            s.update == snapshot::UpdateStatus::UpToDate
        });
        assert_eq!(count(&calls), 1);
        // E depois dele a automatica continua desligada: nada de reagendamento.
        std::thread::sleep(Duration::from_millis(2500));
        assert_eq!(count(&calls), 1);
        handle.commands.send(Command::Shutdown).unwrap();
        join.join().unwrap();
    }

    #[test]
    fn em_desenvolvimento_ligada_nunca_consulta_sozinha() {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let dir = tempfile::tempdir().unwrap();
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (mut handle, join) = start_with(
            config(dir.path()),
            Box::new(FakeSecretStore::default()),
            fake_updater(dir.path(), true, calls.clone()),
        );
        wait_for(&mut handle.snapshot, Duration::from_secs(10), up);
        handle
            .commands
            .send(Command::Update(UpdateCommand::SetAuto(true)))
            .unwrap();
        std::thread::sleep(Duration::from_millis(2500));
        assert_eq!(count(&calls), 0);
        handle
            .commands
            .send(Command::Update(UpdateCommand::Check))
            .unwrap();
        wait_for(&mut handle.snapshot, Duration::from_secs(10), |s| {
            s.update == snapshot::UpdateStatus::UpToDate
        });
        assert_eq!(count(&calls), 1);
        handle.commands.send(Command::Shutdown).unwrap();
        join.join().unwrap();
    }

    #[test]
    fn automatica_ligada_fora_de_dev_consulta_sozinha() {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let dir = tempfile::tempdir().unwrap();
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (mut handle, join) = start_with(
            config(dir.path()),
            Box::new(FakeSecretStore::default()),
            fake_updater(dir.path(), false, calls.clone()),
        );
        wait_for(&mut handle.snapshot, Duration::from_secs(10), up);
        handle
            .commands
            .send(Command::Update(UpdateCommand::SetAuto(true)))
            .unwrap();
        wait_for(&mut handle.snapshot, Duration::from_secs(15), |s| {
            s.update == snapshot::UpdateStatus::UpToDate
        });
        assert_eq!(count(&calls), 1);
        handle.commands.send(Command::Shutdown).unwrap();
        join.join().unwrap();
    }

    #[test]
    fn setauto_durante_boot_falho_sobrevive_ao_restart() {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let dir = tempfile::tempdir().unwrap();
        let cfg = config(dir.path());
        // Um diretorio no lugar do arquivo do banco faz o `Store::open` falhar.
        std::fs::create_dir_all(cfg.db_path()).unwrap();
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (mut handle, join) = start_with(
            cfg.clone(),
            Box::new(FakeSecretStore::default()),
            fake_updater(dir.path(), false, calls.clone()),
        );
        wait_for(&mut handle.snapshot, Duration::from_secs(10), |s| {
            matches!(s.status, Status::Failed(_))
        });
        handle
            .commands
            .send(Command::Update(UpdateCommand::SetAuto(true)))
            .unwrap();
        std::fs::remove_dir_all(cfg.db_path()).unwrap();
        handle.commands.send(Command::Restart).unwrap();
        wait_for(&mut handle.snapshot, Duration::from_secs(10), up);
        wait_for(&mut handle.snapshot, Duration::from_secs(15), |s| {
            s.update == snapshot::UpdateStatus::UpToDate
        });
        assert_eq!(count(&calls), 1);
        handle.commands.send(Command::Shutdown).unwrap();
        join.join().unwrap();
    }

    // --- desconectar aparelho: apagar dados por area ---

    use crate::store::Store;
    use crate::store::erase::Area;

    const A: &str = "01HZZZZZZZZZZZZZZZZZZZZZZA";
    const B: &str = "01HZZZZZZZZZZZZZZZZZZZZZZB";
    const GONE: &str = "01HZZZZZZZZZZZZZZZZZZZZZZC";
    const T1: &str = "2026-10-01T18:00:00Z";

    fn id(prefix: &str, n: u32) -> String {
        format!("{:Z<21}{prefix}{n:03}", "01H")
    }

    fn push(store: &Store, origin: &str, table: &str, row_id: &str, extra: serde_json::Value) {
        // `push_entry` carimba com o aparelho A; o HLC de cada linha leva o sufixo do `origin`
        // pedido (o criterio provisorio exige os dois).
        let mut entry = dashboard::tests::push_entry(table, row_id, 1000, false, extra);
        if let Some(row) = entry.row.as_object_mut() {
            row.insert(
                "updatedAt".into(),
                serde_json::json!(format!("{:013}-0000-{origin}", 1000)),
            );
        }
        store.apply_batch(origin, &[entry]).unwrap();
    }

    /// Banco com A e B ativos e GONE ja removido (revogado), cada um com dados.
    fn seed(dir: &std::path::Path) {
        use serde_json::json;
        let store = Store::open(&dir.join("hub.sqlite")).unwrap();
        store
            .upsert_device(A, "Pixel da Ana", &"a".repeat(64), None, T1)
            .unwrap();
        store
            .upsert_device(B, "iPhone do Bia", &"b".repeat(64), None, T1)
            .unwrap();
        store
            .upsert_device(GONE, "Moto antigo", &"c".repeat(64), None, T1)
            .unwrap();
        for n in 1..=2 {
            push(
                &store,
                A,
                "transactions",
                &id("TX", n),
                dashboard::tests::tx(json!(100)),
            );
        }
        push(
            &store,
            B,
            "transactions",
            &id("TY", 1),
            dashboard::tests::tx(json!(50)),
        );
        push(
            &store,
            A,
            "budgets",
            &id("BG", 1),
            json!({ "categoryId": id("CA", 1), "limitMinor": 5000 }),
        );
        push(
            &store,
            A,
            "reserves",
            &id("RE", 1),
            json!({ "kind": "goal", "name": "Viagem", "icon": "plane", "color": "sky" }),
        );
        push(
            &store,
            A,
            "reserveMovements",
            &id("MV", 1),
            json!({ "reserveId": id("RE", 1), "amountMinor": 5000, "occurredOn": "2026-09-06" }),
        );
        push(
            &store,
            GONE,
            "transactions",
            &id("TZ", 1),
            dashboard::tests::tx(json!(70)),
        );
        store.revoke_device(GONE, T1).unwrap();
    }

    fn run_hub(dir: &std::path::Path) -> (HubHandle, std::thread::JoinHandle<()>, Snapshot) {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let (mut handle, join) = start(config(dir), Box::new(FakeSecretStore::default()));
        let snap = wait_for(&mut handle.snapshot, Duration::from_secs(10), |s| {
            up(s) || matches!(s.status, Status::Failed(_))
        });
        assert!(up(&snap), "{:?}", snap.status);
        (handle, join, snap)
    }

    fn stop(mut handle: HubHandle, join: std::thread::JoinHandle<()>) {
        handle.commands.send(Command::Shutdown).unwrap();
        wait_for(&mut handle.snapshot, Duration::from_secs(15), |s| {
            s.status == Status::Stopped
        });
        join.join().unwrap();
    }

    // --- parar, ligar e tentar de novo ---

    fn off(snap: &Snapshot) -> bool {
        snap.status == Status::Off
    }

    /// `GET /v1/info` por HTTPS confiando so na CA do hub: prova que o listener TLS atende de
    /// verdade (handshake + rota), nao apenas que a porta aceita TCP.
    fn https_info_status(data_dir: &std::path::Path, port: u16) -> Result<u16, String> {
        https_get_status(data_dir, port, "/v1/info", None)
    }

    /// GET por HTTPS confiando so na CA do hub, com `Authorization: Bearer` opcional.
    fn https_get_status(
        data_dir: &std::path::Path,
        port: u16,
        path: &str,
        bearer: Option<&str>,
    ) -> Result<u16, String> {
        let pem = std::fs::read(data_dir.join("tls").join("ca.crt")).map_err(|e| e.to_string())?;
        let ca = ureq::tls::Certificate::from_pem(&pem).map_err(|e| e.to_string())?;
        let tls = ureq::tls::TlsConfig::builder()
            .root_certs(ureq::tls::RootCerts::new_with_certs(&[ca]))
            .build();
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .tls_config(tls)
            .proxy(None)
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(10)))
            .build()
            .into();
        let mut req = agent.get(format!("https://localhost:{port}{path}"));
        if let Some(key) = bearer {
            req = req.header("Authorization", format!("Bearer {key}"));
        }
        req.call()
            .map(|r| r.status().as_u16())
            .map_err(|e| e.to_string())
    }

    #[test]
    fn parar_libera_a_porta_e_ligar_de_novo_aceita_conexao() {
        let dir = tempfile::tempdir().unwrap();
        // Aparelho pareado antes de subir: depois de religar, a chave dele precisa continuar
        // valendo (mesmo banco, mesmas chaves), o que `/v1/info` publico nao prova.
        let key = "chave-de-teste-do-aparelho";
        {
            let store = crate::store::Store::open(&dir.path().join("hub.sqlite")).unwrap();
            store
                .upsert_device(
                    "01HZZZZZZZZZZZZZZZZZZZZZD1",
                    "Aparelho de teste",
                    &crate::pairing::key::hash_key(key),
                    None,
                    "2026-01-01T00:00:00Z",
                )
                .unwrap();
        }
        let (mut handle, join, snap) = run_hub(dir.path());
        let http_addr = std::net::SocketAddr::from(([127, 0, 0, 1], snap.http_port));
        let https_addr = std::net::SocketAddr::from(([127, 0, 0, 1], snap.https_port));
        assert!(std::net::TcpStream::connect(http_addr).is_ok());
        assert_eq!(https_info_status(dir.path(), snap.https_port), Ok(200));
        assert_eq!(
            https_get_status(dir.path(), snap.https_port, "/v1/me", Some(key)),
            Ok(200)
        );

        handle.commands.send(Command::StopServer).unwrap();
        let snap = wait_for(&mut handle.snapshot, Duration::from_secs(15), off);
        assert_eq!(snap.epoch.len(), 26, "banco e epoca seguem de pe");
        // As DUAS portas fecharam de verdade: ninguem atende e da para ocupa-las.
        assert!(std::net::TcpStream::connect(http_addr).is_err());
        assert!(std::net::TcpStream::connect(https_addr).is_err());
        assert!(std::net::TcpListener::bind(http_addr).is_ok());
        assert!(std::net::TcpListener::bind(https_addr).is_ok());

        // Com o servidor parado emitir codigo nao faz nada (ninguem alcanca a porta).
        handle.commands.send(Command::IssuePairingToken).unwrap();
        handle.commands.send(Command::StartServer).unwrap();
        let snap = wait_for(&mut handle.snapshot, Duration::from_secs(15), up);
        assert!(
            snap.pairing.is_none(),
            "codigo da sessao anterior nao sobrevive"
        );
        let http_addr = std::net::SocketAddr::from(([127, 0, 0, 1], snap.http_port));
        assert!(std::net::TcpStream::connect(http_addr).is_ok());
        // O HTTPS volta a atender (handshake com a CA + rota publica do protocolo de sync).
        assert_eq!(https_info_status(dir.path(), snap.https_port), Ok(200));
        // Rota autenticada: o router religado usa o mesmo banco e as mesmas chaves.
        assert_eq!(
            https_get_status(dir.path(), snap.https_port, "/v1/me", Some(key)),
            Ok(200)
        );
        assert_eq!(
            https_get_status(dir.path(), snap.https_port, "/v1/me", Some("chave-errada")),
            Ok(401)
        );
        handle.commands.send(Command::IssuePairingToken).unwrap();
        wait_for(&mut handle.snapshot, Duration::from_secs(15), |s| {
            s.pairing.is_some()
        });
        stop(handle, join);
    }

    #[test]
    fn parar_duas_vezes_e_ligar_com_o_servidor_de_pe_nao_fazem_nada() {
        let dir = tempfile::tempdir().unwrap();
        let (mut handle, join, before) = run_hub(dir.path());
        let count =
            |snap: &Snapshot, text: &str| snap.activity.iter().filter(|a| a.text == text).count();
        let ligado_antes = count(&before, "Hub ligado");
        let desligado_antes = count(&before, "Hub desligado");
        handle.commands.send(Command::StartServer).unwrap();
        handle.commands.send(Command::StopServer).unwrap();
        handle.commands.send(Command::StopServer).unwrap();
        // Sentinela com efeito observavel: o StartServer final religa o servidor, e so entao o
        // `up` prova que os dois Stop (e o Start de pe) ja foram processados, na ordem.
        // O `up` do snapshot atual ainda vale ate o primeiro Stop ser processado: espera o `off`
        // antes, para o proximo `up` ser o do religar.
        wait_for(&mut handle.snapshot, Duration::from_secs(15), off);
        handle.commands.send(Command::StartServer).unwrap();
        let snap = wait_for(&mut handle.snapshot, Duration::from_secs(15), up);
        assert_eq!(
            count(&snap, "Hub desligado"),
            desligado_antes + 1,
            "segundo StopServer nao duplica"
        );
        assert_eq!(
            count(&snap, "Hub ligado"),
            ligado_antes + 1,
            "StartServer de pe nao religa; so o ultimo liga"
        );
        // As portas podem mudar: o religar final pede portas efemeras de novo. O que importa e
        // que o servidor voltou de pe, com as duas portas atendendo.
        assert!(
            std::net::TcpStream::connect(std::net::SocketAddr::from((
                [127, 0, 0, 1],
                snap.http_port
            )))
            .is_ok()
        );
        stop(handle, join);
    }

    #[test]
    fn restart_depois_de_failed_sobe_quando_a_porta_libera() {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let dir = tempfile::tempdir().unwrap();
        // Porta ocupada por este teste: o boot cai em `Failed("Porta N em uso")`.
        let squatter = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = squatter.local_addr().unwrap().port();
        let mut cfg = config(dir.path());
        cfg.https_port = port;
        let (mut handle, join) = start(cfg, Box::new(FakeSecretStore::default()));
        let snap = wait_for(&mut handle.snapshot, Duration::from_secs(15), |s| {
            matches!(s.status, Status::Failed(_))
        });
        assert_eq!(snap.status, Status::Failed(format!("Porta {port} em uso")));

        // Ainda ocupada: tentar de novo falha de novo (cada tentativa deixa uma entrada de erro
        // no log) e o nucleo continua respondendo.
        let erros = |s: &Snapshot| {
            s.activity
                .iter()
                .filter(|a| a.text == format!("Porta {port} em uso"))
                .count()
        };
        let antes = erros(&snap);
        handle.commands.send(Command::Restart).unwrap();
        let snap = wait_for(&mut handle.snapshot, Duration::from_secs(15), |s| {
            erros(s) > antes
        });
        assert!(matches!(snap.status, Status::Failed(_)));

        drop(squatter);
        handle.commands.send(Command::Restart).unwrap();
        let snap = wait_for(&mut handle.snapshot, Duration::from_secs(15), up);
        assert_eq!(snap.https_port, port);
        stop(handle, join);
    }

    fn view<'a>(snap: &'a Snapshot, id: &str) -> &'a snapshot::DeviceView {
        snap.devices.iter().find(|d| d.device_id == id).unwrap()
    }

    #[test]
    fn aparelho_removido_com_dados_e_orfao_na_primeira_abertura_e_em_toda_abertura() {
        let dir = tempfile::tempdir().unwrap();
        seed(dir.path());
        let (handle, join, snap) = run_hub(dir.path());
        let gone = view(&snap, GONE);
        assert!(gone.is_orphan(), "migracao deixa data_kept_at = NULL");
        assert_eq!(gone.data.transactions, 1);
        assert!(!view(&snap, A).is_orphan(), "ativo nunca e orfao");
        stop(handle, join);
        // Segunda abertura sem decidir: mesmo resultado, nada foi gravado.
        let (handle, join, snap) = run_hub(dir.path());
        assert!(view(&snap, GONE).is_orphan());
        stop(handle, join);
    }

    #[test]
    fn manter_tudo_tira_o_orfao_e_continua_assim_na_reabertura() {
        let dir = tempfile::tempdir().unwrap();
        seed(dir.path());
        let (mut handle, join, snap) = run_hub(dir.path());
        let before = snap.dashboard.alive_transactions().count();
        handle
            .commands
            .send(Command::KeepDeviceData(GONE.into()))
            .unwrap();
        let snap = wait_for(&mut handle.snapshot, Duration::from_secs(15), |s| {
            s.devices.iter().any(|d| d.device_id == GONE && d.data_kept)
        });
        assert!(!view(&snap, GONE).is_orphan());
        assert_eq!(
            snap.dashboard.alive_transactions().count(),
            before,
            "manter nao muda total"
        );
        stop(handle, join);
        let (handle, join, snap) = run_hub(dir.path());
        assert!(!view(&snap, GONE).is_orphan());
        stop(handle, join);
    }

    #[test]
    fn apagar_dados_de_removido_nao_mexe_na_revogacao_e_o_dashboard_perde_os_itens() {
        let dir = tempfile::tempdir().unwrap();
        seed(dir.path());
        let (mut handle, join, snap) = run_hub(dir.path());
        assert_eq!(snap.dashboard.alive_transactions().count(), 4);
        handle
            .commands
            .send(Command::EraseDeviceData {
                device_id: GONE.into(),
                areas: AreaSet::all(),
            })
            .unwrap();
        let snap = wait_for(&mut handle.snapshot, Duration::from_secs(15), |s| {
            s.dashboard.alive_transactions().count() == 3
        });
        let gone = view(&snap, GONE);
        assert!(gone.revoked, "apagar nao reativa nem muda a revogacao");
        assert!(!gone.is_orphan());
        assert_eq!(gone.data, Default::default());
        stop(handle, join);
    }

    #[test]
    fn remover_com_subconjunto_de_areas_apaga_so_elas_e_o_dashboard_nao_diverge_do_banco() {
        let dir = tempfile::tempdir().unwrap();
        seed(dir.path());
        let (mut handle, join, snap) = run_hub(dir.path());
        assert_eq!(view(&snap, A).data.transactions, 2);
        assert_eq!(snap.dashboard.alive_budgets().count(), 1);
        handle
            .commands
            .send(Command::RemoveDevice {
                device_id: A.into(),
                erase: [Area::Transactions, Area::Reserves].into_iter().collect(),
            })
            .unwrap();
        let snap = wait_for(&mut handle.snapshot, Duration::from_secs(15), |s| {
            s.dashboard.alive_transactions().count() == 2
        });
        let a = view(&snap, A);
        assert!(a.revoked);
        // Metas ficaram: o aparelho segue pendente (orfao) so por elas.
        assert!(a.is_orphan());
        assert_eq!((a.data.transactions, a.data.budgets), (0, 1));
        assert_eq!(snap.dashboard.alive_budgets().count(), 1);
        assert_eq!(snap.dashboard.alive_reserve_movements().count(), 0);
        assert_eq!(snap.dashboard.reserve_count(), 0);
        assert!(
            snap.activity.iter().any(|e| e.text
                == "Removido: Pixel da Ana; apagado: 2 lançamentos, 1 reserva e 1 movimento"),
            "{:?}",
            snap.activity.iter().map(|e| &e.text).collect::<Vec<_>>()
        );
        let live = |s: &Snapshot| -> Vec<String> {
            let mut ids: Vec<String> = s
                .dashboard
                .alive_transactions()
                .map(|t| t.id.clone())
                .collect();
            ids.sort();
            ids
        };
        let shown = live(&snap);
        stop(handle, join);

        // O que a janela mostra e o que um dashboard novo le do banco: sem divergencia.
        let store = std::sync::Arc::new(Store::open(&dir.path().join("hub.sqlite")).unwrap());
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let mut fresh = dashboard::DashboardState::default();
        rt.block_on(fresh.refresh(&store, std::time::SystemTime::UNIX_EPOCH))
            .unwrap();
        assert_eq!(
            shown,
            live(&Snapshot {
                dashboard: fresh.dataset.clone(),
                ..Snapshot::default()
            })
        );
    }

    #[test]
    fn remover_sem_areas_deixa_o_dataset_igual_e_mantem_os_dados() {
        let dir = tempfile::tempdir().unwrap();
        seed(dir.path());
        let (mut handle, join, snap) = run_hub(dir.path());
        handle
            .commands
            .send(Command::RemoveDevice {
                device_id: A.into(),
                erase: AreaSet::default(),
            })
            .unwrap();
        let after = wait_for(&mut handle.snapshot, Duration::from_secs(15), |s| {
            s.devices.iter().any(|d| d.device_id == A && d.revoked)
        });
        assert!(std::sync::Arc::ptr_eq(&snap.dashboard, &after.dashboard));
        assert!(view(&after, A).data_kept);
        assert!(!view(&after, A).is_orphan());
        stop(handle, join);
    }

    #[test]
    fn assistente_grava_config_e_publica_no_snapshot_sem_rede() {
        use crate::assistant::settings::{ProviderChoice, Settings};
        use crate::dashboard::contract::Book;

        let dir = tempfile::tempdir().unwrap();
        let (mut handle, join, before) = run_hub(dir.path());
        assert_eq!(before.assistant.settings, Settings::default());

        // Sem provedor nenhum o envio nao tem para onde ir: nada sai da maquina e nao ha job.
        let cmd = |c| handle.commands.send(Command::Assistant(c)).unwrap();
        cmd(AssistantCommand::NewConversation {
            book: Book::Personal,
            title: "t".into(),
            envelope: "ENV".into(),
        });
        cmd(AssistantCommand::Resend);
        let snap = wait_for(&mut handle.snapshot, Duration::from_secs(15), |s| {
            s.assistant.open.is_some()
        });
        assert_eq!(snap.assistant.conversations.len(), 1);
        assert!(!snap.assistant.busy);

        let settings = Settings {
            provider: ProviderChoice::Local,
            ..Settings::default()
        };
        handle
            .commands
            .send(Command::Assistant(AssistantCommand::Configure {
                settings: settings.clone(),
                key: None,
            }))
            .unwrap();
        let snap = wait_for(&mut handle.snapshot, Duration::from_secs(15), |s| {
            s.assistant.settings == settings
        });
        assert!(!snap.assistant.busy);
        // O dataset nao foi recriado: a UI so reconstroi as telas quando o `Arc` muda.
        assert!(std::sync::Arc::ptr_eq(&before.dashboard, &snap.dashboard));
        assert_eq!(Settings::load(dir.path()), settings);
        stop(handle, join);
    }

    #[test]
    fn nuvem_sem_aprovar_a_previa_nao_envia_nada() {
        use crate::assistant::settings::{ProviderChoice, Settings};
        use crate::dashboard::contract::Book;

        let dir = tempfile::tempdir().unwrap();
        let (mut handle, join, _) = run_hub(dir.path());
        let mut settings = Settings {
            provider: ProviderChoice::Cloud,
            ..Settings::default()
        };
        settings.cloud.enabled = true;
        let send = |c| handle.commands.send(Command::Assistant(c)).unwrap();
        send(AssistantCommand::Configure {
            settings,
            key: Some(crate::assistant::secret::Secret::new("sk-or-teste".into())),
        });
        send(AssistantCommand::NewConversation {
            book: Book::Personal,
            title: "t".into(),
            envelope: "ENV".into(),
        });
        send(AssistantCommand::Resend);
        send(AssistantCommand::Send("e agora?".into()));
        // As duas perguntas ficam na conversa, mas nenhum job saiu: sem rede e sem `busy`.
        let snap = wait_for(&mut handle.snapshot, Duration::from_secs(15), |s| {
            s.assistant
                .open
                .as_ref()
                .is_some_and(|o| o.messages.len() == 2)
        });
        assert!(!snap.assistant.busy);
        assert!(snap.assistant.open.as_ref().unwrap().needs_cloud_consent);
        stop(handle, join);
    }

    #[test]
    fn diretorio_invalido_falha_e_ainda_desliga() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("arquivo");
        std::fs::write(&file, "nao sou diretorio").unwrap();
        let (mut handle, join) = start(config(&file), Box::new(FakeSecretStore::default()));

        let snap = wait_for(&mut handle.snapshot, Duration::from_secs(10), |s| {
            matches!(s.status, Status::Failed(_))
        });
        let Status::Failed(msg) = snap.status else {
            unreachable!()
        };
        assert!(!msg.is_empty());

        handle.commands.send(Command::Shutdown).unwrap();
        wait_for(&mut handle.snapshot, Duration::from_secs(15), |s| {
            s.status == Status::Stopped
        });
        join.join().unwrap();
    }
}
