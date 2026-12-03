//! Linha de comando e a decisao do boot: sair, so bandeja ou janela. Puro.

/// O valor `Run` lanca o hub com este argumento; e o que distingue "o Windows me abriu" de
/// "a pessoa me abriu".
pub const AUTOSTART_FLAG: &str = "--autostart";

/// Abre so na bandeja, sem janela, mesmo com "Iniciar com o Windows" desligado: e o pedido
/// explicito de quem lanca (atalho, script). `--autostart` e o Windows pedindo e depende da
/// opcao; este e a pessoa pedindo e nao depende.
pub const BACKGROUND_FLAG: &str = "--background";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Launch {
    pub autostart: bool,
    pub background: bool,
}

impl Launch {
    pub fn from_args<I: IntoIterator<Item = String>>(args: I) -> Launch {
        let mut launch = Launch::default();
        for arg in args {
            launch.autostart |= arg == AUTOSTART_FLAG;
            launch.background |= arg == BACKGROUND_FLAG;
        }
        launch
    }
}

/// Modo auxiliar da atualizacao: o hub copiado em `%TEMP%` espera o antigo acabar, confere a
/// assinatura e roda o instalador. Existe porque o instalador nao pode sobrescrever o
/// executavel que esta rodando.
const INSTALL_UPDATE_FLAG: &str = "--install-update";
const WAIT_PID_FLAG: &str = "--wait-pid";
const RELAUNCH_FLAG: &str = "--relaunch";
const WINDOW_FLAG: &str = "--window";

// Fora do Windows o auxiliar nao existe (`install::run` devolve `Unsupported`), entao ninguem
// le os campos; o parser continua compilando e testado nos tres sistemas.
#[cfg_attr(
    not(windows),
    allow(dead_code, reason = "so o auxiliar do Windows le os campos")
)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstallUpdate {
    pub setup: String,
    pub wait_pid: u32,
    pub relaunch: String,
    /// A janela estava aberta: o hub volta com ela. Sem isso volta so na bandeja.
    pub window: bool,
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum InstallArgsError {
    #[error("falta o valor de {0}")]
    MissingValue(&'static str),
    #[error("falta {0}")]
    Missing(&'static str),
    #[error("pid invalido: {0}")]
    BadPid(String),
}

/// `Ok(None)` = nao e o modo auxiliar (boot normal). Um `--install-update` incompleto e erro,
/// nunca boot normal: subir o hub inteiro de dentro de `%TEMP%` duplicaria a instancia.
pub fn parse_install_update<I: IntoIterator<Item = String>>(
    args: I,
) -> Result<Option<InstallUpdate>, InstallArgsError> {
    let mut it = args.into_iter().peekable();
    let mut active = false;
    // Erro guardado, nao devolvido na hora: `--wait-pid`/`--relaunch` soltos num boot normal
    // nao podem cair no erro do modo auxiliar. So vale se `--install-update` apareceu.
    let mut first_error = None;
    let (mut setup, mut pid, mut relaunch, mut window) = (None, None, None, false);
    // Valor que parece outra bandeira e valor faltando (`--install-update --window`). Nao
    // consome a bandeira: o laco principal ainda precisa ve-la (senao um `--install-update`
    // engolido viraria boot normal a partir de %TEMP%).
    let value =
        |it: &mut std::iter::Peekable<I::IntoIter>,
         flag: &'static str,
         err: &mut Option<InstallArgsError>| match it.next_if(|v| !v.starts_with("--")) {
            Some(v) => Some(v),
            None => {
                err.get_or_insert(InstallArgsError::MissingValue(flag));
                None
            }
        };
    while let Some(arg) = it.next() {
        match arg.as_str() {
            INSTALL_UPDATE_FLAG => {
                active = true;
                setup = value(&mut it, INSTALL_UPDATE_FLAG, &mut first_error);
            }
            WAIT_PID_FLAG => pid = value(&mut it, WAIT_PID_FLAG, &mut first_error),
            RELAUNCH_FLAG => relaunch = value(&mut it, RELAUNCH_FLAG, &mut first_error),
            WINDOW_FLAG => window = true,
            _ => {}
        }
    }
    if !active {
        return Ok(None);
    }
    if let Some(e) = first_error {
        return Err(e);
    }
    let pid = pid.ok_or(InstallArgsError::Missing(WAIT_PID_FLAG))?;
    let wait_pid = pid
        .parse::<u32>()
        .map_err(|_| InstallArgsError::BadPid(pid))?;
    Ok(Some(InstallUpdate {
        setup: setup.ok_or(InstallArgsError::Missing(INSTALL_UPDATE_FLAG))?,
        wait_pid,
        relaunch: relaunch.ok_or(InstallArgsError::Missing(RELAUNCH_FLAG))?,
        window,
    }))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BootMode {
    /// `--autostart` com a opcao desligada: sai antes de log, mutex, banco ou janela. E o que
    /// faz "desligar a opcao" valer mesmo com um valor `Run` esquecido pela desinstalacao.
    Exit,
    /// Aberto pelo Windows: hub no ar, so o icone.
    TrayOnly,
    WithWindow,
}

/// `autostart` e o estado da opcao no sistema (`None` = sistema sem a opcao).
pub fn boot_mode(launch: Launch, autostart: Option<bool>) -> BootMode {
    match (launch.autostart, autostart) {
        (true, Some(false)) => BootMode::Exit,
        (true, Some(true)) => BootMode::TrayOnly,
        // `--background` sozinho nao olha a opcao: so o `--autostart` e que se cala quando a
        // opcao esta desligada (o valor `Run` esquecido), e ele ja foi decidido acima.
        _ if launch.background => BootMode::TrayOnly,
        _ => BootMode::WithWindow,
    }
}

/// Sem bandeja (nao subiu, ou sistema sem ela) a janela abre sempre: ela e a unica porta.
pub fn opens_window(mode: BootMode, has_tray: bool) -> bool {
    mode == BootMode::WithWindow || !has_tray
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Launch {
        Launch::from_args(list.iter().map(|s| s.to_string()))
    }

    #[test]
    fn autostart_em_qualquer_posicao() {
        assert!(!args(&[]).autostart);
        assert!(args(&["--autostart"]).autostart);
        assert!(args(&["x", "--autostart", "y"]).autostart);
        assert!(!args(&["--autostart=1", "-autostart"]).autostart);
    }

    #[test]
    fn modo_de_abertura() {
        let auto = Launch {
            autostart: true,
            ..Launch::default()
        };
        let normal = Launch::default();
        assert_eq!(boot_mode(auto, Some(false)), BootMode::Exit);
        assert_eq!(boot_mode(auto, Some(true)), BootMode::TrayOnly);
        // Sistema sem a opcao nunca sai: --autostart la seria um atalho feito a mao.
        assert_eq!(boot_mode(auto, None), BootMode::WithWindow);
        assert_eq!(boot_mode(normal, Some(false)), BootMode::WithWindow);
        assert_eq!(boot_mode(normal, Some(true)), BootMode::WithWindow);
        assert_eq!(boot_mode(normal, None), BootMode::WithWindow);
    }

    #[test]
    fn background_abre_so_na_bandeja_mesmo_com_a_opcao_desligada() {
        let bg = args(&["x", "--background"]);
        assert!(bg.background && !bg.autostart);
        assert!(!args(&["--background=1"]).background);
        for option in [None, Some(false), Some(true)] {
            assert_eq!(boot_mode(bg, option), BootMode::TrayOnly);
        }
        // O `--autostart` com a opcao desligada continua saindo, mesmo junto do outro.
        let both = args(&["--autostart", "--background"]);
        assert_eq!(boot_mode(both, Some(false)), BootMode::Exit);
        // Sem bandeja nao ha como voltar: a janela abre.
        assert!(opens_window(boot_mode(bg, None), false));
        assert!(!opens_window(boot_mode(bg, None), true));
    }

    fn install(list: &[&str]) -> Result<Option<InstallUpdate>, InstallArgsError> {
        parse_install_update(list.iter().map(|s| s.to_string()))
    }

    #[test]
    fn install_update_forma_valida() {
        let ok = install(&[
            "--install-update",
            "s.exe",
            "--wait-pid",
            "42",
            "--relaunch",
            "h.exe",
        ]);
        assert_eq!(
            ok,
            Ok(Some(InstallUpdate {
                setup: "s.exe".into(),
                wait_pid: 42,
                relaunch: "h.exe".into(),
                window: false,
            }))
        );
        let with_window = install(&[
            "--window",
            "--relaunch",
            "h",
            "--wait-pid",
            "1",
            "--install-update",
            "s",
        ]);
        assert!(matches!(
            with_window,
            Ok(Some(InstallUpdate { window: true, .. }))
        ));
    }

    #[test]
    fn sem_install_update_e_boot_normal() {
        assert_eq!(install(&[]), Ok(None));
        assert_eq!(install(&["--background", "--wait-pid", "1"]), Ok(None));
        assert_eq!(install(&["--relaunch"]), Ok(None));
        assert_eq!(install(&["--wait-pid"]), Ok(None));
    }

    #[test]
    fn valor_que_parece_bandeira_e_recusado() {
        assert_eq!(
            install(&[
                "--install-update",
                "--window",
                "--wait-pid",
                "1",
                "--relaunch",
                "h"
            ]),
            Err(InstallArgsError::MissingValue("--install-update"))
        );
    }

    #[test]
    fn bandeira_nao_e_engolida_como_valor() {
        assert_eq!(
            install(&[
                "--wait-pid",
                "--install-update",
                "s.exe",
                "--relaunch",
                "h.exe"
            ]),
            Err(InstallArgsError::MissingValue("--wait-pid"))
        );
        assert_eq!(
            install(&["--relaunch", "--install-update", "s.exe", "--wait-pid", "1"]),
            Err(InstallArgsError::MissingValue("--relaunch"))
        );
    }

    #[test]
    fn install_update_invalido() {
        assert_eq!(
            install(&["--install-update"]),
            Err(InstallArgsError::MissingValue("--install-update"))
        );
        assert_eq!(
            install(&["--install-update", "s", "--relaunch", "h"]),
            Err(InstallArgsError::Missing("--wait-pid"))
        );
        assert_eq!(
            install(&[
                "--install-update",
                "s",
                "--wait-pid",
                "abc",
                "--relaunch",
                "h"
            ]),
            Err(InstallArgsError::BadPid("abc".into()))
        );
        assert_eq!(
            install(&[
                "--install-update",
                "s",
                "--wait-pid",
                "-1",
                "--relaunch",
                "h"
            ]),
            Err(InstallArgsError::BadPid("-1".into()))
        );
        assert_eq!(
            install(&["--install-update", "s", "--wait-pid", "1"]),
            Err(InstallArgsError::Missing("--relaunch"))
        );
        assert_eq!(
            install(&["--wait-pid", "1", "--relaunch", "h", "--install-update"]),
            Err(InstallArgsError::MissingValue("--install-update"))
        );
    }

    #[test]
    fn so_bandeja_exige_bandeja() {
        assert!(!opens_window(BootMode::TrayOnly, true));
        assert!(
            opens_window(BootMode::TrayOnly, false),
            "sem bandeja nao haveria como voltar"
        );
        assert!(opens_window(BootMode::WithWindow, true));
        assert!(opens_window(BootMode::WithWindow, false));
    }
}
