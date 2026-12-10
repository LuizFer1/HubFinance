//! Segmentado: pilula com opcoes lado a lado (tema Escuro | Claro, filtros).
//!
//! Padding 4, gap 4, itens de 36 px; o ativo e `accent_900`/`accent_200` em 600, o inativo e
//! `muted` e no hover ganha `surface`. O fundo da pilula e `surface_2` (artboard Componentes)
//! ou `surface` com `card_ring` quando o controle fica solto na tela (spec §4.3).

use gpui::{
    AnyElement, App, ClickEvent, ElementId, FocusHandle, Hsla, IntoElement, RenderOnce, Role,
    SharedString, Window, div, prelude::*, px,
};

use super::focus;
use crate::gui::fonts;
use crate::gui::icons::{Icon, icon};
use crate::gui::theme::Tokens;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Surface {
    /// `surface_2`: dentro de card ou barra lateral.
    Inset,
    /// `surface` + `card_ring`: solto sobre o fundo.
    Raised,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ItemColors {
    pub bg: Option<Hsla>,
    pub fg: Hsla,
    pub bold: bool,
}

pub fn item_colors(active: bool, hover: bool, t: &Tokens) -> ItemColors {
    if active {
        ItemColors {
            bg: Some(t.accent_900),
            fg: t.accent_200,
            bold: true,
        }
    } else if hover {
        ItemColors {
            bg: Some(t.surface),
            fg: t.text,
            bold: false,
        }
    } else {
        ItemColors {
            bg: None,
            fg: t.muted,
            bold: false,
        }
    }
}

type Select = std::rc::Rc<dyn Fn(usize, &mut Window, &mut App) + 'static>;

/// Vitrine: estado forcado de um item (hover e foco dependem de mouse/teclado ao vivo).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Preview {
    Hover,
    Focus,
}

#[derive(IntoElement)]
pub struct Segmented {
    id: ElementId,
    label: SharedString,
    items: Vec<SharedString>,
    selected: usize,
    surface: Surface,
    tokens: &'static Tokens,
    width: Option<f32>,
    item_height: f32,
    icons: Vec<Icon>,
    leading: Vec<Option<AnyElement>>,
    suffixes: Vec<SharedString>,
    /// Nome acessivel de cada item quando o rotulo desenhado e uma forma curta dele.
    names: Vec<SharedString>,
    item_px: f32,
    fit: bool,
    focus: Vec<FocusHandle>,
    preview: Option<(usize, Preview)>,
    on_select: Option<Select>,
}

impl Segmented {
    pub fn new(
        id: impl Into<ElementId>,
        items: Vec<SharedString>,
        selected: usize,
        tokens: &'static Tokens,
    ) -> Segmented {
        Segmented {
            id: id.into(),
            label: SharedString::default(),
            items,
            selected,
            surface: Surface::Inset,
            tokens,
            width: None,
            item_height: 36.0,
            icons: Vec::new(),
            leading: Vec::new(),
            suffixes: Vec::new(),
            names: Vec::new(),
            item_px: 14.0,
            fit: false,
            focus: Vec::new(),
            preview: None,
            on_select: None,
        }
    }

    /// Nome acessivel do grupo (`role=group aria-label` do design, p.ex. "Tema").
    pub fn label(mut self, l: impl Into<SharedString>) -> Segmented {
        self.label = l.into();
        self
    }

    pub fn surface(mut self, surface: Surface) -> Segmented {
        self.surface = surface;
        self
    }

    /// Largura fixa; sem ela o controle ocupa o conteudo.
    pub fn width(mut self, w: f32) -> Segmented {
        self.width = Some(w);
        self
    }

    /// Altura de cada item (padrao 36; o tema da lateral usa 40, medida do Main).
    pub fn item_height(mut self, h: f32) -> Segmented {
        self.item_height = h;
        self
    }

    /// Um icone de 15 px por item, na ordem, com gap 6 antes do rotulo; sem eles so texto.
    pub fn icons(mut self, icons: Vec<Icon>) -> Segmented {
        self.icons = icons;
        self
    }

    /// Um elemento por item, na ordem, antes do rotulo (marca colorida da gravidade no filtro da
    /// Analise); `None` deixa o item so com texto. Existe alem de `icons` porque o icone e
    /// monocromo (`fg` do estado) e a marca precisa da cor propria.
    pub fn leading(mut self, leading: Vec<Option<AnyElement>>) -> Segmented {
        self.leading = leading;
        self
    }

    /// Um texto por item, depois do rotulo e em peso 600 (a contagem do filtro, `.n` do design).
    pub fn suffixes(mut self, suffixes: Vec<SharedString>) -> Segmented {
        self.suffixes = suffixes;
        self
    }

    /// Nome acessivel de cada item, na ordem, quando o rotulo na tela e uma forma curta ("Bons"
    /// para "Bons sinais"): quem usa leitor de tela continua ouvindo o nome inteiro.
    pub fn names(mut self, names: Vec<SharedString>) -> Segmented {
        self.names = names;
        self
    }

    /// Respiro horizontal de cada item (padrao 14). Os filtros estreitos da Analise o reduzem
    /// para os quatro itens caberem numa linha so.
    pub fn item_padding(mut self, px: f32) -> Segmented {
        self.item_px = px;
        self
    }

    /// Cada item com a largura do proprio conteudo, em vez de dividir a pilula em partes iguais.
    pub fn fit(mut self) -> Segmented {
        self.fit = true;
        self
    }

    /// Um handle por item, na ordem; sem eles so o mouse seleciona.
    pub fn focus_handles(mut self, handles: Vec<FocusHandle>) -> Segmented {
        self.focus = handles;
        self
    }

    /// So a vitrine usa: pinta o item `i` como se estivesse em hover ou com foco.
    pub fn preview(mut self, i: usize, p: Preview) -> Segmented {
        self.preview = Some((i, p));
        self
    }

    pub fn on_select(mut self, f: impl Fn(usize, &mut Window, &mut App) + 'static) -> Segmented {
        self.on_select = Some(std::rc::Rc::new(f));
        self
    }
}

impl RenderOnce for Segmented {
    fn render(mut self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let t = self.tokens;
        let gap_color = match self.surface {
            Surface::Inset => t.surface_2,
            Surface::Raised => t.surface,
        };
        let container_bg = gap_color;
        let ring_shadows = match (self.surface, &t.card_ring) {
            (Surface::Raised, Some(r)) => Some(r.shadows.to_vec()),
            _ => None,
        };
        let mut row = div()
            .id(self.id.clone())
            .role(Role::Group)
            .aria_label(self.label.clone())
            .flex()
            // Itens de largura propria quebram linha quando o card e estreito (o `flex-wrap` do
            // design): sem isso o ultimo ficava fora do card e inclicavel.
            .when(self.fit, |d| d.flex_wrap().max_w_full())
            .gap(px(4.0))
            .p(px(4.0))
            .rounded_full()
            .bg(container_bg)
            .when_some(ring_shadows, |d, s| d.shadow(s))
            .when_some(self.width, |d, w| d.w(px(w)));
        let mut leading = std::mem::take(&mut self.leading);
        for (i, label) in self.items.into_iter().enumerate() {
            let active = i == self.selected;
            let forced = self.preview.filter(|(n, _)| *n == i).map(|(_, p)| p);
            let rest = item_colors(active, forced == Some(Preview::Hover), t);
            let hover = item_colors(active, true, t);
            let select = self.on_select.clone();
            let handle = self.focus.get(i).cloned();
            let glyph = self.icons.get(i).copied();
            let mark = leading.get_mut(i).and_then(Option::take);
            let suffix = self.suffixes.get(i).cloned();
            let name = self.names.get(i).cloned().unwrap_or_else(|| label.clone());
            let item_px = self.item_px;
            let fit = self.fit;
            let item_height = self.item_height;
            let ring = focus::style(t, gap_color);
            row = row.child(
                div()
                    .id(ElementId::NamedInteger("seg".into(), i as u64))
                    .role(Role::Button)
                    .aria_label(name)
                    .aria_toggled(active.into())
                    .flex()
                    .when(!fit, |d| d.flex_1())
                    // Rotulo + contagem nunca quebram dentro do item ("Bons sinais" / "1"): quando
                    // nao cabe, o item inteiro desce para a linha de baixo (`fit` e `flex_wrap`).
                    .when(fit, |d| d.whitespace_nowrap().flex_none())
                    .items_center()
                    .justify_center()
                    .gap(px(6.0))
                    .h(px(item_height))
                    .px(px(item_px))
                    .rounded_full()
                    .text_size(px(13.0))
                    .text_color(rest.fg)
                    .font_weight(fonts::weight(if rest.bold { 600 } else { 400 }))
                    .when_some(rest.bg, |d, c| d.bg(c))
                    .when(forced == Some(Preview::Focus), |d| {
                        d.shadow(focus::ring(t, gap_color))
                    })
                    .when_some(handle, |d, h| d.track_focus(&h))
                    .cursor_pointer()
                    .hover(move |s| match hover.bg {
                        Some(c) => s.bg(c).text_color(hover.fg),
                        None => s,
                    })
                    .focus_visible(ring)
                    .when_some(select, |d, f| {
                        d.on_click(move |_: &ClickEvent, window, cx| f(i, window, cx))
                    })
                    .when_some(glyph, |d, g| d.child(icon(g, px(15.0), rest.fg)))
                    .when_some(mark, |d, m| d.gap(px(8.0)).child(m))
                    .child(label)
                    .when_some(suffix, |d, n| {
                        d.child(div().font_weight(fonts::weight(600)).child(n))
                    }),
            );
        }
        row
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::theme::{DARK, LIGHT};

    #[test]
    fn ativo_inativo_e_hover_nos_dois_temas() {
        for t in [&*DARK, &*LIGHT] {
            let a = item_colors(true, false, t);
            assert_eq!(
                (a.bg, a.fg, a.bold),
                (Some(t.accent_900), t.accent_200, true)
            );
            // Ativo nao muda com o mouse em cima.
            assert_eq!(item_colors(true, true, t), a);
            let r = item_colors(false, false, t);
            assert_eq!((r.bg, r.fg, r.bold), (None, t.muted, false));
            let h = item_colors(false, true, t);
            assert_eq!((h.bg, h.fg), (Some(t.surface), t.text));
        }
    }
}
