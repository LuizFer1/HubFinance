//! Brilho decorativo dos cards `highlight` (svg de 4 pontas, branco a 22 %). O gpui não tem svg
//! inline, então o desenho é um path pintado num `canvas`. O brilho sai pela borda do card e o
//! corte faz parte do visual, de duas formas: o card recebe `.relative().overflow_hidden()`, ou,
//! quando é item de grade (o card PJ do Dashboard), o brilho vai numa camada absoluta que recorta
//! sozinha e o card fica sem `overflow_hidden`: ele zera o tamanho mínimo automático do item de
//! grade, a linha encolhe para a altura do vizinho e o conteúdo é cortado (#80).

use gpui::{AnyElement, IntoElement as _, ParentElement as _, Styled as _, div, px};

use crate::gui::theme::rgba;

/// `size` é o lado do svg (viewBox 100); `right` e `top` são o deslocamento do design (negativo
/// = para fora do card).
pub fn sparkle(size: f32, right: f32, top: f32) -> AnyElement {
    let layer = gpui::canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let k = size / 100.0;
            let p = |x: f32, y: f32| {
                gpui::point(bounds.origin.x + px(x * k), bounds.origin.y + px(y * k))
            };
            let mut b = gpui::PathBuilder::fill();
            b.move_to(p(50.0, 0.0));
            b.cubic_bezier_to(p(100.0, 50.0), p(54.0, 34.0), p(66.0, 46.0));
            b.cubic_bezier_to(p(50.0, 100.0), p(66.0, 54.0), p(54.0, 66.0));
            b.cubic_bezier_to(p(0.0, 50.0), p(46.0, 66.0), p(34.0, 54.0));
            b.cubic_bezier_to(p(50.0, 0.0), p(34.0, 46.0), p(46.0, 34.0));
            b.close();
            if let Ok(path) = b.build() {
                window.paint_path(path, rgba(255, 255, 255, 0.22));
            }
        },
    )
    .size_full();
    div()
        .absolute()
        .right(px(right))
        .top(px(top))
        .w(px(size))
        .h(px(size))
        .child(layer)
        .into_any_element()
}
