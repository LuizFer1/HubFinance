//! Valor em dinheiro do design: "R$" a 0,6em/500/opacidade 0,6 e o numero ao lado.
//!
//! **O componente so desenha.** Quem decide a mascara e o view-model (`dashboard::money`: `MASK`
//! "R$ •••••", `AXIS_MASK` "•••"): o texto que chega ja e a mascara e nunca contem o valor. A
//! unica decisao daqui e **separar o "R$"** para dar a ele o tamanho menor, e reconhecer a
//! mascara (so pontos) para o leitor de tela ouvir "valor oculto" em vez de "ponto ponto...".
//! Ter uma segunda mascara aqui duplicaria a do view-model e as duas poderiam divergir.

use gpui::{
    App, ElementId, Hsla, InteractiveElement, IntoElement, ParentElement, RenderOnce, Role,
    SharedString, StatefulInteractiveElement, Styled, Window, div, px, relative,
};

use crate::gui::fonts;
use crate::gui::theme::Tokens;

/// Rotulo de acessibilidade do valor oculto (spec 6.9).
pub const HIDDEN_LABEL: &str = "valor oculto";

/// Tamanhos do design (px): total do dashboard, cards, linhas, secundario e tabela.
pub const SIZES: [f32; 5] = [48.0, 30.0, 20.0, 15.0, 14.0];

/// `line-height: 1.05` dos valores no design: sem ele cada valor usa a altura de linha padrao e
/// os cards ficam mais altos que o artboard.
pub const LINE_HEIGHT: f32 = 1.05;

/// "R$" menor (0,6em/500/opacidade 0,6)? No design so os tamanhos 15/20/30/48 levam o span
/// interno; as linhas de tabela, "Recentes", tooltip e "Depois:" (12/13/14) desenham "R$" no
/// tamanho e peso do valor. A mascara encolhe o "R$" em qualquer tamanho (`.oculto .v::before`).
pub fn small_currency(size: f32, masked: bool) -> bool {
    size >= 15.0 || masked
}

/// O "R$" deste valor sai menor? Mascara sempre (o "R$" da mascara nao e numero). `forced`
/// (`Money::small_currency`) vence `plain`: quem pediu os dois quer a tile compacta do bloco
/// Negocio, e la o app encolhe o "R$" em qualquer tamanho; `plain` so serve ao texto corrido.
pub fn shrink_currency(size: f32, masked: bool, plain: bool, forced: bool) -> bool {
    masked || forced || (!plain && small_currency(size, masked))
}

/// O corpo e so pontos de mascara (e tem algum): o valor esta oculto.
pub fn is_masked(body: &str) -> bool {
    !body.is_empty() && body.chars().all(|c| c == '•')
}

/// Texto do valor separado em sinal, "R$" e corpo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Parts {
    pub sign: String,
    pub currency: bool,
    pub body: String,
}

/// Divide "−R$ 96,40" em (`−`, R$, `96,40`). Sem "R$" o texto inteiro e o corpo (numero que
/// nao e dinheiro: "75,6%", "+12%").
pub fn split(text: &str) -> Parts {
    let trimmed = text.trim_start();
    let sign_len = trimmed
        .chars()
        .take_while(|c| matches!(c, '−' | '-' | '+'))
        .map(char::len_utf8)
        .sum::<usize>();
    let (sign, rest) = trimmed.split_at(sign_len);
    match rest.strip_prefix("R$") {
        Some(body) => Parts {
            sign: sign.to_string(),
            currency: true,
            body: body.trim_start_matches([' ', '\u{a0}']).to_string(),
        },
        None => Parts {
            sign: String::new(),
            currency: false,
            body: trimmed.to_string(),
        },
    }
}

#[derive(IntoElement)]
pub struct Money {
    text: SharedString,
    size: f32,
    id: ElementId,
    weight: u16,
    color: Option<Hsla>,
    plain_currency: bool,
    small_currency: bool,
    tokens: &'static Tokens,
}

impl Money {
    /// O id e obrigatorio: so o valor oculto o usa (para expor o rotulo), mas um padrao derivado
    /// do tamanho colidia entre dois ocultos do mesmo tamanho sob o mesmo ancestral com id, e o
    /// gpui faz `debug_assert!` em id de a11y duplicado quando ha leitor de tela ativo (no
    /// release o segundo rotulo some em silencio). Cada tela passa um id unico.
    pub fn new(
        id: impl Into<ElementId>,
        text: impl Into<SharedString>,
        size: f32,
        tokens: &'static Tokens,
    ) -> Money {
        Money {
            text: text.into(),
            size,
            id: id.into(),
            weight: 600,
            color: None,
            plain_currency: false,
            small_currency: false,
            tokens,
        }
    }

    pub fn weight(mut self, weight: u16) -> Money {
        self.weight = weight;
        self
    }

    /// "R$" no tamanho do valor, para o texto corrido do artboard que nao tem o span interno
    /// (ex.: "+R$ 16.680,00 em 12 meses"). A mascara continua encolhendo o "R$".
    pub fn plain_currency(mut self) -> Money {
        self.plain_currency = true;
        self
    }

    /// "R$" a 0,6em mesmo abaixo de 15 px. O valor das tiles do bloco Negocio desce a 14 px
    /// (o `tileSize` do app) e o app mantem o "R$" menor em qualquer tamanho: sem isto o 14 px
    /// cairia na regra das linhas de tabela e o "R$" cresceria justamente no valor mais longo.
    pub fn small_currency(mut self) -> Money {
        self.small_currency = true;
        self
    }

    pub fn color(mut self, color: Hsla) -> Money {
        self.color = Some(color);
        self
    }
}

impl RenderOnce for Money {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let parts = split(&self.text);
        let masked = is_masked(&parts.body);
        let color = self.color.unwrap_or(self.tokens.text);
        let size = self.size;
        let mut row = div()
            .flex()
            .flex_none()
            .items_baseline()
            .line_height(relative(LINE_HEIGHT))
            .text_size(px(size))
            .font_weight(fonts::weight(self.weight))
            .text_color(color);
        if !parts.sign.is_empty() {
            row = row.child(SharedString::from(parts.sign));
        }
        if parts.currency && shrink_currency(size, masked, self.plain_currency, self.small_currency)
        {
            row = row.child(
                div()
                    .mr(px(size * 0.3))
                    .text_size(px(size * 0.6))
                    .font_weight(fonts::weight(500))
                    .text_color(color.opacity(0.6))
                    .child("R$"),
            );
        } else if parts.currency {
            row = row.child(div().mr(px(size * 0.3)).child("R$"));
        }
        row = row.child(div().child(SharedString::from(parts.body)));
        if masked {
            row.id(self.id)
                .role(Role::Label)
                .aria_label(HIDDEN_LABEL)
                .into_any_element()
        } else {
            row.into_any_element()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn separa_sinal_moeda_e_corpo() {
        let p = split("−R$\u{a0}96,40");
        assert_eq!(
            (p.sign.as_str(), p.currency, p.body.as_str()),
            ("−", true, "96,40")
        );
        let p = split("R$ 14.180,00");
        assert_eq!(
            (p.sign.as_str(), p.currency, p.body.as_str()),
            ("", true, "14.180,00")
        );
        let p = split("+12%");
        assert_eq!(
            (p.sign.as_str(), p.currency, p.body.as_str()),
            ("", false, "+12%")
        );
    }

    #[test]
    fn mascara_do_view_model_e_reconhecida_e_nao_tem_digito() {
        use crate::dashboard::money::{AXIS_MASK, MASK};
        let p = split(MASK);
        assert!(p.currency && is_masked(&p.body), "{p:?}");
        assert!(!p.body.chars().any(|c| c.is_ascii_digit()));
        let n = split(AXIS_MASK);
        assert!(!n.currency && is_masked(&n.body), "{n:?}");
    }

    #[test]
    fn r_cifrao_menor_so_a_partir_de_15px_ou_oculto() {
        for z in [15.0, 20.0, 30.0, 48.0] {
            assert!(small_currency(z, false), "{z}");
        }
        for z in [12.0, 13.0, 14.0] {
            assert!(!small_currency(z, false), "{z}");
            assert!(small_currency(z, true), "{z} oculto");
        }
    }

    #[test]
    fn r_cifrao_forcado_vale_abaixo_de_15_e_vence_o_plain() {
        assert!(shrink_currency(14.0, false, false, true));
        assert!(!shrink_currency(14.0, false, false, false));
        assert!(shrink_currency(14.0, true, false, false));
        assert!(
            shrink_currency(14.0, true, true, false),
            "mascara encolhe ate no plain"
        );
        assert!(
            shrink_currency(20.0, false, true, true),
            "forced vence plain"
        );
        assert!(!shrink_currency(20.0, false, true, false));
    }

    #[test]
    fn valor_visivel_nao_e_mascara() {
        assert!(!is_masked(&split("R$ 1,00").body));
        assert!(!is_masked(&split("75,6%").body));
        assert!(!is_masked(""));
    }
}
