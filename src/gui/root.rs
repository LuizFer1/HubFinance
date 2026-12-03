//! O estado da interface e a view raiz de cada janela.
//!
//! Duas pecas de proposito: `HubState` (dono do `ui_model::App`, vive sem janela) e
//! `HubWindow` (a view raiz, que so le o estado e repassa teclas). Uma janela GPUI entrega a
//! view raiz a si mesma e a solta ao fechar; se o estado morasse nela, fechar para a bandeja
//! perderia o "Desfazer" pendente, o tique e os eventos da bandeja.

use std::sync::Arc;

use gpui::{
    App, Context, Entity, FocusHandle, Focusable, Global, IntoElement, KeyDownEvent, Keystroke,
    Render, ScrollHandle, Window, div, prelude::*, px,
};

use super::theme::{self, Tokens};
use super::{effects, fonts};
use crate::dashboard::dataset::Dataset;
use crate::hub::HubHandle;
use crate::hub::snapshot::Snapshot;
use crate::ui_model::app::{App as Model, Msg, Screen, update};
use crate::ui_model::keys::{Key, KeyPress};
use crate::ui_model::shell;
use crate::ui_model::window::Size;

/// Padding horizontal da area de conteudo (cada lado). O painel calcula a largura dos cards a
/// partir dele (`dashboard::business_card_width`); mudar aqui sem la desalinha a estimativa.
pub const CONTENT_PAD_X: f32 = 32.0;

pub struct HubState {
    pub app: Model,
    /// Dataset fixo do modo demonstracao (so debug). Guardado para o `Arc` ser o mesmo em todo
    /// snapshot: o modelo reconstroi as telas quando o ponteiro muda.
    demo: Option<Arc<Dataset>>,
    /// Tema efetivo ja aplicado ao `gpui-component` (`None` = nenhum ainda).
    applied_dark: Option<bool>,
    /// A janela aberta e a de erro de boot (menor, sem Maximizar)? `open_window` compara com o
    /// que o modelo quer agora e troca de janela quando diferem.
    pub boot_window: bool,
    /// Rolagem do conteudo: vive aqui (e nao na janela) porque o `Effect::ScrollToTop` chega
    /// ao estado, que nao conhece a view.
    pub scroll: ScrollHandle,
}

impl HubState {
    pub fn new(app: Model) -> HubState {
        HubState {
            app,
            demo: demo_dataset(),
            applied_dark: None,
            boot_window: false,
            scroll: ScrollHandle::new(),
        }
    }

    /// Em modo demonstracao troca os dados do snapshot pelos da fixture; fora dele, nada.
    fn prepare(&self, mut msg: Msg) -> Msg {
        if let (Msg::Snapshot(snapshot), Some(demo)) = (&mut msg, &self.demo) {
            snapshot.dashboard = demo.clone();
        }
        msg
    }
}

/// Dono forte do estado durante o processo inteiro; `open_window` o le daqui.
pub struct HubGlobal(pub Entity<HubState>);

impl Global for HubGlobal {}

/// `HUBFINANCE_DEMO=grafite`: ver as telas com dados sem celular. So em debug.
#[cfg(debug_assertions)]
fn demo_dataset() -> Option<Arc<Dataset>> {
    let demo = std::env::var_os("HUBFINANCE_DEMO")?;
    (demo == "grafite").then(|| Arc::new(crate::dashboard::fixtures_grafite()))
}

/// Nunca em release: um hub de verdade jamais mostra dados de exemplo.
#[cfg(not(debug_assertions))]
fn demo_dataset() -> Option<Arc<Dataset>> {
    None
}

/// O snapshot atual com os dados de demonstracao, se o modo estiver ligado.
pub fn demo_snapshot(handle: &HubHandle) -> Option<Snapshot> {
    demo_dataset().map(|dashboard| Snapshot {
        dashboard,
        ..handle.snapshot.borrow().clone()
    })
}

/// Leva o tema efetivo do modelo ao `gpui-component`, so quando muda: `Theme::change` recarrega
/// o tema inteiro e redesenha todas as janelas, caro demais para rodar a cada tique.
pub fn sync_theme(state: &Entity<HubState>, cx: &mut App) {
    let hub = state.read(cx);
    let dark = hub.app.theme.is_dark(hub.app.system_dark);
    if hub.applied_dark == Some(dark) {
        return;
    }
    theme::apply(Tokens::of(dark), cx);
    state.update(cx, |hub, _| hub.applied_dark = Some(dark));
}

/// Passa a mensagem pelo `update` do modelo, redesenha e executa os efeitos.
pub fn dispatch(state: &Entity<HubState>, msg: Msg, cx: &mut App) {
    let effects = state.update(cx, |hub, cx| {
        let msg = hub.prepare(msg);
        let effects = update(&mut hub.app, msg);
        cx.notify();
        effects
    });
    sync_theme(state, cx);
    for effect in effects {
        effects::run(effect, state, cx);
    }
    // Falha de boot com a janela principal ja aberta (o erro chegou depois dela): o modelo nao
    // pede janela na transicao, entao e aqui que a janela de erro, menor e sem Maximizar,
    // substitui a principal.
    let swap = {
        let hub = state.read(cx);
        hub.app.boot_failed() && !hub.boot_window && hub.app.window.is_some() && !hub.app.closing
    };
    if swap {
        effects::run(crate::ui_model::effect::Effect::OpenWindow, state, cx);
    }
}

/// O mesmo que `dispatch`, depois do callback atual. Callbacks da janela (tecla, fechar,
/// redimensionar) rodam com a janela emprestada, e um efeito como "fechar a janela" a
/// emprestaria de novo: o GPUI entra em panico. Adiar para a proxima volta do laco evita.
pub fn dispatch_later(state: &Entity<HubState>, msg: Msg, cx: &mut App) {
    let state = state.clone();
    cx.spawn(async move |cx| {
        cx.update(|cx| dispatch(&state, msg, cx));
    })
    .detach();
}

/// A tecla do GPUI no vocabulario do `ui_model`.
///
/// O GPUI nao informa a posicao fisica da tecla, so o caractere: em teclado AZERTY, Ctrl+1 e
/// Ctrl+& (a posicao fisica resolveria). Limite aceito; o dono confere no teclado dele.
pub fn key_press(keystroke: &Keystroke, repeat: bool) -> KeyPress {
    let key = match keystroke.key.as_str() {
        "escape" => Key::Escape,
        "tab" => Key::Tab,
        "left" => Key::ArrowLeft,
        "right" => Key::ArrowRight,
        other => {
            let mut chars = other.chars();
            match (chars.next(), chars.next()) {
                (Some(c @ '1'..='9'), None) => Key::Digit(c as u8 - b'0'),
                (Some(c), None) => Key::Letter(c.to_ascii_lowercase()),
                _ => Key::Other,
            }
        }
    };
    KeyPress {
        key,
        ctrl: keystroke.modifiers.control,
        shift: keystroke.modifiers.shift,
        alt: keystroke.modifiers.alt,
        repeat,
    }
}

pub struct HubWindow {
    state: Entity<HubState>,
    focus: FocusHandle,
    shell_focus: super::shell::ShellFocus,
    dash_focus: super::screens::dashboard::DashboardFocus,
    tx_focus: super::screens::transactions::TransactionsFocus,
    res_focus: super::screens::reserves::ReservesFocus,
    conn_focus: super::screens::connection::ConnectionFocus,
    rem_focus: super::screens::remove::RemoveFocus,
    set_focus: super::screens::settings::SettingsFocus,
    ana_focus: super::screens::analysis::AnalysisFocus,
    asst_focus: super::screens::assistant::AssistantFocus,
    boot_focus: super::screens::boot_error::BootErrorFocus,
    /// Ja ha um relogio de piscada do cursor armado: sem isto cada quadro armaria outro.
    blink_armed: bool,
    /// Foco do toast pausa o prazo do Desfazer; soltas, a pausa por foco deixaria de existir.
    _toast_focus_subs: [gpui::Subscription; 2],
    #[cfg(debug_assertions)]
    demo_fields: Option<super::components::showcase::Fields>,
}

impl HubWindow {
    pub fn new(state: Entity<HubState>, window: &mut Window, cx: &mut Context<Self>) -> HubWindow {
        cx.observe(&state, |_, _, cx| cx.notify()).detach();
        let watched = state.clone();
        cx.observe_window_bounds(window, move |_, window, cx| {
            dispatch_later(&watched, Msg::Resized(viewport(window)), cx);
        })
        .detach();
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        #[cfg(debug_assertions)]
        let demo_fields = super::components::showcase::requested()
            .then(|| super::components::showcase::Fields::new(window, cx));
        let shell_focus = super::shell::ShellFocus::new(cx);
        let dash_focus = super::screens::dashboard::DashboardFocus::new(cx);
        let tx_focus = super::screens::transactions::TransactionsFocus::new(cx);
        let res_focus = super::screens::reserves::ReservesFocus::new(cx);
        let conn_focus = super::screens::connection::ConnectionFocus::new(cx);
        let rem_focus = super::screens::remove::RemoveFocus::new(cx);
        let set_focus = super::screens::settings::SettingsFocus::new(cx);
        let ana_focus = super::screens::analysis::AnalysisFocus::new(&state, window, cx);
        let asst_focus = super::screens::assistant::AssistantFocus::new(&state, window, cx);
        let hover_state = state.clone();
        let _toast_focus_subs = super::components::toast::watch_focus(
            &rem_focus.toast.root,
            window,
            cx,
            move |on, _, cx| {
                dispatch_later(&hover_state, Msg::ToastFocus(on), cx);
            },
        );
        HubWindow {
            boot_focus: super::screens::boot_error::BootErrorFocus::new(cx),
            rem_focus,
            set_focus,
            ana_focus,
            asst_focus,
            blink_armed: false,
            _toast_focus_subs,
            state,
            focus,
            shell_focus,
            dash_focus,
            tx_focus,
            res_focus,
            conn_focus,
            #[cfg(debug_assertions)]
            demo_fields,
        }
    }
}

/// Tamanho logico da area da janela.
pub fn viewport(window: &Window) -> Size {
    let size = window.viewport_size();
    Size::new(f32::from(size.width), f32::from(size.height))
}

impl Focusable for HubWindow {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for HubWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Ao abrir o diálogo destrutivo o teclado entra nele; sem isso Tab/Enter agiriam na tela
        // de trás (o `occlude` só barra o mouse). A cada troca de passo o foco sai do botão
        // principal, que fica no mesmo lugar nos três passos.
        let dialog = self
            .state
            .read(cx)
            .app
            .confirm_remove
            .as_ref()
            .map(|d| (d.step, d.choice));
        self.rem_focus.sync(dialog, window, cx);
        // O modelo e o dono do texto do chat e da previa da nuvem; o campo e o foco so os seguem.
        let (chat_text, consent_open, blinking) = {
            let app = &self.state.read(cx).app;
            (
                app.chat_input.clone(),
                super::screens::analysis::consent_open(app),
                app.motion.blinking(),
            )
        };
        self.ana_focus.sync_chat(&chat_text, window, cx);
        self.ana_focus.sync_consent(consent_open, window, cx);
        self.asst_focus.sync(&self.state, window, cx);
        // O cursor de "Escrevendo..." pisca num relogio proprio (um `Frame` a cada `BLINK`): o
        // motor de quadros so anda para animacao de verdade e gastaria CPU a 60 Hz aqui.
        if blinking && !self.blink_armed {
            self.blink_armed = true;
            let st = self.state.clone();
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(crate::ui_model::motion::BLINK)
                    .await;
                let _ = this.update(cx, |w, _| w.blink_armed = false);
                cx.update(|cx| dispatch(&st, Msg::Frame(std::time::Instant::now()), cx));
            })
            .detach();
        }
        let app_cx: &App = cx;
        let app = &self.state.read(cx).app;
        // Sem quadros o motor de movimento nao anda: o toast que desce nunca sairia.
        // A barra de tempo do "Desfazer" cai de forma contínua: sem quadros só o `Tick` de 1 s a
        // redesenharia, aos saltos. Com reduzir movimento os degraus de 1 s bastam.
        let bar_running = !app.motion.reduce()
            && app
                .pending_removal
                .as_ref()
                .is_some_and(|p| !p.countdown.paused());
        if app.motion.animating() || bar_running {
            let st = self.state.clone();
            window.on_next_frame(move |_, cx| {
                dispatch(&st, Msg::Frame(std::time::Instant::now()), cx);
            });
        }
        let tokens = Tokens::of(app.theme.is_dark(app.system_dark));
        if app.boot_failed() {
            return super::screens::boot_error::render(
                tokens,
                app,
                &self.state,
                &self.boot_focus,
                &self.focus,
            );
        }
        let maximized = app.maximized;
        let owns_scroll = shell::owns_scroll(app);
        let scroll = self.state.read(cx).scroll.clone();
        let state_for_shell = self.state.clone();
        let state = self.state.clone();
        #[cfg(debug_assertions)]
        if super::components::showcase::requested() {
            // Sem `Root` do gpui-component nao ha binding de Tab: a vitrine converte a tecla
            // direto, como o `hub-root` faz via `Msg`.
            return div()
                .id("showcase-root")
                .track_focus(&self.focus)
                .on_key_down(|event: &KeyDownEvent, window, cx| {
                    if event.keystroke.key == "tab" {
                        if event.keystroke.modifiers.shift {
                            window.focus_prev(cx);
                        } else {
                            window.focus_next(cx);
                        }
                        cx.stop_propagation();
                    }
                })
                .size_full()
                .bg(tokens.bg)
                .text_color(tokens.text)
                .font_family(fonts::FAMILY)
                .child(super::components::showcase::render(
                    tokens,
                    self.demo_fields.as_ref(),
                ))
                .into_any_element();
        }
        div()
            .id("hub-root")
            .track_focus(&self.focus)
            .on_key_down(move |event: &KeyDownEvent, _window, cx| {
                let press = key_press(&event.keystroke, event.is_held);
                dispatch_later(&state, Msg::KeyPressed(press), cx);
            })
            .relative()
            .size_full()
            .bg(tokens.bg)
            .text_color(tokens.text)
            .font_family(fonts::FAMILY)
            .flex()
            .flex_col()
            .child(super::shell::titlebar::render(tokens, maximized))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(super::shell::sidebar::render(
                        tokens,
                        app,
                        &state_for_shell,
                        &self.shell_focus,
                    ))
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .child(
                                // Lancamentos e Analise rolam por dentro; nas outras telas rola o
                                // conteudo todo, cabecalho junto.
                                div()
                                    .id("content")
                                    .track_scroll(&scroll)
                                    .size_full()
                                    .when(!owns_scroll, |d| d.overflow_y_scroll())
                                    .when(owns_scroll, |d| d.overflow_hidden())
                                    .px(px(CONTENT_PAD_X))
                                    .py(px(28.0))
                                    .flex()
                                    .flex_col()
                                    .gap(px(20.0))
                                    .children(super::screens::remove::orphan_banner(
                                        tokens,
                                        app,
                                        &state_for_shell,
                                        &self.rem_focus,
                                    ))
                                    .child(super::shell::header::render(
                                        tokens,
                                        app,
                                        &state_for_shell,
                                        &self.shell_focus,
                                    ))
                                    .when(app.screen == Screen::Dashboard, |d| {
                                        d.child(super::screens::dashboard::render(
                                            tokens,
                                            app,
                                            &state_for_shell,
                                            &self.dash_focus,
                                        ))
                                    })
                                    .when(app.screen == Screen::Analysis, |d| {
                                        d.child(super::screens::analysis::render(
                                            tokens,
                                            app,
                                            &state_for_shell,
                                            &self.ana_focus,
                                            app_cx,
                                        ))
                                    })
                                    .when(app.screen == Screen::Reserves, |d| {
                                        d.child(super::screens::reserves::render(
                                            tokens,
                                            app,
                                            &state_for_shell,
                                            &self.res_focus,
                                        ))
                                    })
                                    .when(app.screen == Screen::Connection, |d| {
                                        d.child(super::screens::connection::render(
                                            tokens,
                                            app,
                                            &state_for_shell,
                                            &self.conn_focus,
                                        ))
                                    })
                                    .when(super::screens::settings::is_active(app), |d| {
                                        d.child(super::screens::settings::render(
                                            tokens,
                                            app,
                                            &state_for_shell,
                                            &self.set_focus,
                                        ))
                                    })
                                    .when(app.screen == Screen::Transactions, |d| {
                                        d.child(super::screens::transactions::render(
                                            tokens,
                                            app,
                                            &state_for_shell,
                                            &self.tx_focus,
                                        ))
                                    }),
                            )
                            .children(super::screens::remove::toast(
                                tokens,
                                app,
                                &state_for_shell,
                                &self.rem_focus,
                            )),
                    ),
            )
            .children(super::screens::remove::dialog(
                tokens,
                app,
                &state_for_shell,
                &self.rem_focus,
            ))
            .children(super::screens::analysis::consent_dialog(
                tokens,
                app,
                &state_for_shell,
                &self.ana_focus,
            ))
            .children(super::screens::assistant::setup_dialog(
                tokens,
                app,
                &state_for_shell,
                &self.asst_focus,
                app_cx,
            ))
            .children(super::screens::assistant::envelope_dialog(
                tokens,
                app,
                &state_for_shell,
                &self.asst_focus,
            ))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(text: &'static str) -> KeyPress {
        key_press(&Keystroke::parse(text).expect("tecla valida"), false)
    }

    #[test]
    fn teclas_do_gpui_viram_as_do_modelo() {
        assert_eq!(press("escape").key, Key::Escape);
        assert_eq!(press("tab").key, Key::Tab);
        assert_eq!(press("left").key, Key::ArrowLeft);
        assert_eq!(press("right").key, Key::ArrowRight);
        let p = press("ctrl-3");
        assert_eq!(p.key, Key::Digit(3));
        assert!(p.ctrl && !p.shift && !p.alt && !p.repeat);
        assert_eq!(press("ctrl-h").key, Key::Letter('h'));
        // O zero nao e atalho de tela: fica como caractere.
        assert_eq!(press("ctrl-0").key, Key::Letter('0'));
        assert_eq!(press("f5").key, Key::Other);
        let shifted = press("shift-tab");
        assert!(shifted.shift && !shifted.ctrl);
        assert!(press("alt-left").alt);
    }

    #[test]
    fn tecla_segurada_vira_repeticao() {
        let held = key_press(&Keystroke::parse("tab").expect("tecla valida"), true);
        assert!(held.repeat);
    }
}
