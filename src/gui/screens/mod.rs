//! As telas do conteudo (abaixo do cabecalho). Uma por modulo; a view raiz escolhe pela
//! `Screen` do modelo e so repassa o estado.

pub mod analysis;
pub mod assistant;
pub mod boot_error;
pub mod connection;
pub mod dashboard;
pub mod remove;
pub mod reserves;
pub mod settings;
pub mod transactions;

/// Marca um elemento para os testes de medida (`debug_bounds`); fora de teste não faz nada.
#[cfg(test)]
fn mark<E: gpui::InteractiveElement>(e: E, name: &'static str) -> E {
    e.debug_selector(|| name.to_string())
}

#[cfg(not(test))]
fn mark<E>(e: E, _name: &'static str) -> E {
    e
}

/// `mark` para o `Card`, que não é `InteractiveElement`.
#[cfg(test)]
fn mark_card(
    c: crate::gui::components::card::Card,
    name: &'static str,
) -> crate::gui::components::card::Card {
    c.debug_name(name)
}

#[cfg(not(test))]
fn mark_card(
    c: crate::gui::components::card::Card,
    _name: &'static str,
) -> crate::gui::components::card::Card {
    c
}
