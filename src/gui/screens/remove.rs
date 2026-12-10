//! Remover um usuário (artboards RemoverPasso1 a 4 e Estados): o diálogo em três passos
//! "Confirmar, Dados, Revisar", o toast com "Desfazer" e o aviso de aparelhos removidos que
//! ainda têm dados.
//!
//! Tudo que é decisão (textos, contagens, o que cada botão faz) vem de `ui_model`; aqui só se
//! desenha e se manda `Msg`. Nada é enviado ao núcleo daqui: o prazo do "Desfazer" vive no
//! `Countdown` do modelo.

use std::time::Instant;

use gpui::{
    AnyElement, App, ClickEvent, Div, Entity, FocusHandle, IntoElement, ParentElement as _,
    SharedString, Styled as _, div, prelude::*, px,
};

use crate::gui::components::avatar::Avatar;
use crate::gui::components::button::{Button, Variant};
use crate::gui::components::modal::Modal;
use crate::gui::components::radio::Radio;
use crate::gui::components::stepper::Stepper;
use crate::gui::components::text_fill;
use crate::gui::components::toast::{Toast, ToastFocus};
use crate::gui::fonts;
use crate::gui::icons::{Icon, icon};
use crate::gui::root::{HubState, dispatch_later};
use crate::gui::theme::Tokens;
use crate::ui_model::app::{App as Model, Msg, RemoveChoice, RemoveDialog, RemoveStep};
use crate::ui_model::connect::sync_label;
use crate::ui_model::remove::{
    self, Subject, confirm_intro, erase_heading, erase_lines, erase_summary, keep_text,
    orphan_message, paired_line, review_warning, split_toast, step_title, subject,
};
use crate::ui_model::shell::{plural, thousands};

pub const STEPS: [&str; 3] = ["Confirmar", "Dados", "Revisar"];

/// Handles de foco do diálogo, do toast e do aviso: criados uma vez com a janela, porque um
/// handle novo a cada quadro perderia o foco.
pub struct RemoveFocus {
    pub dialog: FocusHandle,
    pub close: FocusHandle,
    pub back: FocusHandle,
    pub cancel: FocusHandle,
    pub primary: FocusHandle,
    pub keep: FocusHandle,
    pub erase: FocusHandle,
    pub toast: ToastFocus,
    pub later: FocusHandle,
    pub decide: FocusHandle,
    /// Último passo para o qual o foco foi levado; `None` com o diálogo fechado.
    pub last_step: std::cell::Cell<Option<RemoveStep>>,
}

impl RemoveFocus {
    pub fn new<T: 'static>(cx: &mut gpui::Context<T>) -> RemoveFocus {
        RemoveFocus {
            dialog: cx.focus_handle(),
            close: cx.focus_handle().tab_stop(true),
            back: cx.focus_handle().tab_stop(true),
            cancel: cx.focus_handle().tab_stop(true),
            primary: cx.focus_handle().tab_stop(true),
            keep: cx.focus_handle().tab_stop(true),
            erase: cx.focus_handle().tab_stop(true),
            toast: ToastFocus::new(cx),
            later: cx.focus_handle().tab_stop(true),
            decide: cx.focus_handle().tab_stop(true),
            last_step: std::cell::Cell::new(None),
        }
    }
}

// ---- decisões puras ----

/// Para onde o foco vai ao entrar num passo. O botão principal fica no mesmo lugar nos três
/// passos e usa o mesmo handle: sem mover o foco, Enter repetido em "Continuar" confirmaria a
/// remoção no passo seguinte sem que o dono visse o resumo.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FocusTarget {
    Dialog,
    Keep,
    Erase,
}

pub fn focus_on_enter(step: RemoveStep, choice: RemoveChoice) -> FocusTarget {
    match (step, choice) {
        (RemoveStep::Data, RemoveChoice::Keep) => FocusTarget::Keep,
        (RemoveStep::Data, RemoveChoice::EraseAll) => FocusTarget::Erase,
        _ => FocusTarget::Dialog,
    }
}

impl RemoveFocus {
    /// Leva o foco ao passo recém-aberto (ou ao diálogo recém-aberto) e esquece o passo quando
    /// o diálogo fecha. Só age na troca de passo: trocar a escolha não rouba o foco.
    pub fn sync(
        &self,
        dialog: Option<(RemoveStep, RemoveChoice)>,
        window: &mut gpui::Window,
        cx: &mut App,
    ) {
        let Some((step, choice)) = dialog else {
            self.last_step.set(None);
            return;
        };
        let changed = self.last_step.get() != Some(step);
        if !changed && self.dialog.contains_focused(window, cx) {
            return;
        }
        if changed {
            let handle = match focus_on_enter(step, choice) {
                FocusTarget::Dialog => &self.dialog,
                FocusTarget::Keep => &self.keep,
                FocusTarget::Erase => &self.erase,
            };
            window.focus(handle, cx);
            self.last_step.set(Some(step));
        } else {
            // Foco fora do diálogo (clique atrás): o teclado volta para ele.
            window.focus(&self.dialog, cx);
        }
    }
}

/// Índice do passo no `Stepper`.
pub fn step_index(step: RemoveStep) -> usize {
    match step {
        RemoveStep::Confirm => 0,
        RemoveStep::Data => 1,
        RemoveStep::Review => 2,
    }
}

/// O botão principal de cada passo: rótulo, variante e a mensagem que ele manda. No passo
/// "Dados" com "Manter tudo" ele confirma direto (não há o que revisar), e o design o chama de
/// "Continuar" mesmo assim; o aparelho já removido, que não tem remoção a continuar, ganha o
/// nome da ação ("Manter tudo").
pub fn primary(
    step: RemoveStep,
    choice: RemoveChoice,
    orphan: bool,
    confirm_label: String,
) -> (String, Variant, Msg) {
    match step {
        RemoveStep::Review => (confirm_label, Variant::DangerFilled, Msg::ConfirmRemove),
        RemoveStep::Data if orphan && choice == RemoveChoice::Keep => (
            "Manter tudo".to_string(),
            Variant::Primary,
            Msg::RemoveContinue,
        ),
        _ => (
            "Continuar".to_string(),
            Variant::Primary,
            Msg::RemoveContinue,
        ),
    }
}

/// "Voltar" só existe de Revisar e de Dados; aparelho removido começa em Dados e não tem passo
/// antes.
pub fn has_back(step: RemoveStep, orphan: bool) -> bool {
    match step {
        RemoveStep::Confirm => false,
        RemoveStep::Data => !orphan,
        RemoveStep::Review => true,
    }
}

// ---- diálogo ----

fn muted_text(t: &Tokens, size: f32, text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(size))
        .text_color(t.muted)
        .child(text.into())
}

/// O diálogo aberto (ou `None`). Posiciona-se no ancestral relativo: a raiz da janela.
pub fn dialog(
    t: &'static Tokens,
    app: &Model,
    state: &Entity<HubState>,
    focus: &RemoveFocus,
) -> Option<AnyElement> {
    let dialog = app.confirm_remove.as_ref()?;
    let who = subject(app, &dialog.device_id)?;
    let orphan = who.device.revoked;

    let body = match dialog.step {
        RemoveStep::Confirm => confirm_body(t, app, &who),
        RemoveStep::Data => data_body(t, state, focus, dialog, &who),
        RemoveStep::Review => review_body(t, dialog, &who, orphan),
    };

    let confirm_label = remove::confirm_label(&who.device.data, dialog.selected, orphan);
    let (label, variant, msg) = primary(dialog.step, dialog.choice, orphan, confirm_label);
    let send = |state: &Entity<HubState>, msg: Msg| {
        let state = state.clone();
        move |_: &mut gpui::Window, cx: &mut App| dispatch_later(&state, msg.clone(), cx)
    };

    let mut buttons = div().flex().items_center().gap(px(8.0)).pt(px(4.0));
    if has_back(dialog.step, orphan) {
        buttons = buttons.child(
            Button::new("remover-voltar", "Voltar", Variant::Ghost, t)
                .icon(Icon::ChevronLeft)
                .ring_gap(t.surface)
                .focus(&focus.back)
                .on_click(send(state, Msg::RemoveBack)),
        );
    }
    buttons = buttons
        .child(div().flex_1())
        .child(
            Button::new("remover-principal", label, variant, t)
                .ring_gap(t.surface)
                .focus(&focus.primary)
                .on_click(send(state, msg)),
        )
        .child(
            Button::new(
                "remover-cancelar",
                if orphan { "Depois" } else { "Cancelar" },
                Variant::Ghost,
                t,
            )
            .ring_gap(t.surface)
            .focus(&focus.cancel)
            .on_click(send(state, Msg::CancelRemove)),
        );

    let close = state.clone();
    Some(
        Modal::new("remover-modal", t)
            .focus(&focus.dialog)
            .header(Stepper::new(STEPS, step_index(dialog.step), t))
            .title(step_title(dialog.step, &who.person))
            .reduce_motion(app.motion.reduce())
            .close_focus(&focus.close)
            .on_close(move |_, cx| dispatch_later(&close, Msg::CancelRemove, cx))
            .child(body)
            .footer(buttons)
            .into_any_element(),
    )
}

/// Passo 1: o cartão da pessoa e o aviso do que acontece com o celular.
fn confirm_body(t: &'static Tokens, app: &Model, who: &Subject<'_>) -> AnyElement {
    let person = &who.person;
    let (sync, warn) = sync_label(
        who.device.last_seen_at.as_deref(),
        time::OffsetDateTime::now_utc(),
    );
    // "sync há 12 dias": só o "há 12 dias" vai em destaque quando passou de três dias.
    let (prefix, rest) = match sync.strip_prefix("sync ") {
        Some(rest) => ("sync ", rest.to_string()),
        None => ("", sync.clone()),
    };
    let line = div()
        .flex()
        .flex_wrap()
        .text_size(px(12.0))
        .text_color(t.muted)
        .mt(px(2.0))
        .child(SharedString::from(format!(
            "{} · {prefix}",
            paired_line(person, app.offset)
        )))
        .child(
            div()
                .text_color(if warn { t.warning } else { t.muted })
                .child(SharedString::from(rest)),
        );
    div()
        .flex()
        .flex_col()
        .gap(px(22.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(14.0))
                .p(px(14.0))
                .rounded(px(16.0))
                .bg(t.surface_2)
                .child(
                    Avatar::new(
                        person.display_name.clone(),
                        person.color.clone().unwrap_or_default(),
                        t,
                    )
                    .photo_bytes(app.device_photo(&person.device_id).map(|a| &a.bytes))
                    .size(48.0),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .font_weight(fonts::weight(600))
                                .truncate()
                                .child(SharedString::from(person.display_name.clone())),
                        )
                        .child(line),
                ),
        )
        .child(
            div()
                .text_size(px(14.0))
                .line_height(px(22.4))
                .text_color(t.muted)
                .child(SharedString::from(confirm_intro(person))),
        )
        .into_any_element()
}

/// Cartão de opção do passo 2: borda `divider`; marcado, borda 2 `accent` e fundo `accent_900`.
fn option_card(
    t: &'static Tokens,
    id: &'static str,
    checked: bool,
    handle: &FocusHandle,
    state: &Entity<HubState>,
    choice: RemoveChoice,
) -> gpui::Stateful<Div> {
    let click = state.clone();
    let pick = state.clone();
    let mut card = div()
        .id(id)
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
            dispatch_later(&click, Msg::ChooseRemove(choice), cx);
        });
    card = card.child(
        // O design afasta o rádio 1 px do topo para alinhar com a primeira linha.
        div().mt(px(1.0)).child(
            Radio::new(SharedString::from(format!("{id}-radio")), checked, t)
                .ring_gap(if checked { t.accent_900 } else { t.surface })
                .focus(handle)
                .on_select(move |_, cx| dispatch_later(&pick, Msg::ChooseRemove(choice), cx)),
        ),
    );
    card
}

/// Passo 2: "Manter tudo" (padrão) ou "Apagar tudo" com a lista de contagens e o total.
fn data_body(
    t: &'static Tokens,
    state: &Entity<HubState>,
    focus: &RemoveFocus,
    dialog: &RemoveDialog,
    who: &Subject<'_>,
) -> AnyElement {
    let erase = dialog.choice == RemoveChoice::EraseAll;
    let data = &who.device.data;

    let keep_card = option_card(
        t,
        "remover-manter",
        !erase,
        &focus.keep,
        state,
        RemoveChoice::Keep,
    )
    .child(
        div()
            .flex_1()
            .min_w_0()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .font_weight(fonts::weight(600))
                    .child("Manter tudo")
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .h(px(20.0))
                            .px(px(8.0))
                            .rounded_full()
                            .bg(t.surface_2)
                            .text_color(t.muted)
                            .text_size(px(12.0))
                            .font_weight(fonts::weight(500))
                            .child("padrão"),
                    ),
            )
            .child(
                muted_text(t, 13.0, keep_text(&who.person, data))
                    .line_height(px(19.5))
                    .mt(px(4.0)),
            ),
    );

    let on = t.accent_200;
    let (lines, total) = erase_lines(data);
    // Linhas divisórias ficam em a200 nos dois estados; o texto só acende com o cartão marcado.
    let list_color = if erase { on } else { t.muted };
    let mut list = div().flex().flex_col().mt(px(10.0)).text_color(list_color);
    for line in lines {
        list = list.child(
            div()
                .flex()
                .justify_between()
                .gap(px(12.0))
                .py(px(7.0))
                .border_t_1()
                .border_color(on.opacity(0.18))
                .text_size(px(13.0))
                .child(
                    div()
                        .min_w_0()
                        .child(line.label)
                        .children(line.note.map(|note| {
                            div()
                                .text_size(px(12.0))
                                .opacity(0.85)
                                .child(SharedString::from(note))
                        })),
                )
                .child(
                    div()
                        .font_weight(fonts::weight(600))
                        .child(SharedString::from(thousands(line.count))),
                ),
        );
    }
    list = list.child(
        div()
            .flex()
            .justify_between()
            .gap(px(12.0))
            .pt(px(7.0))
            .border_t_1()
            .border_color(on.opacity(0.30))
            .text_size(px(13.0))
            .font_weight(fonts::weight(700))
            .child("Total")
            .child(SharedString::from(plural(total, "item", "itens"))),
    );

    let erase_card = option_card(
        t,
        "remover-apagar",
        erase,
        &focus.erase,
        state,
        RemoveChoice::EraseAll,
    )
    .child(
        div()
            .flex_1()
            .min_w_0()
            .child(
                div()
                    .font_weight(fonts::weight(600))
                    .text_color(if erase { on } else { t.text })
                    .child("Apagar tudo"),
            )
            .child(
                div()
                    .text_size(px(13.0))
                    .line_height(px(19.5))
                    .mt(px(4.0))
                    .text_color(if erase { on.opacity(0.85) } else { t.muted })
                    .child(SharedString::from(erase_heading(&who.person))),
            )
            .child(list),
    );

    div()
        .id("remover-dados")
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(keep_card)
        .child(erase_card)
        .into_any_element()
}

/// Uma linha "rótulo / valor" do passo 3.
fn review_row(t: &'static Tokens, label: &'static str, value: impl IntoElement) -> Div {
    div()
        .flex()
        .gap(px(16.0))
        .py(px(12.0))
        .border_t_1()
        .border_color(t.divider)
        .text_size(px(14.0))
        .child(
            div()
                .w(px(96.0))
                .flex_none()
                .text_color(t.muted)
                .child(label),
        )
        .child(text_fill().line_height(px(21.0)).child(value))
}

/// Passo 3: o resumo do que vai acontecer e o aviso dos totais.
fn review_body(
    t: &'static Tokens,
    dialog: &RemoveDialog,
    who: &Subject<'_>,
    orphan: bool,
) -> AnyElement {
    let data = &who.device.data;
    let person = &who.person;
    let mut rows = div().flex().flex_col().child(review_row(
        t,
        "Usuário",
        div()
            .flex()
            .flex_wrap()
            .child(
                div()
                    .font_weight(fonts::weight(600))
                    .child(SharedString::from(person.display_name.clone())),
            )
            .child(SharedString::from(format!(" · {}", person.device_name))),
    ));
    if !orphan {
        rows = rows.child(review_row(
            t,
            "Acesso",
            "Deixa de sincronizar imediatamente",
        ));
    }
    let items = data.total_items(dialog.selected);
    rows = rows.child(review_row(
        t,
        "Dados",
        div()
            .child(
                div()
                    .font_weight(fonts::weight(600))
                    .text_color(t.danger)
                    .child(SharedString::from(format!(
                        "Apagar {}",
                        plural(items, "item", "itens")
                    ))),
            )
            .child(muted_text(t, 13.0, erase_summary(data)).line_height(px(19.5))),
    ));
    div()
        .flex()
        .flex_col()
        .gap(px(22.0))
        .child(rows)
        .child(
            super::mark(div(), "remover-aviso-caixa")
                .flex()
                .gap(px(10.0))
                .px(px(14.0))
                .py(px(12.0))
                .rounded(px(14.0))
                .bg(t.warning.opacity(0.12))
                .text_size(px(13.0))
                .line_height(px(19.5))
                .child(div().flex_none().mt(px(1.0)).child(icon(
                    Icon::Warning,
                    px(18.0),
                    t.warning,
                )))
                .child(
                    super::mark(text_fill(), "remover-aviso-texto")
                        .child(SharedString::from(review_warning(person))),
                ),
        )
        .into_any_element()
}

// ---- toast ----

/// O toast do momento (ou `None`): o "Desfazer" da remoção pendente ou um aviso curto. Posiciona-se
/// no ancestral relativo, a área de conteúdo.
pub fn toast(
    t: &'static Tokens,
    app: &Model,
    state: &Entity<HubState>,
    focus: &RemoveFocus,
) -> Option<AnyElement> {
    let (_, shown, current) = app.motion.toast()?;
    let (title, detail) = split_toast(&shown.text);
    let mut toast = Toast::new("remover-toast", SharedString::from(title.to_string()), t)
        .reduce_motion(app.motion.reduce())
        .entering(current)
        .focus(&focus.toast);
    if let Some(detail) = detail {
        toast = toast.detail(SharedString::from(detail.to_string()));
    }
    let hover = state.clone();
    let close = state.clone();
    // Saindo (`current == false`) o prazo já acabou: sem contagem, sem ação.
    if let (true, Some(pending)) = (shown.undo, app.pending_removal.as_ref()) {
        let now = Instant::now();
        let undo = state.clone();
        toast = toast
            .action("Desfazer", move |_, cx| {
                dispatch_later(&undo, Msg::UndoRemove, cx);
            })
            .seconds_left(pending.countdown.seconds_left(now))
            .bar(pending.countdown.fraction_left(now))
            .on_pause(move |hovered, _, cx| {
                dispatch_later(&hover, Msg::ToastHover(hovered), cx);
            });
    }
    toast = toast.on_close(move |_, cx| dispatch_later(&close, Msg::DismissToast, cx));
    Some(toast.into_any_element())
}

// ---- aviso de aparelhos removidos com dados ----

/// Faixa âmbar no topo do conteúdo: aparelhos removidos que ainda têm dados. Derivada do
/// estado; "Depois" só a esconde nesta sessão.
pub fn orphan_banner(
    t: &'static Tokens,
    app: &Model,
    state: &Entity<HubState>,
    focus: &RemoveFocus,
) -> Option<AnyElement> {
    if app.orphans_postponed || app.confirm_remove.is_some() {
        return None;
    }
    let n = app.orphans().len();
    if n == 0 {
        return None;
    }
    let later = state.clone();
    let decide = state.clone();
    Some(
        div()
            .id("aviso-orfaos")
            .flex()
            .items_center()
            .gap(px(12.0))
            .px(px(16.0))
            .py(px(10.0))
            .rounded(px(16.0))
            .bg(t.warning.opacity(0.12))
            .text_size(px(14.0))
            .child(icon(Icon::Warning, px(18.0), t.warning))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(SharedString::from(orphan_message(n))),
            )
            .child(
                Button::new("aviso-depois", "Depois", Variant::Ghost, t)
                    .ring_gap(t.bg)
                    .focus(&focus.later)
                    .on_click(move |_, cx| dispatch_later(&later, Msg::PostponeOrphans, cx)),
            )
            .child(
                Button::new("aviso-decidir", "Decidir", Variant::Primary, t)
                    .ring_gap(t.bg)
                    .focus(&focus.decide)
                    .on_click(move |_, cx| dispatch_later(&decide, Msg::DecideOrphan, cx)),
            )
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    struct CardProbe {
        checked: bool,
        state: Entity<HubState>,
        handle: FocusHandle,
    }

    impl Render for CardProbe {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            _: &mut gpui::Context<Self>,
        ) -> impl IntoElement {
            div().w(px(400.0)).child(
                super::super::mark(
                    option_card(
                        Tokens::of(true),
                        "cartao-teste",
                        self.checked,
                        &self.handle,
                        &self.state,
                        RemoveChoice::Keep,
                    ),
                    "cartao",
                )
                .child(super::super::mark(div().h(px(40.0)).w_full(), "conteudo")),
            )
        }
    }

    fn card_bounds(checked: bool) -> (gpui::Bounds<gpui::Pixels>, gpui::Bounds<gpui::Pixels>) {
        let dir = tempfile::tempdir().expect("diretorio temporario");
        let (app, _rx, _tx) = app_with(Snapshot::default(), dir.path().to_path_buf());
        let mut cx = TestAppContext::single();
        let state = cx.new(|_| HubState::new(app));
        let (_view, window) = cx.add_window_view(|_, cx| CardProbe {
            checked,
            state,
            handle: cx.focus_handle(),
        });
        window.update(|w, cx| w.draw(cx).clear(cx));
        (
            window.debug_bounds("cartao").expect("cartao"),
            window.debug_bounds("conteudo").expect("conteudo"),
        )
    }

    /// #84 item 1: marcar o cartão (borda de 2 px) não empurra o conteúdo nem muda o tamanho.
    #[test]
    fn cartao_de_opcao_nao_anda_ao_ser_marcado() {
        let (card_off, content_off) = card_bounds(false);
        let (card_on, content_on) = card_bounds(true);
        assert_eq!(card_off.size, card_on.size, "o cartao cresceu ao marcar");
        assert_eq!(
            content_off.origin - card_off.origin,
            content_on.origin - card_on.origin,
            "o conteudo andou ao marcar"
        );
    }

    #[test]
    fn foco_ao_entrar_no_passo_nunca_cai_no_botao_principal() {
        use RemoveChoice::{EraseAll, Keep};
        assert_eq!(
            focus_on_enter(RemoveStep::Confirm, Keep),
            FocusTarget::Dialog
        );
        assert_eq!(focus_on_enter(RemoveStep::Data, Keep), FocusTarget::Keep);
        assert_eq!(
            focus_on_enter(RemoveStep::Data, EraseAll),
            FocusTarget::Erase
        );
        assert_eq!(
            focus_on_enter(RemoveStep::Review, EraseAll),
            FocusTarget::Dialog
        );
    }

    #[test]
    fn indice_do_passo_segue_o_stepper() {
        assert_eq!(STEPS.len(), 3);
        assert_eq!(step_index(RemoveStep::Confirm), 0);
        assert_eq!(step_index(RemoveStep::Data), 1);
        assert_eq!(step_index(RemoveStep::Review), 2);
    }

    #[test]
    fn botao_principal_nomeia_a_acao() {
        let label = |s: &str| s.to_string();
        let (l, v, m) = primary(RemoveStep::Confirm, RemoveChoice::Keep, false, label("x"));
        assert_eq!((l.as_str(), v), ("Continuar", Variant::Primary));
        assert!(matches!(m, Msg::RemoveContinue));
        let (l, _, m) = primary(RemoveStep::Data, RemoveChoice::EraseAll, false, label("x"));
        assert_eq!(l, "Continuar");
        assert!(matches!(m, Msg::RemoveContinue));
        let (l, v, m) = primary(
            RemoveStep::Review,
            RemoveChoice::EraseAll,
            false,
            label("Remover e apagar 44 itens"),
        );
        assert_eq!(
            (l.as_str(), v),
            ("Remover e apagar 44 itens", Variant::DangerFilled)
        );
        assert!(matches!(m, Msg::ConfirmRemove));
        // Aparelho já removido com "Manter tudo": a ação é essa, não "Continuar".
        let (l, _, _) = primary(RemoveStep::Data, RemoveChoice::Keep, true, label("x"));
        assert_eq!(l, "Manter tudo");
    }

    #[test]
    fn voltar_nao_existe_onde_nao_ha_passo_antes() {
        assert!(!has_back(RemoveStep::Confirm, false));
        assert!(has_back(RemoveStep::Data, false));
        // Aparelho removido começa em Dados.
        assert!(!has_back(RemoveStep::Data, true));
        assert!(has_back(RemoveStep::Review, true));
    }

    // ---- montagem ----

    use gpui::{Render, TestAppContext, Window};

    use crate::hub::snapshot::{DeviceView, Snapshot};
    use crate::store::erase::DeviceData;
    use crate::ui_model::app::tests::app_with;
    use crate::ui_model::app::update;

    struct Probe {
        state: Entity<HubState>,
        focus: RemoveFocus,
        dark: bool,
    }

    impl Render for Probe {
        fn render(&mut self, _: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
            let app = &self.state.read(cx).app;
            let t = Tokens::of(self.dark);
            div()
                .relative()
                .w(px(1200.0))
                .h(px(900.0))
                .flex()
                .flex_col()
                .children(orphan_banner(t, app, &self.state, &self.focus))
                .children(dialog(t, app, &self.state, &self.focus))
                .children(toast(t, app, &self.state, &self.focus))
        }
    }

    fn mount(app: Model, dark: bool) {
        let mut cx = TestAppContext::single();
        let state = cx.new(|_| HubState::new(app));
        let (_view, window) = cx.add_window_view(|_, cx| Probe {
            state,
            focus: RemoveFocus::new(cx),
            dark,
        });
        window.update(|w, cx| w.draw(cx).clear(cx));
    }

    fn device(id: &str, revoked: bool) -> DeviceView {
        DeviceView {
            device_id: id.into(),
            name: "Galaxy A54".into(),
            paired_at: "2026-08-14T12:00:00Z".into(),
            revoked,
            data: DeviceData {
                budgets: 1,
                transactions: 4_688,
                internal_transfers: 3,
                reserves: 1,
                reserve_movements: 2,
                recurrences: 2,
                adjustments: 1,
                ..DeviceData::default()
            },
            ..DeviceView::default()
        }
    }

    fn model(dir: &std::path::Path, devices: Vec<DeviceView>) -> Model {
        let snap = Snapshot {
            devices,
            ..Snapshot::default()
        };
        let (mut app, _rx, _tx) = app_with(snap, dir.to_path_buf());
        app.refresh_people();
        app
    }

    /// Monta um modelo novo, aplica as mensagens e desenha (o `App` não é `Clone`).
    fn scene(devices: Vec<DeviceView>, msgs: &[Msg], dark: bool, check: impl FnOnce(&Model)) {
        let dir = tempfile::tempdir().unwrap();
        let mut app = model(dir.path(), devices);
        for m in msgs {
            let _ = update(&mut app, m.clone());
        }
        check(&app);
        mount(app, dark);
    }

    #[test]
    fn monta_os_passos_o_orfao_o_toast_e_o_aviso_nos_dois_temas() {
        use Msg::{AskRemove, ChooseRemove, ConfirmRemove, RemoveContinue, UndoRemove};
        let ask = || AskRemove("D1".into());
        let erase = || ChooseRemove(RemoveChoice::EraseAll);
        let step = |m: &Model| m.confirm_remove.as_ref().map(|x| x.step);
        for dark in [true, false] {
            let d = || vec![device("D1", false)];
            let o = || vec![device("D1", true)];
            scene(d(), &[ask()], dark, |m| {
                assert_eq!(step(m), Some(RemoveStep::Confirm));
            });
            scene(d(), &[ask(), RemoveContinue], dark, |_| {});
            scene(d(), &[ask(), RemoveContinue, erase()], dark, |_| {});
            scene(
                d(),
                &[ask(), RemoveContinue, erase(), RemoveContinue],
                dark,
                |m| {
                    assert_eq!(step(m), Some(RemoveStep::Review));
                },
            );
            scene(d(), &[ask(), RemoveContinue, ConfirmRemove], dark, |m| {
                assert!(m.pending_removal.is_some() && m.motion.toast().is_some());
            });
            scene(
                d(),
                &[ask(), RemoveContinue, ConfirmRemove, UndoRemove],
                dark,
                |_| {},
            );
            scene(o(), &[], dark, |m| assert_eq!(m.orphans().len(), 1));
            scene(o(), &[ask()], dark, |m| {
                assert_eq!(step(m), Some(RemoveStep::Data));
            });
            scene(o(), &[ask(), erase()], dark, |_| {});
        }
    }

    /// A janela minima do hub (960x640): so o dialogo, sobre uma area de 960x640.
    struct SmallProbe {
        state: Entity<HubState>,
        focus: RemoveFocus,
    }

    impl Render for SmallProbe {
        fn render(&mut self, _: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
            let app = &self.state.read(cx).app;
            div().relative().w(px(960.0)).h(px(640.0)).children(dialog(
                Tokens::of(true),
                app,
                &self.state,
                &self.focus,
            ))
        }
    }

    #[test]
    fn dados_com_apagar_tudo_em_960x640_cabe_na_janela_com_a_margem() {
        use Msg::{AskRemove, ChooseRemove, RemoveContinue};
        let dir = tempfile::tempdir().unwrap();
        let mut app = model(dir.path(), vec![device("D1", false)]);
        for m in [
            AskRemove("D1".into()),
            RemoveContinue,
            ChooseRemove(RemoveChoice::EraseAll),
        ] {
            let _ = update(&mut app, m);
        }
        assert_eq!(
            app.confirm_remove.as_ref().map(|x| x.step),
            Some(RemoveStep::Data)
        );
        let mut cx = TestAppContext::single();
        let state = cx.new(|_| HubState::new(app));
        let (_view, window) = cx.add_window_view(|_, cx| SmallProbe {
            state,
            focus: RemoveFocus::new(cx),
        });
        window.update(|w, cx| w.draw(cx).clear(cx));
        let dialogo = window.debug_bounds("modal-dialog").expect("dialogo");
        let top = f32::from(dialogo.origin.y);
        let bottom = f32::from(dialogo.origin.y + dialogo.size.height);
        let margin = crate::gui::components::modal::MARGIN;
        assert!(top >= margin - 0.5, "o dialogo subiu demais: {top}");
        assert!(
            bottom <= 640.0 - margin + 0.5,
            "o dialogo desceu demais: {bottom}"
        );
    }

    #[test]
    fn revisar_em_960x640_quebra_o_aviso_na_caixa_e_cabe_na_janela() {
        use Msg::{AskRemove, ChooseRemove, RemoveContinue};
        let dir = tempfile::tempdir().unwrap();
        let mut app = model(dir.path(), vec![device("D1", false)]);
        for m in [
            AskRemove("D1".into()),
            RemoveContinue,
            ChooseRemove(RemoveChoice::EraseAll),
            RemoveContinue,
        ] {
            let _ = update(&mut app, m);
        }
        let mut cx = TestAppContext::single();
        let state = cx.new(|_| HubState::new(app));
        let (_view, window) = cx.add_window_view(|_, cx| SmallProbe {
            state,
            focus: RemoveFocus::new(cx),
        });
        window.update(|w, cx| w.draw(cx).clear(cx));
        let mut b = |n: &'static str| window.debug_bounds(n).unwrap_or_else(|| panic!("{n}"));
        let (caixa, texto, dialogo) = (
            b("remover-aviso-caixa"),
            b("remover-aviso-texto"),
            b("modal-dialog"),
        );
        let right = |r: &gpui::Bounds<gpui::Pixels>| f32::from(r.origin.x + r.size.width);
        let bottom = |r: &gpui::Bounds<gpui::Pixels>| f32::from(r.origin.y + r.size.height);
        assert!(
            right(&texto) <= right(&caixa),
            "o aviso passou da caixa amarela"
        );
        assert!(
            right(&caixa) <= right(&dialogo),
            "a caixa passou do dialogo"
        );
        assert!(bottom(&dialogo) <= 640.0, "o dialogo passou da janela");
        assert!(f32::from(dialogo.origin.y) >= 0.0, "o dialogo subiu demais");
    }
}
