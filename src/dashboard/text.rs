//! Pedacos de texto pt-BR puros e comuns as telas, ao log de atividade e ao assistente: juncao
//! de lista e contagem com singular/plural. Ficam aqui (e nao em `ui_model/`) para o `hub/`
//! poder usar a mesma redacao do modal sem depender da camada da janela.

use super::money::group_thousands;

/// Junta itens como se fala: um sozinho, "a e b", "a, b e c". Um "e" so, antes do ultimo;
/// com "e" entre todos (ou virgula e "e" em cada linha) nao da para ver onde um item termina.
pub fn join_pt(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [init @ .., last] => format!("{} e {last}", init.join(", ")),
    }
}

/// "1 lançamento" / "1.234 lançamentos": milhar com ponto, como o pt-BR do app.
pub fn plural_pt(n: usize, one: &str, many: &str) -> String {
    format!(
        "{} {}",
        group_thousands(n as u64),
        if n == 1 { one } else { many }
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn join_pt_usa_um_e_so_antes_do_ultimo() {
        assert_eq!(join_pt(&[]), "");
        assert_eq!(join_pt(&v(&["a"])), "a");
        assert_eq!(join_pt(&v(&["a", "b"])), "a e b");
        assert_eq!(join_pt(&v(&["a", "b", "c"])), "a, b e c");
        assert_eq!(join_pt(&v(&["a", "b", "c", "d"])), "a, b, c e d");
    }

    #[test]
    fn plural_pt_concorda_e_separa_milhar() {
        assert_eq!(plural_pt(1, "meta", "metas"), "1 meta");
        assert_eq!(plural_pt(0, "meta", "metas"), "0 metas");
        assert_eq!(
            plural_pt(4_688, "lançamento", "lançamentos"),
            "4.688 lançamentos"
        );
    }
}
