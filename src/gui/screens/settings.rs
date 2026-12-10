//! Ajustes (artboard Ajustes): Aparência, Privacidade, Inicialização e Assistente numa coluna de
//! cards, e Sobre e "O que sai deste computador" ao lado (largura de 3 colunas) ou embaixo.
//!
//! Tudo que é texto ou decisão vem de `ui_model::settings`; aqui só se desenha. Nada aqui vai
//! para o banco de sync nem para os celulares: são preferências deste computador.

use std::sync::OnceLock;

use gpui::{
    AnyElement, App, ClickEvent, Div, ElementId, Entity, FocusHandle, IntoElement,
    ParentElement as _, SharedString, Styled as _, div, prelude::*, px, relative,
};

use super::dashboard::{card_header, columns};
use super::mark;
use crate::config::{self, ThemeMode};
use crate::gui::components::button::{Button, Size, Variant};
use crate::gui::components::card::Card;
use crate::gui::components::focus;
use crate::gui::components::segmented::Segmented;
use crate::gui::components::switch::Switch;
use crate::gui::components::text_field::MONO as TEXT_MONO;
use crate::gui::fonts;
use crate::gui::icons::{Icon, icon};
use crate::gui::root::{HubState, dispatch_later};
use crate::gui::theme::Tokens;
use crate::ui_model::analysis::delete_all_label;
use crate::ui_model::app::{App as Model, CopyTarget, Msg, Screen};
use crate::ui_model::settings::{
    FolderTarget, UpdateAction, about_lines, assistant_parts, conversations_line, installed_on,
    leave_lines, path_segments, saved_conversations, sent_line, update_row, version_label,
};

/// Handles de foco, na ordem de leitura. Um por controle: o Tab percorre a tela.
const HANDLES: usize = 18;

pub struct SettingsFocus {
    h: Vec<FocusHandle>,
}

impl SettingsFocus {
    pub fn new<T: 'static>(cx: &mut gpui::Context<T>) -> SettingsFocus {
        SettingsFocus {
            h: (0..HANDLES)
                .map(|_| cx.focus_handle().tab_stop(true))
                .collect(),
        }
    }
}

// Posição de cada controle em `SettingsFocus::h` (0..=2 é o segmentado do tema).
const H_THEME: usize = 0;
const H_MOTION: usize = 3;
const H_HIDE: usize = 4;
const H_AUTOSTART: usize = 5;
const H_CONFIGURE: usize = 6;
const H_SEEN: usize = 7;
const H_DELETE_ALL: usize = 8;
const H_RELEASES: usize = 9;
const H_COPY_DATA: usize = 10;
const H_OPEN_DATA: usize = 11;
const H_COPY_LOGS: usize = 12;
const H_OPEN_LOGS: usize = 13;
const H_COPY_URL: usize = 14;
const H_ENVELOPE: usize = 15;
const H_AUTO_UPDATE: usize = 16;
const H_UPDATE_ACTION: usize = 17;

/// `(coluna inicial, final, linha)` da grade: com 3 colunas os cards de preferência ocupam duas
/// e a pilha Sobre + Saída a terceira; com menos, tudo empilha.
pub fn cell(columns: u8, right: bool) -> (i16, i16, i16) {
    match (columns >= 3, right) {
        (true, false) => (1, 3, 1),
        (true, true) => (3, 4, 1),
        (false, false) => (1, 2, 1),
        (false, true) => (1, 2, 2),
    }
}

/// Data de "instalada em", lida uma vez: o mtime do executável não muda durante a sessão e ler
/// o disco a cada quadro seria custo à toa.
fn installed(app: &Model) -> Option<&'static str> {
    static INSTALLED: OnceLock<Option<String>> = OnceLock::new();
    INSTALLED
        .get_or_init(|| {
            std::env::current_exe()
                .ok()
                .and_then(|p| installed_on(&p, app.offset))
        })
        .as_deref()
}

pub fn render(
    t: &'static Tokens,
    app: &Model,
    state: &Entity<HubState>,
    focus: &SettingsFocus,
) -> AnyElement {
    let cols = columns(app.window_size.w);
    let place = |el: AnyElement, right: bool| {
        let (c0, c1, row) = cell(cols, right);
        div()
            .flex()
            .flex_col()
            .min_w_0()
            .child(el)
            .col_start(c0)
            .col_end(c1)
            .row_start(row)
            .row_end(row + 1)
    };
    let left = div()
        .flex()
        .flex_col()
        .gap(px(20.0))
        .child(appearance(t, app, state, focus))
        .child(privacy(t, app, state, focus))
        .children(startup(t, app, state, focus))
        .child(assistant(t, app, state, focus))
        .into_any_element();
    let right = div()
        .flex()
        .flex_col()
        .gap(px(20.0))
        .child(about(t, app, state, focus))
        .child(updates(t, app, state, focus))
        .child(leaves(t, app, state, focus))
        .into_any_element();
    div()
        .id("ajustes-tela")
        .grid()
        .grid_cols(if cols >= 3 { 3 } else { 1 })
        .gap(px(20.0))
        .w_full()
        .child(place(left, false))
        .child(place(right, true))
        .into_any_element()
}

// ---- peças ----

fn section(t: &'static Tokens, glyph: Icon, title: &str, rows: Vec<AnyElement>) -> Card {
    Card::new(t)
        .gap(px(6.0))
        .min_w_0()
        .child(card_header(t, glyph, title, None))
        .child(div().flex().flex_col().mt(px(6.0)).children(rows))
}

/// Texto de apoio de "Ocultar valores ao abrir". A máscara vem de `money::MASK`, a mesma que as
/// telas desenham: escrita à mão, o texto prometia 4 pontos e a tela mostrava 5 (#84).
fn hide_on_open_help() -> String {
    format!(
        "Começa com {} em todas as telas. O botão de olho no cabeçalho mostra na hora.",
        crate::dashboard::money::MASK
    )
}

fn muted_text(t: &Tokens, text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(13.0))
        .line_height(relative(1.5))
        .text_color(t.muted)
        .mt(px(3.0))
        .child(text.into())
}

/// Linha do design: título 500 e descrição 13 `muted` à esquerda, controle à direita; o controle
/// quebra para baixo quando a coluna estreita. `first` tira a divisória de cima.
fn setting_row(
    t: &Tokens,
    first: bool,
    title: &str,
    detail: Option<AnyElement>,
    control: AnyElement,
) -> AnyElement {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_x(px(24.0))
        .gap_y(px(12.0))
        .py(px(16.0))
        .when(!first, |d| d.border_t_1().border_color(t.divider))
        .child(
            div()
                .flex_grow(1.0)
                .flex_basis(px(260.0))
                .min_w_0()
                .child(
                    div()
                        .font_weight(fonts::weight(500))
                        .child(SharedString::from(title.to_string())),
                )
                .children(detail),
        )
        .child(control)
        .into_any_element()
}

fn switch(
    t: &'static Tokens,
    id: &'static str,
    on: bool,
    handle: &FocusHandle,
    state: &Entity<HubState>,
    msg: impl Fn(bool) -> Msg + 'static,
) -> AnyElement {
    let state = state.clone();
    Switch::new(id, on, t)
        .focus(handle)
        .ring_gap(t.surface)
        .on_toggle(move |next, _, cx: &mut App| dispatch_later(&state, msg(next), cx))
        .into_any_element()
}

fn outline(
    t: &'static Tokens,
    id: &'static str,
    label: &str,
    glyph: Option<Icon>,
    handle: &FocusHandle,
    state: &Entity<HubState>,
    msg: Msg,
) -> Button {
    let state = state.clone();
    let b = Button::new(id, label.to_string(), Variant::Outline, t)
        .focus(handle)
        .ring_gap(t.surface)
        .on_click(move |_, cx: &mut App| dispatch_later(&state, msg.clone(), cx));
    match glyph {
        Some(g) => b.icon(g).icon_size(15.0),
        None => b,
    }
}

// ---- cards ----

fn appearance(
    t: &'static Tokens,
    app: &Model,
    state: &Entity<HubState>,
    focus: &SettingsFocus,
) -> Card {
    let modes = [ThemeMode::Dark, ThemeMode::Light, ThemeMode::System];
    let selected = modes.iter().position(|m| *m == app.theme).unwrap_or(0);
    let pick = state.clone();
    let theme = Segmented::new(
        "ajustes-tema",
        ["Escuro", "Claro", "Sistema"]
            .into_iter()
            .map(SharedString::from)
            .collect(),
        selected,
        t,
    )
    .label("Tema")
    .focus_handles(focus.h[H_THEME..H_THEME + 3].to_vec())
    .on_select(move |i, _, cx: &mut App| {
        if let Some(mode) = modes.get(i) {
            dispatch_later(&pick, Msg::SetTheme(*mode), cx);
        }
    });
    section(
        t,
        Icon::Palette,
        "Aparência",
        vec![
            setting_row(
                t,
                true,
                "Tema",
                Some(
                    muted_text(
                        t,
                        "“Sistema” segue o tema do Windows. A barra lateral tem o mesmo atalho.",
                    )
                    .into_any_element(),
                ),
                theme.into_any_element(),
            ),
            setting_row(
                t,
                false,
                "Reduzir movimento",
                Some(
                    muted_text(
                        t,
                        "Sem animação ao abrir diálogos, nos avisos e no cursor da resposta do assistente.",
                    )
                    .into_any_element(),
                ),
                switch(
                    t,
                    "ajustes-reduzir",
                    app.motion.reduce(),
                    &focus.h[H_MOTION],
                    state,
                    |_| Msg::ToggleReduceMotion,
                ),
            ),
        ],
    )
}

fn privacy(
    t: &'static Tokens,
    app: &Model,
    state: &Entity<HubState>,
    focus: &SettingsFocus,
) -> Card {
    section(
        t,
        Icon::EyeOff,
        "Privacidade",
        vec![setting_row(
            t,
            true,
            "Ocultar valores ao abrir",
            Some(muted_text(t, hide_on_open_help()).into_any_element()),
            switch(
                t,
                "ajustes-ocultar",
                app.hide_on_open,
                &focus.h[H_HIDE],
                state,
                Msg::SetHideOnOpen,
            ),
        )],
    )
}

/// Só onde o sistema tem a opção (Windows com bandeja): sem bandeja fechar a janela desliga o
/// hub e a frase sobre o relógio seria mentira, então o card inteiro some.
fn startup(
    t: &'static Tokens,
    app: &Model,
    state: &Entity<HubState>,
    focus: &SettingsFocus,
) -> Option<Card> {
    let enabled = app.autostart?;
    let mut detail = div().child(muted_text(
        t,
        "Abre junto com o Windows, direto na bandeja, sem mostrar a janela.",
    ));
    if app.autostart_failed {
        detail = detail.child(
            div()
                .mt(px(3.0))
                .text_size(px(13.0))
                .text_color(t.danger)
                .child("Não foi possível alterar. Veja o log."),
        );
    }
    let note = div()
        .flex()
        .gap(px(10.0))
        .mt(px(6.0))
        .px(px(14.0))
        .py(px(12.0))
        .rounded(px(14.0))
        .bg(t.surface_2)
        .text_size(px(13.0))
        .line_height(relative(1.5))
        .text_color(t.muted)
        .child(div().pt(px(1.0)).child(icon(Icon::Info, px(15.0), t.text)))
        .child(div().min_w_0().child(
            "Fechar a janela não desliga o hub: ele continua na bandeja, ao lado do relógio. \
             Para desligar, use “Desligar hub” no menu do ícone.",
        ))
        .into_any_element();
    Some(section(
        t,
        Icon::Power,
        "Inicialização",
        vec![
            setting_row(
                t,
                true,
                "Iniciar com o Windows",
                Some(detail.into_any_element()),
                switch(
                    t,
                    "ajustes-autostart",
                    enabled,
                    &focus.h[H_AUTOSTART],
                    state,
                    Msg::SetAutostart,
                ),
            ),
            note,
        ],
    ))
}

fn assistant(
    t: &'static Tokens,
    app: &Model,
    state: &Entity<HubState>,
    focus: &SettingsFocus,
) -> Card {
    let settings = &app.snapshot.assistant.settings;
    let (head, model, tail) = assistant_parts(settings);
    // `div()` nasce em `Display::Block` no GPUI: sem `flex` cada pedaco iria para uma linha.
    // Cada pedaco e um item; o que nao cabe quebra inteiro para a linha de baixo.
    let summary = {
        let mut d = div()
            .flex()
            .flex_wrap()
            .items_baseline()
            .text_size(px(13.0))
            .line_height(relative(1.5))
            .text_color(t.muted)
            .mt(px(3.0))
            .child(mark(
                div().child(SharedString::from(head)),
                "ajustes-prov-nome",
            ));
        if let Some(m) = model {
            d = d.child(SharedString::from(" · ")).child(mark(
                div()
                    .text_size(px(12.0))
                    .font_family(TEXT_MONO)
                    .child(SharedString::from(m)),
                "ajustes-prov-modelo",
            ));
        }
        if !tail.is_empty() {
            d = d.child(SharedString::from(tail));
        }
        d
    };
    let n = saved_conversations(app);
    let armed = app.confirm_delete_all.is_some();
    let delete_state = state.clone();
    let delete = Button::new(
        "ajustes-apagar-todas",
        delete_all_label(armed),
        if armed {
            Variant::DangerFilled
        } else {
            Variant::DangerOutline
        },
        t,
    )
    .size(Size::Medium)
    .disabled(n == 0)
    .focus(&focus.h[H_DELETE_ALL])
    .ring_gap(t.surface)
    .on_click(move |_, cx: &mut App| {
        dispatch_later(&delete_state, Msg::DeleteAllConversations, cx)
    });
    section(
        t,
        Icon::Sparkle,
        "Assistente",
        vec![
            setting_row(
                t,
                true,
                "Provedor e modelo",
                Some(summary.into_any_element()),
                outline(
                    t,
                    "ajustes-configurar",
                    "Configurar",
                    None,
                    &focus.h[H_CONFIGURE],
                    state,
                    Msg::ConfigureAssistant,
                )
                .into_any_element(),
            ),
            setting_row(
                t,
                false,
                "O que é enviado",
                Some(muted_text(t, sent_line(settings)).into_any_element()),
                outline(
                    t,
                    "ajustes-ver-enviado",
                    "Ver",
                    Some(Icon::Eye),
                    &focus.h[H_SEEN],
                    state,
                    Msg::ShowEnvelope,
                )
                .into_any_element(),
            ),
            setting_row(
                t,
                false,
                "Conversas salvas",
                Some(muted_text(t, conversations_line(n)).into_any_element()),
                delete.into_any_element(),
            ),
        ],
    )
}

fn link(
    t: &'static Tokens,
    id: &'static str,
    label: &str,
    glyph: Icon,
    glyph_px: f32,
    handle: &FocusHandle,
    on_click: impl Fn(&mut App) + 'static,
) -> AnyElement {
    div()
        .id(ElementId::from(id))
        .flex()
        .items_center()
        .gap(px(4.0))
        .min_h(px(32.0))
        .text_size(px(13.0))
        .font_weight(fonts::weight(600))
        .text_color(t.accent)
        .cursor_pointer()
        .track_focus(handle)
        .focus_visible(focus::style(t, t.surface))
        .on_click(move |_: &ClickEvent, _, cx| on_click(cx))
        .child(SharedString::from(label.to_string()))
        .child(icon(glyph, px(glyph_px), t.accent))
        .into_any_element()
}

fn copy_icon(copied: bool) -> Icon {
    if copied { Icon::Check } else { Icon::CopyW2 }
}

fn about(t: &'static Tokens, app: &Model, state: &Entity<HubState>, focus: &SettingsFocus) -> Card {
    let lines = about_lines(&app.snapshot);
    let releases = if app.releases_open_failed {
        // O navegador não abriu: a URL com "Copiar", sem diálogo.
        let copied = app.is_copied(CopyTarget::ReleasesUrl);
        let s = state.clone();
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.0))
            .child(
                div()
                    .text_size(px(12.0))
                    .text_color(t.muted)
                    .child(config::RELEASES_URL),
            )
            .child(
                Button::new(
                    "ajustes-copiar-url",
                    if copied { "Copiado" } else { "Copiar" },
                    Variant::Outline,
                    t,
                )
                .size(Size::Small)
                .icon(copy_icon(copied))
                .focus(&focus.h[H_COPY_URL])
                .ring_gap(t.surface)
                .on_click(move |_, cx: &mut App| {
                    dispatch_later(&s, Msg::Copy(CopyTarget::ReleasesUrl), cx)
                }),
            )
            .into_any_element()
    } else {
        let s = state.clone();
        link(
            t,
            "ajustes-versoes",
            "Versões no GitHub",
            Icon::ExternalLink,
            13.0,
            &focus.h[H_RELEASES],
            move |cx| dispatch_later(&s, Msg::OpenReleases, cx),
        )
    };
    let header = div()
        .flex()
        .flex_wrap()
        .items_baseline()
        .justify_between()
        .gap(px(8.0))
        .pt(px(14.0))
        .pb(px(12.0))
        .child(
            div()
                .child(
                    div()
                        .text_size(px(20.0))
                        .font_weight(fonts::weight(600))
                        .child(SharedString::from(version_label())),
                )
                .children(installed(app).map(|d| {
                    div()
                        .mt(px(3.0))
                        .text_size(px(12.0))
                        .text_color(t.muted)
                        .child(SharedString::from(format!("instalada em {d}")))
                })),
        )
        .child(releases)
        .into_any_element();
    let dir = |label: &str,
               path: &str,
               id: &'static str,
               target: CopyTarget,
               folder: FolderTarget,
               copy_h: usize,
               open_h: usize| {
        let copied = app.is_copied(target);
        let (copy_s, open_s) = (state.clone(), state.clone());
        div()
            .py(px(14.0))
            .border_t_1()
            .border_color(t.divider)
            .child(
                div()
                    .text_size(px(13.0))
                    .text_color(t.muted)
                    .child(SharedString::from(label.to_string())),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .mt(px(4.0))
                    .font_family(TEXT_MONO)
                    .text_size(px(12.0))
                    .line_height(relative(1.5))
                    .children(
                        path_segments(path)
                            .into_iter()
                            .map(|seg| div().child(SharedString::from(seg))),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap(px(8.0))
                    .mt(px(10.0))
                    .child(
                        Button::new(
                            ElementId::from(SharedString::from(format!("{id}-copiar"))),
                            if copied { "Copiado" } else { "Copiar" },
                            Variant::Outline,
                            t,
                        )
                        .size(Size::Small)
                        .icon(copy_icon(copied))
                        .focus(&focus.h[copy_h])
                        .ring_gap(t.surface)
                        .on_click(move |_, cx: &mut App| {
                            dispatch_later(&copy_s, Msg::Copy(target), cx)
                        }),
                    )
                    .child(
                        Button::new(
                            ElementId::from(SharedString::from(format!("{id}-abrir"))),
                            "Abrir pasta",
                            Variant::Outline,
                            t,
                        )
                        .size(Size::Small)
                        .icon(Icon::Folder)
                        .focus(&focus.h[open_h])
                        .ring_gap(t.surface)
                        .on_click(move |_, cx: &mut App| {
                            dispatch_later(&open_s, Msg::OpenFolder(folder), cx)
                        }),
                    ),
            )
            .into_any_element()
    };
    Card::new(t)
        .gap(px(6.0))
        .min_w_0()
        .child(card_header(t, Icon::Info, "Sobre o HubFinance", None))
        .child(header)
        .child(dir(
            "Dados em",
            &lines.data_dir,
            "ajustes-dados",
            CopyTarget::DataDir,
            FolderTarget::Data,
            H_COPY_DATA,
            H_OPEN_DATA,
        ))
        .child(dir(
            "Logs em",
            &lines.logs_dir,
            "ajustes-logs",
            CopyTarget::LogsDir,
            FolderTarget::Logs,
            H_COPY_LOGS,
            H_OPEN_LOGS,
        ))
}

/// Seção "Atualizações" (spec §10.6): o interruptor e a linha de estado com o botão. O texto e o
/// botão vêm de `update_row`; aqui só se traduz a ação para a `Msg`.
fn updates(
    t: &'static Tokens,
    app: &Model,
    state: &Entity<HubState>,
    focus: &SettingsFocus,
) -> Card {
    let auto = app.auto_update_pref.unwrap_or(config::AUTO_UPDATE_DEFAULT);
    let (text, action) = update_row(
        &app.snapshot.update,
        auto,
        app.snapshot.update_setup.is_some(),
    );
    let control = action.map(|(label, act)| {
        let msg = match act {
            UpdateAction::Check => Msg::CheckUpdate,
            UpdateAction::Apply => Msg::ApplyUpdate,
            UpdateAction::OpenPage => match &app.snapshot.update {
                crate::hub::snapshot::UpdateStatus::Available(v) => Msg::OpenReleasePage(v.clone()),
                _ => Msg::OpenReleases,
            },
        };
        let variant = if act == UpdateAction::Apply {
            Variant::Primary
        } else {
            Variant::Outline
        };
        let s = state.clone();
        Button::new("ajustes-atualizacao-acao", label, variant, t)
            .focus(&focus.h[H_UPDATE_ACTION])
            .ring_gap(t.surface)
            .on_click(move |_, cx: &mut App| dispatch_later(&s, msg.clone(), cx))
            .into_any_element()
    });
    let status = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_x(px(24.0))
        .gap_y(px(12.0))
        .py(px(16.0))
        .border_t_1()
        .border_color(t.divider)
        .child(
            div()
                .flex_grow(1.0)
                .flex_basis(px(260.0))
                .min_w_0()
                .text_color(t.muted)
                .text_size(px(13.0))
                .line_height(relative(1.5))
                .child(SharedString::from(text)),
        )
        .children(control)
        .into_any_element();
    section(
        t,
        Icon::Info,
        "Atualizações",
        vec![
            setting_row(
                t,
                true,
                "Atualizar automaticamente",
                Some(
                    muted_text(
                        t,
                        "Procura versões novas no GitHub e instala quando o hub estiver livre. Desligado, o hub não consulta a internet para isso.",
                    )
                    .into_any_element(),
                ),
                switch(
                    t,
                    "ajustes-atualizar-auto",
                    auto,
                    &focus.h[H_AUTO_UPDATE],
                    state,
                    Msg::SetAutoUpdate,
                ),
            ),
            status,
        ],
    )
}

fn leaves(
    t: &'static Tokens,
    app: &Model,
    state: &Entity<HubState>,
    focus: &SettingsFocus,
) -> Card {
    let rows = leave_lines(&app.snapshot.assistant.settings)
        .into_iter()
        .map(|line| {
            let (bg, fg, glyph) = if line.leaves {
                (t.ok, t.bg, Icon::Check)
            } else {
                (t.surface_2, t.muted, Icon::Close)
            };
            div()
                .flex()
                .gap(px(12.0))
                .py(px(12.0))
                .border_t_1()
                .border_color(t.divider)
                .child(
                    div().h(px(20.0)).flex().items_center().child(
                        div()
                            .size(px(18.0))
                            .flex_none()
                            .rounded_full()
                            .bg(bg)
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon(glyph, px(11.0), fg)),
                    ),
                )
                .child(
                    div()
                        .min_w_0()
                        .child(div().font_weight(fonts::weight(500)).child(line.title))
                        .child(muted_text(t, line.text).mt(px(2.0))),
                )
        });
    let s = state.clone();
    Card::new(t)
        .gap(px(6.0))
        .min_w_0()
        .child(card_header(
            t,
            Icon::Lock,
            "O que sai deste computador",
            None,
        ))
        .child(div().flex().flex_col().mt(px(6.0)).children(rows))
        .child(div().pt(px(4.0)).child(link(
            t,
            "ajustes-ver-assistente",
            "Ver o que o assistente vê",
            Icon::ChevronRight,
            14.0,
            &focus.h[H_ENVELOPE],
            move |cx| dispatch_later(&s, Msg::ShowEnvelope, cx),
        )))
}

/// A tela só se desenha quando a `Screen` é esta; exposta para a raiz não repetir o literal.
pub fn is_active(app: &Model) -> bool {
    app.screen == Screen::Settings
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texto_de_ocultar_ao_abrir_mostra_a_mascara_de_verdade() {
        let text = hide_on_open_help();
        assert!(
            text.starts_with("Começa com R$ ••••• em todas as telas."),
            "{text}"
        );
        // A mascara do texto e a que o formatador usa: cinco pontos, nao quatro.
        assert!(text.contains(crate::dashboard::money::MASK));
        assert!(!text.contains("R$ •••• "), "{text}");
    }

    #[test]
    fn com_tres_colunas_a_pilha_fica_a_direita_senao_embaixo() {
        assert_eq!(cell(3, false), (1, 3, 1));
        assert_eq!(cell(3, true), (3, 4, 1));
        assert_eq!(cell(2, false), (1, 2, 1));
        assert_eq!(cell(2, true), (1, 2, 2));
        assert_eq!(cell(1, true), (1, 2, 2));
    }

    // ---- montagem ----

    use std::time::{Duration, Instant};

    use gpui::{Render, TestAppContext, Window};

    use crate::assistant::view::ConversationSummary;
    use crate::dashboard::contract::Book;
    use crate::hub::snapshot::Snapshot;
    use crate::ui_model::app::tests::app_with;
    use crate::ui_model::window::Size as WinSize;

    struct Probe {
        state: Entity<HubState>,
        focus: SettingsFocus,
        dark: bool,
    }

    impl Render for Probe {
        fn render(&mut self, _: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
            let app = &self.state.read(cx).app;
            div()
                .w(px(1200.0))
                .h(px(1600.0))
                .flex()
                .flex_col()
                .child(render(Tokens::of(self.dark), app, &self.state, &self.focus))
        }
    }

    fn mount(mut app: Model, dark: bool, width: f32) {
        app.window_size = WinSize::new(width, 900.0);
        let mut cx = TestAppContext::single();
        let state = cx.new(|_| HubState::new(app));
        let (_view, window) = cx.add_window_view(|_, cx| Probe {
            state,
            focus: SettingsFocus::new(cx),
            dark,
        });
        window.update(|w, cx| w.draw(cx).clear(cx));
    }

    fn base(dir: &std::path::Path, conversations: usize) -> Model {
        let mut snap = Snapshot::default();
        snap.assistant.conversations = (0..conversations)
            .map(|i| ConversationSummary {
                id: format!("c{i}"),
                book: Book::Personal,
                title: format!("Conversa {i}"),
                created_at: "2026-11-01".into(),
            })
            .collect();
        let (mut app, _rx, _tx) = app_with(snap, dir.to_path_buf());
        app.screen = Screen::Settings;
        app
    }

    #[test]
    fn provedor_e_modelo_ficam_na_mesma_linha() {
        use crate::assistant::settings::ProviderChoice;
        let dir = tempfile::tempdir().unwrap();
        let mut app = base(dir.path(), 0);
        app.snapshot.assistant.settings.provider = ProviderChoice::Cloud;
        app.snapshot.assistant.settings.cloud.enabled = true;
        app.snapshot.assistant.settings.cloud.model = "deepseek/deepseek-chat".into();
        app.window_size = WinSize::new(1440.0, 900.0);
        let mut cx = TestAppContext::single();
        let state = cx.new(|_| HubState::new(app));
        let (_view, window) = cx.add_window_view(|_, cx| Probe {
            state,
            focus: SettingsFocus::new(cx),
            dark: true,
        });
        window.update(|w, cx| w.draw(cx).clear(cx));
        let nome = window.debug_bounds("ajustes-prov-nome").expect("provedor");
        let modelo = window.debug_bounds("ajustes-prov-modelo").expect("modelo");
        // Mesma linha: as caixas se sobrepoem na vertical e o modelo vem a direita.
        assert!(modelo.origin.y < nome.origin.y + nome.size.height);
        assert!(nome.origin.y < modelo.origin.y + modelo.size.height);
        assert!(modelo.origin.x > nome.origin.x);
    }

    #[test]
    fn monta_ajustes_nos_dois_temas_larguras_e_estados() {
        for dark in [true, false] {
            for width in [1440.0, 900.0, 700.0] {
                let dir = tempfile::tempdir().unwrap();
                // Padrao: sem a opcao de iniciar com o sistema, zero conversas.
                let mut app = base(dir.path(), 0);
                app.autostart = None;
                mount(app, dark, width);
                // Com a opcao, ligada, e com conversas.
                let mut app = base(dir.path(), 2);
                app.autostart = Some(true);
                mount(app, dark, width);
                // Falhas, uma conversa e "Apagar todas" armado.
                let mut app = base(dir.path(), 1);
                app.autostart = Some(false);
                app.autostart_failed = true;
                app.releases_open_failed = true;
                app.confirm_delete_all = Some(Instant::now() + Duration::from_secs(5));
                mount(app, dark, width);
                // Atualização pronta, com a opção desligada, e uma que falhou.
                let mut app = base(dir.path(), 0);
                app.auto_update_pref = Some(false);
                app.snapshot.update = crate::hub::snapshot::UpdateStatus::Ready("1.6.0".into());
                mount(app, dark, width);
                let mut app = base(dir.path(), 0);
                app.snapshot.update = crate::hub::snapshot::UpdateStatus::Failed("sem rede".into());
                mount(app, dark, width);
            }
        }
    }
}
