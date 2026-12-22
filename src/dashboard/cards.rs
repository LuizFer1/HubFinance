//! Faturas de cartao de credito calculadas dos lancamentos. Port de `cards/invoice.ts` do app
//! (`card.ts` ja vive no contrato: `contract::card_day` e `PaymentMethodFields::card`).
//!
//! Nada aqui e a fatura "do banco": e a soma do que foi lancado no cartao, e a aberta muda a
//! cada compra. Por isso a tela a rotula como estimativa.

use std::collections::BTreeMap;

use super::contract::Kind;
use super::dataset::{Dataset, InvoicePayment, PaymentMethod, Transaction};
use super::periods::{day_of_month_clamped, days_in_month, shift_month};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InvoiceStatus {
    /// Ainda nao fechou em `today` (fecha hoje conta como aberta): o valor e estimativa.
    Open,
    /// Fechou e ainda nao venceu. No dia do vencimento ainda esta `Closed`: so passa a `Overdue`
    /// no dia seguinte (`due_on < today`).
    Closed,
    /// Venceu sem pagamento registrado e com total positivo (fatura so de estorno nunca vence).
    Overdue,
    /// Tem pagamento vivo registrado no app; vence qualquer outro status, inclusive o de aberta.
    Paid,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Invoice {
    pub card_id: String,
    /// Mes em que a fatura fecha (`YYYY-MM`): e a identidade dela.
    pub month: String,
    /// Fechamento real, ja limitado ao ultimo dia do mes.
    pub closes_on: String,
    pub due_on: String,
    pub status: InvoiceStatus,
    /// Compras menos estornos (receita no cartao abate).
    pub total_minor: i64,
    /// Mais recentes primeiro (data, depois id, decrescentes).
    pub items: Vec<Transaction>,
    /// Pagamento vivo escolhido para esta fatura. A tela mostraria "Paga em ..." com ele; hoje
    /// nenhuma tela do hub lista faturas.
    pub payment: Option<InvoicePayment>,
}

/// Pagamento vivo de uma fatura (cartao + mes em que fecha). So vivas: um pagamento apagado
/// mais novo da mesma chave nao anula o vivo (o `rowForKey` do app). Entre vivas vale a regra
/// R, a mesma de `budgets::current_budgets`: maior `(updated_at, id)`, com `None` perdendo de
/// qualquer `Some`; o id desempata porque a ordem do `HashMap` muda a cada execucao. Compara o
/// `payment_method_id` cru, sem seguir `mergedInto`, como `card_invoices` faz com os lancamentos.
fn payment_of<'a>(ds: &'a Dataset, card_id: &str, month: &str) -> Option<&'a InvoicePayment> {
    ds.alive_invoice_payments()
        .filter(|p| p.payment_method_id == card_id && p.invoice_month == month)
        .max_by(|a, b| (a.updated_at.as_deref(), &a.id).cmp(&(b.updated_at.as_deref(), &b.id)))
}

/// `invoiceMonthOf` do app: compra ate o dia do fechamento (inclusive) cai na fatura que fecha
/// naquele mes; depois dele, na do mes seguinte. O fechamento e limitado ao ultimo dia do mes
/// (fechamento 31 em fevereiro fecha no 28 ou 29).
pub fn invoice_month_of(occurred_on: &str, closing_day: u8) -> String {
    let month = occurred_on.get(..7).unwrap_or(occurred_on);
    let day: u8 = occurred_on
        .get(8..10)
        .and_then(|d| d.parse().ok())
        .unwrap_or(0);
    if day <= closing_day.min(days_in_month(month)) {
        month.to_string()
    } else {
        shift_month(month, 1)
    }
}

/// `invoiceDates` do app: fechamento e vencimento da fatura que fecha em `month`. Vencimento
/// no mesmo dia do fechamento ou antes so pode ser o do mes seguinte (a fatura fecha e depois
/// vence); os dois dias sao limitados ao ultimo do mes.
pub fn invoice_dates(month: &str, closing_day: u8, due_day: u8) -> (String, String) {
    let due_month = if due_day <= closing_day {
        shift_month(month, 1)
    } else {
        month.to_string()
    };
    (
        day_of_month_clamped(month, i64::from(closing_day)),
        day_of_month_clamped(&due_month, i64::from(due_day)),
    )
}

/// `cardInvoices` do app: faturas de um cartao, mais recentes primeiro. A que contem `today`
/// sempre aparece (mesmo vazia); as outras so se tiveram compra. Cartao por completar nao tem
/// fatura. Entra o que conta nos totais, e so pelo `paymentMethodId` cru da linha, como o app
/// (sem seguir `mergedInto`: cartao nao e padrao fundido).
pub fn card_invoices(ds: &Dataset, method: &PaymentMethod, today: &str) -> Vec<Invoice> {
    let Some(card) = method.card.as_ref() else {
        return Vec::new();
    };
    let mut by_month: BTreeMap<String, Vec<&Transaction>> = BTreeMap::new();
    by_month.insert(invoice_month_of(today, card.closing_day), Vec::new());
    for row in ds.alive_transactions() {
        if row.payment_method_id.as_deref() != Some(method.id.as_str()) || !row.counts_in_totals() {
            continue;
        }
        by_month
            .entry(invoice_month_of(&row.occurred_on, card.closing_day))
            .or_default()
            .push(row);
    }
    by_month
        .into_iter()
        .rev()
        .map(|(month, mut items)| {
            let (closes_on, due_on) = invoice_dates(&month, card.closing_day, card.due_day);
            items.sort_by(|a, b| {
                b.occurred_on
                    .cmp(&a.occurred_on)
                    .then_with(|| b.id.cmp(&a.id))
            });
            let total_minor = items.iter().fold(0i64, |sum, t| match t.kind {
                Kind::Expense => sum.saturating_add(t.amount_minor),
                Kind::Income => sum.saturating_sub(t.amount_minor),
            });
            // Pagamento vence qualquer status; fatura so de estorno (total <= 0) nunca vence,
            // como em `invoice.ts`.
            let payment = payment_of(ds, &method.id, &month).cloned();
            let status = if payment.is_some() {
                InvoiceStatus::Paid
            } else if closes_on.as_str() >= today {
                InvoiceStatus::Open
            } else if due_on.as_str() < today && total_minor > 0 {
                InvoiceStatus::Overdue
            } else {
                InvoiceStatus::Closed
            };
            Invoice {
                card_id: method.id.clone(),
                month,
                closes_on,
                due_on,
                status,
                total_minor,
                items: items.into_iter().cloned().collect(),
                payment,
            }
        })
        .collect()
}

/// `chargedMinor` do app: quanto da fatura ja foi gasto ate `today`. A compra datada para frente
/// fica de fora, porque quem marcou a fatura como paga nao podia ter pago o que ainda nao comprou.
fn charged_minor(invoice: &Invoice, today: &str) -> i64 {
    invoice
        .items
        .iter()
        .filter(|t| t.occurred_on.as_str() <= today)
        .fold(0i64, |sum, t| match t.kind {
            Kind::Expense => sum.saturating_add(t.amount_minor),
            Kind::Income => sum.saturating_sub(t.amount_minor),
        })
}

/// `owedMinor` do app: quanto ainda falta pagar ao banco. Com pagamento, e o resto (compras ate
/// `today` menos o valor pago), e so ate o vencimento, inclusive: depois dele a pessoa ja acertou
/// com o banco, e a diferenca seria cobrada para sempre. Pago a mais nao vira credito.
pub fn owed_minor(invoice: &Invoice, today: &str) -> i64 {
    let charged = charged_minor(invoice, today);
    match &invoice.payment {
        None => charged,
        Some(_) if invoice.due_on.as_str() < today => 0,
        Some(p) => charged.saturating_sub(p.amount_minor).max(0),
    }
}

/// Fatura em "Proximas saidas" (`UpcomingInvoice` do app, spec 6.2.10 e 7.11).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpcomingInvoice {
    pub card_id: String,
    /// Nome que a pessoa deu ao cartao ("Fatura Mercado Pago"), nao o `bank`.
    pub card_name: String,
    pub icon: String,
    /// Mes em que a fatura fecha.
    pub month: String,
    pub due_on: String,
    /// Aberta = estimativa ("~"); fechada = valor certo. Nunca `Paid`: o resto de uma fatura
    /// paga leva o status do ciclo dela, e quem diz que e resto e `rest`.
    pub status: InvoiceStatus,
    /// Quanto falta pagar: o total, ou so o resto quando `rest`.
    pub total_minor: i64,
    /// Ja marcada como paga, com compras alem do valor pago: a linha e so do que faltou.
    pub rest: bool,
    /// Fatura / renda fixa do mes do vencimento, em %; `None` sem renda fixa.
    pub income_percent: Option<i64>,
}

/// Acima desta parte da renda a porcentagem da fatura vira atencao (`warning`).
pub const INVOICE_WARNING_PERCENT: i64 = 30;

/// `upcomingInvoices` do app: faturas de cartoes vivos e completos com vencimento de `today`
/// (inclusive: vence hoje ainda precisa estar na conta) ate `today + days`, total positivo, por
/// vencimento e depois id do cartao. E **saida de caixa**, nao despesa nova: cada compra ja e
/// despesa no dia dela; nada daqui entra em total, previsao ou ritmo. Como no app, nao ha dedupe
/// com "Proximas saidas" de recorrencia: uma serie paga no cartao aparece la pela ocorrencia que
/// ainda vem, e a fatura so soma o que ja foi lancado. A paga sai, menos o
/// resto das compras alem do valor pago (`owed_minor`, a mesma conta do celular); a vencida, com ou
/// sem pagamento, sai pela janela, que comeca hoje.
pub fn upcoming_invoices(ds: &Dataset, today: &str, days: i64) -> Vec<UpcomingInvoice> {
    let limit = super::periods::shift_day(today, days);
    let mut found = Vec::new();
    for method in ds.payment_methods.values().filter(|m| !m.deleted) {
        for invoice in card_invoices(ds, method, today) {
            if invoice.due_on.as_str() < today || invoice.due_on > limit {
                continue;
            }
            let rest = invoice.payment.is_some();
            // Sem pagamento vale o total, com a compra futura: e a estimativa da fatura aberta.
            let total_minor = if rest {
                owed_minor(&invoice, today)
            } else {
                invoice.total_minor
            };
            if total_minor <= 0 {
                continue;
            }
            let income = super::recurrence::recurring_month(
                ds,
                invoice.due_on.get(..7).unwrap_or(&invoice.due_on),
            )
            .income_minor;
            found.push(UpcomingInvoice {
                card_id: method.id.clone(),
                card_name: method.name.clone(),
                icon: method.icon.clone(),
                income_percent: (income > 0).then(|| {
                    super::aggregate::js_round(total_minor as f64 / income as f64 * 100.0) as i64
                }),
                month: invoice.month,
                due_on: invoice.due_on,
                status: if invoice.closes_on.as_str() >= today {
                    InvoiceStatus::Open
                } else {
                    InvoiceStatus::Closed
                },
                total_minor,
                rest,
            });
        }
    }
    found.sort_by(|a, b| {
        a.due_on
            .cmp(&b.due_on)
            .then_with(|| a.card_id.cmp(&b.card_id))
    });
    found
}

#[cfg(test)]
mod upcoming_tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::dashboard::aggregate::{in_month, totals};
    use crate::dashboard::dataset::{PAYMENT_METHODS, RECURRENCES, TRANSACTIONS};
    use crate::dashboard::insights::forecast;
    use crate::dashboard::{GRAFITE_TODAY, dataset_of, fixtures_grafite};

    const TODAY: &str = "2026-11-19";
    type Row = (&'static str, &'static str, bool, Value);

    fn card(id: &'static str, closing: u8, due: u8) -> Row {
        (
            PAYMENT_METHODS,
            id,
            false,
            json!({ "name": "Nubank", "icon": "credit-card", "kind": "credit", "bank": "Nubank",
                    "closingDay": closing, "dueDay": due }),
        )
    }

    fn purchase(id: &'static str, method: &str, on: &str, amount: i64, kind: &str) -> Row {
        (
            TRANSACTIONS,
            id,
            false,
            json!({ "kind": kind, "description": "Compra", "amountMinor": amount,
                    "occurredOn": on, "paymentMethodId": method }),
        )
    }

    fn buy(id: &'static str, method: &str, on: &str) -> Row {
        purchase(id, method, on, 1_000, "expense")
    }

    fn due(ds: &Dataset, today: &str) -> Vec<String> {
        upcoming_invoices(ds, today, 30)
            .into_iter()
            .map(|i| i.due_on)
            .collect()
    }

    #[test]
    fn fatura() {
        // 3.2: compras no PMP com invoiceMonthOf = 2026-11; vence 2026-12-08, aberta, 15%.
        assert_eq!(
            upcoming_invoices(&fixtures_grafite(), GRAFITE_TODAY, 30),
            [UpcomingInvoice {
                card_id: "PMP".into(),
                card_name: "Mercado Pago".into(),
                icon: "credit-card".into(),
                month: "2026-11".into(),
                due_on: "2026-12-08".into(),
                status: InvoiceStatus::Open,
                total_minor: 51_515,
                rest: false,
                income_percent: Some(15),
            }]
        );
    }

    #[test]
    fn fatura_paga_sai_das_proximas() {
        let mut ds = fixtures_grafite();
        ds.apply([crate::dashboard::dataset::RawRow {
            table: "invoicePayments".into(),
            id: "PGPMP".into(),
            deleted_at: None,
            seq: ds.loaded_seq + 1,
            data: serde_json::json!({ "paymentMethodId": "PMP", "invoiceMonth": "2026-11",
                "paidOn": "2026-11-18", "amountMinor": 51515 })
            .to_string(),
        }]);
        assert!(upcoming_invoices(&ds, GRAFITE_TODAY, 30).is_empty());
    }

    #[test]
    fn fatura_nunca_soma_em_despesa() {
        let ds = fixtures_grafite();
        assert_eq!(upcoming_invoices(&ds, GRAFITE_TODAY, 30).len(), 1);
        assert_eq!(totals(in_month(&ds, "2026-11")).expense_minor, 311_341);
        assert_eq!(
            forecast(&ds, GRAFITE_TODAY).map(|f| f.expected_expense_minor),
            Some(445_927)
        );
    }

    #[test]
    fn janela_de_hoje_inclusive_ate_hoje_mais_30() {
        // Fecha dia 5, vence dia 12.
        let ds = dataset_of(vec![
            card("C", 5, 12),
            buy("a", "C", "2026-11-01"),
            buy("b", "C", "2026-11-10"),
            buy("c", "C", "2026-12-10"),
        ]);
        assert_eq!(due(&ds, TODAY), ["2026-12-12"]);
        assert_eq!(due(&ds, "2026-12-12"), ["2026-12-12"]);
        assert_eq!(due(&ds, "2026-12-13"), ["2027-01-12"]);
    }

    #[test]
    fn fechada_continua_ate_vencer_e_a_aberta_e_a_do_ciclo_de_hoje() {
        let ds = dataset_of(vec![
            card("D", 10, 25),
            buy("a", "D", "2026-11-05"),
            buy("b", "D", "2026-11-15"),
        ]);
        let got: Vec<(String, InvoiceStatus, i64)> = upcoming_invoices(&ds, "2026-11-25", 30)
            .into_iter()
            .map(|i| (i.due_on, i.status, i.total_minor))
            .collect();
        assert_eq!(
            got,
            [
                ("2026-11-25".to_string(), InvoiceStatus::Closed, 1_000),
                ("2026-12-25".to_string(), InvoiceStatus::Open, 1_000),
            ]
        );
    }

    #[test]
    fn total_zero_ou_negativo_nao_entra() {
        let ds = dataset_of(vec![
            card("C", 5, 12),
            purchase("a", "C", "2026-11-10", 1_000, "expense"),
            purchase("b", "C", "2026-11-12", 1_500, "income"),
        ]);
        assert!(upcoming_invoices(&ds, TODAY, 30).is_empty());
    }

    #[test]
    fn cartao_por_completar_apagado_ou_de_outro_tipo_nao_tem_fatura() {
        let legacy = (
            PAYMENT_METHODS,
            "L",
            false,
            json!({ "name": "Antigo", "icon": "credit-card", "kind": "credit" }),
        );
        let mut pix = card("P", 5, 12);
        pix.3["kind"] = json!("pix");
        let mut gone = card("G", 5, 12);
        gone.2 = true;
        let ds = dataset_of(vec![
            legacy,
            pix,
            gone,
            buy("pL", "L", "2026-11-10"),
            buy("pP", "P", "2026-11-10"),
            buy("pG", "G", "2026-11-10"),
        ]);
        assert!(upcoming_invoices(&ds, TODAY, 30).is_empty());
    }

    #[test]
    fn ordena_por_vencimento_entre_cartoes() {
        let ds = dataset_of(vec![
            card("C", 5, 12),
            card("E", 10, 20),
            buy("a", "C", "2026-11-10"),
            buy("b", "E", "2026-11-05"),
        ]);
        let ids: Vec<String> = upcoming_invoices(&ds, TODAY, 30)
            .into_iter()
            .map(|i| i.card_id)
            .collect();
        assert_eq!(ids, ["E", "C"]);
    }

    #[test]
    fn porcentagem_da_renda_so_com_renda_fixa_no_mes_do_vencimento() {
        let rows = || {
            vec![
                card("C", 5, 12),
                purchase("a", "C", "2026-11-10", 130_000, "expense"),
            ]
        };
        let ds = dataset_of(rows());
        assert_eq!(upcoming_invoices(&ds, TODAY, 30)[0].income_percent, None);
        let mut with_salary = rows();
        with_salary.push((
            RECURRENCES,
            "S",
            false,
            json!({ "frequency": "monthly", "kind": "income", "amountMinor": 400_000,
                    "scheduleType": "dayOfMonth", "scheduleN": 5, "startOn": "2026-12-05",
                    "active": true }),
        ));
        // 130000 / 400000 = 32,5% -> 33.
        let ds = dataset_of(with_salary);
        assert_eq!(
            upcoming_invoices(&ds, TODAY, 30)[0].income_percent,
            Some(33)
        );
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::dashboard::contract::{card_day, parse_payment_method};
    use crate::dashboard::dataset::{PAYMENT_METHODS, TRANSACTIONS};
    use crate::dashboard::dataset_of;

    fn merge(mut base: Value, over: Value) -> Value {
        if let (Some(b), Some(o)) = (base.as_object_mut(), over.as_object()) {
            for (k, v) in o {
                b.insert(k.clone(), v.clone());
            }
        }
        base
    }

    /// `card()` de `fixtures.fake.ts`: cartao completo, fecha 5 e vence 12.
    fn card(id: &str, over: Value) -> Value {
        merge(
            json!({
                "name": id, "icon": "credit-card", "color": "violet", "kind": "credit",
                "bank": id, "closingDay": 5, "dueDay": 12
            }),
            over,
        )
    }

    /// `legacyCard()`: o `credit` de antes, sem banco, fechamento nem vencimento.
    fn legacy_card(id: &str) -> Value {
        json!({ "name": id, "icon": "credit-card", "color": "violet", "kind": "credit" })
    }

    fn complete(data: Value) -> bool {
        parse_payment_method(&data.to_string())
            .map(|f| f.is_complete_card())
            .unwrap_or(false)
    }

    /// `isIncompleteCard` do app: credito sem os dados do cartao.
    fn incomplete(data: Value) -> bool {
        parse_payment_method(&data.to_string())
            .map(|f| f.is_credit() && !f.is_complete_card())
            .unwrap_or(false)
    }

    /// `card.test.ts`.
    mod card {
        use super::*;

        #[test]
        fn aceita_inteiros_de_1_a_31() {
            for day in [1, 15, 28, 31] {
                assert!(card_day(Some(&json!(day))).is_some(), "{day}");
            }
        }

        /// O `NaN` do app nao existe em JSON; os demais valores sao os mesmos.
        #[test]
        fn recusa_zero_32_decimal_texto_e_nulo() {
            for day in [
                json!(0),
                json!(32),
                json!(-1),
                json!(5.5),
                json!("5"),
                Value::Null,
            ] {
                assert_eq!(card_day(Some(&day)), None, "{day}");
            }
            assert_eq!(card_day(None), None);
        }

        #[test]
        fn credito_com_banco_e_os_dois_dias_e_completo() {
            assert!(complete(card("nu", json!({}))));
            assert!(!incomplete(card("nu", json!({}))));
        }

        #[test]
        fn credito_sem_algum_dos_tres_e_por_completar() {
            assert!(incomplete(legacy_card("velho")));
            assert!(incomplete(card("a", json!({ "bank": "  " }))));
            assert!(incomplete(card("b", json!({ "closingDay": null }))));
            assert!(incomplete(card("c", json!({ "dueDay": 99 }))));
        }

        #[test]
        fn outros_tipos_nunca_sao_cartao_por_completar() {
            let pix = card(
                "pix",
                json!({ "kind": "pix", "bank": null, "closingDay": null, "dueDay": null }),
            );
            assert!(!incomplete(pix.clone()));
            assert!(!complete(pix));
        }
    }

    /// `invoice.test.ts` (`invoiceMonthOf`).
    mod invoice_month_of {
        use super::*;

        #[test]
        fn compra_antes_do_fechamento_fica_na_fatura_que_fecha_no_mes() {
            assert_eq!(invoice_month_of("2026-10-03", 5), "2026-10");
        }

        #[test]
        fn compra_no_dia_do_fechamento_fica_na_fatura_que_fecha_naquele_dia() {
            assert_eq!(invoice_month_of("2026-10-05", 5), "2026-10");
        }

        #[test]
        fn compra_depois_do_fechamento_vai_para_a_fatura_do_mes_seguinte() {
            assert_eq!(invoice_month_of("2026-10-06", 5), "2026-11");
        }

        #[test]
        fn virada_de_ano_depois_do_fechamento_de_dezembro_cai_em_janeiro_do_ano_seguinte() {
            assert_eq!(invoice_month_of("2026-12-20", 10), "2027-01");
            assert_eq!(invoice_month_of("2026-12-10", 10), "2026-12");
            assert_eq!(invoice_month_of("2027-01-02", 10), "2027-01");
        }

        #[test]
        fn fechamento_no_31_em_mes_curto_vale_o_ultimo_dia() {
            // Fevereiro de 2027 tem 28 dias: o dia 28 ja e o fechamento.
            assert_eq!(invoice_month_of("2027-02-28", 31), "2027-02");
            assert_eq!(invoice_month_of("2027-03-01", 31), "2027-03");
            // Ano bissexto: o dia 29 fecha, e o 28 ainda e antes.
            assert_eq!(invoice_month_of("2028-02-28", 31), "2028-02");
            assert_eq!(invoice_month_of("2028-02-29", 31), "2028-02");
            assert_eq!(invoice_month_of("2028-03-01", 31), "2028-03");
        }

        #[test]
        fn fechamento_no_30_em_fevereiro_tambem_usa_o_ultimo_dia() {
            assert_eq!(invoice_month_of("2027-02-28", 30), "2027-02");
        }
    }

    /// `invoice.test.ts` (`invoiceDates`).
    mod invoice_dates {
        use super::*;

        fn dates(month: &str, closing: u8, due: u8) -> String {
            let (c, d) = invoice_dates(month, closing, due);
            format!("{c} {d}")
        }

        #[test]
        fn vencimento_depois_do_fechamento_fica_no_mesmo_mes() {
            assert_eq!(dates("2026-10", 5, 12), "2026-10-05 2026-10-12");
        }

        #[test]
        fn vencimento_menor_que_o_fechamento_cai_no_mes_seguinte() {
            assert_eq!(dates("2026-10", 25, 5), "2026-10-25 2026-11-05");
        }

        #[test]
        fn vencimento_no_mesmo_dia_do_fechamento_tambem_vai_para_o_mes_seguinte() {
            assert_eq!(dates("2026-10", 10, 10), "2026-10-10 2026-11-10");
        }

        #[test]
        fn virada_de_ano_fatura_de_dezembro_vence_em_janeiro() {
            assert_eq!(dates("2026-12", 25, 5), "2026-12-25 2027-01-05");
        }

        #[test]
        fn mes_curto_limita_fechamento_e_vencimento_ao_ultimo_dia() {
            assert_eq!(dates("2027-02", 31, 30), "2027-02-28 2027-03-30");
            assert_eq!(dates("2027-01", 20, 31), "2027-01-20 2027-01-31");
            // Vencimento 30 num mes de 30 dias, e 31 num mes de 30 dias.
            assert_eq!(dates("2026-04", 10, 31), "2026-04-10 2026-04-30");
        }
    }

    /// `invoice.test.ts` (`cardInvoices`).
    mod card_invoices {
        use super::*;

        /// `purchase()` de `fixtures.fake.ts`.
        fn purchase(method: Option<&str>, on: &str, amount: i64, over: Value) -> Value {
            merge(
                json!({
                    "kind": "expense", "description": "compra", "amountMinor": amount,
                    "occurredOn": on, "paymentMethodId": method
                }),
                over,
            )
        }

        fn invoices(
            methods: Vec<(&str, Value)>,
            purchases: Vec<(&str, bool, Value)>,
            card_id: &str,
            today: &str,
        ) -> Vec<Invoice> {
            let mut rows: Vec<(&str, &str, bool, Value)> = methods
                .into_iter()
                .map(|(id, data)| (PAYMENT_METHODS, id, false, data))
                .collect();
            rows.extend(
                purchases
                    .into_iter()
                    .map(|(id, deleted, data)| (TRANSACTIONS, id, deleted, data)),
            );
            let ds = dataset_of(rows);
            ds.payment_methods
                .get(card_id)
                .map(|m| card_invoices(&ds, m, today))
                .unwrap_or_default()
        }

        fn nu() -> (&'static str, Value) {
            ("nu", card("nu", json!({ "closingDay": 5, "dueDay": 12 })))
        }

        fn summary(list: &[Invoice]) -> Vec<(&str, InvoiceStatus, i64)> {
            list.iter()
                .map(|i| (i.month.as_str(), i.status, i.total_minor))
                .collect()
        }

        fn ids(invoice: &Invoice) -> Vec<&str> {
            invoice.items.iter().map(|t| t.id.as_str()).collect()
        }

        #[test]
        fn separa_a_fatura_aberta_das_anteriores() {
            let list = invoices(
                vec![nu()],
                vec![
                    (
                        "a",
                        false,
                        purchase(Some("nu"), "2026-09-20", 10_000, json!({})),
                    ),
                    (
                        "b",
                        false,
                        purchase(Some("nu"), "2026-10-02", 2_500, json!({})),
                    ),
                    (
                        "c",
                        false,
                        purchase(Some("nu"), "2026-10-06", 4_000, json!({})),
                    ),
                ],
                "nu",
                "2026-10-10",
            );
            // Hoje (dia 10, depois do fechamento do dia 5) esta na fatura que fecha em novembro.
            assert_eq!(
                summary(&list),
                [
                    ("2026-11", InvoiceStatus::Open, 4_000),
                    ("2026-10", InvoiceStatus::Closed, 12_500)
                ]
            );
            assert_eq!(
                (list[0].closes_on.as_str(), list[0].due_on.as_str()),
                ("2026-11-05", "2026-11-12")
            );
        }

        #[test]
        fn antes_do_fechamento_a_fatura_aberta_e_a_que_fecha_neste_mes() {
            let list = invoices(
                vec![nu()],
                vec![(
                    "a",
                    false,
                    purchase(Some("nu"), "2026-10-02", 1_000, json!({})),
                )],
                "nu",
                "2026-10-04",
            );
            assert_eq!(summary(&list)[0], ("2026-10", InvoiceStatus::Open, 1_000));
        }

        #[test]
        fn no_proprio_dia_do_fechamento_a_fatura_ainda_esta_aberta() {
            let list = invoices(vec![nu()], vec![], "nu", "2026-10-05");
            assert_eq!(
                (list[0].month.as_str(), list[0].status),
                ("2026-10", InvoiceStatus::Open)
            );
        }

        #[test]
        fn a_fatura_aberta_aparece_mesmo_sem_compra() {
            let list = invoices(vec![nu()], vec![], "nu", "2026-10-10");
            assert_eq!(list.len(), 1);
            assert_eq!(
                (list[0].status, list[0].total_minor),
                (InvoiceStatus::Open, 0)
            );
            assert!(list[0].items.is_empty());
        }

        #[test]
        fn so_soma_o_que_e_do_cartao_e_conta_nos_totais() {
            let list = invoices(
                vec![nu(), ("outro", card("outro", json!({})))],
                vec![
                    (
                        "a",
                        false,
                        purchase(Some("nu"), "2026-10-02", 1_000, json!({})),
                    ),
                    (
                        "outro",
                        false,
                        purchase(Some("outro"), "2026-10-02", 9_000, json!({})),
                    ),
                    (
                        "transf",
                        false,
                        purchase(
                            Some("nu"),
                            "2026-10-02",
                            7_000,
                            json!({ "reportState": "transfer" }),
                        ),
                    ),
                    (
                        "oculta",
                        false,
                        purchase(
                            Some("nu"),
                            "2026-10-02",
                            6_000,
                            json!({ "reportState": "hidden" }),
                        ),
                    ),
                    (
                        "apagada",
                        true,
                        purchase(Some("nu"), "2026-10-02", 5_000, json!({})),
                    ),
                    ("sem", false, purchase(None, "2026-10-02", 4_000, json!({}))),
                ],
                "nu",
                "2026-10-04",
            );
            assert_eq!(ids(&list[0]), ["a"]);
            assert_eq!(list[0].total_minor, 1_000);
        }

        #[test]
        fn estorno_no_cartao_abate_a_fatura() {
            let list = invoices(
                vec![nu()],
                vec![
                    (
                        "a",
                        false,
                        purchase(Some("nu"), "2026-10-02", 10_000, json!({})),
                    ),
                    (
                        "estorno",
                        false,
                        purchase(Some("nu"), "2026-10-03", 2_500, json!({ "kind": "income" })),
                    ),
                ],
                "nu",
                "2026-10-04",
            );
            assert_eq!(list[0].total_minor, 7_500);
        }

        #[test]
        fn virada_de_ano_compra_de_dezembro_depois_do_fechamento_entra_na_fatura_de_janeiro() {
            let list = invoices(
                vec![nu()],
                vec![
                    (
                        "a",
                        false,
                        purchase(Some("nu"), "2026-12-28", 3_000, json!({})),
                    ),
                    (
                        "b",
                        false,
                        purchase(Some("nu"), "2027-01-03", 1_000, json!({})),
                    ),
                ],
                "nu",
                "2027-01-04",
            );
            assert_eq!(list.len(), 1);
            assert_eq!(
                (list[0].month.as_str(), list[0].total_minor),
                ("2027-01", 4_000)
            );
            assert_eq!(list[0].due_on, "2027-01-12");
        }

        #[test]
        fn lista_os_lancamentos_do_mais_recente_para_o_mais_antigo() {
            let list = invoices(
                vec![nu()],
                vec![
                    (
                        "a",
                        false,
                        purchase(Some("nu"), "2026-10-01", 1_000, json!({})),
                    ),
                    (
                        "b",
                        false,
                        purchase(Some("nu"), "2026-10-03", 1_000, json!({})),
                    ),
                ],
                "nu",
                "2026-10-04",
            );
            assert_eq!(ids(&list[0]), ["b", "a"]);
        }

        #[test]
        fn cartao_por_completar_nao_tem_fatura() {
            let list = invoices(
                vec![("velho", legacy_card("velho"))],
                vec![(
                    "a",
                    false,
                    purchase(Some("velho"), "2026-10-02", 1_000, json!({})),
                )],
                "velho",
                "2026-10-04",
            );
            assert!(list.is_empty());
        }

        #[test]
        fn dia_invalido_vindo_de_outra_versao_degrada_para_cartao_por_completar() {
            let strange = card("estranho", json!({ "closingDay": 45 }));
            let list = invoices(
                vec![("estranho", strange)],
                vec![],
                "estranho",
                "2026-10-04",
            );
            assert!(list.is_empty());
        }

        /// Fatura do `PMP` da fixture Grafite (spec 3.2): fecha 28, vence 8 do mes seguinte.
        #[test]
        fn fatura_de_novembro_do_mercado_pago_vence_em_8_de_dezembro() {
            let pmp = card(
                "PMP",
                json!({ "bank": "Mercado Pago", "closingDay": 28, "dueDay": 8 }),
            );
            let list = invoices(
                vec![("PMP", pmp)],
                vec![
                    (
                        "1103-1-COMPRAS",
                        false,
                        purchase(Some("PMP"), "2026-11-03", 29_990, json!({})),
                    ),
                    (
                        "1114-1-COMPRAS",
                        false,
                        purchase(Some("PMP"), "2026-11-14", 21_525, json!({})),
                    ),
                ],
                "PMP",
                "2026-11-19",
            );
            assert_eq!(summary(&list), [("2026-11", InvoiceStatus::Open, 51_515)]);
            assert_eq!(
                (list[0].closes_on.as_str(), list[0].due_on.as_str()),
                ("2026-11-28", "2026-12-08")
            );
        }
    }
}

#[cfg(test)]
mod status_tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::dashboard::aggregate::{in_month, totals};
    use crate::dashboard::contract::Book;
    use crate::dashboard::dataset::{INVOICE_PAYMENTS, PAYMENT_METHODS, TRANSACTIONS};
    use crate::dashboard::dataset_of;

    type Row = (&'static str, &'static str, bool, Value);

    fn card(id: &'static str, closing: u8, due: u8) -> Row {
        (
            PAYMENT_METHODS,
            id,
            false,
            json!({ "name": "Nubank", "icon": "credit-card", "kind": "credit", "bank": "Nubank",
                    "closingDay": closing, "dueDay": due }),
        )
    }

    fn purchase(id: &'static str, method: &str, on: &str, amount: i64, kind: &str) -> Row {
        (
            TRANSACTIONS,
            id,
            false,
            json!({ "kind": kind, "description": "Compra", "amountMinor": amount,
                    "occurredOn": on, "paymentMethodId": method }),
        )
    }

    fn buy(id: &'static str, method: &str, on: &str) -> Row {
        purchase(id, method, on, 1_000, "expense")
    }

    fn payment(id: &'static str, card: &str, month: &str, deleted: bool, extra: Value) -> Row {
        let mut v = json!({ "paymentMethodId": card, "invoiceMonth": month,
                            "paidOn": "2026-10-10", "amountMinor": 1000 });
        for (k, val) in extra.as_object().into_iter().flatten() {
            v[k] = val.clone();
        }
        (INVOICE_PAYMENTS, id, deleted, v)
    }

    fn nu() -> Row {
        card("nu", 5, 12)
    }

    fn invoices_of(ds: &Dataset, today: &str) -> Vec<Invoice> {
        card_invoices(ds, &ds.payment_methods["nu"], today)
    }

    fn invoice(ds: &Dataset, today: &str, month: &str) -> Invoice {
        invoices_of(ds, today)
            .into_iter()
            .find(|i| i.month == month)
            .expect("fatura do mes")
    }

    const U_A: &str = "1754568000000-0000-01J9F3K2M7QX8YB4TVWZ0DCEHZ";
    const U_B: &str = "1754568000009-0000-01J9F3K2M7QX8YB4TVWZ0DCEHZ";

    #[test]
    fn status_aberta_fechada_vencida_e_paga() {
        let ds = dataset_of(vec![
            nu(),
            purchase("a", "nu", "2026-09-02", 1_000, "expense"),
            purchase("b", "nu", "2026-10-02", 2_000, "expense"),
            purchase("c", "nu", "2026-11-02", 3_000, "expense"),
            purchase("d", "nu", "2026-11-20", 4_000, "expense"),
            payment("p", "nu", "2026-10", false, json!({})),
        ]);
        let got: Vec<(String, InvoiceStatus)> = invoices_of(&ds, "2026-11-20")
            .into_iter()
            .map(|i| (i.month, i.status))
            .collect();
        let m = |s: &str| s.to_string();
        assert_eq!(
            got,
            [
                (m("2026-12"), InvoiceStatus::Open),
                (m("2026-11"), InvoiceStatus::Overdue),
                (m("2026-10"), InvoiceStatus::Paid),
                (m("2026-09"), InvoiceStatus::Overdue),
            ]
        );
    }

    #[test]
    fn no_dia_do_vencimento_ainda_nao_venceu() {
        let ds = dataset_of(vec![nu(), buy("a", "nu", "2026-10-02")]);
        let s = |today| invoice(&ds, today, "2026-10").status;
        assert_eq!(s("2026-10-06"), InvoiceStatus::Closed);
        assert_eq!(s("2026-10-12"), InvoiceStatus::Closed);
        assert_eq!(s("2026-10-13"), InvoiceStatus::Overdue);
    }

    #[test]
    fn fatura_so_de_estorno_nao_vence() {
        let ds = dataset_of(vec![nu(), purchase("a", "nu", "2026-10-02", 500, "income")]);
        let inv = invoice(&ds, "2026-10-20", "2026-10");
        assert_eq!((inv.total_minor, inv.status), (-500, InvoiceStatus::Closed));
    }

    #[test]
    fn pagamento_vence_qualquer_status_inclusive_aberta() {
        let ds = dataset_of(vec![
            nu(),
            buy("a", "nu", "2026-10-02"),
            payment("p", "nu", "2026-10", false, json!({})),
        ]);
        let list = invoices_of(&ds, "2026-10-04");
        assert_eq!(
            (list[0].month.as_str(), list[0].status),
            ("2026-10", InvoiceStatus::Paid)
        );
    }

    #[test]
    fn pagamento_apagado_volta_a_fechada_ou_vencida() {
        let ds = dataset_of(vec![
            nu(),
            buy("a", "nu", "2026-10-02"),
            payment("p", "nu", "2026-10", true, json!({})),
        ]);
        assert_eq!(
            invoice(&ds, "2026-10-08", "2026-10").status,
            InvoiceStatus::Closed
        );
        assert_eq!(
            invoice(&ds, "2026-10-20", "2026-10").status,
            InvoiceStatus::Overdue
        );
    }

    #[test]
    fn pagamento_de_outro_cartao_nao_conta() {
        let ds = dataset_of(vec![
            nu(),
            card("outro", 5, 12),
            buy("a", "nu", "2026-10-02"),
            payment("p", "outro", "2026-10", false, json!({})),
        ]);
        assert_eq!(
            invoice(&ds, "2026-10-20", "2026-10").status,
            InvoiceStatus::Overdue
        );
    }

    #[test]
    fn duplicata_viva_vale_mesmo_com_apagada_mais_nova() {
        let ds = dataset_of(vec![
            nu(),
            buy("x", "nu", "2026-10-02"),
            payment("A", "nu", "2026-10", false, json!({ "updatedAt": U_A })),
            payment("B", "nu", "2026-10", true, json!({ "updatedAt": U_B })),
        ]);
        let inv = invoice(&ds, "2026-10-20", "2026-10");
        assert_eq!(inv.status, InvoiceStatus::Paid);
        assert_eq!(inv.payment.as_ref().map(|p| p.id.as_str()), Some("A"));
    }

    #[test]
    fn duas_vivas_da_mesma_chave_pela_regra_r() {
        let amount = |rows: Vec<Row>| {
            let mut all = vec![nu(), buy("x", "nu", "2026-10-02")];
            all.extend(rows);
            let ds = dataset_of(all);
            invoice(&ds, "2026-10-20", "2026-10")
                .payment
                .map(|p| p.amount_minor)
        };
        let p = |id, a, u: Option<&str>| {
            let mut extra = json!({ "amountMinor": a });
            if let Some(u) = u {
                extra["updatedAt"] = json!(u);
            }
            payment(id, "nu", "2026-10", false, extra)
        };
        assert_eq!(
            amount(vec![p("A", 900, Some(U_A)), p("B", 1_200, Some(U_B))]),
            Some(1_200)
        );
        assert_eq!(
            amount(vec![p("B", 1_200, Some(U_B)), p("A", 900, Some(U_A))]),
            Some(1_200)
        );
        // Mesmo updatedAt: vence o id maior.
        assert_eq!(
            amount(vec![p("A", 900, Some(U_A)), p("B", 1_200, Some(U_A))]),
            Some(1_200)
        );
        // Sem updatedAt perde para qualquer um com.
        assert_eq!(
            amount(vec![p("Z", 777, None), p("A", 900, Some(U_A))]),
            Some(900)
        );
    }

    #[test]
    fn devolve_o_pagamento_vivo() {
        let base = || {
            vec![
                nu(),
                buy("a", "nu", "2026-10-02"),
                buy("b", "nu", "2026-11-02"),
            ]
        };
        let mut rows = base();
        rows.push(payment(
            "p",
            "nu",
            "2026-10",
            false,
            json!({ "amountMinor": 900 }),
        ));
        let with = dataset_of(rows);
        let without = dataset_of(base());
        let a = invoices_of(&with, "2026-11-20");
        let paid = invoice(&with, "2026-11-20", "2026-10");
        let p = paid.payment.as_ref().expect("pagamento");
        assert_eq!((p.paid_on.as_str(), p.amount_minor), ("2026-10-10", 900));
        assert_eq!(a[0].payment, None);
        assert_eq!(
            paid.total_minor,
            invoice(&without, "2026-11-20", "2026-10").total_minor
        );
    }

    #[test]
    fn pagamento_de_outra_conta_nao_conta_na_visao() {
        let ds = dataset_of(vec![
            nu(),
            buy("a", "nu", "2026-10-02"),
            payment("p", "nu", "2026-10", false, json!({ "book": "business" })),
        ]);
        assert_eq!(ds.invoice_payments["p"].book, Book::Business);
        let personal = ds.for_book(Book::Personal);
        // Compra de 2/out fecha na fatura de out (vence 12/out): sem pagamento na visao, vencida.
        assert_eq!(
            invoice(&personal, "2026-10-20", "2026-10").status,
            InvoiceStatus::Overdue
        );
    }

    /// O pagamento casa pelo mes da fatura (`invoiceMonth`), nunca pelo mes do `paidOn`: pagar a
    /// fatura de outubro em dezembro continua quitando a de outubro.
    #[test]
    fn pagamento_casa_pelo_mes_da_fatura_e_nao_pelo_paid_on() {
        let ds = dataset_of(vec![
            nu(),
            buy("a", "nu", "2026-10-02"),
            payment(
                "p",
                "nu",
                "2026-10",
                false,
                json!({ "paidOn": "2026-12-03" }),
            ),
        ]);
        let got = invoice(&ds, "2026-12-10", "2026-10");
        assert_eq!(got.status, InvoiceStatus::Paid);
        assert_eq!(
            got.payment.as_ref().expect("pagamento").paid_on,
            "2026-12-03"
        );
    }

    #[test]
    fn upcoming_sem_a_paga_e_com_a_nao_paga() {
        let ds = dataset_of(vec![
            card("nu", 5, 12),
            card("outro", 5, 12),
            buy("a", "nu", "2026-11-02"),
            buy("b", "outro", "2026-11-02"),
            payment("p", "nu", "2026-11", false, json!({})),
        ]);
        let got: Vec<String> = upcoming_invoices(&ds, "2026-11-08", 30)
            .into_iter()
            .map(|i| i.card_id)
            .collect();
        assert_eq!(got, ["outro"]);
    }

    // ---- resto da fatura com pagamento (#68), nos mesmos numeros de `invoice.test.ts` ---------

    /// Fecha 15/12, vence 23/12: compra de 1000, mais as linhas do teste.
    fn december(extra: Vec<Row>) -> Dataset {
        let mut rows = vec![
            card("nu", 15, 23),
            purchase("a", "nu", "2026-12-10", 1_000, "expense"),
        ];
        rows.extend(extra);
        dataset_of(rows)
    }

    fn paid(amount: i64) -> Row {
        payment(
            "p",
            "nu",
            "2026-12",
            false,
            json!({ "amountMinor": amount }),
        )
    }

    /// (total, rest) da fatura de dezembro na Agenda; `None` quando ela nao aparece.
    fn agenda(ds: &Dataset, today: &str) -> Option<(i64, bool)> {
        upcoming_invoices(ds, today, 30)
            .into_iter()
            .find(|i| i.month == "2026-12")
            .map(|i| (i.total_minor, i.rest))
    }

    #[test]
    fn resto_vale_ate_o_dia_do_vencimento() {
        let ds = december(vec![paid(700)]);
        let owed = |today: &str| owed_minor(&invoice(&ds, today, "2026-12"), today);
        assert_eq!(owed("2026-12-22"), 300);
        assert_eq!(owed("2026-12-23"), 300);
        assert_eq!(owed("2026-12-24"), 0);
        assert_eq!(agenda(&ds, "2026-12-22"), Some((300, true)));
        assert_eq!(agenda(&ds, "2026-12-23"), Some((300, true)));
        assert_eq!(agenda(&ds, "2026-12-24"), None);
        // Vencida com qualquer pagamento continua paga, nunca `Overdue`.
        assert_eq!(
            invoice(&ds, "2026-12-24", "2026-12").status,
            InvoiceStatus::Paid
        );
    }

    #[test]
    fn sem_pagamento_o_vencimento_nao_muda_o_que_falta() {
        let ds = december(Vec::new());
        assert_eq!(agenda(&ds, "2026-12-23"), Some((1_000, false)));
        let today = "2026-12-24";
        assert_eq!(owed_minor(&invoice(&ds, today, "2026-12"), today), 1_000);
    }

    #[test]
    fn compra_futura_so_entra_no_resto_no_dia_dela() {
        // O caso "compra depois de pagar" de `upcoming-invoices.test.ts`.
        let rows = |paid: bool| {
            let mut rows = vec![
                card("nu", 5, 25),
                purchase("a", "nu", "2026-11-10", 5_000, "expense"),
                purchase("b", "nu", "2026-11-19", 3_000, "expense"),
                purchase("c", "nu", "2026-11-28", 9_000, "expense"),
            ];
            if paid {
                rows.push(payment(
                    "p",
                    "nu",
                    "2026-12",
                    false,
                    json!({ "amountMinor": 5_000 }),
                ));
            }
            dataset_of(rows)
        };
        let list = |ds: &Dataset, today: &str| -> Vec<(String, InvoiceStatus, i64, bool)> {
            upcoming_invoices(ds, today, 40)
                .into_iter()
                .map(|i| (i.month, i.status, i.total_minor, i.rest))
                .collect()
        };
        let december = |status, total, rest| [("2026-12".to_string(), status, total, rest)];
        let ds = rows(true);
        assert_eq!(
            list(&ds, "2026-11-19"),
            december(InvoiceStatus::Open, 3_000, true)
        );
        assert_eq!(
            list(&ds, "2026-11-28"),
            december(InvoiceStatus::Open, 12_000, true)
        );
        // Fechou em 5/12: o resto passa a valor certo.
        assert_eq!(
            list(&ds, "2026-12-06"),
            december(InvoiceStatus::Closed, 12_000, true)
        );
        // Sem pagamento a compra futura ja conta, como antes.
        assert_eq!(
            list(&rows(false), "2026-11-19"),
            december(InvoiceStatus::Open, 17_000, false)
        );
    }

    #[test]
    fn estorno_abate_o_resto_e_nao_vira_credito() {
        let refund = |amount| purchase("e", "nu", "2026-12-12", amount, "income");
        let today = "2026-12-20";
        assert_eq!(
            agenda(&december(vec![paid(700), refund(100)]), today),
            Some((200, true))
        );
        let ds = december(vec![paid(700), refund(500)]);
        assert_eq!(owed_minor(&invoice(&ds, today, "2026-12"), today), 0);
        assert_eq!(agenda(&ds, today), None);
    }

    #[test]
    fn porcentagem_da_renda_e_a_do_resto() {
        let ds = december(vec![
            paid(700),
            (
                crate::dashboard::dataset::RECURRENCES,
                "S",
                false,
                json!({ "frequency": "monthly", "kind": "income", "amountMinor": 1_000,
                        "scheduleType": "dayOfMonth", "scheduleN": 5, "startOn": "2026-12-05",
                        "active": true }),
            ),
        ]);
        let got = upcoming_invoices(&ds, "2026-12-20", 30);
        assert_eq!(got[0].income_percent, Some(30));
    }

    #[test]
    fn resto_nao_muda_total_de_despesa() {
        let expense = |ds: &Dataset| totals(in_month(ds, "2026-12")).expense_minor;
        let ds = december(vec![paid(700)]);
        assert_eq!(agenda(&ds, "2026-12-20"), Some((300, true)));
        assert_eq!(expense(&ds), 1_000);
        assert_eq!(expense(&ds), expense(&december(Vec::new())));
    }

    #[test]
    fn pagar_nao_muda_total_nem_despesa() {
        let base = || {
            vec![
                nu(),
                buy("a", "nu", "2026-10-02"),
                buy("b", "nu", "2026-11-02"),
            ]
        };
        let totals_of = |ds: &Dataset| {
            (
                totals(in_month(ds, "2026-10")).expense_minor,
                totals(in_month(ds, "2026-11")).expense_minor,
                invoices_of(ds, "2026-11-20")
                    .into_iter()
                    .map(|i| i.total_minor)
                    .collect::<Vec<_>>(),
            )
        };
        let before = totals_of(&dataset_of(base()));
        let mut rows = base();
        rows.push(payment("p", "nu", "2026-10", false, json!({})));
        assert_eq!(totals_of(&dataset_of(rows)), before);
    }
}
