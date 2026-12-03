//! Janela "O hub nao iniciou" (artboard Sistema · Erro de boot): janela propria, so
//! Minimizar/Fechar, a causa em portugues, o diretorio de dados com "Copiar", "Tentar de novo" e
//! "Abrir pasta de logs".
//!
//! O texto da causa vem de `ui_model::boot_error`; "Tentar de novo" manda `Msg::RestartHub`
//! (o nucleo refaz o boot com a mesma config). Durante a nova tentativa (`Starting`) o botao
//! fica desabilitado: um segundo clique empilharia reinicios.

use gpui::{
    AnyElement, App, ElementId, Entity, FocusHandle, IntoElement, KeyDownEvent, ParentElement as _,
    SharedString, Styled as _, div, prelude::*, px,
};

use crate::gui::components::button::{Button, Size, Variant};
use crate::gui::components::text_field::MONO;
use crate::gui::fonts;
use crate::gui::icons::{Icon, icon};
use crate::gui::root::{HubState, dispatch_later, key_press};
use crate::gui::shell::titlebar;
use crate::gui::theme::Tokens;
use crate::hub::snapshot::Status;
use crate::ui_model::app::{App as Model, CopyTarget, Msg};
use crate::ui_model::settings::FolderTarget;

pub const TITLE: &str = "O hub não iniciou";

/// Handles de foco criados uma vez com a janela (um handle novo por quadro perderia o foco).
pub struct BootErrorFocus {
    copy: FocusHandle,
    retry: FocusHandle,
    logs: FocusHandle,
}

impl BootErrorFocus {
    pub fn new<T: 'static>(cx: &mut gpui::Context<T>) -> BootErrorFocus {
        BootErrorFocus {
            copy: cx.focus_handle().tab_stop(true),
            retry: cx.focus_handle().tab_stop(true),
            logs: cx.focus_handle().tab_stop(true),
        }
    }
}

/// Rotulo e estado do botao principal: `(texto, desabilitado)`.
pub fn retry_label(status: &Status) -> (&'static str, bool) {
    match status {
        Status::Starting => ("Tentando de novo…", true),
        _ => ("Tentar de novo", false),
    }
}

pub fn render(
    t: &'static Tokens,
    app: &Model,
    state: &Entity<HubState>,
    focus: &BootErrorFocus,
    root_focus: &FocusHandle,
) -> AnyElement {
    let (retry_text, retry_off) = retry_label(&app.snapshot.status);
    let data_dir = app.snapshot.data_dir.display().to_string();
    let copied = app.is_copied(CopyTarget::DataDir);

    let key_state = state.clone();
    let copy_state = state.clone();
    let retry_state = state.clone();
    let logs_state = state.clone();

    let dir_card = div()
        .text_left()
        .w_full()
        .max_w(px(500.0))
        .flex()
        .items_center()
        .gap(px(10.0))
        .px(px(14.0))
        .py(px(12.0))
        .rounded(px(14.0))
        .bg(t.surface)
        .child(icon(Icon::Folder, 16.0, t.muted))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(t.muted)
                        .child("Diretório de dados"),
                )
                .child(
                    div()
                        .mt(px(2.0))
                        .font_family(MONO)
                        .text_size(px(12.0))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(SharedString::from(data_dir)),
                ),
        )
        .child(
            Button::new(
                ElementId::from("boot-copiar"),
                if copied { "Copiado" } else { "Copiar" },
                Variant::Outline,
                t,
            )
            .focus(&focus.copy)
            .ring_gap(t.surface)
            .on_click(move |_, cx: &mut App| {
                dispatch_later(&copy_state, Msg::Copy(CopyTarget::DataDir), cx)
            }),
        );

    div()
        .id("boot-error-root")
        .track_focus(root_focus)
        .on_key_down(move |event: &KeyDownEvent, _window, cx| {
            let press = key_press(&event.keystroke, event.is_held);
            dispatch_later(&key_state, Msg::KeyPressed(press), cx);
        })
        .size_full()
        .bg(t.bg)
        .text_color(t.text)
        .font_family(fonts::FAMILY)
        .flex()
        .flex_col()
        .child(titlebar::render_min_close(t))
        .child(
            div()
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(14.0))
                .px(px(48.0))
                .text_center()
                .child(
                    div()
                        .size(px(64.0))
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(super::super::components::mix(t.danger, t.bg, 0.84))
                        .child(icon(Icon::AlertCircle, 30.0, t.danger)),
                )
                .child(
                    div()
                        .text_size(px(24.0))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(TITLE),
                )
                .child(
                    div()
                        .max_w(px(440.0))
                        .text_size(px(14.0))
                        .line_height(px(22.0))
                        .text_color(t.muted)
                        .child(SharedString::from(app.boot_cause())),
                )
                .child(dir_card)
                .child(
                    div()
                        .mt(px(6.0))
                        .flex()
                        .gap(px(10.0))
                        .child(
                            Button::new(
                                ElementId::from("boot-retry"),
                                retry_text,
                                Variant::Primary,
                                t,
                            )
                            .disabled(retry_off)
                            .focus(&focus.retry)
                            .on_click(move |_, cx: &mut App| {
                                dispatch_later(&retry_state, Msg::RestartHub, cx)
                            }),
                        )
                        .child(
                            Button::new(
                                ElementId::from("boot-logs"),
                                "Abrir pasta de logs",
                                Variant::Outline,
                                t,
                            )
                            .size(Size::Large)
                            // Design: .out com 44 px de altura e texto de 13 (outline nao usa os 14 do cheio).
                            .text_size(13.0)
                            .focus(&focus.logs)
                            .on_click(move |_, cx: &mut App| {
                                dispatch_later(&logs_state, Msg::OpenFolder(FolderTarget::Logs), cx)
                            }),
                        ),
                ),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn botao_principal_espera_a_nova_tentativa() {
        assert_eq!(retry_label(&Status::Starting), ("Tentando de novo…", true));
        assert_eq!(
            retry_label(&Status::Failed("x".into())),
            ("Tentar de novo", false)
        );
    }

    // ---- montagem ----

    use gpui::{Render, TestAppContext, Window};

    use crate::hub::snapshot::Snapshot;
    use crate::ui_model::app::tests::app_with;

    struct Probe {
        state: Entity<HubState>,
        focus: BootErrorFocus,
        root: FocusHandle,
        dark: bool,
    }

    impl Render for Probe {
        fn render(&mut self, _: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
            let app = &self.state.read(cx).app;
            div().w(px(640.0)).h(px(560.0)).child(render(
                Tokens::of(self.dark),
                app,
                &self.state,
                &self.focus,
                &self.root,
            ))
        }
    }

    fn mount(status: Status, copied: bool, dark: bool) {
        let dir = tempfile::tempdir().unwrap();
        let snap = Snapshot {
            status,
            ..Snapshot::default()
        };
        let (mut app, _rx, _tx) = app_with(snap, dir.path().to_path_buf());
        if copied {
            app.copied = Some((
                CopyTarget::DataDir,
                std::time::Instant::now() + std::time::Duration::from_secs(5),
            ));
        }
        let mut cx = TestAppContext::single();
        let state = cx.new(|_| HubState::new(app));
        let (_view, window) = cx.add_window_view(|_, cx| Probe {
            state,
            focus: BootErrorFocus::new(cx),
            root: cx.focus_handle(),
            dark,
        });
        window.update(|w, cx| w.draw(cx).clear(cx));
    }

    #[test]
    fn monta_o_erro_de_boot_nos_dois_temas_e_estados() {
        // Escuro (Sistema) e claro (SistemaClaro).
        for dark in [true, false] {
            mount(Status::Failed("x".into()), false, dark);
            mount(Status::Starting, false, dark);
            mount(Status::Failed("x".into()), true, dark);
        }
    }
}
