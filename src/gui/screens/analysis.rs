//! Análise (artboards Analise e AnaliseConversa, coluna esquerda): painel de achados com filtro,
//! grupos por gravidade e, ao lado, o painel do assistente (Tarefa 30).
//!
//! Os textos dos achados trazem o dinheiro já formatado e vão ao envelope do assistente; por isso
//! a tela os mascara ao desenhar (`analysis::mask`), em vez de formatar de novo.

use std::cell::{Cell, RefCell};

use gpui::{
    AnyElement, App, Div, Entity, FocusHandle, HighlightStyle, Hsla, IntoElement,
    ParentElement as _, Role, ScrollHandle, SharedString, Styled as _, StyledText, Window, div,
    prelude::*, px,
};
use gpui_component::input::TextareaState;

use super::mark;
use crate::advisor::{Finding, Severity};
use crate::assistant::view::{ConversationSummary, MessageRole, MessageView, OpenConversation};
use crate::dashboard::money::{MASK, format_brl};
use crate::gui::components::button::{Button, IconButton, Size as ButtonSize, Variant};
use crate::gui::components::card::Card;
use crate::gui::components::empty::EmptyState;
use crate::gui::components::focus;
use crate::gui::components::modal::Modal;
use crate::gui::components::progress::Progress;
use crate::gui::components::segmented::Segmented;
use crate::gui::components::text_field::{MONO, TextArea, new_area, sync_area};
use crate::gui::fonts;
use crate::gui::icons::{Icon, icon};
use crate::gui::markdown;
use crate::gui::root::{HubState, dispatch, dispatch_later};
use crate::gui::theme::Tokens;
use crate::ui_model::analysis::Tail;
use crate::ui_model::analysis::{
    self, Comparison, FILTERS, FindingFilter, comparison, destination, filter_count,
    findings_title, grouped, two_panels, value_ranges,
};
use crate::ui_model::app::{AnalysisTab, App as Model, CopyTarget, Msg, Screen};
use crate::ui_model::shell::is_rail;

/// Largura da lateral (completa e em trilho) e do respiro lateral do conteúdo, para saber se os
/// dois painéis cabem. A janela mínima (1024) dá 728 úteis.
const SIDEBAR: f32 = 264.0;
const RAIL: f32 = 76.0;
const SIDE_PADDING: f32 = 64.0;
/// Largura do painel do assistente quando os dois cabem.
const ASSISTANT_WIDTH: f32 = 400.0;
/// Espaço entre os dois painéis e respiro interno do card (`Card`, 24 de cada lado).
const PANEL_GAP: f32 = 20.0;
const CARD_INSET: f32 = 48.0;
/// Largura útil mínima do card de achados para o filtro caber inteiro (marcas, "Bons sinais" e
/// contagens de dois dígitos, com a Inter de 13 px: ~497 px). Abaixo disso o filtro usa a forma
/// compacta; com os rótulos inteiros o último item descia para uma segunda linha da pílula (#84).
const FILTER_FULL_WIDTH: f32 = 500.0;

/// Os dois painéis cabem lado a lado nesta janela?
pub fn side_by_side(window_width: f32) -> bool {
    let sidebar = if is_rail(window_width) { RAIL } else { SIDEBAR };
    two_panels(window_width - sidebar - SIDE_PADDING)
}

/// Largura útil do card de achados nesta janela: lado a lado ele divide a área com o assistente;
/// nas abas ocupa a área toda.
fn findings_inner_width(window_width: f32) -> f32 {
    let sidebar = if is_rail(window_width) { RAIL } else { SIDEBAR };
    let content = window_width - sidebar - SIDE_PADDING;
    let panel = if two_panels(content) {
        content - PANEL_GAP - ASSISTANT_WIDTH
    } else {
        content
    };
    panel - CARD_INSET
}

/// O filtro de achados usa a forma compacta (rótulo curto, sem marcas) nesta janela?
fn compact_filter(window_width: f32) -> bool {
    findings_inner_width(window_width) < FILTER_FULL_WIDTH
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
        // O GPUI nao gira div, mas o icone ja e o quadrado girado 45 graus: num quadro de 20 px
        // o lado fica perto de 13,75 px, como o losango do design.
        Severity::Attention => icon(Icon::StatusDiamond, px(size), color).into_any_element(),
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

/// Frase com os valores em destaque (peso 600, cor do texto), como a spec pede para os valores
/// de achado (os `R$` e percentuais que `value_ranges` acha).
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

/// Os `FocusHandle`s e o estado de tela do que o GPUI exige estavel entre quadros. Guardados pela
/// view raiz: um handle novo por quadro perderia o foco a cada redesenho (mesmo motivo do
/// `ShellFocus`).
pub struct AnalysisFocus {
    pub filter: Vec<FocusHandle>,
    pub tab: Vec<FocusHandle>,
    /// Campo de pergunta do chat. O modelo e o dono do texto (`App::chat_input`); o campo so o
    /// espelha (`sync_chat`).
    pub chat: Entity<TextareaState>,
    back: FocusHandle,
    new_chat: FocusHandle,
    gear: FocusHandle,
    send: FocusHandle,
    stop: FocusHandle,
    retry: FocusHandle,
    preview: FocusHandle,
    /// Um por resposta: crescem sob demanda (a conversa nao tem limite de mensagens).
    copy: RefCell<Vec<FocusHandle>>,
    /// Uma lixeira por conversa anterior (mesmo crescimento sob demanda).
    trash: RefCell<Vec<FocusHandle>>,
    converse: FocusHandle,
    to_settings: FocusHandle,
    title_gear: FocusHandle,
    delete_all: FocusHandle,
    changed_new: FocusHandle,
    /// Dialogo da previa da nuvem e seus botoes.
    pub consent: FocusHandle,
    consent_close: FocusHandle,
    consent_cancel: FocusHandle,
    consent_send: FocusHandle,
    scroll: ScrollHandle,
    /// (mensagens, resposta chegando?) do ultimo quadro: mensagem nova ou inicio da resposta levam
    /// a rolagem ao fim; os pedacos seguintes so a acompanham se a pessoa ja estava no fim,
    /// senao ela nao conseguiria subir para reler enquanto a resposta chega.
    seen: Cell<(usize, bool)>,
    consent_open: Cell<bool>,
}

impl AnalysisFocus {
    pub fn new<T: 'static>(
        state: &Entity<HubState>,
        window: &mut Window,
        cx: &mut gpui::Context<T>,
    ) -> AnalysisFocus {
        let change = state.clone();
        let submit = state.clone();
        let chat = new_area(
            window,
            cx,
            analysis::COMPOSER_PLACEHOLDER,
            // Imediato (nao `dispatch_later`): o modelo precisa ter o texto antes do proximo
            // desenho, senao o espelho `sync_chat` devolveria ao campo o valor antigo.
            move |text, cx| dispatch(&change, Msg::ChatInput(text), cx),
            move |cx| dispatch(&submit, Msg::ChatSubmit, cx),
        );
        let stop = || cx.focus_handle().tab_stop(true);
        AnalysisFocus {
            filter: (0..FILTERS.len())
                .map(|_| cx.focus_handle().tab_stop(true))
                .collect(),
            tab: (0..2).map(|_| cx.focus_handle().tab_stop(true)).collect(),
            chat,
            back: stop(),
            new_chat: stop(),
            gear: stop(),
            send: stop(),
            stop: stop(),
            retry: stop(),
            preview: stop(),
            copy: RefCell::new(Vec::new()),
            trash: RefCell::new(Vec::new()),
            converse: stop(),
            to_settings: stop(),
            title_gear: stop(),
            delete_all: stop(),
            changed_new: stop(),
            consent: cx.focus_handle(),
            consent_close: stop(),
            consent_cancel: stop(),
            consent_send: stop(),
            scroll: ScrollHandle::new(),
            seen: Cell::new((0, false)),
            consent_open: Cell::new(false),
        }
    }

    /// Devolve ao campo o texto do modelo (limpar depois de enviar, pergunta pronta de "Perguntar
    /// ao assistente"). So escreve se diferir: `set_value` recoloca o cursor.
    pub fn sync_chat(&self, text: &str, window: &mut Window, cx: &mut App) {
        sync_area(&self.chat, text, window, cx);
    }

    /// Ao abrir a previa o teclado entra nela: sem isso Tab/Enter agiriam na tela de tras (o
    /// `occlude` so barra o mouse).
    pub fn sync_consent(&self, open: bool, window: &mut Window, cx: &mut App) {
        if open && !self.consent_open.get() {
            window.focus(&self.consent, cx);
        }
        self.consent_open.set(open);
    }

    fn copy_handle(&self, i: usize, cx: &App) -> FocusHandle {
        Self::pooled(&self.copy, i, cx)
    }

    fn trash_handle(&self, i: usize, cx: &App) -> FocusHandle {
        Self::pooled(&self.trash, i, cx)
    }

    fn pooled(pool: &RefCell<Vec<FocusHandle>>, i: usize, cx: &App) -> FocusHandle {
        let mut pool = pool.borrow_mut();
        while pool.len() <= i {
            pool.push(cx.focus_handle().tab_stop(true));
        }
        pool[i].clone()
    }
}

/// A previa da nuvem esta aberta? (a raiz leva o foco do teclado para ela)
pub fn consent_open(app: &Model) -> bool {
    analysis::shown_consent(app).is_some()
}

/// Fecha o `Msg` num clique, adiado para depois do callback (regra de `dispatch_later`).
fn act(state: &Entity<HubState>, msg: Msg) -> impl Fn(&mut Window, &mut App) + 'static {
    let state = state.clone();
    move |_, cx| dispatch_later(&state, msg.clone(), cx)
}

pub fn render(
    t: &'static Tokens,
    app: &Model,
    state: &Entity<HubState>,
    focus: &AnalysisFocus,
    cx: &App,
) -> AnyElement {
    let cited = analysis::cited_findings(app);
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
        .label("Painel da análise")
        .focus_handles(focus.tab.clone())
        .on_select(move |i, _, cx| {
            let tab = if i == 0 {
                AnalysisTab::Findings
            } else {
                AnalysisTab::Chat
            };
            dispatch_later(&tab_state, Msg::AnalysisTab(tab), cx);
        });
        let body = if app.analysis_tab == AnalysisTab::Chat {
            div()
                .flex_1()
                .min_h_0()
                .child(assistant_panel(t, app, state, focus, cx))
                .into_any_element()
        } else {
            findings_panel(t, app, state, focus, &cited)
        };
        return root
            .flex_col()
            .child(div().flex().flex_none().child(seg))
            .child(body)
            .into_any_element();
    }
    root.child(findings_panel(t, app, state, focus, &cited))
        .child(
            div()
                .flex_none()
                .w(px(ASSISTANT_WIDTH))
                .h_full()
                .child(assistant_panel(t, app, state, focus, cx)),
        )
        .into_any_element()
}

// ---- painel do assistente ----

/// O cartao do painel: sem o respiro de 24 do `Card` (cada parte pinta o seu) e com os cantos
/// cortando o que rola por dentro.
fn panel_card(t: &'static Tokens) -> Card {
    Card::new(t)
        .p(px(0.0))
        .h_full()
        .w_full()
        .min_h_0()
        .overflow_hidden()
}

fn assistant_panel(
    t: &'static Tokens,
    app: &Model,
    state: &Entity<HubState>,
    focus: &AnalysisFocus,
    cx: &App,
) -> AnyElement {
    if let Some(open) = analysis::open_conversation(app) {
        return conversation_panel(t, app, state, focus, open, cx);
    }
    if analysis::assistant_off(&app.snapshot.assistant.settings) {
        return off_panel(t, state, focus);
    }
    idle_panel(t, app, state, focus, cx)
}

fn small_caps(t: &Tokens, text: &'static str) -> Div {
    div()
        .text_size(px(12.0))
        .font_weight(fonts::weight(600))
        .text_color(t.muted)
        .child(text.to_uppercase())
}

fn divider(t: &Tokens) -> Div {
    div().flex_none().h(px(1.0)).w_full().bg(t.divider)
}

fn panel_title(t: &'static Tokens, state: &Entity<HubState>, focus: &AnalysisFocus) -> Div {
    div()
        .flex()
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
                        .child(icon(Icon::Sparkle, px(16.0), t.text)),
                )
                .child(
                    div()
                        .id("assistente-titulo-1")
                        .role(Role::Heading)
                        .text_size(px(15.0))
                        .font_weight(fonts::weight(600))
                        .child("Assistente"),
                ),
        )
        .child(
            IconButton::new("assistente-configurar", Icon::Settings, t)
                .glyph_color(t.muted)
                .aria_label("Configurar assistente")
                .ring_gap(t.surface)
                .focus(&focus.title_gear)
                .on_click(act(state, Msg::ConfigureAssistant)),
        )
}

/// "Assistente desligado" (artboard Estados): nada sai deste computador.
fn off_panel(t: &'static Tokens, state: &Entity<HubState>, focus: &AnalysisFocus) -> AnyElement {
    panel_card(t)
        .child(
            div()
                .flex()
                .flex_col()
                .items_start()
                .gap(px(12.0))
                .p(px(24.0))
                .child(panel_title(t, state, focus))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(px(44.0))
                        .rounded_full()
                        .bg(t.surface_2)
                        .child(icon(Icon::Sparkle, px(20.0), t.muted)),
                )
                .child(
                    div()
                        .text_size(px(15.0))
                        .font_weight(fonts::weight(600))
                        .child(analysis::OFF_TITLE),
                )
                .child(
                    div()
                        .text_size(px(13.0))
                        .line_height(px(20.15))
                        .text_color(t.muted)
                        .child(analysis::OFF_TEXT),
                )
                .child(
                    Button::new(
                        "assistente-ir-ajustes",
                        "Ir para Ajustes",
                        Variant::Outline,
                        t,
                    )
                    .ring_gap(t.surface)
                    .focus(&focus.to_settings)
                    .on_click(act(state, Msg::SelectScreen(Screen::Settings))),
                ),
        )
        .into_any_element()
}

/// Sem conversa aberta (artboard Analise, coluna direita): onde roda, o convite, "Comece por" e
/// as conversas anteriores.
fn idle_panel(
    t: &'static Tokens,
    app: &Model,
    state: &Entity<HubState>,
    focus: &AnalysisFocus,
    cx: &App,
) -> AnyElement {
    let settings = &app.snapshot.assistant.settings;
    let mut col = div()
        .flex()
        .flex_col()
        .gap(px(16.0))
        .p(px(24.0))
        .child(panel_title(t, state, focus));
    if let Some((model, place)) = analysis::assistant_parts(settings) {
        col = col.child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.0))
                .child(
                    div()
                        .font_family(MONO)
                        .text_size(px(12.0))
                        .child(SharedString::from(model)),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .h(px(22.0))
                        .px(px(8.0))
                        .rounded_full()
                        .bg(t.surface_2)
                        .text_color(t.muted)
                        .text_size(px(12.0))
                        .child(SharedString::from(place)),
                ),
        );
    }
    col = col
        .child(
            div()
                .text_size(px(13.0))
                .line_height(px(20.15))
                .text_color(t.muted)
                .child(analysis::IDLE_TEXT),
        )
        .child(
            Button::new(
                "assistente-conversar",
                "Conversar sobre estes achados",
                Variant::Primary,
                t,
            )
            .icon(Icon::Sparkle)
            .ring_gap(t.surface)
            .focus(&focus.converse)
            .on_click(act(state, Msg::StartConversation)),
        )
        .child(div().flex().justify_center().child(link(
            t,
            "assistente-ver".into(),
            "Ver o que o assistente vê",
            Box::new(act(state, Msg::ShowEnvelope)),
        )))
        .child(divider(t))
        .child(small_caps(t, "Comece por"))
        .child(div().flex().flex_col().items_start().gap(px(8.0)).children(
            analysis::STARTERS.iter().enumerate().map(|(i, q)| {
                let st = state.clone();
                let question = (*q).to_string();
                div()
                    .id(SharedString::from(format!("comece-{i}")))
                    .role(Role::Button)
                    .tab_index(0)
                    .flex()
                    .items_center()
                    .min_h(px(36.0))
                    .px(px(14.0))
                    .py(px(6.0))
                    .rounded(px(18.0))
                    .border_1()
                    .border_color(t.divider)
                    .text_size(px(13.0))
                    .line_height(px(17.5))
                    .cursor_pointer()
                    .hover(move |s| s.bg(t.surface_2))
                    .focus_visible(focus::style(t, t.surface))
                    .on_click(move |_, _, cx| {
                        // A pergunta fica pronta no campo, sem enviar: na nuvem o envio so
                        // pode sair depois da previa aprovada.
                        dispatch_later(&st, Msg::StartConversation, cx);
                        dispatch_later(&st, Msg::ChatInput(question.clone()), cx);
                    })
                    .child(*q)
            }),
        ));
    let items = analysis::conversations_of_book(app);
    if !items.is_empty() {
        let armed = app.confirm_delete_all.is_some();
        col = col
            .child(divider(t))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
                    .child(small_caps(t, "Conversas anteriores"))
                    .child(
                        Button::new(
                            "conversas-apagar-todas",
                            analysis::delete_all_label(armed),
                            if armed {
                                Variant::DangerFilled
                            } else {
                                Variant::Danger
                            },
                            t,
                        )
                        .size(ButtonSize::Small)
                        .ring_gap(t.surface)
                        .focus(&focus.delete_all)
                        .on_click(act(state, Msg::DeleteAllConversations)),
                    ),
            )
            .child(
                div().flex().flex_col().mt(px(-6.0)).children(
                    items
                        .into_iter()
                        .enumerate()
                        .map(|(i, c)| conversation_row(t, app, state, focus, i, c, cx)),
                ),
            );
    }
    col = col.child(
        div()
            .flex()
            .gap(px(8.0))
            .text_size(px(12.0))
            .line_height(px(18.0))
            .text_color(t.muted)
            .child(div().pt(px(1.0)).child(icon(Icon::Info, px(14.0), t.muted)))
            .child(analysis::SAVED_NOTE),
    );
    panel_card(t)
        .child(
            div()
                .id("assistente-parado")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .child(col),
        )
        .into_any_element()
}

fn conversation_row(
    t: &'static Tokens,
    app: &Model,
    state: &Entity<HubState>,
    focus: &AnalysisFocus,
    i: usize,
    c: &ConversationSummary,
    cx: &App,
) -> Div {
    let open = state.clone();
    let id = c.id.clone();
    let when = crate::ui_model::time::date_time(&c.created_at, app.offset);
    div()
        .flex()
        .items_center()
        .gap(px(10.0))
        .py(px(10.0))
        .border_t_1()
        .border_color(t.divider)
        .child(
            div()
                .id(SharedString::from(format!("conversa-{i}")))
                .role(Role::Link)
                .tab_index(0)
                .flex_1()
                .min_w_0()
                .cursor_pointer()
                .rounded(px(8.0))
                .focus_visible(focus::style(t, t.surface))
                .on_click({
                    let id = id.clone();
                    move |_, _, cx| dispatch_later(&open, Msg::OpenConversation(id.clone()), cx)
                })
                .child(
                    div()
                        .font_weight(fonts::weight(500))
                        .child(SharedString::from(c.title.clone())),
                )
                .when_some(when, |d, w| {
                    d.child(
                        div()
                            .mt(px(2.0))
                            .text_size(px(12.0))
                            .text_color(t.muted)
                            .child(SharedString::from(w)),
                    )
                }),
        )
        .child(
            IconButton::new(
                SharedString::from(format!("conversa-apagar-{i}")),
                Icon::Trash,
                t,
            )
            .glyph_color(t.muted)
            .glyph_size(16.0)
            .aria_label("Apagar conversa")
            .ring_gap(t.surface)
            .focus(&focus.trash_handle(i, cx))
            .on_click(act(state, Msg::AskDeleteConversation(id))),
        )
}

/// A conversa (artboard AnaliseConversa): cabecalho, contexto, mensagens que rolam e o campo de
/// pergunta fixo no pe.
fn conversation_panel(
    t: &'static Tokens,
    app: &Model,
    state: &Entity<HubState>,
    focus: &AnalysisFocus,
    open: &OpenConversation,
    cx: &App,
) -> AnyElement {
    let view = &app.snapshot.assistant;
    let settings = &view.settings;
    let busy = view.busy;
    let awaiting = analysis::awaiting_cloud_consent(app).is_some();
    let title = open_title(app, open);

    let header = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(8.0))
        .px(px(12.0))
        .py(px(14.0))
        .border_b_1()
        .border_color(t.divider)
        .child(
            IconButton::new("conversa-voltar", Icon::ChevronLeft, t)
                .aria_label("Voltar às conversas")
                .ring_gap(t.surface)
                .focus(&focus.back)
                .on_click(act(state, Msg::CloseConversation)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .id("assistente-titulo-2")
                        .role(Role::Heading)
                        .text_size(px(15.0))
                        .font_weight(fonts::weight(600))
                        .overflow_hidden()
                        .text_ellipsis()
                        .whitespace_nowrap()
                        .child(SharedString::from(title)),
                )
                .child(
                    div()
                        .mt(px(2.0))
                        .text_size(px(12.0))
                        .text_color(t.muted)
                        .overflow_hidden()
                        .text_ellipsis()
                        .whitespace_nowrap()
                        .child(SharedString::from(analysis::chat_subtitle(settings))),
                ),
        )
        .child(
            IconButton::new("conversa-nova", Icon::Plus, t)
                .glyph_color(t.muted)
                .aria_label("Nova conversa")
                .ring_gap(t.surface)
                .focus(&focus.new_chat)
                .on_click(act(state, Msg::StartConversation)),
        )
        .child(
            IconButton::new("conversa-configurar", Icon::Settings, t)
                .glyph_color(t.muted)
                .aria_label("Configurar assistente")
                .ring_gap(t.surface)
                .focus(&focus.gear)
                .on_click(act(state, Msg::ConfigureAssistant)),
        );

    let context = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(8.0))
        .px(px(16.0))
        .py(px(10.0))
        .bg(t.surface_2)
        .text_size(px(12.0))
        .text_color(t.muted)
        .child(icon(Icon::Lock, px(14.0), t.muted))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(SharedString::from(analysis::context_line(app))),
        )
        .child(link_small(
            t,
            "conversa-ver".into(),
            "Ver",
            Box::new(act(state, Msg::ShowEnvelope)),
        ));

    // Mensagens.
    let last = open.messages.len().saturating_sub(1);
    let tail = analysis::tail(open, busy, awaiting);
    let mut list = div()
        .flex()
        .flex_col()
        .gap(px(18.0))
        .px(px(16.0))
        .py(px(18.0));
    if analysis::data_changed(app) {
        list = list.child(changed_banner(t, state, focus));
    }
    for (i, m) in open.messages.iter().enumerate() {
        list = list.child(message(t, app, state, focus, m, i, i == last, tail, cx));
    }
    let writing = match (busy, view.streaming.as_deref()) {
        (true, Some(partial)) => {
            list = list.child(streaming(t, app, partial));
            true
        }
        (true, None) => {
            list = list.child(streaming(t, app, ""));
            true
        }
        _ => false,
    };
    let seen = (open.messages.len(), writing);
    // Medido no layout do quadro anterior (o deste ainda nao existe): no fim se faltam poucos
    // pixels, ou se nada rola.
    let at_end = {
        let max = f32::from(focus.scroll.max_offset().y);
        max <= 0.0 || f32::from(focus.scroll.offset().y) <= -max + 24.0
    };
    if focus.seen.get() != seen || (writing && at_end) {
        focus.seen.set(seen);
        focus.scroll.scroll_to_bottom();
    }
    let messages = div()
        .id("conversa-mensagens")
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .track_scroll(&focus.scroll)
        .child(list);

    let foot = if awaiting {
        awaiting_foot(t, state, focus)
    } else {
        composer(t, app, state, focus)
    };
    panel_card(t)
        .child(header)
        .child(context)
        .child(messages)
        .child(foot)
        .into_any_element()
}

/// O titulo da conversa. As conversas todas se chamam "Análise de <mês>"; o do design e o da
/// pessoa, mas o nucleo so guarda esse, entao e ele que aparece.
fn open_title(app: &Model, open: &OpenConversation) -> String {
    app.snapshot
        .assistant
        .conversations
        .iter()
        .find(|c| c.id == open.id)
        .map(|c| c.title.clone())
        .unwrap_or_else(|| "Conversa".to_string())
}

fn changed_banner(t: &'static Tokens, state: &Entity<HubState>, focus: &AnalysisFocus) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(10.0))
        .p(px(12.0))
        .rounded(px(14.0))
        .bg(t.surface_2)
        .text_size(px(13.0))
        .child(icon(Icon::Warning, px(16.0), t.warning))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child("Os dados mudaram desde o início desta conversa"),
        )
        .child(
            Button::new("conversa-dados-nova", "Nova conversa", Variant::Outline, t)
                .size(ButtonSize::Small)
                .ring_gap(t.surface_2)
                .focus(&focus.changed_new)
                .on_click(act(state, Msg::StartConversation)),
        )
}

fn avatar(t: &Tokens) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(28.0))
        .rounded_full()
        .bg(t.highlight)
        .child(icon(Icon::Sparkle, px(14.0), t.on_highlight))
}

#[allow(clippy::too_many_arguments)]
fn message(
    t: &'static Tokens,
    app: &Model,
    state: &Entity<HubState>,
    focus: &AnalysisFocus,
    m: &MessageView,
    index: usize,
    is_last: bool,
    tail: Tail,
    cx: &App,
) -> AnyElement {
    let label = analysis::message_label(m.role, &m.id, app.offset);
    match m.role {
        MessageRole::User => {
            let mut col = div()
                .flex()
                .flex_col()
                .items_end()
                .gap(px(4.0))
                .child(
                    div()
                        .max_w(px(320.0))
                        .px(px(14.0))
                        .py(px(10.0))
                        .rounded(px(18.0))
                        .rounded_br(px(6.0))
                        .bg(t.surface_2)
                        .text_size(px(14.0))
                        .line_height(px(21.0))
                        .child(SharedString::from(
                            analysis::mask(app, &m.content).into_owned(),
                        )),
                )
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(t.muted)
                        .child(SharedString::from(label)),
                );
            if is_last && tail == Tail::Unanswered {
                col = col.child(retry_button(t, state, focus, "Tentar de novo"));
            }
            col.into_any_element()
        }
        MessageRole::Error => error_card(
            t,
            app,
            state,
            focus,
            &label,
            &analysis::mask(app, &m.content),
            is_last && tail == Tail::Failed,
        ),
        MessageRole::Assistant => {
            assistant_message(t, app, state, focus, m, index, &label, is_last, tail, cx)
        }
    }
}

fn retry_button(
    t: &'static Tokens,
    state: &Entity<HubState>,
    focus: &AnalysisFocus,
    label: &'static str,
) -> Button {
    Button::new("conversa-tentar", label, Variant::Outline, t)
        .size(ButtonSize::Small)
        .ring_gap(t.surface)
        .focus(&focus.retry)
        .on_click(act(state, Msg::ChatRetry))
}

/// "Não consegui falar com o OpenRouter": o texto e o erro que o nucleo guardou (rede, chave,
/// modelo), e nao uma frase fixa sobre internet, que seria falsa para uma chave recusada.
fn error_card(
    t: &'static Tokens,
    app: &Model,
    state: &Entity<HubState>,
    focus: &AnalysisFocus,
    label: &str,
    text: &str,
    with_retry: bool,
) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(px(4.0))
        .child(
            div()
                .flex()
                .flex_col()
                .items_start()
                .gap(px(12.0))
                .p(px(16.0))
                .rounded(px(18.0))
                .bg(t.surface_2)
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .size(px(44.0))
                        .rounded_full()
                        .bg(t.warning.opacity(0.14))
                        .child(icon(Icon::StatusDiamond, px(22.0), t.warning)),
                )
                .child(
                    div()
                        .text_size(px(15.0))
                        .font_weight(fonts::weight(600))
                        .child(SharedString::from(analysis::error_title(
                            &app.snapshot.assistant.settings,
                        ))),
                )
                .child(
                    div()
                        .text_size(px(13.0))
                        .line_height(px(20.15))
                        .text_color(t.muted)
                        .child(SharedString::from(text.to_string())),
                )
                .when(with_retry, |d| {
                    d.child(
                        Button::new("conversa-tentar", "Tentar de novo", Variant::Primary, t)
                            .size(ButtonSize::Large)
                            .ring_gap(t.surface_2)
                            .focus(&focus.retry)
                            .on_click(act(state, Msg::ChatRetry)),
                    )
                }),
        )
        .child(
            div()
                .text_size(px(12.0))
                .text_color(t.muted)
                .child(SharedString::from(label.to_string())),
        )
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn assistant_message(
    t: &'static Tokens,
    app: &Model,
    state: &Entity<HubState>,
    focus: &AnalysisFocus,
    m: &MessageView,
    index: usize,
    label: &str,
    is_last: bool,
    tail: Tail,
    cx: &App,
) -> AnyElement {
    let reply = analysis::masked_reply(&m.content, app.hide_values);
    let sources = analysis::reply_sources(&app.analysis.findings, &m.content);
    let mut body = div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .child(markdown::view(t, &reply));
    if !sources.is_empty() {
        body = body.child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(6.0))
                .mt(px(10.0))
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(t.muted)
                        .child("Com base em"),
                )
                .children(sources.iter().filter_map(|i| {
                    let f = app.analysis.findings.get(*i)?;
                    Some(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .h(px(26.0))
                            .px(px(10.0))
                            .rounded_full()
                            .bg(t.surface_2)
                            .text_size(px(12.0))
                            .font_weight(fonts::weight(500))
                            .child(severity_mark(t, f.severity, 12.0))
                            .child(SharedString::from(
                                analysis::mask(app, &analysis::source_label(&f.title)).into_owned(),
                            )),
                    )
                })),
        );
        // Um link por destino distinto: dois achados de Lancamentos nao viram dois links iguais.
        let mut seen: Vec<&'static str> = Vec::new();
        let mut links = div()
            .flex()
            .flex_wrap()
            .gap_x(px(16.0))
            .gap_y(px(2.0))
            .mt(px(6.0));
        for i in &sources {
            let Some(f) = app.analysis.findings.get(*i) else {
                continue;
            };
            let dest = destination(f.kind);
            if seen.contains(&dest.label) {
                continue;
            }
            seen.push(dest.label);
            links = links.child(link(
                t,
                format!("citado-{index}-{i}-ver"),
                dest.label,
                Box::new(act(state, Msg::SelectScreen(dest.screen))),
            ));
        }
        body = body.child(links);
    }
    let copied =
        app.is_copied(CopyTarget::Reply) && app.copied_reply.as_deref() == Some(m.id.as_str());
    body = body.child(
        div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .mt(px(6.0))
            .text_size(px(12.0))
            .text_color(t.muted)
            .child(SharedString::from(label.to_string()))
            .child(
                IconButton::new(
                    SharedString::from(format!("resposta-copiar-{index}")),
                    if copied { Icon::Check } else { Icon::Copy },
                    t,
                )
                .glyph_size(15.0)
                .glyph_color(t.muted)
                .box_size(28.0)
                .aria_label(if copied { "Copiado" } else { "Copiar resposta" })
                .ring_gap(t.surface)
                .focus(&focus.copy_handle(index, cx))
                .on_click(act(state, Msg::CopyReply(m.id.clone()))),
            ),
    );
    body = body.child(
        div()
            .text_size(px(11.0))
            .text_color(t.muted)
            .child(SharedString::from(analysis::reply_notes(m).join(" · "))),
    );
    if is_last && tail == Tail::Interrupted {
        body = body.child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_x(px(14.0))
                .gap_y(px(8.0))
                .mt(px(10.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .h(px(24.0))
                        .px(px(10.0))
                        .rounded_full()
                        .bg(t.surface_2)
                        .text_color(t.muted)
                        .text_size(px(12.0))
                        .font_weight(fonts::weight(600))
                        .child(analysis::INTERRUPTED_LABEL),
                )
                // Sem "Continuar" (default 6c da spec): o nucleo nao retoma de onde parou.
                .child(link_text(
                    t,
                    "conversa-gerar".into(),
                    "Gerar de novo",
                    Box::new(act(state, Msg::ChatRetry)),
                )),
        );
    }
    div()
        .flex()
        .gap(px(10.0))
        .child(avatar(t))
        .child(body)
        .into_any_element()
}

/// Resposta chegando: texto puro mascarado (o Markdown so entra quando ela termina: um numero
/// cortado entre dois pedacos nao seria reconhecido pela mascara num parse incremental) e o
/// "Escrevendo…" (ponto parado). O que pisca e o cursor " |" no fim do texto.
fn streaming(t: &'static Tokens, app: &Model, partial: &str) -> AnyElement {
    let shown = if app.hide_values {
        analysis::mask_streaming(&analysis::plain_text(partial))
    } else {
        partial.to_string()
    };
    let cursor_on = app.motion.cursor_on();
    div()
        .flex()
        .gap(px(10.0))
        .child(avatar(t))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .when(!shown.is_empty(), |d| {
                    d.child(markdown::plain_cursor(t, &shown, cursor_on))
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .text_size(px(12.0))
                        .font_weight(fonts::weight(600))
                        .text_color(t.accent)
                        .child(div().size(px(6.0)).rounded_full().bg(t.accent))
                        .child(analysis::WRITING_LABEL),
                ),
        )
        .into_any_element()
}

/// Pe da conversa de nuvem que espera aprovacao: nada saiu, e o campo de pergunta da lugar ao
/// caminho para a previa (que tambem abre sozinha ao comecar a conversa).
fn awaiting_foot(t: &'static Tokens, state: &Entity<HubState>, focus: &AnalysisFocus) -> Div {
    div()
        .flex()
        .flex_none()
        .flex_col()
        .gap(px(12.0))
        .p(px(12.0))
        .border_t_1()
        .border_color(t.divider)
        .child(
            div()
                .text_size(px(13.0))
                .line_height(px(19.5))
                .text_color(t.muted)
                .child(analysis::AWAITING_TEXT),
        )
        .child(
            div().flex().justify_end().child(
                Button::new(
                    "conversa-previa",
                    "Ver prévia e enviar",
                    Variant::Primary,
                    t,
                )
                .ring_gap(t.surface)
                .focus(&focus.preview)
                .on_click(act(state, Msg::ShowCloudPreview)),
            ),
        )
}

fn composer(
    t: &'static Tokens,
    app: &Model,
    state: &Entity<HubState>,
    focus: &AnalysisFocus,
) -> Div {
    let busy = app.snapshot.assistant.busy;
    let can_send = !busy && !app.chat_input.trim().is_empty();
    let action: AnyElement = if busy {
        Button::new("conversa-parar", "Parar", Variant::Outline, t)
            .size(ButtonSize::Small)
            .ring_gap(t.surface_2)
            .focus(&focus.stop)
            .on_click(act(state, Msg::ChatStop))
            .into_any_element()
    } else {
        Button::new("conversa-enviar", "Enviar", Variant::Primary, t)
            .size(ButtonSize::Small)
            .disabled(!can_send)
            .ring_gap(t.surface_2)
            .focus(&focus.send)
            .on_click(act(state, Msg::ChatSubmit))
            .into_any_element()
    };
    div()
        .flex()
        .flex_none()
        .flex_col()
        .gap(px(8.0))
        .p(px(12.0))
        .border_t_1()
        .border_color(t.divider)
        .child(
            div()
                .flex()
                .items_end()
                .gap(px(8.0))
                .py(px(6.0))
                .pl(px(14.0))
                .pr(px(6.0))
                .rounded(px(20.0))
                .bg(t.surface_2)
                .child(TextArea::new(&focus.chat, t).aria_label("Mensagem para o assistente"))
                .child(action),
        )
        .child(
            div()
                .px(px(4.0))
                .text_size(px(12.0))
                .line_height(px(17.4))
                .text_color(t.muted)
                .child(SharedString::from(analysis::destination_note(
                    &app.snapshot.assistant.settings,
                ))),
        )
}

/// Dialogo "Enviar para a nuvem?": o envelope **desta conversa** e as mensagens que vao no
/// pedido (o que de fato sai), modelo, retencao e o aviso de valores ocultos. Na tela o texto
/// segue o "Ocultar valores"; o que sai nunca e mascarado. Esc e o scrim so fecham; so o
/// "Cancelar" pode apagar a abertura recem-criada.
pub fn consent_dialog(
    t: &'static Tokens,
    app: &Model,
    state: &Entity<HubState>,
    focus: &AnalysisFocus,
) -> Option<AnyElement> {
    let open = analysis::shown_consent(app)?;
    let cloud = &app.snapshot.assistant.settings.cloud;
    let fact = |label: &'static str, value: String| {
        div()
            .flex()
            .gap(px(8.0))
            .text_size(px(13.0))
            .child(div().text_color(t.muted).child(label))
            .child(SharedString::from(value))
    };
    let close = state.clone();
    Some(
        Modal::new("previa-nuvem-modal", t)
            .focus(&focus.consent)
            .title(analysis::PREVIEW_TITLE)
            .reduce_motion(app.motion.reduce())
            .close_focus(&focus.consent_close)
            .on_close(move |_, cx| dispatch_later(&close, Msg::ClosePreview, cx))
            .child(
                div()
                    .text_size(px(13.0))
                    .line_height(px(19.5))
                    .text_color(t.muted)
                    .child(analysis::preview_intro(open)),
            )
            .child(
                div()
                    .id("previa-texto")
                    .h(px(220.0))
                    .overflow_y_scroll()
                    .p(px(12.0))
                    .rounded(px(12.0))
                    .bg(t.surface_2)
                    .text_size(px(12.0))
                    .line_height(px(18.0))
                    .child(SharedString::from(analysis::preview_shown(app, open))),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_x(px(24.0))
                    .gap_y(px(4.0))
                    .child(fact("Modelo", cloud.model.trim().to_string()))
                    .child(fact(
                        "Retenção",
                        analysis::retention_value(cloud.deny_data_collection).to_string(),
                    )),
            )
            .children(analysis::hidden_values_note(app).map(|note| {
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .text_size(px(12.0))
                    .text_color(t.muted)
                    .child(icon(Icon::Info, px(14.0), t.muted))
                    .child(note)
            }))
            .footer(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(8.0))
                    .child(
                        Button::new("previa-cancelar", "Cancelar", Variant::Ghost, t)
                            .ring_gap(t.surface)
                            .focus(&focus.consent_cancel)
                            .on_click(act(state, Msg::CancelPreview)),
                    )
                    .child(
                        Button::new("previa-enviar", analysis::PREVIEW_SEND, Variant::Primary, t)
                            .ring_gap(t.surface)
                            .focus(&focus.consent_send)
                            .on_click(act(state, Msg::ApproveCloudSend)),
                    ),
            )
            .into_any_element(),
    )
}

/// `cited`: indices (na lista inteira) dos achados que a conversa citou; a Tarefa 30 passa o
/// conjunto real, ate la a tela recebe vazio.
fn findings_panel(
    t: &'static Tokens,
    app: &Model,
    state: &Entity<HubState>,
    focus: &AnalysisFocus,
    cited: &[usize],
) -> AnyElement {
    let findings = &app.analysis.findings;
    let mut card = Card::new(t)
        .flex()
        .flex_col()
        .gap(px(6.0))
        .w_full()
        .child(header(t, app))
        .child(filter_bar(t, app, state, focus));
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
                card = card.child(finding_row(t, app, state, index, f, cited.contains(&index)));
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

fn filter_bar(
    t: &'static Tokens,
    app: &Model,
    state: &Entity<HubState>,
    focus: &AnalysisFocus,
) -> Div {
    // Janela estreita (960 px: 352 px úteis): rótulo curto e sem a marca de gravidade, para os
    // quatro itens caberem numa linha só, sem rolagem. O nome acessivel segue inteiro.
    let compact = compact_filter(app.window_size.w);
    let labels: Vec<SharedString> = FILTERS
        .iter()
        .map(|f| SharedString::from(if compact { f.short_label() } else { f.label() }))
        .collect();
    let names: Vec<SharedString> = FILTERS
        .iter()
        .map(|f| SharedString::from(f.label()))
        .collect();
    // A contagem vai em peso 600 (`.n` do design) e a marca da gravidade antes do rotulo.
    let counts: Vec<SharedString> = FILTERS
        .iter()
        .map(|f| SharedString::from(filter_count(&app.analysis.findings, *f).to_string()))
        .collect();
    let marks: Vec<Option<AnyElement>> = FILTERS
        .iter()
        .map(|f| match f {
            FindingFilter::Only(s) if !compact => Some(severity_mark(t, *s, 14.0)),
            _ => None,
        })
        .collect();
    let selected = FILTERS
        .iter()
        .position(|f| *f == app.finding_filter)
        .unwrap_or(0);
    let state = state.clone();
    mark(
        div().mt(px(10.0)).flex().w_full().min_w_0(),
        "achados-filtro-barra",
    )
    .child(
        Segmented::new("achados-filtro", labels, selected, t)
            .label("Filtrar achados")
            .names(names)
            .leading(marks)
            .suffixes(counts)
            .item_padding(if compact { 10.0 } else { 14.0 })
            .fit()
            .focus_handles(focus.filter.clone())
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
        // O design usa letter-spacing de .06em aqui; o GPUI 0.3.14 nao tem espacamento entre
        // letras em `TextStyle`, entao o titulo sai so em caixa alta, sem o tracking.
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

/// Link de texto sem seta (o "Ver" do contexto e o "Gerar de novo"): so o que e acao.
fn link_text(t: &'static Tokens, id: String, label: &str, on: LinkAction) -> impl IntoElement {
    link_sized(t, id, label, 13.0, on)
}

fn link_small(t: &'static Tokens, id: String, label: &str, on: LinkAction) -> impl IntoElement {
    link_sized(t, id, label, 12.0, on)
}

fn link_sized(
    t: &'static Tokens,
    id: String,
    label: &str,
    size: f32,
    on: LinkAction,
) -> impl IntoElement {
    div()
        .id(SharedString::from(id))
        .role(Role::Link)
        .tab_index(0)
        .flex_none()
        .rounded_full()
        .text_size(px(size))
        .font_weight(fonts::weight(600))
        .text_color(t.accent)
        .cursor_pointer()
        .focus_visible(focus::style(t, t.surface))
        .on_click(move |_, window, cx| on(window, cx))
        .child(SharedString::from(label.to_string()))
}

fn finding_row(
    t: &'static Tokens,
    app: &Model,
    state: &Entity<HubState>,
    index: usize,
    f: &Finding,
    cited: bool,
) -> Div {
    let title = div()
        .text_size(px(15.0))
        .font_weight(fonts::weight(600))
        .child(SharedString::from(
            analysis::mask(app, &f.title).into_owned(),
        ));
    let title_row = if cited {
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_x(px(12.0))
            .gap_y(px(6.0))
            .child(title)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(6.0))
                    .h(px(24.0))
                    .px(px(10.0))
                    .rounded_full()
                    .bg(t.highlight)
                    .text_color(t.on_highlight)
                    .text_size(px(12.0))
                    .font_weight(fonts::weight(600))
                    .child(icon(Icon::Sparkle, px(12.0), t.on_highlight))
                    .child("Citado na conversa"),
            )
    } else {
        div().child(title)
    };
    let mut body = div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .child(title_row)
        .child(
            div()
                .mt(px(4.0))
                .text_size(px(13.0))
                .line_height(px(19.5))
                .text_color(t.muted)
                .child(rich(t, analysis::mask(app, &f.detail).into_owned())),
        );
    // A acao e um segundo paragrafo, na cor do texto (no design nao e `muted`).
    if let Some(action) = &f.action {
        body = body.child(
            div()
                .mt(px(6.0))
                .text_size(px(13.0))
                .line_height(px(19.5))
                .text_color(t.text)
                .child(rich(t, analysis::mask(app, action).into_owned())),
        );
    }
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
    let mark = div()
        .flex_none()
        .mt(px(1.0))
        .child(severity_mark(t, f.severity, 20.0));
    if cited {
        // Estado "Citado na conversa" (AnaliseConversa): fundo a900, anel de 1 px no accent a 45%
        // e o chip da cor de destaque a direita do titulo.
        return div()
            .flex()
            .gap(px(14.0))
            .mx(px(-14.0))
            .my(px(6.0))
            .p(px(13.0))
            .rounded(px(16.0))
            .bg(t.accent_900)
            .border_1()
            .border_color(t.accent.opacity(0.45))
            .child(mark)
            .child(body);
    }
    div()
        .flex()
        .gap(px(14.0))
        .py(px(16.0))
        .border_t_1()
        .border_color(t.divider)
        .child(mark)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::advisor::{Figure, FindingKind};
    use crate::assistant::view::MessageRole;
    use crate::hub::snapshot::Snapshot;
    use crate::ui_model::app::Screen;
    use crate::ui_model::app::tests::app_with;
    use crate::ui_model::window::Size as WinSize;
    use gpui::{Render, TestAppContext};

    struct Probe {
        state: Entity<HubState>,
        dark: bool,
        cited: Vec<usize>,
        focus: AnalysisFocus,
    }

    impl Render for Probe {
        fn render(&mut self, _: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
            let app_cx: &App = cx;
            let app = &self.state.read(cx).app;
            let t = Tokens::of(self.dark);
            let body = if self.cited.is_empty() {
                render(t, app, &self.state, &self.focus, app_cx)
            } else {
                findings_panel(t, app, &self.state, &self.focus, &self.cited)
            };
            div()
                .relative()
                .w(px(1400.0))
                .h(px(900.0))
                .flex()
                .flex_col()
                .child(body)
                .children(consent_dialog(t, app, &self.state, &self.focus))
        }
    }

    fn finding(
        severity: Severity,
        kind: FindingKind,
        action: Option<&str>,
        figures: Vec<Figure>,
    ) -> Finding {
        Finding {
            kind,
            severity,
            title: format!("Achado {severity:?}"),
            detail: "Gasto de R$ 864,95 para uma meta de R$ 800,00.".into(),
            action: action.map(Into::into),
            figures,
            impact_minor: 0,
        }
    }

    fn all_kinds() -> Vec<Finding> {
        vec![
            finding(
                Severity::Alert,
                FindingKind::Budget,
                Some("Revise a meta de R$ 800,00."),
                vec![
                    Figure::money("Meta", 80_000),
                    Figure::money("Gasto", 86_495),
                ],
            ),
            finding(
                Severity::Attention,
                FindingKind::Pace,
                None,
                vec![
                    Figure::money("Real", 120_000),
                    Figure::money("Normal", 100_000),
                ],
            ),
            finding(Severity::GoodSign, FindingKind::Emergency, None, Vec::new()),
        ]
    }

    fn mount(
        findings: Vec<Finding>,
        filter: FindingFilter,
        hide: bool,
        tab: AnalysisTab,
        cited: Vec<usize>,
        dark: bool,
        width: f32,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _rx, _tx) = app_with(Snapshot::default(), dir.path().to_path_buf());
        app.screen = Screen::Analysis;
        app.window_size = WinSize::new(width, 900.0);
        app.analysis.findings = findings;
        app.finding_filter = filter;
        app.hide_values = hide;
        app.analysis_tab = tab;
        let mut cx = TestAppContext::single();
        let state = cx.new(|_| HubState::new(app));
        let (_view, window) = cx.add_window_view(|window, cx| Probe {
            focus: AnalysisFocus::new(&state, window, cx),
            state,
            dark,
            cited,
        });
        window.update(|w, cx| w.draw(cx).clear(cx));
    }

    struct FilterProbe {
        state: Entity<HubState>,
        focus: AnalysisFocus,
        width: f32,
    }

    impl Render for FilterProbe {
        fn render(&mut self, _: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
            let app = &self.state.read(cx).app;
            div().w(px(self.width)).child(filter_bar(
                Tokens::of(true),
                app,
                &self.state,
                &self.focus,
            ))
        }
    }

    fn filter_bounds(window_width: f32, findings: Vec<Finding>) -> gpui::Bounds<gpui::Pixels> {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _rx, _tx) = app_with(Snapshot::default(), dir.path().to_path_buf());
        app.screen = Screen::Analysis;
        app.window_size = WinSize::new(window_width, 640.0);
        app.analysis.findings = findings;
        let inner = findings_inner_width(window_width);
        let mut cx = TestAppContext::single();
        let state = cx.new(|_| HubState::new(app));
        let (_view, window) = cx.add_window_view(|window, cx| FilterProbe {
            focus: AnalysisFocus::new(&state, window, cx),
            state,
            width: inner,
        });
        window.update(|w, cx| w.draw(cx).clear(cx));
        window.debug_bounds("achados-filtro-barra").expect("barra")
    }

    /// #84 item 12: a 960 px o filtro cabe numa linha so (36 de item + 8 de respiro), sem "Bons sinais 1" descer para uma segunda linha dentro da pilula.
    #[test]
    fn filtro_de_achados_cabe_numa_linha_em_960() {
        assert_eq!(findings_inner_width(960.0), 352.0);
        assert!(compact_filter(960.0));
        let mut findings = all_kinds();
        // Contagens de dois digitos nao mudam o resultado.
        findings.extend(all_kinds().into_iter().cycle().take(12));
        for list in [all_kinds(), findings] {
            let bar = filter_bounds(960.0, list);
            assert!(
                f32::from(bar.size.height) <= 36.0 + 8.0 + 0.5,
                "o filtro quebrou em duas linhas: {bar:?}"
            );
        }
    }

    #[test]
    fn filtro_usa_rotulos_inteiros_so_quando_cabem() {
        // 1024 sem lateral em trilho: abas, painel inteiro; 1440: lado a lado e largo.
        assert!(!compact_filter(1024.0));
        assert!(!compact_filter(1440.0));
        // 1180 e 1280 dividem a area com o assistente e ficam estreitos.
        assert!(compact_filter(1180.0));
        assert!(compact_filter(1280.0));
        assert_eq!(
            FindingFilter::Only(Severity::GoodSign).short_label(),
            "Bons"
        );
        assert_eq!(
            FindingFilter::Only(Severity::GoodSign).label(),
            "Bons sinais"
        );
        assert_eq!(FindingFilter::All.short_label(), "Todos");
    }

    #[test]
    fn monta_a_analise_nos_dois_temas_larguras_e_estados() {
        for dark in [true, false] {
            // Lado a lado e estreita (abas Achados e Conversa).
            for width in [1400.0, 1024.0, 760.0] {
                for tab in [AnalysisTab::Findings, AnalysisTab::Chat] {
                    mount(
                        all_kinds(),
                        FindingFilter::All,
                        false,
                        tab,
                        Vec::new(),
                        dark,
                        width,
                    );
                }
            }
            // Lista vazia: "Nada a apontar".
            mount(
                Vec::new(),
                FindingFilter::All,
                false,
                AnalysisTab::Findings,
                Vec::new(),
                dark,
                1400.0,
            );
            // Filtro sem nenhum achado: "Nenhum achado neste filtro.".
            mount(
                vec![finding(
                    Severity::Alert,
                    FindingKind::Emergency,
                    None,
                    Vec::new(),
                )],
                FindingFilter::Only(Severity::GoodSign),
                false,
                AnalysisTab::Findings,
                Vec::new(),
                dark,
                1400.0,
            );
            // Ocultar valores: frase, acao e barras mascaradas; cada filtro de gravidade.
            for filter in FILTERS {
                mount(
                    all_kinds(),
                    filter,
                    true,
                    AnalysisTab::Findings,
                    Vec::new(),
                    dark,
                    1400.0,
                );
            }
            // Achado citado na conversa.
            mount(
                all_kinds(),
                FindingFilter::All,
                false,
                AnalysisTab::Findings,
                vec![0, 2],
                dark,
                1400.0,
            );
        }
    }

    fn chat_message(role: MessageRole, content: &str, interrupted: bool) -> MessageView {
        MessageView {
            id: ulid::Ulid::generate().to_string(),
            role,
            content: content.into(),
            sent_to_cloud: role == MessageRole::Assistant,
            deny_data_collection: Some(true),
            provider: None,
            model: Some("deepseek/deepseek-v4.1-flash".into()),
            tokens_in: Some(1200),
            tokens_out: Some(300),
            interrupted,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn mount_chat(
        messages: Vec<MessageView>,
        busy: bool,
        streaming: Option<&str>,
        provider: crate::assistant::settings::ProviderChoice,
        consent: bool,
        hide: bool,
        dark: bool,
        width: f32,
    ) {
        use crate::assistant::view::AssistantView;
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _rx, _tx) = app_with(Snapshot::default(), dir.path().to_path_buf());
        app.screen = Screen::Analysis;
        app.window_size = WinSize::new(width, 900.0);
        app.analysis_tab = AnalysisTab::Chat;
        app.hide_values = hide;
        app.analysis.findings = all_kinds();
        let mut view = AssistantView::default();
        view.settings.provider = provider;
        view.settings.cloud.enabled = true;
        view.settings.cloud.model = "deepseek/deepseek-v4.1-flash".into();
        view.settings.local.model = Some("llama3.1:8b".into());
        view.busy = busy;
        view.streaming = streaming.map(Into::into);
        view.conversations = vec![ConversationSummary {
            id: "C1".into(),
            book: app.book,
            title: "Análise de novembro 2026".into(),
            created_at: "2026-11-27T15:31:00Z".into(),
        }];
        if !messages.is_empty() {
            view.open = Some(OpenConversation {
                id: "C1".into(),
                book: app.book,
                envelope: "resumo".into(),
                messages,
                needs_cloud_consent: consent,
            });
        }
        app.snapshot.assistant = view;
        app.envelope_now = "outro resumo".into();
        if consent {
            app.consent_preview = Some("C1".into());
        }
        let mut cx = TestAppContext::single();
        let state = cx.new(|_| HubState::new(app));
        let (_view, window) = cx.add_window_view(|window, cx| Probe {
            focus: AnalysisFocus::new(&state, window, cx),
            state,
            dark,
            cited: vec![0],
        });
        window.update(|w, cx| w.draw(cx).clear(cx));
    }

    #[test]
    fn monta_o_painel_do_assistente_em_todos_os_estados() {
        use crate::assistant::settings::ProviderChoice::{Cloud, Local, None as Off};
        let reply = "# Resumo

- **Lazer:** R$ 864,95 para R$ 800,00
- [x] ok

`x` e *y*

                     | a | b |
|---|---|
| 1 | 2 |";
        let talk = |extra: Vec<MessageView>| {
            let mut m = vec![
                chat_message(MessageRole::User, "Por que Lazer estourou?", false),
                chat_message(MessageRole::Assistant, reply, false),
            ];
            m.extend(extra);
            m
        };
        for dark in [true, false] {
            for width in [1400.0, 760.0] {
                // Parado, com conversas anteriores; e desligado.
                mount_chat(Vec::new(), false, None, Cloud, false, false, dark, width);
                mount_chat(Vec::new(), false, None, Local, false, true, dark, width);
                mount_chat(Vec::new(), false, None, Off, false, false, dark, width);
                // Conversa pronta, com e sem "Ocultar valores".
                for hide in [false, true] {
                    mount_chat(
                        talk(Vec::new()),
                        false,
                        None,
                        Cloud,
                        false,
                        hide,
                        dark,
                        width,
                    );
                }
                // Resposta chegando, vazia e com texto.
                mount_chat(
                    talk(Vec::new()),
                    true,
                    None,
                    Cloud,
                    false,
                    false,
                    dark,
                    width,
                );
                mount_chat(
                    talk(Vec::new()),
                    true,
                    Some("R$ 1.234"),
                    Cloud,
                    false,
                    true,
                    dark,
                    width,
                );
                // Falha, pergunta sem resposta e resposta interrompida.
                mount_chat(
                    talk(vec![chat_message(MessageRole::Error, "sem rede", false)]),
                    false,
                    None,
                    Cloud,
                    false,
                    false,
                    dark,
                    width,
                );
                mount_chat(
                    vec![chat_message(MessageRole::User, "oi", false)],
                    false,
                    None,
                    Local,
                    false,
                    false,
                    dark,
                    width,
                );
                mount_chat(
                    vec![
                        chat_message(MessageRole::User, "oi", false),
                        chat_message(MessageRole::Assistant, "Em 24 meses", true),
                    ],
                    false,
                    None,
                    Cloud,
                    false,
                    false,
                    dark,
                    width,
                );
            }
            // Nuvem esperando a previa: rodape com o botao e o dialogo aberto.
            mount_chat(
                vec![chat_message(
                    MessageRole::User,
                    "Onde dá para melhorar?",
                    false,
                )],
                false,
                None,
                Cloud,
                true,
                true,
                dark,
                1400.0,
            );
        }
    }

    #[test]
    fn achados_de_cada_gravidade_trazem_comparacao_quando_o_tipo_pede() {
        let list = all_kinds();
        assert!(comparison(&list[0]).is_some());
        assert!(comparison(&list[1]).is_some());
        assert!(comparison(&list[2]).is_none());
    }
}
