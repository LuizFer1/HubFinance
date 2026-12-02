//! Icone ao lado do relogio: tooltip e desenho conforme o estado do hub, e o menu do design
//! (Sistema): Abrir / Desligar ou Ligar hub / Iniciar com o Windows / Sair. A parte pura (texto,
//! icone por estado, itens do menu, ids) e testada; a criacao do icone e so Windows.

use crate::hub::snapshot::Status;

/// Ids dos itens do menu; o handler os compara com `MenuId: PartialEq<&str>`.
#[cfg_attr(not(windows), allow(dead_code, reason = "so o codigo Windows usa"))]
pub const MENU_OPEN: &str = "abrir";
#[cfg_attr(not(windows), allow(dead_code, reason = "so o codigo Windows usa"))]
pub const MENU_QUIT: &str = "sair";
#[cfg_attr(not(windows), allow(dead_code, reason = "so o codigo Windows usa"))]
pub const MENU_STOP: &str = "desligar-hub";
#[cfg_attr(not(windows), allow(dead_code, reason = "so o codigo Windows usa"))]
pub const MENU_START: &str = "ligar-hub";
#[cfg_attr(not(windows), allow(dead_code, reason = "so o codigo Windows usa"))]
pub const MENU_AUTOSTART: &str = "iniciar-com-o-windows";
const MENU_HEADER: &str = "cabecalho";

/// Uma linha do menu da bandeja. Dado puro: quem decide os itens e `menu_entries` (testada);
/// a troca no `tray-icon` fica atras do trait `Desktop`, para teste nenhum criar menu Win32.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MenuEntry {
    Item {
        id: &'static str,
        /// Com `\t` o Win32 alinha o que vem depois na coluna da direita (a "dica" cinza do
        /// design); o menu nativo nao tem outro jeito de ter duas colunas.
        label: String,
        enabled: bool,
        /// `Some` = item marcavel ("Iniciar com o Windows").
        checked: Option<bool>,
    },
    Separator,
}

fn item(id: &'static str, label: &str) -> MenuEntry {
    MenuEntry::Item {
        id,
        label: label.to_string(),
        enabled: true,
        checked: None,
    }
}

/// Os itens do menu para o estado do hub. `autostart` e o que o sistema diz (`None` = sem a
/// opcao: a linha nao aparece). Ligado, "Desligar hub" para o servidor e deixa o processo na
/// bandeja; desligado (ou com falha), "Ligar hub" sobe de novo. "Conectar um celular" e "Copiar
/// endereco" saem: o design os tirou e a tela Conexao tem o pareamento fixo.
pub fn menu_entries(status: &Status, autostart: Option<bool>) -> Vec<MenuEntry> {
    let header = |text: String| MenuEntry::Item {
        id: MENU_HEADER,
        label: text,
        enabled: false,
        checked: None,
    };
    let autostart_item = autostart.map(|on| MenuEntry::Item {
        id: MENU_AUTOSTART,
        label: "Iniciar com o Windows".to_string(),
        enabled: true,
        checked: Some(on),
    });
    let mut entries = Vec::new();
    match status {
        Status::Off | Status::Stopped | Status::Failed(_) => {
            let text = if matches!(status, Status::Failed(_)) {
                "Hub com erro"
            } else {
                "Hub desligado"
            };
            entries.push(header(text.to_string()));
            entries.push(MenuEntry::Separator);
            entries.push(item(MENU_START, "Ligar hub"));
            entries.push(item(MENU_OPEN, "Abrir HubFinance"));
            if let Some(a) = autostart_item {
                entries.push(MenuEntry::Separator);
                entries.push(a);
            }
            entries.push(MenuEntry::Separator);
            entries.push(item(MENU_QUIT, "Sair"));
        }
        Status::Starting | Status::Running | Status::NoNetwork | Status::Stopping => {
            let state = match status {
                Status::Starting => "Iniciando",
                Status::NoNetwork => "Hub ligado, sem rede",
                Status::Stopping => "Desligando",
                _ => "Hub ligado",
            };
            entries.push(header(format!("{} · {state}", crate::config::HUB_NAME)));
            entries.push(MenuEntry::Separator);
            entries.push(item(MENU_OPEN, "Abrir HubFinance"));
            entries.push(item(MENU_STOP, "Desligar hub\tfica na bandeja"));
            if let Some(a) = autostart_item {
                entries.push(MenuEntry::Separator);
                entries.push(a);
            }
            entries.push(MenuEntry::Separator);
            entries.push(item(MENU_QUIT, "Sair\tdesliga o hub"));
        }
    }
    entries
}

/// Desenho do icone da bandeja. Quatro estados, cada um com desenho para barra clara e para escura
/// (ver `icon_file`): no tamanho da barra (16 px) so um ponto de cor no canto se le, e o
/// tooltip diz o resto.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TrayIcon {
    /// O icone do programa, sem ponto.
    #[default]
    Normal,
    /// Ponto laranja: o hub esta no ar mas algo pede atencao (sem rede local).
    Attention,
    /// Ponto vermelho: o hub nao subiu; a janela mostra o erro.
    Error,
    /// Servidor parado: o desenho some a 45%, sem ponto.
    Off,
}

/// Nome do PNG embutido por estado **e** pelo tema da barra de tarefas. A barra e do Windows e
/// pode divergir do tema do app: um desenho escuro sobre barra escura some, por isso os dois.
/// `None` (o sistema nao diz) vale como barra escura, o padrao do Windows.
#[cfg_attr(not(windows), allow(dead_code, reason = "so o codigo Windows usa"))]
pub fn icon_file(kind: TrayIcon, taskbar_dark: Option<bool>) -> &'static str {
    let dark = taskbar_dark.unwrap_or(true);
    match (kind, dark) {
        (TrayIcon::Normal, true) => "tray-on-dark.png",
        (TrayIcon::Normal, false) => "tray-on-light.png",
        (TrayIcon::Attention, true) => "tray-offline-dark.png",
        (TrayIcon::Attention, false) => "tray-offline-light.png",
        (TrayIcon::Error, true) => "tray-error-dark.png",
        (TrayIcon::Error, false) => "tray-error-light.png",
        (TrayIcon::Off, true) => "tray-off-dark.png",
        (TrayIcon::Off, false) => "tray-off-light.png",
    }
}

/// So o estado do nucleo decide. Aparelho removido com dados a decidir fica de fora: o "Depois"
/// do aviso vale so para a sessao, e o ponto voltaria a cada boot sem a pessoa ter como
/// tira-lo sem decidir; o aviso na janela ja cobre esse caso.
pub fn icon_for(status: &Status) -> TrayIcon {
    match status {
        Status::NoNetwork => TrayIcon::Attention,
        Status::Failed(_) => TrayIcon::Error,
        Status::Off => TrayIcon::Off,
        Status::Starting | Status::Running | Status::Stopping | Status::Stopped => TrayIcon::Normal,
    }
}

/// `active_devices` = aparelhos nao revogados. Curto de proposito: o Windows corta em 127
/// caracteres e o tooltip e lido de relance.
pub fn tooltip(status: &Status, active_devices: usize) -> String {
    let state = match status {
        Status::Starting => "iniciando".to_string(),
        Status::Running => match active_devices {
            0 => "ligado · nenhum aparelho".to_string(),
            1 => "ligado · 1 aparelho".to_string(),
            n => format!("ligado · {n} aparelhos"),
        },
        Status::NoNetwork => "ligado, sem rede".to_string(),
        Status::Stopping => "desligando".to_string(),
        Status::Off | Status::Stopped => "desligado".to_string(),
        Status::Failed(_) => "com erro, abra para ver".to_string(),
    };
    format!("{} — {state}", crate::config::HUB_NAME)
}

#[cfg(windows)]
pub use win::{Tray, copy_text, install};

#[cfg(windows)]
mod win {
    use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
    use tray_icon::{
        Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
    };

    use super::{
        MENU_AUTOSTART, MENU_OPEN, MENU_QUIT, MENU_START, MENU_STOP, MenuEntry, TrayIcon as Kind,
        menu_entries, tooltip,
    };
    use crate::desktop::{DesktopEvent, EventSender};
    use crate::hub::snapshot::Status;

    /// 32 px: o Windows reduz para 16 na barra; os PNG sao independentes do `build.rs`
    /// (o `winresource` so avisa quando falha, e ai `Icon::from_resource` nao acharia nada).
    /// Gerados por `scripts/gen-icon.py` e commitados; o teste `pngs_cobrem_icon_file` garante que
    /// todo nome devolvido por `icon_file` esta aqui.
    pub(super) const PNGS: [(&str, &[u8]); 8] = [
        (
            "tray-on-dark.png",
            include_bytes!("../../assets/icon/tray-on-dark.png"),
        ),
        (
            "tray-on-light.png",
            include_bytes!("../../assets/icon/tray-on-light.png"),
        ),
        (
            "tray-offline-dark.png",
            include_bytes!("../../assets/icon/tray-offline-dark.png"),
        ),
        (
            "tray-offline-light.png",
            include_bytes!("../../assets/icon/tray-offline-light.png"),
        ),
        (
            "tray-error-dark.png",
            include_bytes!("../../assets/icon/tray-error-dark.png"),
        ),
        (
            "tray-error-light.png",
            include_bytes!("../../assets/icon/tray-error-light.png"),
        ),
        (
            "tray-off-dark.png",
            include_bytes!("../../assets/icon/tray-off-dark.png"),
        ),
        (
            "tray-off-light.png",
            include_bytes!("../../assets/icon/tray-off-light.png"),
        ),
    ];

    /// Guarda o `TrayIcon`: o icone some quando a ultima copia e descartada. As oito imagens
    /// (4 estados x 2 temas) sao decodificadas uma vez, no `install`: trocar de estado nao le PNG de novo.
    pub struct Tray {
        icon: TrayIcon,
        icons: Vec<(&'static str, Icon)>,
    }

    fn build_menu(entries: &[MenuEntry]) -> Result<Menu, String> {
        let menu = Menu::new();
        for entry in entries {
            let added = match entry {
                MenuEntry::Separator => menu.append(&PredefinedMenuItem::separator()),
                MenuEntry::Item {
                    id,
                    label,
                    enabled,
                    checked: None,
                } => menu.append(&MenuItem::with_id(*id, label, *enabled, None)),
                MenuEntry::Item {
                    id,
                    label,
                    enabled,
                    checked: Some(on),
                } => menu.append(&CheckMenuItem::with_id(*id, label, *enabled, *on, None)),
            };
            added.map_err(|e| format!("menu da bandeja: {e}"))?;
        }
        Ok(menu)
    }

    fn decode(png: &[u8]) -> Result<Icon, String> {
        let image = image::load_from_memory(png)
            .map_err(|e| format!("icone da bandeja: {e}"))?
            .into_rgba8();
        let (width, height) = image.dimensions();
        Icon::from_rgba(image.into_raw(), width, height)
            .map_err(|e| format!("icone da bandeja: {e}"))
    }

    /// Chamar na thread principal, antes de o laco de eventos da janela subir: a crate cria um HWND
    /// oculto na thread chamadora e as mensagens dele sao entregues pelo laco de mensagens
    /// da thread principal, que roda nessa mesma thread. Os handlers rodam dentro desse laco e so empurram no canal.
    pub fn install(tx: EventSender, taskbar_dark: Option<bool>) -> Result<Tray, String> {
        let icons = PNGS
            .iter()
            .map(|(name, bytes)| decode(bytes).map(|icon| (*name, icon)))
            .collect::<Result<Vec<_>, _>>()?;
        // Mesmo criterio do `set_icon`: o primeiro desenho ja sai no tema da barra, pois so ha
        // nova troca quando o estado muda.
        let first = super::icon_file(Kind::Normal, taskbar_dark);
        let normal = icons
            .iter()
            .find(|(name, _)| *name == first)
            .map(|(_, icon)| icon.clone())
            .ok_or("icone da bandeja ausente")?;

        // O primeiro menu ja sai no estado de partida; a UI o refaz a cada mudanca de status.
        let menu = build_menu(&menu_entries(
            &Status::Starting,
            crate::desktop::autostart::is_enabled(),
        ))?;

        let menu_tx = tx.clone();
        MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
            let message = if event.id == MENU_OPEN {
                DesktopEvent::OpenWindow
            } else if event.id == MENU_STOP {
                DesktopEvent::StopServer
            } else if event.id == MENU_START {
                DesktopEvent::StartServer
            } else if event.id == MENU_AUTOSTART {
                DesktopEvent::ToggleAutostart
            } else if event.id == MENU_QUIT {
                DesktopEvent::Quit
            } else {
                return;
            };
            // Receptor caiu = UI saindo: nada a fazer.
            let _ = menu_tx.unbounded_send(message);
        }));
        // Clique simples esquerdo abre (convencao do Windows); `DoubleClick` chega depois de
        // dois `Click`, entao ja esta coberto. O menu fica no botao direito.
        TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                let _ = tx.unbounded_send(DesktopEvent::OpenWindow);
            }
        }));

        let icon = TrayIconBuilder::new()
            .with_icon(normal.clone())
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .with_tooltip(tooltip(&Status::Starting, 0))
            .build()
            .map_err(|e| format!("bandeja: {e}"))?;
        Ok(Tray { icon, icons })
    }

    impl Tray {
        /// `false` = o sistema recusou; a UI tenta de novo no proximo snapshot ou tique.
        pub fn set_tooltip(&self, text: &str) -> bool {
            match self.icon.set_tooltip(Some(text)) {
                Ok(()) => true,
                Err(e) => {
                    tracing::warn!("tooltip da bandeja: {e}");
                    false
                }
            }
        }

        /// Troca o menu inteiro: o conjunto de itens muda com o estado (Desligar x Ligar) e um
        /// item ja criado nao troca de id. `false` = recusado; a UI tenta de novo.
        pub fn set_menu(&self, entries: &[MenuEntry]) -> bool {
            match build_menu(entries) {
                Ok(menu) => {
                    self.icon.set_menu(Some(Box::new(menu)));
                    true
                }
                Err(e) => {
                    tracing::warn!("{e}");
                    false
                }
            }
        }

        /// `false` = o sistema recusou (Explorer reiniciando, por exemplo).
        pub fn set_icon(&self, kind: Kind, taskbar_dark: Option<bool>) -> bool {
            // Tema recebido da UI, que o le a cada tique: a barra pode mudar de tema com o hub
            // ligado, e reler aqui deixaria o que a UI compara diferente do que desenhamos.
            let name = super::icon_file(kind, taskbar_dark);
            let Some((_, icon)) = self.icons.iter().find(|(n, _)| *n == name) else {
                return false;
            };
            match self.icon.set_icon(Some(icon.clone())) {
                Ok(()) => true,
                Err(e) => {
                    tracing::warn!("icone da bandeja: {e}");
                    false
                }
            }
        }
    }

    /// Texto na area de transferencia pelo Win32. Nao pelo toolkit: a area de transferencia dele
    /// pode nascer desconectada e volta a isso quando a janela fecha, e ai a escrita some calada; o
    /// "Copiar endereco" da bandeja e justamente o caso sem janela.
    ///
    /// O bloco e alocado e preenchido **antes** de abrir a area: uma falha de memoria nao pode
    /// chegar ao `EmptyClipboard` e apagar o que a pessoa tinha copiado.
    ///
    /// HWND nulo: a documentacao de `OpenClipboard` diz que, aberta sem janela, o
    /// `EmptyClipboard` deixa o dono nulo e "isso faz o `SetClipboardData` falhar". Na pratica o
    /// Windows 10/11 aceita (e o que a `clipboard-win` faz por padrao), e o hub nao tem um HWND
    /// proprio a mao: o da bandeja e interno da `tray-icon`. **Conferir na validacao** (copiar
    /// com a janela fechada e colar); se falhar, o erro vai para o log e o caminho e criar uma
    /// janela so de mensagens para ser a dona.
    pub fn copy_text(text: &str) -> Result<(), String> {
        use windows_sys::Win32::Foundation::GlobalFree;
        use windows_sys::Win32::System::DataExchange::{
            CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
        };
        use windows_sys::Win32::System::Memory::{
            GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock,
        };
        use windows_sys::Win32::System::Ole::CF_UNICODETEXT;

        /// Outro programa pode estar com a area aberta por um instante (gerenciadores de
        /// historico, por exemplo): algumas tentativas curtas antes de desistir.
        const OPEN_TRIES: u32 = 5;
        const OPEN_WAIT: std::time::Duration = std::time::Duration::from_millis(10);

        let wide = crate::desktop::wide(text);
        let bytes = std::mem::size_of_val(wide.as_slice());
        // SAFETY: chamadas Win32 na ordem documentada. O bloco tem o tamanho exato do texto com
        // NUL e e copiado enquanto travado. Ate o `SetClipboardData` aceitar ele e nosso e e
        // liberado em todo caminho de erro; depois passa a ser do sistema e nao se libera. A
        // area de transferencia e sempre fechada depois de aberta.
        unsafe {
            let block = GlobalAlloc(GMEM_MOVEABLE, bytes);
            if block.is_null() {
                return Err("sem memoria para copiar".into());
            }
            let target = GlobalLock(block).cast::<u16>();
            if target.is_null() {
                GlobalFree(block);
                return Err("sem memoria para copiar".into());
            }
            std::ptr::copy_nonoverlapping(wide.as_ptr(), target, wide.len());
            GlobalUnlock(block);

            let mut opened = false;
            for attempt in 0..OPEN_TRIES {
                if attempt > 0 {
                    std::thread::sleep(OPEN_WAIT);
                }
                if OpenClipboard(std::ptr::null_mut()) != 0 {
                    opened = true;
                    break;
                }
            }
            if !opened {
                GlobalFree(block);
                return Err("area de transferencia ocupada".into());
            }
            let result = if EmptyClipboard() == 0 {
                GlobalFree(block);
                Err("nao deu para limpar a area de transferencia".to_string())
            } else if SetClipboardData(u32::from(CF_UNICODETEXT), block).is_null() {
                GlobalFree(block);
                Err("o sistema recusou a copia".to_string())
            } else {
                Ok(())
            };
            CloseClipboard();
            result
        }
    }
}

#[cfg(all(test, windows))]
mod win_tests {
    use super::{TrayIcon, icon_file, win::PNGS};

    /// Nome fora de `PNGS` faria `install` falhar ou `set_icon` devolver `false` para sempre.
    #[test]
    fn pngs_cobrem_icon_file() {
        for kind in [
            TrayIcon::Normal,
            TrayIcon::Attention,
            TrayIcon::Error,
            TrayIcon::Off,
        ] {
            for dark in [None, Some(true), Some(false)] {
                let name = icon_file(kind, dark);
                assert!(PNGS.iter().any(|(n, _)| *n == name), "{name}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hub::snapshot::Status;

    #[test]
    fn tooltip_por_estado() {
        assert_eq!(tooltip(&Status::Starting, 0), "HubFinance — iniciando");
        assert_eq!(
            tooltip(&Status::Running, 0),
            "HubFinance — ligado · nenhum aparelho"
        );
        assert_eq!(
            tooltip(&Status::Running, 1),
            "HubFinance — ligado · 1 aparelho"
        );
        assert_eq!(
            tooltip(&Status::Running, 2),
            "HubFinance — ligado · 2 aparelhos"
        );
        assert_eq!(
            tooltip(&Status::NoNetwork, 3),
            "HubFinance — ligado, sem rede"
        );
        assert_eq!(tooltip(&Status::Stopping, 1), "HubFinance — desligando");
        assert_eq!(tooltip(&Status::Stopped, 1), "HubFinance — desligado");
        assert_eq!(tooltip(&Status::Off, 1), "HubFinance — desligado");
        assert_eq!(
            tooltip(&Status::Failed("porta ocupada".into()), 1),
            "HubFinance — com erro, abra para ver"
        );
    }

    #[test]
    fn tooltip_cabe_no_limite_do_windows() {
        // NOTIFYICONDATAW.szTip tem 128 WCHAR com o NUL; 64 deixa folga para qualquer contagem.
        for status in [
            Status::Starting,
            Status::Running,
            Status::NoNetwork,
            Status::Stopping,
            Status::Stopped,
            Status::Failed("x".repeat(500)),
        ] {
            assert!(tooltip(&status, 999_999).encode_utf16().count() <= 64);
        }
    }

    #[test]
    fn ids_do_menu_sao_distintos_e_ascii() {
        let ids = [
            MENU_OPEN,
            MENU_QUIT,
            MENU_STOP,
            MENU_START,
            MENU_AUTOSTART,
            MENU_HEADER,
        ];
        for (i, a) in ids.iter().enumerate() {
            assert!(a.is_ascii(), "{a}");
            for b in &ids[i + 1..] {
                assert_ne!(a, b);
            }
        }
    }

    #[test]
    fn icone_por_estado() {
        assert_eq!(icon_for(&Status::Starting), TrayIcon::Normal);
        assert_eq!(icon_for(&Status::Running), TrayIcon::Normal);
        assert_eq!(icon_for(&Status::NoNetwork), TrayIcon::Attention);
        assert_eq!(icon_for(&Status::Stopping), TrayIcon::Normal);
        assert_eq!(icon_for(&Status::Stopped), TrayIcon::Normal);
        assert_eq!(icon_for(&Status::Off), TrayIcon::Off);
        assert_eq!(
            icon_for(&Status::Failed("porta ocupada".into())),
            TrayIcon::Error
        );
    }

    /// Todo estado x tema da barra tem PNG embutido, 32 px, e o nome vem de `icon_file`.
    #[test]
    fn icone_por_estado_e_tema_da_barra() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/icon");
        let mut seen = std::collections::HashSet::new();
        for kind in [
            TrayIcon::Normal,
            TrayIcon::Attention,
            TrayIcon::Error,
            TrayIcon::Off,
        ] {
            for dark in [Some(true), Some(false)] {
                let name = icon_file(kind, dark);
                assert!(seen.insert(name), "{name} repetido");
                let bytes = std::fs::read(dir.join(name)).unwrap();
                assert!(
                    bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]),
                    "{name}"
                );
                assert_eq!(&bytes[16..24], &[0, 0, 0, 32, 0, 0, 0, 32], "{name}");
            }
        }
        assert_eq!(seen.len(), 8);
    }

    #[test]
    fn barra_sem_resposta_vale_escura() {
        for kind in [
            TrayIcon::Normal,
            TrayIcon::Error,
            TrayIcon::Attention,
            TrayIcon::Off,
        ] {
            assert_eq!(icon_file(kind, None), icon_file(kind, Some(true)));
        }
        assert_eq!(
            icon_file(TrayIcon::Normal, Some(false)),
            "tray-on-light.png"
        );
    }

    fn labels(entries: &[MenuEntry]) -> Vec<String> {
        entries
            .iter()
            .map(|e| match e {
                MenuEntry::Separator => "---".to_string(),
                MenuEntry::Item { label, .. } => label.clone(),
            })
            .collect()
    }

    #[test]
    fn menu_ligado_tem_os_itens_do_design() {
        let entries = menu_entries(&Status::Running, Some(false));
        assert_eq!(
            labels(&entries),
            [
                "HubFinance · Hub ligado",
                "---",
                "Abrir HubFinance",
                "Desligar hub\tfica na bandeja",
                "---",
                "Iniciar com o Windows",
                "---",
                "Sair\tdesliga o hub",
            ]
        );
        // So o cabecalho e desabilitado; so "Iniciar com o Windows" e marcavel.
        for e in &entries {
            if let MenuEntry::Item {
                id,
                enabled,
                checked,
                ..
            } = e
            {
                assert_eq!(*enabled, *id != MENU_HEADER, "{id}");
                assert_eq!(checked.is_some(), *id == MENU_AUTOSTART, "{id}");
            }
        }
    }

    #[test]
    fn menu_desligado_oferece_ligar_hub() {
        for status in [Status::Off, Status::Stopped, Status::Failed("x".into())] {
            let entries = menu_entries(&status, Some(true));
            let l = labels(&entries);
            assert_eq!(l[2], "Ligar hub", "{status:?}");
            assert_eq!(l[3], "Abrir HubFinance");
            assert_eq!(l.last().map(String::as_str), Some("Sair"));
            assert!(!l.iter().any(|t| t.starts_with("Desligar hub")));
        }
        assert_eq!(
            labels(&menu_entries(&Status::Off, None))[0],
            "Hub desligado"
        );
    }

    #[test]
    fn menu_marca_o_iniciar_com_o_windows_e_some_sem_suporte() {
        let checked = |entries: &[MenuEntry]| {
            entries.iter().find_map(|e| match e {
                MenuEntry::Item {
                    id: MENU_AUTOSTART,
                    checked,
                    ..
                } => Some(*checked),
                _ => None,
            })
        };
        assert_eq!(
            checked(&menu_entries(&Status::Running, Some(true))),
            Some(Some(true))
        );
        assert_eq!(
            checked(&menu_entries(&Status::Off, Some(false))),
            Some(Some(false))
        );
        assert_eq!(checked(&menu_entries(&Status::Running, None)), None);
        assert_eq!(checked(&menu_entries(&Status::Off, None)), None);
    }

    #[test]
    fn menu_nao_tem_mais_conectar_nem_copiar_endereco() {
        for status in [Status::Running, Status::Off, Status::NoNetwork] {
            for label in labels(&menu_entries(&status, Some(false))) {
                assert!(!label.contains("Conectar"), "{label}");
                assert!(!label.contains("Copiar"), "{label}");
            }
        }
    }

    #[test]
    fn menu_diz_o_estado_no_cabecalho() {
        let header = |s: Status| labels(&menu_entries(&s, None))[0].clone();
        assert_eq!(
            header(Status::NoNetwork),
            "HubFinance · Hub ligado, sem rede"
        );
        assert_eq!(header(Status::Starting), "HubFinance · Iniciando");
        assert_eq!(header(Status::Stopping), "HubFinance · Desligando");
    }
}
