//! Dialogo do design (artboards Remover, Assistente): scrim sobre a janela e cartao de 520 px.
//!
//! O `Modal` preenche o ancestral posicionado (a view raiz da janela deve ser `relative`). Fecha
//! pelo X, pelo clique no scrim e por Esc, sempre chamando o mesmo `on_close`: quem desenha
//! decide o `Msg` (fechar, voltar um passo, cancelar). O overlay inteiro captura o mouse, para o
//! clique no scrim nunca "vazar" para um botao da tela por baixo.
//!
//! Quatro faixas: cabecalho (stepper, X e titulo), introducao opcional (`intro`), corpo (os
//! `child`) e rodape (`footer`). O cartao
//! nunca passa da altura da janela menos `MARGIN` de cada lado; quando o conteudo nao cabe, so o
//! corpo rola e o rodape com os botoes continua a vista. Sem isso, num 960x640 o X ia para cima
//! da barra de titulo e o "Continuar" saia pela borda de baixo, inalcancavel.

use std::rc::Rc;

use gpui::{
    AnyElement, App, ClickEvent, ElementId, FocusHandle, IntoElement, KeyDownEvent, ParentElement,
    RenderOnce, Role, SharedString, Styled as _, Window, div, prelude::*, px,
};

use super::button::IconButton;
use crate::gui::fonts;
use crate::gui::icons::Icon;
use crate::gui::motion;
use crate::gui::theme::Tokens;

/// Largura do cartao, raio e preenchimento: medidas do artboard Remover.
pub const WIDTH: f32 = 520.0;
pub const RADIUS: f32 = 24.0;
pub const PADDING: f32 = 28.0;
/// Folga entre o cartao e a borda da janela, nos quatro lados. Define a altura maxima do cartao
/// (altura da janela menos duas margens) e impede que ele encoste na barra de titulo.
pub const MARGIN: f32 = 24.0;

type Close = Rc<dyn Fn(&mut Window, &mut App) + 'static>;

#[derive(IntoElement)]
pub struct Modal {
    id: ElementId,
    tokens: &'static Tokens,
    title: Option<SharedString>,
    header: Option<AnyElement>,
    on_close: Option<Close>,
    reduce_motion: bool,
    width: f32,
    focus: Option<FocusHandle>,
    close_focus: Option<FocusHandle>,
    intro: Option<AnyElement>,
    footer: Option<AnyElement>,
    children: Vec<AnyElement>,
}

impl Modal {
    pub fn new(id: impl Into<ElementId>, tokens: &'static Tokens) -> Modal {
        Modal {
            id: id.into(),
            tokens,
            title: None,
            header: None,
            on_close: None,
            reduce_motion: false,
            width: WIDTH,
            focus: None,
            close_focus: None,
            intro: None,
            footer: None,
            children: Vec::new(),
        }
    }

    /// `h2` de 22 px logo abaixo do cabecalho.
    pub fn title(mut self, title: impl Into<SharedString>) -> Modal {
        self.title = Some(title.into());
        self
    }

    /// Ao lado do X (normalmente um `Stepper`); sem ele o X vai para a direita sozinho.
    pub fn header(mut self, header: impl IntoElement) -> Modal {
        self.header = Some(header.into_any_element());
        self
    }

    pub fn on_close(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Modal {
        self.on_close = Some(Rc::new(f));
        self
    }

    pub fn reduce_motion(mut self, reduce: bool) -> Modal {
        self.reduce_motion = reduce;
        self
    }

    /// Largura do cartao quando o artboard foge dos 520 (Assistente usa 540).
    pub fn width(mut self, width: f32) -> Modal {
        self.width = width;
        self
    }

    /// Foco do dialogo: sem ele o Esc so chega se um filho (campo, botao) estiver focado.
    pub fn focus(mut self, handle: &FocusHandle) -> Modal {
        self.focus = Some(handle.clone());
        self
    }
}

impl Modal {
    /// Foco do X ("Fechar e cancelar"): crie com `tab_stop(true)` para o Tab chegar nele.
    pub fn close_focus(mut self, handle: &FocusHandle) -> Modal {
        self.close_focus = Some(handle.clone());
        self
    }
}

impl Modal {
    /// Texto de apoio logo abaixo do titulo, mais colado a ele que o corpo (vao de 14 em vez de
    /// 22). Fica numa faixa propria, fora da rolagem: dentro do corpo o recuo negativo poria a
    /// primeira linha acima do limite do `overflow` e a rolagem cortaria o acento e o topo das
    /// letras.
    pub fn intro(mut self, intro: impl IntoElement) -> Modal {
        self.intro = Some(intro.into_any_element());
        self
    }
}

impl Modal {
    /// Faixa fixa embaixo (botoes): fica fora da rolagem, sempre visivel. Os `child` formam o
    /// corpo, que e o unico que rola quando o cartao nao cabe na janela.
    pub fn footer(mut self, footer: impl IntoElement) -> Modal {
        self.footer = Some(footer.into_any_element());
        self
    }
}

impl ParentElement for Modal {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

/// `escape` fecha; qualquer outra tecla segue para os filhos.
pub fn closes_on(key: &str) -> bool {
    key == "escape"
}

impl RenderOnce for Modal {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let t = self.tokens;
        let close_on_scrim = self.on_close.clone();
        let close_on_x = self.on_close.clone();
        let close_on_key = self.on_close;

        let scrim = div()
            .id("modal-scrim")
            .absolute()
            .inset_0()
            .bg(t.scrim)
            .when_some(close_on_scrim, |d, f| {
                d.on_click(move |_: &ClickEvent, window, cx| f(window, cx))
            });

        let mut close = IconButton::new("modal-close", Icon::Close, t)
            .glyph_size(18.0)
            // O design pinta o X do dialogo em `muted`, nao no `text` padrao.
            .glyph_color(t.muted)
            .aria_label("Fechar e cancelar")
            .ring_gap(t.surface);
        if let Some(h) = &self.close_focus {
            close = close.focus(h);
        }
        if let Some(f) = close_on_x {
            close = close.on_click(move |window, cx| f(window, cx));
        }

        let top = div()
            .flex()
            .items_center()
            .gap(px(16.0))
            .child(
                self.header
                    .unwrap_or_else(|| div().flex_1().into_any_element()),
            )
            .child(div().flex_none().child(close));

        let has_body = !self.children.is_empty();
        let body = div()
            .id("modal-body")
            .flex()
            .flex_col()
            .gap(px(22.0))
            // Encolhe antes do cabecalho e do rodape (`flex_none`): sem `min_h_0` o minimo de um
            // item flex e o conteudo inteiro e a rolagem nunca aparece.
            .min_h_0()
            .overflow_y_scroll()
            // Folga para o anel de foco dos campos nao ser cortado pela rolagem.
            .p(px(3.0))
            .m(px(-3.0))
            .children(self.children);
        #[cfg(test)]
        let body = body.debug_selector(|| "modal-body".to_string());

        let dialog = div()
            .id("modal-dialog")
            .role(Role::Dialog)
            .flex()
            .flex_col()
            .gap(px(22.0))
            .w(px(self.width))
            .max_w_full()
            .max_h_full()
            .p(px(PADDING))
            .rounded(px(RADIUS))
            .bg(t.surface)
            .border_1()
            .border_color(t.divider)
            .shadow(vec![t.dialog_shadow.clone()])
            .text_color(t.text)
            // O cartao e irmao do scrim: sem `occlude` o clique dentro dele tambem chegaria ao
            // scrim e fecharia o dialogo.
            .occlude()
            .child(top.flex_none())
            .when_some(self.title, |d, title| {
                d.child(
                    div()
                        .flex_none()
                        .text_size(px(22.0))
                        .line_height(px(27.5))
                        .font_weight(fonts::weight(600))
                        .child(title),
                )
            })
            .when_some(self.intro, |d, intro| {
                let strip = div().flex_none().mt(px(-8.0)).child(intro);
                #[cfg(test)]
                let strip = {
                    use gpui::InteractiveElement;
                    strip
                        .id("modal-intro")
                        .debug_selector(|| "modal-intro".to_string())
                };
                d.child(strip)
            })
            .when(has_body, |d| d.child(body))
            .when_some(self.footer, |d, footer| {
                d.child(div().flex_none().child(footer))
            });
        #[cfg(test)]
        let dialog = {
            use gpui::InteractiveElement;
            dialog.debug_selector(|| "modal-dialog".to_string())
        };

        div()
            .id(self.id)
            .absolute()
            .inset_0()
            // A margem fica no contêiner: o `max_h_full` do cartao e relativo a area dentro dela.
            .p(px(MARGIN))
            .flex()
            .items_center()
            .justify_center()
            .occlude()
            .when_some(self.focus, |d, h| d.track_focus(&h))
            .on_key_down(move |event: &KeyDownEvent, window, cx| {
                if let Some(f) = &close_on_key
                    && closes_on(&event.keystroke.key)
                {
                    cx.stop_propagation();
                    f(window, cx);
                }
            })
            .child(motion::scrim_in(
                scrim,
                "modal-scrim-in",
                self.reduce_motion,
            ))
            .child(dialog)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn so_escape_fecha() {
        assert!(closes_on("escape"));
        assert!(!closes_on("enter"));
        assert!(!closes_on("tab"));
    }

    #[test]
    fn medidas_do_artboard_remover() {
        assert_eq!((WIDTH, RADIUS, PADDING), (520.0, 24.0, 28.0));
    }

    // ---- medida ----

    use gpui::{Render, TestAppContext, Window};

    use crate::gui::theme::Tokens;

    /// Janela de 960x640 (o minimo do hub) com um dialogo de corpo `body_h` px de altura.
    struct Probe {
        body_h: f32,
    }

    impl Render for Probe {
        fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
            div().relative().w(px(960.0)).h(px(640.0)).child(
                Modal::new("teste-modal", Tokens::of(true))
                    .title("Remover Lucas do hub?")
                    .intro(
                        div()
                            .h(px(22.0))
                            .debug_selector(|| "intro-teste".to_string()),
                    )
                    .reduce_motion(true)
                    .child(
                        div()
                            .id("corpo-teste")
                            .h(px(self.body_h))
                            .debug_selector(|| "corpo-teste".to_string()),
                    )
                    .footer(
                        div()
                            .h(px(40.0))
                            .debug_selector(|| "rodape-teste".to_string()),
                    ),
            )
        }
    }

    fn bounds(body_h: f32) -> (gpui::Bounds<gpui::Pixels>, gpui::Bounds<gpui::Pixels>) {
        let mut cx = TestAppContext::single();
        let (_view, window) = cx.add_window_view(|_, _| Probe { body_h });
        window.update(|w, cx| w.draw(cx).clear(cx));
        (
            window.debug_bounds("modal-dialog").expect("dialogo"),
            window.debug_bounds("rodape-teste").expect("rodape"),
        )
    }

    #[test]
    fn dialogo_alto_nao_passa_da_janela_e_o_rodape_fica_a_vista() {
        let (dialog, footer) = bounds(2000.0);
        let (top, bottom) = (
            f32::from(dialog.origin.y),
            f32::from(dialog.origin.y + dialog.size.height),
        );
        assert!(top >= MARGIN - 0.5, "o dialogo sobe demais: {top}");
        assert!(
            bottom <= 640.0 - MARGIN + 0.5,
            "o dialogo desce demais: {bottom}"
        );
        let footer_bottom = f32::from(footer.origin.y + footer.size.height);
        assert!(footer_bottom <= bottom, "o rodape saiu do dialogo");
        assert_eq!(f32::from(footer.size.height), 40.0, "o rodape encolheu");
    }

    #[test]
    fn introducao_fica_fora_do_corpo_que_rola() {
        let mut cx = TestAppContext::single();
        let (_view, window) = cx.add_window_view(|_, _| Probe { body_h: 2000.0 });
        window.update(|w, cx| w.draw(cx).clear(cx));
        let intro = window.debug_bounds("intro-teste").expect("introducao");
        let body = window.debug_bounds("modal-body").expect("corpo");
        // O recorte da rolagem e o limite do corpo: a introducao nao pode comecar acima dele
        // nem entrar nele, senao a primeira linha perde o topo (acento do "A" de "Analise").
        let intro_bottom = f32::from(intro.origin.y + intro.size.height);
        assert!(
            intro_bottom <= f32::from(body.origin.y) + 3.5,
            "a introducao invade o corpo rolavel: fim {intro_bottom}, corpo {}",
            f32::from(body.origin.y)
        );
        assert_eq!(f32::from(intro.size.height), 22.0);
    }

    #[test]
    fn dialogo_curto_mantem_a_altura_natural() {
        let (dialog, _) = bounds(100.0);
        let h = f32::from(dialog.size.height);
        assert!(h < 640.0 - 2.0 * MARGIN - 100.0, "o dialogo esticou: {h}");
        // O corpo cabe inteiro: nada de rolagem nem de encolher abaixo dos 100 px.
        let mut cx = TestAppContext::single();
        let (_view, window) = cx.add_window_view(|_, _| Probe { body_h: 100.0 });
        window.update(|w, cx| w.draw(cx).clear(cx));
        let body = window.debug_bounds("corpo-teste").expect("corpo");
        assert_eq!(f32::from(body.size.height), 100.0);
    }
}
