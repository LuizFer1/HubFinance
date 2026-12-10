//! Card de status do hub (Estados · "Status do hub"): forma + cor + texto, nunca so cor.
//!
//! O conteudo vem de `ui_model::shell::status_card` (a tabela da spec §5 e testada la); aqui so
//! se desenha. No trilho vira so o icone, com o texto no tooltip e no nome acessivel.

use std::time::Duration;

use gpui::{
    Animation, AnimationExt as _, AnyElement, Entity, FocusHandle, Hsla, IntoElement,
    ParentElement as _, Role, Styled as _, Transformation, div, percentage, prelude::*, px,
};

use super::send;
use crate::gui::components::button::{Button, Variant};
use crate::gui::components::focus;
use crate::gui::components::tooltip::TooltipView;
use crate::gui::fonts;
use crate::gui::icons::{Icon, icon};
use crate::gui::motion;
use crate::gui::root::{HubState, dispatch_later};
use crate::gui::theme::Tokens;
use crate::ui_model::shell::{CardAction, StatusCard, StatusIcon, status_card_press};

/// Texto unico do card (nome acessivel e tooltip do trilho).
pub fn summary(card: &StatusCard) -> String {
    let mut parts = vec![card.title.clone()];
    parts.extend(card.lines.iter().cloned());
    parts.join(" · ")
}

/// Uma volta do anel de "Iniciando".
const SPIN: Duration = Duration::from_millis(900);

fn arc_ring(t: &Tokens, arc: Hsla, reduce: bool) -> AnyElement {
    // Dois filhos absolutos na mesma caixa de 16: o anel inteiro e, por cima, o arco, que cobre a
    // caixa toda (viewBox 16) sem depender de como a borda desloca o `absolute`. So o arco gira
    // (o centro da rotacao e o da caixa); com "Reduzir movimento" fica parado.
    let arc_icon = icon(Icon::StatusArc, px(16.0), arc);
    let arc_icon = match motion::duration(reduce, SPIN) {
        None => arc_icon.into_any_element(),
        Some(dur) => arc_icon
            .with_animation("status-spin", Animation::new(dur).repeat(), |svg, delta| {
                svg.with_transformation(Transformation::rotate(percentage(delta)))
            })
            .into_any_element(),
    };
    div()
        .size(px(16.0))
        .flex_none()
        .relative()
        .child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .rounded_full()
                .border_2()
                .border_color(t.divider),
        )
        .child(div().absolute().top_0().left_0().child(arc_icon))
        .into_any_element()
}

/// Marca um elemento para os testes de medida (`debug_bounds`); fora de teste nao faz nada.
#[cfg(test)]
fn probe<E: InteractiveElement>(e: E, name: &'static str) -> E {
    e.debug_selector(|| name.to_string())
}

#[cfg(not(test))]
fn probe<E>(e: E, _name: &'static str) -> E {
    e
}

fn mark(kind: StatusIcon, t: &Tokens, reduce: bool) -> AnyElement {
    let disc = |color: Hsla| {
        div()
            .size(px(16.0))
            .flex_none()
            .rounded_full()
            .bg(color)
            .flex()
            .items_center()
            .justify_center()
    };
    match kind {
        StatusIcon::Ok => disc(t.ok)
            .child(icon(Icon::Check, px(10.0), t.bg))
            .into_any_element(),
        StatusIcon::Danger => disc(t.danger)
            .text_size(px(11.0))
            .font_weight(fonts::weight(800))
            .text_color(t.on_danger)
            .child("!")
            .into_any_element(),
        // Anel de 2 px com o check de 8 px: "ligado, ainda sem dados".
        StatusIcon::OkEmpty => div()
            .size(px(16.0))
            .flex_none()
            .rounded_full()
            .border_2()
            .border_color(t.ok)
            .flex()
            .items_center()
            .justify_center()
            .child(icon(Icon::Check, px(8.0), t.ok))
            .into_any_element(),
        StatusIcon::Warning => icon(Icon::StatusDiamond, px(16.0), t.warning).into_any_element(),
        // Anel `divider` com o arco de cima colorido, girando (parado com "Reduzir movimento").
        StatusIcon::Spinner => arc_ring(t, t.accent, reduce),
        // Mesmo traco do "Iniciando", parado e em `muted` (artboard Estados · "Status do hub").
        StatusIcon::Stopping => arc_ring(t, t.muted, true),
        // Anel inteiro, sem arco: nao ha nada em andamento, so um servidor parado.
        StatusIcon::Off => div()
            .size(px(16.0))
            .flex_none()
            .rounded_full()
            .border_2()
            .border_color(t.muted)
            .into_any_element(),
    }
}

pub fn render(
    t: &'static Tokens,
    card: &StatusCard,
    rail: bool,
    reduce: bool,
    state: &Entity<HubState>,
    focus: &FocusHandle,
    details: &FocusHandle,
) -> AnyElement {
    let label = summary(card);
    let ring = focus::style(t, t.bg);
    // Com "Ver detalhes" o card nao e alvo de clique: dois destinos (Conexao e Ajustes) no mesmo
    // retangulo, e o clique do botao subiria ate o card.
    // No trilho nao ha link: o card inteiro e o unico caminho e dispara a acao (com foco e nome).
    let clickable = rail || card.action.is_none();
    let press = match card.action {
        Some(action) if rail => action.msg(),
        _ => status_card_press(),
    };
    let base = div()
        .id("status-card")
        .role(Role::Status)
        .aria_label(label.clone())
        .bg(t.surface)
        .when(clickable, |d| {
            d.track_focus(focus)
                .focus_visible(ring)
                .cursor_pointer()
                .on_click(send(state, move || press.clone()))
        })
        .when_some(t.card_ring.as_ref(), |d, r| d.shadow(r.shadows.to_vec()));
    if rail {
        let tip = label.clone();
        return base
            .p(px(14.0))
            .rounded(px(18.0))
            .flex()
            .items_center()
            .justify_center()
            .child(mark(card.icon, t, reduce))
            .tooltip(move |_, cx| TooltipView::text(tip.clone(), t).build(cx))
            .into_any_element();
    }
    let mut head = div().flex().flex_col().min_w_0();
    head = head.child(
        div()
            .text_size(px(13.0))
            .font_weight(fonts::weight(600))
            .child(card.title.clone()),
    );
    let mut lines = card.lines.iter();
    if let Some(first) = lines.next() {
        head = head.child(
            div()
                .mt(px(2.0))
                .text_size(px(12.0))
                .text_color(t.muted)
                .child(first.clone()),
        );
    }
    let rest: Vec<&String> = lines.collect();
    let mut body = base
        .rounded(px(18.0))
        .p(px(16.0))
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(
            div()
                .flex()
                // `items_start`: com o texto em varias linhas ("Sem dados · aguardando o primeiro
                // sync" quebra em 3) o icone centralizado ia para o meio do bloco; no topo ele
                // fica na linha do titulo, como com poucas linhas (#84). O `mt` de 2 px centra os
                // 16 px do icone nos ~19 px da linha do titulo (13 px).
                .items_start()
                .gap(px(10.0))
                .child(
                    probe(div().mt(px(2.0)).flex_none(), "status-icone")
                        .child(mark(card.icon, t, reduce)),
                )
                .child(probe(head, "status-cabecalho")),
        );
    if !rest.is_empty() {
        body = body.child(div().h(px(1.0)).bg(t.divider)).child(
            div()
                .flex()
                .items_start()
                .gap(px(8.0))
                .mt(px(2.0))
                .text_size(px(12.0))
                .line_height(px(17.4))
                .text_color(t.muted)
                .child(
                    div()
                        .mt(px(2.0))
                        .flex_none()
                        .child(icon(Icon::Sync, px(14.0), t.muted)),
                )
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .children(rest.into_iter().map(|l| div().child(l.clone()))),
                ),
        );
    }
    if let Some(action) = card.action {
        let state = state.clone();
        body = body.child(match action {
            // Botao contornado em pilula de 40 px (artboard Estados · "Status do hub", Desligado).
            CardAction::TurnOn => div()
                .w_full()
                .child(
                    Button::new("status-action", action.label(), Variant::Outline, t)
                        .full_width()
                        .aria_label(action.label())
                        .ring_gap(t.surface)
                        .focus(details)
                        .on_click(move |_, cx| dispatch_later(&state, action.msg(), cx)),
                )
                .into_any_element(),
            // Link de texto 12/600 `accent`, como no design.
            CardAction::Details => div()
                .id("status-action")
                .role(Role::Link)
                .aria_label(action.label())
                .self_start()
                .rounded(px(4.0))
                .text_size(px(12.0))
                .font_weight(fonts::weight(600))
                .text_color(t.accent)
                .track_focus(details)
                .focus_visible(focus::style(t, t.surface))
                .cursor_pointer()
                .on_click(move |_, _, cx| dispatch_later(&state, action.msg(), cx))
                .child(action.label())
                .into_any_element(),
        });
    }
    body.into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    use gpui::{Render, TestAppContext};

    use crate::hub::snapshot::Snapshot;
    use crate::ui_model::app::tests::app_with;

    struct Probe {
        card: StatusCard,
        state: Entity<HubState>,
        focus: FocusHandle,
        details: FocusHandle,
    }

    impl Render for Probe {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            _: &mut gpui::Context<Self>,
        ) -> impl IntoElement {
            div().w(px(220.0)).child(render(
                Tokens::of(true),
                &self.card,
                false,
                true,
                &self.state,
                &self.focus,
                &self.details,
            ))
        }
    }

    fn bounds(card: StatusCard) -> (gpui::Bounds<gpui::Pixels>, gpui::Bounds<gpui::Pixels>) {
        let dir = tempfile::tempdir().expect("diretorio temporario");
        let (app, _rx, _tx) = app_with(Snapshot::default(), dir.path().to_path_buf());
        let mut cx = TestAppContext::single();
        let state = cx.new(|_| HubState::new(app));
        let (_view, window) = cx.add_window_view(|_, cx| Probe {
            card,
            state,
            focus: cx.focus_handle(),
            details: cx.focus_handle(),
        });
        window.update(|w, cx| w.draw(cx).clear(cx));
        (
            window.debug_bounds("status-icone").expect("icone"),
            window.debug_bounds("status-cabecalho").expect("cabecalho"),
        )
    }

    /// #84 item 8: o texto do card quebra em varias linhas e o icone continua no topo, ao lado
    /// do titulo, em vez de no meio do bloco.
    #[test]
    fn icone_fica_no_topo_com_o_texto_em_varias_linhas() {
        let card = StatusCard {
            icon: StatusIcon::OkEmpty,
            title: "Sem dados".into(),
            lines: vec!["aguardando o primeiro sync de um celular com nome bem longo".into()],
            action: None,
        };
        let (icone, cabecalho) = bounds(card);
        // O texto ocupa tres linhas ou mais: o cabecalho e bem mais alto que o icone.
        assert!(
            f32::from(cabecalho.size.height) > 40.0,
            "o texto devia quebrar: {cabecalho:?}"
        );
        let folga = f32::from(icone.origin.y - cabecalho.origin.y);
        assert!(
            (0.0..=4.0).contains(&folga),
            "icone fora do topo: {icone:?} contra {cabecalho:?}"
        );
    }
}
