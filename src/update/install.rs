//! Instalacao da versao nova (spec 2026-11-28 §10.5). Aqui so a decisao pura; a troca no
//! Windows entra na Tarefa 36b.

/// Quem instalou o hub decide se ele pode se atualizar sozinho.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)] // usado na Tarefa 36b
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
#[allow(dead_code)] // usado na Tarefa 36b
pub fn install_kind(exe_dir_has_uninstaller: bool, dev: bool) -> InstallKind {
    if exe_dir_has_uninstaller && !dev {
        InstallKind::Nsis
    } else {
        InstallKind::Other
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn so_nsis_fora_de_desenvolvimento_se_instala() {
        assert_eq!(install_kind(true, false), InstallKind::Nsis);
        assert_eq!(install_kind(true, true), InstallKind::Other);
        assert_eq!(install_kind(false, false), InstallKind::Other);
        assert_eq!(install_kind(false, true), InstallKind::Other);
    }
}
