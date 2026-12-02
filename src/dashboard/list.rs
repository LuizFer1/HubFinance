//! Lista do mes da tela Lancamentos: filtros, linhas com as referencias resolvidas e grupos
//! por dia. Ordem e agrupamento sao os de `listTransactions` / `groupByDay` do app.

use std::collections::{BTreeMap, BTreeSet};

use super::aggregate::{NO_CATEGORY_COLOR, NO_CATEGORY_NAME, Totals, in_month, sort_desc, totals};
use super::contract::{Kind, ReportState};
use super::dataset::{Dataset, Transaction};
use super::money::Money;

/// Chave de "Sem categoria" no filtro e de "Sem autor" nos chips: string vazia, que nenhum
/// id de 26 caracteres colide.
pub const NONE_KEY: &str = "";

/// Icone de forma de pagamento nula ou apagada.
pub const NO_PAYMENT_ICON: &str = "circle-dashed";

/// Filtros da tela Lancamentos. Valem so nela e sobrevivem a troca de mes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Filters {
    /// `None` = todas; `Some("")` = "Sem categoria" (nula ou apagada); `Some(id)` = uma viva.
    pub category: Option<String>,
    /// Vazio = todos; `""` = sem autor (nulo ou perfil apagado, que colapsam como `findUser`).
    pub authors: BTreeSet<String>,
}

impl Filters {
    pub fn is_active(&self) -> bool {
        self.category.is_some() || !self.authors.is_empty()
    }

    pub fn clear(&mut self) {
        *self = Filters::default();
    }

    /// Liga ou desliga um chip de autor. Marcar todos os chips da tela (`all`) e o mesmo que
    /// "Todos": o conjunto volta a vazio, como no prototipo, para "Todos" acender e um perfil
    /// novo que chegue por sync ja entrar no filtro.
    pub fn toggle_author(&mut self, key: &str, all: &[String]) {
        if !self.authors.remove(key) {
            self.authors.insert(key.to_string());
        }
        if !all.is_empty() && all.iter().all(|k| self.authors.contains(k)) {
            self.authors.clear();
        }
    }

    fn matches(&self, dataset: &Dataset, tx: &Transaction) -> bool {
        let category_ok = self.category.as_deref().is_none_or(|wanted| {
            let actual = dataset
                .find_category(tx.category_id.as_deref())
                .map_or(NONE_KEY, |c| c.id.as_str());
            actual == wanted
        });
        let author_ok = self.authors.is_empty() || {
            let actual = dataset
                .find_user(tx.user_id.as_deref())
                .map_or(NONE_KEY, |u| u.id.as_str());
            self.authors.contains(actual)
        };
        category_ok && author_ok
    }
}

/// Autor visivel de uma linha (perfil vivo).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RowAuthor {
    pub id: String,
    pub name: String,
    /// Token de cor do perfil.
    pub color: String,
}

/// Uma linha da tabela (e de "Últimos lançamentos"), com tudo ja resolvido para a tela.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListRow {
    pub id: String,
    pub occurred_on: String,
    pub description: String,
    pub kind: Kind,
    pub amount_minor: i64,
    /// O valor como a coluna mostra: receita "+R$ 1,00", despesa "−R$ 1,00"; a mascara com
    /// "Ocultar valores". Pronto aqui para a tela nunca formatar dinheiro (formatar la vazaria o
    /// numero por cima do botao de ocultar).
    pub amount: String,
    /// "Sem categoria" (nula) ou "Categoria removida" (apagada), como `resolveCategoryName`.
    pub category_name: String,
    /// Token e icone so de categoria viva; `None` desenha o tile neutro.
    pub category_color: Option<String>,
    pub category_icon: Option<String>,
    pub author: Option<RowAuthor>,
    pub payment_name: String,
    /// Chave de icone do app; `circle-dashed` para forma nula ou apagada.
    pub payment_icon: String,
    /// Tag de recorrencia ("Mensal"... ou "Parcela 3/10"); `None` sem serie.
    pub recurrence_label: Option<String>,
    /// Transferencia ou oculto: a linha aparece, marcada, mas nao soma.
    pub report_state: Option<ReportState>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DayGroup {
    pub date: String,
    /// "Hoje · sex, 27 nov" / "Ontem · qui, 26 nov" / "Qua, 25 nov" (o cabecalho da GUI nova).
    /// `list_month` nao conhece "hoje": quem monta a tela (`build_transactions`) preenche.
    pub day_label: String,
    /// Receitas menos despesas do dia (das linhas que passaram no filtro).
    pub net_minor: i64,
    /// `net_minor` com sinal sempre ("+R$ 0,00" no zero), ou a mascara.
    pub net: String,
    pub rows: Vec<ListRow>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ListView {
    pub groups: Vec<DayGroup>,
    pub totals: Totals,
    pub count: usize,
    /// Os tres totais da linha de resumo, prontos: "+R$ 1,00", "−R$ 1,00" e o saldo com `−` so
    /// no negativo; a mascara com "Ocultar valores".
    pub income_label: String,
    pub expense_label: String,
    pub balance_label: String,
}

/// O valor da linha: so a receita leva `+`, a despesa sempre `−`. Receita negativa (dado torto
/// de outro aparelho) sai como zero, como sempre saiu.
fn row_amount(kind: Kind, amount_minor: i64, m: Money) -> String {
    match kind {
        Kind::Income => m.signed_plus(amount_minor.max(0)),
        Kind::Expense => m.minus(amount_minor),
    }
}

pub(crate) fn to_row(dataset: &Dataset, tx: &Transaction, m: Money) -> ListRow {
    let category = dataset.find_category(tx.category_id.as_deref());
    let payment = dataset.find_payment_method(tx.payment_method_id.as_deref());
    ListRow {
        id: tx.id.clone(),
        occurred_on: tx.occurred_on.clone(),
        description: tx.description.clone(),
        kind: tx.kind,
        amount_minor: tx.amount_minor,
        amount: row_amount(tx.kind, tx.amount_minor, m),
        category_name: dataset.category_name(tx.category_id.as_deref()),
        category_color: category.map(|c| c.color.clone()),
        category_icon: category.map(|c| c.icon.clone()),
        author: dataset.find_user(tx.user_id.as_deref()).map(|u| RowAuthor {
            id: u.id.clone(),
            name: u.name.clone(),
            color: u.color.clone(),
        }),
        payment_name: dataset.payment_method_name(tx.payment_method_id.as_deref()),
        payment_icon: payment.map_or_else(|| NO_PAYMENT_ICON.to_string(), |p| p.icon.clone()),
        recurrence_label: dataset.row_recurrence_label(tx),
        report_state: tx.report_state,
    }
}

/// O mes inteiro com os filtros, agrupado por dia (sem paginacao: o seletor de mes e a
/// paginacao).
pub fn list_month(dataset: &Dataset, month: &str, filters: &Filters, m: Money) -> ListView {
    let mut items: Vec<&Transaction> = in_month(dataset, month)
        .filter(|t| filters.matches(dataset, t))
        .collect();
    sort_desc(&mut items);
    let mut groups: Vec<DayGroup> = Vec::new();
    for tx in &items {
        // O saldo do dia e o que conta: a linha marcada aparece, mas nao entra na conta.
        let signed = match tx.kind {
            _ if !tx.counts_in_totals() => 0,
            Kind::Income => tx.amount_minor,
            Kind::Expense => tx.amount_minor.saturating_neg(),
        };
        // Consecutivos do mesmo dia: a lista ja esta ordenada por data.
        match groups.last_mut() {
            Some(group) if group.date == tx.occurred_on => {
                group.net_minor = group.net_minor.saturating_add(signed);
                group.rows.push(to_row(dataset, tx, m));
            }
            _ => groups.push(DayGroup {
                date: tx.occurred_on.clone(),
                day_label: String::new(),
                net_minor: signed,
                net: String::new(),
                rows: vec![to_row(dataset, tx, m)],
            }),
        }
    }
    for group in &mut groups {
        group.net = m.signed_plus(group.net_minor);
    }
    let totals = totals(items.iter().copied());
    ListView {
        groups,
        income_label: m.plus(totals.income_minor),
        expense_label: m.minus(totals.expense_minor),
        balance_label: m.signed(totals.balance_minor),
        totals,
        count: items.len(),
    }
}

/// Totais do mes com os mesmos filtros, sem montar linhas: o delta do saldo contra o mes
/// anterior so precisa dos numeros, e montar a lista inteira so para descarta-la custaria um
/// mes de `to_row` a cada reconstrucao.
pub fn month_totals(dataset: &Dataset, month: &str, filters: &Filters) -> Totals {
    totals(in_month(dataset, month).filter(|t| filters.matches(dataset, t)))
}

/// Uma opcao do menu de categoria. `color` e um token do app, ou `"neutral"` em "Todas", que a
/// tela traduz para `neutral_600`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CategoryOption {
    pub key: Option<String>,
    pub name: String,
    pub color: String,
    pub count: usize,
}

/// Marcador de cor de "Todas as categorias".
pub const ALL_CATEGORIES_COLOR: &str = "neutral";

/// "Todas" (contagem do mes), as categorias vivas com lancamento no mes em ordem alfabetica e
/// "Sem categoria" se houver. Categoria apagada nunca e opcao: os lancamentos dela estao em
/// "Sem categoria", como na rosca.
pub fn category_options(dataset: &Dataset, month: &str) -> Vec<CategoryOption> {
    let mut total = 0;
    let mut without = 0;
    // (nome minusculo, id) -> contagem: ordem alfabetica estavel com desempate por id.
    let mut counts: BTreeMap<(String, String), (String, String, usize)> = BTreeMap::new();
    for tx in in_month(dataset, month) {
        total += 1;
        match dataset.find_category(tx.category_id.as_deref()) {
            Some(c) => {
                counts
                    .entry((c.name.to_lowercase(), c.id.clone()))
                    .or_insert_with(|| (c.name.clone(), c.color.clone(), 0))
                    .2 += 1;
            }
            None => without += 1,
        }
    }
    let mut options = vec![CategoryOption {
        key: None,
        name: "Todas as categorias".into(),
        color: ALL_CATEGORIES_COLOR.into(),
        count: total,
    }];
    options.extend(
        counts
            .into_iter()
            .map(|((_, id), (name, color, count))| CategoryOption {
                key: Some(id),
                name,
                color,
                count,
            }),
    );
    if without > 0 {
        options.push(CategoryOption {
            key: Some(NONE_KEY.into()),
            name: NO_CATEGORY_NAME.into(),
            color: NO_CATEGORY_COLOR.into(),
            count: without,
        });
    }
    options
}

/// O mes tem lancamento sem autor visivel: so entao o chip "Sem autor" aparece.
pub fn has_unauthored(dataset: &Dataset, month: &str) -> bool {
    in_month(dataset, month).any(|t| dataset.find_user(t.user_id.as_deref()).is_none())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dashboard::fixtures;

    #[test]
    fn lista_mostra_parcela_k_de_n() {
        use crate::dashboard::dataset::RawRow;
        let row = |table: &str, id: &str, seq: i64, data: serde_json::Value| RawRow {
            table: table.into(),
            id: id.into(),
            deleted_at: None,
            seq,
            data: data.to_string(),
        };
        let mut ds = Dataset::default();
        ds.apply([
            row(
                "recurrences",
                "01HZZZZZZZZZZZZZZZZZZZZZR1",
                1,
                serde_json::json!({ "frequency": "monthly", "startOn": "2026-11-27",
                    "installments": 10, "scheduleType": "dayOfMonth", "scheduleN": 27 }),
            ),
            row(
                "transactions",
                "01HZZZZZZZZZZZZZZZZZZZZZT1",
                2,
                serde_json::json!({ "kind": "expense", "description": "Cadeira",
                    "amountMinor": 1000, "occurredOn": "2027-01-30",
                    "recurrenceId": "01HZZZZZZZZZZZZZZZZZZZZZR1",
                    "occurrenceKey": "01HZZZZZZZZZZZZZZZZZZZZZR1:2027-01" }),
            ),
            // Chave de jan com data em fev: so a chave decide a competencia.
            row(
                "transactions",
                "01HZZZZZZZZZZZZZZZZZZZZZT2",
                3,
                serde_json::json!({ "kind": "expense", "description": "Cadeira",
                    "amountMinor": 1000, "occurredOn": "2027-02-02",
                    "recurrenceId": "01HZZZZZZZZZZZZZZZZZZZZZR1",
                    "occurrenceKey": "01HZZZZZZZZZZZZZZZZZZZZZR1:2027-01" }),
            ),
        ]);
        let fev = list_month(&ds, "2027-02", &Filters::default(), Money::SHOWN);
        assert_eq!(
            fev.groups[0].rows[0].recurrence_label.as_deref(),
            Some("Parcela 3/10")
        );
        let v = list_month(&ds, "2027-01", &Filters::default(), Money::SHOWN);
        assert_eq!(
            v.groups[0].rows[0].recurrence_label.as_deref(),
            Some("Parcela 3/10")
        );
    }

    /// Fixture Grafite, valores literais: novembro tem 1 entrada e 19 saidas; outubro 1 e 4.
    #[test]
    fn grafite_contagens_e_total_do_dia_com_valores_literais() {
        use crate::dashboard::fixtures_grafite;
        let ds = fixtures_grafite();
        let f = Filters::default();
        let nov = month_totals(&ds, "2026-11", &f);
        assert_eq!((nov.income_count, nov.expense_count), (1, 19));
        assert_eq!(nov.balance_minor, 38_659);
        let out = month_totals(&ds, "2026-10", &f);
        assert_eq!((out.income_count, out.expense_count), (1, 4));
        assert_eq!(out.balance_minor, 141_029);
        let v = list_month(&ds, "2026-11", &f, Money::SHOWN);
        assert_eq!(v.count, 20);
        assert_eq!(v.totals, nov);
        assert_eq!(
            (v.groups[0].date.as_str(), v.groups[0].net.as_str()),
            ("2026-11-18", "−R$ 205,26")
        );
    }

    #[test]
    fn month_totals_bate_com_a_lista() {
        let ds = fixtures();
        let f = Filters::default();
        let v = list_month(&ds, "2026-09", &f, Money::SHOWN);
        assert_eq!(month_totals(&ds, "2026-09", &f), v.totals);
        assert_eq!(month_totals(&ds, "2026-01", &f).income_count, 0);
    }

    #[test]
    fn contagens_de_entradas_e_saidas_e_saldo_do_dia() {
        let ds = fixtures();
        let v = list_month(&ds, "2026-09", &Filters::default(), Money::SHOWN);
        assert_eq!(
            v.totals.income_count + v.totals.expense_count,
            v.groups
                .iter()
                .flat_map(|g| &g.rows)
                .filter(|r| r.report_state.is_none())
                .count()
        );
        for g in &v.groups {
            let net: i64 = g
                .rows
                .iter()
                .filter(|r| r.report_state.is_none())
                .map(|r| match r.kind {
                    Kind::Income => r.amount_minor,
                    Kind::Expense => -r.amount_minor,
                })
                .sum();
            assert_eq!(g.net_minor, net, "{}", g.date);
        }
    }

    fn ids(view: &ListView) -> Vec<&str> {
        view.groups
            .iter()
            .flat_map(|g| g.rows.iter().map(|r| r.id.as_str()))
            .collect()
    }

    fn filters(category: Option<&str>, authors: &[&str]) -> Filters {
        Filters {
            category: category.map(Into::into),
            authors: authors.iter().map(|a| a.to_string()).collect(),
        }
    }

    #[test]
    fn linha_marcada_aparece_marcada_mas_nao_soma_nem_no_dia() {
        use crate::dashboard::contract::ReportState;
        use crate::dashboard::dataset::{RawRow, TRANSACTIONS};

        let mut ds = Dataset::default();
        let mut seq = 0;
        let rows: Vec<RawRow> = [
            ("A", "expense", 1_000, None),
            ("B", "expense", 90_000, Some("transfer")),
            ("C", "income", 50_000, Some("hidden")),
        ]
        .into_iter()
        .map(|(id, kind, amount, state)| {
            seq += 1;
            let mut v = serde_json::json!({
                "kind": kind, "description": id, "amountMinor": amount,
                "occurredOn": "2026-09-10"
            });
            if let Some(state) = state {
                v["reportState"] = state.into();
            }
            RawRow {
                table: TRANSACTIONS.into(),
                id: id.into(),
                deleted_at: None,
                seq,
                data: v.to_string(),
            }
        })
        .collect();
        ds.apply(rows);

        let view = list_month(&ds, "2026-09", &Filters::default(), Money::SHOWN);
        assert_eq!(view.count, 3);
        assert_eq!(view.groups.len(), 1);
        assert_eq!(view.groups[0].rows.len(), 3);
        assert_eq!(view.groups[0].net_minor, -1_000);
        assert_eq!(view.totals.expense_minor, 1_000);
        assert_eq!(view.totals.income_minor, 0);
        let states: Vec<Option<ReportState>> = view.groups[0]
            .rows
            .iter()
            .map(|r| (r.id.as_str(), r.report_state))
            .filter(|(id, _)| *id != "A")
            .map(|(_, s)| s)
            .collect();
        assert!(states.contains(&Some(ReportState::Transfer)));
        assert!(states.contains(&Some(ReportState::Hidden)));
    }

    #[test]
    fn filtros_ativos_e_limpar() {
        assert!(!Filters::default().is_active());
        assert!(filters(Some("C1"), &[]).is_active());
        assert!(filters(Some(""), &[]).is_active());
        assert!(filters(None, &["U1"]).is_active());
        let mut f = filters(Some("C1"), &["U1"]);
        f.clear();
        assert_eq!(f, Filters::default());
    }

    #[test]
    fn marcar_todas_as_pessoas_volta_a_todos() {
        let all = vec!["U1".to_string(), "U2".to_string()];
        let mut f = Filters::default();
        f.toggle_author("U1", &all);
        assert_eq!(f.authors, BTreeSet::from(["U1".to_string()]));
        f.toggle_author("U2", &all);
        assert!(f.authors.is_empty(), "todas marcadas = Todos");
        f.toggle_author("U2", &all);
        f.toggle_author("U2", &all);
        assert!(f.authors.is_empty(), "desmarcar a unica volta a vazio");
        // Com o chip "Sem autor" na tela, ele conta como mais uma opcao.
        let with_none = vec!["U1".to_string(), "U2".to_string(), String::new()];
        f.toggle_author("U1", &with_none);
        f.toggle_author("U2", &with_none);
        assert_eq!(f.authors.len(), 2);
    }

    #[test]
    fn mes_sem_filtro_em_grupos_por_dia() {
        let ds = fixtures();
        let view = list_month(&ds, "2026-09", &Filters::default(), Money::SHOWN);
        assert_eq!(view.count, 7);
        assert_eq!(
            ids(&view),
            vec!["T10", "T09", "T08", "T13", "T11", "T07", "T06"]
        );
        let dates: Vec<&str> = view.groups.iter().map(|g| g.date.as_str()).collect();
        assert_eq!(
            dates,
            vec![
                "2026-09-24",
                "2026-09-14",
                "2026-09-12",
                "2026-09-10",
                "2026-09-05"
            ]
        );
        assert_eq!(view.groups[0].net_minor, -47_000);
        assert_eq!(view.groups[4].net_minor, 650_000);
        assert_eq!(view.totals.income_minor, 650_000);
        assert_eq!(view.totals.expense_minor, 231_000);
        assert_eq!(view.totals.income_count + view.totals.expense_count, 7);
        assert_eq!(view.income_label, "+R$ 6.500,00");
        assert_eq!(view.expense_label, "−R$ 2.310,00");
        assert_eq!(view.balance_label, "R$ 4.190,00");
        assert_eq!(view.groups[0].net, "−R$ 470,00");
        assert_eq!(view.groups[4].net, "+R$ 6.500,00");
        let empty = list_month(&ds, "2026-05", &Filters::default(), Money::SHOWN);
        assert!(empty.groups.is_empty());
        assert_eq!(empty.totals, Totals::default());
        // Mes vazio ainda mostra a linha de resumo zerada, com os sinais de sempre.
        assert_eq!(
            (empty.income_label.as_str(), empty.expense_label.as_str()),
            ("+R$ 0,00", "−R$ 0,00")
        );
    }

    #[test]
    fn filtro_de_categoria() {
        let ds = fixtures();
        let one = list_month(&ds, "2026-09", &filters(Some("C1"), &[]), Money::SHOWN);
        assert_eq!(ids(&one), vec!["T08"]);
        // "Sem categoria" pega a nula e a apagada.
        let none = list_month(&ds, "2026-09", &filters(Some(""), &[]), Money::SHOWN);
        assert_eq!(ids(&none), vec!["T10", "T11"]);
        assert_eq!(none.totals.expense_minor, 5_000);
    }

    #[test]
    fn filtro_de_autor() {
        let ds = fixtures();
        let ana = list_month(&ds, "2026-09", &filters(None, &["U1"]), Money::SHOWN);
        assert_eq!(ids(&ana), vec!["T10", "T08", "T06"]);
        let both = list_month(&ds, "2026-09", &filters(None, &["U1", "U2"]), Money::SHOWN);
        assert_eq!(ids(&both), vec!["T10", "T09", "T08", "T07", "T06"]);
        // Sem autor e autor apagado colapsam.
        let nobody = list_month(&ds, "2026-09", &filters(None, &[""]), Money::SHOWN);
        assert_eq!(ids(&nobody), vec!["T13", "T11"]);
        // Combinados: Ana + Alimentacao.
        let combo = list_month(&ds, "2026-09", &filters(Some("C1"), &["U1"]), Money::SHOWN);
        assert_eq!(ids(&combo), vec!["T08"]);
        let nothing = list_month(&ds, "2026-09", &filters(Some("C1"), &["U2"]), Money::SHOWN);
        assert_eq!(nothing.count, 0);
        assert!(nothing.groups.is_empty());
    }

    #[test]
    fn linha_resolve_referencias() {
        let ds = fixtures();
        let view = list_month(&ds, "2026-09", &Filters::default(), Money::SHOWN);
        let row = |id: &str| {
            view.groups
                .iter()
                .flat_map(|g| g.rows.iter())
                .find(|r| r.id == id)
                .unwrap()
                .clone()
        };
        let market = row("T08");
        assert_eq!(market.category_name, "Alimentação");
        assert_eq!(market.category_color.as_deref(), Some("orange"));
        assert_eq!(market.category_icon.as_deref(), Some("utensils"));
        assert_eq!(market.author.as_ref().map(|a| a.name.as_str()), Some("Ana"));
        assert_eq!(
            market.author.as_ref().map(|a| a.color.as_str()),
            Some("fuchsia")
        );
        assert_eq!(market.payment_name, "Crédito");
        assert_eq!(market.payment_icon, "credit-card");
        assert_eq!(market.recurrence_label, None);

        let bread = row("T10");
        assert_eq!(bread.category_name, "Sem categoria");
        assert_eq!(bread.category_color, None);
        assert_eq!(bread.category_icon, None);

        let gift = row("T11");
        assert_eq!(gift.category_name, "Categoria removida");
        assert_eq!(gift.category_color, None);
        assert_eq!(gift.author, None);
        assert_eq!(gift.payment_name, "Sem forma de pagamento");
        assert_eq!(gift.payment_icon, "circle-dashed");

        let parking = row("T13");
        assert_eq!(parking.author, None, "autor apagado some");
        assert_eq!(parking.payment_name, "Forma removida");
        assert_eq!(parking.payment_icon, "circle-dashed");

        assert_eq!(row("T06").recurrence_label.as_deref(), Some("Mensal"));
    }

    #[test]
    fn opcoes_de_categoria() {
        let ds = fixtures();
        let options = category_options(&ds, "2026-09");
        let summary: Vec<(Option<&str>, &str, &str, usize)> = options
            .iter()
            .map(|o| (o.key.as_deref(), o.name.as_str(), o.color.as_str(), o.count))
            .collect();
        assert_eq!(
            summary,
            vec![
                (None, "Todas as categorias", "neutral", 7),
                (Some("C1"), "Alimentação", "orange", 1),
                (Some("C2"), "Moradia", "amber", 1),
                (Some("C4"), "Salário", "emerald", 1),
                (Some("C3"), "Transporte", "sky", 2),
                (Some(""), "Sem categoria", "slate", 2),
            ]
        );
        // Agosto: sem "Sem categoria"; categoria apagada nunca e opcao.
        let aug = category_options(&ds, "2026-08");
        assert!(aug.iter().all(|o| o.key.as_deref() != Some("")));
        assert!(aug.iter().all(|o| o.key.as_deref() != Some("C5")));
        // Mes vazio: so "Todas" com zero.
        let may = category_options(&ds, "2026-05");
        assert_eq!(may.len(), 1);
        assert_eq!(may[0].count, 0);
    }

    #[test]
    fn filtro_de_categoria_inclui_a_copia_fundida() {
        let ds = crate::dashboard::fixtures_with_merged();
        let view = list_month(&ds, "2026-09", &filters(Some("C1"), &[]), Money::SHOWN);
        assert_eq!(ids(&view), vec!["T08", "T20"]);
        let none = list_month(&ds, "2026-09", &filters(Some(""), &[]), Money::SHOWN);
        assert!(!ids(&none).contains(&"T20"));
    }

    #[test]
    fn opcoes_somam_a_copia_no_padrao() {
        let ds = crate::dashboard::fixtures_with_merged();
        let options = category_options(&ds, "2026-09");
        let c1 = options
            .iter()
            .find(|o| o.key.as_deref() == Some("C1"))
            .unwrap();
        assert_eq!(c1.count, 2);
        assert!(options.iter().all(|o| o.key.as_deref() != Some("C6")));
        let none = options
            .iter()
            .find(|o| o.key.as_deref() == Some(""))
            .unwrap();
        assert_eq!(none.count, 2, "a copia nao vai para Sem categoria");
    }

    #[test]
    fn linha_da_copia_mostra_o_padrao() {
        let ds = crate::dashboard::fixtures_with_merged();
        let row = to_row(&ds, &ds.transactions["T20"], Money::SHOWN);
        assert_eq!(row.category_name, "Alimentação");
        assert_eq!(row.category_color.as_deref(), Some("orange"));
        assert_eq!(row.category_icon.as_deref(), Some("utensils"));
        assert_eq!(row.payment_name, "Crédito");
        assert_eq!(row.payment_icon, "credit-card");
    }

    #[test]
    fn mes_com_lancamento_sem_autor() {
        let ds = fixtures();
        assert!(has_unauthored(&ds, "2026-09"));
        assert!(!has_unauthored(&ds, "2026-08"));
        assert!(!has_unauthored(&ds, "2026-05"));
    }
}
