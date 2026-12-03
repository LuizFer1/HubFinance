//! Textos e listas do dialogo "O que o assistente ve", sem toolkit. As contagens vem de
//! `assistant::envelope::counts` (o que o texto enviado de fato leva): o dialogo nunca pode
//! listar um grupo que o envelope nao carrega, porque a promessa de privacidade e esta tela.

use crate::assistant::envelope::Counts;
use crate::assistant::settings::{ProviderChoice, Settings};
use crate::dashboard::contract::Book;
use crate::dashboard::periods::month_label;
use crate::ui_model::shell::plural;

pub const TITLE: &str = "O que o assistente vê";

pub const WENT_ALONG_TITLE: &str = "Vai junto";
pub const NEVER_TITLE: &str = "Nunca vai";

/// O que nunca sai, no tom do artboard. Fixo (regra do envelope em `assistant::envelope`, que o
/// teste de sentinela garante), salvo o ultimo item: a "outra conta" depende da visao aberta.
pub fn never_goes(book: Book) -> [&'static str; 4] {
    let other = match book {
        Book::Personal => "Dados da outra conta (Negócio na visão Pessoal)",
        Book::Business => "Dados da outra conta (Pessoal na visão Negócio)",
    };
    [
        "Lançamentos um a um e suas descrições",
        "Aparelhos, endereço e certificado do hub",
        "Nomes de pessoas e fotos",
        other,
    ]
}

/// Subtitulo conforme para onde o texto iria. Nuvem escolhida com o interruptor desligado conta
/// como nuvem: e o que sairia se a pessoa ligasse, e o dialogo so olha.
pub fn intro(settings: &Settings) -> &'static str {
    match settings.provider {
        ProviderChoice::Cloud => {
            "Isto vai para o OpenRouter junto com cada mensagem que você envia. Antes disso, nada sai deste computador."
        }
        ProviderChoice::Local => {
            "Isto vai para o Ollama, neste computador, junto com cada mensagem que você envia. Nada sai da máquina."
        }
        ProviderChoice::None => {
            "O assistente está desligado, então nada disto sai. É o que iria junto se você o ligasse."
        }
    }
}

/// "Prévia do resumo de novembro 2026".
pub fn preview_title(month: &str) -> String {
    format!("Prévia do resumo de {}", month_label(month))
}

/// Um item de "Vai junto": o rotulo e, quando faz sentido contar, quantos.
pub fn went_along(c: &Counts) -> Vec<(String, Option<usize>)> {
    vec![
        ("Totais por mês: receitas e despesas".into(), Some(c.months)),
        ("Gastos por categoria".into(), Some(c.categories)),
        ("Metas e quanto foi gasto".into(), Some(c.budgets)),
        ("Reservas e caixinhas".into(), Some(c.reserves)),
        ("Os achados desta tela".into(), Some(c.findings)),
    ]
}

/// Leitura do numero para quem nao ve o fio de cor: "6 itens".
pub fn count_label(label: &str, n: usize) -> String {
    format!("{label}, {}", plural(n, "item", "itens"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grupos_seguem_as_contagens_do_envelope() {
        let c = Counts {
            months: 6,
            categories: 5,
            budgets: 0,
            reserves: 2,
            findings: 10,
        };
        let items = went_along(&c);
        assert_eq!(
            items.iter().map(|(_, n)| *n).collect::<Vec<_>>(),
            [Some(6), Some(5), Some(0), Some(2), Some(10)]
        );
        // Nada do que o envelope nao leva (contas a vencer, pessoas) aparece como "vai junto".
        for (label, _) in &items {
            assert!(
                !label.contains("pessoa") && !label.contains("Contas"),
                "{label}"
            );
        }
    }

    #[test]
    fn subtitulo_acompanha_o_destino() {
        let mut s = Settings::default();
        assert!(intro(&s).contains("desligado"));
        s.provider = ProviderChoice::Local;
        assert!(intro(&s).contains("Ollama"));
        s.provider = ProviderChoice::Cloud;
        assert!(intro(&s).starts_with("Isto vai para o OpenRouter"));
    }

    #[test]
    fn titulo_da_previa_traz_o_mes_e_a_leitura_conta_itens() {
        assert_eq!(
            preview_title("2026-11"),
            "Prévia do resumo de novembro 2026"
        );
        assert_eq!(count_label("Metas", 1), "Metas, 1 item");
        assert_eq!(count_label("Metas", 4), "Metas, 4 itens");
    }
}

#[cfg(test)]
mod never_goes_tests {
    use super::*;

    #[test]
    fn outra_conta_segue_a_visao() {
        assert!(never_goes(Book::Personal)[3].contains("Negócio na visão Pessoal"));
        assert!(never_goes(Book::Business)[3].contains("Pessoal na visão Negócio"));
        assert_eq!(
            never_goes(Book::Personal)[..3],
            never_goes(Book::Business)[..3]
        );
    }
}
