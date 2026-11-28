//! Barra de progresso de 6 px em pilula.

use gpui::{App, Hsla, IntoElement, ParentElement, RenderOnce, Styled, Window, div, px, relative};

use crate::gui::theme::Tokens;

/// Fracao 0..=1 do preenchimento. Total zero ou negativo (reserva sem meta) e barra vazia, nunca
/// NaN: `relative(NaN)` desenharia largura indefinida.
pub fn fraction(value: f64, total: f64) -> f32 {
    if total <= 0.0 || !value.is_finite() || !total.is_finite() {
        return 0.0;
    }
    (value / total).clamp(0.0, 1.0) as f32
}

#[derive(IntoElement)]
pub struct Progress {
    fraction: f32,
    fill: Option<Hsla>,
    track: Option<Hsla>,
    height: f32,
    tokens: &'static Tokens,
}

impl Progress {
    pub fn new(value: f64, total: f64, tokens: &'static Tokens) -> Progress {
        Progress {
            fraction: fraction(value, total),
            fill: None,
            track: None,
            height: 6.0,
            tokens,
        }
    }

    pub fn fill(mut self, color: Hsla) -> Progress {
        self.fill = Some(color);
        self
    }

    /// Altura da barra em px (padrao 6; o Dashboard usa 8, como o design).
    pub fn height(mut self, px: f32) -> Progress {
        self.height = px;
        self
    }

    /// Trilho sobre um card que nao e `surface` (o do Negocio).
    #[allow(dead_code)] // usado na Tarefa 39a (so o card Negocio o usaria; a 18 nao usou, a 39a remove se ninguem usar)
    pub fn track(mut self, color: Hsla) -> Progress {
        self.track = Some(color);
        self
    }
}

impl RenderOnce for Progress {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let t = self.tokens;
        div()
            .h(px(self.height))
            .w_full()
            .rounded_full()
            .bg(self.track.unwrap_or(t.divider))
            .overflow_hidden()
            .child(
                div()
                    .h_full()
                    .w(relative(self.fraction))
                    .rounded_full()
                    .bg(self.fill.unwrap_or(t.accent)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fracao_limita_e_nunca_e_nan() {
        assert_eq!(fraction(50.0, 100.0), 0.5);
        assert_eq!(fraction(150.0, 100.0), 1.0);
        assert_eq!(fraction(-5.0, 100.0), 0.0);
        assert_eq!(fraction(5.0, 0.0), 0.0);
        assert_eq!(fraction(f64::NAN, 10.0), 0.0);
        assert_eq!(fraction(1.0, f64::INFINITY), 0.0);
    }
}
