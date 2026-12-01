//! Consulta e download verificados da atualizacao (spec 2026-11-28 §10.4). A rede entra por
//! funcao (`fetch`), como no Tex: os testes usam um servidor falso em memoria e nenhum toca a
//! rede. Nada aqui instala: a entrega ao auxiliar e a troca do executavel vivem em `update::install`
//! (este modulo so decide `can_install`); tambem nao conhece toolkit nem banco.

use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::install::{InstallKind, install_kind};
use super::release::{Release, Version, installer_name, parse_signature, verify};
use crate::hub::snapshot::UpdateStatus;

/// Teto da resposta da API do GitHub.
const API_LIMIT: u64 = 1024 * 1024;
/// Teto do `.sig` (64 bytes em hex mais uma quebra de linha).
const SIGNATURE_LIMIT: u64 = 1024;
/// Teto do instalador: um servidor que anuncia mais que isso nunca enche o disco.
const INSTALLER_LIMIT: u64 = 200 * 1024 * 1024;
/// So apaga o que o proprio hub baixou: o prefixo de `installer_name`.
const PREFIX: &str = "HubFinance_";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// Orcamento da requisicao inteira (o instalador de ate 200 MB numa conexao lenta).
const TOTAL_TIMEOUT: Duration = Duration::from_secs(30 * 60);

/// O que uma consulta achou, ja com o instalador baixado e conferido quando ha chave.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    UpToDate,
    /// Ha versao mais nova, mas nada foi baixado: sem chave publica o hub so avisa (falha
    /// fechado, spec §10.3).
    Available(Version),
    Ready(Ready),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ready {
    pub version: Version,
    pub installer: PathBuf,
    pub signature: PathBuf,
}

pub struct Checker<F> {
    pub api: String,
    pub folder: PathBuf,
    pub current: Version,
    /// Recebida de fora, nunca lida da constante aqui: os testes passam a chave derivada das
    /// sementes deles. `None` = so avisa.
    pub public_key: Option<[u8; 32]>,
    /// Esta instalacao sabe se trocar sozinha (`install::install_kind` = `Nsis`). Sem isso uma
    /// versao nova so avisa: baixar 100 MB que ninguem vai instalar seria desperdicio, e
    /// instalar o NSIS por cima de um MSI deixaria duas instalacoes.
    pub can_install: bool,
    pub fetch: F,
}

impl<F: Fn(&str, u64) -> io::Result<Vec<u8>>> Checker<F> {
    /// Procura uma versao mais nova e, havendo chave, baixa o instalador (ou reaproveita um ja
    /// baixado e assinado). Apaga todo instalador velho assim que acha um mais novo, e todos
    /// quando o hub ja esta em dia.
    pub fn check(&self, emit: &dyn Fn(UpdateStatus)) -> io::Result<Outcome> {
        let answer = (self.fetch)(&self.api, API_LIMIT)?;
        let latest = Release::version_in(&answer).ok_or_else(|| invalid("não é uma release"))?;
        if latest <= self.current {
            remove_installers(&self.folder, None);
            return Ok(Outcome::UpToDate);
        }
        if !self.can_install {
            tracing::info!("instalacao que nao se atualiza sozinha: so avisa da versao {latest}");
            return Ok(Outcome::Available(latest));
        }
        let Some(public_key) = self.public_key else {
            tracing::warn!("chave de atualizacao nao configurada: so avisa da versao {latest}");
            return Ok(Outcome::Available(latest));
        };
        // Versao nova sem instalador ou sem `.sig` na release: nada a baixar, so avisa.
        let Some(release) = Release::from_json(&answer) else {
            return Ok(Outcome::Available(latest));
        };
        let name = installer_name(release.version);
        let ready = Ready {
            version: release.version,
            installer: self.folder.join(&name),
            signature: self.folder.join(format!("{name}.sig")),
        };
        remove_installers(&self.folder, Some(&name));
        if verified(&ready, &public_key) {
            return Ok(Outcome::Ready(ready));
        }
        let _ = fs::remove_file(&ready.installer);
        let _ = fs::remove_file(&ready.signature);
        emit(UpdateStatus::Downloading(release.version.to_string()));
        if release.installer.size > INSTALLER_LIMIT {
            return Err(invalid("o instalador é grande demais"));
        }
        let signature = (self.fetch)(&release.signature.url, SIGNATURE_LIMIT)?;
        let installer = (self.fetch)(&release.installer.url, release.installer.size)?;
        let valid = installer.len() as u64 == release.installer.size
            && parse_signature(&signature).is_some_and(|signature| {
                verify(&installer, release.version, &signature, &public_key)
            });
        if !valid {
            return Err(invalid("o instalador não confere com a assinatura"));
        }
        fs::create_dir_all(&self.folder)?;
        save(&ready.signature, &signature)?;
        save(&ready.installer, &installer)?;
        Ok(Outcome::Ready(ready))
    }

    /// Uma consulta inteira ja como o estado que a janela mostra. Erro vira `Failed` com o
    /// motivo, nunca derruba o hub.
    pub fn run(&self, emit: &dyn Fn(UpdateStatus)) -> (UpdateStatus, Option<Ready>) {
        emit(UpdateStatus::Checking);
        match self.check(emit) {
            Ok(Outcome::UpToDate) => (UpdateStatus::UpToDate, None),
            Ok(Outcome::Available(version)) => (UpdateStatus::Available(version.to_string()), None),
            Ok(Outcome::Ready(ready)) => {
                (UpdateStatus::Ready(ready.version.to_string()), Some(ready))
            }
            Err(error) => (UpdateStatus::Failed(error.to_string()), None),
        }
    }
}

pub type BoxFetch = Box<dyn Fn(&str, u64) -> io::Result<Vec<u8>> + Send + Sync>;

/// O que o nucleo carrega: o `Checker` e se este processo e de desenvolvimento.
pub struct Updater {
    pub checker: Checker<BoxFetch>,
    pub dev: bool,
    /// Instalacao anterior que falhou (marca do auxiliar): a versao marcada nao se instala
    /// sozinha de novo.
    pub fail_mark: Option<super::install::FailMark>,
}

impl Updater {
    /// O de verdade: `ureq`, destino de `config.rs`, downloads em `<data_dir>/updates`.
    pub fn system(data_dir: &Path, dev: bool) -> Updater {
        Updater {
            checker: Checker {
                api: crate::config::update_latest_url(
                    std::env::var_os("HUBFINANCE_UPDATE_REPO").as_deref(),
                ),
                folder: data_dir.join("updates"),
                current: Version::current(),
                public_key: super::PUBLIC_KEY,
                can_install: system_install_kind(dev) == InstallKind::Nsis,
                fetch: Box::new(http_get),
            },
            dev,
            // Em desenvolvimento (testes, `cargo run`, smoke) nao toca no %TEMP% real: ler a marca
            // pode apaga-la, e o hub instalado voltaria ao laco que ela impede.
            fail_mark: if dev {
                None
            } else {
                super::install::read_mark(Version::current())
            },
        }
    }
}

/// Olha `uninstall.exe` ao lado do executavel em execucao (spec §10.5). Fora do Windows ele
/// nunca existe, entao so avisa.
fn system_install_kind(dev: bool) -> InstallKind {
    let has_uninstaller = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join("uninstall.exe")))
        .is_some_and(|path| path.is_file());
    install_kind(has_uninstaller, dev)
}

/// Instalador e assinatura gravados batem com `public_key`.
pub fn verified(ready: &Ready, public_key: &[u8; 32]) -> bool {
    let (Ok(installer), Ok(signature)) = (fs::read(&ready.installer), fs::read(&ready.signature))
    else {
        return false;
    };
    parse_signature(&signature)
        .is_some_and(|signature| verify(&installer, ready.version, &signature, public_key))
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_owned())
}

/// Grava ao lado e renomeia: um download cortado nunca parece completo.
fn save(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut part = path.as_os_str().to_owned();
    part.push(".part");
    fs::write(&part, bytes)?;
    fs::rename(&part, path)
}

/// Apaga instaladores, assinaturas e parciais baixados, menos o instalador `keep` e o `.sig`
/// dele. Um `.part` sobrando e de um download que morreu no meio, entao sai sempre.
fn remove_installers(folder: &Path, keep: Option<&str>) {
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let kept = keep.is_some_and(|keep| name == keep || name.strip_suffix(".sig") == Some(keep));
        if name.starts_with(PREFIX) && !kept {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// Se a consulta automatica pode rodar. Em desenvolvimento nunca, ligada ou nao (spec §10.1):
/// e o que impede o smoke e o `cargo run` de falarem com o GitHub.
pub fn auto_check_allowed(auto: bool, dev: bool) -> bool {
    auto && !dev
}

/// O `fetch` real: `ureq`, com o `User-Agent` generico (nada que identifique a pessoa).
pub fn http_get(url: &str, limit: u64) -> io::Result<Vec<u8>> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_connect(Some(CONNECT_TIMEOUT))
        .timeout_global(Some(TOTAL_TIMEOUT))
        .https_only(true)
        .build()
        .into();
    let mut response = agent
        .get(url)
        .header(
            "User-Agent",
            format!("HubFinance/{}", crate::config::VERSION),
        )
        .header("Accept", "application/vnd.github+json")
        .call()
        .map_err(|error| match error {
            ureq::Error::StatusCode(code) => {
                io::Error::other(format!("o GitHub respondeu com erro {code}"))
            }
            _ => io::Error::other("sem conexão com o GitHub"),
        })?;
    let mut bytes = Vec::new();
    // Um byte a mais que o teto: passar dele e erro, nao truncamento silencioso.
    response
        .body_mut()
        .as_reader()
        .take(limit.saturating_add(1))
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(invalid("resposta maior que o limite"));
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::update::release::{sha256_hex, signed_message, to_hex};
    use ed25519_dalek::{Signer, SigningKey};
    use std::cell::RefCell;

    const API: &str = "https://api.test/latest";
    const SETUP: &str = "https://downloads.test/setup";
    const SIG: &str = "https://downloads.test/sig";
    const SEED: [u8; 32] = [7; 32];

    struct Server {
        routes: Vec<(String, Vec<u8>)>,
        asked: RefCell<Vec<String>>,
    }

    impl Server {
        fn get(&self, url: &str, limit: u64) -> io::Result<Vec<u8>> {
            self.asked.borrow_mut().push(url.to_owned());
            let body = self
                .routes
                .iter()
                .find(|(route, _)| route == url)
                .map(|(_, body)| body.clone())
                .ok_or_else(|| io::Error::other("404"))?;
            if body.len() as u64 > limit {
                return Err(io::Error::other("grande demais"));
            }
            Ok(body)
        }
    }

    fn folder() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    fn signature(installer: &[u8], version: &str) -> Vec<u8> {
        let message = signed_message(Version::parse(version).unwrap(), &sha256_hex(installer));
        let signature = SigningKey::from_bytes(&SEED).sign(&message).to_bytes();
        format!("{}\n", to_hex(&signature)).into_bytes()
    }

    fn release(version: &str, size: usize) -> Vec<u8> {
        format!(
            r#"{{"tag_name":"v{version}","assets":[{{"name":"HubFinance_{version}_x64-setup.exe","browser_download_url":"{SETUP}","size":{size}}},{{"name":"HubFinance_{version}_x64-setup.exe.sig","browser_download_url":"{SIG}","size":129}}]}}"#
        )
        .into_bytes()
    }

    fn server(version: &str, installer: &[u8], signature: Vec<u8>) -> Server {
        Server {
            routes: vec![
                (API.into(), release(version, installer.len())),
                (SETUP.into(), installer.to_vec()),
                (SIG.into(), signature),
            ],
            asked: RefCell::default(),
        }
    }

    fn empty_server() -> Server {
        Server {
            routes: Vec::new(),
            asked: RefCell::default(),
        }
    }

    fn key() -> Option<[u8; 32]> {
        Some(SigningKey::from_bytes(&SEED).verifying_key().to_bytes())
    }

    fn checker<'a>(
        server: &'a Server,
        folder: &Path,
        public_key: Option<[u8; 32]>,
    ) -> Checker<impl Fn(&str, u64) -> io::Result<Vec<u8>> + 'a> {
        Checker {
            api: API.to_owned(),
            folder: folder.to_owned(),
            current: Version::parse("1.5.0").unwrap(),
            public_key,
            can_install: true,
            fetch: move |url: &str, limit: u64| server.get(url, limit),
        }
    }

    fn names(folder: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn em_dia_quando_a_ultima_release_nao_e_mais_nova() {
        let dir = folder();
        let server = server("1.5.0", b"setup", signature(b"setup", "1.5.0"));
        assert_eq!(
            checker(&server, dir.path(), key()).check(&|_| {}).unwrap(),
            Outcome::UpToDate
        );
        assert_eq!(*server.asked.borrow(), [API]);
    }

    #[test]
    fn baixa_e_confere_uma_release_mais_nova() {
        let dir = folder();
        let server = server("1.6.0", b"setup 1.6.0", signature(b"setup 1.6.0", "1.6.0"));
        let statuses = RefCell::new(Vec::new());
        let Outcome::Ready(ready) = checker(&server, dir.path(), key())
            .check(&|status| statuses.borrow_mut().push(status))
            .unwrap()
        else {
            panic!("esperava Ready");
        };
        assert_eq!(ready.version, Version::parse("1.6.0").unwrap());
        assert_eq!(
            ready.installer,
            dir.path().join("HubFinance_1.6.0_x64-setup.exe")
        );
        assert_eq!(fs::read(&ready.installer).unwrap(), b"setup 1.6.0");
        assert_eq!(
            *statuses.borrow(),
            [UpdateStatus::Downloading("1.6.0".into())]
        );
        assert_eq!(
            names(dir.path()),
            [
                "HubFinance_1.6.0_x64-setup.exe",
                "HubFinance_1.6.0_x64-setup.exe.sig"
            ]
        );
    }

    #[test]
    fn sem_chave_so_avisa_e_nao_baixa_nada() {
        let dir = folder();
        let server = server("1.6.0", b"setup", signature(b"setup", "1.6.0"));
        let outcome = checker(&server, dir.path(), None).check(&|_| {}).unwrap();
        assert_eq!(
            outcome,
            Outcome::Available(Version::parse("1.6.0").unwrap())
        );
        assert_eq!(*server.asked.borrow(), [API]);
        assert!(names(dir.path()).is_empty());
    }

    #[test]
    fn instalacao_que_nao_se_atualiza_so_avisa_e_nao_baixa_nada() {
        let dir = folder();
        let server = server("1.6.0", b"setup", signature(b"setup", "1.6.0"));
        let mut checker = checker(&server, dir.path(), key());
        checker.can_install = false;
        assert_eq!(
            checker.check(&|_| {}).unwrap(),
            Outcome::Available(Version::parse("1.6.0").unwrap())
        );
        assert_eq!(*server.asked.borrow(), [API]);
        assert!(names(dir.path()).is_empty());
    }

    #[test]
    fn reaproveita_um_download_conferido() {
        let dir = folder();
        let server = server("1.6.0", b"setup", signature(b"setup", "1.6.0"));
        let checker = checker(&server, dir.path(), key());
        checker.check(&|_| {}).unwrap();
        server.asked.borrow_mut().clear();
        let statuses = RefCell::new(Vec::new());
        let outcome = checker
            .check(&|status| statuses.borrow_mut().push(status))
            .unwrap();
        assert!(matches!(outcome, Outcome::Ready(_)));
        assert_eq!(*server.asked.borrow(), [API]);
        assert!(statuses.borrow().is_empty());
    }

    #[test]
    fn recusa_instalador_que_nao_confere_com_a_assinatura() {
        let dir = folder();
        for signature in [
            signature(b"outro", "1.6.0"),
            signature(b"setup", "1.5.9"),
            b"nao e hex".to_vec(),
        ] {
            let server = server("1.6.0", b"setup", signature);
            assert!(checker(&server, dir.path(), key()).check(&|_| {}).is_err());
            assert!(names(dir.path()).is_empty());
        }
    }

    #[test]
    fn recusa_assinatura_de_outra_chave() {
        let dir = folder();
        let server = server("1.6.0", b"setup", signature(b"setup", "1.6.0"));
        let other = Some(SigningKey::from_bytes(&[9; 32]).verifying_key().to_bytes());
        assert!(checker(&server, dir.path(), other).check(&|_| {}).is_err());
        assert!(names(dir.path()).is_empty());
    }

    #[test]
    fn recusa_instalador_de_tamanho_errado() {
        let dir = folder();
        for size in [4, 10] {
            let mut server = server("1.6.0", b"setup", signature(b"setup", "1.6.0"));
            server.routes[0].1 = release("1.6.0", size);
            assert!(checker(&server, dir.path(), key()).check(&|_| {}).is_err());
            assert!(names(dir.path()).is_empty());
        }
    }

    #[test]
    fn resposta_que_nao_e_release_e_erro_e_preserva_os_downloads() {
        let dir = folder();
        let mut server = server("1.6.0", b"setup", signature(b"setup", "1.6.0"));
        checker(&server, dir.path(), key()).check(&|_| {}).unwrap();
        let bad_tag = String::from_utf8(release("1.6.0", 5))
            .unwrap()
            .replace("\"v1.6.0\"", "\"latest\"");
        for answer in [b"nao e json".to_vec(), bad_tag.into_bytes()] {
            server.routes[0].1 = answer;
            assert!(checker(&server, dir.path(), key()).check(&|_| {}).is_err());
            assert_eq!(names(dir.path()).len(), 2);
        }
    }

    #[test]
    fn release_nova_sem_assinatura_so_avisa() {
        let dir = folder();
        let mut server = server("1.6.0", b"setup", signature(b"setup", "1.6.0"));
        server.routes[0].1 = String::from_utf8(release("1.6.0", 5))
            .unwrap()
            .replace("HubFinance_1.6.0_x64-setup.exe.sig", "notas.txt")
            .into_bytes();
        let outcome = checker(&server, dir.path(), key()).check(&|_| {}).unwrap();
        assert_eq!(
            outcome,
            Outcome::Available(Version::parse("1.6.0").unwrap())
        );
        assert_eq!(*server.asked.borrow(), [API]);
    }

    #[test]
    fn apaga_download_que_falha_na_conferencia_antes_de_baixar_de_novo() {
        let dir = folder();
        fs::write(dir.path().join("HubFinance_1.6.0_x64-setup.exe"), b"mau").unwrap();
        fs::write(
            dir.path().join("HubFinance_1.6.0_x64-setup.exe.sig"),
            signature(b"setup", "1.6.0"),
        )
        .unwrap();
        let mut server = server("1.6.0", b"setup", signature(b"setup", "1.6.0"));
        server.routes.retain(|(route, _)| route != SETUP);
        assert!(checker(&server, dir.path(), key()).check(&|_| {}).is_err());
        assert!(names(dir.path()).is_empty());
    }

    #[test]
    fn guarda_so_o_instalador_da_release_mais_nova() {
        let dir = folder();
        for name in [
            "HubFinance_1.5.9_x64-setup.exe",
            "HubFinance_1.5.9_x64-setup.exe.sig",
            "HubFinance_1.6.0_x64-setup.exe.part",
            "notas.txt",
        ] {
            fs::write(dir.path().join(name), b"x").unwrap();
        }
        let novo = server("1.6.0", b"setup", signature(b"setup", "1.6.0"));
        checker(&novo, dir.path(), key()).check(&|_| {}).unwrap();
        assert_eq!(
            names(dir.path()),
            [
                "HubFinance_1.6.0_x64-setup.exe",
                "HubFinance_1.6.0_x64-setup.exe.sig",
                "notas.txt"
            ]
        );
        let atual = server("1.5.0", b"setup", signature(b"setup", "1.5.0"));
        checker(&atual, dir.path(), key()).check(&|_| {}).unwrap();
        assert_eq!(names(dir.path()), ["notas.txt"]);
    }

    #[test]
    fn falha_de_rede_e_erro() {
        let dir = folder();
        let server = empty_server();
        assert!(checker(&server, dir.path(), key()).check(&|_| {}).is_err());
    }

    #[test]
    fn run_traduz_cada_resultado_no_estado_da_janela() {
        let dir = folder();
        let em_dia = server("1.5.0", b"s", signature(b"s", "1.5.0"));
        let seen = RefCell::new(Vec::new());
        let (status, ready) =
            checker(&em_dia, dir.path(), key()).run(&|s| seen.borrow_mut().push(s));
        assert_eq!((status, ready), (UpdateStatus::UpToDate, None));
        assert_eq!(*seen.borrow(), [UpdateStatus::Checking]);

        let novo = server("1.6.0", b"s", signature(b"s", "1.6.0"));
        let (status, ready) = checker(&novo, dir.path(), key()).run(&|_| {});
        assert_eq!(status, UpdateStatus::Ready("1.6.0".into()));
        assert!(ready.is_some());

        let (status, ready) = checker(&novo, dir.path(), None).run(&|_| {});
        assert_eq!(status, UpdateStatus::Available("1.6.0".into()));
        assert!(ready.is_none());

        let vazio = empty_server();
        let (status, _) = checker(&vazio, dir.path(), key()).run(&|_| {});
        assert!(matches!(status, UpdateStatus::Failed(_)));
    }

    #[test]
    fn consulta_que_falha_depois_de_pronta_nao_devolve_instalador() {
        let dir = folder();
        let novo = server("1.6.0", b"s", signature(b"s", "1.6.0"));
        let (_, ready) = checker(&novo, dir.path(), key()).run(&|_| {});
        assert!(ready.is_some());
        let vazio = empty_server();
        let (status, ready) = checker(&vazio, dir.path(), key()).run(&|_| {});
        assert!(matches!(status, UpdateStatus::Failed(_)));
        assert!(ready.is_none());
    }

    #[test]
    fn consulta_automatica_so_ligada_e_fora_de_desenvolvimento() {
        assert!(auto_check_allowed(true, false));
        assert!(!auto_check_allowed(false, false));
        assert!(!auto_check_allowed(true, true));
        assert!(!auto_check_allowed(false, true));
    }
}
