//! Reservas: saldos, series, totais, custo essencial, meta da emergencia, ritmo das caixinhas
//! e a lista de movimentacoes, tudo puro e a partir do `Dataset`.
//!
//! Movimentacao de reserva nunca entra em receita nem despesa: `aggregate.rs` e `list.rs` so
//! leem `transactions`; os testes `view::reservas_nao_entram_nos_lancamentos` e
//! `grafite::movimentos_de_reserva_so_mudam_o_card_da_reserva` provam isso. A unica leitura de `transactions` aqui e o custo essencial.

use super::contract::{Kind, MovementKind, ReserveKind};
use super::dataset::{Dataset, Reserve, ReserveMovement};
use super::list::RowAuthor;
use super::money::{BigMoney, Money, group_thousands};
use super::periods::{last_months, month_of, month_short_year, months_between, shift_month};
use super::text::months_unit;

/// Passo do teto do eixo do grafico: R$ 6.000 (`Math.ceil(max / 6000) * 6000` do prototipo).
pub const RESERVE_AXIS_STEP: i64 = 600_000;
/// Multiplo da meta da emergencia quando a linha nao diz (o padrao do app).
pub const DEFAULT_MULTIPLE: u8 = 6;
/// Meses completos da media do custo essencial.
pub const ESSENTIAL_MONTHS: usize = 6;

/// Cor de uma reserva: a emergencia e marcada como acento (o Resumo a pinta assim; na tela
/// Reservas a UI troca por um neutro, para nao colidir com a caixinha ambar); caixinha usa o
/// token da linha (desconhecido vira neutro na UI).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReserveColor {
    Accent,
    Token(String),
}

pub fn reserve_color(r: &Reserve) -> ReserveColor {
    match r.kind {
        ReserveKind::Emergency => ReserveColor::Accent,
        ReserveKind::Goal => ReserveColor::Token(r.color.clone()),
    }
}

/// Chave de icone: a emergencia usa sempre `lifebuoy` (chave interna da UI, nao do app); a
/// caixinha usa a chave que o app gravou.
pub fn reserve_icon(r: &Reserve) -> &str {
    match r.kind {
        ReserveKind::Emergency => "lifebuoy",
        ReserveKind::Goal => &r.icon,
    }
}

/// (emergencia do card, demais vivas por id). A emergencia do card e a viva de menor id: dois
/// celulares podem criar uma cada antes de sincronizar (LWW nao deduplica), e o menor ULID e o
/// mesmo em todo aparelho. As outras emergencias vao para a lista junto das caixinhas, na
/// ordem de id (comparacao de string, como todo id do app).
pub fn ordered(dataset: &Dataset) -> (Option<&Reserve>, Vec<&Reserve>) {
    let mut alive: Vec<&Reserve> = dataset.alive_reserves().collect();
    alive.sort_by(|a, b| a.id.cmp(&b.id));
    let emergency = alive
        .iter()
        .position(|r| r.kind == ReserveKind::Emergency)
        .map(|i| alive.remove(i));
    (emergency, alive)
}

/// Deposito soma, retirada subtrai.
fn signed(m: &ReserveMovement) -> i64 {
    match m.kind {
        MovementKind::Deposit => m.amount_minor,
        MovementKind::Withdrawal => m.amount_minor.saturating_neg(),
    }
}

/// Saldo no fim de `month`: movimentacoes visiveis da reserva com mes `<= month` (comparacao
/// de string `YYYY-MM`). Mes futuro fica fora porque saldo atual e "saldo no fim do mes
/// corrente" — a ultima coluna do grafico e o card Total contam a mesma coisa; uma linha
/// agendada entra quando o mes chegar. Diferenca intencional: o app (`reserveBalance`,
/// `balances.ts`) soma tambem movimentos datados no futuro; o hub os deixa de fora ate o mes
/// chegar (decisao 14 da spec).
pub fn balance_until(dataset: &Dataset, reserve_id: &str, month: &str) -> i64 {
    dataset
        .alive_reserve_movements()
        .filter(|m| m.reserve_id == reserve_id && month_of(&m.occurred_on).as_str() <= month)
        .fold(0i64, |acc, m| acc.saturating_add(signed(m)))
}

/// Soma dos saldos das reservas vivas no fim de `month` (o card Total).
pub fn total_until(dataset: &Dataset, month: &str) -> i64 {
    let (emergency, rest) = ordered(dataset);
    emergency.into_iter().chain(rest).fold(0i64, |acc, r| {
        acc.saturating_add(balance_until(dataset, &r.id, month))
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReserveSeries {
    pub id: String,
    pub name: String,
    pub color: ReserveColor,
    /// Saldo no fim de cada mes da janela, o mais antigo primeiro.
    pub balances: Vec<i64>,
    /// `balances` como o tooltip do grafico mostra ("R$ 1.234,56"), ou a mascara.
    pub labels: Vec<String>,
}

/// Uma serie por reserva viva, na ordem padrao (emergencia do card primeiro).
pub fn series(dataset: &Dataset, months: &[String], m: Money) -> Vec<ReserveSeries> {
    let (emergency, rest) = ordered(dataset);
    emergency
        .into_iter()
        .chain(rest)
        .map(|r| {
            let balances: Vec<i64> = months
                .iter()
                .map(|month| balance_until(dataset, &r.id, month))
                .collect();
            ReserveSeries {
                id: r.id.clone(),
                name: r.name.clone(),
                color: reserve_color(r),
                labels: balances.iter().map(|b| m.brl(*b)).collect(),
                balances,
            }
        })
        .collect()
}

/// Teto do eixo: multiplos de R$ 6.000, no minimo R$ 6.000 (grafico zerado ainda tem eixo).
pub fn reserve_axis_top(peak_minor: i64) -> i64 {
    if peak_minor <= RESERVE_AXIS_STEP {
        return RESERVE_AXIS_STEP;
    }
    let steps = peak_minor.saturating_add(RESERVE_AXIS_STEP - 1) / RESERVE_AXIS_STEP;
    steps.saturating_mul(RESERVE_AXIS_STEP)
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReserveTotals {
    /// Soma dos saldos atuais das reservas vivas.
    pub total_minor: i64,
    /// Depositos no mes corrente.
    ///
    /// Diferenca INTENCIONAL com `savedInMonth` do app (`HomeFinance_Mobile/src/domain/reserves/
    /// balances.ts`), nao um bug a "corrigir": (a) o app conta movimentos de reservas
    /// apagadas e o hub nao, porque `Dataset::alive_reserve_movements` tira movimento de reserva
    /// apagada de tudo (decisao 13 da spec de 2026-10-02): o total do app soma so reservas
    /// vivas, e dinheiro sem destino num total que o app nao mostra faria os dois discordarem;
    /// (b) o app mostra o liquido (depositos menos retiradas, "retirados" quando negativo, em
    /// `reserves-page.tsx`) e o hub soma so depositos, como a spec define ("R$ X
    /// guardados em {mes}" = soma dos depositos do mes corrente). As retiradas aparecem no card
    /// dos ultimos 12 meses.
    pub saved_this_month_minor: i64,
    /// Depositos e retiradas na janela de 12 meses.
    pub deposits_minor: i64,
    pub withdrawals_minor: i64,
    pub withdrawal_count: usize,
    /// Nomes das reservas com retirada na janela, na ordem padrao.
    pub withdrawal_reserves: Vec<String>,
}

/// `months` e a janela; o ultimo e o mes corrente.
pub fn totals(dataset: &Dataset, months: &[String]) -> ReserveTotals {
    let Some(current) = months.last() else {
        return ReserveTotals::default();
    };
    let (emergency, rest) = ordered(dataset);
    let order: Vec<&Reserve> = emergency.into_iter().chain(rest).collect();
    let mut t = ReserveTotals {
        total_minor: order.iter().fold(0i64, |acc, r| {
            acc.saturating_add(balance_until(dataset, &r.id, current))
        }),
        ..ReserveTotals::default()
    };
    let mut withdrew: Vec<&str> = Vec::new();
    for m in dataset.alive_reserve_movements() {
        let month = month_of(&m.occurred_on);
        if !months.contains(&month) {
            continue;
        }
        match m.kind {
            MovementKind::Deposit => {
                t.deposits_minor = t.deposits_minor.saturating_add(m.amount_minor);
                if &month == current {
                    t.saved_this_month_minor =
                        t.saved_this_month_minor.saturating_add(m.amount_minor);
                }
            }
            MovementKind::Withdrawal => {
                t.withdrawals_minor = t.withdrawals_minor.saturating_add(m.amount_minor);
                t.withdrawal_count += 1;
                withdrew.push(&m.reserve_id);
            }
        }
    }
    t.withdrawal_reserves = order
        .iter()
        .filter(|r| withdrew.contains(&r.id.as_str()))
        .map(|r| r.name.clone())
        .collect();
    t
}

/// Nota do card "Últimos 12 meses". O texto do prototipo ("todas da reserva de emergência") e
/// dado de exemplo; a regra cobre 0, 1 e N reservas.
pub fn withdrawals_note(t: &ReserveTotals) -> String {
    match (t.withdrawal_count, t.withdrawal_reserves.as_slice()) {
        (0, _) => "Nenhuma retirada".to_string(),
        (1, [name, ..]) => format!("1 retirada, da {name}"),
        (n, [name]) => format!("{n} retiradas, todas da {name}"),
        (n, names) => format!("{n} retiradas de {} reservas", names.len()),
    }
}

/// Um segmento da barra dividida do card Total.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReserveShare {
    pub id: String,
    pub name: String,
    pub color: ReserveColor,
    pub balance_minor: i64,
}

/// So saldo > 0, na ordem padrao.
pub fn shares(dataset: &Dataset, current: &str) -> Vec<ReserveShare> {
    let (emergency, rest) = ordered(dataset);
    emergency
        .into_iter()
        .chain(rest)
        .filter_map(|r| {
            let balance = balance_until(dataset, &r.id, current);
            (balance > 0).then(|| ReserveShare {
                id: r.id.clone(),
                name: r.name.clone(),
                color: reserve_color(r),
                balance_minor: balance,
            })
        })
        .collect()
}

/// Divisao inteira com meio para cima (`Math.round` do JS), `den >= 1`. Inteiro porque a
/// media vira dinheiro: o app e o hub tem de chegar no mesmo centavo.
pub(crate) fn div_round(sum: i64, den: i64) -> i64 {
    let den = den.max(1);
    sum.saturating_mul(2)
        .saturating_add(den)
        .div_euclid(den.saturating_mul(2))
}

/// Divisao inteira arredondada para cima, `den >= 1` ("precisa guardar por mes").
pub(crate) fn div_ceil(num: i64, den: i64) -> i64 {
    let den = den.max(1);
    num.saturating_neg().div_euclid(den).saturating_neg()
}

/// Uma linha da legenda do custo essencial.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EssentialPart {
    pub category_id: String,
    /// Nome da categoria viva, ou "Categoria removida".
    pub name: String,
    /// Token de cor; `slate` para categoria apagada ou ausente.
    pub color: String,
    pub average_minor: i64,
    /// "R$ 1.235" (reais inteiros, como a legenda mostra), ou a mascara.
    pub average_label: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EssentialCost {
    /// `Math.round(soma / meses)` como `essentialCost` do app (essential.ts): a meta da
    /// emergencia e multiplo x total, e app e hub tem de chegar no mesmo centavo. A legenda
    /// arredonda cada categoria, entao pode somar alguns centavos diferente do total; a
    /// diferenca e intencional e so de exibicao (a tela mostra reais inteiros).
    pub total_minor: i64,
    /// "R$ 2.624/mês", ou a mascara seguida de "/mês".
    pub total_label: String,
    /// Denominador da media: meses da janela com historico.
    pub months: usize,
    pub parts: Vec<EssentialPart>,
    /// True quando o total veio de `essentialOverrideMinor` (custo digitado no app quando a casa
    /// nao tinha historico); nesse caso `parts` e vazio e `months` e 0, porque nao existe media
    /// por categoria para mostrar.
    pub informed: bool,
}

/// Custo essencial medio por mes. Janela: os seis meses **completos** antes do corrente (o mes
/// corrente e parcial e derrubaria a media). Denominador: meses da janela a partir do primeiro
/// lancamento vivo do hub — uma casa com 2 meses de historico dividiria por 6 e teria meta
/// irreal. Sem lancamento vivo antes do mes corrente -> `None` (sem base).
///
/// O total e `Math.round(soma de todas as categorias / meses)`, arredondado uma unica vez como
/// no app; as partes arredondam cada categoria (so legenda).
///
/// Casa pelo id resolvido (`mergedInto` seguido so em tombstone), viva ou apagada: o gasto
/// passado foi essencial mesmo que a categoria tenha sido apagada depois.
pub fn essential_cost(
    dataset: &Dataset,
    category_ids: &[String],
    current: &str,
    m: Money,
) -> Option<EssentialCost> {
    let first = dataset
        .alive_transactions()
        .map(|t| month_of(&t.occurred_on))
        .min()?;
    if first.as_str() >= current {
        return None;
    }
    let window = last_months(&shift_month(current, -1), ESSENTIAL_MONTHS);
    let months = window.iter().filter(|m| **m >= first).count().max(1);
    let den = i64::try_from(months).unwrap_or(i64::MAX);
    let mut seen: Vec<&str> = Vec::new();
    let mut parts: Vec<EssentialPart> = Vec::new();
    // Soma bruta de todas as categorias: o total arredonda uma vez so, como o app.
    let mut gross = 0i64;
    for raw in category_ids {
        // Copia fundida e padrao na mesma lista sao a mesma categoria: deduplicar pelo id
        // resolvido, senao ela contaria duas vezes. Categoria apagada sem `mergedInto` resolve
        // para ela mesma e continua casando pelo id cru.
        let Some(id) = dataset.resolve_category_id(Some(raw.as_str())) else {
            continue;
        };
        if seen.contains(&id) {
            continue;
        }
        seen.push(id);
        // Lancamento antigo ainda aponta para a copia (o app nao regrava): resolve dos dois
        // lados.
        let sum = dataset
            .alive_transactions()
            .filter(|t| {
                t.kind == Kind::Expense
                    && dataset.resolve_category_id(t.category_id.as_deref()) == Some(id)
                    && window.contains(&month_of(&t.occurred_on))
            })
            .fold(0i64, |acc, t| acc.saturating_add(t.amount_minor));
        let (name, color) = match dataset.find_category(Some(id)) {
            Some(c) => (c.name.clone(), c.color.clone()),
            None => ("Categoria removida".to_string(), "slate".to_string()),
        };
        gross = gross.saturating_add(sum);
        parts.push(EssentialPart {
            category_id: id.to_string(),
            name,
            color,
            average_minor: div_round(sum, den),
            average_label: m.whole(div_round(sum, den)),
        });
    }
    parts.sort_by(|a, b| {
        b.average_minor
            .cmp(&a.average_minor)
            .then_with(|| a.name.cmp(&b.name))
            .then_with(|| a.category_id.cmp(&b.category_id))
    });
    let total = div_round(gross, den);
    Some(EssentialCost {
        total_minor: total,
        total_label: cost_label(total, m),
        months,
        parts,
        informed: false,
    })
}

/// Total do custo essencial como o cabecalho da secao mostra.
fn cost_label(total_minor: i64, m: Money) -> String {
    format!("{}/mês", m.whole(total_minor))
}

/// Custo da emergencia: espelha `emergencyTarget` do app. O override vence o calculado mesmo
/// havendo historico (o usuario disse quanto custa); override <= 0 e sem base — o app devolve
/// meta nula e nao cai para o calculado, e o hub nunca "conserta" o dado.
pub fn emergency_cost(
    dataset: &Dataset,
    r: &Reserve,
    current: &str,
    m: Money,
) -> Option<EssentialCost> {
    match r.essential_override_minor {
        Some(o) if o > 0 => Some(EssentialCost {
            total_minor: o,
            total_label: cost_label(o, m),
            months: 0,
            parts: Vec::new(),
            informed: true,
        }),
        Some(_) => None,
        None => essential_cost(dataset, &r.essential_category_ids, current, m),
    }
}

/// Meta derivada: `multiple x custo`; sem base ou com custo <= 0 (como o app), 0.
fn derived_goal(cost: Option<&EssentialCost>, multiple: u8) -> i64 {
    cost.filter(|c| c.total_minor > 0)
        .map_or(0, |c| c.total_minor.saturating_mul(i64::from(multiple)))
}

/// Meta de uma reserva de emergencia: `multiple x custo informado no app`, ou, sem ele,
/// `multiple x custo essencial das categorias dela`.
pub fn emergency_goal(dataset: &Dataset, r: &Reserve, current: &str) -> i64 {
    // So o numero importa aqui: os rotulos do custo nao saem desta funcao.
    let cost = emergency_cost(dataset, r, current, Money::SHOWN);
    derived_goal(cost.as_ref(), r.multiple.unwrap_or(DEFAULT_MULTIPLE))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EmergencyEta {
    NoGoal,
    Reached,
    NoRecurring,
    Projected { month: String },
}

pub fn eta_label(eta: &EmergencyEta, recurring: Option<i64>, m: Money) -> String {
    match eta {
        EmergencyEta::NoGoal => "Sem custo essencial para projetar a meta".to_string(),
        EmergencyEta::Reached => "Meta alcançada".to_string(),
        EmergencyEta::NoRecurring => "Sem depósito mensal programado".to_string(),
        EmergencyEta::Projected { month } => format!(
            "Guardando {} por mês, a meta fecha em {}",
            m.whole(recurring.unwrap_or(0)),
            month_short_year(month)
        ),
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct EmergencyView {
    pub id: String,
    pub name: String,
    pub balance_minor: i64,
    /// O saldo grande do card ("R$" "18.800" ",00"), ou a mascara.
    pub balance: BigMoney,
    /// "de R$ 2.400,00" ao lado do saldo; `None` sem meta (a pilula do cabecalho ja diz "Sem
    /// meta" e repetir ao lado do valor era a terceira vez no mesmo card).
    pub goal_note: Option<String>,
    pub multiple: u8,
    pub cost: Option<EssentialCost>,
    pub goal_minor: i64,
    /// Meses de custo cobertos. Unico `f64` do modulo: so exibicao (rotulo e medidor), nunca
    /// decide nada.
    pub coverage: Option<f64>,
    /// "3,5" ou "—".
    pub coverage_label: String,
    /// "59% da meta" ou "Sem meta".
    pub pct_label: String,
    /// "Faltam R$ 1.600,00 para a meta", "Meta alcançada" ou o aviso de sem custo. Com a
    /// mascara, "Faltam R$ ••••• para a meta".
    pub remaining_label: String,
    /// Preenchimento de cada segmento do medidor (0..=1); `multiple` segmentos.
    pub segments: Vec<f32>,
    pub eta: EmergencyEta,
    pub eta_label: String,
}

/// Meses cobertos com uma casa, TRUNCADOS como `formatMonths` (goals.ts): arredondar
/// 3,96 para "4,0" diria que a familia aguenta quatro meses quando nao aguenta.
fn months_label(x: f64) -> String {
    let tenths = coverage_tenths(x);
    format!("{},{}", group_thousands(tenths / 10), tenths % 10)
}

/// Os decimos de mes do rotulo (3,96 -> 39): o rotulo e a unidade ("mes"/"meses") saem do mesmo
/// numero, senao "1,9 meses" e "2,0 mes" seriam possiveis.
fn coverage_tenths(x: f64) -> u64 {
    (x.max(0.0) * 10.0 + 1e-9).floor() as u64
}

impl EmergencyView {
    /// "mês" abaixo de 2,0 e "meses" de 2,0 em diante, como a Analise. Sem cobertura (rotulo
    /// "—") fica "meses".
    pub fn coverage_unit(&self) -> &'static str {
        self.coverage
            .map_or("meses", |c| months_unit(coverage_tenths(c)))
    }
}

/// `m` decide so os textos: o advisor e o envelope do assistente chamam com `Money::SHOWN`
/// (visivel), porque o que sai para o assistente nunca e mascarado; a mascara e de quem olha a
/// tela.
pub fn emergency_view(dataset: &Dataset, r: &Reserve, current: &str, m: Money) -> EmergencyView {
    let balance = balance_until(dataset, &r.id, current);
    let multiple = r.multiple.unwrap_or(DEFAULT_MULTIPLE);
    let cost = emergency_cost(dataset, r, current, m);
    let goal = derived_goal(cost.as_ref(), multiple);
    let coverage = cost
        .as_ref()
        .filter(|c| c.total_minor > 0)
        // Espelha `monthsCovered` (goals.ts): saldo negativo cobre 0 meses, nao
        // "-1,2"; sem o piso o rotulo e o medidor mostrariam cobertura negativa.
        .map(|c| balance.max(0) as f64 / c.total_minor as f64);
    let recurring = r.recurring_amount_minor.filter(|v| *v > 0);
    let eta = if goal <= 0 {
        EmergencyEta::NoGoal
    } else if balance >= goal {
        EmergencyEta::Reached
    } else if let Some(rec) = recurring {
        // Espelha `projectedCompletion` do app (goals.ts): mes corrente + ceil(falta /
        // deposito). `recurring.since` nao entra de proposito, como no app: ele nasce como o
        // mes seguinte (ou o corrente, se ligado com um deposito do mes), entao "corrente + n"
        // ja conta o primeiro deposito no mes certo.
        let n = div_ceil(goal.saturating_sub(balance), rec);
        EmergencyEta::Projected {
            month: shift_month(current, i32::try_from(n).unwrap_or(i32::MAX)),
        }
    } else {
        EmergencyEta::NoRecurring
    };
    EmergencyView {
        id: r.id.clone(),
        name: r.name.clone(),
        balance_minor: balance,
        balance: m.big(balance),
        goal_note: (goal > 0).then(|| format!("de {}", m.brl(goal))),
        multiple,
        goal_minor: goal,
        coverage,
        coverage_label: coverage.map_or_else(|| "—".to_string(), months_label),
        pct_label: if goal > 0 {
            // Piso, como o `percent` de reserve-detail.tsx: arredondar mostraria 100% (ou 59% em
            // vez de 58%) antes de a meta fechar de fato.
            format!(
                "{}% da meta",
                (balance as f64 / goal as f64 * 100.0).floor() as i64
            )
        } else {
            "Sem meta".to_string()
        },
        remaining_label: if goal <= 0 {
            "Sem custo essencial para calcular a meta".to_string()
        } else if balance >= goal {
            "Meta alcançada".to_string()
        } else {
            format!("Faltam {} para a meta", m.brl(goal.saturating_sub(balance)))
        },
        segments: (0..multiple)
            .map(|i| coverage.map_or(0.0, |c| (c - f64::from(i)).clamp(0.0, 1.0) as f32))
            .collect(),
        eta_label: eta_label(&eta, recurring, m),
        eta,
        cost,
    }
}

/// Ritmo de uma caixinha.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pace {
    NoGoal,
    Reached,
    Overdue { remaining: i64 },
    NoDeadline { recurring: Option<i64> },
    NoRecurring { needed: i64 },
    OnTrack { recurring: i64, needed: i64 },
    Behind { recurring: i64, needed: i64 },
}

/// A ordem das condicoes e a da tabela da spec e importa: meta alcancada vence prazo vencido
/// (quem fechou a meta tarde fechou), e prazo vencido vence ritmo (nao ha "por mes" sem mes
/// pela frente). Recorrencia `<= 0` vale como ausente.
pub fn pace(
    balance: i64,
    goal: Option<i64>,
    due: Option<&str>,
    recurring: Option<i64>,
    current: &str,
) -> Pace {
    let Some(goal) = goal else {
        return Pace::NoGoal;
    };
    if balance >= goal {
        return Pace::Reached;
    }
    let remaining = goal.saturating_sub(balance);
    let recurring = recurring.filter(|r| *r > 0);
    let Some(due) = due else {
        return Pace::NoDeadline { recurring };
    };
    let months_left = months_between(current, due);
    if months_left <= 0 {
        return Pace::Overdue { remaining };
    }
    // Espelha `suggestedMonthly` do app (goals.ts): reais inteiros PARA CIMA, porque a
    // tela mostra sem centavos e quem guarda o que le precisa chegar na meta. Arredondar em
    // centavos e exibir "meio para cima" mostraria R$ 265 onde o app sugere R$ 266.
    // Diferenca intencional: prazo vencido vira `Overdue` aqui, enquanto o app divide por 1
    // (`Math.max(1, ...)`); o app so mostra a sugestao no formulario, o hub mostra estado no
    // dashboard, e "Prazo encerrado · faltam X" e o rotulo certo para o card.
    let needed =
        div_ceil(remaining, i64::from(months_left).saturating_mul(100)).saturating_mul(100);
    match recurring {
        None => Pace::NoRecurring { needed },
        Some(r) if r >= needed => Pace::OnTrack {
            recurring: r,
            needed,
        },
        Some(r) => Pace::Behind {
            recurring: r,
            needed,
        },
    }
}

/// Texto da linha de ritmo; `None` = sem linha.
pub fn pace_label(p: &Pace, m: Money) -> Option<String> {
    Some(match p {
        Pace::NoGoal | Pace::NoDeadline { recurring: None } => return None,
        Pace::Reached => "Meta alcançada".to_string(),
        Pace::Overdue { remaining } => {
            format!("Prazo encerrado · faltam {}", m.whole(*remaining))
        }
        Pace::NoDeadline { recurring: Some(r) } => format!("Guarda {}/mês", m.whole(*r)),
        Pace::NoRecurring { needed } => {
            format!("Sem depósito mensal · precisa de {}/mês", m.whole(*needed))
        }
        Pace::OnTrack { recurring, needed } => format!(
            "No ritmo · guarda {}/mês, precisa de {}",
            m.whole(*recurring),
            m.whole(*needed)
        ),
        Pace::Behind { recurring, needed } => format!(
            "Abaixo do ritmo · precisa de {}/mês, guarda {}",
            m.whole(*needed),
            m.whole(*recurring)
        ),
    })
}

/// Uma linha do card Caixinhas.
#[derive(Clone, Debug, PartialEq)]
pub struct PotRow {
    pub id: String,
    pub name: String,
    pub icon: String,
    pub color: ReserveColor,
    pub balance_minor: i64,
    /// "R$ 2.350,00", ou a mascara.
    pub balance: String,
    pub goal_minor: Option<i64>,
    pub due_month: Option<String>,
    /// Preenchimento da barra (0..=1); `None` sem meta (sem barra).
    pub progress: Option<f32>,
    pub pace: Pace,
    /// `pace_label(pace)`; `None` = sem linha de ritmo.
    pub pace_label: Option<String>,
}

/// `derived_goal` e a meta de uma emergencia extra (as que nao viraram o card): ela entra aqui
/// com a meta derivada, sem prazo, `lifebuoy` e a cor do acento. Para caixinha, `None`. Meta
/// `<= 0` vale como sem meta: uma barra sobre zero nao diz nada e dividiria por zero.
pub fn pot_row(
    dataset: &Dataset,
    r: &Reserve,
    current: &str,
    derived_goal: Option<i64>,
    m: Money,
) -> PotRow {
    let balance = balance_until(dataset, &r.id, current);
    let (goal, due) = match r.kind {
        ReserveKind::Emergency => (derived_goal, None),
        ReserveKind::Goal => (r.goal_minor, r.due_month.clone()),
    };
    let goal = goal.filter(|g| *g > 0);
    let pace = pace(
        balance,
        goal,
        due.as_deref(),
        r.recurring_amount_minor,
        current,
    );
    PotRow {
        id: r.id.clone(),
        name: r.name.clone(),
        icon: reserve_icon(r).to_string(),
        color: reserve_color(r),
        balance_minor: balance,
        balance: m.brl(balance),
        goal_minor: goal,
        progress: goal.map(|g| (balance as f64 / g as f64).clamp(0.0, 1.0) as f32),
        pace_label: pace_label(&pace, m),
        pace,
        due_month: due,
    }
}

/// Linhas mostradas em "Movimentações".
pub const MOVEMENT_ROWS: usize = 8;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MovementRow {
    pub id: String,
    pub occurred_on: String,
    /// A da linha, ou "Guardado" / "Retirado".
    pub description: String,
    pub kind: MovementKind,
    pub amount_minor: i64,
    /// "+R$ 200,00" no deposito, "−R$ 200,00" na retirada, ou a mascara.
    pub amount: String,
    pub reserve_name: String,
    pub reserve_color: ReserveColor,
    pub author: Option<RowAuthor>,
    pub recurring: bool,
    /// Retirada cujo `expenseId` aponta para um lancamento vivo: o chip "Virou despesa". A
    /// despesa ja e um lancamento comum e ja soma; isto e so o rotulo.
    pub became_expense: bool,
}

/// As `MOVEMENT_ROWS` mais recentes da janela (data desc, id desc, a ordem de `sort_desc`) e o
/// total da janela.
pub fn movements(dataset: &Dataset, months: &[String], money: Money) -> (Vec<MovementRow>, usize) {
    let mut items: Vec<&ReserveMovement> = dataset
        .alive_reserve_movements()
        .filter(|m| months.contains(&month_of(&m.occurred_on)))
        .collect();
    let total = items.len();
    items.sort_by(|a, b| {
        b.occurred_on
            .cmp(&a.occurred_on)
            .then_with(|| b.id.cmp(&a.id))
    });
    let rows = items
        .into_iter()
        .take(MOVEMENT_ROWS)
        .filter_map(|m| {
            // `alive_reserve_movements` ja garante a reserva viva.
            let r = dataset.reserves.get(&m.reserve_id)?;
            Some(MovementRow {
                id: m.id.clone(),
                occurred_on: m.occurred_on.clone(),
                description: m.description.clone().unwrap_or_else(|| {
                    match m.kind {
                        MovementKind::Deposit => "Guardado",
                        MovementKind::Withdrawal => "Retirado",
                    }
                    .to_string()
                }),
                kind: m.kind,
                amount_minor: m.amount_minor,
                amount: match m.kind {
                    MovementKind::Deposit => money.plus(m.amount_minor),
                    MovementKind::Withdrawal => money.minus(m.amount_minor),
                },
                reserve_name: r.name.clone(),
                reserve_color: reserve_color(r),
                author: dataset.find_user(m.user_id.as_deref()).map(|u| RowAuthor {
                    id: u.id.clone(),
                    name: u.name.clone(),
                    color: u.color.clone(),
                }),
                recurring: m.recurring,
                // So rotulo: a retirada continua nao sendo receita e a despesa ja esta em
                // `aggregate::totals` como lancamento comum, entao nao ha dedupe a fazer em
                // nenhuma soma. Sem filtro por `kind`: o contrato ja zera `expense_id` no
                // deposito.
                became_expense: m
                    .expense_id
                    .as_deref()
                    .is_some_and(|id| dataset.transactions.get(id).is_some_and(|t| !t.deleted)),
            })
        })
        .collect();
    (rows, total)
}

/// Movimentos vivos de `month`, de **qualquer** reserva, inclusive apagada ou ausente: o conjunto
/// de `savedInMonth` do app. Diferente de `alive_reserve_movements` (tela Reservas, decisao 13):
/// o dinheiro mudou de lugar de fato, e a retirada final gravada na exclusao e quem o devolve;
/// filtrar por reserva viva faria o mes antigo "ganhar" de volta o que foi guardado nela.
fn movements_in_month<'a>(
    dataset: &'a Dataset,
    month: &'a str,
) -> impl Iterator<Item = &'a ReserveMovement> + 'a {
    dataset
        .reserve_movements
        .values()
        .filter(move |m| !m.deleted && month_of(&m.occurred_on) == month)
}

/// `savedInMonth` do app: o liquido guardado no mes (depositos menos retiradas). E a linha "R$
/// 200 saíram das reservas neste mes" do Dashboard; a tela Reservas mantem
/// `ReserveTotals::saved_this_month_minor` (so depositos, so reservas vivas).
pub fn saved_in_month(dataset: &Dataset, month: &str) -> i64 {
    movements_in_month(dataset, month).fold(0i64, |acc, m| acc.saturating_add(signed(m)))
}

/// "Neste mes" do card de reserva: soma bruta de depositos e de retiradas do mes (o mesmo
/// conjunto de `saved_in_month`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MonthMovements {
    pub deposited_minor: i64,
    /// Positivo: a tela poe o menos.
    pub withdrawn_minor: i64,
    /// Quantos movimentos entraram em cada soma ("3 depósitos").
    pub deposit_count: usize,
    pub withdrawal_count: usize,
}

pub fn month_movements(dataset: &Dataset, month: &str) -> MonthMovements {
    sum_movements(movements_in_month(dataset, month))
}

/// Como `month_movements`, mas so de reservas vivas: o conjunto da lista "Movimentacoes do mes"
/// e do card Total da tela Reservas (decisao 13). Os cards "Guardado/Retirado em <mes>" dessa
/// tela usam este, para que a contagem ("N movimentacoes") bata com as linhas listadas; o card
/// do Dashboard continua em `month_movements` (o liquido de `savedInMonth`).
pub fn month_movements_alive(dataset: &Dataset, month: &str) -> MonthMovements {
    sum_movements(
        dataset
            .alive_reserve_movements()
            .filter(|m| month_of(&m.occurred_on) == month),
    )
}

fn sum_movements<'a>(items: impl Iterator<Item = &'a ReserveMovement>) -> MonthMovements {
    let mut out = MonthMovements::default();
    for m in items {
        match m.kind {
            MovementKind::Deposit => {
                out.deposited_minor = out.deposited_minor.saturating_add(m.amount_minor);
                out.deposit_count += 1;
            }
            MovementKind::Withdrawal => {
                out.withdrawn_minor = out.withdrawn_minor.saturating_add(m.amount_minor);
                out.withdrawal_count += 1;
            }
        }
    }
    out
}

/// "Proximo marco: 1 mes (R$ 2.500) · faltam R$ 2.150" (spec 2.2 e 7.14, inventada).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Milestone {
    /// Meses de custo do marco (1..=multiple).
    pub months: u8,
    pub target_minor: i64,
    pub missing_minor: i64,
}

/// `marco = min(floor(cobertura) + 1, multiple) x custo`; `faltam = marco - saldo`. Inteiro
/// (`saldo / custo`), nao a `coverage` em `f64`: o marco decide texto. No ultimo segmento o marco
/// e a propria meta. `None` sem custo, sem meta ou com a meta alcancada ("Meta alcançada").
pub fn next_milestone(view: &EmergencyView) -> Option<Milestone> {
    let cost = view
        .cost
        .as_ref()
        .map(|c| c.total_minor)
        .filter(|c| *c > 0)?;
    if view.goal_minor <= 0 || view.balance_minor >= view.goal_minor {
        return None;
    }
    let done = view.balance_minor.max(0) / cost;
    let months = done.saturating_add(1).min(i64::from(view.multiple));
    let target_minor = months.saturating_mul(cost);
    Some(Milestone {
        months: u8::try_from(months).unwrap_or(view.multiple),
        target_minor,
        missing_minor: target_minor.saturating_sub(view.balance_minor),
    })
}

#[cfg(test)]
mod grafite_tests {
    use serde_json::json;

    use super::*;
    use crate::dashboard::dataset::{RESERVE_MOVEMENTS, RESERVES};
    use crate::dashboard::periods::month_of;
    use crate::dashboard::{GRAFITE_TODAY, dataset_of, fixtures_grafite};

    fn emergency() -> EmergencyView {
        let ds = fixtures_grafite();
        let (r, _) = ordered(&ds);
        emergency_view(
            &ds,
            r.expect("emergencia"),
            &month_of(GRAFITE_TODAY),
            Money::SHOWN,
        )
    }

    #[test]
    fn sairam_das_reservas() {
        // 3.2: 10000 - 30000 = -20000 -> "R$ 200 saíram".
        assert_eq!(saved_in_month(&fixtures_grafite(), "2026-11"), -20_000);
    }

    #[test]
    fn neste_mes_guardado_e_retirado() {
        assert_eq!(
            month_movements(&fixtures_grafite(), "2026-11"),
            MonthMovements {
                deposited_minor: 10_000,
                withdrawn_minor: 30_000,
                deposit_count: 1,
                withdrawal_count: 1,
            }
        );
        assert_eq!(
            month_movements(&fixtures_grafite(), "2026-10"),
            MonthMovements {
                deposited_minor: 70_000,
                withdrawn_minor: 0,
                deposit_count: 2,
                withdrawal_count: 0,
            }
        );
    }

    #[test]
    fn saved_in_month_inclui_reserva_apagada() {
        let goal = json!({ "kind": "goal", "name": "X", "icon": "gift", "color": "rose" });
        let mv = |reserve: &str, amount: i64, on: &str| json!({ "reserveId": reserve, "amountMinor": amount, "occurredOn": on });
        let ds = dataset_of(vec![
            (RESERVES, "A", false, goal.clone()),
            (RESERVES, "B", true, goal),
            (
                RESERVE_MOVEMENTS,
                "m1",
                false,
                mv("A", 50_000, "2026-09-03"),
            ),
            (
                RESERVE_MOVEMENTS,
                "m2",
                false,
                mv("B", 20_000, "2026-09-05"),
            ),
            (
                RESERVE_MOVEMENTS,
                "m3",
                false,
                mv("A", -10_000, "2026-09-20"),
            ),
            (RESERVE_MOVEMENTS, "m4", true, mv("A", 99_999, "2026-09-21")),
            (
                RESERVE_MOVEMENTS,
                "m5",
                false,
                mv("A", 30_000, "2026-08-01"),
            ),
        ]);
        assert_eq!(saved_in_month(&ds, "2026-09"), 60_000);
        assert_eq!(saved_in_month(&ds, "2026-08"), 30_000);
        // A tela Reservas continua sem a reserva apagada (decisao 13).
        assert_eq!(
            totals(&ds, &["2026-09".to_string()]).saved_this_month_minor,
            50_000
        );
    }

    #[test]
    fn cobertura() {
        // 3.2: 35000 / 250000 = 0,14 -> "0,1"; segmento 1 = 0,14.
        let v = emergency();
        assert_eq!(v.balance_minor, 35_000);
        assert_eq!(v.coverage_label, "0,1");
        assert_eq!(v.segments.len(), 6);
        assert!((v.segments[0] - 0.14).abs() < 1e-6);
        assert_eq!(v.goal_minor, 1_500_000);
    }

    #[test]
    fn marco() {
        // 3.2: min(0 + 1, 6) x 250000; faltam 250000 - 35000.
        assert_eq!(
            next_milestone(&emergency()),
            Some(Milestone {
                months: 1,
                target_minor: 250_000,
                missing_minor: 215_000,
            })
        );
    }

    #[test]
    fn marco_no_ultimo_segmento_e_a_meta_e_some_com_a_meta_alcancada() {
        let mut v = emergency();
        v.balance_minor = 1_300_000;
        assert_eq!(
            next_milestone(&v),
            Some(Milestone {
                months: 6,
                target_minor: 1_500_000,
                missing_minor: 200_000,
            })
        );
        v.balance_minor = 1_500_000;
        assert_eq!(next_milestone(&v), None);
        v.balance_minor = -5_000;
        assert_eq!(next_milestone(&v).map(|m| m.missing_minor), Some(255_000));
        v.cost = None;
        assert_eq!(next_milestone(&v), None);
    }

    #[test]
    fn eta() {
        // 3.2: ceil((1500000 - 35000) / 55000) = 27; nov 2026 + 27 = fev 2029.
        assert_eq!(
            emergency().eta,
            EmergencyEta::Projected {
                month: "2029-02".into()
            }
        );
    }

    #[test]
    fn casamento() {
        // 3.2: div_ceil(135000, 12 x 100) x 100 = 11300 -> "~R$ 113/mês".
        let ds = fixtures_grafite();
        let (_, pots) = ordered(&ds);
        let row = pot_row(&ds, pots[0], &month_of(GRAFITE_TODAY), None, Money::SHOWN);
        assert_eq!(row.name, "Casamento");
        assert_eq!(row.balance_minor, 15_000);
        assert_eq!(row.pace, Pace::NoRecurring { needed: 11_300 });
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::dashboard::dataset::{RESERVE_MOVEMENTS, RESERVES, RawRow};
    use crate::dashboard::fixtures_with_reserves;
    use crate::dashboard::periods::month_window;

    pub(super) fn add_reserve(ds: &mut Dataset, id: &str, data: serde_json::Value) {
        let seq = ds.loaded_seq + 1;
        ds.apply([RawRow {
            table: RESERVES.into(),
            id: id.into(),
            deleted_at: None,
            seq,
            data: data.to_string(),
        }]);
    }

    pub(super) fn add_movement(ds: &mut Dataset, id: &str, data: serde_json::Value) {
        let seq = ds.loaded_seq + 1;
        ds.apply([RawRow {
            table: RESERVE_MOVEMENTS.into(),
            id: id.into(),
            deleted_at: None,
            seq,
            data: data.to_string(),
        }]);
    }

    fn months() -> Vec<String> {
        month_window("2026-09-24")
    }

    mod virou_despesa {
        use serde_json::{Value, json};

        use super::*;
        use crate::dashboard::aggregate::{in_month, totals as month_totals};
        use crate::dashboard::contract::Book;
        use crate::dashboard::dataset::TRANSACTIONS;
        use crate::dashboard::dataset_of;
        use crate::dashboard::recurrence::recurring_month;

        const M: &str = "2026-10";

        fn reserve() -> Value {
            json!({ "kind": "goal", "name": "Viagem", "icon": "plane", "color": "sky" })
        }

        fn mov(amount: i64, on: &str, expense_id: Option<&str>) -> Value {
            json!({
                "reserveId": "RV",
                "amountMinor": amount,
                "occurredOn": on,
                "description": null,
                "recurring": false,
                "expenseId": expense_id,
            })
        }

        fn tx(kind: &str, amount: i64, on: &str, description: &str) -> Value {
            json!({
                "kind": kind,
                "description": description,
                "amountMinor": amount,
                "occurredOn": on,
            })
        }

        /// `monthBalance` do app: saldo do mes menos o liquido guardado nas reservas.
        fn livre(ds: &Dataset) -> i64 {
            month_totals(in_month(ds, M)).balance_minor - saved_in_month(ds, M)
        }

        fn became(ds: &Dataset, id: &str) -> bool {
            let (rows, _) = movements(ds, &[M.to_string()], Money::SHOWN);
            rows.iter()
                .find(|r| r.id == id)
                .map(|r| r.became_expense)
                .expect("movimentacao na lista")
        }

        #[test]
        fn virou_despesa_com_lancamento_vivo_e_apagado() {
            let com = |tx_deleted: bool, expense_id: &str| {
                dataset_of(vec![
                    (RESERVES, "RV", false, reserve()),
                    (
                        RESERVE_MOVEMENTS,
                        "M1",
                        false,
                        mov(-20_000, "2026-10-11", Some(expense_id)),
                    ),
                    (
                        RESERVE_MOVEMENTS,
                        "M2",
                        false,
                        mov(50_000, "2026-10-10", Some("TX")),
                    ),
                    (
                        TRANSACTIONS,
                        "TX",
                        tx_deleted,
                        tx("expense", 20_000, "2026-10-11", "Retirada de Viagem"),
                    ),
                ])
            };
            assert!(became(&com(false, "TX"), "M1"));
            assert!(!became(&com(true, "TX"), "M1"));
            assert!(!became(&com(false, "NAOEXISTE"), "M1"));
            // Deposito nunca: o contrato zera o `expenseId` dele.
            assert!(!became(&com(false, "TX"), "M2"));
        }

        fn base() -> Vec<(&'static str, &'static str, bool, Value)> {
            vec![
                (
                    TRANSACTIONS,
                    "SAL",
                    false,
                    tx("income", 300_000, "2026-10-01", "Salario"),
                ),
                (RESERVES, "RV", false, reserve()),
                (
                    RESERVE_MOVEMENTS,
                    "M0",
                    false,
                    mov(50_000, "2026-10-10", None),
                ),
            ]
        }

        /// Numeros de `store-expense.test.ts` do app: retirar 200 de uma caixinha e lancar
        /// como despesa nao muda o dinheiro livre do mes; so a despesa cresce.
        #[test]
        fn oraculo_retirada_com_despesa_igual_ao_app() {
            let antes = dataset_of(base());
            let mut rows = base();
            rows.push((
                RESERVE_MOVEMENTS,
                "M1",
                false,
                mov(-20_000, "2026-10-11", Some("TX")),
            ));
            rows.push((
                TRANSACTIONS,
                "TX",
                false,
                tx("expense", 20_000, "2026-10-11", "Retirada de Viagem"),
            ));
            let depois = dataset_of(rows);
            assert_eq!(livre(&antes), 250_000);
            assert_eq!(livre(&depois), livre(&antes));
            assert_eq!(
                month_totals(in_month(&depois, M)).expense_minor,
                month_totals(in_month(&antes, M)).expense_minor + 20_000
            );
            assert_eq!(month_totals(in_month(&depois, M)).income_minor, 300_000);
            assert_eq!(balance_until(&depois, "RV", M), 30_000);
            assert_eq!(recurring_month(&depois, M), recurring_month(&antes, M));
            assert!(became(&depois, "M1"));
        }

        /// O chip le o dataset ja filtrado pela conta: o lancamento de outra conta nao esta la,
        /// como no estado filtrado do app, e a retirada pessoal fica sem o rotulo.
        #[test]
        fn lancamento_de_outra_conta_nao_mostra_o_chip() {
            let mut negocio = tx("expense", 20_000, "2026-10-11", "Retirada de Viagem");
            negocio["book"] = json!("business");
            let ds = dataset_of(vec![
                (RESERVES, "RV", false, reserve()),
                (
                    RESERVE_MOVEMENTS,
                    "M1",
                    false,
                    mov(-20_000, "2026-10-11", Some("TX")),
                ),
                (TRANSACTIONS, "TX", false, negocio),
            ]);
            assert!(became(&ds, "M1"));
            assert!(!became(&ds.for_book(Book::Personal), "M1"));
        }

        #[test]
        fn somas_de_reserva_nao_mudam_com_expense_id() {
            let com = |expense_id: Option<&str>| {
                let mut rows = base();
                rows.push((
                    RESERVE_MOVEMENTS,
                    "M1",
                    false,
                    mov(-20_000, "2026-10-11", expense_id),
                ));
                // A despesa `TX` existe nos dois datasets; so o `expenseId` da retirada muda.
                rows.push((
                    TRANSACTIONS,
                    "TX",
                    false,
                    tx("expense", 20_000, "2026-10-11", "Retirada de Viagem"),
                ));
                dataset_of(rows)
            };
            let (sem, com) = (com(None), com(Some("TX")));
            let window = [M.to_string()];
            assert_eq!(totals(&sem, &window), totals(&com, &window));
            assert_eq!(saved_in_month(&sem, M), saved_in_month(&com, M));
            assert_eq!(balance_until(&sem, "RV", M), balance_until(&com, "RV", M));
            assert!(became(&com, "M1") && !became(&sem, "M1"));
        }
    }

    fn ids<'a>(rs: impl IntoIterator<Item = &'a Reserve>) -> Vec<&'a str> {
        rs.into_iter().map(|r| r.id.as_str()).collect()
    }

    #[test]
    fn ordem_padrao() {
        let ds = fixtures_with_reserves();
        let (e, rest) = ordered(&ds);
        assert_eq!(e.map(|r| r.id.as_str()), Some("RE1"));
        assert_eq!(ids(rest), vec!["RP1", "RP2", "RP3", "RP4", "RP6"]);
        let empty = Dataset::default();
        let (e, rest) = ordered(&empty);
        assert!(e.is_none() && rest.is_empty());
    }

    #[test]
    fn duas_emergencias_a_de_menor_id_e_o_card() {
        let mut ds = fixtures_with_reserves();
        add_reserve(
            &mut ds,
            "RE0",
            json!({ "kind": "emergency", "name": "Outra", "icon": "x", "color": "slate" }),
        );
        let (e, rest) = ordered(&ds);
        assert_eq!(e.map(|r| r.id.as_str()), Some("RE0"));
        // A outra emergencia vai para a lista, por id como string: "RE1" < "RP1".
        assert_eq!(ids(rest), vec!["RE1", "RP1", "RP2", "RP3", "RP4", "RP6"]);
    }

    #[test]
    fn cor_e_icone() {
        let ds = fixtures_with_reserves();
        assert_eq!(reserve_color(&ds.reserves["RE1"]), ReserveColor::Accent);
        assert_eq!(
            reserve_color(&ds.reserves["RP1"]),
            ReserveColor::Token("sky".into())
        );
        assert_eq!(reserve_icon(&ds.reserves["RE1"]), "lifebuoy");
        assert_eq!(reserve_icon(&ds.reserves["RP1"]), "plane");
    }

    #[test]
    fn saldo_ate_o_mes() {
        let ds = fixtures_with_reserves();
        assert_eq!(balance_until(&ds, "RE1", "2026-07"), 50_000);
        assert_eq!(balance_until(&ds, "RE1", "2026-08"), 80_000);
        // Futuro (M06) e apagada (M07) fora.
        assert_eq!(balance_until(&ds, "RE1", "2026-09"), 230_000);
        assert_eq!(balance_until(&ds, "RP1", "2026-09"), 235_000);
        assert_eq!(balance_until(&ds, "RP5", "2026-09"), 0);
        assert_eq!(balance_until(&ds, "RX", "2026-09"), 0);
        assert_eq!(balance_until(&ds, "RE1", "2025-12"), 0);
    }

    #[test]
    fn series_na_ordem_padrao() {
        let ds = fixtures_with_reserves();
        let s = series(&ds, &months(), Money::SHOWN);
        assert_eq!(s.len(), 6);
        assert!(s.iter().all(|x| x.balances.len() == 12));
        assert_eq!(s[0].id, "RE1");
        assert_eq!(
            s[0].balances,
            vec![0, 0, 0, 0, 0, 0, 0, 0, 0, 50_000, 80_000, 230_000]
        );
        let per_month: Vec<i64> = (0..12)
            .map(|i| s.iter().map(|x| x.balances[i]).sum())
            .collect();
        assert_eq!(
            per_month,
            vec![
                0, 0, 0, 0, 0, 0, 0, 50_000, 60_000, 290_000, 370_000, 603_000
            ]
        );
    }

    #[test]
    fn teto_do_eixo() {
        assert_eq!(reserve_axis_top(0), 600_000);
        assert_eq!(reserve_axis_top(600_000), 600_000);
        assert_eq!(reserve_axis_top(600_001), 1_200_000);
        assert_eq!(reserve_axis_top(603_000), 1_200_000);
        assert_eq!(reserve_axis_top(2_400_000), 2_400_000);
    }

    #[test]
    fn totais_da_janela() {
        let ds = fixtures_with_reserves();
        let t = totals(&ds, &months());
        assert_eq!(t.total_minor, 603_000);
        assert_eq!(t.saved_this_month_minor, 238_000);
        assert_eq!(t.deposits_minor, 628_000);
        assert_eq!(t.withdrawals_minor, 25_000);
        assert_eq!(t.withdrawal_count, 2);
        assert_eq!(
            t.withdrawal_reserves,
            vec!["Reserva de emergência", "Viagem de julho"]
        );
    }

    #[test]
    fn saldo_de_caixinha_com_deposito_e_retirada() {
        // A retirada chega com sinal negativo do app e precisa SUBTRAIR do saldo;
        // antes do conserto do contrato o movimento caia fora e o saldo ficava errado.
        let mut ds = Dataset::default();
        add_reserve(
            &mut ds,
            "RG1",
            json!({ "kind": "goal", "name": "Viagem", "icon": "gift", "color": "rose",
                    "targetMinor": 100000, "deadline": null, "recurring": null }),
        );
        add_movement(
            &mut ds,
            "MG1",
            json!({ "reserveId": "RG1", "amountMinor": 50000, "occurredOn": "2026-09-05",
                    "userId": null, "description": null, "reason": null, "recurring": false }),
        );
        add_movement(
            &mut ds,
            "MG2",
            json!({ "reserveId": "RG1", "amountMinor": -15000, "occurredOn": "2026-09-10",
                    "userId": null, "description": null, "reason": "health", "recurring": false }),
        );
        assert_eq!(ds.ignored_total(), 0);
        assert_eq!(balance_until(&ds, "RG1", "2026-09"), 35_000);
        let t = totals(&ds, &months());
        assert_eq!(t.total_minor, 35_000);
        assert_eq!(t.deposits_minor, 50_000);
        assert_eq!(t.withdrawals_minor, 15_000);
        assert_eq!(t.withdrawal_count, 1);
        assert_eq!(t.saved_this_month_minor, 50_000);
        assert_eq!(t.withdrawal_reserves, vec!["Viagem"]);
        assert_eq!(
            pot_row(&ds, &ds.reserves["RG1"], "2026-09", None, Money::SHOWN).balance_minor,
            35_000
        );
    }

    #[test]
    fn nota_das_retiradas() {
        let ds = fixtures_with_reserves();
        assert_eq!(
            withdrawals_note(&totals(&ds, &months())),
            "2 retiradas de 2 reservas"
        );
        assert_eq!(
            withdrawals_note(&ReserveTotals::default()),
            "Nenhuma retirada"
        );
        let one = ReserveTotals {
            withdrawal_count: 1,
            withdrawal_reserves: vec!["Viagem de julho".into()],
            ..ReserveTotals::default()
        };
        assert_eq!(withdrawals_note(&one), "1 retirada, da Viagem de julho");
        let three = ReserveTotals {
            withdrawal_count: 3,
            withdrawal_reserves: vec!["Reserva de emergência".into()],
            ..ReserveTotals::default()
        };
        assert_eq!(
            withdrawals_note(&three),
            "3 retiradas, todas da Reserva de emergência"
        );
    }

    #[test]
    fn fatias_do_total() {
        let mut ds = fixtures_with_reserves();
        let s = shares(&ds, "2026-09");
        let got: Vec<(&str, i64)> = s.iter().map(|x| (x.id.as_str(), x.balance_minor)).collect();
        assert_eq!(
            got,
            vec![
                ("RE1", 230_000),
                ("RP1", 235_000),
                ("RP2", 40_000),
                ("RP3", 38_000),
                ("RP4", 10_000),
                ("RP6", 50_000)
            ]
        );
        // Zerada fica fora.
        add_movement(
            &mut ds,
            "MZ",
            json!({ "reserveId": "RP4", "amountMinor": -10000, "occurredOn": "2026-09-01" }),
        );
        assert_eq!(shares(&ds, "2026-09").len(), 5);
    }

    fn strings(ids: &[&str]) -> Vec<String> {
        ids.iter().map(|s| s.to_string()).collect()
    }

    /// Dataset so com lancamentos: `(id, kind, valor, data, categoria)`.
    fn with_transactions(rows: &[(&str, &str, i64, &str, &str)]) -> Dataset {
        use crate::dashboard::dataset::{CATEGORIES, TRANSACTIONS};
        let mut ds = Dataset::default();
        ds.apply([RawRow {
            table: CATEGORIES.into(),
            id: "C5".into(),
            deleted_at: Some("x".into()),
            seq: 1,
            data: json!({ "name": "Antiga", "color": "red", "icon": "tag" }).to_string(),
        }]);
        for (i, (id, kind, amount, on, category)) in rows.iter().enumerate() {
            ds.apply([RawRow {
                table: TRANSACTIONS.into(),
                id: (*id).into(),
                deleted_at: None,
                seq: 10 + i as i64,
                data: json!({
                    "kind": kind,
                    "description": "x",
                    "amountMinor": amount,
                    "occurredOn": on,
                    "categoryId": category
                })
                .to_string(),
            }]);
        }
        ds
    }

    #[test]
    fn divisoes_inteiras() {
        assert_eq!(div_round(360_000, 6), 60_000);
        assert_eq!(div_round(7, 2), 4);
        assert_eq!(div_round(5, 2), 3);
        assert_eq!(div_round(0, 6), 0);
        assert_eq!(div_round(1, 3), 0);
        assert_eq!(div_round(2, 3), 1);
        assert_eq!(div_ceil(265_000, 10), 26_500);
        assert_eq!(div_ceil(7, 2), 4);
        assert_eq!(div_ceil(6, 2), 3);
    }

    #[test]
    fn custo_essencial_da_fixture() {
        let ds = fixtures_with_reserves();
        let c = essential_cost(
            &ds,
            &strings(&["C1", "C2", "C3", "C9"]),
            "2026-09",
            Money::SHOWN,
        )
        .unwrap();
        assert_eq!(c.total_minor, 65_000);
        assert_eq!(c.months, 6);
        let got: Vec<(&str, i64)> = c
            .parts
            .iter()
            .map(|p| (p.category_id.as_str(), p.average_minor))
            .collect();
        assert_eq!(
            got,
            vec![("C2", 60_000), ("C1", 5_000), ("C9", 0), ("C3", 0)]
        );
        assert_eq!(c.parts[2].name, "Categoria removida");
        assert_eq!(c.parts[2].color, "slate");
        assert_eq!(c.parts[0].name, "Moradia");
        assert_eq!(c.parts[0].color, "amber");
    }

    #[test]
    fn total_arredonda_uma_vez_como_o_app() {
        let ds = with_transactions(&[
            ("T1", "expense", 15_000, "2026-07-05", "C1"),
            ("T2", "expense", 15_001, "2026-08-05", "C1"),
            ("T3", "expense", 15_000, "2026-07-06", "C2"),
            ("T4", "expense", 15_001, "2026-08-06", "C2"),
        ]);
        let c = essential_cost(&ds, &strings(&["C1", "C2"]), "2026-09", Money::SHOWN).unwrap();
        assert_eq!(c.months, 2);
        // round(60_002 / 2) = 30_001; somar as partes arredondadas daria 30_002.
        assert_eq!(c.total_minor, 30_001);
        assert!(c.parts.iter().all(|p| p.average_minor == 15_001));
    }

    #[test]
    fn denominador_e_meses_com_historico() {
        let ds = with_transactions(&[
            ("T1", "expense", 180_000, "2026-07-10", "C2"),
            ("T2", "expense", 180_000, "2026-08-10", "C2"),
        ]);
        let c = essential_cost(&ds, &strings(&["C2"]), "2026-09", Money::SHOWN).unwrap();
        assert_eq!(c.months, 2);
        assert_eq!(c.total_minor, 180_000);
    }

    #[test]
    fn categoria_apagada_conta_pelo_id() {
        let ds = with_transactions(&[("T1", "expense", 30_000, "2026-08-01", "C5")]);
        let c = essential_cost(&ds, &strings(&["C5"]), "2026-09", Money::SHOWN).unwrap();
        assert_eq!(c.months, 1);
        assert_eq!(c.total_minor, 30_000);
        assert_eq!(c.parts[0].name, "Categoria removida");
    }

    #[test]
    fn copia_fundida_e_padrao_sao_uma_parte_so() {
        let mut ds = with_transactions(&[
            ("T1", "expense", 30_000, "2026-08-01", "C6"),
            ("T2", "expense", 20_000, "2026-08-02", "C1"),
        ]);
        ds.apply([
            RawRow {
                table: crate::dashboard::dataset::CATEGORIES.into(),
                id: "C1".into(),
                deleted_at: None,
                seq: 100,
                data: json!({ "name": "Alimentação", "color": "orange", "icon": "utensils" })
                    .to_string(),
            },
            RawRow {
                table: crate::dashboard::dataset::CATEGORIES.into(),
                id: "C6".into(),
                deleted_at: Some("x".into()),
                seq: 101,
                data: json!({ "name": "Alimentação", "color": "red", "icon": "tag",
                    "mergedInto": "C1" })
                .to_string(),
            },
        ]);
        let c = essential_cost(&ds, &strings(&["C6", "C1"]), "2026-09", Money::SHOWN).unwrap();
        assert_eq!(c.parts.len(), 1);
        assert_eq!(c.parts[0].category_id, "C1");
        assert_eq!(c.parts[0].name, "Alimentação");
        assert_eq!(c.parts[0].color, "orange");
        assert_eq!(c.total_minor, 50_000);
        // So a copia na lista tambem pega os lancamentos do padrao.
        let c = essential_cost(&ds, &strings(&["C6"]), "2026-09", Money::SHOWN).unwrap();
        assert_eq!(c.total_minor, 50_000);
    }

    #[test]
    fn sem_historico_antes_do_mes_corrente() {
        let ds = with_transactions(&[("T1", "expense", 30_000, "2026-09-01", "C2")]);
        assert_eq!(
            essential_cost(&ds, &strings(&["C2"]), "2026-09", Money::SHOWN),
            None
        );
        assert_eq!(
            essential_cost(
                &Dataset::default(),
                &strings(&["C2"]),
                "2026-09",
                Money::SHOWN
            ),
            None
        );
    }

    #[test]
    fn lista_vazia_receita_e_mes_corrente() {
        let ds = fixtures_with_reserves();
        let c = essential_cost(&ds, &[], "2026-09", Money::SHOWN).unwrap();
        assert_eq!(c.total_minor, 0);
        assert!(c.parts.is_empty());
        // Receita na categoria essencial nao entra.
        let ds = with_transactions(&[
            ("T1", "expense", 60_000, "2026-08-01", "C2"),
            ("T2", "income", 900_000, "2026-08-02", "C2"),
        ]);
        let c = essential_cost(&ds, &strings(&["C2"]), "2026-09", Money::SHOWN).unwrap();
        assert_eq!(c.total_minor, 60_000);
        // Mes corrente fora da janela: o aluguel de setembro da fixture nao muda o total.
        let mut ds = fixtures_with_reserves();
        let before = essential_cost(&ds, &strings(&["C2"]), "2026-09", Money::SHOWN).unwrap();
        ds.apply([RawRow {
            table: crate::dashboard::dataset::TRANSACTIONS.into(),
            id: "TX".into(),
            deleted_at: None,
            seq: 999,
            data: json!({ "kind": "expense", "description": "x", "amountMinor": 77_777,
                "occurredOn": "2026-09-10", "categoryId": "C2" })
            .to_string(),
        }]);
        let after = essential_cost(&ds, &strings(&["C2"]), "2026-09", Money::SHOWN).unwrap();
        assert_eq!(before, after);
    }

    #[test]
    fn emergencia_da_fixture() {
        let ds = fixtures_with_reserves();
        let e = emergency_view(&ds, &ds.reserves["RE1"], "2026-09", Money::SHOWN);
        assert_eq!(e.balance_minor, 230_000);
        assert_eq!(e.multiple, 6);
        assert_eq!(e.goal_minor, 390_000);
        assert!((e.coverage.unwrap() - 3.538).abs() < 1e-3);
        assert_eq!(e.coverage_label, "3,5");
        // Piso: 230.000 / 390.000 = 58,97% (o app mostra 58%).
        assert_eq!(e.pct_label, "58% da meta");
        assert_eq!(e.remaining_label, "Faltam R$ 1.600,00 para a meta");
        let expected = [1.0, 1.0, 1.0, 0.538, 0.0, 0.0];
        assert_eq!(e.segments.len(), 6);
        for (got, want) in e.segments.iter().zip(expected) {
            assert!((got - want).abs() < 1e-3, "{got} {want}");
        }
        assert_eq!(
            e.eta,
            EmergencyEta::Projected {
                month: "2027-01".into()
            }
        );
        assert_eq!(
            e.eta_label,
            "Guardando R$ 500 por mês, a meta fecha em jan 2027"
        );
    }

    fn emergency(multiple: serde_json::Value, recurring: serde_json::Value) -> serde_json::Value {
        json!({
            "kind": "emergency", "name": "Reserva", "icon": "x", "color": "slate",
            "multiple": multiple, "essentialCategoryIds": ["C1", "C2"],
            "recurring": if recurring.is_null() {
                serde_json::Value::Null
            } else {
                json!({ "amountMinor": recurring })
            }
        })
    }

    #[test]
    fn multiplo_nulo_vale_seis_e_tres_da_tres_segmentos() {
        let mut ds = fixtures_with_reserves();
        add_reserve(&mut ds, "RE1", emergency(json!(null), json!(50000)));
        let e = emergency_view(&ds, &ds.reserves["RE1"], "2026-09", Money::SHOWN);
        assert_eq!(e.segments.len(), 6);
        assert_eq!(e.goal_minor, 65_000 * 6);
        add_reserve(&mut ds, "RE1", emergency(json!(3), json!(50000)));
        let e = emergency_view(&ds, &ds.reserves["RE1"], "2026-09", Money::SHOWN);
        assert_eq!(e.segments.len(), 3);
        assert_eq!(e.goal_minor, 65_000 * 3);
    }

    #[test]
    fn meta_alcancada_e_sem_recorrencia() {
        let mut ds = fixtures_with_reserves();
        add_movement(
            &mut ds,
            "MX",
            json!({ "reserveId": "RE1", "amountMinor": 200000, "occurredOn": "2026-09-02" }),
        );
        let e = emergency_view(&ds, &ds.reserves["RE1"], "2026-09", Money::SHOWN);
        assert_eq!(e.eta, EmergencyEta::Reached);
        assert_eq!(e.eta_label, "Meta alcançada");
        assert_eq!(e.remaining_label, "Meta alcançada");
        // Percentual nao e limitado: o prototipo nao limita.
        assert_eq!(e.pct_label, "110% da meta");

        for recurring in [json!(null), json!(0), json!(-100)] {
            let mut ds = fixtures_with_reserves();
            add_reserve(&mut ds, "RE1", emergency(json!(6), recurring));
            let e = emergency_view(&ds, &ds.reserves["RE1"], "2026-09", Money::SHOWN);
            assert_eq!(e.eta, EmergencyEta::NoRecurring);
            assert_eq!(e.eta_label, "Sem depósito mensal programado");
        }
    }

    #[test]
    fn emergencia_sem_custo() {
        let mut ds = Dataset::default();
        add_reserve(&mut ds, "RE1", emergency(json!(6), json!(50000)));
        let e = emergency_view(&ds, &ds.reserves["RE1"], "2026-09", Money::SHOWN);
        assert_eq!(e.cost, None);
        assert_eq!(e.goal_minor, 0);
        assert_eq!(e.coverage_label, "—");
        assert_eq!(e.pct_label, "Sem meta");
        assert_eq!(
            e.remaining_label,
            "Sem custo essencial para calcular a meta"
        );
        assert_eq!(e.segments, vec![0.0; 6]);
        assert_eq!(e.eta, EmergencyEta::NoGoal);
        assert_eq!(e.eta_label, "Sem custo essencial para projetar a meta");
    }

    const NOW: &str = "2026-09";

    #[test]
    fn ritmo_em_reais_inteiros_como_o_app() {
        assert_eq!(
            pace(0, Some(265_010), Some("2027-07"), None, NOW),
            Pace::NoRecurring { needed: 26_600 }
        );
        assert_eq!(
            pace(0, Some(100_001), Some("2026-10"), Some(100_050), NOW),
            Pace::Behind {
                recurring: 100_050,
                needed: 100_100
            }
        );
        assert_eq!(
            pace(0, Some(100_001), Some("2026-10"), Some(100_100), NOW),
            Pace::OnTrack {
                recurring: 100_100,
                needed: 100_100
            }
        );
    }

    #[test]
    fn ritmo_nas_sete_variantes() {
        assert_eq!(
            pace(235_000, Some(500_000), Some("2027-07"), Some(30_000), NOW),
            Pace::OnTrack {
                recurring: 30_000,
                needed: 26_500
            }
        );
        assert_eq!(
            pace(40_000, Some(240_000), Some("2027-01"), Some(20_000), NOW),
            Pace::Behind {
                recurring: 20_000,
                needed: 50_000
            }
        );
        assert_eq!(
            pace(38_000, Some(80_000), Some("2026-12"), None, NOW),
            Pace::NoRecurring { needed: 14_000 }
        );
        assert_eq!(pace(10_000, None, None, None, NOW), Pace::NoGoal);
        assert_eq!(
            pace(50_000, Some(50_000), Some("2026-11"), Some(10_000), NOW),
            Pace::Reached
        );
        for due in ["2026-09", "2026-08"] {
            assert_eq!(
                pace(10_000, Some(50_000), Some(due), Some(10_000), NOW),
                Pace::Overdue { remaining: 40_000 }
            );
        }
        assert_eq!(
            pace(10_000, Some(50_000), None, Some(30_000), NOW),
            Pace::NoDeadline {
                recurring: Some(30_000)
            }
        );
        assert_eq!(
            pace(10_000, Some(50_000), None, None, NOW),
            Pace::NoDeadline { recurring: None }
        );
        // Igual ao necessario esta no ritmo; zero vale como ausente.
        assert_eq!(
            pace(0, Some(30_000), Some("2026-12"), Some(10_000), NOW),
            Pace::OnTrack {
                recurring: 10_000,
                needed: 10_000
            }
        );
        assert_eq!(
            pace(0, Some(30_000), Some("2026-12"), Some(0), NOW),
            Pace::NoRecurring { needed: 10_000 }
        );
    }

    #[test]
    fn textos_do_ritmo() {
        let label = |p: Pace| pace_label(&p, Money::SHOWN);
        assert_eq!(
            label(Pace::OnTrack {
                recurring: 30_000,
                needed: 26_500
            })
            .as_deref(),
            Some("No ritmo · guarda R$ 300/mês, precisa de R$ 265")
        );
        assert_eq!(
            label(Pace::Behind {
                recurring: 20_000,
                needed: 50_000
            })
            .as_deref(),
            Some("Abaixo do ritmo · precisa de R$ 500/mês, guarda R$ 200")
        );
        assert_eq!(
            label(Pace::NoRecurring { needed: 14_000 }).as_deref(),
            Some("Sem depósito mensal · precisa de R$ 140/mês")
        );
        assert_eq!(label(Pace::Reached).as_deref(), Some("Meta alcançada"));
        assert_eq!(
            label(Pace::Overdue { remaining: 40_000 }).as_deref(),
            Some("Prazo encerrado · faltam R$ 400")
        );
        assert_eq!(
            label(Pace::NoDeadline {
                recurring: Some(30_000)
            })
            .as_deref(),
            Some("Guarda R$ 300/mês")
        );
        assert_eq!(label(Pace::NoDeadline { recurring: None }), None);
        assert_eq!(label(Pace::NoGoal), None);
    }

    #[test]
    fn linhas_das_caixinhas() {
        let ds = fixtures_with_reserves();
        let row = |id: &str| pot_row(&ds, &ds.reserves[id], NOW, None, Money::SHOWN);
        let p1 = row("RP1");
        assert_eq!(p1.balance_minor, 235_000);
        assert!((p1.progress.unwrap() - 0.47).abs() < 1e-6);
        assert_eq!(p1.icon, "plane");
        assert_eq!(p1.color, ReserveColor::Token("sky".into()));
        let p4 = row("RP4");
        assert_eq!(p4.progress, None);
        assert_eq!(pace_label(&p4.pace, Money::SHOWN), None);
        let p6 = row("RP6");
        assert_eq!(p6.progress, Some(1.0));
        assert_eq!(
            pace_label(&p6.pace, Money::SHOWN).as_deref(),
            Some("Meta alcançada")
        );
    }

    #[test]
    fn caixinha_so_com_meta_ou_so_com_prazo() {
        let mut ds = fixtures_with_reserves();
        let pot = |goal: serde_json::Value, due: serde_json::Value| {
            json!({ "kind": "goal", "name": "X", "icon": "tag", "color": "teal",
                "targetMinor": goal, "deadline": due })
        };
        add_reserve(&mut ds, "RP7", pot(json!(30_000), json!(null)));
        add_reserve(&mut ds, "RP8", pot(json!(null), json!("2027-03")));
        let only_goal = pot_row(&ds, &ds.reserves["RP7"], NOW, None, Money::SHOWN);
        assert_eq!(only_goal.goal_minor, Some(30_000));
        assert_eq!(only_goal.due_month, None);
        assert_eq!(only_goal.progress, Some(0.0));
        let only_due = pot_row(&ds, &ds.reserves["RP8"], NOW, None, Money::SHOWN);
        assert_eq!(only_due.goal_minor, None);
        assert_eq!(only_due.due_month.as_deref(), Some("2027-03"));
        assert_eq!(only_due.progress, None);
    }

    #[test]
    fn emergencia_extra_como_caixinha() {
        let mut ds = fixtures_with_reserves();
        add_reserve(
            &mut ds,
            "RE9",
            json!({ "kind": "emergency", "name": "Outra", "icon": "x", "color": "slate",
                "essentialCategoryIds": ["C1", "C2"], "deadline": "2027-01", "targetMinor": 1 }),
        );
        let r = &ds.reserves["RE9"];
        let goal = emergency_goal(&ds, r, NOW);
        assert_eq!(goal, 390_000);
        let p = pot_row(&ds, r, NOW, Some(goal), Money::SHOWN);
        assert_eq!(p.goal_minor, Some(390_000));
        assert_eq!(p.icon, "lifebuoy");
        assert_eq!(p.color, ReserveColor::Accent);
        assert_eq!(p.due_month, None);
    }

    fn informed_json(
        cats: serde_json::Value,
        multiple: serde_json::Value,
        o: i64,
    ) -> serde_json::Value {
        json!({ "kind": "emergency", "name": "Reserva", "icon": "lifebuoy", "color": "violet",
            "targetMinor": null, "multiple": multiple, "essentialCategoryIds": cats,
            "essentialOverrideMinor": o, "deadline": null, "recurring": null })
    }

    #[test]
    fn emergencia_com_custo_informado_sem_lancamentos() {
        let mut ds = Dataset::default();
        add_reserve(&mut ds, "RE1", informed_json(json!([]), json!(3), 250_000));
        let e = emergency_view(&ds, &ds.reserves["RE1"], NOW, Money::SHOWN);
        assert_eq!(
            e.cost,
            Some(EssentialCost {
                total_minor: 250_000,
                total_label: "R$ 2.500/mês".into(),
                months: 0,
                parts: vec![],
                informed: true
            })
        );
        assert_eq!(e.goal_minor, 750_000);
        assert_eq!(e.pct_label, "0% da meta");
        assert!(e.remaining_label.starts_with("Faltam"));
        assert_eq!(emergency_goal(&ds, &ds.reserves["RE1"], NOW), 750_000);

        add_reserve(
            &mut ds,
            "RE1",
            informed_json(json!([]), json!(null), 250_000),
        );
        assert_eq!(emergency_goal(&ds, &ds.reserves["RE1"], NOW), 1_500_000);
    }

    #[test]
    fn meta_ao_lado_do_saldo_so_quando_existe() {
        let mut ds = Dataset::default();
        add_reserve(&mut ds, "RE1", informed_json(json!([]), json!(3), 250_000));
        let e = emergency_view(&ds, &ds.reserves["RE1"], NOW, Money::SHOWN);
        assert_eq!(e.goal_note.as_deref(), Some("de R$ 7.500,00"));
        let hidden = emergency_view(&ds, &ds.reserves["RE1"], NOW, Money::new(true));
        assert_eq!(hidden.goal_note.as_deref(), Some("de R$ •••••"));
        // Custo informado zero ou negativo e "sem base": meta 0, sem a nota (a pilula do
        // cabecalho ja diz "Sem meta").
        for o in [0, -5_000] {
            add_reserve(&mut ds, "RE1", informed_json(json!([]), json!(3), o));
            let e = emergency_view(&ds, &ds.reserves["RE1"], NOW, Money::SHOWN);
            assert!(e.goal_minor <= 0, "{o}");
            assert_eq!(e.goal_note, None, "{o}");
        }
    }

    #[test]
    fn rotulos_como_o_app() {
        assert_eq!(months_label(3.96), "3,9");
        assert_eq!(months_label(4.0), "4,0");
        assert_eq!(months_label(0.04), "0,0");
        assert_eq!(months_label(-1.2), "0,0");
        assert_eq!(months_label(12.0), "12,0");

        // Retirada maior que os depositos: saldo negativo cobre 0 meses, sem sinal.
        let mut ds = Dataset::default();
        add_reserve(&mut ds, "RE1", informed_json(json!([]), json!(3), 250_000));
        add_movement(
            &mut ds,
            "M1",
            json!({ "reserveId": "RE1", "amountMinor": -50_000, "occurredOn": "2026-09-02" }),
        );
        let e = emergency_view(&ds, &ds.reserves["RE1"], NOW, Money::SHOWN);
        assert!(e.balance_minor < 0);
        assert_eq!(e.coverage_label, "0,0");
        assert!(e.segments.iter().all(|s| *s == 0.0));
    }

    #[test]
    fn custo_informado_vence_o_calculado() {
        let mut ds = fixtures_with_reserves();
        add_reserve(
            &mut ds,
            "RE1",
            informed_json(json!(["C1", "C2"]), json!(6), 100_000),
        );
        let e = emergency_view(&ds, &ds.reserves["RE1"], NOW, Money::SHOWN);
        assert_eq!(e.goal_minor, 600_000);
        assert!(e.cost.is_some_and(|c| c.informed));
        assert_eq!(emergency_goal(&ds, &ds.reserves["RE1"], NOW), 600_000);

        add_reserve(
            &mut ds,
            "RE9",
            informed_json(json!(["C1", "C2"]), json!(6), 100_000),
        );
        let r = &ds.reserves["RE9"];
        let p = pot_row(&ds, r, NOW, Some(emergency_goal(&ds, r, NOW)), Money::SHOWN);
        assert_eq!(p.goal_minor, Some(600_000));
    }

    #[test]
    fn custo_informado_zero_ou_negativo_e_sem_meta() {
        for o in [0, -500] {
            let mut ds = fixtures_with_reserves();
            add_reserve(
                &mut ds,
                "RE1",
                informed_json(json!(["C1", "C2"]), json!(6), o),
            );
            let e = emergency_view(&ds, &ds.reserves["RE1"], NOW, Money::SHOWN);
            assert_eq!(e.cost, None);
            assert_eq!(e.goal_minor, 0);
            assert_eq!(e.pct_label, "Sem meta");
            assert_eq!(e.eta, EmergencyEta::NoGoal);
            assert_eq!(emergency_goal(&ds, &ds.reserves["RE1"], NOW), 0);
        }
    }

    #[test]
    fn lista_de_movimentacoes() {
        let ds = fixtures_with_reserves();
        let (rows, total) = movements(&ds, &months(), Money::SHOWN);
        assert_eq!(total, 15);
        let got: Vec<&str> = rows.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(
            got,
            vec!["M12", "M15", "M11", "M04", "M14", "M05", "M03", "M10"]
        );
        let m12 = &rows[0];
        assert_eq!(m12.kind, MovementKind::Withdrawal);
        assert_eq!(m12.reserve_name, "Viagem de julho");
        assert_eq!(m12.reserve_color, ReserveColor::Token("sky".into()));
        assert!(rows[3].recurring);
        assert!(!rows[5].recurring);
        assert_eq!(
            rows[6].author.as_ref().map(|a| a.name.as_str()),
            Some("Ana")
        );

        let early = vec!["2026-05".to_string(), "2026-06".to_string()];
        let (rows, total) = movements(&ds, &early, Money::SHOWN);
        assert_eq!(total, 2);
        let m16 = rows.iter().find(|m| m.id == "M16").unwrap();
        assert_eq!(m16.author, None);
        assert_eq!(m16.description, "Guardado");
    }

    #[test]
    fn retirada_sem_descricao() {
        let mut ds = fixtures_with_reserves();
        add_movement(
            &mut ds,
            "MZ",
            json!({ "reserveId": "RP1", "amountMinor": -100, "occurredOn": "2026-09-23" }),
        );
        let (rows, _) = movements(&ds, &months(), Money::SHOWN);
        assert_eq!(rows[0].id, "MZ");
        assert_eq!(rows[0].description, "Retirado");
    }
}
