//! Textos do modal "Remover": o que cada area apaga, as contagens e o texto do passo de
//! confirmacao. Puros, para as duas interfaces dizerem exatamente a mesma coisa sobre o que
//! vai ser apagado.

// As contagens usam o "4.688" do resto da UI: numero grande sem separador e dificil de ler justo
// no dialogo em que a pessoa decide o que apagar.
use time::UtcOffset;

use super::app::{App, is_feminine};
use super::shell::{plural, thousands};
use crate::dashboard::people::Person;
use crate::dashboard::text::join_pt;
use crate::hub::snapshot::DeviceView;
use crate::store::erase::{Area, AreaSet, DeviceData};

/// Linhas de apoio de cada area: o que a contagem nao diz sozinha (internas, cascata, o que
/// fica).
pub fn area_notes(area: Area, d: &DeviceData) -> Vec<String> {
    let mut notes = Vec::new();
    match area {
        Area::Budgets => {}
        Area::Transactions => {
            if d.internal_transfers > 0 {
                notes.push(format!(
                    "das quais {} internas",
                    plural(d.internal_transfers, "transferência", "transferências")
                ));
            }
        }
        Area::Reserves => {
            if d.reserves_kept > 0 {
                let kept = if d.reserves_kept == 1 {
                    "1 reserva mantida: tem".to_string()
                } else {
                    format!("{} reservas mantidas: têm", thousands(d.reserves_kept))
                };
                notes.push(format!(
                    "{kept} movimentos de outros aparelhos. Só os movimentos deste aparelho \
                     caem, e isso reduz o saldo da reserva para todos"
                ));
            }
        }
        Area::Recurrences => {
            if d.adjustments_other > 0 {
                notes.push(format!(
                    "+{} de outros aparelhos",
                    plural(d.adjustments_other, "reajuste", "reajustes")
                ));
            }
            if d.generated > 0 {
                notes.push(format!(
                    "{} gerados por estas séries continuam",
                    plural(d.generated, "lançamento", "lançamentos")
                ));
            }
        }
    }
    notes
}

/// O botao do passo 2 nomeia a acao: "Remover e apagar 150 itens".
pub fn confirm_label(d: &DeviceData, selected: AreaSet, orphan: bool) -> String {
    let items = plural(d.total_items(selected), "item", "itens");
    if orphan {
        format!("Apagar {items}")
    } else {
        format!("Remover e apagar {items}")
    }
}

/// Texto do toast "Desfazer": cobre a remocao **e** o apagar.
pub fn toast_text(base: &str, d: &DeviceData, selected: AreaSet) -> String {
    if selected.is_empty() {
        return base.to_string();
    }
    let n = d.total_items(selected);
    let verb = if n == 1 {
        "item apagado"
    } else {
        "itens apagados"
    };
    format!("{base} · {} {verb}", thousands(n))
}

/// Uma linha da lista do passo "Dados" ("Lançamentos 37"). `note` e o apoio que a contagem nao
/// diz sozinha ("inclui 14 movimentos").
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub label: &'static str,
    pub count: usize,
    pub note: Option<String>,
}

/// O que cai junto com os lancamentos sem ser lancamento: pagamentos de fatura e ajustes de
/// saldo ("3 pagamentos de fatura e 1 ajuste de saldo"). Entram no total do botao; sem esta nota
/// o detalhe somaria menos que o numero.
fn transaction_extras(d: &DeviceData) -> Option<String> {
    let parts: Vec<String> = [
        (
            d.invoice_payments,
            "pagamento de fatura",
            "pagamentos de fatura",
        ),
        (d.balance_adjustments, "ajuste de saldo", "ajustes de saldo"),
    ]
    .into_iter()
    .filter(|(n, _, _)| *n > 0)
    .map(|(n, one, many)| plural(n, one, many))
    .collect();
    (!parts.is_empty()).then(|| join_pt(&parts))
}

/// Rotulo no singular so com 1 ("Reserva 1", "Reservas 5"): o rotulo fixo no plural ou no
/// singular contradizia a contagem ao lado.
fn label(n: usize, one: &'static str, many: &'static str) -> &'static str {
    if n == 1 { one } else { many }
}

/// Junta as notas de uma linha em uma frase so, ou nenhuma.
fn join_notes(notes: Vec<String>) -> Option<String> {
    (!notes.is_empty()).then(|| notes.join(". "))
}

/// As linhas do design e o total. O total e a soma de **tudo** o que a escrita apaga (metas,
/// lancamentos e seus pagamentos de fatura, reservas e seus movimentos, series e seus
/// reajustes): contar so as cinco linhas mostradas faria o numero do botao divergir do que
/// some de fato.
///
/// Quando a linha "mae" tem contagem 0 mas o que cai junto nao (reserva mantida porque tem
/// movimento de outro aparelho, serie que fica e reajustes que caem), o que cai vira linha
/// propria: "Reserva 0 / inclui 24 movimentos" se contradiz.
pub fn erase_lines(d: &DeviceData) -> (Vec<Line>, usize) {
    let mut lines = Vec::new();

    let transactions = d.transactions.saturating_sub(d.internal_transfers);
    let extras = d.invoice_payments + d.balance_adjustments;
    if transactions > 0 {
        lines.push(Line {
            label: label(transactions, "Lançamento", "Lançamentos"),
            count: transactions,
            note: transaction_extras(d).map(|e| format!("inclui {e}")),
        });
    } else if extras > 0 {
        lines.push(Line {
            label: label(extras, "Lançamento", "Lançamentos"),
            count: extras,
            note: transaction_extras(d),
        });
    }

    if d.recurrences > 0 {
        lines.push(Line {
            label: label(d.recurrences, "Recorrência", "Recorrências"),
            count: d.recurrences,
            note: (d.adjustments > 0)
                .then(|| format!("inclui {}", plural(d.adjustments, "reajuste", "reajustes"))),
        });
    } else if d.adjustments > 0 {
        lines.push(Line {
            label: label(d.adjustments, "Reajuste", "Reajustes"),
            count: d.adjustments,
            note: None,
        });
    }

    let mut reserves_note = Vec::new();
    if d.reserves > 0 && d.reserve_movements > 0 {
        reserves_note.push(format!(
            "inclui {}",
            plural(d.reserve_movements, "movimento", "movimentos")
        ));
    }
    reserves_note.extend(area_notes(Area::Reserves, d));
    if d.reserves > 0 {
        lines.push(Line {
            label: label(d.reserves, "Reserva", "Reservas"),
            count: d.reserves,
            note: join_notes(reserves_note),
        });
    } else if d.reserve_movements > 0 {
        lines.push(Line {
            label: label(
                d.reserve_movements,
                "Movimento de reserva",
                "Movimentos de reserva",
            ),
            count: d.reserve_movements,
            note: join_notes(reserves_note),
        });
    }

    if d.budgets > 0 {
        lines.push(Line {
            label: label(d.budgets, "Meta", "Metas"),
            count: d.budgets,
            note: None,
        });
    }
    if d.internal_transfers > 0 {
        lines.push(Line {
            label: label(d.internal_transfers, "Transferência", "Transferências"),
            count: d.internal_transfers,
            note: None,
        });
    }
    (lines, d.total_items(AreaSet::all()))
}

/// O resumo do passo "Revisar": lista plana com um "e" so ("37 lançamentos, 2 recorrências, 1
/// reserva, 1 meta e 3 transferências"). Sai de `DeviceData::summary`, a mesma redacao do log de
/// atividade; montar de outra fonte fazia o dialogo e o log se contradizerem.
pub fn erase_summary(d: &DeviceData) -> String {
    d.summary()
}

/// Passo "Dados", "Manter tudo": sem periodo ("agosto a outubro"), que exigiria campo novo em
/// `store/erase.rs` (spec 6.8, presuncao 10b). Artigo e pronome concordam com o genero de
/// `is_feminine` (o mesmo do toast): "Os 44 itens do Lucas ... com o nome dele".
pub fn keep_text(person: &Person, d: &DeviceData) -> String {
    let n = d.total_items(AreaSet::all());
    let name = &person.display_name;
    let (de, ele) = if is_feminine(person) {
        ("da", "dela")
    } else {
        ("do", "dele")
    };
    if n == 1 {
        format!("O 1 item {de} {name} continua no hub e nos totais, com o nome {ele}.")
    } else {
        format!(
            "Os {} {de} {name} continuam no hub e nos totais, com o nome {ele}.",
            plural(n, "item", "itens")
        )
    }
}

/// Passo "Dados", "Apagar tudo": cabecalho da lista.
pub fn erase_heading(person: &Person) -> String {
    let o = if is_feminine(person) { "a" } else { "o" };
    format!(
        "Remove do hub tudo que {o} {} registrou:",
        person.display_name
    )
}

/// Aviso do passo "Revisar".
pub fn review_warning(person: &Person) -> String {
    let ele = if is_feminine(person) { "dela" } else { "dele" };
    format!(
        "Os totais dos meses com dados {ele} vão mudar. Você pode desfazer por 10 segundos depois de confirmar."
    )
}

/// Quem o dialogo trata: a pessoa da lista (aparelho ativo) ou, para um aparelho ja removido
/// (que `people` nao lista), o proprio aparelho como se fosse a pessoa, sempre sem perfil.
pub struct Subject<'a> {
    pub person: Person,
    pub device: &'a DeviceView,
}

pub fn subject<'a>(app: &'a App, device_id: &str) -> Option<Subject<'a>> {
    let device = app.device(device_id)?;
    let person = app
        .people
        .iter()
        .find(|p| p.device_id == device_id)
        .cloned()
        .unwrap_or_else(|| Person {
            device_id: device.device_id.clone(),
            display_name: device.name.clone(),
            color: None,
            color_name: None,
            avatar_uri: None,
            device_name: device.name.clone(),
            paired_at: device.paired_at.clone(),
            last_seen_at: device.last_seen_at.clone(),
            user_known: false,
        });
    Some(Subject { person, device })
}

/// "do" / "da": o artigo que concorda com o nome, o mesmo criterio do toast.
fn de(person: &Person) -> &'static str {
    if is_feminine(person) { "da" } else { "do" }
}

/// Titulo de cada passo.
pub fn step_title(step: super::app::RemoveStep, person: &Person) -> String {
    use super::app::RemoveStep;
    match step {
        RemoveStep::Confirm => format!("Remover {} do hub?", person.display_name),
        RemoveStep::Data => format!(
            "O que fazer com os dados {} {}?",
            de(person),
            person.display_name
        ),
        RemoveStep::Review => "Revise antes de confirmar".to_string(),
    }
}

/// Paragrafo do passo "Confirmar".
pub fn confirm_intro(person: &Person) -> String {
    let ele = if is_feminine(person) { "dela" } else { "dele" };
    format!(
        "O celular {} {} deixa de sincronizar com este hub na hora. Para voltar, ele precisa \
         parear de novo pela tela Conexão. No próximo passo você escolhe o que acontece com os \
         dados {ele}.",
        de(person),
        person.display_name
    )
}

/// "14 ago 2026": so a data de quando o aparelho foi pareado, no fuso local.
pub fn paired_date(rfc3339: &str, offset: UtcOffset) -> Option<String> {
    let t = super::time::parse(rfc3339)?.to_offset(offset);
    let month = crate::dashboard::periods::month_short(&format!(
        "{:04}-{:02}",
        t.year(),
        u8::from(t.month())
    ));
    Some(format!("{} {month} {}", t.day(), t.year()))
}

/// Linha do passo "Confirmar" antes do "sync ...": "Galaxy A54 · pareado em 14 ago 2026".
pub fn paired_line(person: &Person, offset: UtcOffset) -> String {
    match paired_date(&person.paired_at, offset) {
        Some(date) => format!("{} · pareado em {date}", person.device_name),
        None => person.device_name.clone(),
    }
}

/// O toast "Lucas foi removido do hub · 44 itens apagados" vira titulo e detalhe.
pub fn split_toast(text: &str) -> (&str, Option<&str>) {
    match text.split_once(" · ") {
        Some((title, detail)) => (title, Some(detail)),
        None => (text, None),
    }
}

/// Aviso de aparelhos removidos que ainda tem dados.
pub fn orphan_message(n: usize) -> String {
    if n == 1 {
        "1 aparelho removido ainda tem dados no hub".to_string()
    } else {
        format!("{n} aparelhos removidos ainda têm dados no hub")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data() -> DeviceData {
        DeviceData {
            budgets: 3,
            transactions: 128,
            internal_transfers: 4,
            invoice_payments: 0,
            balance_adjustments: 0,
            reserves: 2,
            reserve_movements: 14,
            reserves_kept: 1,
            recurrences: 1,
            adjustments: 2,
            adjustments_other: 1,
            generated: 5,
        }
    }

    fn pessoa(name: &str, known: bool) -> Person {
        Person {
            device_id: "d".into(),
            display_name: name.into(),
            color: None,
            color_name: None,
            avatar_uri: None,
            device_name: "Galaxy A54".into(),
            paired_at: "2026-08-14T12:00:00Z".into(),
            last_seen_at: None,
            user_known: known,
        }
    }

    #[test]
    fn ajustes_de_saldo_entram_na_nota_e_no_total_de_lancamentos() {
        let d = DeviceData {
            transactions: 2,
            invoice_payments: 3,
            balance_adjustments: 1,
            ..DeviceData::default()
        };
        let (lines, total) = erase_lines(&d);
        assert_eq!(
            lines[0].note.as_deref(),
            Some("inclui 3 pagamentos de fatura e 1 ajuste de saldo")
        );
        assert_eq!(total, 6);
        assert_eq!(
            erase_summary(&d),
            "2 lançamentos, 3 pagamentos de fatura e 1 ajuste de saldo"
        );
        let so = DeviceData {
            balance_adjustments: 2,
            ..DeviceData::default()
        };
        assert_eq!(erase_lines(&so).0.len(), 1);
        assert_eq!(erase_summary(&so), "2 ajustes de saldo");
    }

    #[test]
    fn pagamentos_de_fatura_aparecem_em_lancamentos() {
        let d = DeviceData {
            transactions: 2,
            invoice_payments: 1,
            ..DeviceData::default()
        };
        let (lines, total) = erase_lines(&d);
        assert_eq!(lines[0].label, "Lançamentos");
        assert_eq!(lines[0].count, 2);
        assert_eq!(
            lines[0].note.as_deref(),
            Some("inclui 1 pagamento de fatura")
        );
        assert_eq!(total, 3);
        assert_eq!(erase_summary(&d), "2 lançamentos e 1 pagamento de fatura");
        let so = DeviceData {
            invoice_payments: 1,
            ..DeviceData::default()
        };
        assert_eq!(erase_lines(&so).0.len(), 1);
        assert_eq!(erase_summary(&so), "1 pagamento de fatura");
    }

    #[test]
    fn resumo_da_revisao_usa_as_linhas_do_passo_dados() {
        let d = DeviceData {
            budgets: 1,
            transactions: 40,
            internal_transfers: 3,
            reserves: 1,
            reserve_movements: 0,
            recurrences: 2,
            ..DeviceData::default()
        };
        assert_eq!(
            erase_summary(&d),
            "37 lançamentos, 2 recorrências, 1 reserva, 1 meta e 3 transferências"
        );
        let so = DeviceData {
            budgets: 1,
            ..DeviceData::default()
        };
        assert_eq!(erase_summary(&so), "1 meta");
    }

    #[test]
    fn resumo_e_lista_plana_com_um_e_so_antes_do_ultimo() {
        let d = DeviceData {
            transactions: 51,
            internal_transfers: 1,
            invoice_payments: 3,
            balance_adjustments: 1,
            recurrences: 5,
            adjustments: 1,
            reserves: 5,
            reserve_movements: 24,
            budgets: 4,
            ..DeviceData::default()
        };
        let s = erase_summary(&d);
        assert_eq!(
            s,
            "50 lançamentos, 3 pagamentos de fatura, 1 ajuste de saldo, 5 recorrências, 1 reajuste, 5 reservas, 24 movimentos, 4 metas e 1 transferência"
        );
        assert_eq!(s.matches(" e ").count(), 1, "um \"e\" so: {s}");
    }

    #[test]
    fn resumo_com_duas_linhas_junta_com_e_e_com_tres_usa_virgula() {
        let duas = DeviceData {
            recurrences: 1,
            adjustments: 2,
            ..DeviceData::default()
        };
        assert_eq!(erase_summary(&duas), "1 recorrência e 2 reajustes");
        let tres = DeviceData {
            budgets: 1,
            reserves: 1,
            recurrences: 1,
            ..DeviceData::default()
        };
        assert_eq!(erase_summary(&tres), "1 recorrência, 1 reserva e 1 meta");
    }

    #[test]
    fn reserva_mantida_com_movimentos_apagados_nao_vira_reserva_zero() {
        let d = DeviceData {
            reserves: 0,
            reserves_kept: 1,
            reserve_movements: 24,
            ..DeviceData::default()
        };
        let (lines, total) = erase_lines(&d);
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert_eq!(lines[0].label, "Movimentos de reserva");
        assert_eq!(lines[0].count, 24);
        assert!(
            lines[0]
                .note
                .as_deref()
                .unwrap()
                .contains("1 reserva mantida")
        );
        assert!(lines.iter().all(|l| l.count > 0), "{lines:?}");
        assert_eq!(total, 24);
        assert_eq!(erase_summary(&d), "24 movimentos");
        // Mantida e sem movimento proprio: nada cai na reserva, entao nao ha linha.
        let nada = DeviceData {
            reserves_kept: 1,
            ..DeviceData::default()
        };
        assert_eq!(erase_lines(&nada), (vec![], 0));
        assert_eq!(erase_summary(&nada), "");
    }

    #[test]
    fn notas_do_passo_dados_nao_comecam_com_e() {
        let (lines, _) = erase_lines(&data());
        for l in lines {
            if let Some(note) = l.note {
                assert!(!note.starts_with("e "), "{}: {note}", l.label);
            }
        }
    }

    #[test]
    fn resumo_fecha_com_o_total_com_movimentos_e_reajustes() {
        let d = DeviceData {
            transactions: 4_688,
            internal_transfers: 3,
            reserves: 0,
            reserve_movements: 5,
            reserves_kept: 1,
            recurrences: 2,
            adjustments: 1,
            ..DeviceData::default()
        };
        let s = erase_summary(&d);
        assert_eq!(
            s,
            "4.685 lançamentos, 2 recorrências, 1 reajuste, 5 movimentos e 3 transferências"
        );
        assert_eq!(4_685 + 2 + 1 + 5 + 3, d.total_items(AreaSet::all()));
        let com_reserva = DeviceData {
            reserves: 1,
            reserve_movements: 2,
            ..DeviceData::default()
        };
        assert_eq!(erase_summary(&com_reserva), "1 reserva e 2 movimentos");
    }

    #[test]
    fn titulos_e_textos_do_dialogo_concordam_com_o_genero() {
        use crate::ui_model::app::RemoveStep;
        let lucas = pessoa("Lucas", true);
        let ana = pessoa("Ana", true);
        assert_eq!(
            step_title(RemoveStep::Confirm, &lucas),
            "Remover Lucas do hub?"
        );
        assert_eq!(
            step_title(RemoveStep::Data, &lucas),
            "O que fazer com os dados do Lucas?"
        );
        assert_eq!(
            step_title(RemoveStep::Data, &ana),
            "O que fazer com os dados da Ana?"
        );
        assert_eq!(
            step_title(RemoveStep::Review, &ana),
            "Revise antes de confirmar"
        );
        assert!(confirm_intro(&lucas).starts_with("O celular do Lucas deixa de sincronizar"));
        assert!(confirm_intro(&ana).ends_with("os dados dela."));
    }

    #[test]
    fn data_do_pareamento_no_fuso_local() {
        assert_eq!(
            paired_line(&pessoa("Lucas", true), UtcOffset::UTC),
            "Galaxy A54 · pareado em 14 ago 2026"
        );
        let mut p = pessoa("Lucas", true);
        p.paired_at = "lixo".into();
        assert_eq!(paired_line(&p, UtcOffset::UTC), "Galaxy A54");
    }

    #[test]
    fn toast_se_divide_em_titulo_e_detalhe() {
        assert_eq!(
            split_toast("Lucas foi removido do hub · 44 itens apagados"),
            ("Lucas foi removido do hub", Some("44 itens apagados"))
        );
        assert_eq!(
            split_toast("Lucas foi removido do hub"),
            ("Lucas foi removido do hub", None)
        );
    }

    #[test]
    fn aviso_de_orfaos_no_singular_e_no_plural() {
        assert_eq!(
            orphan_message(1),
            "1 aparelho removido ainda tem dados no hub"
        );
        assert_eq!(
            orphan_message(3),
            "3 aparelhos removidos ainda têm dados no hub"
        );
    }

    #[test]
    fn contagem_e_notas_por_area() {
        let d = data();
        assert_eq!(
            area_notes(Area::Transactions, &d),
            vec!["das quais 4 transferências internas"]
        );
        let reserves = area_notes(Area::Reserves, &d);
        assert!(reserves[0].starts_with("1 reserva mantida: tem movimentos de outros aparelhos"));
        assert!(reserves[0].contains("reduz o saldo da reserva para todos"));
        assert_eq!(
            area_notes(Area::Recurrences, &d),
            vec![
                "+1 reajuste de outros aparelhos",
                "5 lançamentos gerados por estas séries continuam"
            ]
        );
        assert!(area_notes(Area::Budgets, &d).is_empty());
    }

    #[test]
    fn contagens_grandes_tem_separador_de_milhar() {
        let d = DeviceData {
            transactions: 4688,
            reserves_kept: 1200,
            ..data()
        };
        assert!(area_notes(Area::Reserves, &d)[0].starts_with("1.200 reservas mantidas"));
        let mut only = AreaSet::default();
        only.insert(Area::Transactions);
        assert!(confirm_label(&d, only, true).contains("4.688 itens"));
        assert!(toast_text("Dados de Pixel", &d, only).ends_with("4.688 itens apagados"));
    }

    #[test]
    fn botao_nomeia_a_acao() {
        let d = data();
        assert_eq!(
            confirm_label(&d, AreaSet::all(), false),
            "Remover e apagar 150 itens"
        );
        assert_eq!(confirm_label(&d, AreaSet::all(), true), "Apagar 150 itens");
        let one: AreaSet = [Area::Budgets].into_iter().collect();
        let d1 = DeviceData {
            budgets: 1,
            ..DeviceData::default()
        };
        assert_eq!(confirm_label(&d1, one, false), "Remover e apagar 1 item");
    }

    #[test]
    fn toast_so_fala_de_apagar_se_algo_foi_marcado() {
        let d = data();
        assert_eq!(
            toast_text("Ana foi removida do hub", &d, AreaSet::default()),
            "Ana foi removida do hub"
        );
        assert_eq!(
            toast_text("Ana foi removida do hub", &d, AreaSet::all()),
            "Ana foi removida do hub · 150 itens apagados"
        );
    }

    fn put_row(
        store: &crate::store::Store,
        origin: &str,
        table: &str,
        id: &str,
        extra: serde_json::Value,
    ) {
        let mut row = serde_json::json!({
            "id": id,
            "createdAt": "2026-10-01T18:00:00.000Z",
            "updatedAt": format!("{:013}-0000-{origin}", 1_000),
            "deletedAt": null,
            "dirty": 1,
        });
        if let (Some(row), Some(extra)) = (row.as_object_mut(), extra.as_object()) {
            row.extend(extra.clone());
        }
        let out = store
            .apply_batch(
                origin,
                &[crate::protocol::messages::PushEntry {
                    table: table.to_string(),
                    row,
                }],
            )
            .unwrap();
        assert_eq!(out.accepted.len(), 1, "{:?}", out.rejected);
    }

    #[test]
    fn linhas_do_design_e_total_somam_o_que_a_contagem_diz() {
        let (lines, total) = erase_lines(&data());
        let shown: Vec<(&str, usize)> = lines.iter().map(|l| (l.label, l.count)).collect();
        assert_eq!(
            shown,
            vec![
                ("Lançamentos", 124),
                ("Recorrência", 1),
                ("Reservas", 2),
                ("Metas", 3),
                ("Transferências", 4)
            ]
        );
        assert_eq!(lines[1].note.as_deref(), Some("inclui 2 reajustes"));
        let reserve = lines[2].note.as_deref().unwrap();
        assert!(
            reserve.starts_with("inclui 14 movimentos. 1 reserva mantida: tem"),
            "{reserve}"
        );
        // 124 + 4 + 1 + 2 + 3 + 14 movimentos + 2 reajustes.
        assert_eq!(total, 150);
        assert_eq!(total, data().total_items(AreaSet::all()));
    }

    #[test]
    fn linha_sem_nada_some_e_singular_vale() {
        let d = DeviceData {
            budgets: 1,
            ..DeviceData::default()
        };
        let (lines, total) = erase_lines(&d);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].label, "Meta");
        assert_eq!(total, 1);
        assert_eq!(erase_lines(&DeviceData::default()), (vec![], 0));
    }

    #[test]
    fn total_bate_com_as_linhas_que_a_escrita_apaga() {
        const A: &str = "01HZZZZZZZZZZZZZZZZZZZZZZA";
        const B: &str = "01HZZZZZZZZZZZZZZZZZZZZZZB";
        let id = |prefix: &str, n: u32| format!("{:Z<21}{prefix}{n:03}", "01H");
        let store = crate::store::Store::open_in_memory().unwrap();
        store
            .upsert_device(
                A,
                "Pixel da Ana",
                &"a".repeat(64),
                None,
                "2026-10-01T18:00:00Z",
            )
            .unwrap();
        store
            .upsert_device(
                B,
                "iPhone da Bia",
                &"b".repeat(64),
                None,
                "2026-10-01T18:00:00Z",
            )
            .unwrap();
        use serde_json::json;
        put_row(
            &store,
            A,
            "budgets",
            &id("BG", 1),
            json!({ "categoryId": id("CA", 1) }),
        );
        put_row(
            &store,
            A,
            "transactions",
            &id("TX", 1),
            json!({ "reportState": null }),
        );
        put_row(
            &store,
            A,
            "transactions",
            &id("TX", 2),
            json!({ "reportState": "transfer" }),
        );
        put_row(
            &store,
            A,
            "reserves",
            &id("RE", 1),
            json!({ "name": "Emergencia" }),
        );
        put_row(
            &store,
            A,
            "reserveMovements",
            &id("MV", 1),
            json!({ "reserveId": id("RE", 1) }),
        );
        put_row(
            &store,
            A,
            "reserveMovements",
            &id("MV", 2),
            json!({ "reserveId": id("RE", 1) }),
        );
        put_row(
            &store,
            A,
            "invoicePayments",
            &id("PG", 1),
            json!({ "paymentMethodId": id("PM", 1) }),
        );
        put_row(&store, A, "balanceAdjustments", &id("BA", 1), json!({}));
        put_row(&store, A, "recurrences", &id("RC", 1), json!({}));
        put_row(
            &store,
            A,
            "recurrenceAdjustments",
            &id("AD", 1),
            json!({ "recurrenceId": id("RC", 1) }),
        );
        // Reajuste de outro aparelho numa serie que cai: cai junto (cascata).
        put_row(
            &store,
            B,
            "recurrenceAdjustments",
            &id("AD", 2),
            json!({ "recurrenceId": id("RC", 1) }),
        );
        let d = store.devices_data().unwrap().remove(A).unwrap();
        let (_, total) = erase_lines(&d);
        let before: i64 = store
            .lock()
            .query_row(
                "SELECT COUNT(*) FROM rows WHERE deleted_at IS NOT NULL",
                [],
                |r| r.get(0),
            )
            .unwrap();
        store.erase_device_rows(A, AreaSet::all()).unwrap();
        let after: i64 = store
            .lock()
            .query_row(
                "SELECT COUNT(*) FROM rows WHERE deleted_at IS NOT NULL",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(usize::try_from(after - before).unwrap(), total);
        assert_eq!(total, 11);
    }

    fn person(name: &str, known: bool) -> Person {
        Person {
            device_id: "D".into(),
            display_name: name.into(),
            color: None,
            color_name: None,
            avatar_uri: None,
            device_name: "Pixel".into(),
            paired_at: String::new(),
            last_seen_at: None,
            user_known: known,
        }
    }

    #[test]
    fn textos_do_passo_dados_e_revisar_concordam_com_o_genero() {
        let d = DeviceData {
            transactions: 40,
            budgets: 4,
            ..DeviceData::default()
        };
        let one = DeviceData {
            budgets: 1,
            ..DeviceData::default()
        };
        let lucas = person("Lucas", true);
        let ana = person("Ana", true);
        let pixel = person("Pixel da Ana", false);
        assert_eq!(
            keep_text(&lucas, &d),
            "Os 44 itens do Lucas continuam no hub e nos totais, com o nome dele."
        );
        assert_eq!(
            keep_text(&ana, &d),
            "Os 44 itens da Ana continuam no hub e nos totais, com o nome dela."
        );
        assert_eq!(
            keep_text(&ana, &one),
            "O 1 item da Ana continua no hub e nos totais, com o nome dela."
        );
        assert_eq!(
            keep_text(&pixel, &one),
            "O 1 item do Pixel da Ana continua no hub e nos totais, com o nome dele."
        );
        assert_eq!(
            erase_heading(&lucas),
            "Remove do hub tudo que o Lucas registrou:"
        );
        assert_eq!(
            erase_heading(&ana),
            "Remove do hub tudo que a Ana registrou:"
        );
        assert_eq!(
            erase_heading(&pixel),
            "Remove do hub tudo que o Pixel da Ana registrou:"
        );
        assert_eq!(
            review_warning(&lucas),
            "Os totais dos meses com dados dele vão mudar. Você pode desfazer por 10 segundos depois de confirmar."
        );
        assert!(review_warning(&ana).starts_with("Os totais dos meses com dados dela vão"));
        assert!(review_warning(&pixel).contains("dados dele"));
    }
}
