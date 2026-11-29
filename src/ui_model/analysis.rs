//! Textos e decisoes puras da tela Analise, sem toolkit: a linha-resumo dos achados, a comparacao
//! de gasto contra referencia, o rodape das respostas, a previa do envio a nuvem e, acima de
//! tudo, a mascara de "Ocultar valores" (que precisa ser uma so para as duas interfaces: um
//! valor que vaza numa delas anula a promessa da outra).

use std::borrow::Cow;

use crate::advisor::{FigureValue, Finding, FindingKind, Severity};
use crate::assistant::prompt::OPENING_REQUEST;
use crate::assistant::prompt::Role;
use crate::assistant::settings::{ProviderChoice, Settings};
use crate::assistant::view::{ConversationSummary, MessageRole, MessageView, OpenConversation};
use crate::dashboard::money::{MASK, MASK_DIGITS, MINUS, group_thousands};
use crate::ui_model::app::{App, Msg};

/// A pergunta que a tela responde, no cabecalho fixo da casca.
pub const QUESTION: &str = "Onde dá para melhorar?";

/// Texto da sobreposicao; constante para um teste conferir que a quebra de linha no fonte nao
/// deixou espacos soltos no meio da frase.
pub const INTRO: &str = "Este é o texto exato que o assistente recebe: resumos e totais, sem \
lançamentos, descrições, nomes de pessoas, aparelhos ou formas de pagamento, nem datas \
exatas.";

/// "2 alertas, 3 atenções, 1 bom sinal. Calculado no seu PC." Grupo vazio nao entra: "0
/// alertas" chamaria atencao para o que nao existe.
pub fn summary_line(findings: &[Finding]) -> String {
    let count = |s: Severity| findings.iter().filter(|f| f.severity == s).count();
    let parts: Vec<String> = [
        (count(Severity::Alert), "alerta", "alertas"),
        (count(Severity::Attention), "atenção", "atenções"),
        (count(Severity::GoodSign), "bom sinal", "bons sinais"),
    ]
    .into_iter()
    .filter(|(n, ..)| *n > 0)
    .map(|(n, one, many)| format!("{n} {}", if n == 1 { one } else { many }))
    .collect();
    if parts.is_empty() {
        "Nada a apontar. Calculado no seu PC.".to_string()
    } else {
        format!("{}. Calculado no seu PC.", parts.join(", "))
    }
}

/// Titulo do grupo: plural, como na linha-resumo ("Alertas 2").
pub fn group_title(s: Severity) -> &'static str {
    match s {
        Severity::Alert => "Alertas",
        Severity::Attention => "Atenção",
        Severity::GoodSign => "Bons sinais",
    }
}

/// Gasto contra a referencia de um achado (spec 10: "barra de real contra normal"), lido das
/// cifras que ja vao ao envelope, sem mudar `Finding`. So os achados que comparam um gasto com
/// outro valor do mesmo tipo; os de taxa, meses ou previsao nao tem um par assim.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Comparison {
    pub real: i64,
    pub reference: i64,
    pub reference_label: &'static str,
}

/// A ordem das cifras nao e a mesma em toda regra (`advisor/rules.rs`): ritmo e categoria vem
/// `[gasto, normal]`, meta vem `[meta, gasto]`. Por isso o tipo decide, num lugar so.
pub fn comparison(f: &Finding) -> Option<Comparison> {
    let money = |i: usize| match f.figures.get(i)?.value {
        FigureValue::Money(v) => Some(v),
        _ => None,
    };
    let (real, reference, reference_label) = match f.kind {
        FindingKind::Pace | FindingKind::CategoryAboveNormal => (money(0)?, money(1)?, "Normal"),
        FindingKind::Budget => (money(1)?, money(0)?, "Meta"),
        _ => return None,
    };
    // Sem escala (os dois zero ou negativos) a barra nao diz nada.
    (real.max(reference) > 0).then_some(Comparison {
        real,
        reference,
        reference_label,
    })
}

/// "llama3.1:8b, local" sob o titulo do painel: onde o assistente roda agora.
pub fn assistant_status(settings: &Settings) -> String {
    match settings.provider {
        ProviderChoice::None => "Desligado".to_string(),
        ProviderChoice::Local => match settings.local.model.as_deref() {
            Some(m) if !m.is_empty() => format!("{m}, local"),
            _ => "Ollama, sem modelo".to_string(),
        },
        ProviderChoice::Cloud if !settings.cloud.enabled => "Nuvem desligada".to_string(),
        ProviderChoice::Cloud => format!("{}, nuvem", settings.cloud.model.trim()),
    }
}

pub fn tokens_label((tokens_in, tokens_out): (u32, u32)) -> String {
    format!(
        "{} → {} tokens",
        group_thousands(u64::from(tokens_in)),
        group_thousands(u64::from(tokens_out))
    )
}

/// Total do cabecalho. Sem nenhuma resposta que tenha informado uso (modelo local que nao manda
/// `usage`, ou conversa so com a abertura), "0 → 0" afirmaria um zero que ninguem mediu.
pub fn tokens_total_label(open: &OpenConversation) -> String {
    if open
        .messages
        .iter()
        .any(|m| m.tokens_in.is_some() || m.tokens_out.is_some())
    {
        tokens_label(open.tokens_total())
    } else {
        "—".to_string()
    }
}

/// A mascara do texto chegando (`plain_text` do parcial). O numero no fim pode estar pela
/// metade ("1500,0" vira "1500,00"; "5 " vira "5 mil"; "1 " vira "1 234,56"): incompleto, a
/// mascara nao o reconhece como dinheiro. Por isso o fim que ainda pode virar valor fica
/// escondido ate o texto seguir (`pending_number_start`).
pub fn mask_streaming(drawn: &str) -> String {
    let drawn = drawn.trim_end();
    match pending_number_start(drawn) {
        Some(cut) => mask_str(&drawn[..cut]),
        None => mask_str(drawn),
    }
}

/// Inicio do numero que encosta no fim de `text` e ainda pode crescer, se ha um. Andando de tras
/// para frente: um comeco de unidade ("m", "mi", "re"), espacos, e a sequencia de digitos,
/// separadores (".", ",", espaco de milhar) e marcas de Markdown ainda abertas ("**", "~~"),
/// com o sinal colado. Sem digito nessa sequencia nao ha numero pendente.
fn pending_number_start(text: &str) -> Option<usize> {
    let mut end = text.len();
    let word = text[..end]
        .char_indices()
        .rev()
        .take_while(|(_, c)| c.is_alphabetic())
        .last()
        .map(|(i, _)| i);
    if let Some(start) = word {
        let w = text[start..end].to_lowercase();
        let unit = MAGNITUDES
            .iter()
            .chain(UNITS.iter())
            .any(|u| u.starts_with(&w));
        let before = text[..start].chars().next_back();
        if unit && before.is_some_and(|c| c.is_whitespace() || c.is_ascii_digit()) {
            end = start;
        }
    }
    let end = text[..end].trim_end().len();
    let mut start = end;
    let mut digit = false;
    for (i, c) in text[..end].char_indices().rev() {
        let part = c.is_ascii_digit()
            || matches!(c, '.' | ',' | '*' | '_' | '~' | '`' | '\\')
            || thousands_space(text, i).is_some();
        if !part {
            break;
        }
        digit |= c.is_ascii_digit();
        start = i;
    }
    if !digit {
        return None;
    }
    // Comeca no primeiro digito ou marca, nao no espaco que separa da palavra anterior.
    start = end - text[start..end].trim_start().len();
    let head = strip_sign(&text[..start]);
    Some(head.len())
}

/// O texto que o Markdown desenharia, lido dos eventos do `pulldown-cmark` com as mesmas opcoes
/// da tela: texto e codigo (celulas de tabela inclusive), quebras e fim de bloco viram quebra de
/// linha, HTML some (a tela nao o desenha). E a reserva da tabela, que o desenho nao deixa ler: a
/// mascara roda sobre o texto ja interpretado, onde "1.~~234~~,56" ja e "1.234,56".
pub fn plain_text(content: &str) -> String {
    use pulldown_cmark::{Event, Options, Parser, TagEnd};
    let options =
        Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let mut out = String::new();
    for event in Parser::new_ext(content, options) {
        match event {
            Event::Text(t) | Event::Code(t) => out.push_str(&t),
            Event::SoftBreak | Event::HardBreak => out.push('\n'),
            Event::End(
                TagEnd::Paragraph
                | TagEnd::Heading(_)
                | TagEnd::Item
                | TagEnd::CodeBlock
                | TagEnd::TableRow
                | TagEnd::TableHead,
            ) => out.push('\n'),
            Event::End(TagEnd::TableCell) => out.push_str(" | "),
            _ => {}
        }
    }
    out
}

/// Rodape da resposta: local = "modelo · tokens"; nuvem = "tokens · selo e retencao · modelo",
/// com o modelo por ultimo para o selo de privacidade ficar junto do que ele qualifica.
/// Registro antigo, sem modelo, simplesmente nao o mostra.
pub fn reply_notes(m: &MessageView) -> Vec<String> {
    let mut notes = Vec::new();
    let model = m.model.as_deref().filter(|s| !s.is_empty());
    if let Some(model) = model
        && !m.sent_to_cloud
    {
        notes.push(model.to_string());
    }
    notes.push(match (m.tokens_in, m.tokens_out) {
        (Some(i), Some(o)) => tokens_label((i, o)),
        _ => "—".to_string(),
    });
    if m.interrupted {
        notes.push("interrompida".to_string());
    }
    if m.sent_to_cloud {
        notes.push(cloud_badge(m.deny_data_collection).to_string());
        if let Some(model) = model {
            notes.push(model.to_string());
        }
    }
    notes
}

/// Selo da resposta que passou pela nuvem, com a politica de retencao valendo no envio (spec 7).
/// `None` = registro sem a politica: so diz que foi a nuvem.
pub fn cloud_badge(deny_data_collection: Option<bool>) -> &'static str {
    match deny_data_collection {
        Some(true) => "enviado à nuvem · sem retenção",
        Some(false) => "enviado à nuvem · retenção permitida",
        None => "enviado à nuvem",
    }
}

pub const PREVIEW_TITLE: &str = "Enviar para a nuvem?";

/// O botao da previa diz para onde vai: "Enviar" sozinho nao diz que sai do computador.
pub const PREVIEW_SEND: &str = "Enviar ao OpenRouter";

pub const PREVIEW_INTRO: &str = "Este é o texto exato que vai para o OpenRouter: o resumo desta conta e a pergunta de abertura, além das instruções fixas do assistente. Só depois de você enviar é que algo sai do computador.";

/// Conversa que ja tinha mensagens (por exemplo, respondidas pelo modelo local antes de trocar
/// para a nuvem): elas vao junto, e a previa diz isso.
pub const PREVIEW_INTRO_EARLIER: &str = "Este é o texto exato que vai para o OpenRouter: o resumo desta conta e as mensagens anteriores desta conversa (só as últimas que cabem no pedido), além das instruções fixas do assistente. Só depois de você enviar é que algo sai do computador.";

/// A retencao da previa, a partir da politica configurada agora (e a que vale no envio).
pub fn retention_value(deny_data_collection: bool) -> &'static str {
    if deny_data_collection {
        "não permitida"
    } else {
        "permitida"
    }
}

/// Tudo que o dono dos dados autoriza ao aprovar: o envelope e as mensagens que vao no pedido.
/// Sai de `OpenConversation::payload`, a mesma montagem do envio (janela de turnos incluida),
/// para a previa nao poder divergir do que de fato sai. As regras fixas do assistente (sem
/// dado nenhum) so sao citadas na introducao.
pub fn preview_body(open: &OpenConversation) -> String {
    preview_text_with(open, str::to_string)
}

/// A montagem da previa, com `assistant` aplicado ao texto de cada resposta anterior.
pub fn preview_text_with(open: &OpenConversation, assistant: impl Fn(&str) -> String) -> String {
    let payload = open.payload();
    let mut out = open.envelope.clone();
    out.push_str("\n\n— Conversa —");
    for turn in payload.iter().skip(1) {
        out.push('\n');
        match turn.role {
            Role::Assistant => {
                out.push_str("Assistente: ");
                out.push_str(&assistant(&turn.content));
            }
            _ => {
                out.push_str("Você: ");
                out.push_str(&turn.content);
            }
        }
    }
    out
}

/// A introducao conforme haja mensagens anteriores alem da pergunta pendente.
pub fn preview_intro(open: &OpenConversation) -> &'static str {
    if open.payload().len() > 2 {
        PREVIEW_INTRO_EARLIER
    } else {
        PREVIEW_INTRO
    }
}

/// Rotulo do botao "Apagar todas" conforme esteja armado ou nao.
pub fn delete_all_label(armed: bool) -> &'static str {
    if armed {
        "Apagar todas? Clique de novo"
    } else {
        "Apagar todas"
    }
}

/// Espaco que ainda liga o numero ao que vem antes ou depois: qualquer espaco Unicode, menos a
/// quebra de linha. Sem isso "R$" no fim de uma linha comeria o numero da lista seguinte, e um
/// "3" no fim de uma linha leria "Real" da proxima como unidade.
fn same_line_space(c: char) -> bool {
    c.is_whitespace() && !matches!(c, '\n' | '\r')
}

/// Um numero lido por `scan_number`.
struct Number {
    /// Fim do numero (byte); termina sempre num digito.
    end: usize,
    /// Digitos da parte inteira, milhares incluidos.
    int_digits: usize,
    /// Tem separador de milhar ("1.500", "1 234").
    grouped: bool,
    /// Termina em virgula ou ponto com exatamente duas casas ("12,50", "15.90").
    cents: bool,
}

/// Espaco que separa milhar ("1 234,56"): o comum, o NBSP, o fino e o U+202F que alguns
/// formatadores usam. Devolve o tamanho em bytes.
fn thousands_space(s: &str, at: usize) -> Option<usize> {
    match s.get(at..)?.chars().next()? {
        c @ (' ' | '\u{a0}' | '\u{2009}' | '\u{202f}') => Some(c.len_utf8()),
        _ => None,
    }
}

/// Le o numero que comeca no digito `start`: parte inteira, grupos de milhar (ponto ou espaco
/// e exatamente 3 digitos, so se a primeira parte tem ate 3) e parte decimal (virgula ou ponto
/// seguido de digito). Separador sem digito depois nao entra: e pontuacao da frase.
fn scan_number(s: &str, start: usize) -> Number {
    let b = s.as_bytes();
    let digits = |from: usize| {
        b.get(from..)
            .map_or(0, |r| r.iter().take_while(|c| c.is_ascii_digit()).count())
    };
    let lead = digits(start);
    let mut end = start + lead;
    let mut int_digits = lead;
    let mut grouped = false;
    if lead <= 3 {
        loop {
            let sep = if b.get(end) == Some(&b'.') {
                Some(1)
            } else {
                thousands_space(s, end)
            };
            match sep {
                Some(n) if digits(end + n) == 3 => {
                    end += n + 3;
                    int_digits += 3;
                    grouped = true;
                }
                _ => break,
            }
        }
    }
    let mut cents = false;
    if matches!(b.get(end), Some(b',' | b'.')) {
        let frac = digits(end + 1);
        if frac > 0 {
            cents = frac == 2;
            end += 1 + frac;
        }
    }
    Number {
        end,
        int_digits,
        grouped,
        cents,
    }
}

/// A palavra logo depois de `at` (pulando espacos), em minusculas, e onde ela termina. Palavra
/// inteira: "5 kg" le "kg", e nao "k".
fn next_word(s: &str, at: usize) -> Option<(String, usize)> {
    let rest = s.get(at..)?;
    let start = at + (rest.len() - rest.trim_start_matches(same_line_space).len());
    let len: usize = s[start..]
        .chars()
        .take_while(|c| c.is_alphanumeric())
        .map(char::len_utf8)
        .sum();
    (len > 0).then(|| (s[start..start + len].to_lowercase(), start + len))
}

/// Ordem de grandeza depois do numero: some junto com ele.
const MAGNITUDES: [&str; 4] = ["mil", "milhão", "milhões", "k"];

/// Unidade depois do numero: faz dele dinheiro, mas fica na frase.
const UNITS: [&str; 2] = ["reais", "real"];

/// Fim da ordem de grandeza ("mil", "k") depois do numero que termina em `at`.
fn magnitude_end(s: &str, at: usize) -> Option<usize> {
    next_word(s, at).and_then(|(w, end)| MAGNITUDES.contains(&w.as_str()).then_some(end))
}

/// Fim do trecho a mascarar se o numero solto `n` tem cara de dinheiro; `None` para o resto
/// ("12,5%", "0,5 mês", "3 meses").
fn bare_money_end(s: &str, n: &Number) -> Option<usize> {
    if s[n.end..]
        .trim_start_matches(same_line_space)
        .starts_with('%')
    {
        return None;
    }
    if let Some(end) = magnitude_end(s, n.end) {
        return Some(end);
    }
    let unit = next_word(s, n.end).is_some_and(|(w, _)| UNITS.contains(&w.as_str()));
    (n.int_digits >= 3 || n.grouped || n.cents || unit).then_some(n.end)
}

/// Tira o sinal colado ao fim de `before` ("−" tipografico, "-" ou "+"), so quando ele nao
/// emenda numa palavra: "item-1.500" nao e sinal.
fn strip_sign(before: &str) -> &str {
    for sign in [MINUS, "-", "+"] {
        if let Some(rest) = before.strip_suffix(sign)
            && !rest.chars().next_back().is_some_and(char::is_alphanumeric)
        {
            return rest;
        }
    }
    before
}

/// Troca todo valor em dinheiro do texto pela mascara. Os achados trazem "R$ 1.234,56", mas a
/// resposta do modelo pode vir sem o "R$" ("1.500 reais", "5 mil", "1234.56"), entao ha duas
/// regras:
///
/// - "R$" seguido de numero (depois de qualquer espaco Unicode: NBSP, U+202F, tab) vira `MASK`.
///   O fim do numero sai de `scan_number`: um ponto ou virgula so pertence ao valor quando vem
///   um digito depois, senao "R$ 960,00." comeria o ponto final e "R$ 5 de R$ 9" comeria o
///   " de". "R$" sem digito depois (parte do nome de uma categoria, por ex.) fica literal.
/// - Numero solto com cara de dinheiro vira `MASK_DIGITS`: parte inteira de 3 ou mais digitos
///   ("1500", "1500,5", "1234.56"; um ano tambem cai aqui, e e aceito: vazar valor e pior),
///   milhar com ponto ou espaco ("1.500", "1 234,56"), duas casas ("12,50") ou unidade depois
///   ("3 reais", "5 mil", "1,5 mil", "5k"). Porcentagem ("12,5%", "150%"), meses ("0,5 mês"),
///   datas ("19 nov", "24/09") e numero pequeno ("3 meses") ficam.
///
/// A ordem de grandeza ("mil", "milhões", "k") some junto com o numero: "••••• mil" ainda diria
/// o tamanho do valor. "reais" fica, como o resto da frase.
///
/// O sinal colado ao valor ("−", "-" ou "+") sai junto: oculto nao mostra o sinal, como o
/// `signed_brl` do dashboard. O "~" de estimativa e a pontuacao em volta ficam.
pub fn mask_str(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut copied = 0;
    let mut i = 0;
    while i < b.len() {
        if s[i..].starts_with("R$") {
            let after = i + 2;
            let number = s.len() - s[after..].trim_start_matches(same_line_space).len();
            if b.get(number).is_some_and(u8::is_ascii_digit) {
                let n = scan_number(s, number);
                let end = magnitude_end(s, n.end).unwrap_or(n.end);
                out.push_str(strip_sign(&s[copied..i]));
                out.push_str(MASK);
                copied = end;
                i = end;
            } else {
                i = after;
            }
            continue;
        }
        if b[i].is_ascii_digit() {
            let word = s[..i]
                .chars()
                .next_back()
                .is_some_and(char::is_alphanumeric);
            let n = scan_number(s, i);
            let mut run_end = n.end;
            if !word && let Some(end) = bare_money_end(s, &n) {
                out.push_str(strip_sign(&s[copied..i]));
                out.push_str(MASK_DIGITS);
                copied = end;
                run_end = end;
            }
            // Pula o numero inteiro: recomecar no meio dele acharia "500,00" em "x1500,00".
            i = run_end.max(i + 1);
            continue;
        }
        i += s[i..].chars().next().map_or(1, char::len_utf8);
    }
    out.push_str(&s[copied..]);
    out
}

/// Aviso acima da previa com "Ocultar valores" ligado: a tela mascara, o envio nao.
pub const HIDDEN_VALUES_NOTE: &str =
    "Os valores estão ocultos na tela; o envio leva os valores reais.";

/// Abaixo desta largura util os dois paineis nao cabem (achados precisam de ~320 ao lado dos
/// 400 do assistente e do respiro): a tela vira o segmentado. A janela minima (1024) da 728.
pub const TWO_PANELS_MIN: f32 = 760.0;

/// Os dois paineis cabem lado a lado nesta largura util?
pub fn two_panels(content_width: f32) -> bool {
    content_width >= TWO_PANELS_MIN
}

// ---- Markdown da resposta, como blocos proprios ----

/// Trecho de texto com o estilo que a resposta do modelo pode ter. O que a interface nao desenha
/// (link, riscado, imagem) entra como texto simples: perder o enfeite e melhor que perder o texto.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Span {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub code: bool,
}

/// Um bloco da resposta. A lista e o que as interfaces desenham; quem confere a mascara e
/// `blocks_text`, que le exatamente o que sera desenhado.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReplyBlock {
    Heading {
        level: u8,
        spans: Vec<Span>,
    },
    Paragraph(Vec<Span>),
    CodeBlock(Vec<String>),
    List {
        first: Option<u64>,
        items: Vec<ListItem>,
    },
    Quote(Vec<ReplyBlock>),
    Rule,
    Table(Vec<Vec<Vec<Span>>>),
}

/// Item de lista. `task` e o estado da tarefa ("- [x]" e `Some(true)`, "- [ ]" e `Some(false)`);
/// `None` e item comum. Sem ele a interface nao distingue tarefa feita de item solto.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListItem {
    pub task: Option<bool>,
    pub blocks: Vec<ReplyBlock>,
}

type Events<'a> = std::iter::Peekable<pulldown_cmark::Parser<'a>>;

/// Interpreta o Markdown da resposta (as mesmas opcoes da mascara: tabela, riscado, tarefas).
pub fn parse_reply(content: &str) -> Vec<ReplyBlock> {
    use pulldown_cmark::{Options, Parser};
    let options =
        Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let mut events = Parser::new_ext(content, options).peekable();
    blocks(&mut events)
}

fn push_span(spans: &mut Vec<Span>, text: &str, bold: bool, italic: bool, code: bool) {
    if !text.is_empty() {
        spans.push(Span {
            text: text.to_string(),
            bold,
            italic,
            code,
        });
    }
}

/// Le eventos ate o fim do conteiner atual (o `End` que o fecha) ou do texto.
fn blocks(events: &mut Events<'_>) -> Vec<ReplyBlock> {
    use pulldown_cmark::{Event, Tag, TagEnd};
    let mut out = Vec::new();
    let mut spans: Vec<Span> = Vec::new();
    let (mut bold, mut italic) = (false, false);
    let mut heading: Option<u8> = None;
    // Item de lista "apertado" nao tem Paragraph: o texto vem solto, e fecha no proximo bloco.
    let flush = |spans: &mut Vec<Span>, heading: &mut Option<u8>, out: &mut Vec<ReplyBlock>| {
        if spans.is_empty() {
            *heading = None;
            return;
        }
        let taken = std::mem::take(spans);
        out.push(match heading.take() {
            Some(level) => ReplyBlock::Heading {
                level,
                spans: taken,
            },
            None => ReplyBlock::Paragraph(taken),
        });
    };
    while let Some(event) = events.next() {
        match event {
            Event::Text(t) => push_span(&mut spans, &t, bold, italic, false),
            Event::Code(t) => push_span(&mut spans, &t, bold, italic, true),
            Event::SoftBreak => push_span(&mut spans, " ", bold, italic, false),
            Event::HardBreak => push_span(&mut spans, "\n", bold, italic, false),
            Event::Start(Tag::Strong) => bold = true,
            Event::Start(Tag::Emphasis) => italic = true,
            Event::End(TagEnd::Strong) => bold = false,
            Event::End(TagEnd::Emphasis) => italic = false,
            Event::Start(Tag::Strikethrough | Tag::Link { .. } | Tag::Image { .. })
            | Event::End(TagEnd::Strikethrough | TagEnd::Link | TagEnd::Image) => {}
            Event::Start(Tag::Paragraph) | Event::End(TagEnd::Paragraph) => {
                flush(&mut spans, &mut heading, &mut out);
            }
            Event::Start(Tag::Heading { level, .. }) => {
                flush(&mut spans, &mut heading, &mut out);
                heading = Some(level as u8);
            }
            Event::End(TagEnd::Heading(_)) => flush(&mut spans, &mut heading, &mut out),
            Event::Start(Tag::CodeBlock(_)) => {
                flush(&mut spans, &mut heading, &mut out);
                let mut code = String::new();
                for e in events.by_ref() {
                    match e {
                        Event::Text(t) => code.push_str(&t),
                        Event::End(_) => break,
                        _ => {}
                    }
                }
                out.push(ReplyBlock::CodeBlock(
                    code.trim_end_matches('\n')
                        .split('\n')
                        .map(str::to_string)
                        .collect(),
                ));
            }
            Event::Start(Tag::List(first)) => {
                flush(&mut spans, &mut heading, &mut out);
                let mut items = Vec::new();
                while let Some(e) = events.next() {
                    match e {
                        Event::Start(Tag::Item) => {
                            // O marcador vem logo apos o `Start(Item)`, antes de qualquer texto.
                            // Em lista frouxa (itens separados por linha em branco) o marcador vem
                            // depois de `Start(Paragraph)`; consumi-lo e inocuo (so faz flush de
                            // spans vazios) e deixa o marcador visivel.
                            if matches!(events.peek(), Some(Event::Start(Tag::Paragraph))) {
                                events.next();
                            }
                            let task = match events.peek() {
                                Some(Event::TaskListMarker(done)) => Some(*done),
                                _ => None,
                            };
                            if task.is_some() {
                                events.next();
                            }
                            items.push(ListItem {
                                task,
                                blocks: blocks(events),
                            });
                        }
                        Event::End(_) => break,
                        _ => {}
                    }
                }
                out.push(ReplyBlock::List { first, items });
            }
            Event::Start(Tag::BlockQuote(_)) => {
                flush(&mut spans, &mut heading, &mut out);
                out.push(ReplyBlock::Quote(blocks(events)));
            }
            Event::Start(Tag::Table(_)) => {
                flush(&mut spans, &mut heading, &mut out);
                out.push(ReplyBlock::Table(table(events)));
            }
            Event::Rule => {
                flush(&mut spans, &mut heading, &mut out);
                out.push(ReplyBlock::Rule);
            }
            // Bloco HTML: a tela nao o desenha. Consome ate o fim dele, senao o `End` iria cair no
            // catch-all abaixo e fechar um conteiner que esta chamada nunca abriu.
            Event::Start(Tag::HtmlBlock) => {
                for e in events.by_ref() {
                    if matches!(e, Event::End(TagEnd::HtmlBlock)) {
                        break;
                    }
                }
            }
            // Fim do conteiner que esta chamada abriu.
            Event::End(_) => break,
            _ => {}
        }
    }
    flush(&mut spans, &mut heading, &mut out);
    out
}

/// Linhas e celulas da tabela, ate o `End(Table)`.
fn table(events: &mut Events<'_>) -> Vec<Vec<Vec<Span>>> {
    use pulldown_cmark::{Event, Tag, TagEnd};
    let mut rows: Vec<Vec<Vec<Span>>> = Vec::new();
    let mut row: Vec<Vec<Span>> = Vec::new();
    let mut cell: Option<Vec<Span>> = None;
    let (mut bold, mut italic) = (false, false);
    for event in events.by_ref() {
        match event {
            Event::Start(Tag::TableRow) => row = Vec::new(),
            Event::Start(Tag::TableCell) => cell = Some(Vec::new()),
            Event::Start(Tag::Strong) => bold = true,
            Event::Start(Tag::Emphasis) => italic = true,
            Event::End(TagEnd::Strong) => bold = false,
            Event::End(TagEnd::Emphasis) => italic = false,
            Event::Text(t) => {
                if let Some(c) = cell.as_mut() {
                    push_span(c, &t, bold, italic, false);
                }
            }
            Event::Code(t) => {
                if let Some(c) = cell.as_mut() {
                    push_span(c, &t, bold, italic, true);
                }
            }
            Event::End(TagEnd::TableCell) => row.push(cell.take().unwrap_or_default()),
            Event::End(TagEnd::TableRow | TagEnd::TableHead) => {
                if !row.is_empty() {
                    rows.push(std::mem::take(&mut row));
                }
            }
            Event::End(TagEnd::Table) => break,
            _ => {}
        }
    }
    rows
}

/// O texto que os blocos desenham, um por linha de bloco. `None` com tabela: a mascara nao
/// confere celulas (o desenho antigo nao as expunha), entao a resposta cai em texto puro.
pub fn blocks_text(blocks: &[ReplyBlock]) -> Option<String> {
    fn spans_text(spans: &[Span], out: &mut String) {
        for s in spans {
            out.push_str(&s.text);
        }
        out.push('\n');
    }
    fn walk(blocks: &[ReplyBlock], out: &mut String) -> Option<()> {
        for b in blocks {
            match b {
                ReplyBlock::Heading { spans, .. } | ReplyBlock::Paragraph(spans) => {
                    spans_text(spans, out);
                }
                ReplyBlock::CodeBlock(lines) => {
                    for l in lines {
                        out.push_str(l);
                        out.push('\n');
                    }
                }
                ReplyBlock::List { items, .. } => {
                    for item in items {
                        walk(&item.blocks, out)?;
                    }
                }
                ReplyBlock::Quote(inner) => walk(inner, out)?,
                ReplyBlock::Rule => {}
                ReplyBlock::Table(_) => return None,
            }
        }
        Some(())
    }
    let mut out = String::new();
    walk(blocks, &mut out)?;
    Some(out)
}

/// Como a resposta aparece: blocos, ou texto puro quando a mascara nao pode garantir os blocos.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReplyView {
    Blocks(Vec<ReplyBlock>),
    Plain(String),
}

/// Resposta pronta para desenhar e o que "Copiar" leva (com o olho ligado, o texto ja mascarado).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MaskedReply {
    pub shown: ReplyView,
    pub copy: String,
}

/// Mesma regra de seguranca da tela de hoje, sobre os blocos proprios: com "Ocultar valores" a
/// mascara roda no fonte **antes** do parse e o resultado e conferido **depois**: o texto
/// desenhado tem de ser exatamente a mascara do que o Markdown original desenharia. Isso pega o
/// que o parse remonta e a mascara do fonte nao ve ("1.**234**,56", "1\.234,56"); nesses casos, e
/// com tabela, sai o texto puro, mascarado depois de interpretado.
pub fn masked_reply(content: &str, hidden: bool) -> MaskedReply {
    if !hidden {
        return MaskedReply {
            shown: ReplyView::Blocks(parse_reply(content)),
            copy: content.to_string(),
        };
    }
    let raw = parse_reply(content);
    let masked = parse_reply(&mask_str(content));
    match (blocks_text(&raw), blocks_text(&masked)) {
        (Some(raw_text), Some(masked_text)) => {
            let expected = mask_str(&raw_text);
            let copy = expected.trim_end().to_string();
            if masked_text == expected {
                MaskedReply {
                    shown: ReplyView::Blocks(masked),
                    copy,
                }
            } else {
                MaskedReply {
                    shown: ReplyView::Plain(copy.clone()),
                    copy,
                }
            }
        }
        _ => {
            let plain = mask_str(&plain_text(content)).trim_end().to_string();
            MaskedReply {
                shown: ReplyView::Plain(plain.clone()),
                copy: plain,
            }
        }
    }
}

// ---- a conversa aberta, lida do estado da janela ----

/// A conversa aberta, so se for da conta que a tela mostra: com a outra conta aberta ela falaria
/// de numeros que nao estao na tela.
pub fn open_conversation(app: &App) -> Option<&OpenConversation> {
    app.snapshot
        .assistant
        .open
        .as_ref()
        .filter(|c| c.book == app.book && !app.conversation_hidden(&c.id))
}

/// Os dados da conta mudaram desde que a conversa comecou (spec 3): o envelope guardado nela
/// difere do de agora. Comparar o texto (e nao o ponteiro do `Arc` do dataset) faz valer
/// tambem para conversa reaberta do historico e ignora sync que nao mexeu nesta conta.
pub fn data_changed(app: &App) -> bool {
    open_conversation(app).is_some_and(|c| c.envelope != app.envelope_now)
}

/// Conversas da conta que a tela mostra (cada uma e presa a uma conta).
pub fn conversations_of_book(app: &App) -> Vec<&ConversationSummary> {
    app.snapshot
        .assistant
        .conversations
        .iter()
        .filter(|c| c.book == app.book && !app.conversation_hidden(&c.id))
        .collect()
}

/// "Cancelar" na previa da nuvem. So apaga a conversa que e exatamente a abertura automatica
/// recem-criada (uma pergunta, a `OPENING_REQUEST`) e sem nada chegando: nada nunca foi enviado
/// e guarda-la deixaria lixo no historico. Qualquer outra (reaberta do historico com erro, com
/// resposta, com pergunta da pessoa, ou com uma resposta local ainda chegando) tem o que
/// guardar: o "Cancelar" so fecha a previa. Esc e o scrim nunca apagam (`ClosePreview`).
pub fn cancel_preview_message(open: &OpenConversation, busy: bool) -> Option<Msg> {
    let only_opening = matches!(
        open.messages.as_slice(),
        [m] if m.role == MessageRole::User && m.content == OPENING_REQUEST
    );
    (only_opening && !busy).then(|| Msg::DeleteConversation(open.id.clone()))
}

/// A conversa da previa aberta: so enquanto ela for a aberta e esperar aprovacao. A previa e
/// presa ao id, entao nunca mostra (nem aprova) outra conversa.
pub fn shown_consent(app: &App) -> Option<&OpenConversation> {
    let id = app.consent_preview.as_deref()?;
    awaiting_cloud_consent(app).filter(|o| o.id == id)
}

/// A conversa aberta que ainda espera a previa da nuvem ser aprovada: o destino e a nuvem e
/// nada saiu dela. Enquanto isso a tela mostra a previa no lugar do campo de pergunta.
///
/// Com resposta chegando (`busy`) nao espera nada: e o modelo local respondendo antes da troca
/// para a nuvem, e a previa (com o "Cancelar" que apaga) nao pode cair por cima disso.
pub fn awaiting_cloud_consent(app: &App) -> Option<&OpenConversation> {
    open_conversation(app).filter(|o| {
        o.needs_cloud_consent
            && !app.snapshot.assistant.busy
            && app
                .snapshot
                .assistant
                .settings
                .destination()
                .is_some_and(|d| d.is_cloud())
    })
}

pub fn hidden_values_note(app: &App) -> Option<&'static str> {
    app.hide_values.then_some(HIDDEN_VALUES_NOTE)
}

/// O envelope da conversa como aparece na previa: o da propria conversa (e o que de fato vai),
/// com a mascara de "Ocultar valores" so na tela. Com o olho desligado e o texto exato do envio.
/// Com ele ligado, as respostas anteriores do assistente passam antes por `plain_text`: sao
/// Markdown, e "R$ **1500**" ou "R\$ 1.500" so viram dinheiro que a mascara reconhece depois de
/// interpretados.
pub fn preview_shown(app: &App, open: &OpenConversation) -> String {
    if !app.hide_values {
        return preview_body(open);
    }
    mask_str(&preview_text_with(open, |turn| {
        plain_text(turn).trim_end().to_string()
    }))
}

/// O texto da prévia como aparece na tela: com "Ocultar valores" ligado cada R$ vira a máscara
/// (quem esconde os valores não os quer à vista nem aqui). O que SAI para o assistente é
/// sempre `App::current_envelope`, sem máscara; a máscara é só de quem olha.
pub fn preview_text(app: &App) -> Option<Cow<'_, str>> {
    app.envelope_preview.as_deref().map(|s| mask(app, s))
}

/// "Ocultar valores": os textos dos achados trazem o dinheiro ja formatado ("R$ 1.234,56"),
/// entao a tela troca cada valor pela mascara em vez de formatar de novo. Sem isto o numero
/// vazaria por cima do botao de ocultar.
pub fn mask<'a>(app: &App, s: &'a str) -> Cow<'a, str> {
    if app.hide_values {
        Cow::Owned(mask_str(s))
    } else {
        Cow::Borrowed(s)
    }
}

// ---- painel de achados (Tarefa 29) ----

/// Filtro do segmentado do painel de achados. Fica no modelo (e nao no toolkit) para trocar de
/// tela e voltar nao esquecer o que a pessoa estava olhando.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FindingFilter {
    #[default]
    All,
    Only(Severity),
}

/// A ordem do segmentado do design: Todos, Alertas, Atenção, Bons sinais.
pub const FILTERS: [FindingFilter; 4] = [
    FindingFilter::All,
    FindingFilter::Only(Severity::Alert),
    FindingFilter::Only(Severity::Attention),
    FindingFilter::Only(Severity::GoodSign),
];

impl FindingFilter {
    /// Rotulo do botao, sem a contagem ("Atenção", e nao "Atenções": e o do design).
    pub fn label(self) -> &'static str {
        match self {
            FindingFilter::All => "Todos",
            FindingFilter::Only(Severity::Alert) => "Alertas",
            FindingFilter::Only(Severity::Attention) => "Atenção",
            FindingFilter::Only(Severity::GoodSign) => "Bons sinais",
        }
    }

    pub fn admits(self, s: Severity) -> bool {
        match self {
            FindingFilter::All => true,
            FindingFilter::Only(only) => only == s,
        }
    }
}

/// Quantos achados cada botao do filtro traz: a contagem e sempre do conjunto inteiro, nao do
/// que o filtro atual deixa a vista, senao trocar de filtro mudaria os numeros dos outros.
pub fn filter_count(findings: &[Finding], filter: FindingFilter) -> usize {
    findings
        .iter()
        .filter(|f| filter.admits(f.severity))
        .count()
}

/// Um grupo da lista: a gravidade e os achados dela com o indice **na lista inteira** (e esse o
/// indice que `Msg::AskAboutFinding` carrega; o da lista filtrada mudaria a cada filtro).
pub struct FindingGroup<'a> {
    pub severity: Severity,
    pub items: Vec<(usize, &'a Finding)>,
}

/// Achados agrupados por gravidade, na ordem de `Severity` (alerta primeiro), sem grupo vazio.
/// Dentro do grupo vale a ordem de `advisor::analyze` (impacto).
pub fn grouped(findings: &[Finding], filter: FindingFilter) -> Vec<FindingGroup<'_>> {
    [Severity::Alert, Severity::Attention, Severity::GoodSign]
        .into_iter()
        .filter(|s| filter.admits(*s))
        .map(|severity| FindingGroup {
            severity,
            items: findings
                .iter()
                .enumerate()
                .filter(|(_, f)| f.severity == severity)
                .collect(),
        })
        .filter(|g| !g.items.is_empty())
        .collect()
}

/// Para onde o link do achado leva (spec 6.4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Destination {
    pub screen: crate::ui_model::app::Screen,
    /// "Ver em Lançamentos".
    pub label: &'static str,
}

/// Destino por tipo de achado. Sem `match _`: um tipo novo precisa decidir aonde vai, e nao
/// cair num destino qualquer sem ninguem notar. Metas e categorias vao a Lancamentos; o que fala
/// do mes inteiro, de faturas e de previsao, ao Dashboard; reserva, a Reservas.
///
/// Adiado (spec 6.4): Budget e CategoryAboveNormal deveriam chegar com o filtro da categoria
/// aplicado (`Msg::PickCategory`), mas `Finding` so leva o titulo em texto, sem a chave da
/// categoria; extrair do titulo seria fragil. Precisa de um campo novo em `advisor::Finding`.
pub fn destination(kind: FindingKind) -> Destination {
    use crate::ui_model::app::Screen;
    let (screen, label) = match kind {
        FindingKind::Budget | FindingKind::CategoryAboveNormal | FindingKind::FixedWeight => {
            (Screen::Transactions, "Ver em Lançamentos")
        }
        FindingKind::Pace
        | FindingKind::Forecast
        | FindingKind::SavingsRate
        | FindingKind::NextMonthCommitted
        | FindingKind::Invoices => (Screen::Dashboard, "Ver no Dashboard"),
        FindingKind::Emergency => (Screen::Reserves, "Ver em Reservas"),
    };
    Destination { screen, label }
}

/// "Achados de novembro": o mes do `analyze` (sempre o de hoje; as setas do seletor ficam
/// desabilitadas na Analise, presuncao 6 da spec).
pub fn findings_title(month: &str) -> String {
    format!(
        "Achados de {}",
        crate::dashboard::periods::month_long(month).to_lowercase()
    )
}

/// "Calculado neste computador às 15:29": a hora do ultimo recalculo. Sem ela (o modelo ainda
/// nao calculou) a frase perde a hora em vez de inventar uma.
pub fn calculated_line(at: Option<time::OffsetDateTime>, offset: time::UtcOffset) -> String {
    match at {
        Some(t) => format!(
            "Calculado neste computador às {}",
            crate::ui_model::time::format_time(t, offset)
        ),
        None => "Calculado neste computador".to_string(),
    }
}

/// "Comece por": perguntas fixas, texto de interface. Genericas de proposito: o design cita
/// categorias e metas fixas (Lazer, Transporte, trocar o carro), que seriam falsas para outros
/// dados. Nao vao ao envelope: so viram mensagem
/// quando a pessoa clica e a previa (se for a nuvem) as mostra.
pub const STARTERS: [&str; 3] = [
    "Onde posso economizar mais neste mês?",
    "O que está pesando mais nas minhas contas?",
    "Resuma o mês em 3 frases",
];

/// A pergunta pronta de "Perguntar ao assistente". Usa so o titulo do achado, que ja vai no
/// envelope: nada de valor ou nome que o envelope nao leve.
pub fn ask_question(f: &Finding) -> String {
    format!(
        "Explique este achado e o que posso fazer a respeito: {}",
        f.title
    )
}

/// Intervalos (em bytes) dos valores em dinheiro de uma frase de achado, para o destaque do design
/// ("R$ 864,95" em peso 600). Le o texto **ja mascarado**: com "Ocultar valores" o destaque cai
/// na mascara, nunca num numero que a mascara tenha deixado passar.
pub fn value_ranges(text: &str) -> Vec<std::ops::Range<usize>> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < text.len() {
        let rest = &text[i..];
        if rest.starts_with(MASK) {
            out.push(i..i + MASK.len());
            i += MASK.len();
        } else if let Some(after) = rest.strip_prefix("R$") {
            let spaces = after.len() - after.trim_start_matches([' ', '\u{a0}']).len();
            let tail = &after[spaces..];
            let digits = tail
                .find(|c: char| !(c.is_ascii_digit() || c == '.' || c == ','))
                .unwrap_or(tail.len());
            // "R$" sem numero depois nao e valor.
            if digits == 0 {
                i += 2;
                continue;
            }
            // O ponto ou a virgula de fim de frase nao pertence ao numero.
            let trimmed = tail[..digits].trim_end_matches(['.', ',']).len();
            let end = i + 2 + spaces + trimmed;
            out.push(i..end);
            i = end.max(i + 2);
        } else {
            i += rest.chars().next().map_or(1, char::len_utf8);
        }
    }
    out
}

/// Mensagem do painel quando o filtro nao deixa nenhum achado a vista.
pub const EMPTY_FILTER: &str = "Nenhum achado neste filtro.";

// ---- painel do assistente (Tarefa 30) ----

/// Assistente desligado (ou nuvem desligada): nao ha para onde enviar. O painel mostra o estado
/// "Assistente desligado" em vez de um "Conversar" que so abriria a configuracao.
pub fn assistant_off(settings: &Settings) -> bool {
    settings.destination().is_none()
}

pub const OFF_TITLE: &str = "Assistente desligado";
pub const OFF_TEXT: &str = "Para conversar sobre os achados, configure um provedor em Ajustes. Enquanto isso, nada sai deste computador.";
pub const IDLE_TEXT: &str = "Converse sobre os achados deste mês. O assistente recebe só resumos e totais, e só quando você envia uma mensagem.";
pub const SAVED_NOTE: &str = "As conversas ficam salvas só neste computador.";
pub const AWAITING_TEXT: &str =
    "Nada saiu ainda. Veja o que vai para o OpenRouter antes de enviar.";
pub const INTERRUPTED_LABEL: &str = "Resposta interrompida";
pub const WRITING_LABEL: &str = "Escrevendo…";
pub const COMPOSER_PLACEHOLDER: &str = "Pergunte sobre os achados…";

/// Nome do provedor que responde, para os textos de erro e de aviso.
pub fn provider_name(settings: &Settings) -> &'static str {
    match settings.provider {
        ProviderChoice::Cloud => "OpenRouter",
        _ => "Ollama",
    }
}

/// Modelo e onde roda, separados para o painel parado (modelo em mono, "onde" num chip):
/// ("deepseek/deepseek-v4.1-flash", "nuvem · OpenRouter"). `None` com o assistente desligado ou
/// sem modelo escolhido.
pub fn assistant_parts(settings: &Settings) -> Option<(String, String)> {
    let model = settings.model().filter(|m| !m.is_empty())?;
    let place = match settings.provider {
        ProviderChoice::None => return None,
        ProviderChoice::Local => "local · Ollama".to_string(),
        ProviderChoice::Cloud if !settings.cloud.enabled => return None,
        ProviderChoice::Cloud => "nuvem · OpenRouter".to_string(),
    };
    Some((model, place))
}

/// Segunda linha do cabecalho da conversa: "deepseek-v4.1-flash · nuvem". O modelo sai sem o
/// prefixo do fornecedor ("deepseek/"), que so ocuparia a linha estreita.
pub fn chat_subtitle(settings: &Settings) -> String {
    match assistant_parts(settings) {
        Some((model, place)) => {
            let short = model.rsplit('/').next().unwrap_or(&model);
            let kind = place.split(' ').next().unwrap_or("");
            format!("{short} · {kind}")
        }
        None => assistant_status(settings),
    }
}

/// "Contexto: 10 achados · Pessoal · só totais", sob o cabecalho da conversa.
pub fn context_line(app: &App) -> String {
    let n = app.analysis.findings.len();
    format!(
        "Contexto: {n} {} · {} · só totais",
        if n == 1 { "achado" } else { "achados" },
        app.book.label()
    )
}

/// Aviso sob o campo de pergunta: o que sai deste computador e para onde.
pub fn destination_note(settings: &Settings) -> String {
    match settings.provider {
        ProviderChoice::Cloud => format!(
            "Envia só resumos e totais ao {}. Lançamentos um a um não saem deste computador.",
            provider_name(settings)
        ),
        _ => "Roda neste computador: nada sai dele. O assistente vê só resumos e totais.".into(),
    }
}

/// Titulo do cartao de falha: "Não consegui falar com o OpenRouter".
pub fn error_title(settings: &Settings) -> String {
    format!("Não consegui falar com o {}", provider_name(settings))
}

/// Hora ("15:31") de uma mensagem. A mensagem nao guarda hora propria: o id e um ULID, cujos 48
/// bits iniciais sao o instante da criacao. Id que nao e ULID (registro de teste, versao
/// futura) fica sem hora, e o rotulo mostra so o papel.
pub fn message_time(id: &str, offset: time::UtcOffset) -> Option<String> {
    let at = ulid::Ulid::from_string(id).ok()?.datetime();
    Some(crate::ui_model::time::format_time(
        time::OffsetDateTime::from(at),
        offset,
    ))
}

/// "Você · 15:31" / "Assistente · 15:31".
pub fn message_label(role: MessageRole, id: &str, offset: time::UtcOffset) -> String {
    let who = match role {
        MessageRole::User => "Você",
        MessageRole::Assistant | MessageRole::Error => "Assistente",
    };
    match message_time(id, offset) {
        Some(at) => format!("{who} · {at}"),
        None => who.to_string(),
    }
}

/// Sufixos de estado que o titulo do achado carrega e o chip "Com base em" nao precisa
/// ("Meta de Lazer estourada" vira "Meta de Lazer").
const STATUS_SUFFIXES: [&str; 3] = [" estourada", " perto do limite", " no caminho"];

/// Quantos achados "Com base em" mostra: mais que isso vira uma lista, nao um selo.
pub const MAX_SOURCES: usize = 4;

/// Rotulo curto do achado para o chip "Com base em".
pub fn source_label(title: &str) -> String {
    let mut label = title.trim();
    for suffix in STATUS_SUFFIXES {
        if let Some(rest) = label.strip_suffix(suffix) {
            label = rest;
            break;
        }
    }
    label.to_string()
}

/// "Com base em": os achados que a resposta cita. **Heuristica de titulo** (presuncao 6 da spec):
/// o modelo nao devolve a lista do que usou, entao um achado conta como citado quando o
/// assunto do titulo ("Lazer" em "Meta de Lazer estourada") aparece no texto da resposta, sem
/// diferenca de caixa. Assunto curto demais (menos de 4 letras) nao conta: "Gás" casaria com
/// qualquer palavra. Devolve indices da lista inteira, na ordem dela, no maximo `MAX_SOURCES`.
pub fn reply_sources(findings: &[Finding], reply: &str) -> Vec<usize> {
    let reply = reply.to_lowercase();
    findings
        .iter()
        .enumerate()
        .filter(|(_, f)| {
            let label = source_label(&f.title);
            let subject = label
                .strip_prefix("Meta de ")
                .unwrap_or(&label)
                .to_lowercase();
            subject.chars().count() >= 4 && reply.contains(&subject)
        })
        .map(|(i, _)| i)
        .take(MAX_SOURCES)
        .collect()
}

/// A ultima resposta do assistente na conversa aberta.
pub fn last_reply(app: &App) -> Option<&MessageView> {
    open_conversation(app)?
        .messages
        .iter()
        .rev()
        .find(|m| m.role == MessageRole::Assistant)
}

/// Achados "citados na conversa": os de `reply_sources` da ultima resposta. A lista do painel de
/// achados destaca estes.
pub fn cited_findings(app: &App) -> Vec<usize> {
    last_reply(app)
        .map(|m| reply_sources(&app.analysis.findings, &m.content))
        .unwrap_or_default()
}

/// O que o fim da conversa pede da tela: o que aparece logo abaixo da ultima mensagem.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tail {
    /// Nada: a ultima mensagem e uma resposta inteira.
    Settled,
    /// Pergunta sem resposta e nada em andamento: sem "Tentar de novo" a conversa ficaria parada.
    Unanswered,
    /// A ultima mensagem e uma falha.
    Failed,
    /// A ultima resposta foi interrompida em "Parar": "Gerar de novo". **Nao** ha "Continuar"
    /// (default 6c da spec): o nucleo nao sabe continuar de onde parou.
    Interrupted,
}

/// `busy`: resposta chegando; `awaiting`: nuvem esperando a previa. Nos dois nao ha o que
/// oferecer (nada foi enviado, ou ja ha envio em curso).
pub fn tail(open: &OpenConversation, busy: bool, awaiting: bool) -> Tail {
    if busy || awaiting {
        return Tail::Settled;
    }
    match open.messages.last() {
        Some(m) if m.role == MessageRole::User => Tail::Unanswered,
        Some(m) if m.role == MessageRole::Error => Tail::Failed,
        Some(m) if m.role == MessageRole::Assistant && m.interrupted => Tail::Interrupted,
        _ => Tail::Settled,
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::assistant::view::MessageRole;
    use crate::ui_model::assistant_setup;

    pub(crate) fn conversation_with(messages: Vec<MessageView>) -> OpenConversation {
        OpenConversation {
            id: "C1".into(),
            book: crate::dashboard::contract::Book::Personal,
            envelope: String::new(),
            messages,
            needs_cloud_consent: true,
        }
    }

    pub(crate) fn msg(role: MessageRole, tokens: Option<u32>) -> MessageView {
        MessageView {
            id: "m".into(),
            role,
            content: String::new(),
            sent_to_cloud: false,
            deny_data_collection: None,
            provider: None,
            model: None,
            tokens_in: tokens,
            tokens_out: tokens,
            interrupted: false,
        }
    }

    #[test]
    fn mascara_troca_valores_e_mantem_o_resto() {
        assert_eq!(
            mask_str("Gasto R$ 1.234,56 de R$ 2.000,00 (passou R$ 0,00)."),
            format!("Gasto {MASK} de {MASK} (passou {MASK}).")
        );
    }

    #[test]
    fn mascara_tira_o_sinal_de_menos_e_mantem_o_til() {
        assert_eq!(
            mask_str("Saldo \u{2212}R$ 5,00 hoje"),
            format!("Saldo {MASK} hoje")
        );
        assert_eq!(
            mask_str("faltar ~R$ 960,00 no fim do mês"),
            format!("faltar ~{MASK} no fim do mês")
        );
    }

    #[test]
    fn mascara_preserva_ponto_final() {
        assert_eq!(mask_str("sobrou R$ 960,00."), format!("sobrou {MASK}."));
    }

    #[test]
    fn mascara_deixa_r_cifrao_sem_digito_como_texto() {
        assert_eq!(mask_str("Fundo R$ extra"), "Fundo R$ extra");
        assert_eq!(
            mask_str("Fundo R$ extra: R$ 5,00"),
            format!("Fundo R$ extra: {MASK}")
        );
    }

    #[test]
    fn barras_dos_achados_leem_gasto_e_referencia_na_ordem_de_cada_regra() {
        use crate::dashboard::{GRAFITE_TODAY, fixtures_grafite};
        let analysis = crate::advisor::analyze(&fixtures_grafite(), GRAFITE_TODAY);
        // Pelo indice da cifra, e nao pelo valor: dois valores iguais (gasto igual a meta)
        // fariam a busca por valor achar o rotulo errado e o teste passar por acaso.
        let money_at = |f: &Finding, i: usize| match f.figures[i].value {
            FigureValue::Money(v) => v,
            ref other => panic!("{:?}: cifra {i} nao e dinheiro: {other:?}", f.kind),
        };
        let index_of = |f: &Finding, pick: &dyn Fn(&str) -> bool| {
            let found: Vec<usize> = (0..f.figures.len())
                .filter(|&i| pick(&f.figures[i].label))
                .collect();
            assert_eq!(found.len(), 1, "{:?}: {:?}", f.kind, f.figures);
            found[0]
        };
        let mut seen = 0;
        for f in &analysis.findings {
            let Some(c) = comparison(f) else {
                assert!(
                    !matches!(
                        f.kind,
                        FindingKind::Pace | FindingKind::CategoryAboveNormal | FindingKind::Budget
                    ),
                    "{:?}",
                    f.kind
                );
                continue;
            };
            seen += 1;
            // O indice do gasto e o da cifra cujo rotulo fala de gasto, pelo texto da regra.
            let (real, reference): (usize, usize) = match f.kind {
                FindingKind::Pace => (
                    index_of(f, &|l| l == "Gasto até hoje"),
                    index_of(f, &|l| l == "Normal até hoje"),
                ),
                FindingKind::CategoryAboveNormal => (
                    index_of(f, &|l| l.ends_with(" no mês")),
                    index_of(f, &|l| l.ends_with(" normal")),
                ),
                FindingKind::Budget => {
                    assert_eq!(c.reference_label, "Meta");
                    (
                        index_of(f, &|l| l.starts_with("Gasto ")),
                        index_of(f, &|l| l.starts_with("Meta ")),
                    )
                }
                other => panic!("{other:?}"),
            };
            assert_eq!(c.real, money_at(f, real), "{:?}", f.kind);
            assert_eq!(c.reference, money_at(f, reference), "{:?}", f.kind);
        }
        assert!(seen >= 3, "a fixture tem ritmo, categoria e metas");
    }

    #[test]
    fn mascara_nao_deixa_valor_nenhum_nos_achados_nem_na_resposta() {
        use crate::dashboard::money::leaks;
        use crate::dashboard::{GRAFITE_TODAY, fixtures_grafite};
        let analysis = crate::advisor::analyze(&fixtures_grafite(), GRAFITE_TODAY);
        let mut texts: Vec<&str> = analysis
            .findings
            .iter()
            .flat_map(|f| {
                [
                    Some(f.title.as_str()),
                    Some(f.detail.as_str()),
                    f.action.as_deref(),
                ]
            })
            .flatten()
            .collect();
        assert!(
            texts.iter().any(|t| leaks(t).is_some()),
            "o teste so vale se algum texto trouxer dinheiro"
        );
        // Resposta do modelo sem "R$": o prompt pede o formato, mas a mascara nao confia nele.
        let reply = "Você gastou 1.500 reais em mercado e faltam 5.500,00 para a meta; \
                     no mês passado foram 1500,00 e o saldo ficou -R$ 3,00.";
        texts.push(reply);
        for t in texts {
            let masked = mask_str(t);
            assert_eq!(leaks(&masked), None, "{t:?} -> {masked:?}");
        }
        assert_eq!(
            mask_str(reply),
            format!(
                "Você gastou {MASK_DIGITS} reais em mercado e faltam {MASK_DIGITS} para a meta; \
                 no mês passado foram {MASK_DIGITS} e o saldo ficou {MASK}."
            )
        );
    }

    #[test]
    fn mascara_tira_o_hifen_antes_do_valor_so_quando_e_sinal() {
        assert_eq!(mask_str("saldo -R$ 3,00"), format!("saldo {MASK}"));
        assert_eq!(mask_str("saldo -1.500"), format!("saldo {MASK_DIGITS}"));
        assert_eq!(mask_str("item-1.500"), format!("item-{MASK_DIGITS}"));
    }

    #[test]
    fn mascara_deixa_numeros_que_nao_sao_dinheiro() {
        for t in [
            "Você guarda 80% da renda",
            "cobre só 0,5 mês",
            "subiu 12,5% no mês",
            "subiu 150% no ano",
            "3 meses, dia 24/09",
            "fechou em 19 nov",
            "A1234",
            "5 kg de arroz e 5 km",
            "5 mililitros",
        ] {
            assert_eq!(mask_str(t), t);
        }
        // Um ano tem 4 digitos e cai na regra do inteiro longo: aceito, vazar valor e pior.
        assert_eq!(
            mask_str("subiu 12,5% em 2026"),
            format!("subiu 12,5% em {MASK_DIGITS}")
        );
    }

    /// Os formatos que o modelo usa sem "R$": cada um vira mascara, sem digito nenhum sobrando
    /// (o `leaks` so ve "d,dd" e "R$ d", entao o texto exato e conferido tambem).
    #[test]
    fn mascara_pega_valor_sem_cifrao_em_qualquer_formato() {
        use crate::dashboard::money::leaks;
        let d = MASK_DIGITS;
        let cases = [
            ("gastou 1500 reais", format!("gastou {d} reais")),
            ("gastou 3 reais", format!("gastou {d} reais")),
            ("1 real a mais", format!("{d} real a mais")),
            ("sobram 5 mil", format!("sobram {d}")),
            ("sobram 1,5 mil.", format!("sobram {d}.")),
            ("sobram 5k no mês", format!("sobram {d} no mês")),
            ("perto de 2 milhões", format!("perto de {d}")),
            ("total 1500 no mês", format!("total {d} no mês")),
            ("total 1234.56", format!("total {d}")),
            ("total 1500,5 hoje", format!("total {d} hoje")),
            ("total 1 234,56 hoje", format!("total {d} hoje")),
            ("total 1\u{a0}234,56", format!("total {d}")),
            ("total 1\u{202f}234,56", format!("total {d}")),
            ("total 12,50 hoje", format!("total {d} hoje")),
            ("saldo +1.500", format!("saldo {d}")),
            ("saldo +R$ 3,00", format!("saldo {MASK}")),
            ("R$ 5 mil no mês", format!("{MASK} no mês")),
            ("R$ 1 234,56.", format!("{MASK}.")),
        ];
        for (input, expected) in cases {
            let masked = mask_str(input);
            assert_eq!(masked, expected, "{input:?}");
            assert_eq!(leaks(&masked), None, "{input:?} -> {masked:?}");
            assert!(
                !masked.chars().any(|c| c.is_ascii_digit()),
                "{input:?} -> {masked:?}"
            );
        }
    }

    #[test]
    fn mascara_nao_atravessa_quebra_de_linha() {
        assert_eq!(mask_str("Fundo R$\n1. Mercado"), "Fundo R$\n1. Mercado");
        assert_eq!(mask_str("meses: 3\nReal mesmo"), "meses: 3\nReal mesmo");
        assert_eq!(mask_str("faltam 5\nmil coisas"), "faltam 5\nmil coisas");
        assert_eq!(mask_str("subiu 12,5\n% do total"), "subiu 12,5\n% do total");
    }

    #[test]
    fn mascara_apara_todo_espaco_unicode_depois_do_cifrao() {
        use crate::dashboard::money::leaks;
        for space in [" ", "\u{a0}", "\u{202f}", "\t", "\u{2009}", "  "] {
            let input = format!("custou R${space}1.234,56 hoje");
            let masked = mask_str(&input);
            assert_eq!(masked, format!("custou {MASK} hoje"), "{input:?}");
            assert_eq!(leaks(&masked), None, "{input:?}");
        }
    }

    #[test]
    fn selo_da_nuvem_diz_a_politica_do_envio() {
        assert_eq!(cloud_badge(Some(true)), "enviado à nuvem · sem retenção");
        assert_eq!(
            cloud_badge(Some(false)),
            "enviado à nuvem · retenção permitida"
        );
        assert_eq!(cloud_badge(None), "enviado à nuvem");
    }

    #[test]
    fn rodape_da_resposta_mostra_o_modelo_local_antes_e_o_da_nuvem_depois() {
        let mut m = MessageView {
            id: "m".into(),
            role: MessageRole::Assistant,
            content: String::new(),
            sent_to_cloud: false,
            deny_data_collection: None,
            provider: Some("local".into()),
            model: Some("llama3.1:8b".into()),
            tokens_in: Some(1240),
            tokens_out: Some(380),
            interrupted: false,
        };
        assert_eq!(
            reply_notes(&m).join(" · "),
            "llama3.1:8b · 1.240 → 380 tokens"
        );
        m.sent_to_cloud = true;
        m.provider = Some("cloud".into());
        m.model = Some("openai/gpt-4o".into());
        m.deny_data_collection = Some(true);
        assert_eq!(
            reply_notes(&m).join(" · "),
            "1.240 → 380 tokens · enviado à nuvem · sem retenção · openai/gpt-4o"
        );
        m.interrupted = true;
        assert!(reply_notes(&m).contains(&"interrompida".to_string()));
        // Registro antigo, sem modelo: nada de "None" na tela.
        m.model = None;
        m.provider = None;
        assert_eq!(
            reply_notes(&m).join(" · "),
            "1.240 → 380 tokens · interrompida · enviado à nuvem · sem retenção"
        );
    }

    #[test]
    fn total_do_cabecalho_agrupa_milhares_e_some_sem_uso_informado() {
        assert_eq!(tokens_label((1240, 380)), "1.240 → 380 tokens");
        assert_eq!(tokens_label((1_234_567, 0)), "1.234.567 → 0 tokens");
        let none = conversation_with(vec![
            msg(MessageRole::User, None),
            msg(MessageRole::Assistant, None),
        ]);
        assert_eq!(tokens_total_label(&none), "—");
        let some = conversation_with(vec![
            msg(MessageRole::User, None),
            msg(MessageRole::Assistant, Some(1500)),
        ]);
        assert_eq!(tokens_total_label(&some), "1.500 → 1.500 tokens");
        // Uso informado como zero e uma medida, nao ausencia.
        let zero = conversation_with(vec![msg(MessageRole::Assistant, Some(0))]);
        assert_eq!(tokens_total_label(&zero), "0 → 0 tokens");
    }

    #[test]
    fn linha_de_retencao_da_previa() {
        assert_eq!(retention_value(true), "não permitida");
        assert_eq!(retention_value(false), "permitida");
    }

    #[test]
    fn textos_da_nuvem_nao_tem_espaco_duplo() {
        for text in [
            PREVIEW_INTRO,
            PREVIEW_INTRO_EARLIER,
            assistant_setup::CLOUD_EXPLAIN,
            assistant_setup::DENY_LABEL,
            assistant_setup::DENY_WARNING,
            assistant_setup::PLAIN_KEY_WARNING,
        ] {
            assert!(!text.contains("  "), "{text:?}");
        }
        assert!(
            assistant_setup::CLOUD_EXPLAIN.starts_with(
                "Ligado, o resumo de achados e totais desta conta vai para o OpenRouter"
            )
        );
    }

    /// Lista "Baixo" do relatorio de 25/11: programa de mesa, comando sem crase literal e o
    /// destino no botao de envio.
    #[test]
    fn textos_do_assistente_falam_de_programa_de_mesa() {
        use super::super::assistant_setup::{MODELS_NOT_LISTED, NO_MODELS_HINT};
        for text in [MODELS_NOT_LISTED, NO_MODELS_HINT, PREVIEW_SEND] {
            assert!(!text.contains("  "), "{text:?}");
            assert!(!text.contains('`'), "{text:?}");
            assert!(!text.contains("Toque"), "{text:?}");
        }
        assert!(MODELS_NOT_LISTED.starts_with("Clique em Testar conexão"));
        assert!(NO_MODELS_HINT.contains("ollama pull llama3.1:8b no terminal"));
        assert_eq!(PREVIEW_SEND, "Enviar ao OpenRouter");
    }

    #[test]
    fn texto_da_previa_nao_tem_espaco_duplo() {
        assert!(!INTRO.contains("  "), "{INTRO:?}");
        assert!(INTRO.contains("sem lançamentos, descrições"));
    }

    #[test]
    fn linha_resumo_conta_por_gravidade_no_singular_e_no_plural() {
        use crate::advisor::FindingKind;
        let f = |severity| Finding {
            kind: FindingKind::Pace,
            severity,
            title: String::new(),
            detail: String::new(),
            action: None,
            figures: Vec::new(),
            impact_minor: 0,
        };
        let many = vec![
            f(Severity::Alert),
            f(Severity::Alert),
            f(Severity::Attention),
            f(Severity::Attention),
            f(Severity::Attention),
            f(Severity::GoodSign),
        ];
        assert_eq!(
            summary_line(&many),
            "2 alertas, 3 atenções, 1 bom sinal. Calculado no seu PC."
        );
        let few = vec![
            f(Severity::Attention),
            f(Severity::GoodSign),
            f(Severity::GoodSign),
        ];
        assert_eq!(
            summary_line(&few),
            "1 atenção, 2 bons sinais. Calculado no seu PC."
        );
        assert_eq!(summary_line(&[]), "Nada a apontar. Calculado no seu PC.");
    }

    #[test]
    fn texto_chegando_esconde_o_numero_pela_metade_no_fim() {
        use crate::dashboard::money::leaks;
        for partial in ["gastou 1500,0", "gastou 1.23", "saldo 1.234,5"] {
            let shown = mask_streaming(partial);
            assert!(
                !shown.bytes().any(|b| b.is_ascii_digit()),
                "{partial:?} -> {shown:?}"
            );
        }
        assert_eq!(mask_streaming("gastou 1500,0"), "gastou ");
        // Numero terminado (com texto depois) segue a mascara de sempre; o resto fica.
        let done = mask_streaming("gastou R$ 1.500,00 em mercado e 3");
        assert_eq!(leaks(&done), None);
        assert!(
            done.starts_with(&format!("gastou {MASK} em mercado e ")),
            "{done}"
        );
        assert_eq!(mask_streaming("tudo certo."), "tudo certo.");
    }

    /// O streaming mascara o texto desenhado (`plain_text` do parcial): a cada pedaco que chega,
    /// nenhum digito de valor aparece, nem quando a unidade, o milhar ou a enfase ainda nao
    /// chegaram.
    #[test]
    fn texto_chegando_nao_mostra_digito_em_prefixo_nenhum() {
        use crate::dashboard::money::leaks;
        let full = [
            "gastou 5 mil no mês",
            "sobram 1,5 mil hoje",
            "total 1 234,56 hoje",
            "foi R$ **1500** no mês",
            "foi 1.**234**,56 hoje",
            "foi R\\$ 1.500 hoje",
            "saldo -1.500 e +R$ 3,00 ok",
        ];
        for text in full {
            for (i, _) in text.char_indices().skip(1).chain([(text.len(), ' ')]) {
                let partial = &text[..i];
                let shown = mask_streaming(&plain_text(partial));
                assert!(
                    !shown.chars().any(|c| c.is_ascii_digit()),
                    "{partial:?} -> {shown:?}"
                );
                assert_eq!(leaks(&shown), None, "{partial:?} -> {shown:?}");
            }
        }
        // Terminados, os tres casos de Markdown viram a mascara exata.
        assert_eq!(
            mask_streaming(&plain_text("foi R$ **1500** no mês")),
            format!("foi {MASK} no mês")
        );
        assert_eq!(
            mask_streaming(&plain_text("foi 1.**234**,56 hoje")),
            format!("foi {MASK_DIGITS} hoje")
        );
        assert_eq!(
            mask_streaming(&plain_text("foi R\\$ 1.500 hoje")),
            format!("foi {MASK} hoje")
        );
    }

    #[test]
    fn mascara_nao_mexe_em_texto_sem_dinheiro() {
        let s = "Gasto 35% acima do normal em 12 dias.";
        assert_eq!(mask_str(s), s);
        assert_eq!(mask_str(""), "");
    }

    #[test]
    fn resposta_vira_blocos_com_enfase_lista_e_codigo() {
        let src = "# Titulo\n\nTexto **forte** e *leve* com `cod`.\n\n- um\n- dois\n\n```\na\nb\n```\n\n---\n";
        let blocks = parse_reply(src);
        assert_eq!(blocks.len(), 5, "{blocks:?}");
        assert!(matches!(&blocks[0], ReplyBlock::Heading { level: 1, .. }));
        let ReplyBlock::Paragraph(spans) = &blocks[1] else {
            panic!("{blocks:?}")
        };
        assert!(
            spans
                .iter()
                .any(|s| s.text == "forte" && s.bold && !s.italic)
        );
        assert!(
            spans
                .iter()
                .any(|s| s.text == "leve" && s.italic && !s.bold)
        );
        assert!(spans.iter().any(|s| s.text == "cod" && s.code));
        let ReplyBlock::List { first: None, items } = &blocks[2] else {
            panic!("{blocks:?}")
        };
        assert_eq!(items.len(), 2);
        assert!(items.iter().all(|i| i.task.is_none()));
        assert_eq!(
            blocks[3],
            ReplyBlock::CodeBlock(vec!["a".into(), "b".into()])
        );
        assert_eq!(blocks[4], ReplyBlock::Rule);
    }

    #[test]
    fn lista_de_tarefas_guarda_o_estado_de_cada_item() {
        let b = parse_reply(
            "- [x] feito
- [ ] falta
- comum
",
        );
        let [ReplyBlock::List { items, .. }] = b.as_slice() else {
            panic!("{b:?}")
        };
        let tasks: Vec<Option<bool>> = items.iter().map(|i| i.task).collect();
        assert_eq!(tasks, vec![Some(true), Some(false), None]);
        let text = blocks_text(&b).expect("sem tabela");
        assert!(text.contains("feito") && text.contains("falta"), "{text:?}");
    }

    #[test]
    fn lista_frouxa_de_tarefas_guarda_o_estado() {
        let b = parse_reply(
            "- [x] a

- [ ] b
",
        );
        let [ReplyBlock::List { items, .. }] = b.as_slice() else {
            panic!("{b:?}")
        };
        let tasks: Vec<Option<bool>> = items.iter().map(|i| i.task).collect();
        assert_eq!(tasks, vec![Some(true), Some(false)]);
    }

    #[test]
    fn tabela_guarda_a_enfase_das_celulas() {
        let b = parse_reply(
            "| x |
|---|
| **forte** |
",
        );
        let [ReplyBlock::Table(rows)] = b.as_slice() else {
            panic!("{b:?}")
        };
        let cell = &rows[1][0];
        assert!(
            cell.iter().any(|sp| sp.text == "forte" && sp.bold),
            "{cell:?}"
        );
    }

    #[test]
    fn resposta_com_valores_a_mostra_fica_como_veio() {
        let r = masked_reply("Gastou **R$ 1.234,56** em mercado.", false);
        assert_eq!(r.copy, "Gastou **R$ 1.234,56** em mercado.");
        let ReplyView::Blocks(b) = r.shown else {
            panic!("esperava blocos")
        };
        assert_eq!(
            blocks_text(&b).as_deref(),
            Some("Gastou R$ 1.234,56 em mercado.\n")
        );
    }

    #[test]
    fn resposta_oculta_nao_deixa_digito_nos_blocos_nem_na_copia() {
        let r = masked_reply("Gastou **R$ 1.234,56** em mercado.", true);
        let text = match &r.shown {
            ReplyView::Blocks(b) => blocks_text(b).unwrap(),
            ReplyView::Plain(p) => p.clone(),
        };
        assert!(text.contains(MASK), "{text}");
        assert!(!text.chars().any(|c| c.is_ascii_digit()), "{text}");
        assert!(!r.copy.chars().any(|c| c.is_ascii_digit()), "{}", r.copy);
    }

    #[test]
    fn numero_remontado_pelo_markdown_cai_em_texto_puro_mascarado() {
        for src in ["valor 1.**234**,56 hoje", "valor 1\\.234,56 hoje"] {
            let r = masked_reply(src, true);
            let ReplyView::Plain(p) = &r.shown else {
                panic!("{src}: esperava texto puro, veio {:?}", r.shown)
            };
            assert!(!p.chars().any(|c| c.is_ascii_digit()), "{src} -> {p}");
            assert_eq!(&r.copy, p);
        }
    }

    #[test]
    fn tabela_oculta_sai_em_texto_puro() {
        let r = masked_reply("| a | b |\n|---|---|\n| R$ 1.500,00 | 2 |\n", true);
        assert!(matches!(r.shown, ReplyView::Plain(_)), "{:?}", r.shown);
        assert!(!r.copy.contains("1.500"), "{}", r.copy);
        // Com os valores a mostra, a tabela e um bloco.
        let r = masked_reply("| a | b |\n|---|---|\n| 1 | 2 |\n", false);
        let ReplyView::Blocks(b) = r.shown else {
            panic!("esperava blocos")
        };
        assert!(matches!(&b[0], ReplyBlock::Table(rows) if rows.len() == 2));
    }

    /// Bloco HTML no nivel de cima e dentro de item de lista: o `End(HtmlBlock)` nao pode fechar
    /// um conteiner que a chamada nao abriu (o resto da resposta sumia calado).
    #[test]
    fn bloco_html_nao_corta_o_resto_da_resposta() {
        let b = parse_reply(
            "Antes do bloco.\n\n<br>\n\nDepois: R$ 1.234,56\n\n- item um\n- item dois\n",
        );
        let text = blocks_text(&b).expect("sem tabela");
        assert!(text.contains("Antes do bloco."), "{text:?}");
        assert!(text.contains("Depois: R$ 1.234,56"), "{text:?}");
        assert!(
            text.contains("item um") && text.contains("item dois"),
            "{text:?}"
        );
        assert!(!text.contains("<br>"), "{text:?}");

        let b = parse_reply("- a\n\n  <div>x</div>\n\n- b\n\nfim\n");
        let [ReplyBlock::List { items, .. }, ReplyBlock::Paragraph(_)] = b.as_slice() else {
            panic!("esperava lista e paragrafo: {b:?}");
        };
        assert_eq!(items.len(), 2, "{items:?}");
        let text = blocks_text(&b).expect("sem tabela");
        assert!(
            text.contains('a') && text.contains('b') && text.contains("fim"),
            "{text:?}"
        );

        let m = masked_reply("Antes.\n\n<br>\n\nDepois: R$ 1.234,56\n\n- um\n", true);
        assert!(
            m.copy.contains("Depois") && m.copy.contains("um"),
            "{}",
            m.copy
        );
        assert_eq!(crate::dashboard::money::leaks(&m.copy), None, "{}", m.copy);
    }

    /// Respostas com dinheiro em Markdown: o que `masked_reply` entrega para desenhar (blocos ou
    /// texto puro) e para copiar nunca deixa valor, nem quando a marcacao corta o numero.
    #[test]
    fn markdown_mascarado_nao_vaza_valor() {
        use crate::dashboard::money::leaks;
        let cases = [
            "**Mercado:** R$ 1.234,56 em novembro.",
            "1. Delivery: *R$ 612,00*\n2. Mercado: `R$ 980,10`\n",
            "# Resumo\n\n- saldo -R$ 3,00\n- meta de 5.500,00\n\n> sobram 1.500 reais",
            "Valor 1.**234**,56 com enfase no meio.",
            "Escapado 1\x5c.234,56 no texto.",
            "Entidade &#49;.234,56 no texto.",
            "```\ntotal R$ 9.876,54\n```",
            "[R$ 10,00](https://exemplo.invalid) de link e ![R$ 20,00](img.png)",
            "| Categoria | Valor |\n|---|---|\n| Mercado | R$ 1.**234**,56 |",
            "| x | y |\n|---|---|\n| x | 1.~~234~~,56 |",
            "| x | y |\n|---|---|\n| x | 1.<b>234</b>,56 |",
            "| x | y |\n|---|---|\n| a | b |\n\nTexto 1.<b>234</b>,56 fora",
            "| x | y |\n|---|---|\n| x | 1\x5c.234,56 |",
            "Texto 1.<b>234</b>,56 inline",
            "Antes.\n\n<br>\n\nDepois R$ 1.234,56\n\n- um 2.500,00\n",
        ];
        for case in cases {
            let r = masked_reply(case, true);
            let shown = match &r.shown {
                ReplyView::Blocks(b) => blocks_text(b).expect("sem tabela"),
                ReplyView::Plain(s) => s.clone(),
            };
            assert_eq!(leaks(&shown), None, "{case:?} -> {shown:?}");
            assert_eq!(mask_str(&shown), shown, "{case:?} -> {shown:?}");
            assert_eq!(leaks(&r.copy), None, "copia: {case:?} -> {:?}", r.copy);
            assert_eq!(mask_str(&r.copy), r.copy, "copia: {case:?}");
            // Quem le junta "1.~~234~~,56" de cabeca: sem as marcas, continua sem valor.
            let unmarked: String = shown
                .replace("<b>", "")
                .replace("</b>", "")
                .chars()
                .filter(|c| !matches!(c, '*' | '_' | '`' | '~' | '\x5c'))
                .collect();
            assert_eq!(leaks(&unmarked), None, "{case:?} -> {shown:?}");
            assert_eq!(mask_str(&unmarked), unmarked, "{case:?} -> {shown:?}");
        }
        // A reserva da tabela le as celulas: o valor da celula vira mascara, o rotulo fica.
        let table = masked_reply("| x | y |\n|---|---|\n| Mercado | 1.~~234~~,56 |", true);
        assert!(table.copy.contains("Mercado"), "{}", table.copy);
        assert!(table.copy.contains(MASK_DIGITS), "{}", table.copy);
        assert!(matches!(table.shown, ReplyView::Plain(_)));
        // Os casos comuns continuam em blocos; os tortos caem no texto puro.
        assert!(matches!(
            masked_reply("**Mercado:** R$ 1.234,56", true).shown,
            ReplyView::Blocks(_)
        ));
        assert!(matches!(
            masked_reply("Valor 1.**234**,56", true).shown,
            ReplyView::Plain(_)
        ));
        // Sem ocultar, a copia e o texto inteiro.
        let shown = masked_reply("**R$ 1.234,56**", false);
        assert!(matches!(shown.shown, ReplyView::Blocks(_)));
        assert_eq!(shown.copy, "**R$ 1.234,56**");
    }

    #[test]
    fn cancelar_a_previa_apaga_a_conversa_que_nunca_foi_respondida() {
        let opening = || {
            let mut m = msg(MessageRole::User, None);
            m.content = OPENING_REQUEST.into();
            m
        };
        // So a abertura recem-criada, sem nada chegando, e apagada.
        let fresh = conversation_with(vec![opening()]);
        assert!(matches!(
            cancel_preview_message(&fresh, false),
            Some(Msg::DeleteConversation(id)) if id == "C1"
        ));
        assert!(cancel_preview_message(&fresh, true).is_none());
        // Conversa local com erro, reaberta do historico com a nuvem configurada: tem o que
        // guardar, o "Cancelar" so fecha a previa.
        let failed = conversation_with(vec![opening(), msg(MessageRole::Error, None)]);
        assert!(cancel_preview_message(&failed, false).is_none());
        // Pergunta da propria pessoa (nao a abertura) tambem fica.
        let asked = conversation_with(vec![msg(MessageRole::User, None)]);
        assert!(cancel_preview_message(&asked, false).is_none());
        let answered = conversation_with(vec![
            opening(),
            msg(MessageRole::Assistant, None),
            msg(MessageRole::User, None),
        ]);
        assert!(cancel_preview_message(&answered, false).is_none());
    }

    #[test]
    fn filtro_conta_e_agrupa_por_gravidade() {
        let f = |severity, title: &str| Finding {
            kind: FindingKind::Budget,
            severity,
            title: title.into(),
            detail: String::new(),
            action: None,
            figures: Vec::new(),
            impact_minor: 0,
        };
        let all = vec![
            f(Severity::Alert, "a"),
            f(Severity::Attention, "b"),
            f(Severity::Attention, "c"),
            f(Severity::GoodSign, "d"),
        ];
        assert_eq!(filter_count(&all, FindingFilter::All), 4);
        assert_eq!(
            filter_count(&all, FindingFilter::Only(Severity::Attention)),
            2
        );
        let g = grouped(&all, FindingFilter::All);
        assert_eq!(g.len(), 3);
        assert_eq!(
            g[1].items.iter().map(|(i, _)| *i).collect::<Vec<_>>(),
            [1, 2]
        );
        // Com filtro o indice continua o da lista inteira.
        let g = grouped(&all, FindingFilter::Only(Severity::GoodSign));
        assert_eq!(g.len(), 1);
        assert_eq!(g[0].items[0].0, 3);
        assert!(grouped(&[], FindingFilter::All).is_empty());
    }

    #[test]
    fn destino_de_cada_tipo_de_achado() {
        use crate::ui_model::app::Screen::{Dashboard, Reserves, Transactions};
        let cases = [
            (FindingKind::Budget, Transactions, "Ver em Lançamentos"),
            (
                FindingKind::CategoryAboveNormal,
                Transactions,
                "Ver em Lançamentos",
            ),
            (FindingKind::FixedWeight, Transactions, "Ver em Lançamentos"),
            (FindingKind::Pace, Dashboard, "Ver no Dashboard"),
            (FindingKind::Forecast, Dashboard, "Ver no Dashboard"),
            (FindingKind::SavingsRate, Dashboard, "Ver no Dashboard"),
            (
                FindingKind::NextMonthCommitted,
                Dashboard,
                "Ver no Dashboard",
            ),
            (FindingKind::Invoices, Dashboard, "Ver no Dashboard"),
            (FindingKind::Emergency, Reserves, "Ver em Reservas"),
        ];
        for (kind, screen, label) in cases {
            let d = destination(kind);
            assert_eq!((d.screen, d.label), (screen, label), "{kind:?}");
        }
    }

    #[test]
    fn titulo_e_hora_do_painel() {
        assert_eq!(findings_title("2026-11"), "Achados de novembro");
        let at = time::macros::datetime!(2026-11-27 18:29 UTC);
        let off = time::macros::offset!(-3);
        assert_eq!(
            calculated_line(Some(at), off),
            "Calculado neste computador às 15:29"
        );
        assert_eq!(calculated_line(None, off), "Calculado neste computador");
        assert_eq!(STARTERS.len(), 3);
    }

    #[test]
    fn destaque_pega_o_valor_sem_a_pontuacao_final() {
        let text = "Gasto de R$ 864,95 para R$ 800,00: passou R$ 64,95.";
        let got: Vec<&str> = value_ranges(text).into_iter().map(|r| &text[r]).collect();
        assert_eq!(got, ["R$ 864,95", "R$ 800,00", "R$ 64,95"]);
        let nb = "Faltam R$\u{a0}1.000,00.";
        assert_eq!(value_ranges(nb).len(), 1);
        let masked = mask_str(text);
        assert_eq!(value_ranges(&masked).len(), 3);
        assert!(value_ranges("R$ sem numero").is_empty());
    }

    #[test]
    fn pergunta_pronta_usa_so_o_titulo() {
        let f = Finding {
            kind: FindingKind::Budget,
            severity: Severity::Alert,
            title: "Meta de Lazer estourada".into(),
            detail: "R$ 864,95".into(),
            action: None,
            figures: Vec::new(),
            impact_minor: 0,
        };
        let q = ask_question(&f);
        assert!(q.contains("Meta de Lazer estourada"));
        assert!(!q.contains("864"));
    }

    fn titled(title: &str) -> Finding {
        Finding {
            kind: FindingKind::Budget,
            severity: Severity::Alert,
            title: title.into(),
            detail: String::new(),
            action: None,
            figures: Vec::new(),
            impact_minor: 0,
        }
    }

    #[test]
    fn rotulo_do_achado_perde_o_sufixo_de_estado() {
        assert_eq!(source_label("Meta de Lazer estourada"), "Meta de Lazer");
        assert_eq!(
            source_label("Meta de Mercado perto do limite"),
            "Meta de Mercado"
        );
        assert_eq!(source_label("IPVA 2027 no caminho"), "IPVA 2027");
        assert_eq!(
            source_label("Sobrou mais que em outubro"),
            "Sobrou mais que em outubro"
        );
    }

    #[test]
    fn com_base_em_cita_o_achado_pelo_assunto_do_titulo() {
        let list = [
            titled("Meta de Lazer estourada"),
            titled("Meta de Transporte estourada"),
            titled("Meta de Gás estourada"),
            titled("Emergência coberta: 6,2 meses"),
        ];
        let reply = "Lazer: R$ 864,95 para uma meta de R$ 800,00. Em transporte passou R$ 86,30.                      Um gás qualquer.";
        // Caixa nao importa; "Gás" tem 3 letras e fica de fora.
        assert_eq!(reply_sources(&list, reply), [0, 1]);
        assert!(reply_sources(&list, "Nada a ver.").is_empty());
    }

    #[test]
    fn com_base_em_mostra_no_maximo_quatro() {
        let list: Vec<Finding> = ["Alfa", "Beta1", "Gama2", "Delta", "Omega"]
            .iter()
            .map(|n| titled(n))
            .collect();
        let reply = "alfa beta1 gama2 delta omega";
        assert_eq!(reply_sources(&list, reply).len(), MAX_SOURCES);
    }

    #[test]
    fn hora_da_mensagem_sai_do_ulid() {
        // 2026-11-27 15:31 UTC.
        let at = time::macros::datetime!(2026-11-27 15:31 UTC);
        let ms = (at.unix_timestamp() as u64) * 1000;
        let id = ulid::Ulid::from_parts(ms, 7).to_string();
        assert_eq!(
            message_time(&id, time::UtcOffset::UTC).as_deref(),
            Some("15:31")
        );
        let west = time::UtcOffset::from_hms(-3, 0, 0).unwrap();
        assert_eq!(message_time(&id, west).as_deref(), Some("12:31"));
        assert_eq!(
            message_label(MessageRole::User, &id, time::UtcOffset::UTC),
            "Você · 15:31"
        );
        assert_eq!(
            message_label(MessageRole::Assistant, &id, time::UtcOffset::UTC),
            "Assistente · 15:31"
        );
        // Sem ULID, so o papel.
        assert_eq!(message_time("m", time::UtcOffset::UTC), None);
        assert_eq!(
            message_label(MessageRole::Assistant, "m", time::UtcOffset::UTC),
            "Assistente"
        );
    }

    #[test]
    fn fim_da_conversa_decide_o_que_oferecer() {
        let mut user = msg(MessageRole::User, None);
        let mut err = msg(MessageRole::Error, None);
        err.content = "sem rede".into();
        let mut cut = msg(MessageRole::Assistant, None);
        cut.interrupted = true;
        let done = msg(MessageRole::Assistant, None);
        user.content = "oi".into();
        let t = |m: &MessageView, busy, awaiting| {
            tail(&conversation_with(vec![m.clone()]), busy, awaiting)
        };
        assert_eq!(t(&user, false, false), Tail::Unanswered);
        assert_eq!(t(&err, false, false), Tail::Failed);
        assert_eq!(t(&cut, false, false), Tail::Interrupted);
        assert_eq!(t(&done, false, false), Tail::Settled);
        // Resposta chegando ou previa pendente: nada a oferecer.
        assert_eq!(t(&user, true, false), Tail::Settled);
        assert_eq!(t(&err, false, true), Tail::Settled);
        assert_eq!(
            tail(&conversation_with(Vec::new()), false, false),
            Tail::Settled
        );
    }

    #[test]
    fn modelo_e_destino_do_painel() {
        use crate::assistant::settings::Settings;
        let mut cloud = Settings {
            provider: ProviderChoice::Cloud,
            ..Settings::default()
        };
        cloud.cloud.enabled = true;
        cloud.cloud.model = "deepseek/deepseek-v4.1-flash".into();
        assert!(!assistant_off(&cloud));
        assert_eq!(
            assistant_parts(&cloud),
            Some((
                "deepseek/deepseek-v4.1-flash".to_string(),
                "nuvem · OpenRouter".to_string()
            ))
        );
        assert_eq!(chat_subtitle(&cloud), "deepseek-v4.1-flash · nuvem");
        assert_eq!(error_title(&cloud), "Não consegui falar com o OpenRouter");
        assert!(destination_note(&cloud).starts_with("Envia só resumos e totais ao OpenRouter."));
        let mut local = Settings {
            provider: ProviderChoice::Local,
            ..Settings::default()
        };
        local.local.model = Some("llama3.1:8b".into());
        assert_eq!(
            assistant_parts(&local),
            Some(("llama3.1:8b".to_string(), "local · Ollama".to_string()))
        );
        assert_eq!(chat_subtitle(&local), "llama3.1:8b · local");
        assert_eq!(error_title(&local), "Não consegui falar com o Ollama");
        assert!(!destination_note(&local).contains("OpenRouter"));
        let off = Settings::default();
        assert!(assistant_off(&off));
        assert_eq!(assistant_parts(&off), None);
        cloud.cloud.enabled = false;
        assert!(assistant_off(&cloud));
        assert_eq!(assistant_parts(&cloud), None);
    }

    #[test]
    fn contexto_conta_os_achados_da_conta() {
        use crate::hub::snapshot::Snapshot;
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _rx, _tx) =
            crate::ui_model::app::tests::app_with(Snapshot::default(), dir.path().to_path_buf());
        app.analysis.findings = vec![titled("A"), titled("B")];
        assert_eq!(
            context_line(&app),
            "Contexto: 2 achados · Pessoal · só totais"
        );
        app.analysis.findings.truncate(1);
        assert_eq!(
            context_line(&app),
            "Contexto: 1 achado · Pessoal · só totais"
        );
    }
}
