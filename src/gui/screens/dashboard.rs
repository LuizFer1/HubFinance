//! Dashboard (Main · "Como estou", "Negócio · PJ", "Reserva", "Histórico", a linha "Para onde
//! foi / O que vem / Recentes / Pessoas", o rodapé e os estados de chegada de `shell::arrival`).
//!
//! A tela so le o `DeskView` pronto: nenhum texto de dinheiro e formatado aqui, senao o numero
//! vazaria por cima do botao "Ocultar valores".

use gpui::{
    AnyElement, App, Div, Entity, FocusHandle, HighlightStyle, Hsla, IntoElement,
    ParentElement as _, Role, SharedString, Styled as _, StyledText, Window, div, prelude::*, px,
    relative,
};

use super::{mark, mark_card};
use crate::dashboard::aggregate::NO_CATEGORY_COLOR;
use crate::dashboard::desk::{
    DeskBusiness, DeskDelta, DeskDue, DeskEmergency, DeskHistory, DeskHowAmI, DeskMonth,
    DeskPeople, DeskPerson, DeskRecent, DeskRecentLine, DeskReserve, DeskRise, DeskTip,
    DeskUpcoming, DeskView, DeskWhere,
};
use crate::dashboard::grafite::{LabeledValue, Tone};
use crate::dashboard::money::BigMoney;
use crate::gui::charts::bars::{BarMonth, BarTip, GroupedBars, MiniBars};
use crate::gui::charts::donut::Donut;
use crate::gui::components::avatar::{Avatar, profile_color};
use crate::gui::components::button::{Button, Variant};
use crate::gui::components::card::{self, Card};
use crate::gui::components::category_tile::CategoryTile;
use crate::gui::components::empty::EmptyState;
use crate::gui::components::focus;
use crate::gui::components::money::Money;
use crate::gui::components::progress::Progress;
use crate::gui::components::sparkle::sparkle;
use crate::gui::components::text_fill;
use crate::gui::components::tooltip::Line;
use crate::gui::fonts;
use crate::gui::icons::{Icon, icon};
use crate::gui::root::{HubState, dispatch_later};
use crate::gui::theme::{Tokens, rgba};
use crate::hub::snapshot::Status;
use crate::ui_model::app::{App as Model, Msg, Screen};
use crate::ui_model::shell::{
    Arrival, OPENING_TEXT, any_active_synced, hub_has_rows, plural, screen_arrival,
};
use crate::ui_model::time;

/// Teto do eixo das barras: o `DeskView` entrega frações (0..=1) e o canvas trabalha em
/// inteiros; mil passos dão resolução de sobra sem tocar em dinheiro de verdade.
const SCALE: i64 = 1000;

/// Colunas da grade pela largura **da janela** (não da área de conteúdo): no design os cortes
/// são `@media (max-width: …)`, ou seja, da janela inteira com a barra lateral.
pub fn columns(window_width: f32) -> u8 {
    if window_width < 760.0 {
        1
    } else if window_width < 1180.0 {
        2
    } else {
        3
    }
}

/// Quantas colunas um card largo ocupa: duas, mas nunca mais que a grade tem (um `span 2` numa
/// grade de uma coluna criaria uma segunda coluna implícita e estouraria a largura).
pub fn span(columns: u8, wanted: u8) -> u16 {
    u16::from(wanted.min(columns))
}

/// Os `FocusHandle`s dos links da tela. Guardados pela view raiz: um handle novo por quadro
/// perderia o foco a cada redesenho (mesmo motivo do `ShellFocus`).
pub struct DashboardFocus {
    pub transactions: FocusHandle,
    pub reserves: FocusHandle,
    pub all: FocusHandle,
    pub people: FocusHandle,
    pub connection: FocusHandle,
}

impl DashboardFocus {
    pub fn new<T: 'static>(cx: &mut gpui::Context<T>) -> DashboardFocus {
        DashboardFocus {
            transactions: cx.focus_handle().tab_stop(true),
            reserves: cx.focus_handle().tab_stop(true),
            all: cx.focus_handle().tab_stop(true),
            people: cx.focus_handle().tab_stop(true),
            connection: cx.focus_handle().tab_stop(true),
        }
    }
}

/// O valor grande do `DeskView` como o `Money` o entende ("−R$ 96,40").
pub(crate) fn big_text(m: &BigMoney) -> String {
    format!("{}{}\u{a0}{}{}", m.sign, m.currency, m.whole, m.cents)
}

fn tone_color(t: &Tokens, tone: Tone) -> Hsla {
    match tone {
        Tone::Neutral => t.muted,
        Tone::Income => t.income,
        Tone::Expense => t.expense,
        Tone::Warning => t.warning,
    }
}

/// Áreas da linha `r3` do design (`grid-template-areas`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Area {
    Where,
    Upcoming,
    Recent,
    People,
}

/// Onde uma área cai na grade (linhas e colunas contadas de 1, como no CSS).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cell {
    pub col: i16,
    pub row: i16,
    pub col_span: u16,
    pub row_span: u16,
}

/// Layout de áreas do design: 3 colunas `'para vem rec' 'para vem pes'` (os dois primeiros com
/// 2 linhas de altura), 2 colunas `"para vem" "rec pes"` e 1 coluna empilhada. Função pura para
/// o corte de largura ser testável sem janela.
///
/// "O que vem" só existe no mês corrente e "Pessoas" só com 2+ autores. No CSS a área ausente
/// deixa a coluna vazia; aqui quem sobra a ocupa: "Para onde foi" (ou "Recentes") ganha duas
/// colunas e "Recentes" as duas linhas, e em uma coluna as linhas são contadas sem lacuna (uma
/// linha explícita vazia ainda paga o `gap`).
pub fn r3_cell(columns: u8, area: Area, upcoming: bool, people: bool) -> Cell {
    let cell = |col, row, col_span, row_span| Cell {
        col,
        row,
        col_span,
        row_span,
    };
    let span_if = |missing: bool| if missing { 2 } else { 1 };
    match (columns, area) {
        (3, Area::Where) => cell(1, 1, span_if(!upcoming), 2),
        (3, Area::Upcoming) => cell(2, 1, 1, 2),
        (3, Area::Recent) => cell(3, 1, 1, span_if(!people)),
        (3, Area::People) => cell(3, 2, 1, 1),
        (2, Area::Where) => cell(1, 1, span_if(!upcoming), 1),
        (2, Area::Upcoming) => cell(2, 1, 1, 1),
        (2, Area::Recent) => cell(1, 2, span_if(!people), 1),
        (2, Area::People) => cell(2, 2, 1, 1),
        (_, Area::Where) => cell(1, 1, 1, 1),
        (_, Area::Upcoming) => cell(1, 2, 1, 1),
        (_, Area::Recent) => cell(1, 2 + i16::from(upcoming), 1, 1),
        (_, Area::People) => cell(1, 3 + i16::from(upcoming), 1, 1),
    }
}

/// Posição explícita com início e fim: `col_span`/`row_span` do gpui trocam o início por
/// `span n` (o `row_start` se perderia e a área cairia onde o auto-posicionamento quisesse).
fn place<T: gpui::Styled>(d: T, columns: u8, area: Area, upcoming: bool, people: bool) -> T {
    let c = r3_cell(columns, area, upcoming, people);
    d.col_start(c.col)
        .col_end(c.col + c.col_span as i16)
        .row_start(c.row)
        .row_end(c.row + c.row_span as i16)
}

/// Rodapé: "Atualizado às 15:29 · 62 lançamentos"; sem sync, "Ainda sem sync · 0 lançamentos".
/// O horário vem do snapshot (`refreshed_at`), nunca do relógio da tela. `ignored` (linhas que
/// chegaram e ficaram fora do contrato de campos) é o único jeito de ver que algo chegou e não
/// entrou na conta: sem ele, um aparelho com versão nova parece "não sincronizou".
pub fn footer_text(updated: Option<&str>, count: &str, synced: bool, ignored: usize) -> String {
    let mut line = match (synced, updated) {
        (true, Some(at)) => format!("Atualizado às {at} · {count}"),
        (true, None) => count.to_string(),
        (false, _) => format!("Ainda sem sync · {count}"),
    };
    if ignored > 0 {
        line.push_str(&format!(
            " · {} (fora do contrato de campos)",
            plural(ignored, "linha ignorada", "linhas ignoradas")
        ));
    }
    line
}

/// "Ainda sem sync" só é verdade quando nenhum aparelho ativo sincronizou e o hub não tem
/// linha nenhuma. `Arrival::Empty` também sai com sync feito (só reservas, conta comercial
/// vazia) e com o núcleo desligando; nesses casos prometer o "primeiro sync" seria mentira.
pub fn never_synced(app: &Model) -> bool {
    !hub_has_rows(app) && !any_active_synced(app)
}

fn footer(t: &'static Tokens, app: &Model, synced: bool) -> AnyElement {
    let updated = app
        .snapshot
        .dashboard
        .refreshed_at
        .map(|at| time::format_time(::time::OffsetDateTime::from(at), app.offset));
    let count = if synced {
        app.desk.footer.count.clone()
    } else {
        "0 lançamentos".to_string()
    };
    let dot = if synced { t.ok } else { t.muted };
    div()
        .flex()
        .justify_center()
        .items_center()
        .gap(px(8.0))
        .pt(px(4.0))
        .text_size(px(12.0))
        .text_color(t.muted)
        .child(div().size(px(6.0)).flex_none().rounded_full().bg(dot))
        .child(SharedString::from(footer_text(
            updated.as_deref(),
            &count,
            synced,
            app.snapshot.dashboard.ignored_total(),
        )))
        .into_any_element()
}

pub fn render(
    t: &'static Tokens,
    app: &Model,
    state: &Entity<HubState>,
    focus: &DashboardFocus,
) -> AnyElement {
    // O mesmo dataset que o desk desenha (a conta pessoal), não o `GrafiteView` da conta
    // escolhida na Análise.
    match screen_arrival(app, app.desk.has_data) {
        Arrival::Data => data(t, app, state, focus),
        Arrival::Opening => opening(t),
        Arrival::FirstUse => first_use(t, app, state, focus),
        Arrival::Waiting(line) => waiting(t, app, &line, state, focus),
        Arrival::Empty => empty(t, app, state, focus),
    }
}

fn data(
    t: &'static Tokens,
    app: &Model,
    state: &Entity<HubState>,
    focus: &DashboardFocus,
) -> AnyElement {
    let cols = columns(app.window_size.w);
    let desk = &app.desk;
    let wide = span(cols, 2);
    let narrow = show_narrow_blocks(cols);
    let mut grid = div()
        .grid()
        .grid_cols(u16::from(cols))
        .gap(px(GRID_GAP))
        .w_full()
        .child(how_am_i(t, &desk.how_am_i, state, &focus.transactions).col_span(wide));
    if let Some(business) = &desk.business {
        let width = business_card_width(app.window_size.w);
        grid = grid.child(business_card(t, business, narrow, width));
    }
    let grid = grid
        .child(reserve_card(
            t,
            &desk.reserve,
            narrow,
            state,
            &focus.reserves,
        ))
        .child(history_card(t, &desk.history).col_span(wide));
    div()
        .flex()
        .flex_col()
        .gap(px(20.0))
        .w_full()
        .child(grid)
        .child(r3(t, app, desk, cols, narrow, state, focus))
        .child(footer(t, app, true))
        .into_any_element()
}

/// Linha r3 do Dashboard ("Para onde foi", "O que vem", "Recentes", "Pessoas").
///
/// Todos os cards da linha esticam até a altura da área (a grade estica por padrão), então as
/// bordas de baixo dos cards lado a lado coincidem (#87). O conteúdo de cada card fica no topo
/// (o `Card` é uma coluna `justify_start`): a sobra vai para o fim do card, nunca entre os
/// blocos (nenhum usa `mt_auto`: nem o link de "Pessoas" nem a pílula "Depois:"). É o que
/// impede de voltar a rosca empurrada para o fim (#59) e a lista seguida de um bloco vazio no
/// meio (#60), que nasceram de `justify_between`/`flex_1`/`mt_auto` entre os blocos. Na coluna
/// da direita só o card de baixo cresce (`flex_1`).
fn r3(
    t: &'static Tokens,
    app: &Model,
    desk: &DeskView,
    cols: u8,
    narrow: bool,
    state: &Entity<HubState>,
    focus: &DashboardFocus,
) -> Div {
    // Linha r3: grade própria, com as áreas do design. Sem "O que vem" (mês fechado) ou sem
    // "Pessoas" (um autor só) a área some e quem sobra ocupa o espaço dela (ver `r3_cell`).
    let (up, pe) = (desk.upcoming.is_some(), desk.people.is_some());
    let mut r3 = div()
        .grid()
        .grid_cols(u16::from(cols))
        .gap(px(20.0))
        .w_full()
        .child(place(
            where_card(t, &desk.where_it_went),
            cols,
            Area::Where,
            up,
            pe,
        ));
    if let Some(upcoming) = &desk.upcoming {
        r3 = r3.child(place(
            upcoming_card(t, upcoming),
            cols,
            Area::Upcoming,
            up,
            pe,
        ));
    }
    let recent = recent_card(t, &desk.recent, state, &focus.all);
    match &desk.people {
        // Em 3 colunas "Recentes" e "Pessoas" dividem a coluna da direita. Em células separadas
        // a linha 1 crescia junto com "O que vem" (que ocupa as duas) e o buraco só mudava de
        // lugar: de dentro de Recentes para entre os dois cards. Empilhados numa coluna só, um
        // segue o outro e a sobra fica no fim de "Pessoas" (`flex_1`), que fecha a coluna junto
        // com os vizinhos (#87).
        Some(people) if cols == 3 => r3.child(place(
            div()
                .flex()
                .flex_col()
                .gap(px(20.0))
                .min_w_0()
                .child(recent)
                .child(people_card(t, app, people, narrow, state, &focus.people).flex_1()),
            cols,
            Area::Recent,
            up,
            false,
        )),
        Some(people) => r3
            .child(place(recent, cols, Area::Recent, up, pe))
            .child(place(
                people_card(t, app, people, narrow, state, &focus.people),
                cols,
                Area::People,
                up,
                pe,
            )),
        None => r3.child(place(recent, cols, Area::Recent, up, pe)),
    }
}

/// "Abrindo": esqueleto de blocos `surface_2` enquanto o núcleo sobe. Dizer "Nenhum dado" nesse
/// intervalo seria um vazio falso (`Arrival::Opening`).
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
        .child(
            div()
                .flex()
                .gap(px(20.0))
                .child(div().flex_1().child(block(180.0)))
                .child(div().flex_1().child(block(180.0))),
        )
        .child(block(120.0))
        .into_any_element()
}

/// Botão "Ir para Conexão": só navega; o hub nunca cria dado.
fn connect_button(t: &'static Tokens, state: &Entity<HubState>, focus: &DashboardFocus) -> Button {
    let state = state.clone();
    Button::new("dash-ir-conexao", "Ir para Conexão", Variant::Primary, t)
        .focus(&focus.connection)
        .on_click(move |_, cx: &mut App| {
            dispatch_later(&state, Msg::SelectScreen(Screen::Connection), cx);
        })
}

/// Passo numerado do primeiro uso: os passos são uma sequência real (parear, confiar no
/// certificado, sincronizar), por isso levam número.
fn step(t: &'static Tokens, n: u8, title: &str, body: &str) -> Div {
    div()
        .flex()
        .items_start()
        .gap(px(14.0))
        .child(
            div()
                .size(px(28.0))
                .flex_none()
                .rounded_full()
                .bg(t.accent_900)
                .text_color(t.accent_200)
                .text_size(px(13.0))
                .font_weight(fonts::weight(600))
                .flex()
                .items_center()
                .justify_center()
                .child(SharedString::from(n.to_string())),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(
                    div()
                        .text_size(px(14.0))
                        .font_weight(fonts::weight(500))
                        .child(SharedString::from(title.to_string())),
                )
                .child(
                    div()
                        .text_size(px(13.0))
                        .text_color(t.muted)
                        .child(SharedString::from(body.to_string())),
                ),
        )
}

const LAN_NOTE: &str = "Os dados viajam só pela rede de casa.";

/// Aviso dos cards de primeiro uso e de espera quando o computador está sem rede local: os
/// passos continuam valendo, mas nenhum celular alcança o hub até o Wi-Fi voltar, e sem o aviso
/// a espera pareceria culpa do celular.
const NO_NETWORK_NOTE: &str =
    "Conecte o computador ao Wi-Fi de casa para o celular encontrar o hub.";

fn no_network_note(t: &Tokens, app: &Model) -> Option<Div> {
    (app.snapshot.status == Status::NoNetwork).then(|| {
        div()
            .text_size(px(13.0))
            .text_color(t.warning)
            .child(NO_NETWORK_NOTE)
    })
}

/// "Comece por aqui": núcleo no ar, hub vazio e nenhum aparelho pareado.
fn first_use(
    t: &'static Tokens,
    app: &Model,
    state: &Entity<HubState>,
    focus: &DashboardFocus,
) -> AnyElement {
    let card = Card::new(t)
        .gap(px(20.0))
        .child(
            div()
                .text_size(px(18.0))
                .font_weight(fonts::weight(500))
                .child("Comece por aqui"),
        )
        .children(no_network_note(t, app))
        .child(step(
            t,
            1,
            "Conecte um celular",
            "Pareie pelo QR code em Conexão.",
        ))
        .child(step(t, 2, "Instale o certificado", "Uma vez por celular."))
        .child(step(
            t,
            3,
            "Faça o primeiro sync",
            "No app: Ajustes > Sincronizar com o hub.",
        ))
        .child(div().flex().child(connect_button(t, state, focus)))
        .child(
            div()
                .text_size(px(12.0))
                .text_color(t.muted)
                .child(LAN_NOTE),
        );
    arrival_column(t, card, app, false)
}

/// Há aparelho pareado mas nada chegou: o passo que falta é o sync.
fn waiting(
    t: &'static Tokens,
    app: &Model,
    line: &str,
    state: &Entity<HubState>,
    focus: &DashboardFocus,
) -> AnyElement {
    let card = Card::new(t)
        .gap(px(20.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(div().size(px(8.0)).rounded_full().bg(t.warning))
                .child(
                    div()
                        .text_size(px(18.0))
                        .font_weight(fonts::weight(500))
                        .child(SharedString::from(line.to_string())),
                ),
        )
        .children(no_network_note(t, app))
        .child(step(
            t,
            3,
            "Faça o primeiro sync",
            "No app: Ajustes > Sincronizar com o hub.",
        ))
        .child(div().flex().child(connect_button(t, state, focus)))
        .child(
            div()
                .text_size(px(12.0))
                .text_color(t.muted)
                .child(LAN_NOTE),
        );
    arrival_column(t, card, app, false)
}

/// "Nenhum dado por aqui ainda" (Estados): o card É o estado vazio, com 48/24 de padding e a
/// variante grande do `EmptyState` (círculo de 64 px, glifo de sync de 28, título 20/600).
///
/// O texto "Aguardando o primeiro sync" só vale enquanto `never_synced`; depois de um sync (só
/// reservas, conta pessoal vazia) o estado diz só o que falta, sem prometer sync.
fn empty(
    t: &'static Tokens,
    app: &Model,
    state: &Entity<HubState>,
    focus: &DashboardFocus,
) -> AnyElement {
    let never = never_synced(app);
    let text = empty_text(never);
    let card = Card::new(t).px(px(24.0)).py(px(48.0)).child(
        EmptyState::new(Icon::SyncW18, "Nenhum dado por aqui ainda", text, t)
            .large()
            .action(connect_button(t, state, focus)),
    );
    arrival_column(t, card, app, !never)
}

/// Texto do estado vazio: só promete sync enquanto nunca houve um.
fn empty_text(never: bool) -> &'static str {
    if never {
        "Aguardando o primeiro sync. Pareie um celular na tela Conexão e toque em “Sincronizar com o hub” no app."
    } else {
        "Ainda não há lançamentos na conta pessoal. Os que o app enviar aparecem aqui."
    }
}

/// Os estados sem dado: o card e, embaixo, o rodapé ("Ainda sem sync · 0 lançamentos" quando
/// `synced` é falso).
fn arrival_column(t: &'static Tokens, card: Card, app: &Model, synced: bool) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(px(20.0))
        .w_full()
        .child(card)
        .child(footer(t, app, synced))
        .into_any_element()
}

/// Cor do token do design (categoria ou perfil) no tema atual.
fn token(t: &Tokens, token: &str) -> Hsla {
    profile_color(token, t)
}

fn empty_line(t: &Tokens, text: &str) -> Div {
    div()
        .py(px(12.0))
        .text_size(px(13.0))
        .text_color(t.muted)
        .child(SharedString::from(text.to_string()))
}

fn where_card(t: &'static Tokens, w: &DeskWhere) -> Card {
    // Sem `justify_between`: com o card mais alto que o conteúdo ele espalhava os blocos e
    // descolava a rosca do título (#59).
    let mut card = mark_card(Card::new(t), "onde-card")
        .gap(px(18.0))
        .min_w_0()
        .child(mark(
            card_header(t, Icon::Pie, &w.title, None),
            "onde-cabecalho",
        ));
    if let Some(empty) = &w.empty {
        return card.child(empty_line(t, empty));
    }
    let values: Vec<i64> = w
        .slices
        .iter()
        .map(|s| (f64::from(s.share) * 10_000.0).round() as i64)
        .collect();
    let colors: Vec<Hsla> = w.slices.iter().map(|s| token(t, &s.color)).collect();
    // Âncora explícita: um absoluto sem inset fica na posição estática (depois da `Donut`, que
    // está no fluxo) e o total aparecia ~190 px abaixo, sobre a legenda (#75).
    let center = mark(div().absolute().top_0().left_0().size_full(), "onde-centro")
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(4.0))
        .children(w.total.as_ref().map(|total| {
            mark(
                div().child(Money::new("onde-total", big_text(total), 20.0, t)),
                "onde-total",
            )
        }))
        .child(
            div()
                .text_size(px(12.0))
                .text_color(t.muted)
                .child(SharedString::from(w.total_caption.clone())),
        );
    card = card.child(
        div().flex().justify_center().child(
            mark(div().relative().size(px(200.0)), "onde-rosca")
                .child(
                    Donut::new(
                        "onde-rosca",
                        SharedString::from(w.chart_label.clone()),
                        values,
                        colors,
                        200.0,
                        t.divider,
                    )
                    .thickness(25.0),
                )
                .child(center),
        ),
    );
    if let Some(rise) = &w.rise {
        card = card.child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .px(px(12.0))
                .py(px(10.0))
                .rounded(px(14.0))
                .bg(t.surface_2)
                .text_size(px(13.0))
                // O icone nao encolhe e a frase divide a linha (`text_fill`): sem o `min_w_0` a
                // frase sem quebra definia o minimo do item e estourava a pilula e o card em
                // 1180 e 1280 px (#80).
                .child(
                    div()
                        .flex_none()
                        .child(icon(Icon::ArrowUpRightW22, px(14.0), t.warning)),
                )
                .child(mark(text_fill(), "onde-alta").child(rise_sentence(t, rise))),
        );
    }
    let legend = w.slices.iter().enumerate().map(|(i, s)| {
        let name = format!("{} · {}", s.name, s.percent);
        mark(div().min_w_0(), legend_mark(i))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .text_size(px(13.0))
                    .text_color(t.muted)
                    .child(
                        div()
                            .size(px(8.0))
                            .flex_none()
                            .rounded_full()
                            .bg(token(t, &s.color)),
                    )
                    .child(text_fill().child(SharedString::from(name))),
            )
            .child(div().ml(px(16.0)).mt(px(4.0)).child(Money::new(
                SharedString::from(format!("onde-{i}")),
                s.amount.clone(),
                15.0,
                t,
            )))
    });
    card.child(
        div()
            .grid()
            .grid_cols(2)
            .gap_x(px(16.0))
            .gap_y(px(14.0))
            .children(legend),
    )
}

/// Nome de sonda do item `i` da legenda da rosca (só o teste de medida le).
fn legend_mark(i: usize) -> &'static str {
    match i {
        0 => "onde-leg-0",
        1 => "onde-leg-1",
        2 => "onde-leg-2",
        _ => "onde-leg-n",
    }
}

/// Nome de sonda da porcentagem da pessoa `i` (só o teste de medida le).
fn person_percent_mark(i: usize) -> &'static str {
    match i {
        0 => "pes-pct-0",
        1 => "pes-pct-1",
        _ => "pes-pct-n",
    }
}

/// "Mercado subiu 8,4% em relação a outubro" com o percentual em `warning` e negrito (o
/// `<strong>` do design). Se o percentual não estiver na frase, ela sai sem destaque.
fn rise_sentence(t: &Tokens, rise: &DeskRise) -> StyledText {
    let text = SharedString::from(rise.sentence.clone());
    let mut marks = Vec::new();
    if !rise.percent.is_empty()
        && let Some(start) = rise.sentence.find(&rise.percent)
    {
        marks.push((
            start..start + rise.percent.len(),
            HighlightStyle {
                color: Some(t.warning),
                font_weight: Some(fonts::weight(700)),
                ..HighlightStyle::default()
            },
        ));
    }
    StyledText::new(text).with_highlights(marks)
}

/// Linha de "O que vem" (Main): padding 10/0 com `border-top divider`, tile 44x44. Só o tile da
/// primeira linha (a mais próxima) é dourado; a fatura do cartão é `surface_2` como as outras.
fn due_row(t: &'static Tokens, i: usize, d: &DeskDue) -> Div {
    let next = i == 0;
    let (tile_bg, tile_fg, month_fg) = if next {
        (t.accent_900, t.accent_200, t.accent_200)
    } else {
        (t.surface_2, t.text, t.muted)
    };
    let mut detail = div()
        .flex()
        .items_center()
        .gap(px(5.0))
        .mt(px(2.0))
        .text_size(px(12.0))
        .text_color(t.muted)
        .flex_wrap()
        .overflow_hidden();
    // Só a forma de pagamento encolhe (com reticências); a recorrência vai inteira, porque
    // "parcela 2 de 10" cortado em "parcela 2 de 1" seria um número errado: quando nem ela cabe
    // ao lado, o bloco desce inteiro para a linha de baixo (`flex_wrap`). O `overflow_hidden`
    // da linha é só rede de segurança.
    if !d.detail.is_empty() {
        let text = match d.recurrence {
            Some(_) => format!("{} ·", d.detail),
            None => d.detail.clone(),
        };
        detail = detail.child(mark(
            div()
                .min_w_0()
                .flex_shrink_1()
                .truncate()
                .child(SharedString::from(text)),
            "vem-forma",
        ));
    }
    if let Some(r) = &d.recurrence {
        // Parcela fica sem o ícone de repetição, como no app.
        let mut rec = div().min_w_0().flex().items_center().gap(px(5.0));
        if !d.installment {
            rec = rec.child(icon(Icon::Repeat, px(12.0), t.muted));
        }
        detail = detail.child(mark(
            rec.child(div().min_w_0().child(SharedString::from(r.clone()))),
            "vem-recorrencia",
        ));
    }
    div()
        .flex()
        .items_center()
        .gap(px(12.0))
        .py(px(10.0))
        .border_t_1()
        .border_color(t.divider)
        .child(
            div()
                .size(px(44.0))
                .flex_none()
                .rounded(px(12.0))
                .bg(tile_bg)
                .text_color(tile_fg)
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .text_size(px(15.0))
                        .font_weight(fonts::weight(700))
                        .line_height(relative(1.0))
                        .child(SharedString::from(d.day.clone())),
                )
                .child(
                    div()
                        .mt(px(2.0))
                        .text_size(px(12.0))
                        .font_weight(fonts::weight(600))
                        .text_color(month_fg)
                        .child(SharedString::from(d.month.clone())),
                ),
        )
        .child(
            mark(div().flex_1().min_w_0(), "vem-coluna")
                .child(
                    div()
                        .font_weight(fonts::weight(500))
                        .child(SharedString::from(d.title.clone())),
                )
                .child(mark(detail, "vem-detalhe")),
        )
        .child(
            div()
                .flex_none()
                .flex()
                .flex_col()
                .items_end()
                .child(Money::new(
                    SharedString::from(format!("vem-{i}")),
                    d.amount.clone(),
                    14.0,
                    t,
                ))
                .child(
                    div()
                        .mt(px(2.0))
                        .text_size(px(12.0))
                        .text_color(t.muted)
                        .child(SharedString::from(d.in_days.clone())),
                ),
        )
}

fn upcoming_card(t: &'static Tokens, u: &DeskUpcoming) -> Card {
    let mut card = mark_card(Card::new(t), "vem-card")
        .gap(px(16.0))
        .min_w_0()
        .child(card_header(
            t,
            Icon::Calendar,
            &u.title,
            Some(
                div()
                    .text_size(px(13.0))
                    .text_color(t.muted)
                    .child(SharedString::from(u.window.clone()))
                    .into_any_element(),
            ),
        ));
    if let Some(empty) = &u.empty {
        return card.child(empty_line(t, empty));
    }
    if let Some(total) = &u.total {
        card = card.child(
            div()
                .flex()
                .flex_wrap()
                .items_baseline()
                .gap(px(8.0))
                .child(Money::new("vem-total", big_text(total), 20.0, t))
                .child(
                    div()
                        .text_size(px(13.0))
                        .text_color(t.muted)
                        .child(SharedString::from(u.caption.clone())),
                ),
        );
    }
    card = card.child(
        mark(div().flex().flex_col(), "vem-lista")
            .children(u.items.iter().enumerate().map(|(i, d)| due_row(t, i, d))),
    );
    if let Some(later) = &u.later {
        // Pílula `surface_2` (não uma borda de topo): "Depois:" e a data em muted, o título e o
        // valor em `text` 600.
        // Sem `mt_auto`: a pílula fica colada na lista (só o gap do card a separa da última
        // conta); se o card esticar, a sobra vai para baixo dela (#87).
        card = card.child(
            mark(div(), "vem-pilula")
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .px(px(14.0))
                .py(px(12.0))
                .rounded(px(14.0))
                .bg(t.surface_2)
                .text_size(px(12.0))
                .text_color(t.muted)
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .child("Depois: ")
                        .child(
                            div()
                                .text_color(t.text)
                                .font_weight(fonts::weight(600))
                                .child(SharedString::from(later.title.clone())),
                        )
                        .child(SharedString::from(format!(" · {}", later.date))),
                )
                .child(
                    Money::new("vem-depois", later.amount.clone(), 12.0, t)
                        .weight(600)
                        .color(t.text),
                ),
        );
    }
    card
}

fn recent_row(t: &'static Tokens, i: usize, l: &DeskRecentLine) -> Div {
    let amount_color = if l.excluded {
        t.muted
    } else if l.income {
        t.income
    } else {
        t.text
    };
    div()
        .flex()
        .items_center()
        .gap(px(12.0))
        .py(px(9.0))
        .child(CategoryTile::new(l.icon.clone(), l.color.clone(), t).size(36.0))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            div()
                                .min_w_0()
                                .text_size(px(14.0))
                                .font_weight(fonts::weight(500))
                                .child(SharedString::from(l.description.clone())),
                        )
                        .children(l.tag.as_ref().map(|tag| {
                            div()
                                .px(px(8.0))
                                .h(px(18.0))
                                .flex()
                                .items_center()
                                .rounded_full()
                                .bg(t.surface_2)
                                .text_size(px(11.0))
                                .text_color(t.muted)
                                .child(SharedString::from(tag.clone()))
                        })),
                )
                .child(
                    div()
                        .mt(px(2.0))
                        .text_size(px(12.0))
                        .text_color(t.muted)
                        .child(SharedString::from(l.meta.clone())),
                ),
        )
        .child(
            Money::new(
                SharedString::from(format!("rec-{i}")),
                l.amount.clone(),
                14.0,
                t,
            )
            .color(amount_color),
        )
}

fn recent_card(
    t: &'static Tokens,
    r: &DeskRecent,
    state: &Entity<HubState>,
    handle: &FocusHandle,
) -> Card {
    let card = mark_card(Card::new(t), "recentes-card")
        .gap(px(10.0))
        .min_w_0()
        .child(card_header(
            t,
            Icon::Receipt,
            &r.title,
            Some(link(
                t,
                "recentes-link",
                &r.link,
                Screen::Transactions,
                state,
                handle,
            )),
        ));
    if let Some(empty) = &r.empty {
        return card.child(empty_line(t, empty));
    }
    card.child(
        mark(div().flex().flex_col(), "recentes-lista")
            .children(r.lines.iter().enumerate().map(|(i, l)| recent_row(t, i, l))),
    )
}

/// Cor da pessoa: o token do perfil; "Sem autor"/"Perfil removido" ficam no neutro.
fn person_token(color: &Option<String>) -> &str {
    color.as_deref().unwrap_or(NO_CATEGORY_COLOR)
}

fn person_row(t: &'static Tokens, app: &Model, i: usize, p: &DeskPerson) -> Div {
    let detail = match &p.top {
        Some(top) => format!("{} · {}", p.count, top.text),
        None => p.count.clone(),
    };
    div()
        .flex()
        .items_center()
        .gap(px(12.0))
        .child(
            Avatar::new(p.name.clone(), person_token(&p.color).to_string(), t)
                .photo_bytes(
                    p.user_id
                        .as_deref()
                        .and_then(|id| app.user_photo(id))
                        .map(|a| &a.bytes),
                )
                .size(36.0),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            div()
                                .min_w_0()
                                .font_weight(fonts::weight(500))
                                .child(SharedString::from(p.name.clone())),
                        )
                        .child(div().flex_none().child(Money::new(
                            SharedString::from(format!("pes-{i}")),
                            p.amount.clone(),
                            14.0,
                            t,
                        ))),
                )
                .child(
                    // O design pinta todas as barras em `muted`: a cor do perfil fica no avatar.
                    div()
                        .mt(px(8.0))
                        .child(Progress::new(f64::from(p.fill), 1.0, t).fill(t.muted)),
                )
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .gap(px(8.0))
                        .mt(px(6.0))
                        .text_size(px(12.0))
                        .text_color(t.muted)
                        // O detalhe quebra; a porcentagem é curta e fica inteira ("78,9%" passava
                        // da borda do card, #80).
                        .child(text_fill().child(SharedString::from(detail)))
                        .child(mark(
                            div()
                                .flex_none()
                                .child(SharedString::from(p.percent.clone())),
                            person_percent_mark(i),
                        )),
                ),
        )
}

/// `narrow`: a barra dividida e a legenda são o bloco `.nar` do design, que só existe abaixo de
/// 3 colunas (`show_narrow_blocks`); com 3 colunas o card já tem altura de sobra.
fn people_card(
    t: &'static Tokens,
    app: &Model,
    p: &DeskPeople,
    narrow: bool,
    state: &Entity<HubState>,
    handle: &FocusHandle,
) -> Card {
    // Cores neutras (text a 0,75 e muted a 0,6), alternadas: a divisão não repete as cores do
    // perfil, que já aparecem no avatar de cada linha.
    // O ContentMask do gpui é só retângulo: `overflow_hidden` não arredonda os filhos, então as
    // pontas da pílula vêm da primeira e da última fatia. A última é `flex_1` para absorver o
    // `gap` e a soma não passar de 100%.
    let last = p.split.len().saturating_sub(1);
    let split = p.split.iter().enumerate().map(|(i, s)| {
        let mut bar = div().h_full();
        bar = if i == last {
            bar.flex_1()
        } else {
            bar.w(relative(s.fraction))
        };
        if i == 0 {
            bar = bar.rounded_l_full();
        }
        if i == last {
            bar = bar.rounded_r_full();
        }
        if i % 2 == 0 {
            bar.bg(t.text.opacity(0.75))
        } else {
            bar.bg(t.muted.opacity(0.6))
        }
    });
    let legend = p.split.iter().map(|s| SharedString::from(s.name.clone()));
    let mut card = mark_card(Card::new(t), "pessoas-card")
        .gap(px(16.0))
        .min_w_0()
        .child(card_header(
            t,
            Icon::People,
            &p.title,
            Some(
                div()
                    .text_size(px(13.0))
                    .text_color(t.muted)
                    .child(SharedString::from(p.subtitle.clone()))
                    .into_any_element(),
            ),
        ))
        .child(
            mark(div().flex().flex_col(), "pessoas-linhas")
                .gap(px(18.0))
                .children(
                    p.rows
                        .iter()
                        .enumerate()
                        .map(|(i, r)| person_row(t, app, i, r)),
                ),
        );
    if narrow {
        card = card.child(
            div()
                .child(
                    div()
                        .id("pessoas-divisao")
                        .role(Role::Image)
                        .aria_label(SharedString::from(p.split_label.clone()))
                        .flex()
                        .h(px(10.0))
                        .w_full()
                        .rounded_full()
                        .overflow_hidden()
                        .gap(px(2.0))
                        .children(split),
                )
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .mt(px(6.0))
                        .text_size(px(12.0))
                        .text_color(t.muted)
                        .children(legend),
                ),
        );
    }
    // Wrapper flex em linha: o link (`flex_none`) ocupa só o texto, não a largura do card. Sem
    // `mt_auto`: o link vem logo depois das linhas e a sobra do card fica abaixo dele; com ele
    // o espaço que o `flex_1` dá ao card ia para o meio, entre as pessoas e o link (#60, #87).
    card.child(mark(div().flex(), "pessoas-link").child(link(
        t,
        "pessoas-link",
        &p.link,
        Screen::Transactions,
        state,
        handle,
    )))
}

/// Cabeçalho do card: bolinha com ícone, título 15/600 e, à direita, o que vier.
pub(crate) fn card_header(t: &Tokens, glyph: Icon, title: &str, right: Option<AnyElement>) -> Div {
    // `flex_wrap`: num card estreito (3 colunas a 1180 px: ~233 px úteis) o selo da direita não
    // cabe ao lado de "Reserva" e o título virava "Rese…" (#80). Quando os dois não cabem juntos
    // o selo desce para a linha de baixo, à direita (`ml_auto`); o título só perde letras
    // (reticências) se nem sozinho cabe na linha (`max_w_full` + `min_w_0` + `truncate`).
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_x(px(12.0))
        .gap_y(px(4.0))
        .min_h(px(32.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.0))
                .min_w_0()
                .max_w_full()
                .child(
                    div()
                        .size(px(32.0))
                        .flex_none()
                        .rounded_full()
                        .bg(t.surface_2)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon(glyph, px(16.0), t.text)),
                )
                .child(mark(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(px(15.0))
                        .font_weight(fonts::weight(600))
                        .child(SharedString::from(title.to_string())),
                    "cab-titulo",
                )),
        )
        // O selo não encolhe e o título cede com reticências: sem isso, num card estreito o
        // texto do título vazava por baixo do selo ("Reserva de emergê[Ainda não coberta]", #63).
        .children(right.map(|r| mark(div().flex_none().ml_auto(), "cab-direita").child(r)))
}

/// Link "Ver …" do card: texto `accent` 13/600 com seta, 32 px de altura de alvo.
fn link(
    t: &'static Tokens,
    id: &'static str,
    label: &str,
    screen: Screen,
    state: &Entity<HubState>,
    handle: &FocusHandle,
) -> AnyElement {
    let state = state.clone();
    div()
        .id(id)
        .role(Role::Link)
        .aria_label(SharedString::from(label.to_string()))
        .track_focus(handle)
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
        .on_click(move |_, _: &mut Window, cx: &mut App| {
            dispatch_later(&state, Msg::SelectScreen(screen), cx);
        })
        .child(SharedString::from(label.to_string()))
        .child(icon(Icon::ChevronRight, px(14.0), t.accent))
        .into_any_element()
}

/// Cores da pílula (texto, fundo). Despesa usa `expense_fg` e um fundo mais claro no tema claro,
/// para o texto de 12 px passar de 4,5:1 (#83); os outros tons seguem a regra de sempre, texto
/// na cor do tom sobre ela mesma a 16 %.
fn pill_colors(t: &Tokens, tone: Tone) -> (Hsla, Hsla) {
    match tone {
        Tone::Expense => (t.expense_fg, t.expense_pill_bg()),
        _ => {
            let color = tone_color(t, tone);
            (color, color.opacity(0.16))
        }
    }
}

/// Cor do valor abaixo de cada mês do Histórico: texto pequeno, então o de despesa usa
/// `expense_fg` (#83).
fn surplus_color(t: &Tokens, negative: bool) -> Hsla {
    if negative { t.expense_fg } else { t.muted }
}

/// Pílula de 26 px: texto na cor do tom (`pill_colors`) sobre fundo translúcido.
fn tone_pill(t: &Tokens, tone: Tone, text: String, lead: Option<Icon>) -> Div {
    let (color, bg) = pill_colors(t, tone);
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(6.0))
        .h(px(26.0))
        .px(px(10.0))
        .rounded_full()
        .bg(bg)
        .text_color(color)
        .text_size(px(12.0))
        .font_weight(fonts::weight(600))
        .children(lead.map(|i| icon(i, px(12.0), color)))
        .child(SharedString::from(text))
}

fn delta_text(d: &DeskDelta) -> String {
    format!("{} {}", d.value, d.suffix)
}

/// Quadro com rótulo e valor (Receitas / Despesas / Gasto médio / Faturado).
fn tile(
    t: &'static Tokens,
    id: &'static str,
    item: &LabeledValue,
    dot: Option<Hsla>,
    (bg, label_color): (Hsla, Hsla),
    value_color: Option<Hsla>,
    // `compact`: tile do bloco Negocio. `today`: chip "hoje" ao lado do rotulo. `size`: tamanho
    // do valor, de `value_size` (o par Faturado/Despesas PJ escolhe junto).
    (compact, today, size): (bool, bool, f32),
) -> Div {
    // Faturado / Despesas PJ no design: padding 12/14 e valor a 6 px do rotulo.
    let (px_, py_, mt_) = if compact {
        (TILE_PAD_COMPACT, 12.0, 6.0)
    } else {
        (16.0, 14.0, 8.0)
    };
    let mut value = Money::new(id, item.value.clone(), size, t);
    if compact {
        value = value.small_currency();
    }
    if let Some(c) = value_color {
        value = value.color(c);
    }
    div()
        .min_w_0()
        .bg(bg)
        .rounded(px(16.0))
        .px(px(px_))
        .py(px(py_))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .text_size(px(13.0))
                .text_color(label_color)
                .children(dot.map(|c| div().size(px(8.0)).rounded_full().bg(c)))
                .child(mark(
                    div().child(SharedString::from(item.label.clone())),
                    label_mark(id),
                ))
                .when(today, |d| d.child(today_chip(id))),
        )
        .child(
            div()
                .mt(px(mt_))
                .flex()
                .child(mark(div().flex_none().child(value), id)),
        )
}

/// Valor das tiles que nao encolhem (Como estou) e das compactas ate 7 digitos.
const TILE_VALUE_SIZE: f32 = 20.0;

/// Tamanho do valor de uma tile. As compactas (bloco Negocio) encolhem com 8 e 9+ digitos,
/// como o `tileSize` da aba Negocio do app (17 e 14 px): no card de 281 px (janela de 1180) um
/// "−R$ 123.456.789,01" a 20 px ocupa ~200 dos 205 px uteis da tile, sem folga para a fonte
/// real. Mascara nao tem digito e fica em 20.
///
/// Recebe os valores que dividem a linha e usa o **maior** numero de digitos, como o `biggest`
/// do app: Faturado e Despesas PJ lado a lado em tamanhos diferentes pareciam erro.
fn value_size(values: &[&str], compact: bool) -> f32 {
    let digits = values
        .iter()
        .map(|v| v.chars().filter(char::is_ascii_digit).count())
        .max()
        .unwrap_or(0);
    match (compact, digits) {
        (true, 9..) => 14.0,
        (true, 8) => 17.0,
        _ => TILE_VALUE_SIZE,
    }
}

/// O chip "hoje" do app (`TodayChip`, pilula branca a 34%, 11 px): o valor e o saldo de hoje,
/// nao o do mes escolhido no seletor, que manda no resto do card.
fn today_chip(id: &'static str) -> Div {
    mark(
        div()
            .flex_none()
            .px(px(8.0))
            .py(px(2.0))
            .rounded_full()
            .bg(rgba(255, 255, 255, 0.34))
            .text_size(px(11.0))
            .font_weight(fonts::weight(500))
            .child("hoje"),
        match id {
            "neg-livre" => "neg-livre-hoje",
            _ => "tile-hoje",
        },
    )
}

/// Nome de sonda do rotulo de uma tile (so o teste de medida le).
fn label_mark(id: &'static str) -> &'static str {
    match id {
        "neg-livre" => "neg-livre-rotulo",
        "neg-faturado" => "neg-faturado-rotulo",
        "neg-despesas" => "neg-despesas-rotulo",
        _ => "tile-rotulo",
    }
}

fn how_am_i(
    t: &'static Tokens,
    v: &DeskHowAmI,
    state: &Entity<HubState>,
    handle: &FocusHandle,
) -> Card {
    let balance_color = if v.balance_negative {
        t.expense
    } else {
        t.text
    };
    let mut headline = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(14.0))
        .mt(px(10.0))
        .child(Money::new("como-saldo", big_text(&v.balance), 48.0, t).color(balance_color));
    if let Some(d) = &v.delta {
        headline = headline.child(tone_pill(t, d.tone, delta_text(d), None));
    } else if let Some(first) = &v.first_month {
        headline = headline.child(
            div()
                .text_size(px(12.0))
                .text_color(t.muted)
                .child(SharedString::from(first.clone())),
        );
    }
    // Cabecalho e saldo andam juntos: e a sobra de altura (o card PJ do lado e mais alto) que se
    // reparte entre os tres blocos (saldo, uso, tiles) com `justify_between`. Antes ela ia toda
    // para um vazio de ~100 px entre a barra de uso e as tiles (`mt_auto`), e o vazio sumia com
    // os valores ocultos (as tiles do PJ passam a 2 colunas).
    let mut card = mark_card(Card::new(t), "como-card")
        .gap(px(22.0))
        .min_w_0()
        .justify_between()
        .child(
            mark(div(), "como-topo")
                .flex()
                .flex_col()
                .gap(px(22.0))
                .child(card_header(
                    t,
                    Icon::Pulse,
                    &v.title,
                    Some(link(
                        t,
                        "como-link",
                        &v.link,
                        Screen::Transactions,
                        state,
                        handle,
                    )),
                ))
                .child(
                    div()
                        .child(
                            div()
                                .text_size(px(13.0))
                                .text_color(t.muted)
                                .child(SharedString::from(v.balance_label.clone())),
                        )
                        .child(headline),
                ),
        );
    if let Some(u) = &v.usage {
        let fill = if u.over { t.danger } else { t.expense };
        card = card.child(
            mark(div(), "como-uso")
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .gap(px(12.0))
                        .text_size(px(13.0))
                        .text_color(t.muted)
                        .child(text_fill().child(SharedString::from(u.text.clone())))
                        .child(
                            div()
                                .flex_none()
                                .text_color(t.text)
                                .font_weight(fonts::weight(600))
                                .child(SharedString::from(u.percent.clone())),
                        ),
                )
                .child(
                    Progress::new(f64::from(u.fill), 1.0, t)
                        .fill(fill)
                        .height(8.0),
                ),
        );
    }
    card.child(
        mark(div(), "como-tiles")
            .grid()
            .grid_cols(3)
            .gap(px(12.0))
            .child(tile(
                t,
                "como-receitas",
                &v.income,
                Some(t.income),
                (t.surface_2, t.muted),
                None,
                (false, false, TILE_VALUE_SIZE),
            ))
            .child(tile(
                t,
                "como-despesas",
                &v.expense,
                Some(t.expense),
                (t.surface_2, t.muted),
                None,
                (false, false, TILE_VALUE_SIZE),
            ))
            .child(tile(
                t,
                "como-media",
                &v.daily_average,
                None,
                (t.surface_2, t.muted),
                None,
                (false, false, TILE_VALUE_SIZE),
            )),
    )
}

/// Os blocos `.nar` do design (Resultado PJ em barras e fluxo do mes na Reserva) so aparecem
/// quando a grade encolhe: com 3 colunas o card ja e alto o bastante e o design os esconde.
fn show_narrow_blocks(columns: u8) -> bool {
    columns != 3
}

/// Gap da grade de cards do painel.
const GRID_GAP: f32 = 20.0;
/// Padding horizontal das tiles compactas (Faturado / Despesas PJ / Sobra (tem − deve)).
const TILE_PAD_COMPACT: f32 = 14.0;
/// Gap entre Faturado e Despesas PJ (lado a lado ou empilhadas).
const PAIR_GAP: f32 = 10.0;
/// Teto da largura de um caractere do valor, em em. Cobre a Inter (digito tabular 0,647,
/// pontuacao 0,269) e o `NoopTextSystem` dos testes (0,6): com folga a menos o valor vazaria
/// da tile na fonte real, que e o bug da issue #56. A folga sobre o digito e quase zero (0,65
/// contra 0,647): a margem real vem da pontuacao e do "R$", mais estreitos que o teto. Se a
/// fonte mudar (ou for regerada por `scripts/freeze-inter.sh`), meca de novo o avanco do digito
/// tabular antes de manter este valor.
const CHAR_EM: f32 = 0.65;

/// Largura do card do bloco Negocio numa janela: conteudo = janela - barra lateral (232, ou o
/// trilho de 76 abaixo de 1024) - padding do conteudo dos dois lados, dividido pelas colunas
/// da grade. O card ocupa uma coluna.
fn business_card_width(window: f32) -> f32 {
    use crate::gui::shell::sidebar::{RAIL_WIDTH, WIDTH};
    let side = if crate::ui_model::shell::is_rail(window) {
        RAIL_WIDTH
    } else {
        WIDTH
    };
    let cols = f32::from(columns(window));
    let content = window - side - 2.0 * crate::gui::root::CONTENT_PAD_X;
    (content - GRID_GAP * (cols - 1.0)) / cols
}

/// Largura estimada, em px, de um valor desenhado pelo `Money` compacto (com
/// `small_currency`): sinal no tamanho cheio, "R$" a 0,6em seguido de margem de 0,3em, e o
/// corpo. Cada caractere conta `CHAR_EM`, o teto que cobre a Inter e o Noop.
fn money_width(text: &str, size: f32) -> f32 {
    let parts = crate::gui::components::money::split(text);
    let sign = parts.sign.chars().count() as f32 * CHAR_EM;
    let currency = if parts.currency {
        2.0 * CHAR_EM * 0.6 + 0.3
    } else {
        0.0
    };
    let body = parts.body.chars().count() as f32 * CHAR_EM;
    (sign + currency + body) * size
}

/// Faturado e Despesas PJ cabem lado a lado num card de `card_width`? Cada tile precisa do
/// maior valor (`money_width`) mais o padding dos dois lados; o card tira o proprio padding e o
/// gap do par. Decidir pela largura, e nao so pelas colunas, cobre tambem a janela de 1024
/// (card ~354), onde "R$ 12.345,67" ja vazava da meia largura (issue #56); a 3 colunas (card
/// ~281) nem "R$ 800,00" cabia.
fn pair_side_by_side(values: &[&str], size: f32, card_width: f32) -> bool {
    let widest = values
        .iter()
        .map(|v| money_width(v, size))
        .fold(0.0_f32, f32::max);
    let tile = widest + 2.0 * TILE_PAD_COMPACT;
    2.0 * tile + PAIR_GAP <= card_width - 2.0 * card::PADDING
}

fn business_card(
    t: &'static Tokens,
    b: &DeskBusiness,
    narrow: bool,
    card_width: f32,
) -> AnyElement {
    let ink = t.on_highlight;
    let muted = t.on_highlight_muted;
    let glass = rgba(255, 255, 255, 0.32);
    // Resultado PJ sempre em `on_highlight`: `danger` sobre o amarelo tem contraste de ~1,4:1
    // (ilegivel justo no numero heroi); o sinal "−" ja diz que e prejuizo.
    let result_color = t.on_highlight;
    let mut headline = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(10.0))
        .mt(px(10.0))
        .child(Money::new("neg-resultado", b.result.value.clone(), 30.0, t).color(result_color));
    if let Some(d) = &b.delta {
        headline = headline.child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .h(px(26.0))
                .px(px(10.0))
                .rounded_full()
                .bg(rgba(255, 255, 255, 0.45))
                .text_size(px(12.0))
                .font_weight(fonts::weight(600))
                .child(SharedString::from(delta_text(d))),
        );
    }
    let pill = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(8.0))
        .h(px(32.0))
        .pl(px(12.0))
        .pr(px(6.0))
        .rounded_full()
        .bg(ink)
        .text_color(t.highlight)
        .text_size(px(12.0))
        .font_weight(fonts::weight(700))
        .child(SharedString::from(b.title.clone()))
        .child(
            div()
                .size(px(22.0))
                .rounded_full()
                .bg(t.highlight)
                .flex()
                .items_center()
                .justify_center()
                .child(icon(Icon::Briefcase, px(12.0), ink)),
        );
    let months: Vec<Option<i64>> = b
        .bars
        .iter()
        .map(|bar| bar.existed.then(|| bar_units(bar.value)))
        .collect();
    let partial = b.bars.iter().position(|bar| bar.partial);
    let bars_title = match &b.average {
        Some(avg) => format!("{} {}", b.bars_title, avg),
        None => b.bars_title.clone(),
    };
    let labels = b.bars.iter().map(|bar| {
        div()
            .flex_1()
            .flex()
            .justify_center()
            .text_size(px(12.0))
            .font_weight(fonts::weight(if bar.partial { 600 } else { 400 }))
            .text_color(muted)
            .child(SharedString::from(bar.label.clone()))
    });
    // Faturado e Despesas PJ dividem a linha: um tamanho so, pelo maior dos dois.
    let pair = value_size(&[&b.income.value, &b.expense.value], true);
    let side_by_side = pair_side_by_side(&[&b.income.value, &b.expense.value], pair, card_width);
    let mut card = mark_card(Card::highlight(t), "neg-card")
        .gap(px(18.0))
        .min_w_0()
        .relative()
        // Sem `overflow_hidden` no card: ele zera o tamanho mínimo automático do item da grade e
        // a linha ficava na altura de "Como estou", cortando "Despesas PJ" e "Sobra (tem − deve)"
        // (#80). Quem recorta é só a camada do brilho, que é absoluta e não afeta o layout.
        .child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .overflow_hidden()
                .child(sparkle(220.0, -44.0, -36.0)),
        )
        // Sonda de teste: a linha estica na largura util do card (align stretch do `Card`, que e
        // flex coluna); o teste da largura do card depende disso.
        .child(mark(div().flex().child(pill), "neg-linha-pilula"))
        .child(
            div()
                .child(
                    div()
                        .text_size(px(13.0))
                        .font_weight(fonts::weight(500))
                        .text_color(muted)
                        .child(SharedString::from(b.result.label.clone())),
                )
                .child(headline),
        )
        .child(
            // Quando o par nao cabe lado a lado (painel em 3 colunas: card de ~280 px e tile de
            // meia largura com ~84 px uteis, nem "R$ 800,00" cabia; issue #56), as duas tiles
            // empilham em largura inteira, em vez de cortar ou por reticencias no valor.
            div()
                .grid()
                .grid_cols(if side_by_side { 2 } else { 1 })
                .gap(px(PAIR_GAP))
                .child(mark(
                    tile(
                        t,
                        "neg-faturado",
                        &b.income,
                        None,
                        (glass, muted),
                        Some(ink),
                        (true, false, pair),
                    ),
                    "neg-faturado-tile",
                ))
                .child(mark(
                    tile(
                        t,
                        "neg-despesas",
                        &b.expense,
                        None,
                        (glass, muted),
                        Some(ink),
                        (true, false, pair),
                    ),
                    "neg-despesas-tile",
                )),
        );
    // "Sobra (tem − deve)" em largura inteira abaixo de Faturado/Despesas PJ. Negativo em
    // `on_highlight_negative`, como o app: e o vermelho escuro que le sobre o amarelo (o
    // `danger` do resultado nao le, ver acima). O "−" e a nota repetem o aviso sem depender da cor.
    if let Some(item) = &b.free_of_debt {
        let value_color = if b.free_of_debt_negative {
            t.on_highlight_negative
        } else {
            ink
        };
        card = card.child(
            div()
                .child(mark(
                    tile(
                        t,
                        "neg-livre",
                        item,
                        None,
                        (glass, muted),
                        Some(value_color),
                        // Largura inteira: cabe a 20 px ate o pior valor (sonda abaixo),
                        // sem a escada das tiles de meia largura.
                        (true, true, TILE_VALUE_SIZE),
                    ),
                    "neg-livre-tile",
                ))
                .children(b.free_of_debt_note.as_ref().map(|note| {
                    mark(
                        div()
                            .mt(px(6.0))
                            .text_size(px(12.0))
                            .text_color(t.on_highlight_negative)
                            .child(SharedString::from(note.clone())),
                        "neg-livre-nota",
                    )
                })),
        );
    }
    if narrow {
        card = card.child(
            div()
                .child(
                    div()
                        .mb(px(8.0))
                        .text_size(px(12.0))
                        .text_color(muted)
                        .child(SharedString::from(bars_title)),
                )
                .child(
                    MiniBars::new("neg-barras", b.bars_label.clone(), months, SCALE, 28.0, t)
                        .partial(partial),
                )
                .child(div().mt(px(4.0)).flex().children(labels)),
        );
    }
    if let Some(text) = &b.pro_labore {
        card = card.child(mark(
            div()
                .mt_auto()
                .text_size(px(13.0))
                .line_height(relative(1.5))
                .text_color(muted)
                .child(SharedString::from(text.clone())),
            "neg-prolabore",
        ));
    }
    card.into_any_element()
}

/// Fração 0..=1 do `DeskView` para a escala inteira do canvas.
///
/// Fração positiva nunca vira 0: arredondar 0,0004 para zero apagaria a barra de um mês com
/// pouco movimento (#62), e a geometria já dá a altura mínima a qualquer valor positivo.
fn bar_units(fraction: f32) -> i64 {
    let units = (f64::from(fraction.clamp(0.0, 1.0)) * SCALE as f64).round() as i64;
    if fraction > 0.0 { units.max(1) } else { units }
}

fn reserve_card(
    t: &'static Tokens,
    r: &DeskReserve,
    narrow: bool,
    state: &Entity<HubState>,
    handle: &FocusHandle,
) -> AnyElement {
    let pill = r.emergency.as_ref().map(|e| {
        let (tone, lead) = if e.reached {
            (Tone::Income, Some(Icon::CheckW3))
        } else {
            (Tone::Warning, None)
        };
        tone_pill(t, tone, e.headline.clone(), lead).into_any_element()
    });
    let mut rows: Vec<(&'static str, &LabeledValue, &str)> = Vec::new();
    let mut card = mark_card(Card::new(t), "reserva-card")
        .gap(px(18.0))
        .min_w_0()
        .child(card_header(t, Icon::Shield, &r.title, pill));
    if let Some(e) = &r.emergency {
        card = card.child(emergency_block(t, e));
        rows.push(("res-saldo", &e.balance, ""));
        if let Some(essential) = &e.essential {
            rows.push(("res-essencial", essential, e.essential_suffix.as_str()));
        }
    } else if let Some(text) = &r.empty {
        card = card.child(
            div()
                .text_size(px(13.0))
                .text_color(t.muted)
                .child(SharedString::from(text.clone())),
        );
    }
    rows.push(("res-total", &r.total, ""));
    if let Some(flow) = r.month_flow.as_ref().filter(|_| narrow) {
        rows.push(("res-fluxo", flow, ""));
    }
    card.child(
        div().flex().flex_col().children(
            rows.into_iter()
                .map(|(id, item, suffix)| value_row(t, id, item, suffix)),
        ),
    )
    .child(div().mt_auto().child(link(
        t,
        "reserva-link",
        &r.link,
        Screen::Reserves,
        state,
        handle,
    )))
    .into_any_element()
}

fn emergency_block(t: &'static Tokens, e: &DeskEmergency) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(18.0))
        .child(
            div()
                .child(
                    div()
                        .flex()
                        .items_baseline()
                        .gap(px(8.0))
                        .child(
                            div()
                                .text_size(px(30.0))
                                .line_height(px(30.0))
                                .font_weight(fonts::weight(600))
                                .child(SharedString::from(e.coverage.clone())),
                        )
                        .child(
                            div()
                                .text_size(px(15.0))
                                .font_weight(fonts::weight(500))
                                .child(SharedString::from(e.unit.clone())),
                        ),
                )
                .child(
                    div()
                        .mt(px(8.0))
                        .text_size(px(13.0))
                        .text_color(t.muted)
                        .child(SharedString::from(e.caption.clone())),
                ),
        )
        .child(Progress::new(f64::from(e.fill), 1.0, t).height(8.0))
}

/// Linha "rótulo ........ valor" com filete em cima (lista da Reserva).
///
/// `suffix` ("/mês") vem separado do valor: o `Money` reconhece a máscara só quando o corpo são
/// pontos, e com o sufixo colado o "R$" da linha ficava em tamanho cheio com os valores ocultos.
fn value_row(t: &'static Tokens, id: &'static str, item: &LabeledValue, suffix: &str) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .py(px(9.0))
        .border_t_1()
        .border_color(t.divider)
        .text_size(px(13.0))
        // O rótulo cede (quebra de linha) e o valor não: "R$ 2.500,00/mês" passava da borda do
        // card a 1180 px porque nenhum dos dois podia encolher (#80).
        .child(
            text_fill()
                .text_color(t.muted)
                .child(SharedString::from(item.label.clone())),
        )
        .child(mark(
            div()
                .flex()
                .flex_none()
                .items_baseline()
                .child(Money::new(id, item.value.clone(), 13.0, t).weight(600))
                .when(!suffix.is_empty(), |d| {
                    d.child(
                        // Mesma altura de linha do `Money` (1,05): o gpui nao informa a linha de
                        // base ao `items_baseline`, que cai no fundo da caixa. Com a altura padrao
                        // (maior) o "/mes" ficava ~3 px acima do valor, visivel e oculto (#84).
                        mark(
                            div()
                                .text_size(px(13.0))
                                .line_height(relative(crate::gui::components::money::LINE_HEIGHT))
                                .font_weight(fonts::weight(600))
                                .child(SharedString::from(suffix.to_string())),
                            "res-essencial-sufixo",
                        ),
                    )
                }),
            id,
        ))
}

/// Linhas do tooltip de um mês: os pares que o `DeskView` entrega, o último em negrito
/// ("Sobrou"/"Faltou").
fn tip_of(tip: &DeskTip) -> BarTip {
    let last = tip.rows.len().saturating_sub(1);
    BarTip {
        title: tip.title.clone(),
        lines: tip
            .rows
            .iter()
            .enumerate()
            .map(|(i, row)| Line::Pair {
                label: row.label.clone().into(),
                value: row.value.clone().into(),
                bold: i == last,
            })
            .collect(),
    }
}

fn bar_month(m: &DeskMonth) -> BarMonth {
    BarMonth {
        values: m
            .existed
            .then(|| (bar_units(m.income), bar_units(m.expense))),
        tip: m.tip.as_ref().map(tip_of),
        partial: m.partial,
    }
}

fn history_card(t: &'static Tokens, h: &DeskHistory) -> Card {
    let months: Vec<BarMonth> = h.months.iter().map(bar_month).collect();
    let grid_line = |top: f32| {
        div()
            .absolute()
            .left_0()
            .right_0()
            .top(px(top))
            // O gpui nao pinta borda de quad de altura zero nem tracejado so no topo: a linha
            // tracejada do design (4 px cheios, 4 vazios) e uma fileira de quads de 1 px de
            // altura, pintados ao longo da largura real do canvas (sem numero fixo de tracos).
            .h(px(1.0))
            .child(
                gpui::canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| {
                        let width = f32::from(bounds.size.width);
                        let mut x = 0.0_f32;
                        while x < width {
                            let w = (width - x).min(4.0);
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
                            x += 8.0;
                        }
                    },
                )
                .size_full(),
            )
    };
    let axis = div()
        .flex()
        .flex_col()
        .justify_between()
        .items_end()
        .h(px(176.0))
        .mt(px(-6.0))
        .flex_none()
        .text_size(px(12.0))
        .text_color(t.muted)
        .children(
            h.y_labels
                .iter()
                .map(|l| div().child(SharedString::from(l.clone()))),
        );
    let labels = h.months.iter().map(|m| {
        div()
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .text_size(px(12.0))
            .child(
                div()
                    .font_weight(fonts::weight(if m.partial { 600 } else { 500 }))
                    .child(SharedString::from(m.label.clone())),
            )
            .child(
                div()
                    .mt(px(3.0))
                    .text_color(surplus_color(t, m.surplus_negative))
                    .child(SharedString::from(m.surplus.clone())),
            )
    });
    let legend = |color: Hsla, text: &str| {
        div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(div().size(px(10.0)).rounded(px(3.0)).bg(color))
            .child(SharedString::from(text.to_string()))
    };
    let chart = div()
        .id("hist-grafico")
        .role(Role::Group)
        .flex()
        .gap(px(12.0))
        .flex_1()
        .child(axis)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .relative()
                        .h(px(170.0))
                        .border_b_1()
                        .border_color(t.divider)
                        .child(grid_line(6.0))
                        .child(grid_line(60.0))
                        .child(grid_line(115.0))
                        .child(GroupedBars::new(
                            "hist-barras",
                            h.chart_label.clone(),
                            months,
                            SCALE,
                            170.0,
                            t,
                        )),
                )
                .child(div().mt(px(10.0)).flex().children(labels)),
        );
    Card::new(t)
        .gap(px(18.0))
        .min_w_0()
        .child(card_header(
            t,
            Icon::ChartBars,
            &h.title,
            Some(
                div()
                    .text_size(px(13.0))
                    .text_color(t.muted)
                    .child(SharedString::from(h.subtitle.clone()))
                    .into_any_element(),
            ),
        ))
        .child(chart)
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_x(px(18.0))
                .gap_y(px(8.0))
                .text_size(px(12.0))
                .text_color(t.muted)
                .child(legend(t.income, &h.legend_income))
                .child(legend(t.expense, &h.legend_expense))
                .child(SharedString::from(h.footnote.clone())),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tamanho_do_valor_da_tile_segue_os_digitos_do_par() {
        assert_eq!(value_size(&["R$ 12.345,67"], true), 20.0); // 7 digitos
        assert_eq!(value_size(&["R$ 123.456,78"], true), 17.0); // 8
        assert_eq!(value_size(&["−R$ 1.234.567,89"], true), 14.0); // 9: o minimo
        assert_eq!(value_size(&[crate::dashboard::money::MASK], true), 20.0);
        assert_eq!(value_size(&["R$ 123.456.789,01"], false), 20.0);
        // O par usa o maior: os dois valores saem no mesmo tamanho.
        assert_eq!(value_size(&["R$ 1,00", "R$ 123.456,78"], true), 17.0);
        assert_eq!(value_size(&["R$ 1.234.567,89", "R$ 1,00"], true), 14.0);
    }

    #[test]
    fn estado_vazio_sem_espaco_duplo() {
        for never in [true, false] {
            assert!(
                !empty_text(never).contains("  "),
                "espaco duplo no estado vazio"
            );
        }
        assert!(empty_text(true).contains("toque em “Sincronizar com o hub” no app."));
    }

    const AREAS: [Area; 4] = [Area::Where, Area::Upcoming, Area::Recent, Area::People];

    /// Áreas presentes na linha: "O que vem" some em mês passado e "Pessoas" com um autor só.
    fn present(area: Area, upcoming: bool, people: bool) -> bool {
        match area {
            Area::Upcoming => upcoming,
            Area::People => people,
            _ => true,
        }
    }

    /// As larguras escolhidas cobrem
    /// os dois lados de cada corte; aqui a conta é só das áreas, sem janela. Com qualquer
    /// combinação de áreas ausentes a grade fica inteira coberta: coluna vazia ou linha vazia
    /// (que ainda paga o `gap`) é o defeito que o CSS do design não tem.
    #[test]
    fn areas_da_r3_nunca_se_sobrepoem_nem_deixam_buraco() {
        for width in [760.0, 1100.0, 1179.0, 1180.0, 1440.0, 700.0] {
            let cols = columns(width);
            for (upcoming, people) in [(true, true), (false, true), (true, false), (false, false)] {
                let mut taken = std::collections::HashSet::new();
                for area in AREAS.into_iter().filter(|a| present(*a, upcoming, people)) {
                    let c = r3_cell(cols, area, upcoming, people);
                    assert!(c.col >= 1 && c.col_span >= 1 && c.row >= 1 && c.row_span >= 1);
                    assert!(
                        c.col + c.col_span as i16 - 1 <= i16::from(cols),
                        "{width} {area:?} passa da grade"
                    );
                    for col in c.col..c.col + c.col_span as i16 {
                        for row in c.row..c.row + c.row_span as i16 {
                            assert!(
                                taken.insert((col, row)),
                                "{width} up={upcoming} pe={people}: {area:?} sobrepoe"
                            );
                        }
                    }
                }
                let rows = taken.iter().map(|(_, r)| *r).max().unwrap_or(0);
                assert_eq!(
                    taken.len(),
                    usize::from(cols) * rows as usize,
                    "{width} up={upcoming} pe={people}: buraco na grade"
                );
            }
        }
    }

    fn cell(col: i16, row: i16, col_span: u16, row_span: u16) -> Cell {
        Cell {
            col,
            row,
            col_span,
            row_span,
        }
    }

    /// #83: o texto pequeno de despesa usa `expense_fg`, e so a despesa mexe na pilula.
    #[test]
    fn texto_pequeno_de_despesa_usa_expense_fg() {
        for t in [Tokens::of(true), Tokens::of(false)] {
            let (texto, fundo) = pill_colors(t, Tone::Expense);
            assert_eq!(texto, t.expense_fg);
            assert_eq!(fundo, t.expense_pill_bg());
            assert_eq!(surplus_color(t, true), t.expense_fg);
            // O inverso: mes positivo segue no `muted`, e os outros tons nao mudam.
            assert_eq!(surplus_color(t, false), t.muted);
            for tone in [Tone::Income, Tone::Warning, Tone::Neutral] {
                let cor = tone_color(t, tone);
                assert_eq!(pill_colors(t, tone), (cor, cor.opacity(0.16)));
            }
        }
        // No claro o fundo da despesa e mais leve que os 16 % dos outros tons.
        let claro = Tokens::of(false);
        assert!(claro.expense_pill_bg().a < 0.16);
        // No escuro nada muda: texto e 16 % de antes.
        let escuro = Tokens::of(true);
        assert_eq!(
            pill_colors(escuro, Tone::Expense),
            (escuro.expense, escuro.expense.opacity(0.16))
        );
    }

    #[test]
    fn r3_segue_as_areas_do_design() {
        // 'para vem rec' / 'para vem pes': os dois primeiros ocupam as duas linhas.
        assert_eq!(r3_cell(3, Area::Where, true, true), cell(1, 1, 1, 2));
        assert_eq!(r3_cell(3, Area::Upcoming, true, true), cell(2, 1, 1, 2));
        assert_eq!(r3_cell(3, Area::Recent, true, true), cell(3, 1, 1, 1));
        assert_eq!(r3_cell(3, Area::People, true, true), cell(3, 2, 1, 1));
        // "para vem" / "rec pes".
        assert_eq!(r3_cell(2, Area::Recent, true, true), cell(1, 2, 1, 1));
        assert_eq!(r3_cell(2, Area::People, true, true), cell(2, 2, 1, 1));
        // Uma coluna: empilhado na ordem do design.
        let rows: Vec<i16> = AREAS
            .iter()
            .map(|a| r3_cell(1, *a, true, true).row)
            .collect();
        assert_eq!(rows, vec![1, 2, 3, 4]);
    }

    #[test]
    fn mes_passado_sem_o_que_vem_nao_deixa_a_coluna_do_meio_vazia() {
        // Em 3 colunas "Para onde foi" ocupa as duas primeiras; Recentes e Pessoas ficam à direita.
        assert_eq!(r3_cell(3, Area::Where, false, true), cell(1, 1, 2, 2));
        assert_eq!(r3_cell(3, Area::Recent, false, true), cell(3, 1, 1, 1));
        // Em 2 colunas ela ocupa a linha de cima inteira.
        assert_eq!(r3_cell(2, Area::Where, false, true), cell(1, 1, 2, 1));
        // Em 1 coluna as linhas seguintes sobem (sem gap duplo no lugar de "O que vem").
        assert_eq!(r3_cell(1, Area::Recent, false, true).row, 2);
        assert_eq!(r3_cell(1, Area::People, false, true).row, 3);
    }

    #[test]
    fn sem_pessoas_recentes_ocupa_o_que_sobrou() {
        assert_eq!(r3_cell(3, Area::Recent, true, false), cell(3, 1, 1, 2));
        assert_eq!(r3_cell(2, Area::Recent, true, false), cell(1, 2, 2, 1));
    }

    #[test]
    fn rodape_com_e_sem_sync() {
        assert_eq!(
            footer_text(Some("15:29"), "62 lançamentos", true, 0),
            "Atualizado às 15:29 · 62 lançamentos"
        );
        assert_eq!(
            footer_text(None, "62 lançamentos", true, 0),
            "62 lançamentos"
        );
        // Sem sync o horário não existe e a contagem é sempre zero.
        assert_eq!(
            footer_text(Some("15:29"), "0 lançamentos", false, 0),
            "Ainda sem sync · 0 lançamentos"
        );
    }

    #[test]
    fn rodape_avisa_das_linhas_ignoradas() {
        assert_eq!(
            footer_text(Some("15:29"), "62 lançamentos", true, 1),
            "Atualizado às 15:29 · 62 lançamentos · 1 linha ignorada (fora do contrato de campos)"
        );
        assert_eq!(
            footer_text(None, "0 lançamentos", false, 3),
            "Ainda sem sync · 0 lançamentos · 3 linhas ignoradas (fora do contrato de campos)"
        );
    }

    // ---- montagem com `TestAppContext` ----

    use std::cell::Cell as Counter;
    use std::path::PathBuf;
    use std::rc::Rc;

    use gpui::{Render, TestAppContext};

    use crate::hub::snapshot::{DeviceView, Snapshot};
    use crate::ui_model::app::tests::{app_with, app_with_fixtures};
    use crate::ui_model::window::Size;

    /// Raiz de teste: o `canvas` e o foco só existem dentro de uma view (`Window::current_view`),
    /// então a tela é montada pelo `render` de uma, como na janela de verdade.
    struct Probe {
        state: Entity<HubState>,
        focus: DashboardFocus,
        width: f32,
        dark: bool,
        renders: Rc<Counter<u32>>,
    }

    impl Render for Probe {
        fn render(&mut self, _: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
            self.renders.set(self.renders.get() + 1);
            let app = &self.state.read(cx).app;
            div().w(px(self.width)).child(render(
                Tokens::of(self.dark),
                app,
                &self.state,
                &self.focus,
            ))
        }
    }

    fn device(id: &str, synced: bool) -> DeviceView {
        DeviceView {
            device_id: id.into(),
            name: format!("Aparelho {id}"),
            paired_at: "2026-09-01T10:00:00Z".into(),
            last_push_at: synced.then(|| "2026-09-24T10:00:00Z".to_string()),
            ..DeviceView::default()
        }
    }

    /// App sem núcleo (os canais do teste ficam soltos) no estado de chegada pedido.
    fn arriving(status: Status, devices: Vec<DeviceView>) -> Model {
        let snapshot = Snapshot {
            status,
            devices,
            ..Snapshot::default()
        };
        let (app, _rx, _tx) = app_with(snapshot, PathBuf::from("."));
        app
    }

    fn with_data() -> Model {
        let dir = tempfile::tempdir().expect("diretorio temporario");
        let (mut app, _rx, _tx) = app_with_fixtures(dir.path());
        app.snapshot.status = Status::Running;
        app
    }

    /// Monta `dashboard::render` numa janela de teste na largura pedida e desenha um quadro
    /// inteiro (layout e pintura de todos os cards): um `unwrap` ou uma grade mal posta
    /// panicaria aqui.
    fn mount(mut app: Model, width: f32, dark: bool) {
        app.window_size = Size::new(width, 900.0);
        let mut cx = TestAppContext::single();
        let state = cx.new(|_| HubState::new(app));
        let renders = Rc::new(Counter::new(0));
        let seen = renders.clone();
        let (_view, window) = cx.add_window_view(|_, cx| Probe {
            state,
            focus: DashboardFocus::new(cx),
            width,
            dark,
            renders: seen,
        });
        window.update(|w, cx| w.draw(cx).clear(cx));
        assert!(renders.get() > 0, "a tela nao chegou a ser montada");
    }

    /// Só o card "O que vem" numa largura dada.
    struct CardProbe {
        up: DeskUpcoming,
        width: f32,
    }

    impl Render for CardProbe {
        fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
            div()
                .w(px(self.width))
                .child(upcoming_card(Tokens::of(true), &self.up))
        }
    }

    struct BusinessProbe {
        b: DeskBusiness,
        width: f32,
        narrow: bool,
    }

    impl Render for BusinessProbe {
        fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
            div().w(px(self.width)).child(business_card(
                Tokens::of(true),
                &self.b,
                self.narrow,
                self.width,
            ))
        }
    }

    /// Bloco Negócio com "Sobra (tem − deve)" `valor` e Faturado/Despesas PJ valendo `par`.
    fn business_full(valor: &str, par: &str) -> DeskBusiness {
        DeskBusiness {
            title: "NEGÓCIO · PJ".into(),
            result: LabeledValue {
                label: "Resultado do mês".into(),
                value: "R$ 500,00".into(),
            },
            income: LabeledValue {
                label: "Faturado".into(),
                value: par.into(),
            },
            expense: LabeledValue {
                label: "Despesas PJ".into(),
                value: par.into(),
            },
            bars_title: "Resultado PJ · 6 meses".into(),
            free_of_debt: Some(LabeledValue {
                label: "Sobra (tem − deve)".into(),
                value: valor.into(),
            }),
            free_of_debt_negative: true,
            free_of_debt_note: Some("As dívidas passam do capital".into()),
            ..DeskBusiness::default()
        }
    }

    /// Faturado/Despesas PJ lado a lado (`true`) ou empilhadas, por janela e valor do par. A
    /// tabela é a decisão esperada de `pair_side_by_side` nas larguras reais do card.
    ///
    /// A 1440 a tabela não é monótona de propósito: o `value_size` reduz "R$ 1.234.567,89" (9
    /// dígitos) para 14 px, então ele cabe lado a lado, enquanto "R$ 12.345,67" fica a 20 px e
    /// empilha. Não é erro da tabela.
    const PAR_LADO_A_LADO: [(f32, &str, bool); 15] = [
        (960.0, "R$ 800,00", true),
        (960.0, "R$ 12.345,67", true),
        (960.0, "R$ 1.234.567,89", true),
        (1024.0, "R$ 800,00", true),
        (1024.0, "R$ 12.345,67", false),
        (1024.0, "R$ 1.234.567,89", false),
        (1180.0, "R$ 800,00", false),
        (1180.0, "R$ 12.345,67", false),
        (1180.0, "R$ 1.234.567,89", false),
        (1250.0, "R$ 800,00", false),
        (1250.0, "R$ 12.345,67", false),
        (1250.0, "R$ 1.234.567,89", false),
        (1440.0, "R$ 800,00", true),
        (1440.0, "R$ 12.345,67", false),
        (1440.0, "R$ 1.234.567,89", true),
    ];

    /// "Sobra (tem − deve)" negativo, do comum ao pior valor razoável (−R$ 123.456.789,01), com
    /// Faturado/Despesas PJ de "R$ 800,00" a "R$ 1.234.567,89", nas larguras reais do card: 960
    /// (trilho, ~400), 1024 (~354), 1180 (~281), 1250 (~305) e 1440 (~368). Rótulo e chip
    /// "hoje" inteiros numa linha, valor inteiro a 14 px (padding) da borda direita da tile,
    /// tile dentro do card, nota abaixo. Faturado e Despesas PJ com rótulo de uma linha, valor
    /// inteiro dentro da própria tile e tiles dentro do card; lado a lado ou empilhadas conforme
    /// `PAR_LADO_A_LADO`, com os valores na mesma altura só quando lado a lado (o `min_w_0`
    /// antigo quebrava "Despesas PJ" a 1180).
    #[test]
    fn negocio_inteiro_nas_larguras_reais() {
        for valor in ["\u{2212}R$ 12.345.678,90", "\u{2212}R$ 123.456.789,01"] {
            for (window, par, lado_a_lado) in PAR_LADO_A_LADO {
                let width = business_card_width(window);
                let mut cx = TestAppContext::single();
                let probe = BusinessProbe {
                    b: business_full(valor, par),
                    width,
                    narrow: show_narrow_blocks(columns(window)),
                };
                let (_view, win) = cx.add_window_view(|_, _| probe);
                win.update(|w, cx| w.draw(cx).clear(cx));
                let mut b = |n: &'static str| win.debug_bounds(n).unwrap_or_else(|| panic!("{n}"));
                let (tile, val, rot) = (b("neg-livre-tile"), b("neg-livre"), b("neg-livre-rotulo"));
                let (hoje, nota) = (b("neg-livre-hoje"), b("neg-livre-nota"));
                let ctx = format!("{valor}/{par} a {window} (card {width:.1})");
                // NoopTextSystem: 0,6em por caractere; rótulo a 13 px, linha de 1 linha < 2x.
                let rotulo = "Sobra (tem − deve)".chars().count() as f32 * 7.8;
                assert!(f32::from(rot.size.width) >= rotulo - 0.5, "{ctx}: {rot:?}");
                assert!(f32::from(rot.size.height) < 13.0 * 2.0, "{ctx}: {rot:?}");
                let right = tile.origin.x + tile.size.width;
                assert!(hoje.origin.x >= rot.origin.x + rot.size.width, "{ctx}");
                assert!(hoje.origin.x + hoje.size.width <= right - px(14.0), "{ctx}");
                assert!(
                    val.origin.x + val.size.width <= right - px(14.0),
                    "{ctx}: {val:?} {tile:?}"
                );
                assert!(val.origin.y >= rot.origin.y + rot.size.height, "{ctx}");
                assert!(f32::from(right) <= width + 0.5, "{ctx}: {tile:?}");
                assert!(nota.origin.y >= tile.origin.y + tile.size.height, "{ctx}");
                assert!(
                    f32::from(nota.origin.x + nota.size.width) <= width + 0.5,
                    "{ctx}"
                );
                // Faturado e Despesas PJ: rótulos de uma linha, valores lado a lado.
                let (fr, dr) = (b("neg-faturado-rotulo"), b("neg-despesas-rotulo"));
                let (fv, dv) = (b("neg-faturado"), b("neg-despesas"));
                assert!(f32::from(dr.size.height) < 13.0 * 2.0, "{ctx}: {dr:?}");
                assert!(f32::from(fr.size.height) < 13.0 * 2.0, "{ctx}: {fr:?}");
                // Valor inteiro a 14 px (padding) da borda direita da própria tile, e a tile
                // dentro do padding do card: a 3 colunas a meia largura não comportava nem
                // "R$ 800,00" (issue #56).
                let (ft, dt) = (b("neg-faturado-tile"), b("neg-despesas-tile"));
                for (v, tl) in [(fv, ft), (dv, dt)] {
                    let right = tl.origin.x + tl.size.width;
                    assert!(
                        v.origin.x + v.size.width <= right - px(TILE_PAD_COMPACT),
                        "{ctx}: {v:?} {tl:?}"
                    );
                    assert!(
                        f32::from(right) <= width - card::PADDING + 0.5,
                        "{ctx}: {tl:?}"
                    );
                }
                // Lado a lado: valores na mesma altura. Empilhadas: Despesas abaixo de Faturado.
                if lado_a_lado {
                    assert_eq!(ft.origin.y, dt.origin.y, "{ctx}: devia ficar lado a lado");
                    assert_eq!(fv.origin.y, dv.origin.y, "{ctx}");
                } else {
                    assert!(
                        dt.origin.y >= ft.origin.y + ft.size.height,
                        "{ctx}: devia empilhar"
                    );
                }
            }
        }
    }

    /// Limiar de `pair_side_by_side`: "R$ 800,00" a 20 px estima (2×0,65×0,6 + 0,3 + 6×0,65)
    /// × 20 = 99,6 px; a tile soma 28 de padding, o par 10 de gap e o card 48 de padding, logo
    /// cabe lado a lado a partir de 313,2 px de card.
    #[test]
    fn par_lado_a_lado_no_limiar() {
        let par = ["R$ 800,00", "R$ 800,00"];
        assert!(pair_side_by_side(&par, 20.0, 313.25));
        assert!(!pair_side_by_side(&par, 20.0, 313.15));
        // O maior dos dois decide: um valor longo empilha o par.
        assert!(!pair_side_by_side(
            &["R$ 800,00", "R$ 12.345,67"],
            20.0,
            313.25
        ));
        // O sinal conta 0,65em no tamanho cheio.
        assert!(!pair_side_by_side(
            &["\u{2212}R$ 800,00", "R$ 800,00"],
            20.0,
            313.25
        ));
    }

    /// `business_card_width` precisa bater com a largura real do card do bloco Negócio no
    /// painel montado (grade, gap e padding do conteúdo): é dela que sai a decisão de empilhar
    /// Faturado/Despesas PJ. Mede a linha da pílula (`neg-linha-pilula`), que ocupa a largura útil
    /// do card, e devolve o padding do card.
    #[test]
    fn largura_do_card_negocio_bate_com_o_painel() {
        use crate::gui::shell::sidebar::{RAIL_WIDTH, WIDTH};
        for window in [960.0_f32, 1024.0, 1180.0, 1440.0] {
            let mut app = with_data();
            app.desk.business = Some(business_full("R$ 1,00", "R$ 800,00"));
            app.window_size = Size::new(window, 900.0);
            let side = if crate::ui_model::shell::is_rail(window) {
                RAIL_WIDTH
            } else {
                WIDTH
            };
            let width = window - side - 2.0 * crate::gui::root::CONTENT_PAD_X;
            let mut cx = TestAppContext::single();
            let state = cx.new(|_| HubState::new(app));
            let (_view, win) = cx.add_window_view(|_, cx| Probe {
                state,
                focus: DashboardFocus::new(cx),
                width,
                dark: true,
                renders: Rc::new(Counter::new(0)),
            });
            win.update(|w, cx| w.draw(cx).clear(cx));
            let content = win
                .debug_bounds("neg-linha-pilula")
                .unwrap_or_else(|| panic!("neg-linha-pilula a {window}"));
            let card = f32::from(content.size.width) + 2.0 * card::PADDING;
            let esperado = business_card_width(window);
            assert!(
                (card - esperado).abs() < 0.5,
                "{window}: {card} != {esperado}"
            );
        }
    }

    /// #80: dentro da grade do painel o card PJ mostra tudo. Com `overflow_hidden` o tamanho
    /// mínimo automático de um item de grade vira 0 e a linha ficava na altura de "Como estou":
    /// "Despesas PJ" saía pela metade e "Sobra (tem − deve)" sumia.
    #[test]
    fn negocio_nao_e_cortado_pela_linha_da_grade() {
        for window in [960.0_f32, 1180.0, 1280.0, 1440.0] {
            let mut app = with_data();
            let mut b = business_full("\u{2212}R$ 12.345,67", "R$ 12.345,67");
            b.pro_labore = Some(
                "R$ 5.000,00 foram para a casa como pró-labore. DAS de R$ 588,00 vence em 20 dez."
                    .into(),
            );
            app.desk.business = Some(b);
            app.window_size = Size::new(window, 900.0);
            let width = content_width(window);
            let mut cx = TestAppContext::single();
            let state = cx.new(|_| HubState::new(app));
            let (_view, win) = cx.add_window_view(|_, cx| Probe {
                state,
                focus: DashboardFocus::new(cx),
                width,
                dark: true,
                renders: Rc::new(Counter::new(0)),
            });
            win.update(|w, cx| w.draw(cx).clear(cx));
            let mut m = |n: &'static str| win.debug_bounds(n).unwrap_or_else(|| panic!("{n}"));
            let card = m("neg-card");
            let bottom = card.origin.y + card.size.height;
            for n in [
                "neg-faturado-tile",
                "neg-despesas-tile",
                "neg-livre-tile",
                "neg-prolabore",
            ] {
                let e = m(n);
                assert!(
                    e.origin.y + e.size.height <= bottom - px(card::PADDING) + px(0.5),
                    "{window}: {n} cortado pelo card ({e:?} em {card:?})"
                );
            }
        }
    }

    /// A sobra de altura do "Como estou" (o card PJ do lado e mais alto) se reparte entre os tres
    /// blocos: o vao entre o saldo e a barra de uso e o vao entre a barra e as tiles sao iguais,
    /// em vez de um vazio so entre a barra e as tiles.
    #[test]
    fn como_estou_reparte_a_sobra_de_altura_entre_os_blocos() {
        for window in [1440.0_f32, 1180.0] {
            let mut app = with_data();
            let mut b = business_full("R$ 12.345,67", "R$ 12.345,67");
            b.pro_labore = Some("R$ 5.000,00 foram para a casa como pró-labore.".into());
            app.desk.business = Some(b);
            app.desk.how_am_i.usage = Some(crate::dashboard::desk::DeskUsage {
                text: "Despesas já usaram 40,0% das receitas".into(),
                percent: "40,0%".into(),
                fill: 0.4,
                over: false,
            });
            app.window_size = Size::new(window, 900.0);
            let width = content_width(window);
            let mut cx = TestAppContext::single();
            let state = cx.new(|_| HubState::new(app));
            let (_view, win) = cx.add_window_view(|_, cx| Probe {
                state,
                focus: DashboardFocus::new(cx),
                width,
                dark: true,
                renders: Rc::new(Counter::new(0)),
            });
            win.update(|w, cx| w.draw(cx).clear(cx));
            let mut m = |n: &'static str| win.debug_bounds(n).unwrap_or_else(|| panic!("{n}"));
            let (card, topo, uso, tiles) = (
                m("como-card"),
                m("como-topo"),
                m("como-uso"),
                m("como-tiles"),
            );
            let bottom = |b: gpui::Bounds<gpui::Pixels>| f32::from(b.origin.y + b.size.height);
            let (vao1, vao2) = (
                f32::from(uso.origin.y) - bottom(topo),
                f32::from(tiles.origin.y) - bottom(uso),
            );
            assert!((vao1 - vao2).abs() <= 1.0, "{window}: vaos {vao1} x {vao2}");
            assert!(
                vao1 >= 22.0 - 0.5,
                "{window}: vao menor que o minimo ({vao1})"
            );
            // As tiles terminam no fim util do card: a sobra nao fica embaixo delas.
            assert!(
                (bottom(card) - card::PADDING - bottom(tiles)).abs() <= 1.0,
                "{window}: sobra embaixo das tiles"
            );
        }
    }

    /// Só a linha r3, no topo da janela de teste (a tela toda a poria abaixo da dobra).
    struct R3Probe {
        app: Model,
        state: Entity<HubState>,
        focus: DashboardFocus,
        desk: DeskView,
        cols: u8,
        /// Largura da área de conteúdo (a tela real tira a barra lateral e o respiro da janela).
        width: f32,
    }

    impl Render for R3Probe {
        fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
            div().w(px(self.width)).child(r3(
                Tokens::of(true),
                &self.app,
                &self.desk,
                self.cols,
                show_narrow_blocks(self.cols),
                &self.state,
                &self.focus,
            ))
        }
    }

    /// O modelo que a sonda precisa so para as fotos (nenhuma, aqui).
    fn probe_app() -> Model {
        app_with(Snapshot::default(), std::env::temp_dir()).0
    }

    /// "O que vem" alto ao lado de "Para onde foi" e de "Recentes" com 3 itens (#59, #60).
    fn desk_r3() -> DeskView {
        desk_r3_with(12, true, true)
    }

    /// A linha r3 com `contas` itens em "O que vem", com ou sem "O que vem" (mês fechado) e com
    /// ou sem "Pessoas".
    fn desk_r3_with(contas: usize, upcoming: bool, people: bool) -> DeskView {
        let slice = |n: &str| crate::dashboard::desk::DeskSlice {
            key: n.into(),
            name: n.into(),
            color: "accent".into(),
            percent: "50,0%".into(),
            amount: "R$ 24,99".into(),
            share: 0.5,
            ..crate::dashboard::desk::DeskSlice::default()
        };
        let due = |i: usize| DeskDue {
            day: format!("{:02}", i + 1),
            month: "dez".into(),
            title: format!("Conta {i}"),
            detail: "Pix".into(),
            amount: "R$ 100,00".into(),
            in_days: "em 3 dias".into(),
            ..DeskDue::default()
        };
        let line = |i: usize| DeskRecentLine {
            id: format!("l{i}"),
            description: format!("Compra {i}"),
            category: "Mercado".into(),
            meta: "Mercado · hoje".into(),
            amount: "−R$ 10,00".into(),
            ..DeskRecentLine::default()
        };
        DeskView {
            where_it_went: DeskWhere {
                title: "Para onde foi".into(),
                total: Some(crate::dashboard::money::Money::new(false).big(4_997)),
                total_caption: "gastos no mês".into(),
                slices: vec![slice("Mercado"), slice("Casa")],
                ..DeskWhere::default()
            },
            upcoming: upcoming.then(|| DeskUpcoming {
                title: "O que vem".into(),
                window: "Próximos 15 dias".into(),
                caption: format!("previstos em {contas} contas"),
                items: (0..contas).map(due).collect(),
                // A pílula "Depois:" entra no fixture: é ela que o `mt_auto` jogava para o fim
                // do card quando "O que vem" esticava (#87).
                later: Some(crate::dashboard::desk::DeskLater {
                    title: "Fatura".into(),
                    date: "20 dez".into(),
                    amount: "R$ 300,00".into(),
                    label: "Depois: Fatura · 20 dez".into(),
                }),
                ..DeskUpcoming::default()
            }),
            recent: DeskRecent {
                title: "Recentes".into(),
                link: "Ver todos".into(),
                lines: (0..3).map(line).collect(),
                ..DeskRecent::default()
            },
            people: people.then(|| DeskPeople {
                title: "Pessoas".into(),
                subtitle: "Gasto por pessoa".into(),
                rows: ["Ana", "Rafael"]
                    .iter()
                    .map(|n| DeskPerson {
                        name: (*n).into(),
                        initial: n[..1].into(),
                        amount: "R$ 10,00".into(),
                        percent: "50,0%".into(),
                        fill: 0.5,
                        count: "1 despesa".into(),
                        ..DeskPerson::default()
                    })
                    .collect(),
                link: "Ver lançamentos por pessoa".into(),
                ..DeskPeople::default()
            }),
            ..DeskView::default()
        }
    }

    /// Largura da área de conteúdo para uma janela (barra lateral e respiro do `root`).
    fn content_width(window: f32) -> f32 {
        use crate::gui::shell::sidebar::{RAIL_WIDTH, WIDTH};
        let side = if crate::ui_model::shell::is_rail(window) {
            RAIL_WIDTH
        } else {
            WIDTH
        };
        window - side - 2.0 * crate::gui::root::CONTENT_PAD_X
    }

    fn bottom(b: gpui::Bounds<gpui::Pixels>) -> f32 {
        f32::from(b.origin.y + b.size.height)
    }

    /// #87 (e #59/#60): os cards lado a lado da linha r3 terminam na mesma altura (diferença
    /// 0 px), em 3 e 2 colunas, com 3, 10 e 18 contas, com e sem "Pessoas" e com o mês fechado
    /// (sem "O que vem"); e o esticar não volta os defeitos de antes: a rosca fica colada no
    /// título, a lista de "Recentes" não ganha vazio entre itens e os dois cards da coluna da
    /// direita ficam um logo abaixo do outro (só o gap de 20 px entre eles).
    #[test]
    fn cards_da_linha_r3_terminam_na_mesma_altura() {
        for window in [1440.0_f32, 1180.0, 960.0] {
            let cols = columns(window);
            for (contas, upcoming, people) in [
                (3, true, true),
                (10, true, true),
                (18, true, true),
                (3, true, false),
                (18, true, false),
                (12, false, true),
                (12, false, false),
            ] {
                let tag = format!(
                    "{window} px ({cols} col), {contas} contas, vem={upcoming}, pessoas={people}"
                );
                let mut cx = TestAppContext::single();
                let state = cx.new(|_| HubState::new(with_data()));
                let desk = desk_r3_with(contas, upcoming, people);
                let (_view, win) = cx.add_window_view(|_, cx| R3Probe {
                    app: probe_app(),
                    state,
                    focus: DashboardFocus::new(cx),
                    desk,
                    cols,
                    width: content_width(window),
                });
                win.update(|w, cx| w.draw(cx).clear(cx));
                let mut get =
                    |n: &'static str| win.debug_bounds(n).unwrap_or_else(|| panic!("{tag}: {n}"));
                let onde = get("onde-card");
                let recentes = get("recentes-card");
                let pessoas = people.then(|| get("pessoas-card"));
                let vem = upcoming.then(|| get("vem-card"));
                let eq = |a: f32, b: f32, what: &str| {
                    assert!((a - b).abs() < 0.01, "{tag}: {what} ({a} != {b})");
                };
                if cols == 3 {
                    // Coluna da direita: o último card dela fecha junto com os vizinhos.
                    let fim_direita = bottom(pessoas.unwrap_or(recentes));
                    eq(
                        bottom(onde),
                        fim_direita,
                        "Para onde foi x coluna da direita",
                    );
                    if let Some(vem) = vem {
                        eq(bottom(onde), bottom(vem), "Para onde foi x O que vem");
                    }
                    if let Some(p) = pessoas {
                        // Sem buraco: Pessoas começa 20 px (o gap) abaixo de Recentes.
                        eq(
                            f32::from(p.origin.y),
                            bottom(recentes) + GRID_GAP,
                            "buraco entre Recentes e Pessoas",
                        );
                    }
                } else {
                    // 2 colunas: linha 1 = Para onde foi + O que vem; linha 2 = Recentes + Pessoas.
                    if let Some(vem) = vem {
                        eq(bottom(onde), bottom(vem), "Para onde foi x O que vem");
                    }
                    if let Some(p) = pessoas {
                        eq(bottom(recentes), bottom(p), "Recentes x Pessoas");
                    }
                }
                // A sobra vai para o fim do card, não para o meio: a pílula "Depois:" fica colada
                // na última conta e o link de "Pessoas" logo depois das linhas.
                if upcoming {
                    let (lista, pilula) = (get("vem-lista"), get("vem-pilula"));
                    let vao = f32::from(pilula.origin.y) - bottom(lista);
                    assert!(
                        (0.0..=20.0).contains(&vao),
                        "{tag}: pilula Depois: longe da lista ({vao})"
                    );
                }
                if people {
                    let (linhas, link) = (get("pessoas-linhas"), get("pessoas-link"));
                    let vao = f32::from(link.origin.y) - bottom(linhas);
                    assert!(
                        (0.0..80.0).contains(&vao),
                        "{tag}: vao entre as pessoas e o link ({vao})"
                    );
                }
                // O conteúdo não se move: a rosca fica logo abaixo do título e a lista de
                // Recentes termina no fim da lista (a sobra é do card, não do meio).
                let (cab, rosca) = (get("onde-cabecalho"), get("onde-rosca"));
                let folga = f32::from(rosca.origin.y - (cab.origin.y + cab.size.height));
                assert!(folga <= 18.5, "{tag}: rosca descolada do titulo ({folga})");
                let lista = get("recentes-lista");
                let por_linha = (bottom(lista) - f32::from(lista.origin.y)) / 3.0;
                assert!(
                    por_linha > 0.0 && por_linha < 120.0,
                    "{tag}: lista de Recentes"
                );
                let topo_lista = f32::from(lista.origin.y) - f32::from(recentes.origin.y);
                assert!(topo_lista < 80.0, "{tag}: lista de Recentes longe do topo");
            }
        }
    }

    /// #80: a 1180 px (3 colunas, cards de ~233 px úteis) nada passa da borda do card: o valor
    /// de cada linha da Reserva ("R$ 2.030,35/mês"), a porcentagem de cada pessoa ("78,9%") e os
    /// itens da legenda da rosca, que não podem invadir o vizinho ("Alimentação · 63,3%").
    #[test]
    fn valores_porcentagens_e_legenda_ficam_dentro_do_card_em_1180() {
        let window = 1180.0_f32;
        let mut app = with_data();
        app.window_size = Size::new(window, 900.0);
        let mut desk = desk_r3_with(3, true, true);
        let slice = |name: &str, percent: &str| crate::dashboard::desk::DeskSlice {
            key: name.into(),
            name: name.into(),
            color: "accent".into(),
            percent: percent.into(),
            amount: "R$ 12.345,67".into(),
            share: 0.5,
            ..crate::dashboard::desk::DeskSlice::default()
        };
        desk.where_it_went.slices = vec![
            slice("Alimentação", "63,3%"),
            slice("Transporte", "36,7%"),
            slice("Moradia e condomínio", "12,0%"),
        ];
        if let Some(p) = desk.people.as_mut() {
            for (i, r) in p.rows.iter_mut().enumerate() {
                r.name = "Luiz Fernando de Souza".into();
                r.amount = "R$ 12.345,67".into();
                r.percent = if i == 0 { "78,9%" } else { "21,1%" }.into();
                r.count = "112 despesas".into();
            }
        }
        let lv = |label: &str, value: &str| LabeledValue {
            label: label.into(),
            value: value.into(),
        };
        desk.reserve = DeskReserve {
            title: "Reserva".into(),
            emergency: Some(DeskEmergency {
                headline: "Ainda não coberta".into(),
                coverage: "6,2".into(),
                unit: "meses".into(),
                caption: "de custo essencial guardados · meta: 6 meses".into(),
                fill: 0.5,
                balance: lv("Reserva de emergência", "R$ 12.345,67"),
                essential: Some(lv("Custo essencial médio", "R$ 2.030,35")),
                essential_suffix: "/mês".into(),
                ..DeskEmergency::default()
            }),
            total: lv("Total separado", "R$ 123.456,78"),
            month_flow: Some(lv("Guardado em dezembro", "R$ 1.234,56")),
            link: "Ver reservas".into(),
            ..DeskReserve::default()
        };
        desk.where_it_went.rise = Some(DeskRise {
            sentence: "Saúde e bem-estar subiu 263,3% em relação a novembro".into(),
            category: "Saúde e bem-estar".into(),
            percent: "263,3%".into(),
        });
        app.desk.where_it_went = desk.where_it_went;
        app.desk.people = desk.people;
        app.desk.upcoming = desk.upcoming;
        app.desk.recent = desk.recent;
        app.desk.reserve = desk.reserve;
        let mut cx = TestAppContext::single();
        let state = cx.new(|_| HubState::new(app));
        let (_view, win) = cx.add_window_view(|_, cx| Probe {
            state,
            focus: DashboardFocus::new(cx),
            width: content_width(window),
            dark: true,
            renders: Rc::new(Counter::new(0)),
        });
        win.update(|w, cx| w.draw(cx).clear(cx));
        let mut get = |n: &'static str| win.debug_bounds(n).unwrap_or_else(|| panic!("{n}"));
        let right = |b: gpui::Bounds<gpui::Pixels>| f32::from(b.origin.x + b.size.width);
        let mut inner = [
            ("reserva-card", 0.0),
            ("pessoas-card", 0.0),
            ("onde-card", 0.0),
        ];
        for (n, v) in &mut inner {
            *v = right(get(n)) - card::PADDING + 0.5;
        }
        let inner_right = |card: &str| inner.iter().find(|(n, _)| *n == card).map(|(_, v)| *v);
        // O "/mes" tem a altura de linha do valor: nao fica mais alto que ele (#84).
        let sufixo = get("res-essencial-sufixo");
        assert!(
            f32::from(sufixo.size.height) <= 13.0 * 1.05 + 0.5,
            "sufixo /mes com altura de linha maior que a do valor: {sufixo:?}"
        );
        for n in ["res-saldo", "res-essencial", "res-total"] {
            assert!(
                right(get(n)) <= inner_right("reserva-card").unwrap_or(0.0),
                "{n} passa da borda da Reserva ({:?} em {:?})",
                get(n),
                get("reserva-card")
            );
        }
        for n in ["pes-pct-0", "pes-pct-1"] {
            assert!(
                right(get(n)) <= inner_right("pessoas-card").unwrap_or(0.0),
                "{n} passa da borda de Pessoas ({:?} em {:?})",
                get(n),
                get("pessoas-card")
            );
        }
        for i in ["onde-leg-0", "onde-leg-1", "onde-leg-2"] {
            assert!(
                right(get(i)) <= inner_right("onde-card").unwrap_or(0.0),
                "{i} passa da borda de Para onde foi"
            );
        }
        // A pilula da maior alta quebra a frase em vez de passar da borda do card.
        assert!(
            right(get("onde-alta")) <= inner_right("onde-card").unwrap_or(0.0),
            "a frase da alta passa da borda de Para onde foi: {:?}",
            get("onde-alta")
        );
        // Itens da mesma linha da legenda (0 e 1): o primeiro termina antes do segundo começar.
        assert!(
            right(get("onde-leg-0")) <= f32::from(get("onde-leg-1").origin.x) + 0.5,
            "a legenda 0 invade a 1: {:?} x {:?}",
            get("onde-leg-0"),
            get("onde-leg-1")
        );
    }

    /// #75: o total da rosca fica dentro do quadrado de 200 px dela (e, portanto, não cobre a
    /// legenda, que vem depois). Sem âncora o absoluto caía depois da `Donut`, ~190 px abaixo.
    #[test]
    fn total_da_rosca_fica_dentro_do_anel() {
        for cols in [3u8, 2, 1] {
            let mut cx = TestAppContext::single();
            let state = cx.new(|_| HubState::new(with_data()));
            let desk = desk_r3();
            let (_view, window) = cx.add_window_view(|_, cx| R3Probe {
                app: probe_app(),
                state,
                focus: DashboardFocus::new(cx),
                desk,
                cols,
                width: 1100.0,
            });
            window.update(|w, cx| w.draw(cx).clear(cx));
            let mut b = |n: &'static str| window.debug_bounds(n).unwrap_or_else(|| panic!("{n}"));
            let (rosca, centro, total) = (b("onde-rosca"), b("onde-centro"), b("onde-total"));
            assert_eq!(rosca.size.width, px(200.0), "{cols} colunas");
            assert_eq!(rosca.size.height, px(200.0), "{cols} colunas");
            assert_eq!(
                centro.origin, rosca.origin,
                "{cols} colunas: centro fora do anel"
            );
            assert_eq!(centro.size, rosca.size, "{cols} colunas");
            assert!(
                total.origin.x >= rosca.origin.x
                    && total.origin.y >= rosca.origin.y
                    && total.origin.x + total.size.width <= rosca.origin.x + rosca.size.width
                    && total.origin.y + total.size.height <= rosca.origin.y + rosca.size.height,
                "{cols} colunas: total {total:?} fora da rosca {rosca:?}"
            );
            // O total fica no meio do anel (centro do quadrado, com a legenda do total abaixo).
            let meio = rosca.origin.y + rosca.size.height / 2.0;
            assert!(
                (total.origin.y - meio).abs() < px(40.0),
                "{cols} colunas: total longe do meio do anel"
            );
        }
    }

    struct HeaderProbe {
        width: f32,
    }

    impl Render for HeaderProbe {
        fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
            div().w(px(self.width)).child(card_header(
                Tokens::of(true),
                Icon::Shield,
                "Reserva de emergência",
                Some(div().w(px(140.0)).h(px(24.0)).into_any_element()),
            ))
        }
    }

    /// #63/#80: título longo e selo no mesmo cabeçalho estreito não se sobrepõem.
    #[test]
    fn titulo_do_card_nao_passa_por_baixo_do_selo() {
        for width in [260.0, 300.0, 400.0] {
            let mut cx = TestAppContext::single();
            let (_view, window) = cx.add_window_view(|_, _| HeaderProbe { width });
            window.update(|w, cx| w.draw(cx).clear(cx));
            let titulo = window.debug_bounds("cab-titulo").expect("titulo");
            let selo = window.debug_bounds("cab-direita").expect("selo");
            // Lado a lado o título termina antes do selo; se não cabem juntos (#80) o selo
            // desce para a linha de baixo. Nos dois casos as caixas não se cruzam.
            let ao_lado = titulo.origin.x + titulo.size.width <= selo.origin.x + px(0.5);
            let abaixo = titulo.origin.y + titulo.size.height <= selo.origin.y + px(0.5);
            assert!(ao_lado || abaixo, "{width}: {titulo:?} invade {selo:?}");
            assert!(
                f32::from(selo.size.width) >= 139.5,
                "{width}: selo encolheu"
            );
        }
    }

    struct ShortHeaderProbe {
        width: f32,
        title: &'static str,
    }

    impl Render for ShortHeaderProbe {
        fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
            div().w(px(self.width)).child(card_header(
                Tokens::of(true),
                Icon::Shield,
                self.title,
                Some(div().w(px(110.0)).h(px(24.0)).into_any_element()),
            ))
        }
    }

    /// #80: título curto ("Reserva", "O que vem") não vira "Rese…" ao lado do selo num card
    /// estreito (3 colunas a 1180 px: ~233 px úteis): o selo desce e o título fica inteiro.
    #[test]
    fn titulo_curto_nao_vira_reticencias_ao_lado_do_selo() {
        // NoopTextSystem: 0,6em por caractere (15 px de fonte).
        for (title, width) in [("Reserva", 233.0), ("O que vem", 233.0), ("Reserva", 180.0)] {
            let mut cx = TestAppContext::single();
            let (_view, window) = cx.add_window_view(|_, _| ShortHeaderProbe { width, title });
            window.update(|w, cx| w.draw(cx).clear(cx));
            let titulo = window.debug_bounds("cab-titulo").expect("titulo");
            let inteiro = title.chars().count() as f32 * 9.0;
            assert!(
                f32::from(titulo.size.width) >= inteiro - 0.5,
                "{title} a {width}: cortado ({titulo:?}, texto {inteiro})"
            );
        }
    }

    /// "parcela 12 de 48" nunca pode ser cortada ("parcela 12 de 4" é outro número): com forma
    /// de pagamento longa e valor grande, o bloco da recorrência tem a largura do texto inteiro
    /// e fica dentro da coluna do card; quem cede é a forma (reticências). Monta o card, e não
    /// a tela toda, porque a grade fica abaixo da dobra da janela de teste e o gpui não pinta
    /// (nem registra a caixa de) o que está fora dela.
    #[test]
    fn parcela_nao_e_cortada_no_o_que_vem() {
        let texto = "parcela 12 de 48";
        let up = DeskUpcoming {
            title: "O que vem".into(),
            window: "Próximos 15 dias".into(),
            caption: "previstos em 1 conta".into(),
            items: vec![DeskDue {
                day: "27".into(),
                month: "dez".into(),
                title: "Notebook".into(),
                detail: "Cartao de credito com um nome absurdamente longo para caber".into(),
                recurrence: Some(texto.into()),
                installment: true,
                amount: "R$ 1.234.567.890,12".into(),
                in_days: "em 3 dias".into(),
                invoice: false,
            }],
            ..DeskUpcoming::default()
        };
        // NoopTextSystem: 0,6em por caractere, 7,2px a 12px.
        let inteira = texto.chars().count() as f32 * 7.2;
        let medir = |width: f32| {
            let mut cx = TestAppContext::single();
            let up = up.clone();
            let (_view, window) = cx.add_window_view(|_, _| CardProbe { up, width });
            window.update(|w, cx| w.draw(cx).clear(cx));
            let rec = window.debug_bounds("vem-recorrencia").expect("recorrencia");
            let col = window.debug_bounds("vem-coluna").expect("coluna");
            let forma = window.debug_bounds("vem-forma").expect("forma");
            (rec, col, forma)
        };
        // Cabe: o bloco tem o texto inteiro, desce para a linha de baixo (a forma ocupa a de
        // cima) e fica dentro da coluna.
        let (rec, col, forma) = medir(420.0);
        assert!(
            f32::from(rec.size.width) >= inteira - 0.5,
            "cortada: {rec:?}"
        );
        assert!(rec.origin.y >= forma.origin.y + forma.size.height);
        assert!(rec.origin.x + rec.size.width <= col.origin.x + col.size.width + px(0.5));
        assert!(forma.size.width <= col.size.width + px(0.5));
        // Nem ela cabe (coluna < texto): quebra por palavra em vez de ser cortada ou vazar.
        let (rec, col, _) = medir(380.0);
        assert!(
            f32::from(col.size.width) < inteira,
            "cenario nao aperta: {col:?}"
        );
        assert!(rec.origin.x + rec.size.width <= col.origin.x + col.size.width + px(0.5));
        assert!(
            f32::from(rec.size.height) > 19.5 * 1.5,
            "nao quebrou: {rec:?}"
        );
    }

    /// Caso feliz: forma curta e coluna larga, a forma e a parcela dividem a mesma linha.
    #[test]
    fn parcela_fica_ao_lado_da_forma_quando_cabe() {
        let texto = "parcela 2 de 10";
        let up = DeskUpcoming {
            title: "O que vem".into(),
            window: "Próximos 15 dias".into(),
            caption: "previstos em 1 conta".into(),
            items: vec![DeskDue {
                day: "27".into(),
                month: "dez".into(),
                title: "Notebook".into(),
                detail: "Pix".into(),
                recurrence: Some(texto.into()),
                installment: true,
                amount: "R$ 100,00".into(),
                in_days: "em 3 dias".into(),
                invoice: false,
            }],
            ..DeskUpcoming::default()
        };
        let mut cx = TestAppContext::single();
        let (_view, window) = cx.add_window_view(|_, _| CardProbe { up, width: 600.0 });
        window.update(|w, cx| w.draw(cx).clear(cx));
        let rec = window.debug_bounds("vem-recorrencia").expect("recorrencia");
        let forma = window.debug_bounds("vem-forma").expect("forma");
        let col = window.debug_bounds("vem-coluna").expect("coluna");
        assert_eq!(rec.origin.y, forma.origin.y, "desceu sem precisar");
        assert!(rec.origin.x >= forma.origin.x + forma.size.width);
        assert!(f32::from(rec.size.width) >= texto.chars().count() as f32 * 7.2 - 0.5);
        assert!(rec.origin.x + rec.size.width <= col.origin.x + col.size.width + px(0.5));
    }

    const WIDTHS: [f32; 3] = [760.0, 1100.0, 1440.0];

    #[test]
    fn escolha_do_estado_de_chegada() {
        let ana = || vec![device("A", false)];
        let synced = || vec![device("A", true)];
        let at = |app: &Model| screen_arrival(app, app.desk.has_data);
        assert_eq!(at(&arriving(Status::Starting, vec![])), Arrival::Opening);
        assert_eq!(at(&arriving(Status::Running, vec![])), Arrival::FirstUse);
        assert!(matches!(
            at(&arriving(Status::Running, ana())),
            Arrival::Waiting(_)
        ));
        assert_eq!(at(&arriving(Status::Running, synced())), Arrival::Empty);
        assert_eq!(at(&arriving(Status::Stopping, vec![])), Arrival::Empty);
        assert_eq!(at(&with_data()), Arrival::Data);
    }

    /// "Ainda sem sync" e "Aguardando o primeiro sync" só quando nenhum aparelho ativo
    /// sincronizou e o hub está vazio; `Arrival::Empty` também sai depois de um sync.
    #[test]
    fn so_diz_que_nao_sincronizou_quando_nao_sincronizou() {
        assert!(never_synced(&arriving(Status::Running, vec![])));
        assert!(never_synced(&arriving(
            Status::Running,
            vec![device("A", false)]
        )));
        assert!(never_synced(&arriving(Status::Stopping, vec![])));
        assert!(!never_synced(&arriving(
            Status::Running,
            vec![device("A", true)]
        )));
        assert!(!never_synced(&with_data()));
    }

    /// Quem decide "vazio ou dados" é o dataset que o desk desenha (a conta pessoal), não o
    /// `GrafiteView` da conta escolhida na Análise.
    #[test]
    fn tem_dados_vem_do_desk() {
        let app = with_data();
        assert!(app.desk.has_data);
        let mut empty = with_data();
        empty.desk.has_data = false;
        // Mesmo com o `GrafiteView` cheio, o desk vazio decide o estado.
        assert!(!empty.dashboard.is_empty);
        assert_ne!(screen_arrival(&empty, empty.desk.has_data), Arrival::Data);
    }

    #[test]
    fn monta_com_dados_em_todas_as_larguras_e_temas() {
        for width in WIDTHS {
            mount(with_data(), width, true);
            mount(with_data(), width, false);
        }
    }

    #[test]
    fn monta_abrindo_em_todas_as_larguras() {
        for width in WIDTHS {
            mount(arriving(Status::Starting, vec![]), width, true);
        }
    }

    #[test]
    fn monta_primeiro_uso_e_espera_em_todas_as_larguras() {
        for width in WIDTHS {
            mount(arriving(Status::Running, vec![]), width, true);
            mount(arriving(Status::NoNetwork, vec![]), width, true);
            mount(
                arriving(Status::NoNetwork, vec![device("A", false)]),
                width,
                false,
            );
        }
    }

    #[test]
    fn monta_vazio_com_e_sem_sync_em_todas_as_larguras() {
        for width in WIDTHS {
            mount(arriving(Status::Stopping, vec![]), width, true);
            mount(
                arriving(Status::Running, vec![device("A", true)]),
                width,
                false,
            );
        }
    }

    #[test]
    fn colunas_pela_largura_da_janela() {
        assert_eq!(columns(1440.0), 3);
        assert_eq!(columns(1180.0), 3);
        assert_eq!(columns(1179.9), 2);
        assert_eq!(columns(1100.0), 2);
        assert_eq!(columns(760.0), 2);
        assert_eq!(columns(759.9), 1);
    }

    #[test]
    fn blocos_estreitos_so_fora_das_tres_colunas() {
        assert!(!show_narrow_blocks(columns(1440.0)));
        assert!(show_narrow_blocks(columns(1100.0)));
        assert!(show_narrow_blocks(columns(700.0)));
    }

    #[test]
    fn card_largo_nunca_passa_do_numero_de_colunas() {
        assert_eq!(span(3, 2), 2);
        assert_eq!(span(2, 2), 2);
        assert_eq!(span(1, 2), 1);
    }

    #[test]
    fn fracao_vira_unidade_inteira_limitada() {
        assert_eq!(bar_units(0.0), 0);
        assert_eq!(bar_units(0.5), 500);
        assert_eq!(bar_units(1.0), SCALE);
        assert_eq!(bar_units(1.7), SCALE);
        assert_eq!(bar_units(-0.2), 0);
        assert_eq!(bar_units(0.0004), 1);
    }

    #[test]
    fn dinheiro_grande_vira_o_texto_que_o_componente_separa() {
        use crate::gui::components::money::split;
        let m = BigMoney {
            sign: "−",
            currency: "R$",
            whole: "96".into(),
            cents: ",40".into(),
        };
        let p = split(&big_text(&m));
        assert_eq!(
            (p.sign.as_str(), p.currency, p.body.as_str()),
            ("−", true, "96,40")
        );
    }

    #[test]
    fn tooltip_do_mes_so_o_ultimo_par_em_negrito() {
        let tip = DeskTip {
            title: "Outubro".into(),
            rows: ["Receitas", "Despesas", "Faltou"]
                .iter()
                .map(|l| LabeledValue {
                    label: (*l).into(),
                    value: "R$ 1,00".into(),
                })
                .collect(),
        };
        let out = tip_of(&tip);
        assert_eq!(out.title, "Outubro");
        let bold: Vec<bool> = out
            .lines
            .iter()
            .map(|l| matches!(l, Line::Pair { bold: true, .. }))
            .collect();
        assert_eq!(bold, [false, false, true]);
    }

    #[test]
    fn mes_que_nao_existia_nao_tem_barra() {
        let m = DeskMonth {
            existed: false,
            income: 0.5,
            ..DeskMonth::default()
        };
        assert_eq!(bar_month(&m).values, None);
        let m = DeskMonth {
            existed: true,
            income: 1.0,
            expense: 0.25,
            ..DeskMonth::default()
        };
        assert_eq!(bar_month(&m).values, Some((SCALE, 250)));
    }
}
