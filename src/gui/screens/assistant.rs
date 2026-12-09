//! Os dois dialogos do assistente (artboards AssistenteConfigurar e AssistenteVe): "Configurar
//! assistente" em dois passos (onde roda; detalhes) e "O que o assistente vê".
//!
//! O modelo e o dono de tudo o que a pessoa digita (`AssistantSetup`, `App::key_input`): os campos
//! de texto so espelham (`sync`), e nada vai para o disco antes do ultimo botao. A chave digitada
//! passa por `Msg::KeyInput(Secret)`, nunca por texto solto.

use std::cell::{Cell, RefCell};

use gpui::{
    AnyElement, App, ClickEvent, Div, Entity, FocusHandle, Focusable as _, IntoElement,
    ParentElement as _, Role, SharedString, Styled as _, Window, div, prelude::*, px,
};
use gpui_component::input::InputState;

use crate::assistant::secret::Secret;
use crate::assistant::settings::ProviderChoice;
use crate::gui::components::button::{Button, Size as ButtonSize, Variant};
use crate::gui::components::modal::Modal;
use crate::gui::components::radio::Radio;
use crate::gui::components::stepper::Stepper;
use crate::gui::components::switch::Switch;
use crate::gui::components::text_field::{MONO, TextField, new_input, sync_value};
use crate::gui::fonts;
use crate::gui::icons::{Icon, icon};
use crate::gui::root::{HubState, dispatch, dispatch_later};
use crate::gui::theme::Tokens;
use crate::ui_model::analysis as analysis_text;
use crate::ui_model::app::{App as Model, CopyTarget, Msg};
use crate::ui_model::assistant_setup::{
    self as setup_text, AssistantSetup, CHOICES, SetupStep, can_finish, finishes_here,
    primary_label,
};
use crate::ui_model::envelope as env_text;
use crate::ui_model::shell::thousands;

/// Largura dos dois dialogos no artboard (o Modal padrao tem 520).
pub const WIDTH: f32 = 540.0;
/// Teto da area rolavel do corpo: com a janela no minimo (960x640) o rodape com os botoes ainda
/// cabe sem sair da tela.
const BODY_MAX_H: f32 = 420.0;

/// Handles e campos de texto dos dois dialogos: criados uma vez com a janela (um handle novo por
/// quadro perderia o foco, e um campo novo perderia o que foi digitado).
pub struct AssistantFocus {
    port: Entity<InputState>,
    key: Entity<InputState>,
    model: Entity<InputState>,
    pub setup: FocusHandle,
    setup_close: FocusHandle,
    choice: [FocusHandle; 3],
    replace: FocusHandle,
    remove_key: FocusHandle,
    test: FocusHandle,
    preview_every: FocusHandle,
    deny: FocusHandle,
    disable: FocusHandle,
    back: FocusHandle,
    cancel: FocusHandle,
    primary: FocusHandle,
    models: RefCell<Vec<FocusHandle>>,
    pub envelope: FocusHandle,
    env_close: FocusHandle,
    env_copy: FocusHandle,
    env_done: FocusHandle,
    /// Passo para o qual o foco foi levado; `None` com o dialogo fechado. So age na troca de
    /// passo: trocar uma escolha nao rouba o foco de quem esta digitando.
    seen_step: Cell<Option<SetupStep>>,
    envelope_open: Cell<bool>,
}

impl AssistantFocus {
    pub fn new<T: 'static>(
        state: &Entity<HubState>,
        window: &mut Window,
        cx: &mut gpui::Context<T>,
    ) -> AssistantFocus {
        let (s_port, s_key, s_model) = (state.clone(), state.clone(), state.clone());
        let port = new_input(window, cx, "11434", false, move |text, cx| {
            dispatch(&s_port, Msg::SetupPort(text), cx)
        });
        let key = new_input(window, cx, "sk-or-v1-…", true, move |text, cx| {
            // `Secret` para a chave nunca virar texto solto numa mensagem de depuracao.
            dispatch(&s_key, Msg::KeyInput(Secret::new(text)), cx)
        });
        let model = new_input(window, cx, "openai/gpt-4o", false, move |text, cx| {
            dispatch(&s_model, Msg::SetupCloudModel(text), cx)
        });
        let stop = || cx.focus_handle().tab_stop(true);
        AssistantFocus {
            port,
            key,
            model,
            setup: cx.focus_handle(),
            setup_close: stop(),
            choice: [stop(), stop(), stop()],
            replace: stop(),
            remove_key: stop(),
            test: stop(),
            preview_every: stop(),
            deny: stop(),
            disable: stop(),
            back: stop(),
            cancel: stop(),
            primary: stop(),
            models: RefCell::new(Vec::new()),
            envelope: cx.focus_handle(),
            env_close: stop(),
            env_copy: stop(),
            env_done: stop(),
            seen_step: Cell::new(None),
            envelope_open: Cell::new(false),
        }
    }

    /// Devolve aos campos o que o modelo guarda (so escreve se diferir: `set_value` recoloca o
    /// cursor) e leva o teclado ao dialogo que acabou de abrir (o `occlude` so barra o mouse).
    pub fn sync(&self, state: &Entity<HubState>, window: &mut Window, cx: &mut App) {
        // Copias dos textos: `cx` e emprestado so para ler o estado e depois escrito nos campos.
        let (setup, envelope_open) = {
            let app = &state.read(cx).app;
            (
                app.assistant_setup.as_ref().map(|s| {
                    (
                        s.step,
                        s.draft.port_input.clone(),
                        s.draft.cloud_model.clone(),
                        app.key_input.clone(),
                    )
                }),
                app.envelope_preview.is_some(),
            )
        };
        match setup {
            Some((step, port, model, key)) => {
                sync_value(&self.port, &port, window, cx);
                sync_value(&self.model, &model, window, cx);
                sync_value(&self.key, &key, window, cx);
                if self.seen_step.get() != Some(step) {
                    window.focus(&self.setup, cx);
                    self.seen_step.set(Some(step));
                }
            }
            None => self.seen_step.set(None),
        }
        if envelope_open && !self.envelope_open.get() {
            window.focus(&self.envelope, cx);
        }
        self.envelope_open.set(envelope_open);
    }

    fn model_handle(&self, i: usize, cx: &App) -> FocusHandle {
        let mut pool = self.models.borrow_mut();
        while pool.len() <= i {
            pool.push(cx.focus_handle().tab_stop(true));
        }
        pool[i].clone()
    }
}

fn act(state: &Entity<HubState>, msg: Msg) -> impl Fn(&mut Window, &mut App) + 'static {
    let state = state.clone();
    move |_, cx| dispatch_later(&state, msg.clone(), cx)
}

fn muted(t: &Tokens, size: f32, line: f32, text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(size))
        .line_height(px(line))
        .text_color(t.muted)
        .child(text.into())
}

fn label(text: &'static str) -> Div {
    div()
        .text_size(px(13.0))
        .font_weight(fonts::weight(600))
        .child(text)
}

/// Rotulo (13/600), campo e ajuda (12) de um campo do formulario.
fn field(
    t: &Tokens,
    title: &'static str,
    control: impl IntoElement,
    help: impl Into<SharedString>,
) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(label(title))
        .child(control)
        .child(muted(t, 12.0, 18.0, help))
}

/// Caixa de 44 px que imita um campo sem edicao (provedor fixo; chave salva).
fn static_box(t: &Tokens, mono: bool) -> Div {
    div()
        .flex()
        .items_center()
        .flex_1()
        .min_w_0()
        .h(px(44.0))
        .px(px(14.0))
        .rounded(px(12.0))
        .bg(t.surface_2)
        .border_1()
        .border_color(t.divider)
        .text_size(px(14.0))
        .when(mono, |d| d.font_family(MONO))
}

// ---- Configurar assistente ----

pub fn setup_dialog(
    t: &'static Tokens,
    app: &Model,
    state: &Entity<HubState>,
    focus: &AssistantFocus,
    cx: &App,
) -> Option<AnyElement> {
    let setup = app.assistant_setup.as_ref()?;
    let body = match setup.step {
        SetupStep::Where => where_body(t, setup, state, focus),
        SetupStep::Details if setup.draft.choice == ProviderChoice::Local => {
            local_body(t, app, setup, state, focus, cx)
        }
        SetupStep::Details => cloud_body(t, app, setup, state, focus),
    };
    let details = setup.step == SetupStep::Details;
    let saving = setup.saving.is_some();
    let step_index = usize::from(details);
    let close = state.clone();
    let finishes = finishes_here(setup);

    let mut footer = div().flex().items_center().gap(px(8.0)).pt(px(4.0));
    // So quem tem algo ligado tem o que desligar; o botao grava na hora, sem esperar o ultimo
    // passo.
    if details && app.snapshot.assistant.settings.provider != ProviderChoice::None {
        footer = footer.child(
            Button::new(
                "assistente-desligar",
                "Desligar assistente",
                Variant::DangerGhost,
                t,
            )
            .ring_gap(t.surface)
            .focus(&focus.disable)
            .disabled(saving)
            .on_click(act(state, Msg::SetupDisable)),
        );
    }
    footer = footer.child(div().flex_1());
    if details {
        footer = footer.child(
            Button::new("assistente-voltar", "Voltar", Variant::Ghost, t)
                .icon(Icon::ChevronLeft)
                .ring_gap(t.surface)
                .focus(&focus.back)
                .disabled(saving)
                .on_click(act(state, Msg::SetupBack)),
        );
    }
    footer = footer
        .child(
            Button::new("assistente-cancelar", "Cancelar", Variant::Ghost, t)
                .ring_gap(t.surface)
                .focus(&focus.cancel)
                .on_click(act(state, Msg::CloseAssistantSetup)),
        )
        .child(
            Button::new(
                "assistente-principal",
                primary_label(setup),
                Variant::Primary,
                t,
            )
            .ring_gap(t.surface)
            .focus(&focus.primary)
            .disabled(finishes && !can_finish(app, setup))
            .on_click(act(
                state,
                if finishes {
                    Msg::SetupFinish
                } else {
                    Msg::SetupNext
                },
            )),
        );

    let error = setup.error.as_ref().map(|e| {
        div()
            .flex()
            .items_start()
            .gap(px(8.0))
            .text_size(px(13.0))
            .line_height(px(19.5))
            .text_color(t.danger)
            .child(
                div()
                    .mt(px(2.0))
                    .child(icon(Icon::HalfCircleWarning, px(14.0), t.danger)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(SharedString::from(e.clone())),
            )
    });

    Some(
        Modal::new("assistente-config-modal", t)
            .width(WIDTH)
            .focus(&focus.setup)
            .header(Stepper::new(setup_text::STEP_NAMES, step_index, t))
            .title(setup_text::TITLE)
            .reduce_motion(app.motion.reduce())
            .close_focus(&focus.setup_close)
            .on_close(move |_, cx| dispatch_later(&close, Msg::CloseAssistantSetup, cx))
            .intro(muted(t, 14.0, 21.7, setup_text::INTRO))
            .child(
                div()
                    .id("assistente-config-corpo")
                    .max_h(px(BODY_MAX_H))
                    .overflow_y_scroll()
                    // Folga para o anel de foco dos campos nao ser cortado pela rolagem.
                    .p(px(3.0))
                    .m(px(-3.0))
                    .child(body),
            )
            // Erro e botoes ficam fora da rolagem do dialogo: o aviso de falha nao pode sumir
            // para baixo da dobra justo quando a pessoa precisa dele.
            .footer(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(22.0))
                    .children(error)
                    .child(footer),
            )
            .into_any_element(),
    )
}

/// Passo 1: tres cartoes de opcao, um por onde roda.
fn where_body(
    t: &'static Tokens,
    setup: &AssistantSetup,
    state: &Entity<HubState>,
    focus: &AssistantFocus,
) -> AnyElement {
    let mut col = div().flex().flex_col().gap(px(10.0));
    for (i, (choice, title, detail)) in CHOICES.into_iter().enumerate() {
        let checked = setup.draft.choice == choice;
        let click = state.clone();
        let pick = state.clone();
        col = col.child(
            div()
                .id(SharedString::from(format!("assistente-onde-{i}")))
                .flex()
                .gap(px(12.0))
                .rounded(px(16.0))
                .cursor_pointer()
                // Borda + padding somam 18 px nos dois estados: com o mesmo padding, marcar o
                // cartão (borda de 2 px) empurrava o conteúdo 1 px e crescia o cartão 2 px.
                .when(checked, |d| {
                    d.border_2()
                        .border_color(t.accent)
                        .bg(t.accent_900)
                        .p(px(16.0))
                })
                .when(!checked, |d| {
                    d.border_1().border_color(t.divider).p(px(17.0))
                })
                .on_click(move |_: &ClickEvent, _, cx| {
                    dispatch_later(&click, Msg::SetupChoice(choice), cx)
                })
                .child(
                    div().mt(px(1.0)).child(
                        Radio::new(
                            SharedString::from(format!("assistente-onde-{i}-radio")),
                            checked,
                            t,
                        )
                        .ring_gap(if checked { t.accent_900 } else { t.surface })
                        .focus(&focus.choice[i])
                        .on_select(move |_, cx| {
                            dispatch_later(&pick, Msg::SetupChoice(choice), cx)
                        }),
                    ),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(div().font_weight(fonts::weight(600)).child(title))
                        .child(muted(t, 13.0, 19.5, detail).mt(px(4.0))),
                ),
        );
    }
    col.into_any_element()
}

/// Linha "texto + ajuda ... interruptor" do formulario.
struct SwitchRow<'a> {
    id: &'static str,
    title: &'static str,
    help: &'a str,
    on: bool,
    handle: &'a FocusHandle,
    disabled: bool,
    msg: fn(bool) -> Msg,
}

fn switch_row(t: &'static Tokens, state: &Entity<HubState>, row: SwitchRow<'_>) -> Div {
    let toggle = state.clone();
    let msg = row.msg;
    div()
        .flex()
        .items_center()
        .gap(px(16.0))
        .pt(px(4.0))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(div().font_weight(fonts::weight(500)).child(row.title))
                .child(muted(t, 13.0, 19.5, row.help.to_string()).mt(px(3.0))),
        )
        .child(
            Switch::new(row.id, row.on, t)
                .ring_gap(t.surface)
                .focus(row.handle)
                .disabled(row.disabled)
                .on_toggle(move |on, _, cx| dispatch_later(&toggle, msg(on), cx)),
        )
}

/// Passo 2 da nuvem: Provedor, Chave, Modelo, e os dois interruptores. Sem "Testar conexao": o
/// teste listaria o catalogo da nuvem, trafego antes de a pessoa fazer qualquer pergunta.
fn cloud_body(
    t: &'static Tokens,
    app: &Model,
    setup: &AssistantSetup,
    state: &Entity<HubState>,
    focus: &AssistantFocus,
) -> AnyElement {
    let view = &app.snapshot.assistant;
    let saving = setup.saving.is_some();
    let provider = field(
        t,
        "Provedor",
        static_box(t, false).child("OpenRouter"),
        setup_text::PROVIDER_HELP,
    );

    // Chave salva: caixa mascarada com "Trocar"; sem chave (ou depois de "Trocar") o campo.
    let key_control = if view.has_key && !setup.replacing_key {
        let replace = state.clone();
        let key_field = focus.key.clone();
        div()
            .flex()
            .gap(px(8.0))
            .child(
                static_box(t, true)
                    .text_color(t.muted)
                    .child(SharedString::from("•".repeat(16))),
            )
            .child(
                Button::new("assistente-trocar-chave", "Trocar", Variant::Outline, t)
                    .size(ButtonSize::Large)
                    .ring_gap(t.surface)
                    .focus(&focus.replace)
                    .disabled(saving)
                    .on_click(move |window, cx| {
                        dispatch_later(&replace, Msg::SetupReplaceKey, cx);
                        // O campo aparece no proximo quadro; o foco o encontra quando ele chegar.
                        window.focus(&key_field.focus_handle(cx), cx);
                    }),
            )
            .child(
                Button::new(
                    "assistente-remover-chave",
                    "Remover",
                    Variant::DangerGhost,
                    t,
                )
                .size(ButtonSize::Large)
                .ring_gap(t.surface)
                .focus(&focus.remove_key)
                .disabled(saving)
                .on_click(act(state, Msg::RemoveKey)),
            )
            .into_any_element()
    } else {
        TextField::new(&focus.key, t)
            .mono(true)
            .text_size(14.0)
            .ring_gap(t.surface)
            .aria_label("Chave da API do OpenRouter")
            .disabled(saving)
            .into_any_element()
    };
    let mut key_help =
        div()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(muted(t, 12.0, 18.0, setup_text::KEY_HELP));
    if !view.key_encrypted {
        key_help = key_help.child(
            div()
                .text_size(px(12.0))
                .line_height(px(18.0))
                .text_color(t.warning)
                .child(setup_text::PLAIN_KEY_WARNING),
        );
    }
    let key = div()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(label("Chave da API"))
        .child(key_control)
        .child(key_help);

    let model = field(
        t,
        "Modelo",
        TextField::new(&focus.model, t)
            .mono(true)
            .text_size(13.0)
            .ring_gap(t.surface)
            .aria_label("Modelo do OpenRouter")
            .disabled(saving),
        setup_text::MODEL_HELP,
    );

    let deny_help = if setup.draft.deny {
        setup_text::CLOUD_EXPLAIN
    } else {
        setup_text::DENY_WARNING
    };
    div()
        .flex()
        .flex_col()
        .gap(px(16.0))
        .child(provider)
        .child(key)
        .child(model)
        .child(switch_row(
            t,
            state,
            SwitchRow {
                id: "assistente-previa-sempre",
                title: setup_text::PREVIEW_EVERY_LABEL,
                help: setup_text::PREVIEW_EVERY_HELP,
                on: setup.draft.preview_every,
                handle: &focus.preview_every,
                disabled: saving,
                msg: Msg::SetupPreviewEvery,
            },
        ))
        .child(switch_row(
            t,
            state,
            SwitchRow {
                id: "assistente-negar-retencao",
                title: setup_text::DENY_LABEL,
                help: deny_help,
                on: setup.draft.deny,
                handle: &focus.deny,
                disabled: saving,
                msg: Msg::SetupDeny,
            },
        ))
        .into_any_element()
}

/// Passo 2 do Ollama: porta, "Testar conexao" com o resultado e a lista de modelos.
fn local_body(
    t: &'static Tokens,
    app: &Model,
    setup: &AssistantSetup,
    state: &Entity<HubState>,
    focus: &AssistantFocus,
    cx: &App,
) -> AnyElement {
    let view = &app.snapshot.assistant;
    let saving = setup.saving.is_some();
    let port = setup.draft.port();
    // So vale a lista que veio desta porta: a de outra seria de outro Ollama.
    let fresh = port.is_some() && view.models_port == port;
    let models = view.models.as_ref().filter(|_| fresh);

    let result = match models {
        Some(Ok(_)) => view.models_took_ms.map(|ms| {
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .text_size(px(13.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(px(16.0))
                        .rounded_full()
                        .bg(t.ok)
                        .child(icon(Icon::Check, px(10.0), t.bg)),
                )
                .child(SharedString::from(setup_text::took_label(ms)))
        }),
        Some(Err(e)) => Some(
            div()
                .text_size(px(13.0))
                .text_color(t.danger)
                .child(SharedString::from(e.clone())),
        ),
        None => None,
    };
    let test_row = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(12.0))
        .p(px(14.0))
        .rounded(px(16.0))
        .bg(t.surface_2)
        .child(
            Button::new(
                "assistente-testar",
                if view.listing {
                    "Testando…"
                } else {
                    "Testar conexão"
                },
                Variant::Outline,
                t,
            )
            .ring_gap(t.surface_2)
            .focus(&focus.test)
            .disabled(view.listing || port.is_none() || saving)
            .on_click(act(state, Msg::SetupTest)),
        )
        .children(result);

    let list: AnyElement = match models {
        Some(Ok(list)) if !list.is_empty() => {
            let mut col = div()
                .id("assistente-modelos")
                .flex()
                .flex_col()
                .max_h(px(168.0))
                .overflow_y_scroll();
            for (i, name) in list.iter().enumerate() {
                let checked = setup.draft.local_model.as_deref() == Some(name.as_str());
                let click = state.clone();
                let pick = state.clone();
                let (n1, n2) = (name.clone(), name.clone());
                col = col.child(
                    div()
                        .id(SharedString::from(format!("assistente-modelo-{i}")))
                        .flex()
                        .items_center()
                        .gap(px(12.0))
                        .py(px(8.0))
                        .cursor_pointer()
                        .on_click(move |_: &ClickEvent, _, cx| {
                            dispatch_later(&click, Msg::SetupLocalModel(n1.clone()), cx)
                        })
                        .child(
                            Radio::new(
                                SharedString::from(format!("assistente-modelo-{i}-radio")),
                                checked,
                                t,
                            )
                            .ring_gap(t.surface)
                            .focus(&focus.model_handle(i, cx))
                            .on_select(move |_, cx| {
                                dispatch_later(&pick, Msg::SetupLocalModel(n2.clone()), cx)
                            }),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .font_family(MONO)
                                .text_size(px(13.0))
                                .child(SharedString::from(name.clone())),
                        ),
                );
            }
            div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(label("Modelo"))
                .child(col)
                .into_any_element()
        }
        Some(Ok(_)) => muted(t, 13.0, 19.5, setup_text::NO_MODELS_HINT).into_any_element(),
        _ => muted(t, 13.0, 19.5, setup_text::MODELS_NOT_LISTED).into_any_element(),
    };

    div()
        .flex()
        .flex_col()
        .gap(px(16.0))
        .child(field(
            t,
            "Porta",
            TextField::new(&focus.port, t)
                .mono(true)
                .text_size(14.0)
                .ring_gap(t.surface)
                .aria_label("Porta do Ollama")
                .disabled(saving),
            setup_text::PORT_HELP,
        ))
        .child(test_row)
        .child(list)
        .into_any_element()
}

// ---- O que o assistente ve ----

fn column_title(t: &Tokens, text: &str) -> Div {
    div()
        .mb(px(4.0))
        .text_size(px(12.0))
        .font_weight(fonts::weight(600))
        .text_color(t.muted)
        // O design pede caixa alta com espacamento de 0,06 em; o GPUI 0.3.14 nao tem
        // espacamento de letras, entao a caixa alta sai sem ele.
        .child(SharedString::from(text.to_uppercase()))
}

fn list_row(
    t: &'static Tokens,
    id: String,
    text: &str,
    count: Option<usize>,
    goes: bool,
) -> impl IntoElement {
    let badge = div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(16.0))
        .rounded_full()
        .when(goes, |d| {
            d.bg(t.ok).child(icon(Icon::Check, px(10.0), t.bg))
        })
        .when(!goes, |d| {
            d.bg(t.surface_2).child(icon(Icon::Close, px(9.0), t.muted))
        });
    let mut row = div()
        .id(SharedString::from(id))
        .role(Role::ListItem)
        .flex()
        .items_center()
        .gap(px(10.0))
        .py(px(7.0))
        .text_size(px(13.0))
        .child(badge)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(SharedString::from(text.to_string())),
        );
    if let Some(n) = count {
        row = row.aria_label(env_text::count_label(text, n)).child(
            div()
                .flex_none()
                .text_size(px(12.0))
                .text_color(t.muted)
                .child(SharedString::from(thousands(n))),
        );
    }
    row
}

pub fn envelope_dialog(
    t: &'static Tokens,
    app: &Model,
    state: &Entity<HubState>,
    focus: &AssistantFocus,
) -> Option<AnyElement> {
    // Na tela segue o "Ocultar valores"; o que "Copiar" leva e o texto inteiro.
    let shown = analysis_text::preview_text(app)?;
    let settings = &app.snapshot.assistant.settings;
    let mut along = div()
        .flex()
        .flex_col()
        .child(column_title(t, env_text::WENT_ALONG_TITLE));
    for (i, (text, count)) in env_text::went_along(&app.envelope_counts)
        .into_iter()
        .enumerate()
    {
        along = along.child(list_row(t, format!("envelope-vai-{i}"), &text, count, true));
    }
    let mut never = div()
        .flex()
        .flex_col()
        .child(column_title(t, env_text::NEVER_TITLE));
    for (i, text) in env_text::never_goes(app.book).into_iter().enumerate() {
        never = never.child(list_row(
            t,
            format!("envelope-nunca-{i}"),
            text,
            None,
            false,
        ));
    }
    let copied = app.is_copied(CopyTarget::Envelope);
    let close = state.clone();
    Some(
        Modal::new("assistente-envelope-modal", t)
            .width(WIDTH)
            .focus(&focus.envelope)
            .title(env_text::TITLE)
            .reduce_motion(app.motion.reduce())
            .close_focus(&focus.env_close)
            .on_close(move |_, cx| dispatch_later(&close, Msg::CloseEnvelope, cx))
            .intro(muted(t, 14.0, 21.7, env_text::intro(settings)))
            .child(
                div()
                    .id("assistente-envelope-corpo")
                    .max_h(px(BODY_MAX_H))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap(px(20.0))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(20.0))
                            .child(div().flex_1().min_w(px(200.0)).child(along))
                            .child(div().flex_1().min_w(px(200.0)).child(never)),
                    )
                    .child(
                        div()
                            .child(column_title(
                                t,
                                &env_text::preview_title(&app.analysis.month),
                            ))
                            .child(
                                div()
                                    .id("assistente-envelope-previa")
                                    .mt(px(6.0))
                                    .max_h(px(156.0))
                                    .overflow_y_scroll()
                                    .px(px(14.0))
                                    .py(px(12.0))
                                    .rounded(px(14.0))
                                    .bg(t.surface_2)
                                    .font_family(MONO)
                                    .text_size(px(12.0))
                                    .line_height(px(19.2))
                                    .child(SharedString::from(shown.into_owned())),
                            ),
                    ),
            )
            .footer(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(8.0))
                    .pt(px(4.0))
                    .child(
                        Button::new(
                            "assistente-envelope-copiar",
                            if copied { "Copiado" } else { "Copiar prévia" },
                            Variant::Outline,
                            t,
                        )
                        .icon(if copied { Icon::Check } else { Icon::CopyW2 })
                        .ring_gap(t.surface)
                        .focus(&focus.env_copy)
                        .on_click(act(state, Msg::Copy(CopyTarget::Envelope))),
                    )
                    .child(
                        Button::new("assistente-envelope-fechar", "Fechar", Variant::Primary, t)
                            .ring_gap(t.surface)
                            .focus(&focus.env_done)
                            .on_click(act(state, Msg::CloseEnvelope)),
                    ),
            )
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assistant::settings::Settings;
    use crate::hub::snapshot::Snapshot;
    use crate::ui_model::app::tests::app_with;
    use gpui::{Render, TestAppContext};

    struct Probe {
        state: Entity<HubState>,
        dark: bool,
        focus: AssistantFocus,
    }

    impl Render for Probe {
        fn render(&mut self, _: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
            let app_cx: &App = cx;
            let app = &self.state.read(cx).app;
            let t = Tokens::of(self.dark);
            div()
                .relative()
                .w(px(1400.0))
                .h(px(900.0))
                .children(setup_dialog(t, app, &self.state, &self.focus, app_cx))
                .children(envelope_dialog(t, app, &self.state, &self.focus))
        }
    }

    fn mount(prepare: impl FnOnce(&mut Model), dark: bool) {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _rx, _tx) = app_with(Snapshot::default(), dir.path().to_path_buf());
        prepare(&mut app);
        let mut cx = TestAppContext::single();
        // Os campos de texto leem o tema do gpui-component ao desenhar.
        cx.update(gpui_component::init);
        let state = cx.new(|_| HubState::new(app));
        let (_view, window) = cx.add_window_view(|window, cx| Probe {
            focus: AssistantFocus::new(&state, window, cx),
            state,
            dark,
        });
        window.update(|w, cx| w.draw(cx).clear(cx));
    }

    #[test]
    fn monta_os_dialogos_do_assistente_nos_dois_temas() {
        for dark in [true, false] {
            for choice in [
                ProviderChoice::None,
                ProviderChoice::Local,
                ProviderChoice::Cloud,
            ] {
                for details in [false, true] {
                    for has_key in [false, true] {
                        mount(
                            |app| {
                                app.snapshot.assistant.has_key = has_key;
                                app.snapshot.assistant.models = Some(Ok(vec!["llama3".into()]));
                                app.snapshot.assistant.models_port = Some(11434);
                                app.snapshot.assistant.models_took_ms = Some(1200);
                                let mut setup = AssistantSetup::open(&Settings::default());
                                setup.draft.choice = choice;
                                setup.draft.port_input = "11434".into();
                                setup.draft.local_model = Some("llama3".into());
                                if details {
                                    setup.step = SetupStep::Details;
                                }
                                setup.error = Some("falhou".into());
                                app.assistant_setup = Some(setup);
                            },
                            dark,
                        );
                    }
                }
            }
            // Lista vazia e falha do teste no Ollama.
            for models in [Some(Ok(Vec::new())), Some(Err("sem Ollama".to_string()))] {
                mount(
                    |app| {
                        app.snapshot.assistant.models = models;
                        app.snapshot.assistant.models_port = Some(11434);
                        let mut setup = AssistantSetup::open(&Settings::default());
                        setup.draft.choice = ProviderChoice::Local;
                        setup.step = SetupStep::Details;
                        app.assistant_setup = Some(setup);
                    },
                    dark,
                );
            }
            // O que o assistente ve, com e sem ocultar valores.
            for hide in [false, true] {
                mount(
                    |app| {
                        app.hide_values = hide;
                        app.envelope_preview = Some("Receita R$ 1.000,00\nDespesa R$ 5,00".into());
                    },
                    dark,
                );
            }
        }
    }
}
