//! O que a janela pede ao mundo de fora. A transicao de estado nao abre janela, nao grava
//! arquivo nem mexe na area de transferencia: descreve o efeito, e cada toolkit o executa. Sem
//! isso o mesmo `update` nao serviria aos dois toolkits, e os testes teriam de montar um
//! executor de tarefas para conferir "isto salvou as preferencias".

use std::path::PathBuf;
use std::time::Duration;

use crate::config::UiPrefs;
use crate::ui_model::app::Msg;

#[derive(Debug, Clone)]
pub enum Effect {
    /// Abre a janela (e guarda o id dela no estado, para os botoes da barra nao esperarem).
    OpenWindow,
    /// Desminimiza e pede foco para a janela que ja existe.
    FocusWindow,
    CloseWindow,
    Minimize,
    ToggleMaximize,
    /// Pergunta ao sistema se a janela esta maximizada; a resposta volta como mensagem.
    QueryMaximized,
    StartDrag,
    /// Devolve a mensagem ao `update` depois do prazo (toasts, "Copiado", desligamento com garantia).
    After(Duration, Msg),
    SavePrefs(UiPrefs),
    CopyToClipboard(String),
    /// Abre a URL no navegador; se o sistema recusar, volta `Msg::OpenUrlFailed`.
    OpenUrl(&'static str),
    /// Abre a pasta no gerenciador de arquivos ("Abrir pasta" de Ajustes).
    OpenFolder(PathBuf),
    FocusNext,
    FocusPrevious,
    ScrollToTop,
    /// Entrega o instalador ao auxiliar (copia do hub em `%TEMP%`) ANTES de desligar o nucleo.
    /// Quem executa devolve `Msg::InstallPrepared` ou `Msg::InstallFailed(motivo)`; o auxiliar
    /// espera este processo acabar.
    PrepareInstall {
        setup: PathBuf,
        window_open: bool,
    },
    /// Encerra o processo (e acorda o laco de eventos se nao houver janela).
    Exit,
}
