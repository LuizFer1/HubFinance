//! QR do pareamento pintado em GPUI. Fundo branco e modulos `#131313` nos dois temas: o leitor
//! do celular precisa de contraste escuro sobre claro, e um QR invertido no tema escuro nao e
//! lido por todos os aplicativos.

use gpui::{
    BorderStyle, Bounds, Edges, IntoElement, Pixels, Styled, canvas, hsla, point, px, quad, rgb,
    size,
};

use crate::ui_model::qr::QrMatrix;

/// Zona de silencio em modulos. Menos que 4 e a especificacao do QR violada; leitores baratos
/// deixam de achar os cantos.
pub const QUIET: usize = 4;

/// Corrida de modulos escuros contiguos numa linha: `(linha, coluna inicial, comprimento)`.
/// Uma corrida vira um unico `paint_quad`: o QR da versao 3 tem ~700 modulos escuros e
/// bem menos corridas.
pub fn dark_runs(m: &QrMatrix) -> Vec<(usize, usize, usize)> {
    let mut runs = Vec::new();
    for y in 0..m.width {
        let mut x = 0;
        while x < m.width {
            if !m.is_dark(x, y) {
                x += 1;
                continue;
            }
            let start = x;
            while x < m.width && m.is_dark(x, y) {
                x += 1;
            }
            runs.push((y, start, x - start));
        }
    }
    runs
}

/// Lado total em modulos, contando a zona de silencio dos dois lados.
pub fn modules_with_quiet(m: &QrMatrix) -> usize {
    m.width + 2 * QUIET
}

/// Lado do modulo em px: o maior inteiro que cabe em `side` com a zona de silencio.
pub fn module_px(m: &QrMatrix, side: f32) -> f32 {
    (side / modules_with_quiet(m) as f32).floor().max(1.0)
}

/// QR quadrado de `side` px (zona de silencio incluida), com o modulo no maior tamanho inteiro
/// que cabe: modulo fracionario borra a borda e alguns leitores falham.
pub fn qr_view(matrix: QrMatrix, side: f32) -> impl IntoElement {
    let total = modules_with_quiet(&matrix);
    let module = module_px(&matrix, side);
    let runs = dark_runs(&matrix);
    canvas(
        |_, _, _| (),
        move |bounds: Bounds<Pixels>, _, window, _| {
            let used = module * total as f32;
            let origin = point(
                bounds.origin.x + (bounds.size.width - px(used)) / 2.0,
                bounds.origin.y + (bounds.size.height - px(used)) / 2.0,
            );
            let paint = |window: &mut gpui::Window, b: Bounds<Pixels>, color| {
                window.paint_quad(quad(
                    b,
                    px(0.0),
                    color,
                    Edges::all(px(0.0)),
                    hsla(0.0, 0.0, 0.0, 0.0),
                    BorderStyle::default(),
                ));
            };
            paint(
                window,
                Bounds::new(origin, size(px(used), px(used))),
                rgb(0xFFFFFF),
            );
            for (y, x, len) in &runs {
                let o = point(
                    origin.x + px(module * (QUIET + x) as f32),
                    origin.y + px(module * (QUIET + y) as f32),
                );
                paint(
                    window,
                    Bounds::new(o, size(px(module * *len as f32), px(module))),
                    rgb(0x131313),
                );
            }
        },
    )
    .size(px(side))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(rows: &[&str]) -> QrMatrix {
        let width = rows.len();
        let dark = rows
            .iter()
            .flat_map(|r| r.chars().map(|c| c == '#'))
            .collect();
        QrMatrix { width, dark }
    }

    #[test]
    fn corridas_agrupam_modulos_contiguos_por_linha() {
        let q = m(&["##.#", "....", ".###", "#..#"]);
        assert_eq!(
            dark_runs(&q),
            vec![(0, 0, 2), (0, 3, 1), (2, 1, 3), (3, 0, 1), (3, 3, 1)]
        );
    }

    #[test]
    fn corridas_cobrem_exatamente_os_modulos_escuros() {
        let q = crate::ui_model::qr::matrix("http://192.168.0.5:7778/p/ABCDEF").unwrap();
        let covered: usize = dark_runs(&q).iter().map(|r| r.2).sum();
        assert_eq!(covered, q.dark.iter().filter(|d| **d).count());
    }

    #[test]
    fn margem_de_quatro_modulos_dos_dois_lados() {
        let q = m(&["#"]);
        assert_eq!(modules_with_quiet(&q), 1 + 8);
    }
}
