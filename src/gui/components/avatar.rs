//! Avatar: foto (bytes decodificados uma vez por perfil) ou inicial sobre a cor do perfil.
//!
//! A foto vira `Arc<gpui::Image>` **uma vez**, fora do `render` (`photo`). O GPUI identifica o
//! `Image` pelo hash dos bytes e guarda a textura por esse id, entao um `Arc` novo a cada quadro
//! NAO decodifica de novo; o custo real e o `to_vec()` + o hash da foto inteira a cada quadro.
//! Se a decodificacao falhar (cabecalho valido, dados corrompidos), `with_fallback` desenha a
//! inicial sobre a cor do perfil em vez de um circulo vazio.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

use gpui::{
    App, Div, Hsla, Image, ImageFormat, Img, IntoElement, ObjectFit, ParentElement, RenderOnce,
    SharedString, Styled, StyledImage, Window, div, img, px,
};

use crate::dashboard::colors::{Mode, token_color};
use crate::gui::fonts;
use crate::gui::theme::{Tokens, rgb};

/// Formato pela assinatura dos bytes (os mesmos que `dashboard::dataset::avatar_bytes` aceita).
pub fn format_of(bytes: &[u8]) -> Option<ImageFormat> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
        Some(ImageFormat::Png)
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some(ImageFormat::Jpeg)
    } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some(ImageFormat::Webp)
    } else {
        None
    }
}

/// Foto pronta para o `img()`. `None` = formato desconhecido (cai na inicial).
pub fn photo(bytes: &[u8]) -> Option<Arc<Image>> {
    format_of(bytes).map(|f| Arc::new(Image::from_bytes(f, bytes.to_vec())))
}

/// Os bytes (que seguram o endereco da chave) e a imagem; `None` = formato desconhecido.
type CachedPhoto = (Arc<[u8]>, Option<Arc<Image>>);

thread_local! {
    /// Fotos ja viradas imagem, por alocacao dos bytes do modelo (o `Arc` fica guardado junto: o
    /// endereco so e reaproveitado depois que sai daqui). Sem isso cada quadro refaria o
    /// `to_vec()` e o hash da foto inteira; a tela so enxerga a foto nova quando o modelo
    /// decodifica outra.
    static PHOTOS: RefCell<HashMap<usize, CachedPhoto>> = RefCell::new(HashMap::new());
}

/// Quantas fotos o cache guarda antes de recomecar (poucos perfis; e so um teto).
const PHOTO_CACHE_MAX: usize = 64;

/// `photo` com cache pela alocacao dos bytes decodificados pelo modelo.
pub fn cached_photo(bytes: &Arc<[u8]>) -> Option<Arc<Image>> {
    let key = Arc::as_ptr(bytes).cast::<u8>() as usize;
    PHOTOS.with(|cache| {
        let mut cache = cache.borrow_mut();
        if let Some((_, image)) = cache.get(&key) {
            return image.clone();
        }
        if cache.len() >= PHOTO_CACHE_MAX {
            cache.clear();
        }
        let image = photo(bytes);
        cache.insert(key, (Arc::clone(bytes), image.clone()));
        image
    })
}

/// Primeira letra maiuscula do nome, ou "?" se vazio. Pela primeira *letra*, nao pelo primeiro
/// byte: "Ágata" nao pode virar meio caractere.
pub fn initial(name: &str) -> String {
    name.trim()
        .chars()
        .find(|c| c.is_alphanumeric())
        .map_or_else(|| "?".to_string(), |c| c.to_uppercase().collect())
}

/// Cor do perfil: token gravado na linha, no tema atual.
pub fn profile_color(token: &str, tokens: &Tokens) -> Hsla {
    let mode = if tokens.dark { Mode::Dark } else { Mode::Light };
    let c = token_color(token, mode);
    rgb((u32::from(c.0) << 16) | (u32::from(c.1) << 8) | u32::from(c.2))
}

#[derive(IntoElement)]
pub struct Avatar {
    name: SharedString,
    color_token: SharedString,
    photo: Option<Arc<Image>>,
    size: f32,
    tokens: &'static Tokens,
}

impl Avatar {
    pub fn new(
        name: impl Into<SharedString>,
        color_token: impl Into<SharedString>,
        tokens: &'static Tokens,
    ) -> Avatar {
        Avatar {
            name: name.into(),
            color_token: color_token.into(),
            photo: None,
            size: 36.0,
            tokens,
        }
    }

    pub fn photo(mut self, photo: Option<Arc<Image>>) -> Avatar {
        self.photo = photo;
        self
    }

    /// A foto vinda do modelo (`App::user_photo`/`device_photo`); `None` fica com a inicial.
    pub fn photo_bytes(self, bytes: Option<&Arc<[u8]>>) -> Avatar {
        self.photo(bytes.and_then(cached_photo))
    }

    pub fn size(mut self, size: f32) -> Avatar {
        self.size = size;
        self
    }
}

/// A inicial sobre a cor do perfil. O raio vai AQUI, no elemento que tem a cor: o GPUI recorta o
/// conteudo por uma mascara retangular (`overflow_hidden` nao segue o `rounded` do pai), entao
/// um filho `size_full()` sem raio pintava um quadrado por cima do circulo.
fn badge(letter: SharedString, color: Hsla, on: Hsla, size: f32) -> Div {
    div()
        .flex()
        .items_center()
        .justify_center()
        .size(px(size))
        .rounded_full()
        .bg(color)
        .text_color(on)
        .text_size(px(size * 0.42))
        .font_weight(fonts::weight(600))
        .child(letter)
}

/// A foto, tambem com o raio no proprio elemento de imagem (mesmo motivo do `badge`).
fn photo_img(photo: Arc<Image>, size: f32) -> Img {
    img(photo)
        .size(px(size))
        .rounded_full()
        .object_fit(ObjectFit::Cover)
}

impl RenderOnce for Avatar {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let t = self.tokens;
        let color = profile_color(&self.color_token, t);
        let on = t.on_highlight;
        let size = self.size;
        let letter = SharedString::from(initial(&self.name));
        // Texto escuro sobre a cor do perfil: as cores sao claras o bastante nos dois temas.
        let fallback = move || badge(letter.clone(), color, on, size).into_any_element();
        let base = div().flex().flex_none().size(px(size)).rounded_full();
        match self.photo {
            Some(photo) => base.child(photo_img(photo, size).with_fallback(fallback)),
            None => base.child(fallback()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formato_pela_assinatura() {
        assert_eq!(
            format_of(&[0x89, b'P', b'N', b'G', 0]),
            Some(ImageFormat::Png)
        );
        assert_eq!(format_of(&[0xFF, 0xD8, 0xFF, 0]), Some(ImageFormat::Jpeg));
        assert_eq!(format_of(b"RIFF\0\0\0\0WEBPxx"), Some(ImageFormat::Webp));
        assert_eq!(format_of(b"GIF89a"), None);
        assert!(photo(b"nada").is_none());
    }

    #[test]
    fn inicial_e_a_primeira_letra_maiuscula() {
        assert_eq!(initial("luiz"), "L");
        assert_eq!(initial("  ágata"), "Á");
        assert_eq!(initial(""), "?");
        assert_eq!(initial("— "), "?");
    }

    #[test]
    fn inicial_e_foto_levam_o_raio_no_proprio_elemento() {
        // O GPUI nao recorta pelo raio do pai: quem pinta (cor ou imagem) precisa ter o seu.
        let mut b = badge("A".into(), gpui::black(), gpui::white(), 36.0);
        assert!(b.style().corner_radii.top_left.is_some());
        assert!(b.style().corner_radii.bottom_right.is_some());
        assert!(b.style().background.is_some());
        let foto = photo(&[0x89, b'P', b'N', b'G', 0]).unwrap();
        let mut i = photo_img(foto, 36.0);
        assert!(i.style().corner_radii.top_left.is_some());
        assert!(i.style().corner_radii.bottom_right.is_some());
    }

    #[test]
    fn foto_do_modelo_vira_imagem_uma_vez() {
        let bytes: Arc<[u8]> = Arc::from(&[0x89, b'P', b'N', b'G', 0][..]);
        let a = cached_photo(&bytes).expect("png");
        let b = cached_photo(&bytes).expect("png");
        assert!(Arc::ptr_eq(&a, &b), "o mesmo Arc: nada refeito por quadro");
        // Outra alocacao (outra foto) e outra imagem; formato desconhecido cai na inicial.
        let outra: Arc<[u8]> = Arc::from(&[0x89, b'P', b'N', b'G', 1][..]);
        assert!(!Arc::ptr_eq(&a, &cached_photo(&outra).unwrap()));
        let lixo: Arc<[u8]> = Arc::from(&b"nada"[..]);
        assert!(cached_photo(&lixo).is_none());
    }
}
