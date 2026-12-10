//! Modelos de tela: tudo o que Lancamentos e Reservas mostram (o Dashboard e o `grafite`), derivado do `Dataset` por
//! funcoes puras. A UI chama `build_*` so quando dados, mes, filtros, "hoje" ou "Ocultar
//! valores" mudam e guarda o resultado; desenhar um quadro nunca percorre o dataset.
//!
//! Todo valor em R$ sai daqui ja como texto, pelo `Money` com `hidden` (spec Grafite 7.4), como o
//! `grafite` faz: a tela nunca formata dinheiro, entao "Ocultar valores" vale em toda tela de
//! dados sem uma regra por view. Porcentagens, contagens, datas e nomes continuam visiveis.

use std::collections::BTreeSet;

use super::aggregate::NO_CATEGORY_COLOR;
use super::contract::ReserveKind;
use super::dataset::Dataset;
use super::desk::DeskDelta;
use super::grafite::Tone;
use super::list::{
    CategoryOption, DayGroup, Filters, ListRow, ListView, NONE_KEY, category_options,
    has_unauthored, list_month, month_totals,
};
use super::money::{BigMoney, Money};
use super::periods::{
    day_label, last_months, month_label_capitalized, month_long, month_of, month_short,
    month_short_year, shift_month,
};
use super::reserves::{
    EmergencyEta, EmergencyView, MovementRow, PotRow, ReserveSeries, ReserveShare, ReserveTotals,
    div_round, emergency_goal, emergency_view, month_movements_alive, movements, ordered, pot_row,
    reserve_axis_top, series, shares, total_until, totals, withdrawals_note,
};
use super::text::{PER_MONTH, glue_currency};

/// Um chip de autor: perfil vivo.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuthorOption {
    pub id: String,
    pub name: String,
    /// Token de cor do perfil.
    pub color: String,
    /// Data URI da foto; a UI decodifica uma vez por perfil.
    pub avatar_uri: Option<String>,
}

/// Passo da paginacao da tabela de Lancamentos: o primeiro quadro e cada "Carregar mais".
pub const PAGE_STEP: usize = 50;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TransactionsView {
    pub month: String,
    pub month_label: String,
    pub list: ListView,
    /// Opcoes do menu de categoria.
    pub categories: Vec<CategoryOption>,
    /// Rotulo e cor do botao de categoria quando ha filtro. Resolvido no dataset, nao nas
    /// opcoes do mes: o filtro sobrevive a troca de mes e a categoria escolhida pode nao ter
    /// lancamento no mes novo.
    pub selected_category: Option<CategoryOption>,
    /// Perfis vivos em ordem alfabetica.
    pub authors: Vec<AuthorOption>,
    /// Mostrar o chip "Sem autor": o mes tem lancamento sem autor visivel, ou o chip esta
    /// marcado (sumir com ele marcado deixaria um filtro invisivel).
    pub unauthored_chip: bool,
    pub is_empty_hub: bool,
    /// Aparelhos ativos que ja enviaram dados. Vem do snapshot, nao do dataset: a UI preenche
    /// (aqui fica 0).
    pub synced_devices: usize,
    /// Quantas linhas a tabela mostra (as mais recentes). `list` guarda o mes inteiro: a
    /// paginacao e so de desenho; quem precisa do mes inteiro le `list.groups`.
    pub visible_rows: usize,
    /// Saldo do mes menos o do mes anterior (mesmos filtros): "+R$ 611,75" / "vs. out" / tom.
    /// `None` quando nao ha lancamento antes do mes: e a mesma regra do "Como estou" do
    /// Dashboard (`how_am_i`), para as duas telas concordarem no mesmo mes. Com filtros a
    /// comparacao e entre saldos filtrados, mas a existencia de "mes anterior" olha o hub todo:
    /// um filtro que esvazia o mes anterior compara contra R$ 0,00, nao some com a variacao.
    pub delta: Option<DeskDelta>,
    /// "3 entradas" / "1 entrada" (plural resolvido aqui: a tela nao escreve texto).
    pub income_count_label: String,
    /// "59 saidas" / "1 saida".
    pub expense_count_label: String,
    /// "62 lançamentos" / "1 lançamento": titulo do card da lista.
    pub count_label: String,
    /// "em novembro".
    pub in_month_label: String,
    /// Complemento do titulo do card da lista: "em novembro", ou "com filtros" quando os filtros
    /// esvaziaram o mes (a tela nao escreve texto).
    pub list_suffix: String,
    /// "Nenhum lançamento de Lazer feito por Rafael em novembro.": texto do vazio dos filtros.
    pub filtered_empty_text: String,
}

impl TransactionsView {
    /// Linhas realmente mostradas: `min(visible_rows, count)`.
    pub fn shown_count(&self) -> usize {
        self.visible_rows.min(self.list.count)
    }

    pub fn has_more(&self) -> bool {
        self.shown_count() < self.list.count
    }

    /// "Mostrando 50 de 59 · do mais recente para o mais antigo".
    pub fn showing_label(&self) -> String {
        format!(
            "Mostrando {} de {} · do mais recente para o mais antigo",
            self.shown_count(),
            self.list.count
        )
    }

    /// Os grupos cortados em `visible_rows` linhas. O total do dia (`net`) continua o do dia
    /// inteiro: cortar o grupo no meio nao muda o que o dia somou.
    pub fn shown_groups(&self) -> Vec<(&DayGroup, &[ListRow])> {
        let mut left = self.visible_rows;
        let mut out = Vec::new();
        for g in &self.list.groups {
            if left == 0 {
                break;
            }
            let n = g.rows.len().min(left);
            out.push((g, &g.rows[..n]));
            left -= n;
        }
        out
    }
}

fn plural(n: usize, one: &str, many: &str) -> String {
    if n == 1 {
        format!("{n} {one}")
    } else {
        format!("{n} {many}")
    }
}

pub fn build_transactions(
    dataset: &Dataset,
    // "Hoje" decide os cabecalhos "Hoje ·"/"Ontem ·" dos dias (`DayGroup::day_label`).
    today: &str,
    month: &str,
    filters: &Filters,
    hidden: bool,
) -> TransactionsView {
    let m = Money::new(hidden);
    let mut list = list_month(dataset, month, filters, m);
    for g in &mut list.groups {
        g.day_label = day_label(&g.date, today);
    }
    let prev_month = shift_month(month, -1);
    let previous = month_totals(dataset, &prev_month, filters);
    // "2026-09" < "2026-09-01": qualquer lancamento antes do mes (mesma regra do `how_am_i`).
    let had_previous = dataset
        .alive_transactions()
        .any(|t| t.occurred_on.as_str() < month);
    let delta = had_previous.then(|| {
        let d = list
            .totals
            .balance_minor
            .saturating_sub(previous.balance_minor);
        DeskDelta {
            value: m.signed_plus(d),
            suffix: format!("vs. {}", month_short(&prev_month)),
            tone: if d < 0 { Tone::Expense } else { Tone::Income },
        }
    });
    // Chip só para quem tem lançamento vivo (em qualquer mês, para os chips não piscarem ao
    // trocar de mês), ou já está no filtro (para poder desmarcar). O perfil de um aparelho
    // desconectado com "apagar dados" fica vivo (o hub nunca apaga perfil), mas os lançamentos
    // dele viram tombstone: sem esta regra ele sobrava como um segundo "Luiz" que não filtra
    // nada (#64). Perfil apagado (`deletedAt`) já ficava de fora em `alive_users`.
    let authored: BTreeSet<&str> = dataset
        .alive_transactions()
        .filter_map(|t| t.user_id.as_deref())
        .collect();
    let authors: Vec<AuthorOption> = dataset
        .alive_users()
        .into_iter()
        .filter(|u| authored.contains(u.id.as_str()) || filters.authors.contains(&u.id))
        .map(|u| AuthorOption {
            id: u.id.clone(),
            name: u.name.clone(),
            color: u.color.clone(),
            avatar_uri: u.avatar.clone(),
        })
        .collect();
    let selected = filters
        .category
        .as_deref()
        .map(|key| selected_category(dataset, key));
    let in_month_label = format!("em {}", month_long(month));
    let filtered_empty_text =
        filtered_empty_text(selected.as_ref(), &authors, filters, &in_month_label);
    let list_suffix = if list.count == 0 && filters.is_active() {
        "com filtros".to_string()
    } else {
        in_month_label.clone()
    };
    TransactionsView {
        visible_rows: PAGE_STEP,
        list_suffix,
        filtered_empty_text,
        delta,
        income_count_label: plural(list.totals.income_count, "entrada", "entradas"),
        expense_count_label: plural(list.totals.expense_count, "saída", "saídas"),
        count_label: plural(list.count, "lançamento", "lançamentos"),
        in_month_label,
        month: month.to_string(),
        month_label: month_label_capitalized(month),
        list,
        categories: category_options(dataset, month),
        selected_category: selected,
        authors,
        unauthored_chip: has_unauthored(dataset, month) || filters.authors.contains(NONE_KEY),
        is_empty_hub: dataset.is_empty(),
        synced_devices: 0,
    }
}

/// "Nenhum lançamento de Lazer feito por Rafael em novembro." Cada pedaço só entra se o filtro
/// correspondente está ligado; sem nenhum dos dois cai no texto genérico.
fn filtered_empty_text(
    category: Option<&CategoryOption>,
    authors: &[AuthorOption],
    filters: &Filters,
    in_month: &str,
) -> String {
    let mut text = String::from("Nenhum lançamento");
    if let Some(c) = category {
        text.push_str(&format!(" de {}", c.name));
    }
    if !filters.authors.is_empty() {
        let names: Vec<&str> = filters
            .authors
            .iter()
            .map(|key| {
                if key == NONE_KEY {
                    "Sem autor"
                } else {
                    authors
                        .iter()
                        .find(|a| &a.id == key)
                        .map_or("autor removido", |a| a.name.as_str())
                }
            })
            .collect();
        text.push_str(&format!(" feito por {}", names.join(" e ")));
    }
    if category.is_none() && filters.authors.is_empty() {
        text.push_str(" com esses filtros");
    }
    text.push_str(&format!(" {in_month}."));
    text
}

/// Frase com trechos em destaque (os `<strong>` do design). `bold` guarda intervalos de bytes de
/// `text`; a tela os desenha sem reparsear o texto, entao o destaque nao depende de achar o valor
/// de novo na frase (um valor mascarado repetido apontaria para o trecho errado).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RichSentence {
    pub text: String,
    pub bold: Vec<std::ops::Range<usize>>,
}

/// "Faltam R$ 15.690,00. No ritmo atual (R$ 1.300,00/mes), a meta e atingida em dez 2027." (artboard
/// Estados, "Ainda nao coberta"). So com projecao; nos outros casos a tela usa `remaining_label`
/// e `eta_label`. `eta_label` fica como esta.
pub fn eta_sentence(e: &EmergencyView, recurring: i64, m: Money) -> Option<RichSentence> {
    let EmergencyEta::Projected { month } = &e.eta else {
        return None;
    };
    let missing = glue_currency(&m.brl(e.goal_minor.saturating_sub(e.balance_minor)));
    let when = month_short_year(month);
    let mut text = String::from("Faltam ");
    let first = text.len()..text.len() + missing.len();
    text.push_str(&missing);
    text.push_str(&format!(
        ". No ritmo atual ({}{PER_MONTH}), a meta é atingida em ",
        glue_currency(&m.brl(recurring))
    ));
    let second = text.len()..text.len() + when.len();
    text.push_str(&when);
    text.push('.');
    Some(RichSentence {
        text,
        bold: vec![first, second],
    })
}

/// Tela Reservas pelo mes escolhido: saldos acumulados ate o fim dele e janela de 12 meses
/// terminando nele (nao mais a de `today`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ReservesView {
    /// Nenhuma reserva viva: o estado vazio. Reservas vivas sem movimentacao mostram os cards
    /// normais zerados.
    pub is_empty: bool,
    pub reserve_count: usize,
    /// O mes escolhido (o ultimo da janela), nao o de "hoje".
    pub current_month: String,
    /// O mes escolhido e o de "hoje": o ultimo ponto do grafico e parcial (tracejado).
    pub partial: bool,
    /// 12, a janela, o mais antigo primeiro.
    pub months: Vec<String>,
    /// Cards "Guardado em <mes>" e "Retirado em <mes>": valor ja formatado e contagem de
    /// movimentos (mesmo conjunto da lista: reservas vivas).
    pub month_deposited: String,
    pub month_deposit_count: usize,
    pub month_withdrawn: String,
    pub month_withdrawal_count: usize,
    /// Variacao do total guardado contra o saldo no fim do PRIMEIRO mes da janela de 12 meses
    /// (`months[0]`, o mes -11: o "desde dez 2025" da spec §6.3), nao contra o mesmo mes um ano
    /// antes. E o primeiro ponto que o grafico desenha; a base no mes -12 mediria 13 meses e
    /// discordaria do aria-label. Quem montar o texto "desde <mes>" usa esse mes. "+R$ X" /
    /// "−R$ X" (zero sem sinal). `year_delta_pct` e `None` quando a base nao e positiva (nao ha % de
    /// quem partiu do zero) e a porcentagem continua visivel com "Ocultar valores".
    pub year_delta: String,
    pub year_delta_minor: i64,
    pub year_delta_pct: Option<String>,
    pub totals: ReserveTotals,
    /// O valor grande do card Total separado.
    pub total: BigMoney,
    /// "R$ 1.200,00 guardados em setembro".
    pub saved_note: String,
    /// Linhas do card "Últimos 12 meses": "+R$ X" e "−R$ X"; zero sai "R$ 0,00", sem sinal
    /// ("−R$ 0,00" apontava uma retirada que nao houve). A cor do zero e da tela.
    pub deposits: String,
    pub withdrawals: String,
    pub withdrawals_note: String,
    /// Barra dividida do card Total: saldo > 0, ordem padrao.
    pub shares: Vec<ReserveShare>,
    pub emergency: Option<EmergencyView>,
    /// "+R$ 1.080,00": quanto o saldo da emergencia passa da meta, so com a meta alcancada e
    /// ultrapassada ("103% da meta (+R$ 1.080,00)"). Fica aqui e nao no `EmergencyView` porque
    /// esse tipo tem literais em varios testes.
    pub emergency_surplus: Option<String>,
    pub pots: Vec<PotRow>,
    /// "4 caixinhas · R$ 11.480,00": cabecalho do card Caixinhas no design (quantas e quanto
    /// guardado nelas).
    pub pots_summary: String,
    /// Rodape de cada caixinha como o artboard Reservas, na mesma ordem de `pots`.
    pub pot_foots: Vec<PotFoot>,
    /// "R$ 5.420,00/mês": custo essencial com centavos, como o design o mostra. `total_label`
    /// (reais inteiros) segue como texto proprio.
    pub emergency_cost_label: Option<String>,
    /// Frase do ETA com destaques; `None` fora do caso "projetada".
    pub emergency_eta: Option<RichSentence>,
    pub series: Vec<ReserveSeries>,
    pub axis_top: i64,
    /// Rotulos do eixo do grafico: teto, metade e zero ("•••" ocultos).
    pub y_labels: [String; 3],
    /// Os mesmos rotulos sem o "R$ " (o artboard Reservas mostra "50 mil"); quem quer o
    /// "R$ " le `y_labels`. Oculto continua a mascara.
    pub y_labels_plain: [String; 3],
    /// "Total" do tooltip de cada mes da janela (soma dos saldos positivos).
    pub month_totals: Vec<String>,
    /// Soma dos saldos positivos no ultimo mes da janela: onde o marcador final do grafico fica.
    pub final_total_minor: i64,
    /// "45,1 mil": rotulo do valor final ao lado do marcador (sem o "R$ " do eixo, como no
    /// artboard); "•••" com os valores ocultos.
    pub final_label: String,
    /// Movimentacoes do mes escolhido (ate `MOVEMENT_ROWS`, as mais recentes) e o total do mes.
    pub movements: Vec<MovementRow>,
    pub movement_count: usize,
}

/// Rodape da caixinha no design: "51,7% de R$ 12.000,00" a esquerda e "faltam R$ 5.800,00" a
/// direita; sem meta, so "Sem meta".
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PotFoot {
    pub left: String,
    pub right: Option<String>,
}

pub fn pot_foot(p: &PotRow, m: Money) -> PotFoot {
    let Some(goal) = p.goal_minor.filter(|g| *g > 0) else {
        return PotFoot {
            left: "Sem meta".to_string(),
            right: None,
        };
    };
    // Arredonda em uma casa como o artboard (6.200/12.000 = 51,7%), mas nunca mostra 100,0%
    // antes de a meta fechar de fato (o motivo do piso no `pct_label`): abaixo da meta, trava
    // em 99,9%.
    let (bal, goal_w) = (i128::from(p.balance_minor.max(0)), i128::from(goal));
    let mut tenths = (bal * 2000 / goal_w + 1) / 2;
    if bal < goal_w {
        tenths = tenths.min(999);
    }
    let remaining = goal.saturating_sub(p.balance_minor);
    PotFoot {
        left: format!("{},{}% de {}", tenths / 10, tenths % 10, m.brl(goal)),
        right: (remaining > 0).then(|| format!("faltam {}", m.brl(remaining))),
    }
}

/// "R$ 5.420,00/mês" (ou a mascara com "/mês").
pub fn cost_label_cents(total_minor: i64, m: Money) -> String {
    format!("{}/mês", m.brl(total_minor))
}

pub fn final_label(total: i64, m: Money) -> String {
    let label = m.axis(total);
    label.strip_prefix("R$ ").unwrap_or(&label).to_string()
}

/// "+R$ 1.080,00": so com a meta ultrapassada (exatamente na meta nao ha excedente a mostrar).
pub fn emergency_surplus(e: &EmergencyView, m: Money) -> Option<String> {
    (e.goal_minor > 0 && e.balance_minor > e.goal_minor)
        .then(|| m.plus(e.balance_minor.saturating_sub(e.goal_minor)))
}

/// "1 caixinha · R$ 100,00" / "4 caixinhas · R$ 11.480,00" (o valor some com "Ocultar valores").
pub fn pots_summary(pots: &[PotRow], m: Money) -> String {
    let total = pots
        .iter()
        .fold(0i64, |a, p| a.saturating_add(p.balance_minor));
    let n = pots.len();
    let noun = if n == 1 { "caixinha" } else { "caixinhas" };
    format!("{n} {noun} · {}", m.brl(total))
}

pub fn build_reserves(dataset: &Dataset, today: &str, month: &str, hidden: bool) -> ReservesView {
    let m = Money::new(hidden);
    let current = month.to_string();
    let months = last_months(month, 12);
    // Emergencia e caixinhas (cobertura, ETA, meses ate o prazo) sao calculadas "na data do mes
    // escolhido", como o saldo: ver um mes passado mostra o retrato daquele mes, nao o de hoje.
    // Por isso o ETA pode cair num mes que ja passou; manter relativo a hoje misturaria saldo de
    // um mes com prazo de outro.
    let (emergency, rest) = ordered(dataset);
    let pots: Vec<PotRow> = rest
        .iter()
        .map(|r| {
            // Emergencia extra (nao virou o card): meta derivada das proprias categorias.
            let derived =
                (r.kind == ReserveKind::Emergency).then(|| emergency_goal(dataset, r, &current));
            pot_row(dataset, r, &current, derived, m)
        })
        .collect();
    let series = series(dataset, &months, m);
    let peak = (0..months.len())
        .map(|i| {
            series
                .iter()
                .filter_map(|s| s.balances.get(i))
                .fold(0i64, |acc, v| acc.saturating_add(*v))
        })
        .max()
        .unwrap_or(0);
    // O tooltip soma so os saldos positivos: e o que as pilhas desenham.
    let positive_total = |i: usize| {
        series
            .iter()
            .filter_map(|s| s.balances.get(i).copied())
            .filter(|v| *v > 0)
            .fold(0i64, i64::saturating_add)
    };
    let month_totals = (0..months.len())
        .map(|i| m.brl(positive_total(i)))
        .collect();
    let final_total_minor = months.len().checked_sub(1).map_or(0, positive_total);
    let totals = totals(dataset, &months);
    // So o mes escolhido ("Movimentacoes do mes"), nao a janela de 12 meses do grafico.
    let (movements, movement_count) = movements(dataset, std::slice::from_ref(&current), m);
    let axis_top = reserve_axis_top(peak);
    let mm = month_movements_alive(dataset, &current);
    // Base = saldo no fim do primeiro mes da janela (months[0]), o mesmo ponto que o grafico
    // desenha primeiro; usar o mes -12 mediria uma janela de 13 meses e discordaria do aria-label.
    let year_base = months
        .first()
        .map_or(0, |first| total_until(dataset, first));
    let year_delta_minor = totals.total_minor.saturating_sub(year_base);
    let year_delta_pct = (year_base > 0).then(|| {
        let pct = div_round(year_delta_minor.saturating_mul(100), year_base);
        match pct {
            p if p > 0 => format!("+{p}%"),
            p if p < 0 => format!("\u{2212}{}%", p.unsigned_abs()),
            _ => "0%".to_string(),
        }
    });
    let emergency_view_of = emergency.map(|r| emergency_view(dataset, r, &current, m));
    let flow = |minor: i64, signed: fn(Money, i64) -> String| {
        if minor == 0 {
            m.brl(0)
        } else {
            signed(m, minor)
        }
    };
    let emergency_eta = emergency_view_of.as_ref().and_then(|e| {
        let rec = emergency
            .and_then(|r| r.recurring_amount_minor)
            .filter(|v| *v > 0)?;
        eta_sentence(e, rec, m)
    });
    let emergency_cost_label = emergency_view_of
        .as_ref()
        .and_then(|e| e.cost.as_ref())
        .map(|c| cost_label_cents(c.total_minor, m));
    ReservesView {
        is_empty: !dataset.has_reserves(),
        reserve_count: dataset.reserve_count(),
        partial: month_of(today) == current,
        month_deposited: m.brl(mm.deposited_minor),
        month_deposit_count: mm.deposit_count,
        month_withdrawn: m.brl(mm.withdrawn_minor),
        month_withdrawal_count: mm.withdrawal_count,
        year_delta: flow(year_delta_minor, Money::signed_plus),
        year_delta_minor,
        year_delta_pct,
        withdrawals_note: withdrawals_note(&totals),
        total: m.big(totals.total_minor),
        saved_note: format!(
            "{} guardados em {}",
            m.brl(totals.saved_this_month_minor),
            month_long(&current)
        ),
        deposits: flow(totals.deposits_minor, Money::plus),
        withdrawals: flow(totals.withdrawals_minor, Money::minus),
        totals,
        shares: shares(dataset, &current),
        emergency_surplus: emergency_view_of
            .as_ref()
            .and_then(|e| emergency_surplus(e, m)),
        emergency: emergency_view_of,
        pots_summary: pots_summary(&pots, m),
        emergency_cost_label,
        pot_foots: pots.iter().map(|p| pot_foot(p, m)).collect(),
        emergency_eta,
        pots,
        axis_top,
        y_labels: [m.axis(axis_top), m.axis(axis_top / 2), m.axis(0)],
        y_labels_plain: [
            final_label(axis_top, m),
            final_label(axis_top / 2, m),
            final_label(0, m),
        ],
        month_totals,
        final_total_minor,
        final_label: final_label(final_total_minor, m),
        series,
        movements,
        movement_count,
        current_month: current,
        months,
    }
}

fn selected_category(dataset: &Dataset, key: &str) -> CategoryOption {
    let (name, color) = if key == NONE_KEY {
        (dataset.category_name(None), NO_CATEGORY_COLOR.to_string())
    } else {
        match dataset.find_category(Some(key)) {
            Some(c) => (c.name.clone(), c.color.clone()),
            None => (
                dataset.category_name(Some(key)),
                NO_CATEGORY_COLOR.to_string(),
            ),
        }
    };
    CategoryOption {
        key: Some(key.to_string()),
        name,
        color,
        count: 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dashboard::fixtures;
    use crate::dashboard::fixtures_with_reserves;
    use crate::dashboard::list::{category_options, list_month};
    use crate::dashboard::reserves::{month_movements, total_until};

    fn so_autor(key: &str) -> Filters {
        Filters {
            authors: [key.to_string()].into_iter().collect(),
            ..Filters::default()
        }
    }

    #[test]
    fn texto_do_vazio_com_filtros() {
        let lazer = CategoryOption {
            key: Some("c1".into()),
            name: "Lazer".into(),
            color: "sky".into(),
            count: 3,
        };
        let autores = [AuthorOption {
            id: "u1".into(),
            name: "Rafael".into(),
            color: "sky".into(),
            avatar_uri: None,
        }];
        let t = |c: Option<&CategoryOption>, f: &Filters| {
            filtered_empty_text(c, &autores, f, "em novembro")
        };
        assert_eq!(
            t(Some(&lazer), &Filters::default()),
            "Nenhum lançamento de Lazer em novembro."
        );
        assert_eq!(
            t(None, &so_autor("u1")),
            "Nenhum lançamento feito por Rafael em novembro."
        );
        assert_eq!(
            t(Some(&lazer), &so_autor("u1")),
            "Nenhum lançamento de Lazer feito por Rafael em novembro."
        );
        assert_eq!(
            t(None, &so_autor(NONE_KEY)),
            "Nenhum lançamento feito por Sem autor em novembro."
        );
        assert_eq!(
            t(None, &so_autor("sumiu")),
            "Nenhum lançamento feito por autor removido em novembro."
        );
        assert_eq!(
            t(None, &Filters::default()),
            "Nenhum lançamento com esses filtros em novembro."
        );
    }

    #[test]
    fn titulo_da_lista_troca_o_sufixo_so_com_filtro_que_esvazia() {
        let ds = fixtures();
        let v = build_transactions(&ds, "2026-11-27", "2026-11", &Filters::default(), false);
        assert_eq!(v.list_suffix, "em novembro");
        let vazio = Filters {
            category: Some("inexistente".into()),
            ..Filters::default()
        };
        let v = build_transactions(&ds, "2026-11-27", "2026-11", &vazio, false);
        assert_eq!(v.count_label, "0 lançamentos");
        assert_eq!(v.list_suffix, "com filtros");
        assert!(v.filtered_empty_text.starts_with("Nenhum lançamento de "));
    }

    /// #64: perfil vivo cujos lançamentos viraram tombstone (aparelho desconectado com "apagar
    /// dados") e perfil apagado não viram chip; os lançamentos vivos seguem em "Todos".
    #[test]
    fn filtro_de_autor_sem_perfil_orfao_nem_apagado() {
        use crate::dashboard::dataset::{RawRow, TRANSACTIONS, USERS};
        let mut ds = fixtures();
        let antes = build_transactions(&ds, "2026-09-24", "2026-09", &Filters::default(), false)
            .list
            .count;
        let row = |table: &str, id: &str, deleted: bool, data: serde_json::Value| RawRow {
            table: table.into(),
            id: id.into(),
            deleted_at: deleted.then(|| "1792615851103-0000-01M5GNXGH0SJNG6JJ172CP6883".into()),
            seq: 900,
            data: data.to_string(),
        };
        ds.apply([
            row(
                USERS,
                "U8",
                false,
                serde_json::json!({ "name": "Luiz", "color": "slate" }),
            ),
            row(
                USERS,
                "U9",
                true,
                serde_json::json!({ "name": "Velho", "color": "sky" }),
            ),
            row(
                TRANSACTIONS,
                "T8",
                true,
                serde_json::json!({ "kind": "expense", "description": "x", "amountMinor": 100,
                    "occurredOn": "2026-09-10", "userId": "U8" }),
            ),
            row(
                TRANSACTIONS,
                "T9",
                false,
                serde_json::json!({ "kind": "expense", "description": "x", "amountMinor": 100,
                    "occurredOn": "2026-09-10", "userId": "U9" }),
            ),
        ]);
        let v = build_transactions(&ds, "2026-09-24", "2026-09", &Filters::default(), false);
        let ids: Vec<&str> = v.authors.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(ids, ["U1", "U2"]);
        // O lançamento vivo do perfil apagado continua na lista de "Todos".
        assert_eq!(
            v.list.count,
            antes + 1,
            "lancamento do perfil apagado sumiu"
        );
        // Já marcado no filtro, o chip fica para poder ser desmarcado.
        let v = build_transactions(&ds, "2026-09-24", "2026-09", &so_autor("U8"), false);
        assert!(v.authors.iter().any(|a| a.id == "U8"));
    }

    #[test]
    fn dashboard_conta_as_ignoradas() {
        use crate::dashboard::dataset::{RawRow, TRANSACTIONS};
        let mut ds = fixtures();
        ds.apply([RawRow {
            table: TRANSACTIONS.into(),
            id: "TX".into(),
            deleted_at: None,
            seq: 999,
            data: serde_json::json!({ "kind": "expense" }).to_string(),
        }]);
        let v = crate::dashboard::grafite::build_grafite(
            &ds,
            "2026-09-24",
            "2026-09",
            crate::dashboard::contract::Book::Personal,
            false,
        );
        assert_eq!(v.ignored_total, 1);
    }

    #[test]
    fn lancamentos_com_filtros() {
        let ds = fixtures();
        let filters = Filters {
            authors: ["U1".to_string()].into(),
            ..Filters::default()
        };
        let v = build_transactions(&ds, "2026-09-24", "2026-09", &filters, false);
        assert_eq!(v.month, "2026-09");
        assert_eq!(v.month_label, "Setembro 2026");
        // A lista e a de `list_month`; so o `day_label` (que depende de "hoje") e preenchido aqui.
        let mut expected = list_month(&ds, "2026-09", &filters, Money::SHOWN);
        let labels: Vec<_> = expected
            .groups
            .iter()
            .map(|g| g.day_label.as_str())
            .collect();
        assert!(labels.iter().all(|l| l.is_empty()));
        for g in &mut expected.groups {
            g.day_label = day_label(&g.date, "2026-09-24");
        }
        assert_eq!(v.list, expected);
        assert_eq!(v.list.groups[0].day_label, "Hoje · qui, 24 set");
        assert_eq!(v.list.groups[1].day_label, "Sáb, 5 set");
        assert_eq!(v.list.count, 3);
        assert_eq!(v.categories, category_options(&ds, "2026-09"));
        let authors: Vec<(&str, &str, &str)> = v
            .authors
            .iter()
            .map(|a| (a.id.as_str(), a.name.as_str(), a.color.as_str()))
            .collect();
        assert_eq!(
            authors,
            vec![("U1", "Ana", "fuchsia"), ("U2", "Luiz", "sky")]
        );
        assert!(v.unauthored_chip);
        assert!(!v.is_empty_hub);
        assert_eq!(v.synced_devices, 0);
        assert_eq!(v.selected_category, None);
    }

    #[test]
    fn delta_do_saldo_e_corte_da_pagina_na_fixture_de_setembro() {
        let ds = fixtures();
        let f = Filters::default();
        let v = build_transactions(&ds, "2026-09-24", "2026-09", &f, false);
        let d = v.delta.clone().expect("ha lancamento antes de setembro");
        assert_eq!(d.suffix, "vs. ago");
        let hidden = build_transactions(&ds, "2026-09-24", "2026-09", &f, true);
        let hd = hidden.delta.expect("delta");
        assert!(!hd.value.chars().any(|c| c.is_ascii_digit()));
        assert_eq!(hd.suffix, "vs. ago", "o mes nao e valor: nao e mascarado");
        assert!(
            build_transactions(&ds, "2026-09-24", "2020-01", &f, false)
                .delta
                .is_none()
        );
        // A fixture tem 7 lancamentos: o corte padrao de 50 mostra tudo; cortar em 1 e em
        // 10_000 exercita as duas pontas.
        assert_eq!(v.shown_count(), 7);
        assert!(!v.has_more());
        let mut v = v;
        v.visible_rows = 1;
        let shown = v.shown_groups();
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].1.len(), 1);
        assert_eq!(shown[0].0.net, v.list.groups[0].net);
        v.visible_rows = 10_000;
        assert_eq!(v.shown_groups().len(), v.list.groups.len());
        assert!(!v.has_more());
    }

    /// Novembro da fixture Grafite (hoje = 19/11): 1 entrada, 19 saidas, 20 lancamentos, saldo
    /// de R$ 386,59 e outubro fechado com R$ 1.410,29. Valores literais, nao recalculados.
    #[test]
    fn grafite_novembro_contagens_delta_e_saldo_do_dia() {
        use crate::dashboard::{GRAFITE_TODAY, fixtures_grafite};
        let ds = fixtures_grafite();
        let v = build_transactions(&ds, GRAFITE_TODAY, "2026-11", &Filters::default(), false);
        assert_eq!(v.income_count_label, "1 entrada");
        assert_eq!(v.expense_count_label, "19 saídas");
        assert_eq!(v.count_label, "20 lançamentos");
        assert_eq!(v.in_month_label, "em novembro");
        assert_eq!(v.list.totals.balance_minor, 38_659);
        let d = v.delta.clone().expect("delta");
        assert_eq!(
            (d.value.as_str(), d.suffix.as_str(), d.tone),
            ("−R$ 1.023,70", "vs. out", Tone::Expense)
        );
        // Total liquido do dia 18 (3 linhas) e os rotulos de dia.
        let g = &v.list.groups[0];
        assert_eq!((g.date.as_str(), g.rows.len()), ("2026-11-18", 3));
        assert_eq!((g.net_minor, g.net.as_str()), (-20_526, "−R$ 205,26"));
        assert_eq!(g.day_label, "Ontem · qua, 18 nov");
        assert_eq!(v.list.groups[1].day_label, "Ter, 17 nov");
        // 20 linhas cabem no passo de 50: a fixture nao chega a 50 (o corte esta no teste abaixo).
        assert_eq!((v.shown_count(), v.has_more()), (20, false));
        assert_eq!(
            v.showing_label(),
            "Mostrando 20 de 20 · do mais recente para o mais antigo"
        );
    }

    /// Outubro e o primeiro mes da fixture: sem lancamento antes, sem delta (como o Dashboard).
    #[test]
    fn grafite_primeiro_mes_sem_delta() {
        use crate::dashboard::{GRAFITE_TODAY, fixtures_grafite};
        let ds = fixtures_grafite();
        let out = build_transactions(&ds, GRAFITE_TODAY, "2026-10", &Filters::default(), false);
        assert_eq!(out.delta, None);
        assert_eq!(out.count_label, "5 lançamentos");
        assert_eq!(out.income_count_label, "1 entrada");
        assert_eq!(out.expense_count_label, "4 saídas");
    }

    /// Mais de 50 linhas: 20 de novembro + 40 entradas = 60. O corte padrao e o de 50.
    #[test]
    fn grafite_com_mais_de_50_linhas_corta_em_50() {
        use crate::dashboard::dataset::TRANSACTIONS;
        use crate::dashboard::{GRAFITE_TODAY, dataset_from, grafite_rows};
        let mut rows = grafite_rows();
        for i in 0..40 {
            rows.push((
                TRANSACTIONS,
                format!("1105-{i:02}-EXTRA"),
                serde_json::json!({ "kind": "income", "description": "x", "amountMinor": 100,
                    "occurredOn": "2026-11-05" }),
            ));
        }
        let ds = dataset_from(rows);
        let mut v = build_transactions(&ds, GRAFITE_TODAY, "2026-11", &Filters::default(), false);
        assert_eq!(v.list.count, 60);
        assert_eq!(
            (v.visible_rows, v.shown_count(), v.has_more()),
            (50, 50, true)
        );
        assert_eq!(
            v.showing_label(),
            "Mostrando 50 de 60 · do mais recente para o mais antigo"
        );
        let rows: usize = v.shown_groups().iter().map(|(_, r)| r.len()).sum();
        assert_eq!(rows, 50);
        assert_eq!(v.income_count_label, "41 entradas");
        v.visible_rows = 100;
        assert_eq!((v.shown_count(), v.has_more()), (60, false));
        v.visible_rows = 60;
        assert!(!v.has_more(), "fronteira exata");
    }

    #[test]
    fn categoria_escolhida_mesmo_fora_do_mes() {
        let ds = fixtures();
        let pick = |category: &str| Filters {
            category: Some(category.into()),
            ..Filters::default()
        };
        // Alimentacao nao tem lancamento em julho, mas o botao continua dizendo o nome.
        let v = build_transactions(&ds, "2026-09-24", "2026-07", &pick("C1"), false);
        let selected = v.selected_category.unwrap();
        assert_eq!(selected.name, "Alimentação");
        assert_eq!(selected.color, "orange");
        assert_eq!(v.list.count, 0);
        let none = build_transactions(&ds, "2026-09-24", "2026-09", &pick(""), false);
        assert_eq!(none.selected_category.unwrap().name, "Sem categoria");
        // Categoria apagada depois de escolhida.
        let dead = build_transactions(&ds, "2026-09-24", "2026-09", &pick("C5"), false);
        assert_eq!(dead.selected_category.unwrap().name, "Categoria removida");
        // Chip "Sem autor" fica enquanto estiver marcado, mesmo num mes sem esse caso.
        let filters = Filters {
            authors: [String::new()].into(),
            ..Filters::default()
        };
        assert!(build_transactions(&ds, "2026-09-24", "2026-08", &filters, false).unauthored_chip);
        assert!(
            !build_transactions(&ds, "2026-09-24", "2026-08", &Filters::default(), false)
                .unauthored_chip
        );
    }

    /// Regra n. 1 do handoff ("guardar nao e gastar"): movimentacao de reserva nao e receita
    /// nem despesa. Se alguem um dia somar `reserve_movements` em `aggregate.rs` ou `list.rs`,
    /// e este teste que quebra.
    #[test]
    /// O lado do Dashboard esta em `grafite::movimentos_de_reserva_so_mudam_o_card_da_reserva`.
    fn reservas_nao_entram_nos_lancamentos() {
        use crate::dashboard::fixtures_with_reserves;
        use crate::dashboard::periods::month_window;
        let plain = fixtures();
        let with = fixtures_with_reserves();
        assert_eq!(
            plain.alive_transactions().count(),
            with.alive_transactions().count()
        );
        assert_eq!(plain.is_empty(), with.is_empty());
        for month in month_window("2026-09-24") {
            assert_eq!(
                build_transactions(&plain, "2026-09-24", &month, &Filters::default(), false),
                build_transactions(&with, "2026-09-24", &month, &Filters::default(), false),
                "{month}"
            );
        }
        assert!(with.has_reserves() && !plain.has_reserves());
    }

    fn emergencia(balance: i64, goal: i64, eta: EmergencyEta) -> EmergencyView {
        EmergencyView {
            balance_minor: balance,
            goal_minor: goal,
            eta,
            ..EmergencyView {
                id: String::new(),
                name: String::new(),
                balance_minor: 0,
                balance: BigMoney::default(),
                goal_note: None,
                multiple: 6,
                cost: None,
                goal_minor: 0,
                coverage: None,
                coverage_label: String::new(),
                pct_label: String::new(),
                remaining_label: String::new(),
                segments: Vec::new(),
                eta: EmergencyEta::NoGoal,
                eta_label: String::new(),
            }
        }
    }

    use super::emergency_surplus as surplus;

    #[test]
    fn frase_do_eta_com_destaques() {
        let e = emergencia(
            234_310,
            390_000,
            EmergencyEta::Projected {
                month: "2027-12".into(),
            },
        );
        let s = eta_sentence(&e, 130_000, Money::SHOWN).expect("projetada");
        assert_eq!(
            s.text,
            "Faltam R$\u{a0}1.556,90. No ritmo atual (R$\u{a0}1.300,00/\u{feff}mês), a meta é atingida em dez 2027."
        );
        let marked: Vec<&str> = s.bold.iter().map(|r| &s.text[r.clone()]).collect();
        assert_eq!(marked, vec!["R$\u{a0}1.556,90", "dez 2027"]);
        let hidden = eta_sentence(&e, 130_000, Money::new(true)).expect("projetada");
        assert_eq!(
            hidden.text,
            "Faltam R$\u{a0}•••••. No ritmo atual (R$\u{a0}•••••/\u{feff}mês), a meta é atingida em dez 2027."
        );
        let marked: Vec<&str> = hidden
            .bold
            .iter()
            .map(|r| &hidden.text[r.clone()])
            .collect();
        assert_eq!(marked, vec!["R$\u{a0}•••••", "dez 2027"]);
        for eta in [
            EmergencyEta::NoGoal,
            EmergencyEta::Reached,
            EmergencyEta::NoRecurring,
        ] {
            assert_eq!(
                eta_sentence(&emergencia(1, 2, eta), 100, Money::SHOWN),
                None
            );
        }
    }

    #[test]
    fn rotulo_do_valor_final() {
        assert_eq!(final_label(4_510_000, Money::SHOWN), "45,1 mil");
        assert_eq!(final_label(5_000_000, Money::SHOWN), "50 mil");
        assert_eq!(final_label(50_000, Money::SHOWN), "500");
        assert_eq!(final_label(4_510_000, Money::new(true)), "•••");
    }

    #[test]
    fn rodape_da_caixinha_e_custo_com_centavos() {
        let pot = |b: i64, g: Option<i64>| PotRow {
            id: String::new(),
            name: String::new(),
            icon: String::new(),
            color: crate::dashboard::reserves::ReserveColor::Accent,
            balance_minor: b,
            balance: String::new(),
            goal_minor: g,
            due_month: None,
            progress: None,
            pace: crate::dashboard::reserves::Pace::NoGoal,
            pace_label: None,
        };
        let f = pot_foot(&pot(620_000, Some(1_200_000)), Money::SHOWN);
        assert_eq!(f.left, "51,7% de R$ 12.000,00");
        assert_eq!(f.right.as_deref(), Some("faltam R$ 5.800,00"));
        let f = pot_foot(&pot(615_000, Some(1_200_000)), Money::SHOWN);
        assert_eq!(f.left, "51,3% de R$ 12.000,00");
        // Abaixo da meta, 99,99% nunca vira 100,0%.
        let f = pot_foot(&pot(99_999, Some(100_000)), Money::SHOWN);
        assert_eq!(f.left, "99,9% de R$ 1.000,00");
        let f = pot_foot(&pot(100_000, Some(100_000)), Money::SHOWN);
        assert_eq!((f.left.as_str(), f.right), ("100,0% de R$ 1.000,00", None));
        let f = pot_foot(&pot(90_000, None), Money::SHOWN);
        assert_eq!((f.left.as_str(), f.right), ("Sem meta", None));
        let f = pot_foot(&pot(620_000, Some(1_200_000)), Money::new(true));
        assert_eq!(f.left, "51,7% de R$ •••••");
        assert_eq!(f.right.as_deref(), Some("faltam R$ •••••"));
        assert_eq!(cost_label_cents(542_000, Money::SHOWN), "R$ 5.420,00/mês");
        assert_eq!(cost_label_cents(542_000, Money::new(true)), "R$ •••••/mês");
    }

    #[test]
    fn resumo_das_caixinhas() {
        let pot = |b: i64| PotRow {
            id: String::new(),
            name: String::new(),
            icon: String::new(),
            color: crate::dashboard::reserves::ReserveColor::Accent,
            balance_minor: b,
            balance: String::new(),
            goal_minor: None,
            due_month: None,
            progress: None,
            pace: crate::dashboard::reserves::Pace::NoGoal,
            pace_label: None,
        };
        let pots = [pot(100_000), pot(48_000)];
        assert_eq!(
            pots_summary(&pots, Money::SHOWN),
            "2 caixinhas · R$ 1.480,00"
        );
        assert_eq!(
            pots_summary(&pots[..1], Money::SHOWN),
            "1 caixinha · R$ 1.000,00"
        );
        assert_eq!(
            pots_summary(&pots, Money::new(true)),
            "2 caixinhas · R$ •••••"
        );
    }

    #[test]
    fn excedente_da_emergencia() {
        let none = EmergencyEta::Reached;
        let over = emergencia(390_000 + 108_000, 390_000, none.clone());
        assert_eq!(
            surplus(&over, Money::SHOWN).as_deref(),
            Some("+R$ 1.080,00")
        );
        assert_eq!(
            surplus(&over, Money::new(true)).as_deref(),
            Some("R$ •••••")
        );
        assert_eq!(
            surplus(&emergencia(390_000, 390_000, none.clone()), Money::SHOWN),
            None
        );
        assert_eq!(
            surplus(&emergencia(100, 390_000, none.clone()), Money::SHOWN),
            None
        );
        assert_eq!(surplus(&emergencia(100, 0, none), Money::SHOWN), None);
    }

    #[test]
    fn reservas_da_fixture() {
        use crate::dashboard::fixtures_with_reserves;
        let v = build_reserves(&fixtures_with_reserves(), "2026-09-24", "2026-09", false);
        assert!(!v.is_empty);
        assert_eq!(v.reserve_count, 6);
        assert_eq!(v.current_month, "2026-09");
        assert_eq!(v.months.len(), 12);
        assert_eq!(v.totals.total_minor, 603_000);
        assert_eq!(v.withdrawals_note, "2 retiradas de 2 reservas");
        assert_eq!(v.shares.len(), 6);
        assert_eq!(v.emergency.as_ref().map(|e| e.goal_minor), Some(390_000));
        let pots: Vec<&str> = v.pots.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(pots, vec!["RP1", "RP2", "RP3", "RP4", "RP6"]);
        assert_eq!(v.series.len(), 6);
        assert_eq!(v.axis_top, 1_200_000);
        // So setembro (reservas vivas): M12, M15, M11, M04, M14, M05 (data desc). A janela de 12
        // meses dava 8 linhas de 15; a tela pede "Movimentacoes do mes" (spec 6.3).
        let ids: Vec<&str> = v.movements.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, vec!["M12", "M15", "M11", "M04", "M14", "M05"]);
        assert_eq!(v.movement_count, 6);
        // Cards e lista contam o mesmo conjunto: 5 guardou (R$ 2.380) e 1 retirou (R$ 50).
        assert_eq!(v.month_deposited, "R$ 2.380,00");
        assert_eq!(v.month_deposit_count, 5);
        assert_eq!(v.month_withdrawn, "R$ 50,00");
        assert_eq!(v.month_withdrawal_count, 1);
        assert_eq!(
            v.month_deposit_count + v.month_withdrawal_count,
            v.movement_count
        );
    }

    /// Reserva apagada com retirada final no mes: fora da lista, do Total e dos cards da tela
    /// (mesmo conjunto), embora `month_movements` (Dashboard) a conte.
    #[test]
    fn reserva_apagada_com_movimento_no_mes_fica_fora_da_tela() {
        use crate::dashboard::dataset::{RESERVE_MOVEMENTS, RESERVES, RawRow};
        let mut ds = fixtures_with_reserves();
        ds.apply([
            RawRow {
                table: RESERVES.into(),
                id: "RD".into(),
                deleted_at: Some("2026-09-30T00:00:00Z".into()),
                seq: 600,
                data: serde_json::json!({ "kind": "goal", "name": "Fim", "icon": "tag",
                    "color": "sky" })
                .to_string(),
            },
            RawRow {
                table: RESERVE_MOVEMENTS.into(),
                id: "MD".into(),
                deleted_at: None,
                seq: 601,
                data: serde_json::json!({ "reserveId": "RD", "amountMinor": -20_000,
                    "occurredOn": "2026-09-15", "reason": "other" })
                .to_string(),
            },
        ]);
        let v = build_reserves(&ds, "2026-09-24", "2026-09", false);
        assert_eq!(v.movement_count, 6);
        assert!(v.movements.iter().all(|m| m.id != "MD"));
        assert_eq!(v.month_withdrawn, "R$ 50,00");
        assert_eq!(v.month_withdrawal_count, 1);
        assert_eq!(v.totals.total_minor, 603_000);
        assert_eq!(v.saved_note, "R$ 2.380,00 guardados em setembro");
        // O Dashboard (`savedInMonth`) conta a retirada final: 2 retiradas, nao 1.
        assert_eq!(month_movements(&ds, "2026-09").withdrawal_count, 2);
    }

    #[test]
    fn reservas_sem_reservas() {
        for ds in [fixtures(), Dataset::default()] {
            let v = build_reserves(&ds, "2026-09-24", "2026-09", false);
            assert!(v.is_empty);
            assert_eq!(v.reserve_count, 0);
            assert_eq!(v.totals, ReserveTotals::default());
            assert!(v.shares.is_empty() && v.pots.is_empty() && v.series.is_empty());
            assert!(v.movements.is_empty());
            assert_eq!(v.movement_count, 0);
            assert_eq!(v.emergency, None);
            assert_eq!(v.axis_top, 600_000);
        }
    }

    #[test]
    fn reservas_vivas_sem_movimentacao() {
        use crate::dashboard::dataset::{RESERVES, RawRow};
        let mut ds = fixtures();
        ds.apply([RawRow {
            table: RESERVES.into(),
            id: "RP1".into(),
            deleted_at: None,
            seq: 500,
            data: serde_json::json!({ "kind": "goal", "name": "X", "icon": "tag", "color": "sky" })
                .to_string(),
        }]);
        let v = build_reserves(&ds, "2026-09-24", "2026-09", false);
        assert!(!v.is_empty);
        assert_eq!(v.totals.total_minor, 0);
        assert!(v.shares.is_empty());
        assert_eq!(v.pots.len(), 1);
    }

    #[test]
    fn reservas_com_duas_emergencias() {
        use crate::dashboard::dataset::{RESERVES, RawRow};
        use crate::dashboard::fixtures_with_reserves;
        use crate::dashboard::reserves::ReserveColor;
        let mut ds = fixtures_with_reserves();
        ds.apply([RawRow {
            table: RESERVES.into(),
            id: "RE0".into(),
            deleted_at: None,
            seq: 500,
            data: serde_json::json!({ "kind": "emergency", "name": "Primeira", "icon": "x",
                "color": "slate", "multiple": 3, "essentialCategoryIds": ["C2"] })
            .to_string(),
        }]);
        let v = build_reserves(&ds, "2026-09-24", "2026-09", false);
        assert_eq!(v.emergency.as_ref().map(|e| e.id.as_str()), Some("RE0"));
        let extra = &v.pots[0];
        assert_eq!(extra.id, "RE1");
        assert_eq!(extra.color, ReserveColor::Accent);
        // A meta da extra e a dela: 6 x 65.000.
        assert_eq!(extra.goal_minor, Some(390_000));
    }

    #[test]
    fn reservas_de_mes_passado() {
        let ds = fixtures_with_reserves();
        let hoje = build_reserves(&ds, "2026-09-24", "2026-09", false);
        let v = build_reserves(&ds, "2026-09-24", "2026-07", false);
        assert_eq!(v.current_month, "2026-07");
        assert!(hoje.partial && !v.partial);
        assert_eq!(v.months.len(), 12);
        assert_eq!(v.months[11], "2026-07");
        assert_eq!(v.months[0], "2025-08");
        // Saldo acumulado ate o fim de julho, nao o de setembro.
        assert_eq!(v.totals.total_minor, total_until(&ds, "2026-07"));
        assert_ne!(v.totals.total_minor, hoje.totals.total_minor);
        assert!(
            v.saved_note.ends_with("guardados em julho"),
            "{}",
            v.saved_note
        );
        assert_eq!(v.totals.total_minor, 290_000);
        // Emergencia e caixinhas "na data de julho": sem historico de custo ate la, a meta nao
        // se projeta; o ritmo e os meses ate o prazo contam a partir de julho, nao de hoje.
        let e = v.emergency.as_ref().unwrap();
        assert_eq!(e.balance_minor, 50_000);
        assert_eq!(e.goal_minor, 0);
        assert_eq!(e.eta_label, "Sem custo essencial para projetar a meta");
        let pot = |id: &str| v.pots.iter().find(|p| p.id == id).unwrap();
        assert_eq!(pot("RP1").balance_minor, 180_000);
        assert_eq!(
            pot("RP1").pace_label.as_deref(),
            Some("No ritmo · guarda R$ 300/mês, precisa de R$ 267")
        );
        assert_eq!(
            pot("RP2").pace_label.as_deref(),
            Some("Abaixo do ritmo · precisa de R$ 400/mês, guarda R$ 200")
        );
        assert_eq!(pot("RP6").pace_label.as_deref(), Some("Meta alcançada"));
        assert_eq!(v.saved_note, "R$ 2.300,00 guardados em julho");
        assert_eq!(v.month_deposited, "R$ 2.300,00");
        assert_eq!(v.month_deposit_count, 3);
        assert_eq!(v.month_withdrawn, "R$ 0,00");
        assert_eq!(v.month_withdrawal_count, 0);
        // Lista so de julho: M09 (15), M08 (10), M01 (06); junho e maio ficam de fora.
        let ids: Vec<&str> = v.movements.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, vec!["M09", "M08", "M01"]);
        assert_eq!(v.movement_count, 3);
        // Mes sem movimento: lista vazia ("Sem movimentacoes neste mes").
        let vazio = build_reserves(&ds, "2026-09-24", "2026-04", false);
        assert!(vazio.movements.is_empty());
        assert_eq!(vazio.movement_count, 0);
    }

    #[test]
    fn variacao_em_12_meses() {
        use crate::dashboard::dataset::{RESERVE_MOVEMENTS, RawRow};
        let ds = fixtures_with_reserves();
        // No fim do primeiro mes da janela (mes -11) nao havia nada: so o valor, sem porcentagem.
        let v = build_reserves(&ds, "2026-09-24", "2026-09", false);
        assert_eq!(v.year_delta_minor, 603_000);
        assert_eq!(v.year_delta, "+R$ 6.030,00");
        assert_eq!(v.year_delta_pct, None);
        let cedo = build_reserves(&ds, "2026-09-24", "2025-01", false);
        assert_eq!(cedo.year_delta_pct, None);
        let mv = |id: &str, seq: i64, amount: i64, on: &str| RawRow {
            table: RESERVE_MOVEMENTS.into(),
            id: id.into(),
            deleted_at: None,
            seq,
            data: serde_json::json!({ "reserveId": "RE1", "amountMinor": amount,
                "occurredOn": on, "reason": "other" })
            .to_string(),
        };
        // Movimento em 2025-10 (mes -11 de setembro/2026): entra na base (primeiro ponto do
        // grafico), que o mes -12 (2025-09) nao pegaria. Total 603.000 + 100.000; base 100.000.
        let mut onze = fixtures_with_reserves();
        onze.apply([mv("MC", 702, 100_000, "2025-10-10")]);
        let v = build_reserves(&onze, "2026-09-24", "2026-09", false);
        assert_eq!(v.totals.total_minor, 703_000);
        assert_eq!(v.year_delta_minor, 603_000);
        assert_eq!(v.year_delta_pct.as_deref(), Some("+603%"));
        // Base de R$ 3.015 em setembro/2025: 6.030 contra 3.015 = +200%.
        let mut up = fixtures_with_reserves();
        up.apply([mv("MA", 700, 301_500, "2025-09-10")]);
        let v = build_reserves(&up, "2026-09-24", "2026-09", false);
        assert_eq!(v.totals.total_minor, 904_500);
        assert_eq!(v.year_delta_minor, 603_000);
        assert_eq!(v.year_delta, "+R$ 6.030,00");
        assert_eq!(v.year_delta_pct.as_deref(), Some("+200%"));
        // Base de R$ 12.060 e uma retirada igual em janeiro: o total fica em 6.030, -50%.
        let mut down = fixtures_with_reserves();
        down.apply([
            mv("MA", 700, 1_206_000, "2025-09-10"),
            mv("MB", 701, -1_206_000, "2026-01-10"),
        ]);
        let v = build_reserves(&down, "2026-09-24", "2026-09", false);
        assert_eq!(v.totals.total_minor, 603_000);
        assert_eq!(v.year_delta_minor, -603_000);
        assert_eq!(v.year_delta, "\u{2212}R$ 6.030,00");
        assert_eq!(v.year_delta_pct.as_deref(), Some("\u{2212}50%"));
        // Ocultar valores esconde o valor, nao a porcentagem.
        let h = build_reserves(&down, "2026-09-24", "2026-09", true);
        assert_eq!(h.year_delta_pct.as_deref(), Some("\u{2212}50%"));
        assert!(!h.year_delta.contains("6.030"));
    }

    #[test]
    fn reservas_na_virada_de_ano() {
        use crate::dashboard::fixtures_with_reserves;
        let v = build_reserves(&fixtures_with_reserves(), "2027-01-03", "2027-01", false);
        assert_eq!(v.months[0], "2026-02");
        assert_eq!(v.current_month, "2027-01");
        // `M06` (outubro de 2026) ja passou e entra.
        assert_eq!(v.emergency.as_ref().map(|e| e.balance_minor), Some(240_000));
    }

    #[test]
    fn ocultar_mascara_todo_valor_dos_lancamentos() {
        use crate::dashboard::money::{MASK, leaks};
        let ds = fixtures();
        let shown = build_transactions(&ds, "2026-09-24", "2026-09", &Filters::default(), false);
        let hidden = build_transactions(&ds, "2026-09-24", "2026-09", &Filters::default(), true);
        // Visivel: os textos sao os de sempre (o teste de `list` cobre os numeros).
        assert!(leaks(&format!("{shown:#?}")).is_some());
        assert_eq!(leaks(&format!("{hidden:#?}")), None);
        let l = &hidden.list;
        assert_eq!(
            [&l.income_label, &l.expense_label, &l.balance_label],
            [MASK; 3]
        );
        assert!(l.groups.iter().all(|g| g.net == MASK));
        let rows: Vec<_> = l.groups.iter().flat_map(|g| &g.rows).collect();
        assert!(!rows.is_empty());
        assert!(rows.iter().all(|r| r.amount == MASK), "{rows:#?}");
        // Contagens, nomes e o resto nao mudam: so o texto do dinheiro.
        assert_eq!(hidden.list.count, shown.list.count);
        assert_eq!(hidden.categories, shown.categories);
        assert_eq!(hidden.list.totals, shown.list.totals);
    }

    #[test]
    fn ocultar_mascara_todo_valor_das_reservas() {
        use crate::dashboard::fixtures_with_reserves;
        use crate::dashboard::money::{AXIS_MASK, MASK, MASK_DIGITS, leaks};
        let ds = fixtures_with_reserves();
        let shown = build_reserves(&ds, "2026-09-24", "2026-09", false);
        let v = build_reserves(&ds, "2026-09-24", "2026-09", true);
        assert!(leaks(&format!("{shown:#?}")).is_some());
        assert_eq!(leaks(&format!("{v:#?}")), None);
        // KPIs.
        assert_eq!(
            (v.total.whole.as_str(), v.total.cents.as_str()),
            (MASK_DIGITS, "")
        );
        assert_eq!(v.saved_note, format!("{MASK} guardados em setembro"));
        assert_eq!([&v.deposits, &v.withdrawals], [MASK; 2]);
        // Emergencia: saldo, meta, faltam, projecao e custo essencial; % e meses ficam.
        let e = v.emergency.as_ref().expect("emergencia");
        assert_eq!(e.balance.whole, MASK_DIGITS);
        assert_eq!(e.goal_note.as_deref(), Some("de R$ •••••"));
        assert_eq!(
            e.pct_label,
            shown.emergency.as_ref().expect("emergencia").pct_label
        );
        assert_eq!(
            e.coverage_label,
            shown.emergency.as_ref().expect("emergencia").coverage_label
        );
        let cost = e.cost.as_ref().expect("custo");
        assert_eq!(cost.total_label, format!("{MASK}/mês"));
        assert!(cost.parts.iter().all(|p| p.average_label == MASK));
        // Caixinhas: saldo, "faltam", "de R$ X · 47%" e o ritmo.
        assert!(v.pots.iter().all(|p| p.balance == MASK));
        let foot = v
            .pot_foots
            .iter()
            .find(|f| f.right.is_some())
            .expect("meta");
        let shown_foot = shown
            .pot_foots
            .iter()
            .find(|f| {
                f.left
                    .starts_with(foot.left.split(" de ").next().unwrap_or_default())
            })
            .expect("mesma caixinha");
        // A porcentagem fica visivel: so o "de R$ X" vira a mascara.
        let pct = shown_foot.left.split(" de ").next().unwrap_or_default();
        assert!(pct.ends_with('%'), "{pct}");
        assert_eq!(foot.left, format!("{pct} de {MASK}"));
        // Grafico e movimentos.
        assert_eq!(v.y_labels, [AXIS_MASK; 3]);
        assert_eq!(v.y_labels_plain, [AXIS_MASK; 3]);
        assert!(v.month_totals.iter().all(|t| t == MASK));
        assert!(v.series.iter().flat_map(|s| &s.labels).all(|l| l == MASK));
        assert!(!v.movements.is_empty());
        assert!(v.movements.iter().all(|m| m.amount == MASK));
        // Os numeros, as barras e as contagens nao mudam.
        assert_eq!(v.totals, shown.totals);
        assert_eq!(v.withdrawals_note, shown.withdrawals_note);
        assert_eq!(v.movement_count, shown.movement_count);
    }

    #[test]
    fn reservas_visiveis_com_sinal_e_zero_sem_sinal() {
        use crate::dashboard::fixtures_with_reserves;
        let v = build_reserves(&fixtures_with_reserves(), "2026-09-24", "2026-09", false);
        assert_eq!(v.deposits, "+R$ 6.280,00");
        assert_eq!(v.withdrawals, "\u{2212}R$ 250,00");
        assert_eq!(v.saved_note, "R$ 2.380,00 guardados em setembro");
        assert_eq!(v.total.text(), "R$ 6.030,00");
        assert_eq!(v.y_labels, ["R$ 12 mil", "R$ 6 mil", "R$ 0"]);
        assert_eq!(v.y_labels_plain, ["12 mil", "6 mil", "0"]);
        assert_eq!(
            v.emergency.as_ref().and_then(|e| e.goal_note.as_deref()),
            Some("de R$ 3.900,00")
        );
        // Sem movimento na janela: "R$ 0,00" sem sinal ("−R$ 0,00" apontava uma retirada que
        // nao houve).
        let quiet = build_reserves(&fixtures_with_reserves(), "2030-01-10", "2030-01", false);
        assert_eq!([&quiet.deposits, &quiet.withdrawals], ["R$ 0,00"; 2]);
    }

    #[test]
    fn lancamentos_com_hub_vazio() {
        let v = build_transactions(
            &Dataset::default(),
            "2026-09-24",
            "2026-09",
            &Filters::default(),
            false,
        );
        assert!(v.is_empty_hub);
        assert_eq!(v.list.count, 0);
        assert!(v.authors.is_empty());
        assert!(!v.unauthored_chip);
    }
}
