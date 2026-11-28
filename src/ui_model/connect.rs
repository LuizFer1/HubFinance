//! Fluxo "Conectar um celular" e os enderecos do hub, sem toolkit: o estado dos tres passos, os
//! textos de cada sistema e as URLs que a pessoa digita ou abre no celular. Moram aqui, e nao na
//! tela, para a interface nova e os testes usarem as mesmas decisoes.

use std::time::SystemTime;

use ::time::{OffsetDateTime, UtcOffset};

use crate::dashboard::periods::{month_short, relative_secs};
use crate::hub::snapshot::{Snapshot, Status};
use crate::ui_model::app::{App, Screen};
use crate::ui_model::time;

/// Nucleo no ar (com ou sem rede local): o unico estado em que da para gerar codigo.
pub fn is_up(snap: &Snapshot) -> bool {
    matches!(snap.status, Status::Running | Status::NoNetwork)
}

/// `https://<ip>:<porta>`: o que se digita no app. Sem rede, nada.
pub fn hub_url(snap: &Snapshot) -> Option<String> {
    snap.addresses
        .first()
        .map(|ip| format!("https://{ip}:{}", snap.https_port))
}

/// A pagina do guia na porta HTTP, com o botao "Baixar certificado": e o que o passo 2 manda
/// abrir no celular (o link direto do `.crt` pularia as instrucoes da propria pagina).
pub fn guide_url(snap: &Snapshot) -> Option<String> {
    snap.addresses
        .first()
        .map(|ip| format!("http://{ip}:{}", snap.http_port))
}

// ---- o fluxo na tela ----

/// Sem aparelho ativo e com o nucleo no ar: o fluxo ocupa a tela, sem modal. No `Starting` a
/// lista ainda vem vazia do snapshot inicial, e o fluxo piscaria no boot de quem ja tem celular.
///
/// Conta pelo snapshot, e nao pela lista visivel: o aparelho com remocao pendente ainda conta.
/// Senao o fluxo tomaria a tela durante o "Desfazer", e desfazer o esconderia de novo com o
/// codigo do passo 3 valendo. O fluxo so substitui a lista depois que a remocao sai.
pub fn in_screen_case(app: &App) -> bool {
    is_up(&app.snapshot) && app.snapshot.devices.iter().all(|d| d.revoked)
}

/// O fluxo esta na tela, no lugar da lista?
pub fn shows_in_screen_flow(app: &App) -> bool {
    app.screen == Screen::Connection
        && in_screen_case(app)
        && !app.connect.as_ref().is_some_and(|f| f.modal)
}

/// O dialogo "Conectar um celular" esta aberto? E o que o Esc fecha e o que bloqueia os
/// atalhos por baixo do scrim. Com o hub em falha (`shell::failure`, o mesmo criterio da casca)
/// nao: o card de falha toma a tela, e um dialogo de pareamento por cima dele pediria um codigo
/// que ninguem emite.
pub fn dialog_open(app: &App) -> bool {
    app.screen == Screen::Connection
        && app.connect.as_ref().is_some_and(|f| f.modal)
        && super::shell::failure(app).is_none()
}

/// Os tres passos do "Conectar um celular", na ordem em que a pessoa os faz.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ConnectStep {
    #[default]
    WiFi,
    Certificate,
    Pair,
}

impl ConnectStep {
    pub const TOTAL: usize = 3;

    /// Posicao a partir de 0 (o `progress_steps` e o "passo N de 3").
    pub fn index(self) -> usize {
        match self {
            ConnectStep::WiFi => 0,
            ConnectStep::Certificate => 1,
            ConnectStep::Pair => 2,
        }
    }

    pub fn next(self) -> Option<ConnectStep> {
        match self {
            ConnectStep::WiFi => Some(ConnectStep::Certificate),
            ConnectStep::Certificate => Some(ConnectStep::Pair),
            ConnectStep::Pair => None,
        }
    }

    pub fn back(self) -> Option<ConnectStep> {
        match self {
            ConnectStep::WiFi => None,
            ConnectStep::Certificate => Some(ConnectStep::WiFi),
            ConnectStep::Pair => Some(ConnectStep::Certificate),
        }
    }

    fn label(self) -> &'static str {
        match self {
            ConnectStep::WiFi => "Wi-Fi",
            ConnectStep::Certificate => "Certificado",
            ConnectStep::Pair => "Parear",
        }
    }
}

/// O sistema do celular, para os passos do certificado.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PhoneOs {
    #[default]
    Android,
    Iphone,
}

/// Estado do fluxo. `modal` e explicito, e nao deduzido da contagem de aparelhos: senao o fluxo
/// em tela no passo 3 viraria dialogo no instante em que um aparelho volta pelo "Desfazer".
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ConnectFlow {
    pub step: ConnectStep,
    pub os: PhoneOs,
    pub modal: bool,
}

impl ConnectFlow {
    pub fn new(modal: bool) -> ConnectFlow {
        ConnectFlow {
            modal,
            ..ConnectFlow::default()
        }
    }
}

/// Passos do certificado de cada sistema, do guia que o hub ja servia (`ca_http::guide_html`).
/// O "abra o app e leia o QR" que fechava cada guia saiu: agora e o passo 3 do fluxo.
pub fn certificate_steps(os: PhoneOs) -> &'static [&'static str] {
    match os {
        PhoneOs::Android => &[
            "No celular, abra o endereço abaixo e toque em Baixar certificado.",
            "Configurações → Segurança → Criptografia e credenciais → Instalar um certificado → \
             Certificado de CA → Instalar mesmo assim → escolha HubFinance-CA.crt.",
        ],
        PhoneOs::Iphone => &[
            "No Safari, abra o endereço abaixo e toque em Baixar certificado → Permitir.",
            "Ajustes → Geral → VPN e Gerenciamento de Dispositivo → HubFinance CA → Instalar.",
            "Ajustes → Geral → Sobre → Ajustes de Confiança de Certificado → ative HubFinance CA.",
        ],
    }
}

/// Passos do pareamento, na ordem certa: primeiro abrir a tela do app, depois ler o QR (antes o
/// "Ajustes → Sincronizar" vinha depois do passo que ja mandava digitar o codigo).
pub const PAIR_STEPS: [&str; 2] = [
    "No app, toque em Ajustes → Sincronizar com o hub.",
    "Aponte a câmera para o QR code ou digite o endereço e o código no app.",
];

/// "Certificado, passo 2 de 3".
pub fn step_caption(step: ConnectStep) -> String {
    format!(
        "{}, passo {} de {}",
        step.label(),
        step.index() + 1,
        ConnectStep::TOTAL
    )
}

// ---- tela Conexao (pareamento fixo) ----

/// Os tres estados do cartao "Parear um aparelho" (artboards Conexao e Estados).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PairingState {
    /// "Antes de gerar": nenhum codigo ainda nesta visita.
    Idle,
    /// QR, codigo e contagem regressiva.
    Active,
    /// O codigo existiu e venceu: pede um novo.
    Expired,
}

/// `now` entra por parametro: o nucleo so limpa o codigo no proximo tique, e a tela nao pode
/// mostrar "Expira em 0:00" nem um QR que o hub ja recusaria nesse intervalo.
pub fn pairing_state(app: &App, now: SystemTime) -> PairingState {
    match &app.snapshot.pairing {
        Some(p) if now < p.expires_at => PairingState::Active,
        Some(_) => PairingState::Expired,
        None if app.pairing_last.is_some() => PairingState::Expired,
        None => PairingState::Idle,
    }
}

/// "4:32": minutos e segundos que faltam (arredonda para cima, para nao mostrar 0:00 com o
/// codigo ainda valendo).
pub fn expires_label(expires_at: SystemTime, now: SystemTime) -> String {
    let left = expires_at.duration_since(now).unwrap_or_default();
    let secs = left.as_secs() + u64::from(left.subsec_nanos() > 0);
    format!("{}:{:02}", secs / 60, secs % 60)
}

/// "483 921": o codigo em dois grupos de tres (mais facil de ler e digitar no celular).
pub fn code_groups(display: &str) -> String {
    let digits: Vec<char> = display.chars().filter(|c| !c.is_whitespace()).collect();
    if digits.len() != 6 {
        return display.to_string();
    }
    let (a, b) = digits.split_at(3);
    format!(
        "{} {}",
        a.iter().collect::<String>(),
        b.iter().collect::<String>()
    )
}

/// Linha "Certificado do hub": o design mostra o comeco e o fim da impressao digital; a inteira
/// vai no "Copiar". `None` sem a CA (hub ainda subindo).
pub fn fingerprint_label(fingerprint: Option<&str>) -> Option<String> {
    let fp = fingerprint?;
    let parts: Vec<&str> = fp.split(':').collect();
    if parts.len() < 5 {
        return Some(format!("SHA-256 · {fp}"));
    }
    Some(format!(
        "SHA-256 · {}:{}:…:{}:{}",
        parts[0],
        parts[1],
        parts[parts.len() - 2],
        parts[parts.len() - 1]
    ))
}

/// "sync há 4 min" e se merece atencao (sem sincronizar ha 3 dias ou mais, como o "12 dias" do
/// design). Sem nenhum contato: "ainda não sincronizou".
pub fn sync_label(last_seen_at: Option<&str>, now: OffsetDateTime) -> (String, bool) {
    match last_seen_at.and_then(time::parse) {
        Some(t) => {
            let secs = (now - t).whole_seconds();
            (format!("sync {}", relative_secs(secs)), secs >= 3 * 86_400)
        }
        None => ("ainda não sincronizou".to_string(), false),
    }
}

/// Hora da linha de atividade no fuso local: "15:32", "ontem 22:10" ou "25 nov 14:32".
pub fn activity_time(at: SystemTime, now: SystemTime, offset: UtcOffset) -> String {
    let at = OffsetDateTime::from(at).to_offset(offset);
    let today = OffsetDateTime::from(now).to_offset(offset).date();
    let clock = time::format_time(at, offset);
    if at.date() == today {
        clock
    } else if today.previous_day() == Some(at.date()) {
        format!("ontem {clock}")
    } else {
        let month = month_short(&format!("{:04}-{:02}", at.year(), u8::from(at.month())));
        format!("{} {month} {clock}", at.day())
    }
}

/// Quantas entradas a tela mostra (o snapshot guarda 50).
pub const ACTIVITY_SHOWN: usize = 20;

#[cfg(test)]
mod tests {
    use std::net::Ipv4Addr;

    use super::*;

    #[test]
    fn enderecos_so_com_rede() {
        let mut snap = Snapshot {
            https_port: 7777,
            http_port: 7778,
            ..Snapshot::default()
        };
        assert_eq!(hub_url(&snap), None);
        assert_eq!(guide_url(&snap), None);
        snap.addresses = vec![Ipv4Addr::new(192, 168, 0, 12)];
        assert_eq!(hub_url(&snap).as_deref(), Some("https://192.168.0.12:7777"));
        assert_eq!(
            guide_url(&snap).as_deref(),
            Some("http://192.168.0.12:7778")
        );
    }

    #[test]
    fn passos_andam_de_um_em_um_e_param_nas_pontas() {
        let flow = ConnectFlow::new(true);
        assert_eq!(flow.step, ConnectStep::WiFi);
        assert_eq!(flow.os, PhoneOs::Android);
        assert_eq!(ConnectStep::WiFi.back(), None);
        assert_eq!(ConnectStep::WiFi.next(), Some(ConnectStep::Certificate));
        assert_eq!(ConnectStep::Certificate.next(), Some(ConnectStep::Pair));
        assert_eq!(ConnectStep::Pair.next(), None);
        assert_eq!(ConnectStep::Pair.back(), Some(ConnectStep::Certificate));
        assert_eq!(step_caption(ConnectStep::WiFi), "Wi-Fi, passo 1 de 3");
        assert_eq!(
            step_caption(ConnectStep::Certificate),
            "Certificado, passo 2 de 3"
        );
        assert_eq!(step_caption(ConnectStep::Pair), "Parear, passo 3 de 3");
    }

    #[test]
    fn passos_do_certificado_por_sistema_sem_o_passo_do_qr() {
        let android = certificate_steps(PhoneOs::Android);
        let iphone = certificate_steps(PhoneOs::Iphone);
        assert_eq!(android.len(), 2);
        assert_eq!(iphone.len(), 3);
        assert!(android[1].contains("HubFinance-CA.crt"));
        assert!(iphone[0].starts_with("No Safari"));
        assert!(iphone[2].contains("Confiança"));
        // Ler o QR e o passo 3 do fluxo; os guias nao o repetem mais.
        for line in android.iter().chain(iphone) {
            assert!(!line.contains("QR"), "{line}");
        }
        // Abrir a tela de sincronizar vem antes de ler o QR ou digitar o codigo.
        assert!(PAIR_STEPS[0].contains("Sincronizar com o hub"));
        assert!(PAIR_STEPS[1].contains("QR"));
    }

    fn running(devices: Vec<crate::hub::snapshot::DeviceView>) -> Snapshot {
        Snapshot {
            status: crate::hub::snapshot::Status::Running,
            addresses: vec![Ipv4Addr::new(192, 168, 0, 12)],
            https_port: 7777,
            http_port: 7778,
            devices,
            ..Snapshot::default()
        }
    }

    fn device(id: &str) -> crate::hub::snapshot::DeviceView {
        crate::hub::snapshot::DeviceView {
            device_id: id.into(),
            name: "Pixel 8".into(),
            paired_at: "2026-10-03T10:00:00Z".into(),
            ..crate::hub::snapshot::DeviceView::default()
        }
    }

    #[test]
    fn sem_aparelho_o_fluxo_ocupa_a_tela_e_com_aparelho_vira_dialogo() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _rx, _tx) =
            crate::ui_model::app::tests::app_with(running(vec![]), dir.path().to_path_buf());
        app.refresh_people();
        app.screen = Screen::Connection;
        assert!(shows_in_screen_flow(&app));
        assert!(!dialog_open(&app));

        // No boot (`Starting`) a lista vazia ainda nao quer dizer nada.
        app.snapshot.status = Status::Starting;
        assert!(!shows_in_screen_flow(&app));

        app.snapshot = running(vec![device("D1")]);
        app.refresh_people();
        assert!(!shows_in_screen_flow(&app));
        app.connect = Some(ConnectFlow::new(true));
        assert!(dialog_open(&app));
        // Em outra tela o dialogo nao aparece.
        app.screen = Screen::Dashboard;
        assert!(!dialog_open(&app));
    }

    #[test]
    fn pareamento_tem_tres_estados() {
        use crate::hub::snapshot::PairingView;
        use std::time::Duration;

        let dir = tempfile::tempdir().unwrap();
        let (mut app, _rx, _tx) =
            crate::ui_model::app::tests::app_with(running(vec![]), dir.path().to_path_buf());
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
        // Antes de gerar.
        assert_eq!(pairing_state(&app, now), PairingState::Idle);
        // Ativo.
        app.snapshot.pairing = Some(PairingView {
            token: "483921".into(),
            display: "483 921".into(),
            expires_at: now + Duration::from_secs(272),
            qr_url: "http://192.168.0.12:7778/p/483921".into(),
        });
        assert_eq!(pairing_state(&app, now), PairingState::Active);
        // Venceu e o nucleo ainda nao limpou: ja e "expirado".
        assert_eq!(
            pairing_state(&app, now + Duration::from_secs(272)),
            PairingState::Expired
        );
        // O nucleo limpou o codigo que a tela viu: expirado, nao "antes de gerar".
        app.snapshot.pairing = None;
        app.pairing_last = Some("483 921".into());
        assert_eq!(pairing_state(&app, now), PairingState::Expired);
    }

    #[test]
    fn contagem_regressiva_e_codigo_em_grupos() {
        use std::time::Duration;
        let now = SystemTime::UNIX_EPOCH;
        assert_eq!(expires_label(now + Duration::from_secs(272), now), "4:32");
        assert_eq!(expires_label(now + Duration::from_millis(500), now), "0:01");
        assert_eq!(expires_label(now, now + Duration::from_secs(3)), "0:00");
        assert_eq!(code_groups("483921"), "483 921");
        assert_eq!(code_groups("483 921"), "483 921");
        assert_eq!(code_groups("12"), "12");
    }

    #[test]
    fn impressao_digital_e_sync_e_hora_da_atividade() {
        use std::time::Duration;
        assert_eq!(fingerprint_label(None), None);
        let fp = "4F:9A:11:22:33:44:E2:07";
        assert_eq!(
            fingerprint_label(Some(fp)).as_deref(),
            Some("SHA-256 · 4F:9A:…:E2:07")
        );
        let now = time::parse("2026-11-28T12:00:00Z").unwrap();
        assert_eq!(
            sync_label(Some("2026-11-28T11:56:00Z"), now),
            ("sync há 4 min".to_string(), false)
        );
        assert_eq!(
            sync_label(Some("2026-11-16T12:00:00Z"), now),
            ("sync há 12 dias".to_string(), true)
        );
        assert_eq!(sync_label(None, now).0, "ainda não sincronizou");
        let utc = UtcOffset::UTC;
        let t0 = SystemTime::from(now);
        assert_eq!(
            activity_time(t0 - Duration::from_secs(1800), t0, utc),
            "11:30"
        );
        assert_eq!(
            activity_time(t0 - Duration::from_secs(14 * 3600), t0, utc),
            "ontem 22:00"
        );
        assert_eq!(
            activity_time(t0 - Duration::from_secs(3 * 86_400), t0, utc),
            "25 nov 12:00"
        );
    }
}
