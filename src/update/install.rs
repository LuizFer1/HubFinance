//! Instalacao da versao nova (spec 2026-11-28 §10.5). A decisao e as contas sao puras e
//! testadas; a troca em si so existe no Windows (`cfg(windows)`), e nenhum teste inicia
//! processo.
//!
//! O instalador nao pode sobrescrever o executavel que esta rodando, entao o hub antigo copia a
//! si mesmo para `%TEMP%` (`handover`), sai, e a copia (`run`) espera o pid acabar, confere a
//! assinatura de novo, roda `setup /S` e reabre o hub instalado.

#[cfg(any(windows, test))]
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
#[cfg(windows)]
use std::time::Duration;

use super::release::Version;
#[cfg(any(windows, test))]
use super::release::{parse_signature, verify};
use crate::desktop::args::InstallUpdate;
use crate::hub::snapshot::UpdateStatus;

/// Quanto o auxiliar espera o hub antigo acabar. Passou disso, nada e instalado: `setup /S`
/// mataria um processo ainda gravando.
#[cfg(windows)]
const WAIT_OLD: Duration = Duration::from_secs(60);
const HELPER_DIR: &str = "HubFinance-update";
#[cfg(windows)]
const HELPER_EXE: &str = "hubfinance-updater.exe";

#[cfg_attr(
    not(windows),
    allow(
        dead_code,
        reason = "so o auxiliar do Windows constroi estas variantes"
    )
)]
#[derive(Debug, thiserror::Error)]
pub enum InstallError {
    #[error("o hub antigo não terminou em 60 s")]
    OldStillRunning,
    #[error("chave de atualização não configurada")]
    NoKey,
    #[error("o instalador não confere com a assinatura")]
    BadSignature,
    #[error("nome de instalador sem versão: {0}")]
    BadName(String),
    #[error("o instalador terminou com erro ({0})")]
    SetupFailed(String),
    #[cfg(not(windows))]
    #[error("sem suporte neste sistema")]
    Unsupported,
    #[error(transparent)]
    Io(#[from] io::Error),
}

/// Quem instalou o hub decide se ele pode se atualizar sozinho.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstallKind {
    /// Instalado pelo NSIS (`uninstall.exe` ao lado do executavel): sem UAC, o auxiliar pode
    /// rodar `setup /S` por cima.
    Nsis,
    /// MSI, `.deb`, AppImage, `.app`, `target\` ou build de desenvolvimento: so avisa que ha
    /// versao nova. Instalar NSIS por cima de um MSI deixaria duas instalacoes.
    Other,
}

/// `exe_dir_has_uninstaller`: quem chama olha `uninstall.exe` ao lado de `current_exe()`.
/// `dev`: o criterio de desenvolvimento do `main.rs` (debug ou `HUBFINANCE_DATA_DIR`); um build
/// de desenvolvimento nunca se substitui, mesmo que tenha um `uninstall.exe` ao lado.
pub fn install_kind(exe_dir_has_uninstaller: bool, dev: bool) -> InstallKind {
    if exe_dir_has_uninstaller && !dev {
        InstallKind::Nsis
    } else {
        InstallKind::Other
    }
}

/// Versao que o nome do instalador baixado carrega (`HubFinance_<v>_x64-setup.exe`): e a que
/// entra na mensagem assinada, entao um arquivo renomeado nunca confere.
#[cfg(any(windows, test))]
fn version_from_setup(setup: &Path) -> Result<Version, InstallError> {
    let name = setup.file_name().and_then(|n| n.to_str()).unwrap_or("");
    name.strip_prefix("HubFinance_")
        .and_then(|rest| rest.split('_').next())
        .and_then(Version::parse)
        .ok_or_else(|| InstallError::BadName(name.to_owned()))
}

/// Instalador e `.sig` contra a chave.
#[cfg(any(windows, test))]
fn check_signature(
    setup: &Path,
    installer: &[u8],
    signature: &[u8],
    key: &[u8; 32],
) -> Result<(), InstallError> {
    let version = version_from_setup(setup)?;
    let signature = parse_signature(signature).ok_or(InstallError::BadSignature)?;
    if verify(installer, version, &signature, key) {
        Ok(())
    } else {
        Err(InstallError::BadSignature)
    }
}

/// O `.sig` fica ao lado do instalador, como o `Checker` o grava.
#[cfg(any(windows, test))]
fn signature_path(setup: &Path) -> PathBuf {
    let mut path = setup.as_os_str().to_owned();
    path.push(".sig");
    PathBuf::from(path)
}

/// Argumentos do auxiliar; a forma que `desktop::args::parse_install_update` le.
#[cfg(any(windows, test))]
fn helper_args(setup: &Path, pid: u32, relaunch: &Path, window_open: bool) -> Vec<OsString> {
    let mut args: Vec<OsString> = vec![
        "--install-update".into(),
        setup.as_os_str().to_owned(),
        "--wait-pid".into(),
        pid.to_string().into(),
        "--relaunch".into(),
        relaunch.as_os_str().to_owned(),
    ];
    if window_open {
        args.push("--window".into());
    }
    args
}

/// Como reabrir o hub: a janela que ja estava aberta volta sem argumento; ocioso, so na
/// bandeja (`--background`), senao uma instalacao silenciosa abriria janela do nada.
#[cfg(any(windows, test))]
fn relaunch_args(window: bool) -> Vec<&'static str> {
    if window { vec![] } else { vec!["--background"] }
}

/// Marca que o auxiliar deixa quando a instalacao falha depois da espera: versao + motivo. O
/// auxiliar roda antes de config e log e reabre o hub antigo, que de outro modo reaproveitaria o
/// download conferido, ficaria `Ready` e, ocioso, tentaria de novo para sempre (um `setup /S`
/// que sempre falha reiniciaria o hub a cada minuto e deixaria os celulares sem hub).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailMark {
    pub version: Version,
    pub reason: String,
}

impl FailMark {
    #[cfg(any(windows, test))]
    fn encode(&self) -> String {
        format!("{}\n{}", self.version, self.reason)
    }

    fn decode(text: &str) -> Option<FailMark> {
        let (version, reason) = text.split_once('\n')?;
        Some(FailMark {
            version: Version::parse(version.trim())?,
            reason: reason.trim().to_owned(),
        })
    }
}

fn mark_path() -> PathBuf {
    std::env::temp_dir().join(HELPER_DIR).join("failed")
}

#[cfg(any(windows, test))]
fn write_mark_at(path: &Path, mark: &FailMark) {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(path, mark.encode());
}

/// Marca lida do disco. De uma versao que este hub ja alcancou (instalou depois, ou o
/// executavel foi trocado a mao) ela e lixo: apaga e devolve `None`.
fn read_mark_at(path: &Path, current: Version) -> Option<FailMark> {
    let mark = std::fs::read_to_string(path)
        .ok()
        .and_then(|text| FailMark::decode(&text));
    match mark {
        Some(mark) if mark.version > current => Some(mark),
        _ => {
            let _ = std::fs::remove_file(path);
            None
        }
    }
}

pub fn read_mark(current: Version) -> Option<FailMark> {
    read_mark_at(&mark_path(), current)
}

#[cfg(windows)]
fn write_mark(mark: &FailMark) {
    write_mark_at(&mark_path(), mark);
}

/// O que fica na marca depois do resultado do `setup /S`. Falha: grava versao + motivo (troca a
/// marca provisoria de `install`). Sucesso: nao mexe, de proposito. A marca provisoria diz "o
/// instalador terminou sem atualizar o hub"; quem a apaga e `read_mark_at`, so quando o hub
/// reaberto ja alcancou a versao marcada. Apagar aqui reabriria o laco de reinstalar a cada
/// minuto quando um setup sai 0 sem trocar o executavel (ex.: instalou em outra pasta).
#[cfg(any(windows, test))]
fn mark_after_result(
    version: Option<Version>,
    result: &Result<(), InstallError>,
) -> Option<FailMark> {
    match (result, version) {
        (Err(err), Some(version)) => Some(FailMark {
            version,
            reason: err.to_string(),
        }),
        _ => None,
    }
}

/// O estado que a janela mostra: a versao pronta que ja falhou ao instalar vira `Failed(motivo)`.
/// O instalador continua guardado (o botao "Reiniciar e atualizar" tenta de novo), mas, como o
/// estado deixa de ser `Ready`, a instalacao ociosa nao dispara sozinha.
pub fn apply_mark(status: UpdateStatus, mark: Option<&FailMark>) -> UpdateStatus {
    match (&status, mark) {
        (UpdateStatus::Ready(version), Some(mark))
            if Version::parse(version) == Some(mark.version) =>
        {
            // So o motivo (ja em portugues, do auxiliar): o prefixo "Não deu para atualizar:" e da view.
            UpdateStatus::Failed(mark.reason.clone())
        }
        _ => status,
    }
}

/// Passa o bastao ao auxiliar: copia o proprio executavel para `%TEMP%` e o inicia. Quem chama
/// sai logo depois (o auxiliar espera este pid acabar).
pub fn handover(setup: &Path, window_open: bool) -> Result<(), InstallError> {
    imp::handover(setup, window_open)
}

/// Modo auxiliar (chamado no comeco do `main`, antes de log, mutex e janela). `Ok` quando a
/// versao nova foi instalada e o hub reaberto. Em falha depois da espera o hub antigo e
/// reaberto, para a pessoa nunca ficar sem o hub por causa de uma atualizacao.
pub fn run(args: &InstallUpdate) -> Result<(), InstallError> {
    imp::run(args, super::PUBLIC_KEY)
}

#[cfg(windows)]
mod imp {
    use std::fs::OpenOptions;
    use std::io::Read;
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    use super::*;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    /// Compartilha so a leitura: ninguem troca o instalador entre conferir e rodar.
    const FILE_SHARE_READ: u32 = 1;

    pub fn handover(setup: &Path, window_open: bool) -> Result<(), InstallError> {
        let exe = std::env::current_exe()?;
        let dir = std::env::temp_dir().join(HELPER_DIR);
        std::fs::create_dir_all(&dir)?;
        let helper = dir.join(HELPER_EXE);
        std::fs::copy(&exe, &helper)?;
        Command::new(&helper)
            .args(helper_args(setup, std::process::id(), &exe, window_open))
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()?;
        Ok(())
    }

    fn relaunch(exe: &str, window: bool) {
        let started = Command::new(exe)
            .args(relaunch_args(window))
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
        if let Err(err) = started {
            log(&format!("nao foi possivel reabrir o hub: {err}"));
        }
    }

    /// O auxiliar roda antes do `logging::init`: so um arquivo ao lado dele guarda o motivo.
    fn log(text: &str) {
        let file = std::env::temp_dir().join(HELPER_DIR).join("update.log");
        let _ = std::fs::write(file, text);
    }

    pub fn run(args: &InstallUpdate, key: Option<[u8; 32]>) -> Result<(), InstallError> {
        if !crate::desktop::process::wait_for_exit(args.wait_pid, WAIT_OLD) {
            // O hub antigo ainda vive: reabrir criaria um segundo, instalar mataria o primeiro.
            let err = InstallError::OldStillRunning;
            log(&err.to_string());
            return Err(err);
        }
        let result = install(args, key);
        if let Err(err) = &result {
            log(&err.to_string());
        }
        let version = version_from_setup(Path::new(&args.setup)).ok();
        if let Some(mark) = mark_after_result(version, &result) {
            write_mark(&mark);
        }
        relaunch(&args.relaunch, args.window);
        result
    }

    fn install(args: &InstallUpdate, key: Option<[u8; 32]>) -> Result<(), InstallError> {
        let key = key.ok_or(InstallError::NoKey)?;
        let setup = Path::new(&args.setup);
        // Aberto sem compartilhar escrita e mantido aberto ate o instalador acabar: o arquivo
        // conferido e o executado.
        let mut file = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(setup)?;
        let mut installer = Vec::new();
        file.read_to_end(&mut installer)?;
        let signature = std::fs::read(signature_path(setup))?;
        check_signature(setup, &installer, &signature, &key)?;
        // Marca ANTES de rodar: um setup /S que sai 0 sem trocar o executavel deixaria o hub
        // `Ready` e o laco de instalar para sempre. `read_mark_at` descarta a marca quando a
        // versao em execucao ja alcancou a marcada; no fim bom ela fica, e quem a descarta e `read_mark_at`.
        if let Ok(version) = version_from_setup(setup) {
            write_mark(&FailMark {
                version,
                reason: "o instalador terminou sem atualizar o hub".to_owned(),
            });
        }
        let status = Command::new(setup)
            .arg("/S")
            .creation_flags(CREATE_NO_WINDOW)
            .status()?;
        drop(file);
        if status.success() {
            Ok(())
        } else {
            // `ExitStatus` em Display sai em ingles ("exit code: 1"): a pessoa le este texto.
            Err(InstallError::SetupFailed(match status.code() {
                Some(code) => format!("código {code}"),
                None => "encerrado sem código".to_owned(),
            }))
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;

    pub fn handover(_setup: &Path, _window_open: bool) -> Result<(), InstallError> {
        Err(InstallError::Unsupported)
    }

    pub fn run(_args: &InstallUpdate, _key: Option<[u8; 32]>) -> Result<(), InstallError> {
        Err(InstallError::Unsupported)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::args::parse_install_update;
    use crate::update::release::{installer_name, sha256_hex, signed_message, to_hex};
    use ed25519_dalek::{Signer, SigningKey};

    const SEED: [u8; 32] = [7; 32];

    fn version() -> Version {
        Version::parse("1.6.0").unwrap()
    }

    fn signed(bytes: &[u8]) -> (Vec<u8>, [u8; 32]) {
        let key = SigningKey::from_bytes(&SEED);
        let message = signed_message(version(), &sha256_hex(bytes));
        let signature = key.sign(&message).to_bytes();
        (
            to_hex(&signature).into_bytes(),
            key.verifying_key().to_bytes(),
        )
    }

    #[test]
    fn so_nsis_fora_de_desenvolvimento_se_instala() {
        assert_eq!(install_kind(true, false), InstallKind::Nsis);
        assert_eq!(install_kind(true, true), InstallKind::Other);
        assert_eq!(install_kind(false, false), InstallKind::Other);
        assert_eq!(install_kind(false, true), InstallKind::Other);
    }

    #[test]
    fn versao_vem_do_nome_do_instalador() {
        let setup = PathBuf::from(format!("C:/x/{}", installer_name(version())));
        assert_eq!(version_from_setup(&setup).unwrap(), version());
        for bad in [
            "setup.exe",
            "HubFinance_x_x64-setup.exe",
            "Outro_1.6.0_x64.exe",
        ] {
            assert!(version_from_setup(Path::new(bad)).is_err(), "{bad}");
        }
    }

    #[test]
    fn assinatura_conferida_de_novo_antes_de_instalar() {
        let setup = PathBuf::from(installer_name(version()));
        let (signature, key) = signed(b"setup");
        assert!(check_signature(&setup, b"setup", &signature, &key).is_ok());
        // Arquivo trocado depois do download, assinatura de lixo e chave de outro dono.
        assert!(check_signature(&setup, b"outro", &signature, &key).is_err());
        assert!(check_signature(&setup, b"setup", b"lixo", &key).is_err());
        let other = SigningKey::from_bytes(&[9; 32]).verifying_key().to_bytes();
        assert!(check_signature(&setup, b"setup", &signature, &other).is_err());
        // Renomeado para outra versao: a mensagem assinada muda e nao confere.
        let renamed = PathBuf::from("HubFinance_1.7.0_x64-setup.exe");
        assert!(check_signature(&renamed, b"setup", &signature, &key).is_err());
    }

    #[test]
    fn sig_fica_ao_lado_do_instalador() {
        assert_eq!(
            signature_path(Path::new("a/HubFinance_1.6.0_x64-setup.exe")),
            PathBuf::from("a/HubFinance_1.6.0_x64-setup.exe.sig")
        );
    }

    #[test]
    fn argumentos_do_auxiliar_voltam_pelo_parse() {
        for window in [false, true] {
            let args = helper_args(
                Path::new("C:/t/HubFinance_1.6.0_x64-setup.exe"),
                4242,
                Path::new("C:/Apps/HubFinance/hub_finance.exe"),
                window,
            );
            let text = args.iter().map(|a| a.to_str().unwrap().to_owned());
            let parsed = parse_install_update(text).unwrap().unwrap();
            assert_eq!(parsed.setup, "C:/t/HubFinance_1.6.0_x64-setup.exe");
            assert_eq!(parsed.wait_pid, 4242);
            assert_eq!(parsed.relaunch, "C:/Apps/HubFinance/hub_finance.exe");
            assert_eq!(parsed.window, window);
        }
    }

    #[test]
    fn hub_volta_na_bandeja_ou_com_a_janela_que_tinha() {
        assert_eq!(relaunch_args(false), ["--background"]);
        assert!(relaunch_args(true).is_empty());
    }

    #[test]
    fn marca_de_falha_vai_e_volta_do_disco() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub").join("failed");
        let mark = FailMark {
            version: version(),
            reason: "o instalador terminou com erro (código 1)".into(),
        };
        write_mark_at(&path, &mark);
        let current = Version::parse("1.5.0").unwrap();
        assert_eq!(read_mark_at(&path, current), Some(mark));
        // Marca de uma versao que o hub ja tem (ou lixo) some e nao bloqueia nada.
        assert_eq!(read_mark_at(&path, version()), None);
        assert!(!path.exists());
        std::fs::write(&path, "lixo").unwrap();
        assert_eq!(read_mark_at(&path, current), None);
    }

    #[test]
    fn sucesso_do_setup_deixa_a_marca_para_o_hub_reaberto_decidir() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("failed");
        let provisional = FailMark {
            version: version(),
            reason: "o instalador terminou sem atualizar o hub".into(),
        };
        write_mark_at(&path, &provisional);
        // Setup saiu 0: nada a gravar nem apagar.
        assert_eq!(mark_after_result(Some(version()), &Ok(())), None);
        // Hub antigo reaberto (ainda 1.5.0): a marca segue valendo e bloqueia o laco.
        let old = Version::parse("1.5.0").unwrap();
        assert_eq!(read_mark_at(&path, old), Some(provisional));
        // Hub novo (1.6.0): a marca e descartada.
        assert_eq!(read_mark_at(&path, version()), None);
    }

    #[test]
    fn falha_do_setup_grava_versao_e_motivo() {
        let err = Err(InstallError::SetupFailed("código 1".into()));
        let mark = mark_after_result(Some(version()), &err).unwrap();
        assert_eq!(mark.version, version());
        assert_eq!(mark.reason, "o instalador terminou com erro (código 1)");
        // Sem versao legivel no nome nao ha o que marcar.
        assert_eq!(mark_after_result(None, &err), None);
    }

    #[test]
    fn versao_que_ja_falhou_nao_fica_pronta_para_instalar_sozinha() {
        let mark = FailMark {
            version: version(),
            reason: "falhou".into(),
        };
        let ready = UpdateStatus::Ready("1.6.0".into());
        assert!(matches!(
            apply_mark(ready.clone(), Some(&mark)),
            UpdateStatus::Failed(m) if m == "falhou"
        ));
        // Sem marca, ou versao mais nova que a marcada: segue pronta (a nova ainda nao falhou).
        assert_eq!(apply_mark(ready.clone(), None), ready);
        let newer = UpdateStatus::Ready("1.7.0".into());
        assert_eq!(apply_mark(newer.clone(), Some(&mark)), newer);
        assert_eq!(
            apply_mark(UpdateStatus::UpToDate, Some(&mark)),
            UpdateStatus::UpToDate
        );
    }
}
