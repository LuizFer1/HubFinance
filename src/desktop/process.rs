//! Espera de outro processo. Fica em `desktop/` porque e o unico modulo que conhece
//! `windows-sys`; o auxiliar de atualizacao (`update/install.rs`) so recebe um `bool`.

use std::time::Duration;

/// Espera o processo terminar. Pid que ja nao existe conta como terminado; `false` = ainda vive
/// depois de `limit`.
#[cfg(windows)]
pub fn wait_for_exit(pid: u32, limit: Duration) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
    };

    // SAFETY: so abre um handle de sincronizacao; NULL (processo ja morto) e tratado.
    let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
    if handle.is_null() {
        return true;
    }
    let millis = u32::try_from(limit.as_millis()).unwrap_or(u32::MAX);
    // SAFETY: handle valido e nosso.
    let waited = unsafe { WaitForSingleObject(handle, millis) };
    // SAFETY: handle valido, nosso, nao usado depois.
    unsafe { CloseHandle(handle) };
    waited == WAIT_OBJECT_0
}

/// Fora do Windows nao ha auxiliar de instalacao: ninguem chama isto.
#[cfg(not(windows))]
#[allow(dead_code, reason = "o auxiliar de instalacao so existe no Windows")]
pub fn wait_for_exit(_pid: u32, _limit: Duration) -> bool {
    true
}
