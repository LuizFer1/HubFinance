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

/// Espaco entre "R$" e o numero sem quebra de linha. Sem ele o "R$" fica no fim de uma linha e o
/// numero na seguinte ("despesa prevista R$" / "6.936,14"). Troca so o espaco logo depois de
/// "R$": o formatador de dinheiro (`money.rs`) segue com o espaco comum, que centenas de
/// textos e testes comparam, e so as frases que a janela quebra em varias linhas passam por aqui.
pub fn glue_currency(text: &str) -> String {
    text.replace("R$ ", "R$\u{a0}")
}

/// "/mês" que nao quebra depois da barra ("(R$ 500,00/" / "mês)"). A barra permite quebra
/// depois dela e o NBSP nao ajuda (nao ha espaco ali): o U+FEFF (ZWNBSP, classe WJ da quebra de
/// linha) a proibe, e a Inter do hub tem o glifo, de largura zero. U+2060 nao serve: a fonte nao
/// o tem.
pub const PER_MONTH: &str = "/\u{feff}mês";

/// "mês" abaixo de 2 e "meses" de 2 em diante, em décimos de mês (como o pt-BR fala: "1,1 mês",
/// "2,0 meses"). Regra única do Dashboard, da Análise e das Reservas: o Dashboard dizia "1,1
/// meses" e a Análise "1,1 mês" para o mesmo número.
pub fn months_unit(tenths: u64) -> &'static str {
    if tenths < 20 { "mês" } else { "meses" }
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
    fn glue_currency_so_troca_o_espaco_depois_do_real() {
        assert_eq!(
            glue_currency("Faltam R$ 1.556,90 e R$ •••••, sem R$"),
            "Faltam R$\u{a0}1.556,90 e R$\u{a0}•••••, sem R$"
        );
        assert_eq!(glue_currency("a b"), "a b");
    }

    #[test]
    fn por_mes_nao_tem_espaco_para_quebrar() {
        assert!(!PER_MONTH.contains(char::is_whitespace));
        assert!(PER_MONTH.starts_with('/'));
        assert!(PER_MONTH.ends_with("mês"));
        assert!(PER_MONTH.contains('\u{feff}'));
    }

    #[test]
    fn months_unit_e_singular_abaixo_de_dois() {
        assert_eq!(months_unit(0), "mês");
        assert_eq!(months_unit(10), "mês");
        assert_eq!(months_unit(11), "mês");
        assert_eq!(months_unit(19), "mês");
        assert_eq!(months_unit(20), "meses");
        assert_eq!(months_unit(35), "meses");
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
