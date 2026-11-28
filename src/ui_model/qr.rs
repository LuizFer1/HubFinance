//! Matriz do QR de pareamento, sem toolkit: a iced e o GPUI so pintam os modulos.

use qrcode::{Color, EcLevel, QrCode};

/// `dark[y * width + x]` e `true` num modulo escuro. Sem a zona de silencio: quem pinta poe a
/// margem (spec: 4 modulos); sem ela muitos leitores nao acham os cantos.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QrMatrix {
    pub width: usize,
    pub dark: Vec<bool>,
}

impl QrMatrix {
    pub fn is_dark(&self, x: usize, y: usize) -> bool {
        x < self.width && self.dark.get(y * self.width + x).copied().unwrap_or(false)
    }
}

/// Nivel M, o mesmo que o widget da iced usa (`QrCode::new`): trocar de nivel mudaria a versao
/// e o tamanho do QR que o dono ja viu funcionar. `None` se o texto nao cabe num QR.
#[allow(dead_code)] // usado na Tarefa 25
pub fn matrix(url: &str) -> Option<QrMatrix> {
    let code = QrCode::with_error_correction_level(url.as_bytes(), EcLevel::M).ok()?;
    let width = code.width();
    let dark = code
        .to_colors()
        .into_iter()
        .map(|c| c == Color::Dark)
        .collect();
    Some(QrMatrix { width, dark })
}

#[cfg(test)]
mod tests {
    use super::*;

    const URL: &str = "http://192.168.0.5:7778/p/ABCDEF";

    #[test]
    fn largura_e_versao_vezes_quatro_mais_17() {
        let m = matrix(URL).unwrap();
        assert_eq!((m.width - 17) % 4, 0);
        let version = (m.width - 17) / 4;
        // 33 bytes em nivel M cabem na versao 3 (ate 42 bytes) e nao na 2 (26).
        assert_eq!(version, 3);
        assert_eq!(m.dark.len(), m.width * m.width);
    }

    /// Anel externo escuro de 7x7, anel claro, miolo 3x3 escuro.
    fn finder(m: &QrMatrix, ox: usize, oy: usize) -> bool {
        (0..7).all(|dy| {
            (0..7).all(|dx| {
                let ring = dx == 0 || dx == 6 || dy == 0 || dy == 6;
                let core = (2..=4).contains(&dx) && (2..=4).contains(&dy);
                m.is_dark(ox + dx, oy + dy) == (ring || core)
            })
        })
    }

    #[test]
    fn tres_padroes_de_posicao_nos_cantos() {
        let m = matrix(URL).unwrap();
        let far = m.width - 7;
        assert!(finder(&m, 0, 0));
        assert!(finder(&m, far, 0));
        assert!(finder(&m, 0, far));
        // O quarto canto nao tem padrao.
        assert!(!finder(&m, far, far));
    }

    #[test]
    fn texto_grande_demais_nao_vira_qr() {
        assert_eq!(matrix(&"x".repeat(5000)), None);
    }
}
