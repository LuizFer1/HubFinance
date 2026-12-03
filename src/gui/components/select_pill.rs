//! Pílula de escolha com menu (Componentes · "Ver como"): 32 px, fundo `surface`, o rótulo
//! `muted`, a opção atual em negrito e um chevron; aberta, mostra um listbox de 180 px (opções de
//! 36 px, a escolhida em `surface_2` com o check dourado).
//!
//! Quem desenha guarda o "aberto" (`App`) e a opção escolhida; o componente só pinta. A camada que
//! fecha o menu ao clicar fora precisa cobrir a tela inteira, então ela é desenhada pela tela com
//! `scrim` (um filho absoluto de largura total não cabe dentro da pílula, que é pequena).

use std::rc::Rc;

use gpui::{
    App, ClickEvent, ElementId, FocusHandle, Hsla, InteractiveElement as _, IntoElement,
    MouseButton, ParentElement, RenderOnce, Role, SharedString, StatefulInteractiveElement as _,
    Styled, Window, deferred, div, prelude::*, px,
};

use super::focus;
use crate::gui::fonts;
use crate::gui::icons::{Icon, icon};
use crate::gui::theme::Tokens;

type Click = Box<dyn Fn(&mut Window, &mut App) + 'static>;
type Pick = Rc<dyn Fn(usize, &mut Window, &mut App) + 'static>;

/// Altura da pílula (design: 32 px).
pub const PILL_HEIGHT: f32 = 32.0;
/// Largura do listbox (design: 180 px).
pub const MENU_WIDTH: f32 = 180.0;
/// Altura de cada opção (design: 36 px).
pub const OPTION_HEIGHT: f32 = 36.0;

#[derive(IntoElement)]
pub struct SelectPill {
    id: SharedString,
    label: SharedString,
    options: Vec<SharedString>,
    selected: usize,
    open: bool,
    trigger_focus: Option<FocusHandle>,
    item_focus: Vec<FocusHandle>,
    on_toggle: Option<Click>,
    on_pick: Option<Pick>,
    ring_gap: Option<Hsla>,
    tokens: &'static Tokens,
}

impl SelectPill {
    pub fn new(
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        options: Vec<SharedString>,
        selected: usize,
        open: bool,
        tokens: &'static Tokens,
    ) -> Self {
        SelectPill {
            id: id.into(),
            label: label.into(),
            options,
            selected,
            open,
            trigger_focus: None,
            item_focus: Vec::new(),
            on_toggle: None,
            on_pick: None,
            ring_gap: None,
            tokens,
        }
    }

    /// Alvo de Tab da pílula e das opções: sem eles o teclado abre o menu e não escolhe nada.
    pub fn focus_handles(mut self, trigger: &FocusHandle, items: Vec<FocusHandle>) -> Self {
        self.trigger_focus = Some(trigger.clone());
        self.item_focus = items;
        self
    }

    /// Cor do vão do anel de foco (a superfície de trás).
    pub fn ring_gap(mut self, gap: Hsla) -> Self {
        self.ring_gap = Some(gap);
        self
    }

    pub fn on_toggle(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_toggle = Some(Box::new(f));
        self
    }

    pub fn on_pick(mut self, f: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_pick = Some(Rc::new(f));
        self
    }
}

/// Camada transparente que fecha o menu ao clicar fora; a tela a põe na raiz enquanto aberto.
pub fn scrim(
    id: impl Into<ElementId>,
    on_close: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    deferred(div().id(id).absolute().inset_0().occlude().on_mouse_down(
        MouseButton::Left,
        move |_, window, cx| {
            on_close(window, cx);
        },
    ))
    .with_priority(1)
}

impl RenderOnce for SelectPill {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let t = self.tokens;
        let gap = self.ring_gap.unwrap_or(t.bg);
        let current = self.options.get(self.selected).cloned().unwrap_or_default();
        let on_toggle = self.on_toggle;
        let trigger = div()
            .id(SharedString::from(format!("{}-pilula", self.id)))
            .role(Role::Button)
            .aria_label(SharedString::from(format!("{}: {}", self.label, current)))
            .when_some(self.trigger_focus.as_ref(), |d, h| d.track_focus(h))
            .flex()
            .items_center()
            .gap(px(6.0))
            .h(px(PILL_HEIGHT))
            .px(px(12.0))
            .rounded_full()
            .bg(t.surface)
            .text_size(px(12.0))
            .cursor_pointer()
            .focus_visible(focus::style(t, gap))
            .on_click(move |_: &ClickEvent, window, cx| {
                if let Some(f) = &on_toggle {
                    f(window, cx);
                }
            })
            .child(div().text_color(t.muted).child(self.label.clone()))
            .child(
                div()
                    .font_weight(fonts::weight(700))
                    .text_color(t.text)
                    .child(current),
            )
            .child(icon(Icon::ChevronDown, px(12.0), t.text));
        let mut wrap = div().relative().child(trigger);
        if self.open {
            let hover = t.surface_2;
            let mut menu = div()
                .occlude()
                .w(px(MENU_WIDTH))
                .p(px(6.0))
                .rounded(px(12.0))
                .bg(t.surface)
                .border_1()
                .border_color(t.divider)
                .shadow(vec![t.dialog_shadow.clone()])
                .flex()
                .flex_col()
                .absolute()
                .top(px(PILL_HEIGHT + 6.0))
                .right_0();
            for (i, name) in self.options.iter().enumerate() {
                let on = i == self.selected;
                let on_pick = self.on_pick.clone();
                menu = menu.child(
                    div()
                        .id(SharedString::from(format!("{}-opcao-{i}", self.id)))
                        .role(Role::MenuItem)
                        .when_some(self.item_focus.get(i), |d, h| d.track_focus(h))
                        .flex()
                        .items_center()
                        .justify_between()
                        .h(px(OPTION_HEIGHT))
                        .px(px(10.0))
                        .rounded(px(8.0))
                        .text_size(px(13.0))
                        .cursor_pointer()
                        .focus_visible(focus::style(t, t.surface))
                        .when(on, |d| d.bg(t.surface_2).font_weight(fonts::weight(600)))
                        .when(!on, |d| d.hover(move |s| s.bg(hover)))
                        .on_click(move |_: &ClickEvent, window, cx| {
                            if let Some(f) = &on_pick {
                                f(i, window, cx);
                            }
                        })
                        .child(name.clone())
                        .when(on, |d| d.child(icon(Icon::Check, px(14.0), t.accent))),
                );
            }
            wrap = wrap.child(deferred(menu).with_priority(2));
        }
        wrap
    }
}
