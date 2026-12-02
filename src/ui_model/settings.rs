//! Textos de Ajustes que nao dependem de toolkit: o resumo do assistente, as linhas de "Sobre" e
//! o rodape de rede. Puros para a interface nova e a antiga dizerem o mesmo.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use time::{OffsetDateTime, UtcOffset};

use crate::assistant::settings::{ProviderChoice, Settings};
use crate::config;
use crate::hub::snapshot::{Snapshot, UpdateStatus};
use crate::ui_model::app::App;
use crate::ui_model::shell::plural;

/// Qual das duas pastas o "Abrir pasta" de Sobre abre. Um enum fechado (e nao um caminho na
/// mensagem) para a tela nunca mandar o sistema abrir algo que nao seja do hub.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FolderTarget {
    Data,
    Logs,
}

/// A pasta que o botao abre: a mesma que "Dados em" / "Logs em" mostram e "Copiar" copia.
pub fn folder_path(snap: &Snapshot, target: FolderTarget) -> PathBuf {
    match target {
        FolderTarget::Data => snap.data_dir.clone(),
        FolderTarget::Logs => config::logs_dir(&snap.data_dir),
    }
}

/// "Versão 1.5.0": o destaque de Sobre (`about_lines` traz o nome junto, para a iced).
pub fn version_label() -> String {
    format!("Versão {}", config::VERSION)
}

/// "21 nov 2026", a data do arquivo no fuso local. Mes abreviado como o resto do app.
pub fn installed_label(when: SystemTime, offset: UtcOffset) -> String {
    let t = OffsetDateTime::from(when).to_offset(offset);
    let month = crate::dashboard::periods::month_short(&format!(
        "{:04}-{:02}",
        t.year(),
        u8::from(t.month())
    ));
    format!("{} {month} {}", t.day(), t.year())
}

/// Data de "instalada em": o mtime do arquivo. `None` quando o sistema nao informa (a linha some
/// em vez de mostrar uma data inventada).
pub fn installed_on(path: &Path, offset: UtcOffset) -> Option<String> {
    let modified = std::fs::metadata(path).ok()?.modified().ok()?;
    Some(installed_label(modified, offset))
}

/// O caminho em pedacos que terminam no separador: a tela poe um pedaco por caixa e deixa a
/// linha quebrar entre eles. A quebra de linha de texto corrido nao reconhece `\` como
/// oportunidade (cairia no meio de um nome); juntar os pedacos devolve o caminho exato.
pub fn path_segments(path: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for c in path.chars() {
        cur.push(c);
        if c == '\\' || c == '/' {
            out.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Conversas guardadas de todas as contas, menos as que ja sumiram com "Apagar" pendente.
pub fn saved_conversations(app: &App) -> usize {
    app.snapshot
        .assistant
        .conversations
        .iter()
        .filter(|c| !app.conversation_hidden(&c.id))
        .count()
}

/// "2 conversas, guardadas só neste computador." / "Nenhuma conversa guardada."
pub fn conversations_line(n: usize) -> String {
    if n == 0 {
        "Nenhuma conversa guardada.".to_string()
    } else {
        let kept = if n == 1 { "guardada" } else { "guardadas" };
        format!(
            "{}, {kept} só neste computador.",
            plural(n, "conversa", "conversas")
        )
    }
}

/// Uma linha de "O que sai deste computador".
#[derive(Debug, PartialEq, Eq)]
pub struct LeaveLine {
    pub title: &'static str,
    pub text: &'static str,
    /// `true` = algo sai (marca verde); `false` = nada sai (marca neutra).
    pub leaves: bool,
}

/// As quatro linhas (tres do design e "Atualizações", spec §10.6). A do assistente so conta como "sai" quando a nuvem e mesmo o
/// destino: com o assistente desligado ou local, dizer que resumos saem seria mentira.
pub fn leave_lines(settings: &Settings) -> [LeaveLine; 4] {
    let cloud = settings.destination().is_some_and(|d| d.is_cloud());
    [
        LeaveLine {
            title: "Sync com os celulares",
            text: "Só na rede local, com o certificado do hub.",
            leaves: true,
        },
        if cloud {
            LeaveLine {
                title: "Assistente na nuvem",
                text: "Resumos e totais, só quando você envia uma mensagem.",
                leaves: true,
            }
        } else {
            LeaveLine {
                title: "Assistente na nuvem",
                text: "Desligado: nada vai para a nuvem.",
                leaves: false,
            }
        },
        // Sai de verdade (so a consulta e o download); por isso a marca verde, como o sync.
        LeaveLine {
            title: "Atualizações",
            text: "Só a consulta às versões no GitHub e o download da versão nova, e só com a opção ligada ou quando você pede.",
            leaves: true,
        },
        LeaveLine {
            title: "Nada mais",
            text: "Lançamentos um a um, descrições, aparelhos e o endereço do hub nunca saem.",
            leaves: false,
        },
    ]
}

/// "O que é enviado": depende de onde o assistente roda.
pub fn sent_line(settings: &Settings) -> &'static str {
    match settings.destination() {
        Some(d) if d.is_cloud() => "Só resumos e totais, e só quando você envia uma mensagem.",
        Some(_) => "Nada sai deste computador: o modelo roda aqui.",
        None => "Nada: o assistente está desligado.",
    }
}

/// O que o botao da linha de estado da atualizacao faz. Um enum fechado: a tela traduz para a
/// `Msg` e nunca monta a acao a partir de texto.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateAction {
    /// "Procurar agora" / "Tentar de novo": consulta mesmo com a opcao desligada.
    Check,
    /// "Reiniciar e atualizar": entrega o instalador ao auxiliar.
    Apply,
    /// "Abrir página da versão": instalacao que so avisa (sem autoinstalacao).
    OpenPage,
}

/// Texto e botao da linha de estado (spec §10.6). Sem botao enquanto procura ou baixa: um
/// segundo pedido no meio so reiniciaria o que ja anda. `auto` so muda o "pronta": com a opcao
/// desligada o hub nao instala sozinho, e prometer "instala quando estiver livre" seria falso.
pub fn update_row(
    status: &UpdateStatus,
    auto: bool,
    has_installer: bool,
) -> (String, Option<(&'static str, UpdateAction)>) {
    let check = Some(("Procurar agora", UpdateAction::Check));
    match status {
        UpdateStatus::Idle => ("Ainda não procurou atualizações".to_string(), check),
        UpdateStatus::Checking => ("Procurando…".to_string(), None),
        UpdateStatus::UpToDate => ("Você tem a versão mais recente".to_string(), check),
        UpdateStatus::Downloading(v) => (format!("Baixando a versão {v}…"), None),
        UpdateStatus::Ready(v) => {
            let text = if auto {
                format!("A versão {v} está pronta e instala quando o hub estiver livre")
            } else {
                format!("A versão {v} está pronta")
            };
            (text, Some(("Reiniciar e atualizar", UpdateAction::Apply)))
        }
        UpdateStatus::Available(v) => (
            format!("A versão {v} está disponível"),
            Some(("Abrir página da versão", UpdateAction::OpenPage)),
        ),
        // Com instalador em maos (falha na entrega ou marca do auxiliar) o nucleo transforma toda
        // nova checagem da mesma versao em `Failed` de novo: "Tentar de novo" so consultaria e
        // voltaria aqui. O botao manual instala (`begin_install`), entao e ele que se oferece.
        UpdateStatus::Failed(reason) => (
            crate::ui_model::app::update_failed_line(reason),
            Some((
                "Tentar de novo",
                if has_installer {
                    UpdateAction::Apply
                } else {
                    UpdateAction::Check
                },
            )),
        ),
    }
}

/// Resumo de uma linha da configuracao do assistente, o mesmo criterio de `Settings`: o que
/// esta escolhido, e se a nuvem esta com o envio desligado.
pub fn assistant_summary(settings: &Settings) -> String {
    match assistant_parts(settings) {
        (head, Some(model), tail) => format!("{head} · {model}{tail}"),
        (head, None, tail) => format!("{head}{tail}"),
    }
}

/// O mesmo resumo em pedacos: `(provedor, modelo, sufixo)`. O modelo vem separado porque o
/// design o desenha em mono de 12 px; o separador entre provedor e modelo e o " · " do design.
pub fn assistant_parts(settings: &Settings) -> (String, Option<String>, &'static str) {
    match settings.provider {
        ProviderChoice::None => ("Desligado · só os achados, sem conversa".into(), None, ""),
        ProviderChoice::Local => match &settings.local.model {
            Some(model) => ("Ollama local".into(), Some(model.clone()), ""),
            None => ("Ollama local · nenhum modelo escolhido".into(), None, ""),
        },
        ProviderChoice::Cloud if settings.cloud.enabled => {
            ("OpenRouter".into(), Some(settings.cloud.model.clone()), "")
        }
        ProviderChoice::Cloud => (
            "OpenRouter".into(),
            Some(settings.cloud.model.clone()),
            " · envio desligado",
        ),
    }
}

/// Textos de "Sobre", separados do layout para o teste.
#[derive(Debug, PartialEq, Eq)]
pub struct AboutLines {
    pub version: String,
    pub data_dir: String,
    pub logs_dir: String,
}

pub fn about_lines(snap: &Snapshot) -> AboutLines {
    AboutLines {
        version: format!("{} v{}", config::HUB_NAME, config::VERSION),
        data_dir: snap.data_dir.display().to_string(),
        logs_dir: config::logs_dir(&snap.data_dir).display().to_string(),
    }
}

/// Rodape de "Sobre". Com a nuvem do assistente como destino, "nunca consulta a internet"
/// deixaria de ser verdade; o criterio e o mesmo do envio (`Settings::destination`), entao o
/// texto muda exatamente quando algo pode sair.
pub fn network_note(settings: &Settings) -> &'static str {
    if settings.destination().is_some_and(|d| d.is_cloud()) {
        "Só o assistente na nuvem sai da rede, e só quando você envia."
    } else {
        "Este programa nunca consulta a internet"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caminho_em_pedacos_junta_de_volta() {
        let path = r"C:\Users\Ana\AppData\HubFinance\dados";
        let parts = path_segments(path);
        assert_eq!(parts.first().map(String::as_str), Some(r"C:\"));
        assert_eq!(parts.last().map(String::as_str), Some("dados"));
        assert_eq!(parts.concat(), path);
        assert_eq!(path_segments("/home/ana/"), vec!["/", "home/", "ana/"]);
        assert!(path_segments("").is_empty());
    }

    #[test]
    fn data_de_instalacao_no_fuso_local_e_some_sem_arquivo() {
        let when = SystemTime::from(time::macros::datetime!(2026-11-21 02:30 UTC));
        assert_eq!(installed_label(when, UtcOffset::UTC), "21 nov 2026");
        // Em Brasilia (UTC-3) a madrugada ainda e o dia 20.
        let brt = UtcOffset::from_hms(-3, 0, 0).unwrap();
        assert_eq!(installed_label(when, brt), "20 nov 2026");
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(installed_on(&dir.path().join("nao-existe.exe"), brt), None);
        let file = dir.path().join("hub.exe");
        std::fs::write(&file, b"x").unwrap();
        assert!(installed_on(&file, brt).is_some());
    }

    #[test]
    fn pastas_abertas_sao_as_mesmas_que_a_tela_mostra() {
        let snap = Snapshot {
            data_dir: PathBuf::from("C:/x/HubFinance/data"),
            ..Snapshot::default()
        };
        let lines = about_lines(&snap);
        assert_eq!(
            folder_path(&snap, FolderTarget::Data).display().to_string(),
            lines.data_dir
        );
        assert_eq!(
            folder_path(&snap, FolderTarget::Logs).display().to_string(),
            lines.logs_dir
        );
        assert_eq!(version_label(), format!("Versão {}", config::VERSION));
    }

    #[test]
    fn texto_das_conversas_salvas() {
        assert_eq!(conversations_line(0), "Nenhuma conversa guardada.");
        assert_eq!(
            conversations_line(1),
            "1 conversa, guardada só neste computador."
        );
        assert_eq!(
            conversations_line(2),
            "2 conversas, guardadas só neste computador."
        );
    }

    #[test]
    fn o_que_sai_so_diz_nuvem_quando_a_nuvem_e_o_destino() {
        let mut s = Settings::default();
        let off = leave_lines(&s);
        assert!(off[0].leaves);
        assert!(!off[1].leaves);
        assert!(!off[3].leaves);
        assert_eq!(sent_line(&s), "Nada: o assistente está desligado.");
        s.provider = ProviderChoice::Local;
        assert!(!leave_lines(&s)[1].leaves);
        assert_eq!(
            sent_line(&s),
            "Nada sai deste computador: o modelo roda aqui."
        );
        s.provider = ProviderChoice::Cloud;
        s.cloud.enabled = true;
        let on = leave_lines(&s);
        assert!(on[1].leaves);
        assert!(sent_line(&s).starts_with("Só resumos e totais"));
    }

    #[test]
    fn linha_de_atualizacao_tem_um_caso_por_estado() {
        use UpdateAction::*;
        let row = |s: UpdateStatus, auto| update_row(&s, auto, false);
        assert_eq!(
            row(UpdateStatus::Idle, true),
            (
                "Ainda não procurou atualizações".into(),
                Some(("Procurar agora", Check))
            )
        );
        assert_eq!(
            row(UpdateStatus::Checking, true),
            ("Procurando…".into(), None)
        );
        assert_eq!(
            row(UpdateStatus::UpToDate, false),
            (
                "Você tem a versão mais recente".into(),
                Some(("Procurar agora", Check))
            )
        );
        assert_eq!(
            row(UpdateStatus::Downloading("1.6.0".into()), true),
            ("Baixando a versão 1.6.0…".into(), None)
        );
        assert_eq!(
            row(UpdateStatus::Ready("1.6.0".into()), true),
            (
                "A versão 1.6.0 está pronta e instala quando o hub estiver livre".into(),
                Some(("Reiniciar e atualizar", Apply))
            )
        );
        // Desligado, nada instala sozinho: a frase nao pode prometer isso.
        assert_eq!(
            row(UpdateStatus::Ready("1.6.0".into()), false).0,
            "A versão 1.6.0 está pronta"
        );
        assert_eq!(
            row(UpdateStatus::Available("1.6.0".into()), true),
            (
                "A versão 1.6.0 está disponível".into(),
                Some(("Abrir página da versão", OpenPage))
            )
        );
        assert_eq!(
            row(UpdateStatus::Failed("sem conexão".into()), true),
            (
                "Não deu para atualizar: sem conexão".into(),
                Some(("Tentar de novo", Check))
            )
        );
    }

    #[test]
    fn falha_com_instalador_tenta_de_novo_instalando() {
        let r = update_row(&UpdateStatus::Failed("x".into()), true, true);
        assert_eq!(r.1, Some(("Tentar de novo", UpdateAction::Apply)));
    }

    #[test]
    fn o_que_sai_lista_a_atualizacao() {
        let lines = leave_lines(&Settings::default());
        assert_eq!(lines[2].title, "Atualizações");
        assert!(lines[2].leaves);
    }

    #[test]
    fn resumo_do_assistente_por_escolha() {
        let mut s = Settings::default();
        assert_eq!(
            assistant_summary(&s),
            "Desligado · só os achados, sem conversa"
        );
        s.provider = ProviderChoice::Local;
        assert_eq!(
            assistant_summary(&s),
            "Ollama local · nenhum modelo escolhido"
        );
        s.local.model = Some("llama3.1:8b".into());
        assert_eq!(assistant_summary(&s), "Ollama local · llama3.1:8b");
        s.provider = ProviderChoice::Cloud;
        s.cloud.model = "x/y".into();
        assert_eq!(assistant_summary(&s), "OpenRouter · x/y · envio desligado");
        s.cloud.enabled = true;
        assert_eq!(assistant_summary(&s), "OpenRouter · x/y");
    }

    #[test]
    fn rodape_diz_que_so_a_nuvem_sai_da_rede() {
        let mut s = Settings::default();
        assert_eq!(network_note(&s), "Este programa nunca consulta a internet");
        s.provider = ProviderChoice::Local;
        s.cloud.enabled = true;
        assert_eq!(network_note(&s), "Este programa nunca consulta a internet");
        s.provider = ProviderChoice::Cloud;
        s.cloud.enabled = false;
        assert_eq!(network_note(&s), "Este programa nunca consulta a internet");
        s.cloud.enabled = true;
        assert_eq!(
            network_note(&s),
            "Só o assistente na nuvem sai da rede, e só quando você envia."
        );
    }

    #[test]
    fn sobre_mostra_versao_e_as_duas_pastas() {
        let snap = Snapshot {
            data_dir: std::path::PathBuf::from("C:/x/HubFinance/data"),
            ..Snapshot::default()
        };
        let lines = about_lines(&snap);
        assert_eq!(lines.version, format!("HubFinance v{}", config::VERSION));
        assert_eq!(lines.data_dir, "C:/x/HubFinance/data");
        assert_eq!(
            lines.logs_dir,
            config::logs_dir(&snap.data_dir).display().to_string()
        );
        assert!(lines.logs_dir.starts_with(&lines.data_dir));
        assert!(lines.logs_dir.ends_with("logs"));
    }
}
