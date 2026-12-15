//! Tela "Conexao" e os enderecos do hub, sem toolkit: o estado do pareamento, os textos de cada
//! sistema e as URLs que a pessoa digita ou abre no celular. Moram aqui, e nao na tela, para a
//! interface e os testes usarem as mesmas decisoes.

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

/// `http://<ip>:<porta_http>/`: a pagina da CA, com o botao "Baixar certificado". E o endereco que
/// o passo 1 de "Como instalar" manda abrir. Fica no HTTP (e nao no `hub_url`) porque o celular
/// ainda nao confia no certificado do HTTPS: instalar a CA e justamente o que vem antes. Sem rede,
/// ou com o servidor ainda sem porta (0), nada.
pub fn ca_url(snap: &Snapshot) -> Option<String> {
    if snap.http_port == 0 {
        return None;
    }
    snap.addresses
        .first()
        .map(|ip| format!("http://{ip}:{}/", snap.http_port))
}

/// Link do aviso de troca de IP: o app pareado le `#hub=<ip>:<porta>` sem `token` como "trocar
/// o endereco do hub que ja conheco", sem parear de novo. Mesma base e mesmo formato do link de
/// pareamento da pagina da CA (`server/ca_http.rs`), so que sem o codigo. Porta HTTPS do
/// snapshot, e nao 7777 fixo, para o hub com `HUBFINANCE_PORT` trocada.
pub fn ip_update_url(snap: &Snapshot) -> Option<String> {
    let change = snap.ip_changed?;
    if snap.https_port == 0 {
        return None;
    }
    Some(format!(
        "{}#hub={}:{}",
        crate::config::PWA_URL,
        change.to,
        snap.https_port
    ))
}

// ---- conexao sem aparelho ----

/// Sem aparelho ativo e com o nucleo no ar. No `Starting` a lista ainda vem vazia do snapshot
/// inicial, e o estado "sem aparelho" piscaria no boot de quem ja tem celular.
///
/// Conta pelo snapshot, e nao pela lista visivel: o aparelho com remocao pendente ainda conta.
/// Senao a tela trocaria a lista pelo estado vazio durante o "Desfazer", e desfazer a trocaria
/// de volta com um codigo de pareamento valendo. So troca depois que a remocao sai.
pub fn up_without_active_device(app: &App) -> bool {
    is_up(&app.snapshot) && app.snapshot.devices.iter().all(|d| d.revoked)
}

/// Na tela Conexao e ainda sem nenhum aparelho ativo (o primeiro pareamento esta por vir)?
pub fn awaiting_first_device(app: &App) -> bool {
    app.screen == Screen::Connection && up_without_active_device(app)
}

/// O sistema do celular, para os passos do certificado.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PhoneOs {
    #[default]
    Android,
    Iphone,
}

/// Passos do certificado de cada sistema, do guia que o hub ja servia (`ca_http::guide_html`).
/// O "abra o app e leia o QR" que fechava cada guia saiu: agora e o QR da tela Conexao.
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
    fn link_da_troca_de_ip_vai_sem_token_no_ip_novo() {
        use crate::store::network::IpChange;
        let mut snap = Snapshot {
            https_port: 7777,
            ..Snapshot::default()
        };
        assert_eq!(ip_update_url(&snap), None);
        snap.ip_changed = Some(IpChange {
            from: Ipv4Addr::new(192, 168, 0, 5),
            to: Ipv4Addr::new(192, 168, 0, 6),
        });
        assert_eq!(
            ip_update_url(&snap).as_deref(),
            Some("https://luizfer1.github.io/homefinance/#hub=192.168.0.6:7777")
        );
        snap.https_port = 47777;
        assert!(
            ip_update_url(&snap)
                .unwrap()
                .ends_with("#hub=192.168.0.6:47777")
        );
    }

    #[test]
    fn enderecos_so_com_rede() {
        let mut snap = Snapshot {
            https_port: 7777,
            http_port: 7778,
            ..Snapshot::default()
        };
        assert_eq!(hub_url(&snap), None);
        snap.addresses = vec![Ipv4Addr::new(192, 168, 0, 12)];
        assert_eq!(hub_url(&snap).as_deref(), Some("https://192.168.0.12:7777"));
    }

    #[test]
    fn endereco_da_ca_e_o_http_da_pagina_do_certificado() {
        let mut snap = Snapshot {
            https_port: 7777,
            http_port: 7778,
            ..Snapshot::default()
        };
        // Sem rede, nada: o passo 1 mostra "indisponivel" em vez de um endereco que nao abre.
        assert_eq!(ca_url(&snap), None);
        snap.addresses = vec![Ipv4Addr::new(192, 168, 0, 12)];
        assert_eq!(ca_url(&snap).as_deref(), Some("http://192.168.0.12:7778/"));
        // Nunca o HTTPS do sync, nem a porta dele: o celular ainda nao confia na CA.
        assert!(!ca_url(&snap).unwrap().contains("7777"));
        // Servidor ainda sem porta (boot): nada, e nao ":0".
        snap.http_port = 0;
        assert_eq!(ca_url(&snap), None);
    }

    #[test]
    fn passo_um_aponta_para_o_endereco_que_aparece_logo_abaixo() {
        for os in [PhoneOs::Android, PhoneOs::Iphone] {
            let first = certificate_steps(os)[0];
            assert!(first.contains("endereço abaixo"), "{first}");
            assert!(first.contains("Baixar certificado"), "{first}");
        }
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
        // Ler o QR fica na tela Conexao; os guias nao o repetem mais.
        for line in android.iter().chain(iphone) {
            assert!(!line.contains("QR"), "{line}");
        }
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
    fn sem_aparelho_o_fluxo_ocupa_a_tela() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _rx, _tx) =
            crate::ui_model::app::tests::app_with(running(vec![]), dir.path().to_path_buf());
        app.refresh_people();
        app.screen = Screen::Connection;
        assert!(awaiting_first_device(&app));

        // No boot (`Starting`) a lista vazia ainda nao quer dizer nada.
        app.snapshot.status = Status::Starting;
        assert!(!awaiting_first_device(&app));

        app.snapshot = running(vec![device("D1")]);
        app.refresh_people();
        assert!(!awaiting_first_device(&app));
        // Em outra tela o fluxo nao aparece.
        app.screen = Screen::Dashboard;
        assert!(!awaiting_first_device(&app));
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
