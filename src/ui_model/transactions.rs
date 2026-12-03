//! Paginacao da tabela de Lancamentos: a parte pura, sem `App`.
//!
//! O modelo (`TransactionsView`) guarda o mes inteiro e so recorta o desenho; quantas linhas
//! aparecem e decidido aqui, para a regra "50 por vez, volta a 50 ao trocar mes, conta ou
//! filtro" ter um lugar so e ser testada sem montar o `App`.

pub use crate::dashboard::view::PAGE_STEP;

/// Quantas linhas mostrar depois de "Carregar mais". Satura em vez de estourar, e nunca passa
/// do total mais um passo desnecessario: com tudo a mostra nao ha mais o que carregar.
pub fn load_more(visible: usize, count: usize) -> usize {
    if visible >= count {
        visible
    } else {
        visible.saturating_add(PAGE_STEP)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn carrega_de_50_em_50_e_para_quando_tudo_aparece() {
        assert_eq!(PAGE_STEP, 50);
        assert_eq!(load_more(50, 120), 100);
        assert_eq!(load_more(100, 120), 150);
        assert_eq!(load_more(150, 120), 150, "tudo a mostra: nada a carregar");
        assert_eq!(load_more(50, 50), 50, "fronteira exata de 50");
        assert_eq!(load_more(50, 51), 100);
        assert_eq!(load_more(usize::MAX, usize::MAX), usize::MAX);
    }
}
