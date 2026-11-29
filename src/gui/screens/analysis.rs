//! Análise (artboards Analise e AnaliseConversa, coluna esquerda): painel de achados com filtro,
//! grupos por gravidade e, ao lado, o painel do assistente (Tarefa 30).
//!
//! Os textos dos achados trazem o dinheiro já formatado e vão ao envelope do assistente; por isso
//! a tela os mascara ao desenhar (`analysis::mask`), em vez de formatar de novo.

use gpui::{
    AnyElement, App, Div, Entity, HighlightStyle, Hsla, IntoElement, ParentElement as _, Role,
    SharedString, Styled as _, StyledText, Window, div, prelude::*, px,
};

use crate::advisor::{Finding, Severity};
use crate::dashboard::money::{MASK, format_brl};
use crate::gui::components::card::Card;
use crate::gui::components::empty::EmptyState;
use crate::gui::components::focus;
use crate::gui::components::progress::Progress;
use crate::gui::components::segmented::Segmented;
use crate::gui::fonts;
use crate::gui::icons::{Icon, icon};
use crate::gui::root::{HubState, dispatch_later};
use crate::gui::theme::Tokens;
use crate::ui_model::analysis::{
    self, Comparison, FILTERS, FindingFilter, assistant_status, comparison, destination,
    filter_count, findings_title, grouped, two_panels, value_ranges,
};
use crate::ui_model::app::{AnalysisTab, App as Model, Msg};
use crate::ui_model::shell::is_rail;

/// Largura da lateral (completa e em trilho) e do respiro lateral do conteúdo, para saber se os
/// dois painéis cabem. A janela mínima (1024) dá 728 úteis.
const SIDEBAR: f32 = 264.0;
const RAIL: f32 = 76.0;
const SIDE_PADDING: f32 = 64.0;
/// Largura do painel do assistente quando os dois cabem.
const ASSISTANT_WIDTH: f32 = 400.0;

/// Os dois painéis cabem lado a lado nesta janela?
pub fn side_by_side(window_width: f32) -> bool {
    let sidebar = if is_rail(window_width) { RAIL } else { SIDEBAR };
    two_panels(window_width - sidebar - SIDE_PADDING)
}

fn severity_color(t: &Tokens, s: Severity) -> Hsla {
    match s {
        Severity::Alert => t.danger,
        Severity::Attention => t.warning,
        Severity::GoodSign => t.ok,
    }
}

/// A forma carrega a gravidade junto com a cor (nunca só a cor): círculo com "!", marca de
/// atenção e círculo com visto.
fn severity_mark(t: &Tokens, s: Severity, size: f32) -> AnyElement {
    let color = severity_color(t, s);
    match s {
        Severity::Alert => div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(size))
            .rounded_full()
            .bg(color)
            .text_color(t.bg)
            .text_size(px(size * 0.75))
            .line_height(px(size))
            .font_weight(fonts::weight(800))
            .child("!")
            .into_any_element(),
        // O GPUI nao gira div: o "losango" do design vira o quadrado arredondado menor.
        Severity::Attention => div()
            .flex_none()
            .size(px(size * 0.5))
            .m(px(size * 0.25))
            .rounded(px(2.0))
            .bg(color)
            .into_any_element(),
        Severity::GoodSign => div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(size))
            .rounded_full()
            .bg(color)
            .child(icon(Icon::CheckW3, px(size * 0.55), t.bg))
            .into_any_element(),
    }
}

/// Frase com os valores em destaque (peso 600, cor do texto), como os `.v` do design.
fn rich(t: &Tokens, text: String) -> StyledText {
    let marks: Vec<_> = value_ranges(&text)
        .into_iter()
        .map(|r| {
            (
                r,
                HighlightStyle {
                    color: Some(t.text),
                    font_weight: Some(fonts::weight(600)),
                    ..HighlightStyle::default()
                },
            )
        })
        .collect();
    StyledText::new(SharedString::from(text)).with_highlights(marks)
}

pub fn render(t: &'static Tokens, app: &Model, state: &Entity<HubState>) -> AnyElement {
    let root = div()
        .id("analise-tela")
        .flex()
        .flex_1()
        .min_h_0()
        .w_full()
        .gap(px(20.0));
    if !side_by_side(app.window_size.w) {
        // Janela estreita: um painel por vez, escolhido no segmentado.
        let tab_state = state.clone();
        let seg = Segmented::new(
            "analise-aba",
            vec!["Achados".into(), "Conversa".into()],
            usize::from(app.analysis_tab == AnalysisTab::Chat),
            t,
        )
        .on_select(move |i, _, cx| {
            let tab = if i == 0 {
                AnalysisTab::Findings
            } else {
                AnalysisTab::Chat
            };
            dispatch_later(&tab_state, Msg::AnalysisTab(tab), cx);
        });
        let body = if app.analysis_tab == AnalysisTab::Chat {
            assistant_panel(t, app)
        } else {
            findings_panel(t, app, state)
        };
        return root
            .flex_col()
            .child(div().flex().flex_none().child(seg))
            .child(body)
            .into_any_element();
    }
    root.child(findings_panel(t, app, state))
        .child(
            div()
                .flex_none()
                .w(px(ASSISTANT_WIDTH))
                .h_full()
                .child(assistant_panel(t, app)),
        )
        .into_any_element()
}

/// Painel do assistente: a Tarefa 30 o desenha inteiro; aqui só o lugar dele, com o modelo e onde
/// roda, para a janela não ficar com um buraco.
fn assistant_panel(t: &'static Tokens, app: &Model) -> AnyElement {
    Card::new(t)
        .flex()
        .flex_col()
        .gap(px(6.0))
        .h_full()
        .w_full()
        .child(
            div()
                .text_size(px(15.0))
                .font_weight(fonts::weight(600))
                .child("Assistente"),
        )
        .child(
            div()
                .text_size(px(13.0))
                .text_color(t.muted)
                .child(SharedString::from(assistant_status(
                    &app.snapshot.assistant.settings,
                ))),
        )
        .into_any_element()
}

fn findings_panel(t: &'static Tokens, app: &Model, state: &Entity<HubState>) -> AnyElement {
    let findings = &app.analysis.findings;
    let mut card = Card::new(t)
        .flex()
        .flex_col()
        .gap(px(6.0))
        .w_full()
        .child(header(t, app))
        .child(filter_bar(t, app, state));
    if findings.is_empty() {
        card = card.child(EmptyState::new(
            Icon::Check,
            "Nada a apontar",
            "Ainda não há dados suficientes nesta conta, ou está tudo dentro do seu normal.",
            t,
        ));
    } else {
        let groups = grouped(findings, app.finding_filter);
        if groups.is_empty() {
            card = card.child(
                div()
                    .py(px(24.0))
                    .text_size(px(13.0))
                    .text_color(t.muted)
                    .child(analysis::EMPTY_FILTER),
            );
        }
        for g in groups {
            card = card.child(group_title(t, g.severity, g.items.len()));
            for (index, f) in g.items {
                card = card.child(finding_row(t, app, state, index, f));
            }
        }
    }
    // O painel de achados rola; o do assistente fica fixo (nota n4 do canvas).
    div()
        .id("analise-achados")
        .flex_1()
        .min_w_0()
        .h_full()
        .overflow_y_scroll()
        .child(card)
        .into_any_element()
}

fn header(t: &'static Tokens, app: &Model) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .min_h(px(32.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .size(px(32.0))
                        .rounded_full()
                        .bg(t.surface_2)
                        .child(icon(Icon::Bulb, px(16.0), t.text)),
                )
                .child(
                    div()
                        .id("achados-titulo")
                        .role(Role::Heading)
                        .text_size(px(15.0))
                        .font_weight(fonts::weight(600))
                        .child(SharedString::from(findings_title(&app.analysis.month))),
                ),
        )
        .child(
            div()
                .text_size(px(13.0))
                .text_color(t.muted)
                .child(SharedString::from(analysis::calculated_line(
                    app.analysis_at,
                    app.offset,
                ))),
        )
}

fn filter_bar(t: &'static Tokens, app: &Model, state: &Entity<HubState>) -> Div {
    let labels: Vec<SharedString> = FILTERS
        .iter()
        .map(|f| {
            SharedString::from(format!(
                "{} {}",
                f.label(),
                filter_count(&app.analysis.findings, *f)
            ))
        })
        .collect();
    let selected = FILTERS
        .iter()
        .position(|f| *f == app.finding_filter)
        .unwrap_or(0);
    let state = state.clone();
    div().mt(px(10.0)).flex().child(
        Segmented::new("achados-filtro", labels, selected, t)
            .label("Filtrar achados")
            .on_select(move |i, _, cx| {
                let filter = FILTERS.get(i).copied().unwrap_or(FindingFilter::All);
                dispatch_later(&state, Msg::SetFindingFilter(filter), cx);
            }),
    )
}

fn group_title(t: &'static Tokens, s: Severity, count: usize) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(8.0))
        .mt(px(18.0))
        .mb(px(4.0))
        .text_size(px(12.0))
        .font_weight(fonts::weight(600))
        .text_color(t.muted)
        .child(SharedString::from(analysis::group_title(s).to_uppercase()))
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .min_w(px(20.0))
                .h(px(20.0))
                .px(px(6.0))
                .rounded_full()
                .bg(t.surface_2)
                .text_color(t.text)
                .child(SharedString::from(count.to_string())),
        )
}

type LinkAction = Box<dyn Fn(&mut Window, &mut App)>;

fn link(t: &'static Tokens, id: String, label: &str, on: LinkAction) -> impl IntoElement {
    div()
        .id(SharedString::from(id))
        .role(Role::Link)
        .tab_index(0)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(4.0))
        .min_h(px(32.0))
        .text_size(px(13.0))
        .font_weight(fonts::weight(600))
        .text_color(t.accent)
        .cursor_pointer()
        .rounded_full()
        .focus_visible(focus::style(t, t.surface))
        .on_click(move |_, window, cx| on(window, cx))
        .child(SharedString::from(label.to_string()))
        .child(icon(Icon::ChevronRight, px(14.0), t.accent))
}

fn finding_row(
    t: &'static Tokens,
    app: &Model,
    state: &Entity<HubState>,
    index: usize,
    f: &Finding,
) -> Div {
    let mut text = f.detail.clone();
    if let Some(action) = &f.action {
        text.push(' ');
        text.push_str(action);
    }
    let mut body = div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .child(
            div()
                .text_size(px(15.0))
                .font_weight(fonts::weight(600))
                .child(SharedString::from(
                    analysis::mask(app, &f.title).into_owned(),
                )),
        )
        .child(
            div()
                .mt(px(4.0))
                .text_size(px(13.0))
                .line_height(px(19.5))
                .text_color(t.muted)
                .child(rich(t, analysis::mask(app, &text).into_owned())),
        );
    if let Some(c) = comparison(f) {
        body = body.child(comparison_bars(t, app, f.severity, &c));
    }
    let dest = destination(f.kind);
    let ask_state = state.clone();
    let go_state = state.clone();
    body = body.child(
        div()
            .flex()
            .flex_wrap()
            .gap_x(px(18.0))
            .gap_y(px(4.0))
            .mt(px(6.0))
            .child(link(
                t,
                format!("achado-{index}-perguntar"),
                "Perguntar ao assistente",
                Box::new(move |_, cx| {
                    dispatch_later(&ask_state, Msg::AskAboutFinding(index), cx);
                }),
            ))
            .child(link(
                t,
                format!("achado-{index}-ver"),
                dest.label,
                Box::new(move |_, cx| {
                    dispatch_later(&go_state, Msg::SelectScreen(dest.screen), cx);
                }),
            )),
    );
    div()
        .flex()
        .gap(px(14.0))
        .py(px(16.0))
        .border_t_1()
        .border_color(t.divider)
        .child(
            div()
                .flex_none()
                .mt(px(1.0))
                .child(severity_mark(t, f.severity, 20.0)),
        )
        .child(body)
}

/// Duas barras de 6 px na mesma escala: o gasto na cor da gravidade e a referência em `muted`.
/// Com "Ocultar valores" o tamanho fica e o número vira máscara (como as barras do Dashboard).
fn comparison_bars(t: &'static Tokens, app: &Model, severity: Severity, c: &Comparison) -> Div {
    let scale = c.real.max(c.reference) as f64;
    let shown = |v: i64| {
        if app.hide_values {
            MASK.to_string()
        } else {
            format_brl(v)
        }
    };
    let line = |label: &str, value: i64, fill: Hsla, strong: bool| {
        div()
            .flex()
            .items_center()
            .gap(px(12.0))
            .child(
                div()
                    .flex_none()
                    .w(px(72.0))
                    .text_size(px(12.0))
                    .text_color(t.muted)
                    .child(SharedString::from(label.to_string())),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(Progress::new(value.max(0) as f64, scale, t).fill(fill)),
            )
            .child(
                div()
                    .flex_none()
                    .w(px(104.0))
                    .flex()
                    .justify_end()
                    .text_size(px(13.0))
                    .when(strong, |d| d.font_weight(fonts::weight(600)))
                    .when(!strong, |d| d.text_color(t.muted))
                    .child(SharedString::from(shown(value))),
            )
    };
    div()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .mt(px(12.0))
        .max_w(px(600.0))
        .child(line("No mês", c.real, severity_color(t, severity), true))
        .child(line(c.reference_label, c.reference, t.muted, false))
}
