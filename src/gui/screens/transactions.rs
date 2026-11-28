//! Lançamentos (Lancamentos · Estados): três cards de resumo, a lista do mês agrupada por dia e
//! os filtros de categoria e autor. Somente leitura: o hub nunca cria nem edita lançamento.
//!
//! A tela só lê o `TransactionsView` pronto: texto de dinheiro, plural e rótulo de dia vêm do
//! modelo, senão o número vazaria por cima do botão "Ocultar valores".

use std::cell::RefCell;

use gpui::{
    AnyElement, App, ClickEvent, Div, Entity, FocusHandle, Hsla, IntoElement, MouseButton,
    ParentElement as _, Role, ScrollHandle, SharedString, Styled as _, Window, deferred, div,
    prelude::*, px,
};

use crate::dashboard::contract::{Kind, ReportState};
use crate::dashboard::list::{ALL_CATEGORIES_COLOR, CategoryOption, Filters, ListRow, NONE_KEY};
use crate::dashboard::periods::month_long;
use crate::dashboard::view::TransactionsView;
use crate::gui::components::avatar::{Avatar, profile_color};
use crate::gui::components::button::{Button, Variant};
use crate::gui::components::card::Card;
use crate::gui::components::empty::EmptyState;
use crate::gui::components::focus;
use crate::gui::components::money::Money;
use crate::gui::components::sparkle::sparkle;
use crate::gui::components::stat::Stat;
use crate::gui::fonts;
use crate::gui::icons::{Icon, icon};
use crate::gui::root::{HubState, dispatch_later};
use crate::gui::theme::Tokens;
use crate::ui_model::app::{App as Model, Msg};
use crate::ui_model::shell::{Arrival, OPENING_TEXT, screen_arrival};

/// Pesos das colunas da tabela do design: `2.2fr 1.3fr 1fr 1fr 128px`.
const COL_DESCRIPTION: f32 = 2.2;
const COL_CATEGORY: f32 = 1.3;
const COL_PAYMENT: f32 = 1.0;
const COL_AUTHOR: f32 = 1.0;
const COL_VALUE: f32 = 128.0;
const ROW_HEIGHT: f32 = 56.0;
/// Quantos chips de autor têm alvo de Tab: "Todos", os perfis e "Sem autor". Mais perfis que
/// isso ainda aparecem, só que sem foco por teclado (um hub doméstico tem poucas pessoas).
const AUTHOR_HANDLES: usize = 10;
/// Quantos itens do menu de categoria têm alvo de Tab; os que passam disso seguem clicáveis.
const CATEGORY_HANDLES: usize = 32;

/// Os `FocusHandle`s da tela, guardados pela view raiz: um handle novo por quadro perderia o
/// foco a cada redesenho (mesmo motivo do `DashboardFocus`).
pub struct TransactionsFocus {
    pub category: FocusHandle,
    /// Itens do menu de categoria: sem eles o teclado abre o menu e não consegue escolher.
    pub category_items: Vec<FocusHandle>,
    pub authors: Vec<FocusHandle>,
    pub clear: FocusHandle,
    pub load_more: FocusHandle,
    pub empty_action: FocusHandle,
    /// Rolagem da lista: o gpui guarda o deslocamento pelo id entre quadros, então trocar de mês
    /// ou de filtro deixaria a lista no meio da nova. Zera-se em `reset_scroll`.
    pub scroll: ScrollHandle,
    /// Mês e filtros do último quadro, para saber quando a lista deve voltar ao topo.
    scroll_key: RefCell<String>,
}

impl TransactionsFocus {
    pub fn new<T: 'static>(cx: &mut gpui::Context<T>) -> TransactionsFocus {
        TransactionsFocus {
            category: cx.focus_handle().tab_stop(true),
            category_items: (0..CATEGORY_HANDLES)
                .map(|_| cx.focus_handle().tab_stop(true))
                .collect(),
            authors: (0..AUTHOR_HANDLES)
                .map(|_| cx.focus_handle().tab_stop(true))
                .collect(),
            clear: cx.focus_handle().tab_stop(true),
            load_more: cx.focus_handle().tab_stop(true),
            empty_action: cx.focus_handle().tab_stop(true),
            scroll: ScrollHandle::new(),
            scroll_key: RefCell::new(String::new()),
        }
    }

    /// Volta a lista ao topo quando o mês ou os filtros mudaram desde o último quadro.
    fn reset_scroll(&self, app: &Model) {
        let key = format!("{}|{:?}|{:?}", app.month_idx, app.book, app.filters);
        if *self.scroll_key.borrow() != key {
            *self.scroll_key.borrow_mut() = key;
            self.scroll.set_offset(gpui::point(px(0.0), px(0.0)));
        }
    }
}

/// O valor de Receitas/Despesas sem o sinal da linha ("+R$ 1,00" vira "R$ 1,00"): os cards do
/// design mostram o valor limpo, o sinal já está no ícone. A máscara não tem sinal e passa.
pub fn without_sign(label: &str) -> &str {
    label.trim_start_matches(['+', '−', '-'])
}

/// Qual dos vazios do design vale para a lista.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EmptyKind {
    /// O hub não tem lançamento nenhum.
    Hub,
    /// Os filtros esvaziaram o mês.
    Filters,
    /// Mês sem lançamento.
    Month,
}

pub fn empty_kind(v: &TransactionsView, filters: &Filters) -> Option<EmptyKind> {
    if v.is_empty_hub {
        Some(EmptyKind::Hub)
    } else if v.list.count > 0 {
        None
    } else if filters.is_active() {
        Some(EmptyKind::Filters)
    } else {
        Some(EmptyKind::Month)
    }
}

/// "maio de 2025", como o texto do vazio do design.
pub fn month_in_words(month: &str) -> String {
    format!("{} de {}", month_long(month), month.get(..4).unwrap_or(""))
}

/// "Nenhum lançamento de Lazer feito por Rafael em novembro." Cada pedaço só entra se o filtro
/// correspondente está ligado; sem nenhum dos dois (filtro de tipo, que a tela nova não tem)
/// cai no texto genérico.
pub fn filtered_text(v: &TransactionsView, filters: &Filters) -> String {
    let mut text = String::from("Nenhum lançamento");
    if let Some(c) = &v.selected_category {
        text.push_str(&format!(" de {}", c.name));
    }
    if !filters.authors.is_empty() {
        let names: Vec<&str> = filters
            .authors
            .iter()
            .map(|key| {
                if key == NONE_KEY {
                    "Sem autor"
                } else {
                    v.authors
                        .iter()
                        .find(|a| &a.id == key)
                        .map_or("autor removido", |a| a.name.as_str())
                }
            })
            .collect();
        text.push_str(&format!(" feito por {}", names.join(" e ")));
    }
    if v.selected_category.is_none() && filters.authors.is_empty() {
        text.push_str(" com esses filtros");
    }
    text.push_str(&format!(" {}.", v.in_month_label));
    text
}

/// Subtítulo da linha: a recorrência, ou o porquê de a linha não somar.
pub fn subtitle(row: &ListRow) -> Option<String> {
    match row.report_state {
        Some(ReportState::Transfer) => Some("Transferência · não soma".to_string()),
        Some(ReportState::Hidden) => Some("Fora das somas".to_string()),
        None => row.recurrence_label.clone(),
    }
}

pub fn render(
    t: &'static Tokens,
    app: &Model,
    state: &Entity<HubState>,
    focus: &TransactionsFocus,
) -> AnyElement {
    let v = &app.transactions;
    // No boot o vazio seria falso: o esqueleto entra antes de filtros e tabela.
    if screen_arrival(app, !v.is_empty_hub) == Arrival::Opening {
        return opening(t);
    }
    focus.reset_scroll(app);
    let kind = empty_kind(v, &app.filters);
    let mut root = div()
        .relative()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .w_full()
        .gap(px(20.0));
    if kind != Some(EmptyKind::Hub) {
        root = root.child(summary(t, v));
    }
    root = root.child(list_card(t, app, state, focus, kind));
    if app.cat_menu_open {
        // Camada que fecha o menu ao clicar fora; o menu em si fica ao lado do botão.
        let state = state.clone();
        root = root.child(
            deferred(
                div()
                    .id("lanc-fecha-menu")
                    .absolute()
                    .inset_0()
                    .occlude()
                    .on_mouse_down(MouseButton::Left, move |_, _: &mut Window, cx: &mut App| {
                        dispatch_later(&state, Msg::CloseCategoryMenu, cx);
                    }),
            )
            .with_priority(1),
        );
    }
    root.into_any_element()
}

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

// ---- resumo ----

fn summary(t: &'static Tokens, v: &TransactionsView) -> Div {
    let circle = |glyph: Icon, color: Hsla| {
        div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(44.0))
            .rounded_full()
            .bg(color.opacity(0.15))
            .child(icon(glyph, px(20.0), color))
    };
    let stat_card =
        |id: &'static str, glyph: Icon, color: Hsla, label: &str, value: &str, note: &str| {
            Card::new(t)
                .flex_1()
                .min_w(px(280.0))
                .min_h(px(120.0))
                .flex_row()
                .items_center()
                .gap(px(16.0))
                .px(px(24.0))
                .py(px(22.0))
                .child(circle(glyph, color))
                .child(
                    Stat::new(id, label.to_string(), value.to_string(), t)
                        .size(30.0)
                        .note(note.to_string()),
                )
        };
    let on = t.on_highlight;
    let on_muted = t.on_highlight_muted;
    let delta = v
        .delta
        .as_ref()
        .map(|d| format!("{} {}", d.value, d.suffix));
    let balance = Card::highlight(t)
        .relative()
        .overflow_hidden()
        .flex_1()
        .min_w(px(280.0))
        .min_h(px(120.0))
        .flex_row()
        .items_center()
        .gap(px(16.0))
        .px(px(24.0))
        .py(px(22.0))
        .child(sparkle(150.0, -34.0, -40.0))
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(44.0))
                .rounded_full()
                .bg(gpui::white().opacity(0.4))
                .child(icon(Icon::Scale, px(20.0), on)),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .min_w_0()
                .child(
                    div()
                        .text_size(px(13.0))
                        .text_color(on_muted)
                        .child("Saldo"),
                )
                .child(Money::new("lanc-saldo", v.list.balance_label.clone(), 30.0, t).color(on))
                .children(delta.map(|d| {
                    div()
                        .text_size(px(12.0))
                        .text_color(on_muted)
                        .child(SharedString::from(d))
                })),
        );
    div()
        .flex()
        .flex_wrap()
        .gap(px(20.0))
        .w_full()
        .child(stat_card(
            "lanc-receitas",
            Icon::ArrowDownLeft,
            t.income,
            "Receitas",
            without_sign(&v.list.income_label),
            &v.income_count_label,
        ))
        .child(stat_card(
            "lanc-despesas",
            Icon::ArrowUpRight,
            t.expense,
            "Despesas",
            without_sign(&v.list.expense_label),
            &v.expense_count_label,
        ))
        .child(balance)
}

// ---- card da lista ----

fn list_card(
    t: &'static Tokens,
    app: &Model,
    state: &Entity<HubState>,
    focus: &TransactionsFocus,
    kind: Option<EmptyKind>,
) -> Card {
    let v = &app.transactions;
    let (title, suffix) = if kind == Some(EmptyKind::Filters) {
        ("0 lançamentos".to_string(), "com filtros".to_string())
    } else {
        (v.count_label.clone(), v.in_month_label.clone())
    };
    let head = div()
        .flex()
        .flex_none()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .pb(px(8.0))
        .child(
            div()
                .flex()
                .gap(px(5.0))
                .text_size(px(15.0))
                .font_weight(fonts::weight(600))
                .child(SharedString::from(title))
                .child(
                    div()
                        .font_weight(fonts::weight(400))
                        .text_color(t.muted)
                        .child(SharedString::from(suffix)),
                ),
        )
        .child(filters(t, app, state, focus));
    let card = Card::new(t)
        .flex_1()
        .min_h_0()
        .gap(px(8.0))
        .pt(px(20.0))
        .pb(px(12.0))
        .child(head);
    match kind {
        Some(k) => card.child(empty(t, app, state, focus, k)),
        None => card
            .child(table(t, v, focus))
            .child(footer(t, v, state, focus)),
    }
}

fn filters(
    t: &'static Tokens,
    app: &Model,
    state: &Entity<HubState>,
    focus: &TransactionsFocus,
) -> Div {
    let state = state.clone();
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(10.0))
        .child(category_pill(t, app, &state, focus))
        .child(authors(t, app, &state, focus))
        .child(clear_button(t, app.filters.is_active(), &state, focus))
}

/// "Limpar filtros" do design (Estados): dourado e 600 com filtro ligado; sem filtro, `muted`,
/// 500 e a 50 %. O `Button` fantasma pinta `text`, por isso a tela tem o seu.
fn clear_button(
    t: &'static Tokens,
    on: bool,
    state: &Entity<HubState>,
    focus: &TransactionsFocus,
) -> gpui::Stateful<Div> {
    let state = state.clone();
    let hover = t.surface_2;
    let base = div()
        .id("lanc-limpar")
        .role(Role::Button)
        .aria_label("Limpar filtros")
        .flex()
        .items_center()
        .h(px(40.0))
        .rounded_full()
        .text_size(px(13.0))
        .child("Limpar filtros");
    if !on {
        return base
            .px(px(12.0))
            .font_weight(fonts::weight(500))
            .text_color(t.muted)
            .opacity(0.5);
    }
    base.px(px(14.0))
        .font_weight(fonts::weight(600))
        .text_color(t.accent)
        .track_focus(&focus.clear)
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .focus_visible(focus::style(t, t.surface))
        .on_click(move |_, _: &mut Window, cx: &mut App| {
            dispatch_later(&state, Msg::ClearFilters, cx);
        })
}

fn category_pill(
    t: &'static Tokens,
    app: &Model,
    state: &Entity<HubState>,
    focus: &TransactionsFocus,
) -> Div {
    let v = &app.transactions;
    let selected = v.selected_category.as_ref();
    let label = selected.map_or("Todas", |c| c.name.as_str());
    // Pílula destacada em dourado quando há filtro de categoria (Estados · filtros ativos).
    let (bg, fg, muted) = if selected.is_some() {
        (t.accent_900, t.accent_200, t.accent_200.opacity(0.85))
    } else {
        (t.surface_2, t.text, t.muted)
    };
    let toggle = {
        let state = state.clone();
        move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
            dispatch_later(&state, Msg::ToggleCategoryMenu, cx);
        }
    };
    let button = div()
        .id("lanc-categoria")
        .role(Role::Button)
        .aria_label(SharedString::from(format!("Categoria: {label}")))
        .track_focus(&focus.category)
        .flex()
        .items_center()
        .gap(px(8.0))
        .h(px(40.0))
        .px(px(14.0))
        .rounded_full()
        .bg(bg)
        // Anel interno de 1 px (`inset 0 0 0 1px var(--accent)`): a borda do gpui fica dentro
        // da caixa, como o inset do design.
        .when(selected.is_some(), |d| d.border_1().border_color(t.accent))
        .cursor_pointer()
        .focus_visible(focus::style(t, t.surface))
        .on_click(toggle)
        .child(
            div()
                .text_size(px(12.0))
                .text_color(muted)
                .child("Categoria"),
        )
        .child(
            div()
                .text_size(px(14.0))
                .font_weight(fonts::weight(600))
                .text_color(fg)
                .child(SharedString::from(label.to_string())),
        )
        .child(icon(
            Icon::ChevronDown,
            px(14.0),
            if selected.is_some() { fg } else { muted },
        ));
    let mut wrap = div().relative().child(button);
    if app.cat_menu_open {
        wrap = wrap.child(
            deferred(
                category_menu(t, app, state, focus)
                    .absolute()
                    .top(px(44.0))
                    .left_0(),
            )
            .with_priority(2),
        );
    }
    wrap
}

fn category_menu(
    t: &'static Tokens,
    app: &Model,
    state: &Entity<HubState>,
    focus: &TransactionsFocus,
) -> gpui::Stateful<Div> {
    let current = app.filters.category.as_deref();
    let item = |i: usize, opt: &CategoryOption| {
        let on = opt.key.as_deref() == current;
        let color = if opt.color == ALL_CATEGORIES_COLOR {
            t.muted
        } else {
            profile_color(&opt.color, t)
        };
        let key = opt.key.clone();
        let state = state.clone();
        let hover = t.surface_2;
        div()
            .id(("lanc-cat", i))
            .role(Role::MenuItem)
            .when_some(focus.category_items.get(i), |d, h| d.track_focus(h))
            .flex()
            .items_center()
            .gap(px(10.0))
            .h(px(34.0))
            .px(px(12.0))
            .rounded(px(12.0))
            .text_size(px(13.0))
            .cursor_pointer()
            .focus_visible(focus::style(t, t.surface))
            .when(on, |d| {
                d.bg(t.accent_900)
                    .text_color(t.accent_200)
                    .font_weight(fonts::weight(600))
            })
            .when(!on, |d| d.hover(move |s| s.bg(hover)))
            .on_click(move |_, _: &mut Window, cx: &mut App| {
                dispatch_later(&state, Msg::PickCategory(key.clone()), cx);
            })
            .child(div().size(px(8.0)).flex_none().rounded_full().bg(color))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(SharedString::from(opt.name.clone())),
            )
            .child(
                div()
                    .text_size(px(12.0))
                    .text_color(if on { t.accent_200 } else { t.muted })
                    .child(SharedString::from(opt.count.to_string())),
            )
    };
    div()
        .id("lanc-menu")
        .role(Role::Menu)
        .occlude()
        .w(px(260.0))
        .max_h(px(360.0))
        .overflow_y_scroll()
        .p(px(6.0))
        .rounded(px(16.0))
        .bg(t.surface)
        .border_1()
        .border_color(t.divider)
        .shadow(vec![t.dialog_shadow.clone()])
        .flex()
        .flex_col()
        .children(
            app.transactions
                .categories
                .iter()
                .enumerate()
                .map(|(i, o)| item(i, o)),
        )
}

fn authors(
    t: &'static Tokens,
    app: &Model,
    state: &Entity<HubState>,
    focus: &TransactionsFocus,
) -> gpui::Stateful<Div> {
    let v = &app.transactions;
    let mut chips: Vec<(String, Option<String>)> = vec![("Todos".to_string(), None)];
    chips.extend(
        v.authors
            .iter()
            .map(|a| (a.name.clone(), Some(a.id.clone()))),
    );
    if v.unauthored_chip {
        chips.push(("Sem autor".to_string(), Some(NONE_KEY.to_string())));
    }
    let chip = |i: usize, label: String, key: Option<String>| {
        let on = match &key {
            None => app.filters.authors.is_empty(),
            Some(k) => app.filters.authors.contains(k),
        };
        let state = state.clone();
        let hover = t.divider;
        div()
            .id(("lanc-autor", i))
            .role(Role::Button)
            .aria_label(SharedString::from(label.clone()))
            .aria_toggled(on.into())
            .when_some(focus.authors.get(i), |d, h| d.track_focus(h))
            .flex()
            .items_center()
            .h(px(32.0))
            .px(px(14.0))
            .rounded_full()
            .text_size(px(13.0))
            .cursor_pointer()
            .focus_visible(focus::style(t, t.surface_2))
            .when(on, |d| {
                d.bg(t.accent_900)
                    .text_color(t.accent_200)
                    .font_weight(fonts::weight(600))
            })
            .when(!on, |d| d.text_color(t.muted).hover(move |s| s.bg(hover)))
            .on_click(move |_, _: &mut Window, cx: &mut App| {
                let msg = match &key {
                    None => Msg::AllAuthors,
                    Some(k) => Msg::ToggleAuthor(k.clone()),
                };
                dispatch_later(&state, msg, cx);
            })
            .child(SharedString::from(label))
    };
    div()
        .id("lanc-autores")
        .role(Role::Group)
        .aria_label("Autor")
        .flex()
        .items_center()
        .gap(px(4.0))
        .h(px(40.0))
        .px(px(4.0))
        .rounded_full()
        .bg(t.surface_2)
        .child(
            div()
                .text_size(px(12.0))
                .text_color(t.muted)
                .pl(px(10.0))
                .pr(px(8.0))
                .child("Autor"),
        )
        .children(
            chips
                .into_iter()
                .enumerate()
                .map(|(i, (label, key))| chip(i, label, key)),
        )
}

// ---- tabela ----

/// Coluna de largura fixa (a do valor).
fn fixed(width: f32) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .min_w_0()
        .px(px(12.0))
        .w(px(width))
}

/// Coluna proporcional (`fr` do design): base zero e crescimento pelo peso, para o cabeçalho,
/// os grupos e as linhas alinharem sem uma tabela de verdade.
fn fr(weight: f32) -> Div {
    let mut d = div()
        .flex()
        .items_center()
        .min_w_0()
        .px(px(12.0))
        .flex_basis(px(0.0));
    d.style().flex_grow = Some(weight);
    d.style().flex_shrink = Some(1.0);
    d
}

fn table(t: &'static Tokens, v: &TransactionsView, focus: &TransactionsFocus) -> Div {
    let head_cell = |d: Div, text: &'static str| {
        d.text_size(px(12.0))
            .text_color(t.muted)
            .font_weight(fonts::weight(500))
            .child(text)
    };
    let header = div()
        .flex()
        .flex_none()
        .items_center()
        .pb(px(12.0))
        .border_b_1()
        .border_color(t.divider)
        .child(head_cell(fr(COL_DESCRIPTION), "Descrição"))
        .child(head_cell(fr(COL_CATEGORY), "Categoria"))
        .child(head_cell(fr(COL_PAYMENT), "Pagamento"))
        .child(head_cell(fr(COL_AUTHOR), "Autor"))
        .child(head_cell(fixed(COL_VALUE).justify_end(), "Valor"));
    let mut body = div().flex().flex_col();
    let mut n = 0usize;
    for (group, rows) in v.shown_groups() {
        body = body.child(
            div()
                .flex()
                .items_center()
                .pt(px(18.0))
                .pb(px(8.0))
                .text_size(px(12.0))
                .text_color(t.muted)
                .child(
                    fr(COL_DESCRIPTION + COL_CATEGORY + COL_PAYMENT + COL_AUTHOR)
                        .font_weight(fonts::weight(600))
                        .child(SharedString::from(group.day_label.clone())),
                )
                .child(
                    fixed(COL_VALUE)
                        .justify_end()
                        .child(SharedString::from(group.net.clone())),
                ),
        );
        for row in rows {
            body = body.child(table_row(t, n, row));
            n += 1;
        }
    }
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .child(header)
        .child(
            div()
                .id("lanc-linhas")
                .track_scroll(&focus.scroll)
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .child(body),
        )
}

fn table_row(t: &'static Tokens, i: usize, row: &ListRow) -> gpui::Stateful<Div> {
    let hover = t.surface_2;
    let dot = row
        .category_color
        .as_deref()
        .map_or(t.muted, |c| profile_color(c, t));
    let amount_color = if row.kind == Kind::Income {
        t.income
    } else {
        t.text
    };
    let author: AnyElement = match &row.author {
        Some(a) => div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .min_w_0()
            .child(Avatar::new(a.name.clone(), a.color.clone(), t).size(24.0))
            .child(SharedString::from(a.name.clone()))
            .into_any_element(),
        None => div()
            .text_color(t.muted)
            .child("Sem autor")
            .into_any_element(),
    };
    div()
        .id(("lanc-linha", i))
        .text_size(px(14.0))
        .flex()
        .items_center()
        .h(px(ROW_HEIGHT))
        .border_b_1()
        .border_color(t.divider)
        .hover(move |s| s.bg(hover))
        .child(
            fr(COL_DESCRIPTION).child(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .child(
                        div()
                            .font_weight(fonts::weight(500))
                            .truncate()
                            .child(SharedString::from(row.description.clone())),
                    )
                    .children(subtitle(row).map(|s| {
                        div()
                            .mt(px(2.0))
                            .text_size(px(12.0))
                            .text_color(t.muted)
                            .truncate()
                            .child(SharedString::from(s))
                    })),
            ),
        )
        .child(
            fr(COL_CATEGORY).child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .h(px(26.0))
                    .px(px(10.0))
                    .rounded_full()
                    .bg(t.surface_2)
                    .text_size(px(12.0))
                    .child(div().size(px(8.0)).flex_none().rounded_full().bg(dot))
                    .child(SharedString::from(row.category_name.clone())),
            ),
        )
        .child(
            fr(COL_PAYMENT)
                .text_color(t.muted)
                .child(SharedString::from(row.payment_name.clone())),
        )
        .child(fr(COL_AUTHOR).child(author))
        .child(
            fixed(COL_VALUE)
                .justify_end()
                .font_weight(fonts::weight(600))
                .text_color(amount_color)
                .child(SharedString::from(row.amount.clone())),
        )
}

fn footer(
    t: &'static Tokens,
    v: &TransactionsView,
    state: &Entity<HubState>,
    focus: &TransactionsFocus,
) -> Div {
    let more = v.has_more().then(|| {
        let state = state.clone();
        Button::new("lanc-mais", "Carregar mais", Variant::Outline, t)
            .focus(&focus.load_more)
            .on_click(move |_, cx: &mut App| dispatch_later(&state, Msg::LoadMore, cx))
    });
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .pt(px(12.0))
        .pb(px(8.0))
        .text_size(px(12.0))
        .text_color(t.muted)
        .child(SharedString::from(v.showing_label()))
        .children(more)
}

// ---- vazios ----

fn empty(
    t: &'static Tokens,
    app: &Model,
    state: &Entity<HubState>,
    focus: &TransactionsFocus,
    kind: EmptyKind,
) -> Div {
    let v = &app.transactions;
    let body = match kind {
        EmptyKind::Hub => EmptyState::new(
            Icon::List,
            "Nenhum lançamento sincronizado",
            "Os lançamentos aparecem aqui depois do primeiro sync de um celular.",
            t,
        ),
        EmptyKind::Filters => EmptyState::new(
            Icon::Filter,
            "Nada com esses filtros",
            filtered_text(v, &app.filters),
            t,
        )
        .action({
            let state = state.clone();
            Button::new("lanc-vazio-limpar", "Limpar filtros", Variant::Outline, t)
                .focus(&focus.empty_action)
                .on_click(move |_, cx: &mut App| dispatch_later(&state, Msg::ClearFilters, cx))
        }),
        EmptyKind::Month => {
            let e = EmptyState::new(
                Icon::Calendar,
                "Nenhum lançamento neste mês",
                format!("Nada foi registrado em {}.", month_in_words(&v.month)),
                t,
            );
            if app.month_idx + 1 < app.months.len() {
                let state = state.clone();
                e.action(
                    Button::new(
                        "lanc-vazio-atual",
                        "Ir para o mês atual",
                        Variant::Outline,
                        t,
                    )
                    .focus(&focus.empty_action)
                    .on_click(move |_, cx: &mut App| {
                        dispatch_later(&state, Msg::CurrentMonth, cx);
                    }),
                )
            } else {
                e
            }
        }
    };
    div()
        .flex()
        .flex_col()
        .flex_1()
        .justify_center()
        .items_center()
        .py(px(32.0))
        .child(body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell as Counter;
    use std::rc::Rc;

    use gpui::{Render, TestAppContext};

    use crate::ui_model::app::tests::app_with_fixtures;
    use crate::ui_model::window::Size;

    #[test]
    fn valor_sem_sinal() {
        assert_eq!(without_sign("+R$ 14.250,00"), "R$ 14.250,00");
        assert_eq!(without_sign("−R$ 1,00"), "R$ 1,00");
        assert_eq!(without_sign("R$ 0,00"), "R$ 0,00");
    }

    #[test]
    fn mes_por_extenso() {
        assert_eq!(month_in_words("2025-05"), "maio de 2025");
    }

    struct Probe {
        state: Entity<HubState>,
        focus: TransactionsFocus,
        dark: bool,
        renders: Rc<Counter<u32>>,
    }

    impl Render for Probe {
        fn render(&mut self, _: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
            self.renders.set(self.renders.get() + 1);
            let app = &self.state.read(cx).app;
            div()
                .w(px(1100.0))
                .h(px(800.0))
                .flex()
                .flex_col()
                .child(render(Tokens::of(self.dark), app, &self.state, &self.focus))
        }
    }

    /// Desenha um quadro inteiro (layout e pintura) com dados, menu aberto e vazios.
    fn mount(mut app: Model, dark: bool) {
        app.window_size = Size::new(1100.0, 900.0);
        let mut cx = TestAppContext::single();
        let state = cx.new(|_| HubState::new(app));
        let renders = Rc::new(Counter::new(0));
        let seen = renders.clone();
        let (_view, window) = cx.add_window_view(|_, cx| Probe {
            state,
            focus: TransactionsFocus::new(cx),
            dark,
            renders: seen,
        });
        window.update(|w, cx| w.draw(cx).clear(cx));
        assert!(renders.get() > 0);
    }

    fn with_data() -> Model {
        let dir = tempfile::tempdir().expect("diretorio temporario");
        let (mut app, _rx, _tx) = app_with_fixtures(dir.path());
        app.snapshot.status = crate::hub::snapshot::Status::Running;
        app.screen = crate::ui_model::app::Screen::Transactions;
        app
    }

    #[test]
    fn monta_com_dados_nos_dois_temas() {
        for dark in [true, false] {
            mount(with_data(), dark);
        }
    }

    #[test]
    fn monta_com_menu_aberto_e_com_filtro() {
        let mut app = with_data();
        let _ = crate::ui_model::app::update(&mut app, Msg::ToggleCategoryMenu);
        mount(app, true);
        let mut app = with_data();
        let key = app
            .transactions
            .categories
            .get(1)
            .and_then(|c| c.key.clone());
        let _ = crate::ui_model::app::update(&mut app, Msg::PickCategory(key));
        assert!(app.filters.is_active());
        mount(app, false);
    }

    #[test]
    fn monta_os_tres_vazios() {
        for dark in [true, false] {
            // Hub sem dados.
            let mut app = with_data();
            app.transactions.list.count = 0;
            app.transactions.is_empty_hub = true;
            assert_eq!(
                empty_kind(&app.transactions, &app.filters),
                Some(EmptyKind::Hub)
            );
            mount(app, dark);
            // Filtro de categoria que nao existe no mes: o modelo reconstroi a lista vazia.
            let mut app = with_data();
            let _ = crate::ui_model::app::update(
                &mut app,
                Msg::PickCategory(Some("inexistente".into())),
            );
            assert_eq!(
                empty_kind(&app.transactions, &app.filters),
                Some(EmptyKind::Filters)
            );
            mount(app, dark);
            // Mes sem lancamento e sem filtro, fora do mes corrente (mostra a acao).
            let mut app = with_data();
            app.transactions.list.count = 0;
            app.month_idx = 0;
            assert_eq!(
                empty_kind(&app.transactions, &app.filters),
                Some(EmptyKind::Month)
            );
            mount(app, dark);
        }
    }

    fn view_com_filtro() -> TransactionsView {
        TransactionsView {
            in_month_label: "em novembro".into(),
            selected_category: Some(CategoryOption {
                key: Some("c1".into()),
                name: "Lazer".into(),
                color: "sky".into(),
                count: 3,
            }),
            authors: vec![crate::dashboard::view::AuthorOption {
                id: "u1".into(),
                name: "Rafael".into(),
                color: "sky".into(),
                avatar_uri: None,
            }],
            ..TransactionsView::default()
        }
    }

    fn so_autor(key: &str) -> Filters {
        Filters {
            authors: [key.to_string()].into_iter().collect(),
            ..Filters::default()
        }
    }

    #[test]
    fn texto_do_vazio_com_filtros() {
        let v = view_com_filtro();
        let sem_categoria = TransactionsView {
            selected_category: None,
            ..v.clone()
        };
        let categoria = Filters {
            category: Some("c1".into()),
            ..Filters::default()
        };
        assert_eq!(
            filtered_text(&v, &categoria),
            "Nenhum lançamento de Lazer em novembro."
        );
        assert_eq!(
            filtered_text(&sem_categoria, &so_autor("u1")),
            "Nenhum lançamento feito por Rafael em novembro."
        );
        let os_dois = Filters {
            category: Some("c1".into()),
            ..so_autor("u1")
        };
        assert_eq!(
            filtered_text(&v, &os_dois),
            "Nenhum lançamento de Lazer feito por Rafael em novembro."
        );
        assert_eq!(
            filtered_text(&sem_categoria, &so_autor(NONE_KEY)),
            "Nenhum lançamento feito por Sem autor em novembro."
        );
        assert_eq!(
            filtered_text(&sem_categoria, &so_autor("sumiu")),
            "Nenhum lançamento feito por autor removido em novembro."
        );
        assert_eq!(
            filtered_text(&sem_categoria, &Filters::default()),
            "Nenhum lançamento com esses filtros em novembro."
        );
    }

    fn linha(report_state: Option<ReportState>, recurrence: Option<&str>) -> ListRow {
        ListRow {
            id: "x".into(),
            occurred_on: "2026-11-01".into(),
            description: "Teste".into(),
            kind: Kind::Expense,
            amount_minor: 100,
            amount: "−R$ 1,00".into(),
            category_name: "Lazer".into(),
            category_color: None,
            category_icon: None,
            author: None,
            payment_name: "Pix".into(),
            payment_icon: "circle-dashed".into(),
            recurrence_label: recurrence.map(Into::into),
            report_state,
        }
    }

    #[test]
    fn subtitulo_da_linha() {
        assert_eq!(
            subtitle(&linha(Some(ReportState::Transfer), Some("Mensal"))).as_deref(),
            Some("Transferência · não soma")
        );
        assert_eq!(
            subtitle(&linha(Some(ReportState::Hidden), None)).as_deref(),
            Some("Fora das somas")
        );
        assert_eq!(
            subtitle(&linha(None, Some("Mensal"))).as_deref(),
            Some("Mensal")
        );
        assert_eq!(subtitle(&linha(None, None)), None);
    }

    #[test]
    fn vazios() {
        let mut app = with_data();
        assert_eq!(empty_kind(&app.transactions, &app.filters), None);
        // Mes: as fixtures tem 12 meses e so alguns com lancamento; um filtro de categoria que
        // nao existe no mes tambem esvazia, entao o vazio de mes e forjado esvaziando a lista.
        let mut vazio = app.transactions.clone();
        vazio.list.count = 0;
        assert_eq!(
            empty_kind(&vazio, &Filters::default()),
            Some(EmptyKind::Month)
        );
        let ativo = Filters {
            category: Some("c".into()),
            ..Filters::default()
        };
        assert_eq!(empty_kind(&vazio, &ativo), Some(EmptyKind::Filters));
        vazio.is_empty_hub = true;
        assert_eq!(empty_kind(&vazio, &ativo), Some(EmptyKind::Hub));
        assert_eq!(
            empty_kind(&vazio, &Filters::default()),
            Some(EmptyKind::Hub)
        );
        // Volta ao corrente (os quadros dos vazios sao desenhados em `monta_os_tres_vazios`).
        let _ = crate::ui_model::app::update(&mut app, Msg::PrevMonth);
        let _ = crate::ui_model::app::update(&mut app, Msg::CurrentMonth);
        assert_eq!(app.month_idx + 1, app.months.len());
    }
}
