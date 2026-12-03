//! Desenha a resposta do assistente: a lista de blocos de `ui_model::analysis::parse_reply`
//! (ja com a mascara de "Ocultar valores" aplicada por `masked_reply`) vira elementos do GPUI.
//!
//! Este modulo **nao decide nada sobre valores**: desenha exatamente o texto que recebe. Quem
//! garante que o numero real nao chega aqui com o olho fechado e o `masked_reply`, que confere
//! o resultado do parse contra a mascara do texto cru. Por isso nao ha segundo parse nem
//! formatacao de dinheiro neste arquivo.

use gpui::{
    AnyElement, FontStyle, HighlightStyle, Hsla, IntoElement, ParentElement as _, SharedString,
    Styled as _, StyledText, div, prelude::*, px,
};

use crate::gui::fonts;
use crate::gui::icons::{Icon, icon};
use crate::gui::theme::Tokens;
use crate::ui_model::analysis::{ListItem, MaskedReply, ReplyBlock, ReplyView, Span};

/// Corpo da resposta: 14/22,4 (`line-height: 1.6` do design).
const SIZE: f32 = 14.0;
const LINE: f32 = 22.4;
/// Espaco entre blocos (`margin-bottom: 8px` dos paragrafos).
const GAP: f32 = 8.0;

pub fn view(t: &'static Tokens, reply: &MaskedReply) -> AnyElement {
    match &reply.shown {
        ReplyView::Blocks(blocks) => blocks_view(t, blocks),
        ReplyView::Plain(text) => plain(t, text),
    }
}

/// Texto puro, uma linha de tela por linha do texto: o que a mascara nao pode garantir como
/// Markdown sai assim, sem enfeite.
pub fn plain(t: &'static Tokens, text: &str) -> AnyElement {
    let mut col = div().flex().flex_col().gap(px(2.0)).text_color(t.text);
    for line in text.lines() {
        col = col.child(
            div()
                .min_h(px(LINE))
                .text_size(px(SIZE))
                .line_height(px(LINE))
                .child(SharedString::from(line.to_string())),
        );
    }
    col.into_any_element()
}

/// Texto chegando: como `plain`, com " |" no fim. O cursor pisca trocando a cor (aceso ou
/// transparente) sem sair do texto: tirar o trecho reflowaria a ultima linha a cada piscada.
pub fn plain_cursor(t: &'static Tokens, text: &str, on: bool) -> AnyElement {
    let mut lines: Vec<&str> = text.lines().collect();
    let last = lines.pop().unwrap_or("");
    let mut col = div().flex().flex_col().gap(px(2.0)).text_color(t.text);
    for line in lines {
        col = col.child(
            div()
                .min_h(px(LINE))
                .text_size(px(SIZE))
                .line_height(px(LINE))
                .child(SharedString::from(line.to_string())),
        );
    }
    let shown = format!("{last} |");
    let from = shown.len() - 2;
    let color = if on { t.accent } else { t.accent.opacity(0.0) };
    let styled = StyledText::new(SharedString::from(shown)).with_highlights([(
        from..from + 2,
        HighlightStyle {
            color: Some(color),
            ..HighlightStyle::default()
        },
    )]);
    col.child(
        div()
            .min_h(px(LINE))
            .text_size(px(SIZE))
            .line_height(px(LINE))
            .child(styled),
    )
    .into_any_element()
}

pub fn blocks_view(t: &'static Tokens, blocks: &[ReplyBlock]) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(px(GAP))
        .min_w_0()
        .text_color(t.text)
        .children(blocks.iter().map(|b| block(t, b)))
        .into_any_element()
}

fn block(t: &'static Tokens, b: &ReplyBlock) -> AnyElement {
    match b {
        ReplyBlock::Heading { level, spans } => {
            let size = match level {
                1 => 18.0,
                2 => 16.0,
                _ => 15.0,
            };
            div()
                .mt(px(4.0))
                .text_size(px(size))
                .line_height(px(size * 1.4))
                .font_weight(fonts::weight(600))
                .child(styled(t, spans))
                .into_any_element()
        }
        ReplyBlock::Paragraph(spans) => div()
            .text_size(px(SIZE))
            .line_height(px(LINE))
            .child(styled(t, spans))
            .into_any_element(),
        ReplyBlock::CodeBlock(lines) => div()
            .flex()
            .flex_col()
            .p(px(12.0))
            .rounded(px(12.0))
            .bg(t.surface_2)
            .font_family(crate::gui::components::text_field::MONO)
            .text_size(px(13.0))
            .line_height(px(19.5))
            .children(lines.iter().map(|l| {
                div()
                    .min_h(px(19.5))
                    .child(SharedString::from(l.trim_end_matches('\n').to_string()))
            }))
            .into_any_element(),
        ReplyBlock::List { first, items } => list(t, *first, items),
        ReplyBlock::Quote(inner) => div()
            .pl(px(12.0))
            .border_l_2()
            .border_color(t.divider)
            .text_color(t.muted)
            .child(blocks_view(t, inner))
            .into_any_element(),
        ReplyBlock::Rule => div()
            .h(px(1.0))
            .my(px(4.0))
            .bg(t.divider)
            .into_any_element(),
        ReplyBlock::Table(rows) => table(t, rows),
    }
}

fn list(t: &'static Tokens, first: Option<u64>, items: &[ListItem]) -> AnyElement {
    let mut col = div().flex().flex_col().gap(px(4.0));
    for (i, item) in items.iter().enumerate() {
        let marker: AnyElement = match (item.task, first) {
            (Some(done), _) => check_box(t, done),
            (None, Some(n)) => div()
                .flex_none()
                .w(px(24.0))
                .text_size(px(SIZE))
                .line_height(px(LINE))
                .text_color(t.muted)
                .child(SharedString::from(format!("{}.", n + i as u64)))
                .into_any_element(),
            (None, None) => div()
                .flex_none()
                .w(px(24.0))
                .flex()
                .justify_center()
                .pt(px(9.0))
                .child(div().size(px(5.0)).rounded_full().bg(t.muted))
                .into_any_element(),
        };
        col = col.child(
            div()
                .flex()
                .items_start()
                .child(marker)
                .child(div().flex_1().min_w_0().child(blocks_view(t, &item.blocks))),
        );
    }
    col.into_any_element()
}

/// Caixinha de tarefa: marcada em `accent` com o visto, ou so o contorno.
fn check_box(t: &'static Tokens, done: bool) -> AnyElement {
    div()
        .flex_none()
        .w(px(24.0))
        .pt(px(4.0))
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .size(px(14.0))
                .rounded(px(4.0))
                .border_1()
                .border_color(if done { t.accent } else { t.muted })
                .when(done, |d| {
                    d.bg(t.accent).child(icon(Icon::CheckW3, px(9.0), t.bg))
                }),
        )
        .into_any_element()
}

/// Tabela: a primeira linha e o cabecalho (peso 600), colunas de largura igual.
fn table(t: &'static Tokens, rows: &[Vec<Vec<Span>>]) -> AnyElement {
    let mut col = div()
        .flex()
        .flex_col()
        .rounded(px(12.0))
        .border_1()
        .border_color(t.divider)
        .overflow_hidden();
    for (r, row) in rows.iter().enumerate() {
        col = col.child(
            div()
                .flex()
                .when(r > 0, |d| d.border_t_1().border_color(t.divider))
                .when(r == 0, |d| {
                    d.bg(t.surface_2).font_weight(fonts::weight(600))
                })
                .children(row.iter().map(|cell| {
                    div()
                        .flex_1()
                        .min_w_0()
                        .px(px(10.0))
                        .py(px(6.0))
                        .text_size(px(13.0))
                        .line_height(px(19.5))
                        .child(styled(t, cell))
                })),
        );
    }
    col.into_any_element()
}

/// O estilo de cada trecho: negrito, italico e codigo viram destaques sobre o texto inteiro.
/// O destaque nao troca a familia da fonte, entao "codigo" sai com fundo e cor, sem mono.
fn styled(t: &Tokens, spans: &[Span]) -> StyledText {
    let (text, marks) = highlights(t.text, t.surface_2, spans);
    StyledText::new(SharedString::from(text)).with_highlights(marks)
}

/// Texto concatenado e os intervalos (em bytes) com o estilo de cada trecho. Separado de
/// `styled` para o teste conferir os intervalos sem janela.
fn highlights(
    fg: Hsla,
    code_bg: Hsla,
    spans: &[Span],
) -> (String, Vec<(std::ops::Range<usize>, HighlightStyle)>) {
    let mut text = String::new();
    let mut marks = Vec::new();
    for s in spans {
        let start = text.len();
        text.push_str(&s.text);
        if s.text.is_empty() || !(s.bold || s.italic || s.code) {
            continue;
        }
        let mut style = HighlightStyle::default();
        if s.bold {
            style.font_weight = Some(fonts::weight(700));
        }
        if s.italic {
            style.font_style = Some(FontStyle::Italic);
        }
        if s.code {
            style.background_color = Some(code_bg);
            style.color = Some(fg);
        }
        marks.push((start..text.len(), style));
    }
    (text, marks)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::theme::{DARK, LIGHT};
    use crate::ui_model::analysis::masked_reply;
    use gpui::{Render, TestAppContext, Window};

    fn span(text: &str, bold: bool, italic: bool, code: bool) -> Span {
        Span {
            text: text.into(),
            bold,
            italic,
            code,
        }
    }

    #[test]
    fn intervalos_cobrem_so_o_trecho_estilizado() {
        let spans = [
            span("Lazer: ", true, false, false),
            span("R$ 864,95", false, false, false),
            span(" e ", false, false, false),
            span("x", false, true, true),
        ];
        for t in [&DARK, &LIGHT] {
            let (text, marks) = highlights(t.text, t.surface_2, &spans);
            assert_eq!(text, "Lazer: R$ 864,95 e x");
            let got: Vec<&str> = marks.iter().map(|(r, _)| &text[r.clone()]).collect();
            assert_eq!(got, ["Lazer: ", "x"]);
            assert_eq!(marks[0].1.font_weight, Some(fonts::weight(700)));
            assert_eq!(marks[1].1.font_style, Some(FontStyle::Italic));
            assert_eq!(marks[1].1.background_color, Some(t.surface_2));
        }
    }

    #[test]
    fn trecho_com_acento_usa_bytes_e_nao_caracteres() {
        let spans = [
            span("Atenção ", false, false, false),
            span("já", true, false, false),
        ];
        let (text, marks) = highlights(DARK.text, DARK.surface_2, &spans);
        assert_eq!(&text[marks[0].0.clone()], "já");
    }

    struct Probe {
        dark: bool,
        reply: MaskedReply,
    }

    impl Render for Probe {
        fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
            let t = Tokens::of(self.dark);
            div().w(px(380.0)).child(view(t, &self.reply))
        }
    }

    const SAMPLE: &str = "# Titulo\n\nPelos totais:\n\n- **Lazer:** R$ 864,95 para R$ 800,00\n\
        - [x] feito\n- [ ] a fazer\n\n1. um\n2. dois\n\n> citacao\n\n---\n\n`codigo` e *italico*\n\n\
        ```\nlinha 1\nlinha 2\n```\n\n| a | b |\n|---|---|\n| 1 | 2 |\n";

    #[test]
    fn monta_todos_os_blocos_com_e_sem_mascara() {
        for dark in [true, false] {
            for hidden in [false, true] {
                let mut cx = TestAppContext::single();
                let reply = masked_reply(SAMPLE, hidden);
                let (_view, window) = cx.add_window_view(|_, _| Probe { dark, reply });
                window.update(|w, cx| w.draw(cx).clear(cx));
            }
            // Texto puro (a mascara nao garantiu os blocos).
            let mut cx = TestAppContext::single();
            let reply = MaskedReply {
                shown: ReplyView::Plain("linha 1\nlinha 2".into()),
                copy: "linha 1\nlinha 2".into(),
            };
            let (_view, window) = cx.add_window_view(|_, _| Probe { dark, reply });
            window.update(|w, cx| w.draw(cx).clear(cx));
        }
    }
}
