//! Reservas (artboards Reservas e Estados): cards "Guardado/Retirado em <mês>" e "Total
//! separado", reserva de emergência (anel ou "Ainda não coberta" com ETA), evolução dos 12 meses,
//! caixinhas e movimentações do mês.
//!
//! A tela só lê `app.reserves`: nenhum texto de dinheiro é formatado aqui, senão o número vazaria
//! por cima do botão "Ocultar valores". Cada bloco decide o próprio vazio (spec §6.3).

use gpui::{
    AnyElement, App, Div, Entity, FocusHandle, HighlightStyle, Hsla, IntoElement,
    ParentElement as _, Role, SharedString, Styled as _, StyledText, Window, div, prelude::*, px,
    relative,
};

use super::dashboard::{big_text, card_header, columns};
use super::mark;
use crate::dashboard::contract::MovementKind;
use crate::dashboard::periods::{
    month_label, month_label_capitalized, month_long, month_short, month_short_year,
};
use crate::dashboard::reserves::{
    EmergencyView, MovementRow, Pace, PotRow, ReserveColor, ReserveSeries,
};
use crate::dashboard::view::{PotFoot, ReservesView, RichSentence};
use crate::gui::charts::ring::Ring;
use crate::gui::charts::stacked::StackedArea;
use crate::gui::components::avatar::profile_color;
use crate::gui::components::card::Card;
use crate::gui::components::empty::EmptyState;
use crate::gui::components::focus;
use crate::gui::components::money::Money;
use crate::gui::components::progress::Progress;
use crate::gui::components::sparkle::sparkle;
use crate::gui::components::status_chip::{Kind, StatusChip};
use crate::gui::components::tooltip::TooltipView;
use crate::gui::fonts;
use crate::gui::icons::{Icon, icon};
use crate::gui::root::HubState;
use crate::gui::theme::Tokens;
use crate::ui_model::app::App as Model;
use crate::ui_model::icons::{LIFEBUOY, glyph};
use crate::ui_model::shell::{Arrival, OPENING_TEXT, plural, screen_arrival};

/// Altura da área do gráfico de evolução (o `viewBox` do design tem 162 de plotagem; 176 com o
/// respiro dos rótulos).
const CHART_HEIGHT: f32 = 176.0;
/// Folga a direita da plotagem para o rótulo do valor final ("45,1 mil").
const FINAL_GUTTER: f32 = 60.0;

/// Quantos meses de dados o gráfico precisa para dizer alguma coisa (spec §6.3).
const MIN_HISTORY_MONTHS: usize = 2;

/// Os `FocusHandle`s da tela, guardados pela view raiz (um handle novo por quadro perderia o
/// foco a cada redesenho).
pub struct ReservesFocus {
    pub info: FocusHandle,
}

impl ReservesFocus {
    pub fn new<T: 'static>(cx: &mut gpui::Context<T>) -> ReservesFocus {
        ReservesFocus {
            info: cx.focus_handle().tab_stop(true),
        }
    }
}

// ---- decisões puras ----

/// Os blocos da grade do design.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Area {
    Emergency,
    Evolution,
    Pots,
    Movements,
}

/// Onde um bloco cai na grade (linhas e colunas contadas de 1, como no CSS).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cell {
    pub col: i16,
    pub row: i16,
    pub col_span: u16,
}

/// `grid-auto-flow: dense` do design, em três larguras. Com duas colunas a evolução e as
/// caixinhas (`span 2`) não cabem ao lado da emergência, então as movimentações (uma coluna)
/// sobem para a primeira linha em vez de deixar um buraco.
pub fn cell(columns: u8, area: Area) -> Cell {
    let at = |col, row, col_span| Cell { col, row, col_span };
    match (columns, area) {
        (3, Area::Emergency) => at(1, 1, 1),
        (3, Area::Evolution) => at(2, 1, 2),
        (3, Area::Pots) => at(1, 2, 2),
        (3, Area::Movements) => at(3, 2, 1),
        (2, Area::Emergency) => at(1, 1, 1),
        (2, Area::Movements) => at(2, 1, 1),
        (2, Area::Evolution) => at(1, 2, 2),
        (2, Area::Pots) => at(1, 3, 2),
        (_, Area::Emergency) => at(1, 1, 1),
        (_, Area::Evolution) => at(1, 2, 1),
        (_, Area::Pots) => at(1, 3, 1),
        (_, Area::Movements) => at(1, 4, 1),
    }
}

/// Posição explícita com início e fim: `col_span` do gpui troca o início por `span n` e a área
/// cairia onde o auto-posicionamento quisesse.
fn place(el: AnyElement, columns: u8, area: Area) -> Div {
    let c = cell(columns, area);
    div()
        .flex()
        .flex_col()
        .min_w_0()
        .child(el)
        .col_start(c.col)
        .col_end(c.col + c.col_span as i16)
        .row_start(c.row)
        .row_end(c.row + 1)
}

/// Quantos meses da janela têm dado: do primeiro mês com algum saldo até o último. Um mês só
/// não desenha segmento nenhum, então o gráfico cede o lugar ao vazio.
pub fn history_months(series: &[ReserveSeries]) -> usize {
    let n = series.iter().map(|s| s.balances.len()).max().unwrap_or(0);
    let first = (0..n).find(|i| {
        series
            .iter()
            .any(|s| s.balances.get(*i).is_some_and(|b| *b != 0))
    });
    first.map_or(0, |i| n - i)
}

/// Como a emergência aparece: coberta (anel), com meta mas ainda não coberta (barra e ETA) ou
/// sem meta (sem custo essencial para calcular).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Coverage {
    Reached,
    Short,
    NoGoal,
}

pub fn coverage(e: &EmergencyView) -> Coverage {
    if e.goal_minor <= 0 {
        Coverage::NoGoal
    } else if e.balance_minor >= e.goal_minor {
        Coverage::Reached
    } else {
        Coverage::Short
    }
}

/// Fração do anel e da barra: saldo sobre a meta, sem passar de 1 nem ficar negativa.
pub fn goal_fraction(e: &EmergencyView) -> f64 {
    if e.goal_minor <= 0 {
        return 0.0;
    }
    (e.balance_minor.max(0) as f64 / e.goal_minor as f64).clamp(0.0, 1.0)
}

/// "Emergência + 4 caixinhas"; sem emergência só as caixinhas; sem nada, "Nada separado ainda".
pub fn total_note(v: &ReservesView) -> String {
    let pots = v.pots.len();
    match (v.emergency.is_some(), pots) {
        (false, 0) => "Nada separado ainda".to_string(),
        (true, 0) => "Só a emergência".to_string(),
        (true, n) => format!("Emergência + {}", plural(n, "caixinha", "caixinhas")),
        (false, n) => plural(n, "caixinha", "caixinhas"),
    }
}

/// "dez" vira "Dez": o rótulo de mês do eixo; o parcial ganha "*".
pub fn axis_month(month: &str, partial_star: bool) -> String {
    let mut chars = month_short(month).chars();
    let label: String = match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    };
    if partial_star {
        format!("{label}*")
    } else {
        label
    }
}

/// Nota do rodapé do gráfico: "*Novembro parcial, até 27 nov (trecho tracejado)." O "até 27 nov"
/// vem do chip do cabeçalho, que o modelo monta com o relógio injetado.
pub fn partial_note(month: &str, header_chip: Option<&str>) -> String {
    let label = month_label_capitalized(month);
    let name = label.split(' ').next().unwrap_or("");
    match header_chip.and_then(|c| c.strip_prefix("Parcial · ")) {
        Some(until) => format!("*{name} parcial, {until} (trecho tracejado)."),
        None => format!("*{name} parcial (trecho tracejado)."),
    }
}

/// "25 nov" (dia com dois dígitos, como o design). Data fora do formato volta crua.
pub fn movement_date(occurred_on: &str) -> String {
    match (occurred_on.get(..7), occurred_on.get(8..10)) {
        (Some(m), Some(d)) if !month_short(m).is_empty() => format!("{d} {}", month_short(m)),
        _ => occurred_on.to_string(),
    }
}

/// "Guardou · Ana"; sem autor o nome some. A data vai embaixo do valor (como no app): aqui ela
/// seria a primeira a sumir quando a linha trunca, e no hub ela só aparece nesta linha.
pub fn movement_meta(row: &MovementRow) -> String {
    let verb = match row.kind {
        MovementKind::Deposit => "Guardou",
        MovementKind::Withdrawal => "Retirou",
    };
    match &row.author {
        Some(a) => format!("{verb} · {}", a.name),
        None => verb.to_string(),
    }
}

/// Rótulo da movimentação ao lado do título: a retirada que o celular lançou também como
/// despesa (o mesmo chip do `reserve-detail.tsx` do app). No app ele abre a despesa; no hub não
/// é clicável, porque o painel é só leitura.
pub fn movement_tag(row: &MovementRow) -> Option<&'static str> {
    row.became_expense.then_some("Virou despesa")
}

/// Texto do ⓘ do custo essencial.
pub fn cost_help(informed: bool) -> &'static str {
    if informed {
        "Valor informado no app para o custo essencial."
    } else {
        "Média das despesas essenciais dos últimos 6\u{a0}meses. Pode ser trocada pelo valor \
         informado no app."
    }
}

/// Segunda linha do custo essencial: "média dos últimos 6 meses" ou "informado no app".
pub fn cost_note(informed: bool, months: usize) -> String {
    if informed {
        "informado no app".to_string()
    } else {
        format!("média dos últimos {months}\u{a0}meses")
    }
}

/// A meta sem o "de " que o modelo põe na frente ("de R$ 32.520,00").
pub fn goal_value(e: &EmergencyView) -> Option<&str> {
    e.goal_note
        .as_deref()
        .map(|n| n.strip_prefix("de ").unwrap_or(n))
}

/// Caixinha atrasada ou abaixo do ritmo pede o tom de atenção; o resto fica discreto.
pub fn pace_warns(p: &Pace) -> bool {
    matches!(p, Pace::Behind { .. } | Pace::Overdue { .. })
}

/// Glifo da reserva: "lifebuoy" é chave interna da emergência, o resto é chave do app.
pub fn reserve_glyph(key: &str) -> &'static str {
    if key == "lifebuoy" {
        LIFEBUOY
    } else {
        glyph(key)
    }
}

fn color_of(t: &Tokens, c: &ReserveColor) -> Hsla {
    match c {
        ReserveColor::Accent => t.accent,
        ReserveColor::Token(k) => profile_color(k, t),
    }
}

/// Nome do mês do cabeçalho do card de movimentações ("Novembro").
fn month_name(month: &str) -> String {
    month_label_capitalized(month)
        .split(' ')
        .next()
        .unwrap_or("")
        .to_string()
}

// ---- raiz ----

pub fn render(
    t: &'static Tokens,
    app: &Model,
    _state: &Entity<HubState>,
    focus: &ReservesFocus,
) -> AnyElement {
    let v = &app.reserves;
    // No boot o vazio seria falso: o esqueleto entra antes de qualquer "nada separado".
    if v.is_empty && screen_arrival(app, false) == Arrival::Opening {
        return opening(t);
    }
    let cols = columns(app.window_size.w);
    let mut kpis = div().flex().flex_wrap().gap(px(20.0)).w_full();
    if !v.is_empty {
        kpis = kpis
            .child(flow_card(
                t,
                "res-guardado",
                Icon::ArrowDownLeft,
                t.income,
                format!("Guardado em {}", month_long(&v.current_month)),
                &v.month_deposited,
                v.month_deposit_count,
            ))
            .child(flow_card(
                t,
                "res-retirado",
                Icon::ArrowUpRight,
                t.expense,
                format!("Retirado em {}", month_long(&v.current_month)),
                &v.month_withdrawn,
                v.month_withdrawal_count,
            ));
    }
    kpis = kpis.child(total_card(t, v));
    let grid = div()
        .grid()
        .grid_cols(u16::from(cols))
        .gap(px(20.0))
        .w_full()
        .child(place(emergency_card(t, v, focus), cols, Area::Emergency))
        .child(place(
            evolution_card(t, v, app.dashboard.header.partial.as_deref()),
            cols,
            Area::Evolution,
        ))
        .child(place(pots_card(t, v), cols, Area::Pots))
        .child(place(movements_card(t, v), cols, Area::Movements));
    div()
        .id("reservas-tela")
        .flex()
        .flex_col()
        .gap(px(20.0))
        .w_full()
        .child(kpis)
        .child(grid)
        .into_any_element()
}

/// Esqueleto enquanto o núcleo sobe (mesmo critério das outras telas de dados).
fn opening(t: &'static Tokens) -> AnyElement {
    let block = |h: f32| div().w_full().h(px(h)).rounded(px(24.0)).bg(t.surface_2);
    div()
        .flex()
        .flex_col()
        .gap(px(20.0))
        .w_full()
        .child(
            div()
                .text_size(px(13.0))
                .text_color(t.muted)
                .child(OPENING_TEXT),
        )
        .child(block(120.0))
        .child(block(320.0))
        .into_any_element()
}

// ---- cards de número ----

fn circle(glyph: Icon, color: Hsla, bg: Hsla) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(44.0))
        .rounded_full()
        .bg(bg)
        .child(icon(glyph, px(20.0), color))
}

fn flow_card(
    t: &'static Tokens,
    id: &'static str,
    glyph: Icon,
    color: Hsla,
    label: String,
    value: &str,
    count: usize,
) -> Card {
    let note = if count == 0 {
        "Nenhuma movimentação".to_string()
    } else {
        plural(count, "movimentação", "movimentações")
    };
    Card::new(t)
        .flex_1()
        .min_w(px(280.0))
        .min_h(px(120.0))
        .flex_row()
        .items_center()
        .gap(px(16.0))
        .px(px(24.0))
        .py(px(22.0))
        .child(circle(glyph, color, color.opacity(0.15)))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .min_w_0()
                .child(
                    div()
                        .text_size(px(13.0))
                        .text_color(t.muted)
                        .child(SharedString::from(label)),
                )
                .child(Money::new(id, value.to_string(), 30.0, t))
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(t.muted)
                        .child(SharedString::from(note)),
                ),
        )
}

/// "Total separado": amarelo com brilho quando há reserva; sem nenhuma, o card comum com "Nada
/// separado ainda" (artboard Estados).
fn total_card(t: &'static Tokens, v: &ReservesView) -> Card {
    let empty = v.is_empty;
    let (ink, muted) = if empty {
        (t.text, t.muted)
    } else {
        (t.on_highlight, t.on_highlight_muted)
    };
    let base = if empty {
        Card::new(t)
    } else {
        Card::highlight(t).relative().overflow_hidden()
    };
    let bubble = if empty {
        circle(Icon::Shield, t.text, t.text.opacity(0.15))
    } else {
        circle(Icon::Shield, ink, gpui::white().opacity(0.4))
    };
    let body = div()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .min_w_0()
        .child(
            div()
                .text_size(px(13.0))
                .text_color(muted)
                .child("Total separado"),
        )
        .child(Money::new("res-total", big_text(&v.total), 30.0, t).color(ink))
        .child(
            div()
                .text_size(px(12.0))
                .text_color(muted)
                .child(SharedString::from(total_note(v))),
        );
    let card = base
        .flex_1()
        .min_w(px(280.0))
        .min_h(px(120.0))
        .flex_row()
        .items_center()
        .gap(px(16.0))
        .px(px(24.0))
        .py(px(22.0));
    let card = if empty {
        card
    } else {
        card.child(sparkle(150.0, -34.0, -40.0))
    };
    card.child(bubble).child(body)
}

// ---- reserva de emergência ----

fn emergency_card(t: &'static Tokens, v: &ReservesView, focus: &ReservesFocus) -> AnyElement {
    let Some(e) = &v.emergency else {
        return Card::new(t)
            .flex_1()
            .items_center()
            .justify_center()
            .px(px(24.0))
            .py(px(32.0))
            .child(EmptyState::new(
                Icon::Shield,
                "Reserva de emergência não configurada",
                "Defina a meta em meses no app. O hub calcula o custo essencial ou usa o valor \
                 informado.",
                t,
            ))
            .into_any_element();
    };
    let state = coverage(e);
    let chip = match state {
        Coverage::Reached => None,
        Coverage::Short => Some(StatusChip::new(Kind::Warning, "Ainda não coberta", t)),
        Coverage::NoGoal => Some(StatusChip::new(Kind::Warning, "Sem meta", t)),
    };
    let card = Card::new(t)
        .flex_1()
        .gap(px(18.0))
        .min_w_0()
        .child(card_header(
            t,
            Icon::Shield,
            "Reserva de emergência",
            chip.map(IntoElement::into_any_element),
        ));
    match state {
        Coverage::Reached => card
            .child(covered_block(t, e, v))
            .child(cost_rows(t, e, v, focus)),
        Coverage::Short | Coverage::NoGoal => card.child(short_block(t, e, v, state)),
    }
    .into_any_element()
}

fn covered_block(t: &'static Tokens, e: &EmergencyView, v: &ReservesView) -> Div {
    let pct = match &v.emergency_surplus {
        Some(extra) => format!("{} ({extra})", e.pct_label),
        None => e.pct_label.clone(),
    };
    div()
        .flex()
        .items_center()
        .gap(px(18.0))
        .my_auto()
        .child(
            div()
                .relative()
                .flex_none()
                .size(px(104.0))
                .child(Ring::new(
                    "res-anel",
                    e.pct_label.clone(),
                    goal_fraction(e),
                    104.0,
                    t.accent,
                    t.divider,
                ))
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .child(
                            div()
                                .text_size(px(20.0))
                                .font_weight(fonts::weight(600))
                                .child(SharedString::from(e.coverage_label.clone())),
                        )
                        .child(
                            div()
                                .text_size(px(12.0))
                                .text_color(t.muted)
                                .child(e.coverage_unit()),
                        ),
                ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .items_start()
                .gap(px(6.0))
                .min_w_0()
                .child(StatusChip::new(Kind::Ok, "Emergência coberta", t))
                .child(Money::new("res-em-saldo", big_text(&e.balance), 30.0, t))
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(t.muted)
                        .child(SharedString::from(pct)),
                ),
        )
}

/// Os `<strong>` do design (peso 600, cor do texto) sobre os intervalos que o view-model marcou.
fn eta_text(t: &Tokens, s: &RichSentence) -> StyledText {
    let marks = s
        .bold
        .iter()
        .map(|r| {
            (
                r.clone(),
                HighlightStyle {
                    color: Some(t.text),
                    font_weight: Some(fonts::weight(600)),
                    ..HighlightStyle::default()
                },
            )
        })
        .collect::<Vec<_>>();
    StyledText::new(SharedString::from(s.text.clone())).with_highlights(marks)
}

/// Emergência com meta ainda não alcançada (ou sem meta): cobertura em meses, barra, o que falta
/// e a projeção (artboard Estados · "Ainda não coberta").
fn short_block(t: &'static Tokens, e: &EmergencyView, v: &ReservesView, state: Coverage) -> Div {
    let mut block = div().flex().flex_col().gap(px(14.0));
    if state == Coverage::Short {
        block = block
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .gap(px(8.0))
                    .child(
                        div()
                            .text_size(px(30.0))
                            .line_height(px(32.0))
                            .font_weight(fonts::weight(600))
                            .child(SharedString::from(e.coverage_label.clone())),
                    )
                    .child(
                        div()
                            .text_size(px(14.0))
                            .text_color(t.muted)
                            .child(SharedString::from(format!("de {}\u{a0}meses", e.multiple))),
                    ),
            )
            .child(Progress::new(goal_fraction(e), 1.0, t).height(8.0));
    } else {
        block = block.child(Money::new("res-em-saldo", big_text(&e.balance), 30.0, t));
    }
    let detail = div()
        .text_size(px(13.0))
        .line_height(px(20.0))
        .text_color(t.muted);
    // Projetada: frase do design com valor e mes em destaque. Sem projecao (sem deposito mensal),
    // o aviso do `eta_label` entra depois do "Faltam".
    block = block.child(match (&v.emergency_eta, state) {
        (Some(s), Coverage::Short) => detail.child(eta_text(t, s)),
        (None, Coverage::Short) => detail.child(SharedString::from(format!(
            "{}. {}.",
            e.remaining_label, e.eta_label
        ))),
        _ => detail.child(SharedString::from(e.remaining_label.clone())),
    });
    if let Some(cost) = &e.cost {
        block = block.child(div().text_size(px(12.0)).text_color(t.muted).child(
            SharedString::from(format!(
                "Custo essencial: {} · {}",
                v.emergency_cost_label
                    .as_deref()
                    .unwrap_or(&cost.total_label),
                cost_note(cost.informed, cost.months)
            )),
        ));
    }
    block
}

/// As duas linhas com filete do card coberto: custo essencial (com ⓘ) e meta.
fn cost_rows(
    t: &'static Tokens,
    e: &EmergencyView,
    v: &ReservesView,
    focus: &ReservesFocus,
) -> Div {
    let row = |label: AnyElement, value: String, note: String| {
        div()
            .flex()
            .justify_between()
            .items_start()
            .gap(px(12.0))
            .py(px(10.0))
            .border_t_1()
            .border_color(t.divider)
            .text_size(px(13.0))
            .child(label)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_end()
                    .child(
                        div()
                            .font_weight(fonts::weight(600))
                            .child(SharedString::from(value)),
                    )
                    .child(
                        div()
                            .mt(px(3.0))
                            .text_size(px(12.0))
                            .text_color(t.muted)
                            .child(SharedString::from(note)),
                    ),
            )
    };
    let mut rows = div().flex().flex_col();
    if let Some(cost) = &e.cost {
        let help = cost_help(cost.informed);
        let info = div()
            .id("res-info")
            .role(Role::Button)
            .aria_label("Como o custo essencial é calculado")
            .track_focus(&focus.info)
            .focus_visible(focus::style(t, t.surface))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(24.0))
            .rounded_full()
            .cursor_pointer()
            .tooltip(move |_: &mut Window, cx: &mut App| TooltipView::text(help, t).build(cx))
            .child(icon(Icon::Info, px(16.0), t.muted));
        let label = div()
            .flex()
            .items_center()
            .gap(px(4.0))
            .text_color(t.muted)
            .child("Custo essencial")
            .child(info)
            .into_any_element();
        rows = rows.child(row(
            label,
            v.emergency_cost_label
                .clone()
                .unwrap_or_else(|| cost.total_label.clone()),
            cost_note(cost.informed, cost.months),
        ));
    }
    if let Some(goal) = goal_value(e) {
        let label = div().text_color(t.muted).child("Meta").into_any_element();
        rows = rows.child(row(
            label,
            goal.to_string(),
            format!("{}\u{a0}meses de custo essencial", e.multiple),
        ));
    }
    rows
}

// ---- evolução ----

fn evolution_card(t: &'static Tokens, v: &ReservesView, header_chip: Option<&str>) -> AnyElement {
    let header = card_header(
        t,
        Icon::TrendUp,
        "Evolução do dinheiro separado",
        Some(
            div()
                .text_size(px(13.0))
                .text_color(t.muted)
                .child("Últimos 12\u{a0}meses")
                .into_any_element(),
        ),
    );
    if history_months(&v.series) < MIN_HISTORY_MONTHS {
        // Como nos outros vazios do artboard Estados: so o EmptyState, sem cabecalho.
        return Card::new(t)
            .flex_1()
            .items_center()
            .justify_center()
            .px(px(24.0))
            .py(px(32.0))
            .child(EmptyState::new(
                Icon::TrendUp,
                "Pouco histórico para o gráfico",
                "A evolução aparece a partir de 2\u{a0}meses de\u{a0}dados.",
                t,
            ))
            .into_any_element();
    }
    let first = v.months.first().map_or("", String::as_str);
    let last = v.months.last().map_or("", String::as_str);
    let mut stats = div()
        .flex()
        .flex_wrap()
        .gap_x(px(28.0))
        .gap_y(px(8.0))
        .child(
            div()
                .flex()
                .items_baseline()
                .gap(px(6.0))
                .text_size(px(13.0))
                .text_color(t.muted)
                .child(Money::new("res-12m", v.year_delta.clone(), 20.0, t).plain_currency())
                .child("em 12\u{a0}meses"),
        );
    if let Some(pct) = &v.year_delta_pct {
        stats = stats.child(
            div()
                .flex()
                .items_baseline()
                .gap(px(6.0))
                .text_size(px(13.0))
                .text_color(t.muted)
                .child(
                    div()
                        .text_size(px(20.0))
                        .font_weight(fonts::weight(600))
                        .text_color(t.text)
                        .child(SharedString::from(pct.clone())),
                )
                .child(SharedString::from(format!(
                    "desde {}",
                    month_short_year(first)
                ))),
        );
    }
    let colors: Vec<Hsla> = v.series.iter().map(|s| color_of(t, &s.color)).collect();
    let series: Vec<Vec<i64>> = v.series.iter().map(|s| s.balances.clone()).collect();
    let chart = StackedArea::new(
        "res-evolucao",
        format!(
            "Dinheiro separado de {} a {}",
            month_label(first),
            month_label(last)
        ),
        series,
        colors,
        v.axis_top,
        CHART_HEIGHT,
        t.surface,
    )
    .partial(v.partial);
    let axis = div()
        .flex()
        .flex_col()
        .justify_between()
        .items_end()
        .flex_none()
        .h(px(CHART_HEIGHT + 16.0))
        .mt(px(-8.0))
        .text_size(px(12.0))
        .text_color(t.muted)
        .children(
            v.y_labels_plain
                .iter()
                .map(|l| div().h(px(16.0)).child(SharedString::from(l.clone()))),
        );
    let n = v.months.len();
    let labels = v.months.iter().enumerate().map(|(i, m)| {
        let star = v.partial && i + 1 == n;
        let at = if n > 1 {
            i as f32 / (n - 1) as f32
        } else {
            0.5
        };
        // Largura zero + centralização: o rótulo fica centrado no ponto do mês sem medir o texto.
        div()
            .absolute()
            .top_0()
            .left(relative(at))
            .w(px(0.0))
            .flex()
            .justify_center()
            .child(
                div()
                    .flex_none()
                    .text_size(px(12.0))
                    .text_color(t.muted)
                    .font_weight(fonts::weight(if star { 600 } else { 400 }))
                    .child(SharedString::from(axis_month(m, star))),
            )
    });
    let plot = div()
        .flex_1()
        .min_w_0()
        .child(
            div()
                .relative()
                .h(px(CHART_HEIGHT))
                .child(dashed_line(t, 0.0))
                .child(dashed_line(t, CHART_HEIGHT / 2.0))
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .top(px(CHART_HEIGHT - 1.0))
                        .h(px(1.0))
                        .bg(t.divider),
                )
                .child(chart),
        )
        .child(div().relative().mt(px(10.0)).h(px(16.0)).children(labels));
    // Rotulo do valor final: texto por cima do canvas (spec 8), na vertical do marcador final, na
    // folga a direita da plotagem (o design para a plotagem em x=572 de 640 para dar o lugar dele).
    let marker_y = CHART_HEIGHT
        - if v.axis_top > 0 {
            (v.final_total_minor as f32 / v.axis_top as f32).clamp(0.0, 1.0) * CHART_HEIGHT
        } else {
            0.0
        };
    let final_gutter = div()
        .relative()
        .flex_none()
        .w(px(FINAL_GUTTER))
        .h(px(CHART_HEIGHT))
        .child(
            div()
                .absolute()
                .left(px(2.0))
                .top(px((marker_y - 8.0).max(0.0)))
                .text_size(px(13.0))
                .font_weight(fonts::weight(600))
                .text_color(t.text)
                .whitespace_nowrap()
                .child(SharedString::from(v.final_label.clone())),
        );
    let mut card = Card::new(t)
        .flex_1()
        .gap(px(14.0))
        .min_w_0()
        .child(header)
        .child(stats)
        .child(
            div()
                .flex()
                .gap(px(12.0))
                .px(px(4.0))
                .child(axis)
                .child(plot)
                .child(final_gutter),
        );
    if v.partial {
        card = card.child(
            div()
                .text_size(px(12.0))
                .text_color(t.muted)
                .child(SharedString::from(partial_note(last, header_chip))),
        );
    }
    card.into_any_element()
}

/// Linha tracejada do design (`stroke-dasharray="3 4"`: 3 px cheios, 4 vazios): fileira de quads de 1 px, porque o gpui não
/// pinta borda tracejada de altura zero.
fn dashed_line(t: &'static Tokens, top: f32) -> Div {
    div()
        .absolute()
        .left_0()
        .right_0()
        .top(px(top))
        .h(px(1.0))
        .child(
            gpui::canvas(
                |_, _, _| (),
                move |bounds, _, window, _| {
                    let width = f32::from(bounds.size.width);
                    let mut x = 0.0_f32;
                    while x < width {
                        let w = (width - x).min(3.0);
                        window.paint_quad(gpui::quad(
                            gpui::Bounds::new(
                                gpui::point(bounds.origin.x + px(x), bounds.origin.y),
                                gpui::size(px(w), px(1.0)),
                            ),
                            gpui::Corners::default(),
                            t.divider,
                            gpui::Edges::default(),
                            gpui::transparent_black(),
                            gpui::BorderStyle::default(),
                        ));
                        x += 7.0;
                    }
                },
            )
            .size_full(),
        )
}

// ---- caixinhas ----

fn pots_card(t: &'static Tokens, v: &ReservesView) -> AnyElement {
    if v.pots.is_empty() {
        return Card::new(t)
            .flex_1()
            .items_center()
            .justify_center()
            .px(px(24.0))
            .py(px(32.0))
            .child(EmptyState::new(
                Icon::Box,
                "Nenhuma caixinha ainda",
                "Crie caixinhas no app para separar dinheiro por objetivo, com ou sem meta.",
                t,
            ))
            .into_any_element();
    }
    let header = card_header(
        t,
        Icon::Box,
        "Caixinhas",
        Some(
            div()
                .text_size(px(13.0))
                .text_color(t.muted)
                .child(SharedString::from(v.pots_summary.clone()))
                .into_any_element(),
        ),
    );
    let mut grid = div().grid().grid_cols(2).gap(px(12.0)).w_full();
    for (i, pot) in v.pots.iter().enumerate() {
        let foot = v.pot_foots.get(i).cloned().unwrap_or_default();
        grid = grid.child(pot_tile(t, i, pot, &foot));
    }
    Card::new(t)
        .flex_1()
        .gap(px(16.0))
        .min_w_0()
        .child(header)
        .child(grid)
        .into_any_element()
}

fn pot_tile(t: &'static Tokens, i: usize, p: &PotRow, f: &PotFoot) -> Div {
    let color = color_of(t, &p.color);
    let tile = div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(32.0))
        .rounded(px(10.0))
        .bg(t.surface)
        .text_color(color)
        .text_size(px(16.0))
        .font_family(fonts::ICON_FAMILY)
        .child(reserve_glyph(&p.icon));
    let meter = match p.progress {
        Some(f) => div()
            .child(Progress::new(f64::from(f), 1.0, t))
            .into_any_element(),
        None => div()
            .h(px(6.0))
            .flex()
            .items_center()
            .child(
                div()
                    .flex_1()
                    .border_t_2()
                    .border_dashed()
                    .border_color(t.divider),
            )
            .into_any_element(),
    };
    let mut foot = div()
        .flex()
        .justify_between()
        .gap(px(8.0))
        .text_size(px(12.0))
        .text_color(t.muted)
        .child(SharedString::from(f.left.clone()));
    if let Some(right) = &f.right {
        foot = foot.child(SharedString::from(right.clone()));
    }
    let pace = p.pace_label.as_ref().map(|label| {
        div()
            .text_size(px(12.0))
            .text_color(if pace_warns(&p.pace) {
                t.warning
            } else {
                t.muted
            })
            .child(SharedString::from(label.clone()))
    });
    div()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .min_w_0()
        .rounded(px(18.0))
        .p(px(16.0))
        .bg(t.surface_2)
        .child(
            div().flex().items_center().gap(px(10.0)).child(tile).child(
                div()
                    .font_weight(fonts::weight(600))
                    .child(SharedString::from(p.name.clone())),
            ),
        )
        .child(Money::new(
            SharedString::from(format!("res-cx-{i}")),
            p.balance.clone(),
            20.0,
            t,
        ))
        .child(meter)
        .child(foot)
        .children(pace)
}

// ---- movimentações ----

fn movements_card(t: &'static Tokens, v: &ReservesView) -> AnyElement {
    let header = card_header(
        t,
        Icon::ArrowsUpdown,
        "Movimentações",
        Some(
            div()
                .text_size(px(13.0))
                .text_color(t.muted)
                .child(SharedString::from(month_name(&v.current_month)))
                .into_any_element(),
        ),
    );
    if v.movements.is_empty() {
        return Card::new(t)
            .flex_1()
            .items_center()
            .justify_center()
            .px(px(24.0))
            .py(px(32.0))
            .child(EmptyState::new(
                Icon::ArrowsUpdown,
                "Sem movimentações neste mês",
                format!(
                    "Nada foi guardado ou retirado em {}.",
                    super::transactions::month_in_words(&v.current_month)
                ),
                t,
            ))
            .into_any_element();
    }
    let mut list = div().flex().flex_col().pt(px(4.0));
    for (i, row) in v.movements.iter().enumerate() {
        list = list.child(movement_row(t, i, row));
    }
    let mut card = Card::new(t)
        .flex_1()
        .gap(px(10.0))
        .min_w_0()
        .child(header)
        .child(list);
    if v.movement_count > v.movements.len() {
        card = card.child(
            div()
                .text_size(px(12.0))
                .text_color(t.muted)
                .child(SharedString::from(format!(
                    "Mostrando as {} mais recentes de {}.",
                    v.movements.len(),
                    v.movement_count
                ))),
        );
    }
    card.into_any_element()
}

fn movement_row(t: &'static Tokens, i: usize, r: &MovementRow) -> Div {
    let (glyph, color, amount_color) = match r.kind {
        MovementKind::Deposit => (Icon::ArrowDownLeft, t.income, t.income),
        MovementKind::Withdrawal => (Icon::ArrowUpRight, t.expense, t.text),
    };
    // Sem `flex_wrap`: o valor nunca muda de lugar. Quem encolhe (com reticências) são o nome
    // e a meta; o que se perde é o autor, nunca o valor nem a data.
    let line = div()
        .flex()
        .items_center()
        .gap(px(12.0))
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(36.0))
                .rounded_full()
                .bg(color.opacity(0.14))
                .child(icon(glyph, px(16.0), color)),
        )
        .child(mark(
            div()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .font_weight(fonts::weight(500))
                        .child(SharedString::from(r.reserve_name.clone())),
                )
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .mt(px(2.0))
                        .text_size(px(12.0))
                        .text_color(t.muted)
                        .child(SharedString::from(movement_meta(r))),
                ),
            "mov-coluna",
        ))
        .child(
            div()
                .flex()
                .flex_col()
                .items_end()
                .flex_none()
                .child(mark(
                    div().child(
                        Money::new(
                            SharedString::from(format!("res-mov-{i}")),
                            r.amount.clone(),
                            14.0,
                            t,
                        )
                        .color(amount_color),
                    ),
                    "mov-valor",
                ))
                .child(mark(
                    div()
                        .mt(px(2.0))
                        .text_size(px(12.0))
                        .text_color(t.muted)
                        .child(SharedString::from(movement_date(&r.occurred_on))),
                    "mov-data",
                )),
        );
    let row = div()
        .flex()
        .flex_col()
        .py(px(11.0))
        .border_t_1()
        .border_color(t.divider)
        .child(line);
    match movement_tag(r) {
        // Linha própria embaixo, alinhada ao texto (ícone 36 + gap 12): ao lado do título o chip
        // apertava a coluna até vazar sobre o valor nos cartões estreitos. Cor só de token
        // neutro: o chip é rótulo, não alerta. Diverge do app de propósito (lá o chip fica na
        // linha do título): aqui a linha tem altura constante e o valor nunca muda de lugar.
        Some(tag) => row.child(
            div().flex().w_full().pl(px(48.0)).mt(px(6.0)).child(mark(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .h(px(22.0))
                    .px(px(10.0))
                    .rounded_full()
                    .border_1()
                    .border_color(t.divider)
                    .text_size(px(12.0))
                    .font_weight(fonts::weight(600))
                    .text_color(t.muted)
                    .child(tag),
                "mov-chip",
            )),
        ),
        None => row,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell as Counter;
    use std::rc::Rc;

    use gpui::{Render, TestAppContext};

    use crate::dashboard::list::RowAuthor;
    use crate::dashboard::reserves::EmergencyView;
    use crate::hub::snapshot::Snapshot;
    use crate::ui_model::app::tests::{app_with, app_with_fixtures, app_with_reserves};
    use crate::ui_model::app::{Msg, Screen, update};
    use crate::ui_model::window::Size;

    fn serie(balances: &[i64]) -> ReserveSeries {
        ReserveSeries {
            id: "r".into(),
            name: "R".into(),
            color: ReserveColor::Accent,
            balances: balances.to_vec(),
            labels: Vec::new(),
        }
    }

    #[test]
    fn grade_em_tres_larguras() {
        let ev = cell(3, Area::Evolution);
        assert_eq!((ev.col, ev.row, ev.col_span), (2, 1, 2));
        assert_eq!(cell(3, Area::Pots).col_span, 2);
        assert_eq!(cell(3, Area::Movements).col, 3);
        // Duas colunas: as movimentações sobem ao lado da emergência.
        assert_eq!(
            (cell(2, Area::Movements).col, cell(2, Area::Movements).row),
            (2, 1)
        );
        assert_eq!(cell(2, Area::Evolution).col_span, 2);
        // Uma coluna: empilhado, nenhum span passa de 1 e nenhuma linha se repete.
        let rows: Vec<i16> = [
            Area::Emergency,
            Area::Evolution,
            Area::Pots,
            Area::Movements,
        ]
        .into_iter()
        .map(|a| {
            let c = cell(1, a);
            assert_eq!((c.col, c.col_span), (1, 1));
            c.row
        })
        .collect();
        assert_eq!(rows, vec![1, 2, 3, 4]);
    }

    #[test]
    fn historico_conta_do_primeiro_mes_com_saldo() {
        assert_eq!(history_months(&[]), 0);
        assert_eq!(history_months(&[serie(&[0, 0, 0])]), 0);
        assert_eq!(history_months(&[serie(&[0, 0, 5])]), 1);
        assert_eq!(history_months(&[serie(&[0, 4, 5])]), 2);
        // Outra reserva que começou antes puxa o início.
        assert_eq!(
            history_months(&[serie(&[0, 0, 5, 6]), serie(&[1, 1, 1, 1])]),
            4
        );
    }

    #[test]
    fn rotulos_do_eixo_e_nota_do_parcial() {
        assert_eq!(axis_month("2026-12", false), "Dez");
        assert_eq!(axis_month("2026-11", true), "Nov*");
        assert_eq!(
            partial_note("2026-11", Some("Parcial · até 27 nov")),
            "*Novembro parcial, até 27 nov (trecho tracejado)."
        );
        assert_eq!(
            partial_note("2026-11", None),
            "*Novembro parcial (trecho tracejado)."
        );
    }

    #[test]
    fn movimentacao_em_texto() {
        assert_eq!(movement_date("2026-11-05"), "05 nov");
        assert_eq!(movement_date("lixo"), "lixo");
        let mut row = MovementRow {
            id: "m".into(),
            occurred_on: "2026-11-25".into(),
            description: "Guardado".into(),
            kind: MovementKind::Deposit,
            amount_minor: 100,
            amount: "+R$ 1,00".into(),
            reserve_name: "Viagem".into(),
            reserve_color: ReserveColor::Accent,
            author: Some(RowAuthor {
                id: "u".into(),
                name: "Ana".into(),
                color: "rose".into(),
            }),
            recurring: false,
            became_expense: false,
        };
        assert_eq!(movement_meta(&row), "Guardou · Ana");
        row.kind = MovementKind::Withdrawal;
        row.author = None;
        assert_eq!(movement_meta(&row), "Retirou");
    }

    /// Uma linha de movimentação numa largura dada.
    struct MovementProbe {
        row: MovementRow,
        width: f32,
    }

    impl Render for MovementProbe {
        fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
            div()
                .w(px(self.width))
                .child(movement_row(Tokens::of(true), 0, &self.row))
        }
    }

    fn maria() -> MovementRow {
        MovementRow {
            id: "m".into(),
            occurred_on: "2026-11-25".into(),
            description: "Retirado".into(),
            kind: MovementKind::Withdrawal,
            amount_minor: 1_234_567,
            amount: "−R$ 12.345,67".into(),
            reserve_name: "Viagem".into(),
            reserve_color: ReserveColor::Accent,
            author: Some(RowAuthor {
                id: "u".into(),
                name: "Maria Aparecida".into(),
                color: "rose".into(),
            }),
            recurring: false,
            became_expense: true,
        }
    }

    fn medir(width: f32, names: &[&'static str]) -> Vec<gpui::Bounds<gpui::Pixels>> {
        let mut cx = TestAppContext::single();
        let row = maria();
        let (_view, window) = cx.add_window_view(|_, _| MovementProbe { row, width });
        window.update(|w, cx| w.draw(cx).clear(cx));
        names
            .iter()
            .map(|n| window.debug_bounds(n).expect(n))
            .collect()
    }

    /// O chip "Virou despesa" com autor longo e valor grande, nas larguras reais da linha: fica
    /// inteiro numa linha própria dentro do card, e o valor fica na linha do título.
    #[test]
    fn chip_inteiro_e_longe_do_valor() {
        // NoopTextSystem: 0,6em por caractere, 7,2px a 12px; mais padding e borda.
        let inteiro = "Virou despesa".chars().count() as f32 * 7.2 + 20.0;
        for width in [180.0, 260.0, 360.0] {
            let b = medir(width, &["mov-chip", "mov-coluna", "mov-valor"]);
            let (chip, col, valor) = (b[0], b[1], b[2]);
            assert!(
                f32::from(chip.size.width) >= inteiro - 0.5,
                "{width}: cortado {chip:?}"
            );
            assert!(
                f32::from(chip.origin.x + chip.size.width) <= width + 0.5,
                "{width}: fora do card {chip:?}"
            );
            // O valor na linha do título (metade de cima da coluna), e o chip abaixo dos dois.
            assert!(
                valor.origin.y < col.origin.y + col.size.height / 2.0,
                "{width}: valor desceu {valor:?}"
            );
            assert!(
                chip.origin.y >= col.origin.y + col.size.height,
                "{width}: {chip:?}"
            );
            assert!(
                chip.origin.y >= valor.origin.y + valor.size.height,
                "{width}: {chip:?}"
            );
            assert!(
                f32::from(valor.origin.x + valor.size.width) <= width + 0.5,
                "{width}: valor fora {valor:?}"
            );
        }
    }

    /// Com "Maria Aparecida" e a coluna de texto da janela padrão de 1440px (~158px), a data
    /// aparece inteira: ela fica embaixo do valor e não é ela que a meta trunca.
    #[test]
    fn data_inteira_com_autor_longo() {
        let data = movement_date("2026-11-25");
        // Linha = ícone 36 + gap 12 + coluna + gap 12 + valor (13 caracteres a 14px).
        let width = 48.0 + 158.0 + 12.0 + 13.0 * 8.4;
        let b = medir(width, &["mov-coluna", "mov-data"]);
        let (col, d) = (b[0], b[1]);
        assert!(
            (150.0..170.0).contains(&f32::from(col.size.width)),
            "{col:?}"
        );
        assert!(
            f32::from(d.size.width) >= data.chars().count() as f32 * 7.2 - 0.5,
            "data cortada: {d:?}"
        );
        assert!(f32::from(d.origin.x + d.size.width) <= width + 0.5, "{d:?}");
    }

    #[test]
    fn chip_virou_despesa() {
        let mut row = MovementRow {
            id: "m".into(),
            occurred_on: "2026-11-25".into(),
            description: "Retirado".into(),
            kind: MovementKind::Withdrawal,
            amount_minor: 100,
            amount: "−R$ 1,00".into(),
            reserve_name: "Viagem".into(),
            reserve_color: ReserveColor::Accent,
            author: None,
            recurring: false,
            became_expense: true,
        };
        assert_eq!(movement_tag(&row), Some("Virou despesa"));
        row.became_expense = false;
        assert_eq!(movement_tag(&row), None);
    }

    #[test]
    fn textos_do_custo_essencial() {
        assert_eq!(cost_note(true, 0), "informado no app");
        assert_eq!(cost_note(false, 6), "média dos últimos 6\u{a0}meses");
        assert!(cost_help(false).contains("6\u{a0}meses"));
        assert!(cost_help(true).contains("informado"));
    }

    #[test]
    fn ritmo_ruim_pede_atencao() {
        assert!(pace_warns(&Pace::Behind {
            recurring: 1,
            needed: 2
        }));
        assert!(pace_warns(&Pace::Overdue { remaining: 1 }));
        assert!(!pace_warns(&Pace::Reached));
        assert!(!pace_warns(&Pace::NoGoal));
    }

    // ---- montagem ----

    struct Probe {
        state: Entity<HubState>,
        focus: ReservesFocus,
        dark: bool,
        size: (f32, f32),
        renders: Rc<Counter<u32>>,
    }

    impl Render for Probe {
        fn render(&mut self, _: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
            self.renders.set(self.renders.get() + 1);
            let app = &self.state.read(cx).app;
            div()
                .w(px(self.size.0))
                .h(px(self.size.1))
                .flex()
                .flex_col()
                .child(render(Tokens::of(self.dark), app, &self.state, &self.focus))
        }
    }

    fn side_width(window: f32) -> f32 {
        use crate::gui::shell::sidebar::{RAIL_WIDTH, WIDTH};
        if crate::ui_model::shell::is_rail(window) {
            RAIL_WIDTH
        } else {
            WIDTH
        }
    }

    fn mount(mut app: Model, dark: bool, width: f32) {
        app.window_size = Size::new(width, 900.0);
        let mut cx = TestAppContext::single();
        let state = cx.new(|_| HubState::new(app));
        let renders = Rc::new(Counter::new(0));
        let seen = renders.clone();
        let (_view, window) = cx.add_window_view(|_, cx| Probe {
            state,
            focus: ReservesFocus::new(cx),
            dark,
            // A area da tela e a janela menos a barra lateral (ou o trilho, abaixo de 1024).
            size: (width - side_width(width), 1400.0),
            renders: seen,
        });
        window.update(|w, cx| w.draw(cx).clear(cx));
        assert!(renders.get() > 0);
    }

    fn with_reserves() -> Model {
        let dir = tempfile::tempdir().expect("diretorio temporario");
        let (mut app, _rx, _tx) = app_with_reserves(dir.path());
        app.snapshot.status = crate::hub::snapshot::Status::Running;
        app.screen = Screen::Reserves;
        app
    }

    #[test]
    fn monta_com_reservas_nos_dois_temas_e_tres_larguras() {
        for dark in [true, false] {
            for width in [1440.0, 1000.0, 700.0] {
                mount(with_reserves(), dark, width);
            }
        }
    }

    #[test]
    fn monta_com_valores_ocultos_e_mes_passado() {
        let mut app = with_reserves();
        let _ = update(&mut app, Msg::ToggleHideValues);
        mount(app, true, 1440.0);
        let mut app = with_reserves();
        let _ = update(&mut app, Msg::PrevMonth);
        mount(app, false, 1440.0);
    }

    #[test]
    fn monta_os_vazios() {
        // Sem nenhuma reserva (artboard Estados) e com lancamentos sem reservas.
        for dark in [true, false] {
            let dir = tempfile::tempdir().expect("diretorio temporario");
            let (mut app, _rx, _tx) = app_with_fixtures(dir.path());
            app.snapshot.status = crate::hub::snapshot::Status::Running;
            app.screen = Screen::Reserves;
            assert!(app.reserves.is_empty);
            mount(app, dark, 1440.0);
        }
        let dir = tempfile::tempdir().expect("diretorio temporario");
        let (mut app, _rx, _tx) = app_with(Snapshot::default(), dir.path().to_path_buf());
        app.screen = Screen::Reserves;
        mount(app, true, 1440.0);
    }

    #[test]
    fn modelo_das_fixtures_decide_os_estados() {
        let app = with_reserves();
        let v = &app.reserves;
        assert!(!v.is_empty);
        assert_eq!(
            total_note(v).starts_with("Emergência + "),
            v.emergency.is_some()
        );
        let e = v.emergency.as_ref().expect("emergencia nas fixtures");
        assert_eq!(
            coverage(e) == Coverage::Reached,
            v.emergency_surplus.is_some() || e.balance_minor == e.goal_minor
        );
        assert!((0.0..=1.0).contains(&goal_fraction(e)));
    }

    /// Emergência do artboard principal: 103% da meta (+R$ 1.080,00), a partir da das fixtures.
    fn coberta(app: &mut Model) {
        let e = app
            .reserves
            .emergency
            .as_mut()
            .expect("emergencia nas fixtures");
        e.balance_minor = e.goal_minor + 108_000;
        e.pct_label = "103% da meta".into();
        e.coverage_label = "6,2".into();
        e.remaining_label = "Meta alcançada".into();
        // Pelo `Money` do app: oculto, o excedente vira a mascara como no modelo real.
        app.reserves.emergency_surplus =
            Some(crate::dashboard::money::Money::new(app.hide_values).plus(108_000));
        app.reserves.emergency_eta = None;
    }

    #[test]
    fn monta_a_emergencia_coberta_nos_dois_temas_ocultos_e_estreita() {
        for dark in [true, false] {
            for width in [1440.0, 700.0] {
                let mut app = with_reserves();
                coberta(&mut app);
                let e = app.reserves.emergency.as_ref().expect("emergencia");
                assert_eq!(coverage(e), Coverage::Reached);
                assert!(e.cost.is_some(), "as linhas de custo precisam de custo");
                mount(app, dark, width);
            }
        }
        let mut app = with_reserves();
        coberta(&mut app);
        let _ = update(&mut app, Msg::ToggleHideValues);
        // O toggle reconstroi `app.reserves`: reaplica a cobertura sobre o modelo oculto.
        coberta(&mut app);
        let e = app.reserves.emergency.as_ref().expect("emergencia");
        assert_eq!(coverage(e), Coverage::Reached);
        assert_eq!(
            app.reserves.emergency_surplus.as_deref(),
            Some(crate::dashboard::money::MASK)
        );
        mount(app, true, 1440.0);
    }

    struct EmergencyProbe {
        view: ReservesView,
        focus: ReservesFocus,
        width: f32,
    }

    impl Render for EmergencyProbe {
        fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
            div()
                .w(px(self.width))
                .flex()
                .flex_col()
                .child(emergency_card(Tokens::of(true), &self.view, &self.focus))
        }
    }

    /// #84 item 5: o chip "Ainda não coberta" desce para a linha de baixo e o título fica
    /// inteiro ("Reserva de emergência", sem reticências), em vez de dividir a linha com ele.
    #[test]
    fn titulo_da_emergencia_fica_inteiro_e_o_chip_desce() {
        // NoopTextSystem: 0,6em por caractere (15 px de fonte) = 9 px; 21 letras.
        let titulo_inteiro = "Reserva de emergência".chars().count() as f32 * 9.0;
        // Larguras de card realistas a 960 e a 1440 (1 a 3 colunas), todas estreitas demais
        // para título e chip lado a lado.
        for width in [300.0, 340.0, 420.0] {
            let app = with_reserves();
            let view = app.reserves.clone();
            let e = view.emergency.as_ref().expect("emergencia nas fixtures");
            assert_eq!(
                coverage(e),
                Coverage::Short,
                "a fixture tem a meta por cobrir"
            );
            let mut cx = TestAppContext::single();
            let (_view, window) = cx.add_window_view(|_, cx| EmergencyProbe {
                view,
                focus: ReservesFocus::new(cx),
                width,
            });
            window.update(|w, cx| w.draw(cx).clear(cx));
            let titulo = window.debug_bounds("cab-titulo").expect("titulo");
            let selo = window.debug_bounds("cab-direita").expect("chip");
            assert!(
                f32::from(titulo.size.width) >= titulo_inteiro,
                "{width}: titulo cortado ({titulo:?}, texto {titulo_inteiro})"
            );
            let ao_lado = titulo.origin.x + titulo.size.width <= selo.origin.x + px(0.5);
            let abaixo = titulo.origin.y + titulo.size.height <= selo.origin.y + px(0.5);
            assert!(ao_lado || abaixo, "{width}: {titulo:?} invade {selo:?}");
        }
    }

    fn emergencia(balance: i64, goal: i64) -> EmergencyView {
        let mut base = with_reserves()
            .reserves
            .emergency
            .expect("emergencia nas fixtures");
        base.balance_minor = balance;
        base.goal_minor = goal;
        base
    }

    #[test]
    fn cobertura_e_fracao_da_meta() {
        let c = |b, g| {
            let e = emergencia(b, g);
            (coverage(&e), goal_fraction(&e))
        };
        assert_eq!(c(390_000, 390_000), (Coverage::Reached, 1.0));
        assert_eq!(c(498_000, 390_000), (Coverage::Reached, 1.0));
        assert_eq!(c(195_000, 390_000), (Coverage::Short, 0.5));
        assert_eq!(c(-5_000, 390_000), (Coverage::Short, 0.0));
        assert_eq!(c(100, 0), (Coverage::NoGoal, 0.0));
        assert_eq!(c(100, -1), (Coverage::NoGoal, 0.0));
    }
}
