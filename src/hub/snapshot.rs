//! O que a janela mostra. O nucleo publica um `Snapshot` inteiro a cada mudanca; a UI so
//! renderiza, sem estado proprio para desincronizar.

use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::SystemTime;

use crate::dashboard::dataset::Dataset;
use crate::dashboard::people::DeviceInfo;
use crate::store::devices::Device;
use crate::store::erase::DeviceData;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Status {
    #[default]
    Starting,
    Running,
    /// Servidores no ar, mas sem IP privado: nenhum celular alcanca o hub ainda.
    NoNetwork,
    Stopping,
    /// Servidor parado de proposito (`Command::StopServer`); o processo segue vivo. `Stopped` e
    /// outra coisa: o nucleo terminou.
    Off,
    Stopped,
    Failed(String),
}

/// Estado da atualizacao (spec §10). `Available` e o "so avisa": sem chave publica ou numa
/// instalacao que nao sabe se atualizar sozinha, nada e baixado.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum UpdateStatus {
    #[default]
    Idle,
    Checking,
    UpToDate,
    Downloading(String),
    Ready(String),
    Available(String),
    Failed(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PairingView {
    pub token: String,
    pub display: String,
    pub expires_at: SystemTime,
    pub qr_url: String,
}

/// Sem `key_hash` de proposito: o hash nao tem utilidade na tela e nao deve chegar a UI nem a
/// log nenhum.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DeviceView {
    pub device_id: String,
    pub name: String,
    pub paired_at: String,
    pub last_seen_at: Option<String>,
    pub last_push_at: Option<String>,
    pub last_pull_at: Option<String>,
    pub revoked: bool,
    /// A pessoa do app que pareou (`users[user_id]`), quando o app mandou.
    pub user_id: Option<String>,
    /// "Manter tudo" ja gravado para este aparelho.
    pub data_kept: bool,
    /// O que apagar apagaria hoje (vazio se o aparelho nao tem linha viva nas areas).
    pub data: DeviceData,
}

impl DeviceView {
    /// Aparelho **orfao**: removido, sem "Manter tudo" e com algo a apagar. Derivado do estado,
    /// sem flag de versao nem de "ja perguntei": decidir (apagar tudo ou manter) o tira da
    /// lista, e "Depois" nao grava nada, entao o aviso volta na proxima abertura.
    pub fn is_orphan(&self) -> bool {
        self.revoked && !self.data_kept && !self.data.is_empty()
    }
}

impl From<Device> for DeviceView {
    fn from(d: Device) -> Self {
        DeviceView {
            device_id: d.device_id,
            name: d.name,
            paired_at: d.paired_at,
            last_seen_at: d.last_seen_at,
            last_push_at: d.last_push_at,
            last_pull_at: d.last_pull_at,
            revoked: d.revoked_at.is_some(),
            user_id: d.user_id,
            data_kept: d.data_kept_at.is_some(),
            data: DeviceData::default(),
        }
    }
}

/// O modulo puro `dashboard::people` tem a sua copia do aparelho; a ponte fica aqui, no hub.
impl From<&DeviceView> for DeviceInfo {
    fn from(d: &DeviceView) -> Self {
        DeviceInfo {
            device_id: d.device_id.clone(),
            name: d.name.clone(),
            user_id: d.user_id.clone(),
            paired_at: d.paired_at.clone(),
            last_seen_at: d.last_seen_at.clone(),
            last_push_at: d.last_push_at.clone(),
            last_pull_at: d.last_pull_at.clone(),
            revoked: d.revoked,
        }
    }
}

/// O IP confirmado sumiu da maquina: `from` e o que os celulares pareados ainda usam, `to` o IP
/// principal de agora (o que vai no QR de atualizacao).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IpChange {
    pub from: Ipv4Addr,
    pub to: Ipv4Addr,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActivityKind {
    Info,
    Sync,
    Warning,
    Error,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActivityEntry {
    pub at: SystemTime,
    pub kind: ActivityKind,
    pub text: String,
}

pub const MAX_ACTIVITY: usize = 50;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub status: Status,
    pub epoch: String,
    pub data_dir: PathBuf,
    /// Principal primeiro: e o que entra no QR.
    pub addresses: Vec<Ipv4Addr>,
    pub https_port: u16,
    pub http_port: u16,
    /// Impressao digital (SHA-256, hex maiusculo com `:`) da CA, calculada uma vez no boot: a
    /// tela Conexao mostra para o dono conferir com o que o celular exibe.
    pub ca_fingerprint: Option<String>,
    pub pairing: Option<PairingView>,
    pub devices: Vec<DeviceView>,
    /// Mais recente primeiro.
    pub activity: Vec<ActivityEntry>,
    /// `Arc` porque o snapshot e republicado inteiro a cada mudanca: clonar o `Arc` e um
    /// incremento, e a UI compara por ponteiro para saber se os dados mudaram.
    pub dashboard: Arc<Dataset>,
    /// Estado da tela Analise. Muda a cada pedaco de resposta; por isso a UI so reconstroi as
    /// telas quando o `dashboard` (por ponteiro) ou os aparelhos mudam, nunca por este campo.
    pub assistant: crate::assistant::view::AssistantView,
    pub update: UpdateStatus,
    /// O instalador baixado e conferido, quando `update` e `Ready` (ou `Failed` com a marca de
    /// uma instalacao anterior): a UI o entrega ao auxiliar ANTES do `Shutdown`.
    pub update_setup: Option<PathBuf>,
    /// Instante do ultimo push ou pull de um celular, vazio ou nao, rejeitado ou nao. Campo
    /// proprio e nao dedutivel da atividade: pull vazio nao entra na lista e um push rejeitado
    /// e `Warning`, mas ambos contam como sync para a instalacao ociosa.
    pub last_sync_at: Option<SystemTime>,
    /// O IP principal mudou desde o que o dono confirmou: os celulares pareados seguem no antigo.
    /// Fica ate o "Entendi" (`Command::DismissIpChange`), inclusive entre reinicios.
    pub ip_changed: Option<IpChange>,
}

impl Snapshot {
    /// A atividade guarda 50 linhas e some ao fechar; o arquivo de log e a memoria. A atividade
    /// ja nunca traz chave, hash, token nem linha sincronizada, e o espelho herda a garantia.
    /// O `target` proprio deixa `RUST_LOG=hub_finance::atividade=info` isolar so a atividade.
    pub fn log(&mut self, kind: ActivityKind, text: impl Into<String>) {
        let text = text.into();
        match kind {
            ActivityKind::Info | ActivityKind::Sync => {
                tracing::info!(target: "hub_finance::atividade", "{text}");
            }
            ActivityKind::Warning => tracing::warn!(target: "hub_finance::atividade", "{text}"),
            ActivityKind::Error => tracing::error!(target: "hub_finance::atividade", "{text}"),
        }
        self.activity.insert(
            0,
            ActivityEntry {
                at: SystemTime::now(),
                kind,
                text,
            },
        );
        self.activity.truncate(MAX_ACTIVITY);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atividade_guarda_as_50_mais_recentes() {
        let mut snap = Snapshot::default();
        for i in 0..60 {
            snap.log(ActivityKind::Info, format!("{i}"));
        }
        assert_eq!(snap.activity.len(), MAX_ACTIVITY);
        assert_eq!(snap.activity[0].text, "59");
    }

    #[test]
    fn view_nao_carrega_o_hash() {
        let view = DeviceView::from(Device {
            device_id: "A".into(),
            name: "Pixel".into(),
            key_hash: "segredo".into(),
            paired_at: "2026-10-01T18:00:00Z".into(),
            last_seen_at: None,
            last_push_at: None,
            last_pull_at: None,
            revoked_at: Some("2026-10-01T19:00:00Z".into()),
            user_id: None,
            data_kept_at: None,
        });
        assert!(view.revoked);
        assert!(!format!("{view:?}").contains("segredo"));
    }
}
