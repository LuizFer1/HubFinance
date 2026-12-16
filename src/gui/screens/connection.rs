//! Conexão (artboards Conexao e Estados): pareamento fixo na tela (QR, código e contagem), o
//! endereço do hub, o certificado, os usuários conectados e a atividade.
//!
//! Tudo que é decisão (qual dos três estados do pareamento, "expira em", "sync há", hora da
//! atividade) vem de `ui_model::connect`; aqui só se desenha. O código nunca nasce sozinho ao
//! entrar na tela: gerar é um clique, e sair da tela o cancela (regra do `step` do modelo).

use std::time::SystemTime;

use gpui::{
    AnyElement, App, Div, Entity, FocusHandle, IntoElement, ParentElement as _, SharedString,
    Styled as _, div, prelude::*, px,
};

use super::dashboard::{card_header, columns};
use super::{mark, mark_card};
use crate::gui::components::avatar::Avatar;
use crate::gui::components::button::{Button, Variant};
use crate::gui::components::card::Card;
use crate::gui::components::empty::EmptyState;
use crate::gui::components::select_pill::{SelectPill, scrim};
use crate::gui::components::text_fill;
use crate::gui::fonts;
use crate::gui::icons::{Icon, icon};
use crate::gui::qr::qr_view;
use crate::gui::root::{HubState, dispatch_later};
use crate::gui::theme::Tokens;
use crate::hub::snapshot::{ActivityKind, PairingView};
use crate::ui_model::app::{App as Model, CopyTarget, Msg};
use crate::ui_model::connect::{
    ACTIVITY_SHOWN, PairingState, PhoneOs, activity_time, ca_url, certificate_steps, code_groups,
    expires_label, fingerprint_label, hub_url, ip_update_url, is_up, pairing_state, sync_label,
};
use crate::ui_model::shell::plural;

/// Quantos "Remover" têm handle de foco (mais aparelhos que isso é raro numa casa; o excedente
/// responde só ao mouse em vez de a janela alocar handle por quadro).
const REMOVE_HANDLES: usize = 8;
/// Lado do SVG do QR no artboard (`width=168`, já com a zona de silêncio: viewBox 33). O quadro
/// branco soma o padding de 14 de cada lado em volta dele.
const QR_SIDE: f32 = 168.0;
/// Lado do QR do endereco da CA em "Como instalar", zona de silencio inclusa. O endereco tem de
/// 22 a 29 bytes (versoes 2 e 3, 33 a 37 modulos com a margem): 148 px sao 37 modulos de 4 px, cabe nos dois,
/// inteiro, como o `qr_view` exige.
const CA_QR_SIDE: f32 = 148.0;
/// Largura minima da frase do QR com o "Copiar" (o botao tem ~90 px): abaixo disso a coluna da
/// frase quebra para baixo do QR.
const CA_HINT_MIN: f32 = 110.0;
/// Lado do QR do aviso de troca de IP. O link (`#hub=<ip>:<porta>` na base do app) tem de 52 a 66
/// bytes, versoes 4 e 5 (41 e 45 modulos com a margem): 180 px dao modulo inteiro de 4 px nas duas.
const IP_QR_SIDE: f32 = 180.0;

pub struct ConnectionFocus {
    pub generate: FocusHandle,
    pub copy_address: FocusHandle,
    pub copy_fingerprint: FocusHandle,
    pub copy_ca: FocusHandle,
    pub copy_ip_url: FocusHandle,
    pub dismiss_ip: FocusHandle,
    pub os_trigger: FocusHandle,
    pub os: Vec<FocusHandle>,
    pub remove: Vec<FocusHandle>,
}

impl ConnectionFocus {
    pub fn new<T: 'static>(cx: &mut gpui::Context<T>) -> ConnectionFocus {
        ConnectionFocus {
            generate: cx.focus_handle().tab_stop(true),
            copy_address: cx.focus_handle().tab_stop(true),
            copy_fingerprint: cx.focus_handle().tab_stop(true),
            copy_ca: cx.focus_handle().tab_stop(true),
            copy_ip_url: cx.focus_handle().tab_stop(true),
            dismiss_ip: cx.focus_handle().tab_stop(true),
            os_trigger: cx.focus_handle().tab_stop(true),
            os: (0..2).map(|_| cx.focus_handle().tab_stop(true)).collect(),
            remove: (0..REMOVE_HANDLES)
                .map(|_| cx.focus_handle().tab_stop(true))
                .collect(),
        }
    }
}

// ---- decisões puras ----

/// Os blocos da grade do design.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Area {
    Pairing,
    Stack,
    Users,
    Activity,
}

/// `(coluna inicial, coluna final, linha)`, contadas de 1 como no CSS, pelas três faixas de
/// `columns()`. Com três colunas o pareamento ocupa duas e a pilha (endereço + certificado) a
/// terceira; em seguida usuários e atividade (duas). Com duas (760 a 1180 px) o pareamento ocupa
/// as duas, a pilha vira uma linha com endereço e certificado lado a lado (`.stk{display:
/// contents}` do design) e usuários e atividade dividem a linha de baixo. Abaixo de 760 tudo
/// empilha em largura cheia.
pub fn cell(columns: u8, area: Area) -> (i16, i16, i16) {
    match (columns, area) {
        (3, Area::Pairing) => (1, 3, 1),
        (3, Area::Stack) => (3, 4, 1),
        (3, Area::Users) => (1, 2, 2),
        (3, Area::Activity) => (2, 4, 2),
        (2, Area::Pairing) => (1, 3, 1),
        (2, Area::Stack) => (1, 3, 2),
        (2, Area::Users) => (1, 2, 3),
        (2, Area::Activity) => (2, 3, 3),
        (_, Area::Pairing) => (1, 2, 1),
        (_, Area::Stack) => (1, 2, 2),
        (_, Area::Users) => (1, 2, 3),
        (_, Area::Activity) => (1, 2, 4),
    }
}

fn place(el: impl IntoElement, columns: u8, area: Area) -> Div {
    let (c0, c1, row) = cell(columns, area);
    div()
        .flex()
        .flex_col()
        .min_w_0()
        .child(el)
        .col_start(c0)
        .col_end(c1)
        .row_start(row)
        .row_end(row + 1)
}

/// "3 aparelhos" / "1 aparelho".
pub fn devices_count(n: usize) -> String {
    plural(n, "aparelho", "aparelhos")
}

// ---- raiz ----

pub fn render(
    t: &'static Tokens,
    app: &Model,
    state: &Entity<HubState>,
    focus: &ConnectionFocus,
) -> AnyElement {
    let cols = columns(app.window_size.w);
    let now = SystemTime::now();
    let close = state.clone();
    // O aviso fica fora da grade, acima dela: `cell()`/`Area` continuam descrevendo so os cards.
    let grid = div()
        .grid()
        .grid_cols(u16::from(cols))
        .gap(px(20.0))
        .w_full()
        .child(place(
            pairing_card(t, app, state, focus, now),
            cols,
            Area::Pairing,
        ))
        .child(place(
            stack_cards(
                cols,
                address_card(t, app, state, focus),
                certificate_card(t, app, state, focus),
            ),
            cols,
            Area::Stack,
        ))
        .child(place(users_card(t, app, state, focus), cols, Area::Users))
        .child(place(activity_card(t, app, now), cols, Area::Activity))
        .when(app.cert_menu_open, |d| {
            // Camada que fecha o menu "Ver como" ao clicar fora (mesmo padrão dos Lançamentos).
            d.child(scrim("conexao-fecha-menu", move |_, cx: &mut App| {
                dispatch_later(&close, Msg::CloseCertMenu, cx);
            }))
        });
    div()
        .id("conexao-tela")
        .flex()
        .flex_col()
        .gap(px(20.0))
        .w_full()
        .when_some(ip_change_banner(t, app, state, focus), |d, b| d.child(b))
        .child(grid)
        .into_any_element()
}

/// Aviso de troca do IP principal: os celulares pareados guardaram o endereco antigo e nao o
/// descobrem sozinhos. O QR leva o link sem token, que o app le como "trocar o endereco" (sem
/// parear de novo). Some no "Entendi", que o nucleo grava; ate la sobrevive a reinicios.
fn ip_change_banner(
    t: &'static Tokens,
    app: &Model,
    state: &Entity<HubState>,
    focus: &ConnectionFocus,
) -> Option<AnyElement> {
    let change = app.snapshot.ip_changed?;
    let url = ip_update_url(&app.snapshot);
    let qr = app
        .ip_qr_cache
        .as_ref()
        .filter(|(u, _)| Some(u) == url.as_ref())
        .and_then(|(_, m)| m.clone())
        .map(|m| qr_view(m, IP_QR_SIDE));
    let has = url.is_some();
    let dismiss = {
        let state = state.clone();
        Button::new("conexao-ip-entendi", "Entendi", Variant::Primary, t)
            .focus(&focus.dismiss_ip)
            .ring_gap(t.bg)
            .on_click(move |_, cx: &mut App| dispatch_later(&state, Msg::DismissIpChange, cx))
    };
    let text = div()
        .flex_1()
        .min_w(px(240.0))
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(
            div()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child(SharedString::from(format!(
                    "O IP deste computador mudou de {} para {}",
                    change.from, change.to
                ))),
        )
        // A rota do app vale em qualquer celular: no iPhone a camera abre o Safari, que nao ve o
        // app instalado (o PWA tem armazenamento proprio), entao o QR so serve lido de dentro dele.
        .child(div().child(
            "Celulares pareados precisam do endereço novo. No app: Ajustes › Sincronizar com o hub › \
             Mudar endereço › Ler o QR code.",
        ))
        .child(muted(t, 12.0, "Ou abra este link no celular:"))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(10.0))
                .min_w_0()
                .child(div().flex_1().min_w(px(200.0)).child(ca_field(t, url)))
                .child(
                    div().flex_none().child(
                        copy_button(
                            t,
                            app,
                            state,
                            &focus.copy_ip_url,
                            "conexao-copiar-ip",
                            CopyTarget::IpUpdateUrl,
                            has,
                        )
                        .ring_gap(t.bg),
                    ),
                ),
        )
        .child(muted(
            t,
            12.0,
            "Dica: reserve o IP deste computador no roteador (reserva de DHCP) para ele não \
             mudar de novo.",
        ))
        .child(div().flex().child(dismiss));
    // Mesmo aviso das outras telas (Remover, Analise): fundo `warning` a 12% e icone na cor.
    Some(
        mark(div(), "conexao-aviso-ip")
            .flex()
            .flex_row()
            .flex_wrap()
            .items_start()
            .gap(px(16.0))
            .px(px(16.0))
            .py(px(14.0))
            .rounded(px(14.0))
            .bg(t.warning.opacity(0.12))
            .text_size(px(13.0))
            .line_height(px(19.5))
            .child(
                div()
                    .flex_none()
                    .mt(px(1.0))
                    .child(icon(Icon::Warning, px(18.0), t.warning)),
            )
            .child(text)
            .when_some(qr, |d, q| {
                d.child(
                    mark(div().flex_none(), "conexao-aviso-ip-qr")
                        .p(px(8.0))
                        .rounded(px(12.0))
                        .bg(gpui::white())
                        .child(q),
                )
            })
            .into_any_element(),
    )
}

/// Largura minima de cada card quando Endereco e Certificado dividem a linha (grade de 2
/// colunas). Abaixo disso nao cabem, no certificado, o "Copiar" ao lado da impressao digital e o
/// "Como instalar" com o seletor Android/iPhone (estimativa: 24 + 14 de preenchimento de cada
/// lado, ~95 do titulo, 10 de vao e ~150 do seletor, com folga). Dois cards mais o vao de 20
/// somam 740 px de conteudo, ou seja, janela de 880 px com o trilho de 76 (o conteudo e a janela
/// menos 76 do trilho e 64 de preenchimento): de 880 para cima ficam lado a lado e, abaixo, a
/// linha quebra e o certificado vai para baixo do endereco, em largura cheia. Os 880 ficam
/// abaixo do minimo de 960 da janela: no app ficam sempre lado a lado (400 px cada em 960),
/// entao a quebra so aparece em teste. Com a grade em 1 ou 3 colunas a pilha ja e uma coluna so.
const STACK_CARD_MIN: f32 = 360.0;

/// Endereco e certificado: coluna unica fora das 2 colunas; com 2, uma linha que quebra quando
/// os dois cards nao cabem lado a lado (`STACK_CARD_MIN`). Cada card leva `min_w_0` para nunca
/// passar da celula: sem ele o texto sem quebra definia a largura minima e empurrava o card para
/// fora da janela.
fn stack_cards(cols: u8, address: AnyElement, certificate: AnyElement) -> Div {
    if cols == 2 {
        let half = |card: AnyElement| {
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w(px(STACK_CARD_MIN))
                .child(card)
        };
        div()
            .flex()
            .flex_row()
            .flex_wrap()
            // Cada card com a propria altura: o certificado e bem mais alto que o endereco e,
            // esticado, o card do endereco ganhava ~400 px vazios (960 px).
            .items_start()
            .gap(px(20.0))
            .child(half(address))
            .child(half(certificate))
    } else {
        div()
            .flex()
            .flex_col()
            .gap(px(20.0))
            .child(address)
            .child(certificate)
    }
}

fn muted(t: &Tokens, size: f32, text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(size))
        .text_color(t.muted)
        .child(text.into())
}

// ---- pareamento ----

fn pairing_card(
    t: &'static Tokens,
    app: &Model,
    state: &Entity<HubState>,
    focus: &ConnectionFocus,
    now: SystemTime,
) -> AnyElement {
    let up = is_up(&app.snapshot);
    let side = match (pairing_state(app, now), &app.snapshot.pairing) {
        (PairingState::Active, Some(p)) => active_side(t, app, state, focus, p, now),
        (PairingState::Expired, _) => expired_side(t, app, state, focus, up),
        _ => idle_side(t, state, focus, up),
    };
    mark_card(Card::new(t), "conexao-pareamento")
        .flex()
        .flex_col()
        .gap(px(20.0))
        // Sem `h_full`: o card tem a altura do proprio conteudo e nao estica ate a coluna vizinha
        // (Endereco + Certificado, bem mais alta). Esticado, a sobra ou virava um vazio no fim do
        // card ou, distribuida, abria ~170 px entre os passos e empurrava o "Gerar codigo" (centrado
        // na coluna do QR) para fora da primeira dobra.
        .child(card_header(t, Icon::Phone, "Parear um aparelho", None))
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap(px(28.0))
                .items_stretch()
                .child(steps_column(t))
                .child(side),
        )
        .into_any_element()
}

/// Marcas dos quatro passos do pareamento (so os testes de layout leem).
const PAIR_STEP_MARKS: [&str; 4] = [
    "conexao-pareamento-passo-1",
    "conexao-pareamento-passo-2",
    "conexao-pareamento-passo-3",
    "conexao-pareamento-passo-4",
];

/// Os quatro passos do artboard Conexao.
const STEPS: [(&str, &str); 4] = [
    (
        "Conecte o celular ao mesmo Wi-Fi",
        "O hub só aceita aparelhos da sua rede local.",
    ),
    (
        "Instale o certificado do hub",
        "Uma vez por aparelho. Veja o passo a passo em Certificado do hub.",
    ),
    ("No app, abra Ajustes", "Menu inferior › Ajustes."),
    (
        "Toque em “Sincronizar com o hub”",
        "Aponte a câmera para o QR code ou digite o código.",
    ),
];

fn steps_column(t: &'static Tokens) -> Div {
    // A linha vertical que liga os números: 2 px na cor do divisor, de 14 a 30 px das pontas.
    // Altura natural, vao fixo de 26 px: o card nao estica, entao nao ha sobra a distribuir.
    let mut list = div().relative().flex().flex_col().gap(px(26.0)).child(
        div()
            .absolute()
            .left(px(13.0))
            .top(px(14.0))
            .bottom(px(30.0))
            .w(px(2.0))
            .bg(t.divider),
    );
    for (i, (title, detail)) in STEPS.iter().enumerate() {
        list = list.child(
            mark(
                div(),
                PAIR_STEP_MARKS
                    .get(i)
                    .copied()
                    .unwrap_or("conexao-pareamento-passo-n"),
            )
            .flex()
            .gap(px(14.0))
            .items_start()
            .child(
                div()
                    .size(px(28.0))
                    .flex_none()
                    .rounded_full()
                    .bg(t.accent_900)
                    .text_color(t.accent_200)
                    // Anel de 4 px na cor do cartão: recorta a linha vertical ao redor do disco.
                    .shadow(vec![gpui::BoxShadow {
                        color: t.surface,
                        offset: gpui::point(px(0.0), px(0.0)),
                        blur_radius: px(0.0),
                        spread_radius: px(4.0),
                        inset: false,
                    }])
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(13.0))
                    .font_weight(fonts::weight(700))
                    .child(format!("{}", i + 1)),
            )
            .child(
                div()
                    .pt(px(3.0))
                    .min_w_0()
                    .child(
                        div()
                            .font_weight(fonts::weight(600))
                            .child(SharedString::from(*title)),
                    )
                    .child(muted(t, 12.0, *detail).mt(px(3.0)).line_height(px(18.0))),
            ),
        );
    }
    div()
        .flex_1()
        .min_w(px(280.0))
        .flex()
        .flex_col()
        .gap(px(22.0))
        .child(muted(
            t,
            13.0,
            "Leva menos de um minuto e só precisa ser feito uma vez por celular.",
        ))
        .child(list)
        .child(
            mark(div(), "conexao-aviso-pilula")
                .mt_auto()
                .flex()
                // Ícone na primeira linha do texto (não centrado): o aviso pode quebrar em duas.
                .items_start()
                .gap(px(10.0))
                .px(px(14.0))
                .py(px(12.0))
                .rounded(px(14.0))
                .bg(t.surface_2)
                .text_size(px(12.0))
                .line_height(px(18.0))
                .text_color(t.muted)
                .child(
                    div()
                        .flex_none()
                        .mt(px(1.0))
                        .child(icon(Icon::Info, px(16.0), t.text)),
                )
                // Sem `text_fill` a frase em uma linha so definia a largura minima da coluna e
                // passava por baixo do QR, fora da pílula.
                .child(mark(text_fill(), "conexao-aviso-texto").child(
                    "Não conectou? Confira se o certificado está instalado e se o celular \
                     não está na rede de convidados.",
                )),
        )
}

fn side_column() -> Div {
    div()
        .flex_none()
        .mx_auto()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(14.0))
}

fn generate_button(
    t: &'static Tokens,
    state: &Entity<HubState>,
    focus: &ConnectionFocus,
    label: &'static str,
    variant: Variant,
    up: bool,
    ring_gap: gpui::Hsla,
) -> Button {
    let state = state.clone();
    Button::new("conexao-gerar", label, variant, t)
        .focus(&focus.generate)
        .disabled(!up)
        .ring_gap(ring_gap)
        .on_click(move |_, cx: &mut App| dispatch_later(&state, Msg::IssueToken, cx))
}

/// Moldura de 168 px dos estados sem código (artboard Estados).
const FRAME: f32 = 168.0;

/// "Antes de gerar" (artboard Estados): nada de QR falso, só o convite para gerar.
fn idle_side(
    t: &'static Tokens,
    state: &Entity<HubState>,
    focus: &ConnectionFocus,
    up: bool,
) -> Div {
    let hint = if up {
        "O código vale por 5 minutos e só funciona na sua rede."
    } else {
        "O hub precisa estar ligado para gerar um código."
    };
    side_column()
        .w(px(QR_SIDE))
        .child(
            div()
                .size(px(FRAME))
                .rounded(px(16.0))
                .border_2()
                .border_dashed()
                .border_color(t.divider)
                .flex()
                .items_center()
                .justify_center()
                .child(icon(Icon::QrCode, px(40.0), t.muted)),
        )
        .child(muted(t, 13.0, hint).max_w(px(240.0)).text_center())
        .child(
            mark(div().flex_none(), "conexao-gerar-marca").child(generate_button(
                t,
                state,
                focus,
                "Gerar código",
                Variant::Primary,
                up,
                t.surface,
            )),
        )
}

/// "Código expirado" (artboard Estados): o QR desbotado sob uma camada escura, o último código
/// riscado e o botão para gerar outro.
fn expired_side(
    t: &'static Tokens,
    app: &Model,
    state: &Entity<HubState>,
    focus: &ConnectionFocus,
    up: bool,
) -> Div {
    let qr = app
        .qr_cache
        .as_ref()
        .and_then(|(_, m)| m.clone())
        .map(|m| qr_view(m, FRAME - 28.0));
    let last = app.pairing_last.clone().unwrap_or_default();
    side_column()
        .w(px(QR_SIDE))
        .child(
            div()
                .relative()
                .size(px(FRAME))
                .p(px(14.0))
                .rounded(px(14.0))
                .bg(gpui::white())
                .overflow_hidden()
                .child(div().opacity(0.6).when_some(qr, |d, q| d.child(q)))
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .bg(crate::gui::theme::rgba(19, 19, 19, 0.72))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(13.0))
                        .text_color(crate::gui::theme::rgba(242, 242, 242, 1.0))
                        .font_weight(fonts::weight(600))
                        .child("Código expirado"),
                ),
        )
        .child(
            div()
                .font_family("Consolas")
                .text_size(px(24.0))
                .text_color(t.muted)
                .font_weight(fonts::weight(600))
                .line_through()
                .child(SharedString::from(last)),
        )
        .child(generate_button(
            t,
            state,
            focus,
            "Gerar outro código",
            Variant::Primary,
            up,
            t.surface,
        ))
}

fn active_side(
    t: &'static Tokens,
    app: &Model,
    state: &Entity<HubState>,
    focus: &ConnectionFocus,
    p: &PairingView,
    now: SystemTime,
) -> Div {
    // A matriz vem do cache do modelo (uma vez por token). `None` = URL que não cabe num QR:
    // o código digitado ainda serve, então o quadro branco simplesmente fica sem QR.
    let qr = app
        .qr_cache
        .as_ref()
        .filter(|(url, _)| *url == p.qr_url)
        .and_then(|(_, m)| m.clone())
        .map(|m| qr_view(m, QR_SIDE));
    // Painel `surface-2` (padding 20, raio 20, gap 14) em volta da coluna inteira, como no
    // artboard Conexao: QR, "ou digite o código", "Expira em" e "Gerar outro código".
    side_column()
        .p(px(20.0))
        .rounded(px(20.0))
        .bg(t.surface_2)
        .child(
            div()
                .p(px(14.0))
                .rounded(px(14.0))
                .bg(gpui::white())
                .when_some(qr, |d, q| d.child(q)),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .items_center()
                .mt(px(4.0))
                .child(muted(t, 12.0, "ou digite o código"))
                .child(
                    div()
                        .font_family("Consolas")
                        .text_size(px(28.0))
                        .font_weight(fonts::weight(600))
                        .child(SharedString::from(code_groups(&p.display))),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .text_size(px(12.0))
                .text_color(t.muted)
                .child(icon(Icon::Timer, px(14.0), t.muted))
                .child(format!("Expira em {}", expires_label(p.expires_at, now))),
        )
        .child(generate_button(
            t,
            state,
            focus,
            "Gerar outro código",
            Variant::Outline,
            true,
            t.surface_2,
        ))
}

// ---- endereço e certificado ----

fn field(t: &'static Tokens, value: Option<String>) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .h(px(40.0))
        .flex()
        .items_center()
        .px(px(14.0))
        .rounded(px(12.0))
        .bg(t.surface_2)
        .text_size(px(13.0))
        .font_family("Consolas")
        .overflow_hidden()
        .whitespace_nowrap()
        .child(match value {
            Some(v) => div().truncate().child(SharedString::from(v)),
            None => muted(t, 13.0, "indisponível"),
        })
}

fn copy_button(
    t: &'static Tokens,
    app: &Model,
    state: &Entity<HubState>,
    handle: &FocusHandle,
    id: &'static str,
    target: CopyTarget,
    available: bool,
) -> Button {
    let state = state.clone();
    let copied = app.is_copied(target);
    Button::new(
        id,
        if copied { "Copiado" } else { "Copiar" },
        Variant::Outline,
        t,
    )
    .icon(if copied { Icon::Check } else { Icon::CopyW2 })
    .focus(handle)
    .disabled(!available)
    .ring_gap(t.surface)
    .on_click(move |_, cx: &mut App| dispatch_later(&state, Msg::Copy(target), cx))
}

fn address_card(
    t: &'static Tokens,
    app: &Model,
    state: &Entity<HubState>,
    focus: &ConnectionFocus,
) -> AnyElement {
    let url = hub_url(&app.snapshot);
    let others: Vec<String> = app
        .snapshot
        .addresses
        .iter()
        .skip(1)
        .map(ToString::to_string)
        .collect();
    let has_url = url.is_some();
    mark_card(Card::new(t), "conexao-endereco")
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(14.0))
        .child(card_header(t, Icon::Globe, "Endereço do hub", None))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.0))
                .min_w_0()
                .child(field(t, url))
                .child(div().flex_none().child(copy_button(
                    t,
                    app,
                    state,
                    &focus.copy_address,
                    "conexao-copiar-endereco",
                    CopyTarget::Address,
                    has_url,
                ))),
        )
        .child(muted(
            t,
            12.0,
            if has_url {
                "Use se o app não encontrar o hub sozinho."
            } else {
                "Sem rede local: conecte este computador ao Wi-Fi da casa."
            },
        ))
        .when(!others.is_empty(), |d| {
            d.child(muted(
                t,
                12.0,
                format!("Outros endereços: {}", others.join(", ")),
            ))
        })
        .into_any_element()
}

/// Nomes de medida dos passos de "Como instalar" (so os testes leem).
const CERT_STEP_MARKS: [&str; 3] = ["conexao-passo-1", "conexao-passo-2", "conexao-passo-3"];

/// Campo do endereco da CA: como `field`, mas o texto quebra em vez de ganhar reticencias. E o
/// endereco que a pessoa digita no celular: cortado em "http://192.168.0.5..." escondia a porta.
/// Em 12 px o endereco comum (~25 caracteres) cabe em uma linha ate nas colunas mais estreitas;
/// o pior caso (29) desce para a segunda linha, inteiro, em vez de perder o fim.
fn ca_field(t: &'static Tokens, value: Option<String>) -> Div {
    let body = match value {
        Some(v) => mark(div(), "conexao-ca-texto")
            .min_w_0()
            .child(SharedString::from(v)),
        None => muted(t, 13.0, "indisponível"),
    };
    mark(div().flex().min_w_0(), "conexao-ca-campo").child(
        div()
            .flex_1()
            .min_w_0()
            .min_h(px(40.0))
            .flex()
            .items_center()
            .px(px(12.0))
            .py(px(8.0))
            .rounded(px(12.0))
            .bg(t.surface)
            .text_size(px(12.0))
            .font_family("Consolas")
            .child(body),
    )
}

/// Endereco da pagina da CA (`http://<ip>:<porta>/`) com "Copiar" e um QR: e o que o celular abre
/// para tocar em "Baixar certificado". Sem rede o campo diz "indisponivel" e nao ha QR.
fn ca_address(
    t: &'static Tokens,
    app: &Model,
    state: &Entity<HubState>,
    focus: &ConnectionFocus,
) -> Div {
    let url = ca_url(&app.snapshot);
    let has = url.is_some();
    let url_now = url.clone();
    let qr = app
        .ca_qr_cache
        .as_ref()
        .filter(|(u, _)| Some(u) == url_now.as_ref())
        .and_then(|(_, m)| m.clone())
        .map(|m| qr_view(m, CA_QR_SIDE));
    let copy = mark(div().flex_none(), "conexao-copiar-ca").child(
        // O botao esta sobre o painel `surface-2`: o anel de foco abre o vao nessa cor, e nao na
        // do card.
        copy_button(
            t,
            app,
            state,
            &focus.copy_ca,
            "conexao-copiar-ca",
            CopyTarget::CaAddress,
            has,
        )
        .ring_gap(t.surface_2),
    );
    // O endereco ocupa a largura inteira da coluna e o "Copiar" desce para a linha de baixo (ao
    // lado do QR, quando ha): lado a lado o campo sobrava ~100 px e cortava "http://192.168.0.5..."
    // sem mostrar a porta, que e justo o que a pessoa digita no celular.
    let below = match qr {
        // `flex_wrap`: na coluna estreita (1180 px) o QR, a frase e o "Copiar" nao cabem lado a
        // lado e a frase desce com o botao, em vez de o botao sair do card.
        Some(q) => div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(12.0))
            .min_w_0()
            .child(
                // Fundo branco nos dois temas, como o QR do pareamento.
                mark(div().flex_none(), "conexao-ca-qr")
                    .p(px(8.0))
                    .rounded(px(12.0))
                    .bg(gpui::white())
                    .child(q),
            )
            .child(
                mark(text_fill(), "conexao-ca-dica")
                    .min_w(px(CA_HINT_MIN))
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap(px(10.0))
                    .child(muted(t, 12.0, "Ou aponte a câmera do celular para o QR."))
                    .child(copy),
            ),
        None => div().flex().child(copy),
    };
    mark(div(), "conexao-ca-endereco")
        .flex()
        .flex_col()
        .min_w_0()
        .gap(px(10.0))
        .py(px(6.0))
        .child(ca_field(t, url))
        .child(below)
}

fn certificate_card(
    t: &'static Tokens,
    app: &Model,
    state: &Entity<HubState>,
    focus: &ConnectionFocus,
) -> AnyElement {
    let label = fingerprint_label(app.snapshot.ca_fingerprint.as_deref());
    let has = label.is_some();
    let os = app.cert_os;
    let steps = certificate_steps(os);
    let picker = {
        let toggle = state.clone();
        let pick = state.clone();
        SelectPill::new(
            "conexao-os",
            "Ver como",
            vec!["Android".into(), "iPhone".into()],
            usize::from(os == PhoneOs::Iphone),
            app.cert_menu_open,
            t,
        )
        .ring_gap(t.surface_2)
        .focus_handles(&focus.os_trigger, focus.os.clone())
        .on_toggle(move |_, cx: &mut App| dispatch_later(&toggle, Msg::ToggleCertMenu, cx))
        .on_pick(move |i, _, cx: &mut App| {
            let os = if i == 1 {
                PhoneOs::Iphone
            } else {
                PhoneOs::Android
            };
            dispatch_later(&pick, Msg::ConnectOs(os), cx);
        })
    };
    let mut list = div().flex().flex_col().gap(px(4.0));
    for (i, step) in steps.iter().enumerate() {
        list = list.child(
            mark(
                div(),
                CERT_STEP_MARKS.get(i).copied().unwrap_or("conexao-passo-n"),
            )
            .flex()
            .gap(px(8.0))
            .text_size(px(12.0))
            .line_height(px(20.0))
            .text_color(t.muted)
            .child(format!("{}.", i + 1))
            .child(text_fill().child(SharedString::from(*step))),
        );
        // O passo 1 manda abrir "o endereço abaixo": ele aparece logo depois do passo, antes do
        // passo 2, e nao no fim da lista.
        if i == 0 {
            list = list.child(ca_address(t, app, state, focus));
        }
    }
    mark_card(Card::new(t), "conexao-certificado")
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(14.0))
        .child(card_header(
            t,
            Icon::ShieldCheck,
            "Certificado do hub",
            None,
        ))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.0))
                .min_w_0()
                .child(field(t, label))
                .child(
                    mark(div().flex_none(), "conexao-copiar-impressao").child(copy_button(
                        t,
                        app,
                        state,
                        &focus.copy_fingerprint,
                        "conexao-copiar-impressao",
                        CopyTarget::Fingerprint,
                        has,
                    )),
                ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .min_w_0()
                .gap(px(10.0))
                .p(px(14.0))
                .rounded(px(16.0))
                .bg(t.surface_2)
                .child(
                    div()
                        .flex()
                        // Se faltar largura o seletor desce para a linha de baixo em vez de sair
                        // do card.
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap(px(10.0))
                        .child(
                            div()
                                .text_size(px(13.0))
                                .font_weight(fonts::weight(600))
                                .child("Como instalar"),
                        )
                        .child(mark(div().flex_none(), "conexao-seletor-os").child(picker)),
                )
                .child(list),
        )
        .into_any_element()
}

// ---- usuários e atividade ----

fn users_card(
    t: &'static Tokens,
    app: &Model,
    state: &Entity<HubState>,
    focus: &ConnectionFocus,
) -> AnyElement {
    let now = time::OffsetDateTime::now_utc();
    let people: Vec<_> = app.visible_people().collect();
    let right = muted(t, 13.0, devices_count(people.len())).into_any_element();
    let mut card = Card::new(t).h_full().flex().flex_col().child(card_header(
        t,
        Icon::People,
        "Usuários conectados",
        Some(right),
    ));
    if people.is_empty() {
        card = card.child(div().pt(px(12.0)).child(EmptyState::new(
            Icon::Phone,
            "Nenhum aparelho conectado",
            "Gere um código ao lado e siga os passos no celular.",
            t,
        )));
    }
    for (i, p) in people.iter().enumerate() {
        let (sync, warn) = sync_label(p.last_seen_at.as_deref(), now);
        let remove = {
            let state = state.clone();
            let id = p.device_id.clone();
            let b = Button::new(
                SharedString::from(format!("conexao-remover-{i}")),
                "Remover",
                Variant::Outline,
                t,
            )
            .ring_gap(t.surface)
            .on_click(move |_, cx: &mut App| {
                dispatch_later(&state, Msg::AskRemove(id.clone()), cx);
            });
            match focus.remove.get(i) {
                Some(h) => b.focus(h),
                None => b,
            }
        };
        card = card.child(
            div()
                .flex()
                .items_center()
                .gap(px(14.0))
                .py(px(14.0))
                .mt(px(if i == 0 { 12.0 } else { 0.0 }))
                .border_t_1()
                .border_color(t.divider)
                .child(
                    Avatar::new(
                        p.display_name.clone(),
                        p.color.clone().unwrap_or_default(),
                        t,
                    )
                    .photo_bytes(app.device_photo(&p.device_id).map(|a| &a.bytes))
                    .size(44.0),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .font_weight(fonts::weight(600))
                                .truncate()
                                .child(SharedString::from(p.display_name.clone())),
                        )
                        .child(muted(t, 12.0, p.device_name.clone()).mt(px(2.0)).truncate())
                        .child(
                            div()
                                .text_size(px(12.0))
                                .text_color(if warn { t.warning } else { t.muted })
                                .child(SharedString::from(sync)),
                        ),
                )
                .child(remove),
        );
    }
    card.child(
        muted(
            t,
            12.0,
            "Para adicionar um celular, use o pareamento acima.",
        )
        .mt_auto()
        .pt(px(12.0)),
    )
    .into_any_element()
}

fn activity_card(t: &'static Tokens, app: &Model, now: SystemTime) -> AnyElement {
    let right = muted(t, 13.0, format!("Últimas {ACTIVITY_SHOWN} entradas")).into_any_element();
    let mut list = div()
        .id("conexao-atividade")
        .flex()
        .flex_col()
        .max_h(px(300.0))
        .overflow_y_scroll();
    for (i, e) in app
        .snapshot
        .activity
        .iter()
        .take(ACTIVITY_SHOWN)
        .enumerate()
    {
        let (color, dot) = match e.kind {
            ActivityKind::Warning => (t.warning, true),
            ActivityKind::Error => (t.danger, true),
            ActivityKind::Info | ActivityKind::Sync => (t.text, false),
        };
        list = list.child(
            div()
                .flex()
                .gap(px(14.0))
                .py(px(10.0))
                .border_t_1()
                .border_color(t.divider)
                .text_size(px(13.0))
                .child(
                    div()
                        .w(px(92.0))
                        .flex_none()
                        .font_family("Consolas")
                        .text_size(px(12.0))
                        .text_color(t.muted)
                        .child(SharedString::from(activity_time(e.at, now, app.offset))),
                )
                .child(
                    // `flex_1` + `min_w_0`: a linha ocupa o que sobra ao lado da hora e pode
                    // encolher abaixo do texto, que entao termina em reticencias em vez de ser
                    // cortado seco. O ponto fica centrado na linha: `items_baseline` o alinhava
                    // pela borda de baixo (ele nao tem texto), e ele descia do texto.
                    mark(div(), "atv-linha")
                        .id(SharedString::from(format!("atv-{i}")))
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .text_color(color)
                        .when(dot, |d| {
                            d.child(
                                mark(div(), "atv-ponto")
                                    .size(px(7.0))
                                    .flex_none()
                                    .rounded_full()
                                    .bg(color),
                            )
                        })
                        .child(
                            mark(div(), "atv-texto")
                                .min_w_0()
                                .truncate()
                                .child(SharedString::from(e.text.clone())),
                        ),
                ),
        );
    }
    if app.snapshot.activity.is_empty() {
        list = list.child(muted(t, 13.0, "Nada aconteceu ainda."));
    }
    mark_card(Card::new(t), "conexao-atividade-card")
        .h_full()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(card_header(t, Icon::Pulse, "Atividade", Some(right)))
        .child(list)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grade_de_tres_colunas_e_uma_coluna() {
        assert_eq!(cell(3, Area::Pairing), (1, 3, 1));
        assert_eq!(cell(3, Area::Stack), (3, 4, 1));
        assert_eq!(cell(3, Area::Activity), (2, 4, 2));
        // Duas colunas: pareamento nas duas, pilha em linha, usuários e atividade lado a lado.
        assert_eq!(cell(2, Area::Pairing), (1, 3, 1));
        assert_eq!(cell(2, Area::Stack), (1, 3, 2));
        assert_eq!(cell(2, Area::Users), (1, 2, 3));
        assert_eq!(cell(2, Area::Activity), (2, 3, 3));
        // Uma coluna: cada bloco na sua linha.
        let rows: Vec<i16> = [Area::Pairing, Area::Stack, Area::Users, Area::Activity]
            .iter()
            .map(|a| cell(1, *a).2)
            .collect();
        assert_eq!(rows, vec![1, 2, 3, 4]);
        assert_eq!(cell(1, Area::Users), (1, 2, 3));
    }

    #[test]
    fn contagem_de_aparelhos() {
        assert_eq!(devices_count(0), "0 aparelhos");
        assert_eq!(devices_count(1), "1 aparelho");
        assert_eq!(devices_count(3), "3 aparelhos");
    }

    // ---- montagem ----

    use std::time::Duration;

    use gpui::{Render, TestAppContext, Window};

    use crate::hub::snapshot::{ActivityEntry, Snapshot, Status};
    use crate::ui_model::app::Screen;
    use crate::ui_model::app::tests::{app_with, app_with_two_people};
    use crate::ui_model::window::Size;

    struct Probe {
        state: Entity<HubState>,
        focus: ConnectionFocus,
        dark: bool,
    }

    impl Render for Probe {
        fn render(&mut self, _: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
            let app = &self.state.read(cx).app;
            div()
                .w(px(1200.0))
                .h(px(1400.0))
                .flex()
                .flex_col()
                .child(render(Tokens::of(self.dark), app, &self.state, &self.focus))
        }
    }

    fn mount(mut app: Model, dark: bool, width: f32) {
        app.window_size = Size::new(width, 900.0);
        let mut cx = TestAppContext::single();
        let state = cx.new(|_| HubState::new(app));
        let (_view, window) = cx.add_window_view(|_, cx| Probe {
            state,
            focus: ConnectionFocus::new(cx),
            dark,
        });
        window.update(|w, cx| w.draw(cx).clear(cx));
    }

    fn running_app(dir: &std::path::Path) -> Model {
        let snap = Snapshot {
            status: Status::Running,
            addresses: vec![std::net::Ipv4Addr::new(192, 168, 0, 12)],
            https_port: 7777,
            http_port: 7778,
            ca_fingerprint: Some("4F:9A:11:22:33:44:E2:07".into()),
            activity: vec![ActivityEntry {
                at: SystemTime::now(),
                kind: ActivityKind::Warning,
                text: "Conexão recusada".into(),
            }],
            ..Snapshot::default()
        };
        let (mut app, _rx, _tx) = app_with(snap, dir.to_path_buf());
        app.screen = Screen::Connection;
        app
    }

    /// O `?https=<porta>` sobe o QR para a versao 4 nos IPs comuns (192.168.x.y). O `qr_view`
    /// tem lado fixo, entao o layout da tela nao muda; o que muda e o modulo, e ele tem de
    /// continuar inteiro (4 px no QR ativo, 3 px no expirado) e o desenho caber no quadro.
    #[test]
    fn qr_com_a_porta_https_cabe_no_quadro_com_o_mesmo_modulo() {
        use crate::gui::qr::{module_px, modules_with_quiet};
        for url in [
            "http://192.168.0.5:7778/p/ABCDEF",
            "http://10.0.0.7:7778/p/ABCDEF?https=7777",
            "http://192.168.0.12:7778/p/483921?https=7777",
            "http://255.255.255.255:65535/p/ABCDEF?https=65535",
        ] {
            let m = crate::ui_model::qr::matrix(url).unwrap();
            for (side, module) in [(QR_SIDE, 4.0), (FRAME - 28.0, 3.0)] {
                assert_eq!(module_px(&m, side), module, "{url} em {side}");
                let used = module * modules_with_quiet(&m) as f32;
                assert!(used <= side, "{url}: {used} > {side}");
            }
        }
    }

    fn seen_app(dir: &std::path::Path) -> Model {
        let mut app = running_app(dir);
        let mut snap = app.snapshot.clone();
        snap.pairing = Some(PairingView {
            token: "483921".into(),
            display: "483 921".into(),
            expires_at: SystemTime::now() + Duration::from_secs(270),
            qr_url: "http://192.168.0.12:7778/p/483921?https=7777".into(),
        });
        let _ = crate::ui_model::app::update(&mut app, Msg::Snapshot(Box::new(snap)));
        assert!(app.qr_cache.as_ref().is_some_and(|(_, m)| m.is_some()));
        app
    }

    #[test]
    fn monta_os_tres_estados_do_pareamento_e_os_vazios() {
        for dark in [true, false] {
            for width in [1440.0, 900.0, 700.0] {
                let dir = tempfile::tempdir().unwrap();
                // Antes de gerar.
                mount(running_app(dir.path()), dark, width);
                // Ativo.
                // O snapshot passa pelo `update` (como em producao) para o `step` marcar a
                // visita e guardar o QR: sem isso o `qr_view` nunca e desenhado.
                let mut app = seen_app(dir.path());
                let _ = crate::ui_model::app::update(&mut app, Msg::ToggleCertMenu);
                mount(app, dark, width);
                // Expirado: o codigo sumiu do snapshot depois de visto (QR ainda em cache).
                let mut app = seen_app(dir.path());
                let mut snap = app.snapshot.clone();
                snap.pairing = None;
                let _ = crate::ui_model::app::update(&mut app, Msg::Snapshot(Box::new(snap)));
                assert!(app.pairing_seen && app.pairing_last.is_some());
                mount(app, dark, width);
            }
        }
        // Com aparelhos.
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _rx, _tx) = app_with_two_people(dir.path());
        app.screen = Screen::Connection;
        mount(app, true, 1440.0);
    }

    // ---- medidas ----

    /// Mesma tela numa area de conteudo de `width` px (a janela menos a lateral e o preenchimento).
    struct SizedProbe {
        state: Entity<HubState>,
        focus: ConnectionFocus,
        width: f32,
    }

    impl Render for SizedProbe {
        fn render(&mut self, _: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
            let app = &self.state.read(cx).app;
            div()
                .w(px(self.width))
                .h(px(1400.0))
                .flex()
                .flex_col()
                .child(render(Tokens::of(true), app, &self.state, &self.focus))
        }
    }

    /// Monta a Conexao numa janela de `window` px e devolve os limites pedidos pelo nome.
    fn measure(
        mut app: Model,
        window: f32,
        names: &[&'static str],
    ) -> (f32, Vec<gpui::Bounds<gpui::Pixels>>) {
        use crate::gui::root::CONTENT_PAD_X;
        use crate::gui::shell::sidebar::{RAIL_WIDTH, WIDTH};
        app.window_size = Size::new(window, 640.0);
        let side = if crate::ui_model::shell::is_rail(window) {
            RAIL_WIDTH
        } else {
            WIDTH
        };
        let width = window - side - 2.0 * CONTENT_PAD_X;
        let mut cx = TestAppContext::single();
        let state = cx.new(|_| HubState::new(app));
        let (_view, win) = cx.add_window_view(|_, cx| SizedProbe {
            state,
            focus: ConnectionFocus::new(cx),
            width,
        });
        win.update(|w, cx| w.draw(cx).clear(cx));
        let found = names
            .iter()
            .map(|n| {
                win.debug_bounds(n)
                    .unwrap_or_else(|| panic!("{n} a {window}"))
            })
            .collect();
        (width, found)
    }

    fn right(b: &gpui::Bounds<gpui::Pixels>) -> f32 {
        f32::from(b.origin.x + b.size.width)
    }

    fn bottom(b: &gpui::Bounds<gpui::Pixels>) -> f32 {
        f32::from(b.origin.y + b.size.height)
    }

    #[test]
    fn certificado_cabe_na_janela_e_empilha_quando_estreita() {
        // 960 e o minimo do hub: duas colunas na grade e os dois cards lado a lado, sem passar
        // da area de conteudo e com o "Copiar" e o seletor dentro do card do certificado.
        for window in [960.0_f32, 880.0, 800.0, 760.0] {
            let dir = tempfile::tempdir().unwrap();
            let (width, b) = measure(
                running_app(dir.path()),
                window,
                &[
                    "conexao-endereco",
                    "conexao-certificado",
                    "conexao-copiar-impressao",
                    "conexao-seletor-os",
                ],
            );
            let (address, cert, copy, picker) = (&b[0], &b[1], &b[2], &b[3]);
            assert!(
                right(cert) <= width + 0.5,
                "{window}: certificado fora: {}",
                right(cert)
            );
            assert!(right(copy) <= right(cert), "{window}: Copiar fora do card");
            assert!(
                right(picker) <= right(cert),
                "{window}: seletor fora do card"
            );
            let side_by_side = bottom(address) > f32::from(cert.origin.y) + 0.5
                && f32::from(address.origin.y) < bottom(cert) - 0.5;
            // Duas colunas de 360 mais o vao de 20: de 880 para cima cabem lado a lado.
            assert_eq!(side_by_side, window >= 880.0, "{window}: lado a lado?");
        }
    }

    /// O app como o `update` o deixa com a Conexao aberta: e ele que guarda o QR da CA.
    fn with_ca_qr(mut app: Model) -> Model {
        let snap = app.snapshot.clone();
        let _ = crate::ui_model::app::update(&mut app, Msg::Snapshot(Box::new(snap)));
        app
    }

    /// O card do pareamento tem a altura do conteudo (nao estica ate a coluna do lado, Endereco +
    /// Certificado): o aviso "Nao conectou?" fica no fim do card, sem um vazio embaixo dele. E, com
    /// os cards lado a lado em 2 colunas, o do endereco nao ganha a altura do certificado.
    #[test]
    fn sobra_de_altura_nao_vira_vazio_no_fim_dos_cards() {
        use crate::gui::components::card;
        for window in [1440.0_f32, 1180.0] {
            let dir = tempfile::tempdir().unwrap();
            let app = with_ca_qr(running_app(dir.path()));
            let (_, b) = measure(app, window, &["conexao-pareamento", "conexao-aviso-pilula"]);
            let (card_b, pilula) = (&b[0], &b[1]);
            let vazio = bottom(card_b) - card::PADDING - bottom(pilula);
            assert!(
                vazio.abs() <= 1.0,
                "{window}: vazio de {vazio} px no fim do card"
            );
        }
        let dir = tempfile::tempdir().unwrap();
        let app = with_ca_qr(running_app(dir.path()));
        let (_, b) = measure(app, 960.0, &["conexao-endereco", "conexao-certificado"]);
        assert!(
            b[0].size.height < b[1].size.height,
            "endereco esticado ate a altura do certificado: {:?} x {:?}",
            b[0].size,
            b[1].size
        );
    }

    /// Sem codigo, os passos mantem a altura natural (vao de 26 px entre eles, nao a sobra do card
    /// esticado) e o "Gerar codigo" fica logo abaixo da moldura, perto do topo do card: a sobra de
    /// altura nao pode empurrar o botao para fora da primeira dobra.
    #[test]
    fn passos_do_pareamento_com_altura_natural_e_botao_perto_do_topo() {
        for window in [1440.0_f32, 1180.0, 960.0] {
            let dir = tempfile::tempdir().unwrap();
            let app = with_ca_qr(running_app(dir.path()));
            let (_, b) = measure(
                app,
                window,
                &[
                    "conexao-pareamento",
                    "conexao-pareamento-passo-1",
                    "conexao-pareamento-passo-2",
                    "conexao-pareamento-passo-3",
                    "conexao-pareamento-passo-4",
                    "conexao-gerar-marca",
                ],
            );
            for pair in b[1..5].windows(2) {
                let gap = f32::from(pair[1].origin.y) - bottom(&pair[0]);
                assert!(
                    (gap - 26.0).abs() <= 1.0,
                    "{window}: vao de {gap} px entre passos (natural: 26)"
                );
            }
            // Primeira dobra: a janela de teste nao tem barra nem cabecalho, entao soma-se o que
            // fica acima do card na janela de verdade (barra de titulo, preenchimento de 28 px,
            // cabecalho da tela de ~64 px e o vao de 20 px).
            let acima = crate::gui::shell::titlebar::HEIGHT + 28.0 + 64.0 + 20.0;
            let (card_b, button) = (&b[0], &b[5]);
            let altura_janela = if window >= 1440.0 { 900.0 } else { 800.0 };
            assert!(
                bottom(button) + acima <= altura_janela,
                "{window}: Gerar codigo em y={} de {altura_janela}",
                bottom(button) + acima
            );
            // O aviso "Nao conectou?" fecha o card: inteiro em 1440x900 (em 1180 a coluna e mais
            // estreita, o aviso quebra mais e o fim do card encosta na dobra).
            assert!(
                window < 1440.0 || bottom(card_b) + acima <= altura_janela,
                "{window}: card termina em y={} de {altura_janela}",
                bottom(card_b) + acima
            );
        }
    }

    #[test]
    fn endereco_da_ca_fica_logo_abaixo_do_passo_um_nos_dois_sistemas() {
        for os in [PhoneOs::Android, PhoneOs::Iphone] {
            for window in [1440.0_f32, 1180.0, 960.0] {
                let dir = tempfile::tempdir().unwrap();
                let mut app = with_ca_qr(running_app(dir.path()));
                app.cert_os = os;
                assert!(app.ca_qr_cache.as_ref().is_some_and(|(_, m)| m.is_some()));
                let (_, b) = measure(
                    app,
                    window,
                    &[
                        "conexao-certificado",
                        "conexao-passo-1",
                        "conexao-ca-endereco",
                        "conexao-copiar-ca",
                        "conexao-ca-qr",
                        "conexao-passo-2",
                        "conexao-ca-campo",
                        "conexao-ca-dica",
                        "conexao-ca-texto",
                    ],
                );
                let (cert, step1, addr, copy, qr, step2) =
                    (&b[0], &b[1], &b[2], &b[3], &b[4], &b[5]);
                let (campo, dica, texto) = (&b[6], &b[7], &b[8]);
                let ctx = format!("{os:?} a {window}");
                // Logo abaixo do passo 1 e antes do passo 2.
                assert!(f32::from(addr.origin.y) >= bottom(step1) - 0.5, "{ctx}");
                assert!(bottom(addr) <= f32::from(step2.origin.y) + 0.5, "{ctx}");
                // Tudo dentro do card do certificado.
                // O endereco tem a largura da coluna (nao o que sobra ao lado do "Copiar") e cabe
                // numa linha so: cortado ou quebrado escondia a porta.
                assert!(
                    f32::from(texto.size.height) < 25.0,
                    "{ctx}: endereco em mais de uma linha ({:?})",
                    texto.size
                );
                assert!(
                    (right(campo) - right(addr)).abs() <= 0.5,
                    "{ctx}: campo nao ocupa a coluna"
                );
                // A frase do QR quebra dentro da caixa, e o "Copiar" fica abaixo do endereco.
                assert!(right(dica) <= right(addr) + 0.5, "{ctx}: frase do QR fora");
                assert!(
                    f32::from(copy.origin.y) >= bottom(campo) - 0.5,
                    "{ctx}: Copiar nao desceu"
                );
                for (name, el) in [
                    ("endereco", addr),
                    ("copiar", copy),
                    ("qr", qr),
                    ("dica", dica),
                ] {
                    assert!(right(el) <= right(cert) + 0.5, "{ctx}: {name} fora do card");
                    assert!(
                        bottom(el) <= bottom(cert) + 0.5,
                        "{ctx}: {name} abaixo do card"
                    );
                }
            }
        }
    }

    #[test]
    fn sem_rede_o_endereco_da_ca_diz_indisponivel_e_nao_tem_qr() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = running_app(dir.path());
        app.snapshot.addresses.clear();
        let app = with_ca_qr(app);
        assert!(app.ca_qr_cache.is_none());
        let mut cx = TestAppContext::single();
        let mut app = app;
        app.window_size = Size::new(1440.0, 900.0);
        let state = cx.new(|_| HubState::new(app));
        let (_view, window) = cx.add_window_view(|_, cx| Probe {
            state,
            focus: ConnectionFocus::new(cx),
            dark: true,
        });
        window.update(|w, cx| w.draw(cx).clear(cx));
        assert!(window.debug_bounds("conexao-ca-endereco").is_some());
        assert!(window.debug_bounds("conexao-ca-qr").is_none());
    }

    /// O QR do endereco da CA tem de dar modulo inteiro de 4 px em qualquer IP e porta possiveis
    /// (o `qr_view` borra com modulo fracionario).
    #[test]
    fn qr_da_ca_cabe_com_modulo_inteiro_em_qualquer_endereco() {
        use crate::gui::qr::{module_px, modules_with_quiet};
        for url in [
            "http://10.0.0.7:7778/",
            "http://192.168.0.12:7778/",
            "http://255.255.255.255:65535/",
        ] {
            let m = crate::ui_model::qr::matrix(url).unwrap();
            assert_eq!(module_px(&m, CA_QR_SIDE), 4.0, "{url}");
            assert!(4.0 * modules_with_quiet(&m) as f32 <= CA_QR_SIDE, "{url}");
        }
    }

    #[test]
    fn qr_da_troca_de_ip_cabe_com_modulo_inteiro_em_qualquer_endereco() {
        use crate::gui::qr::{module_px, modules_with_quiet};
        for url in [
            "https://luizfer1.github.io/homefinance/#hub=1.1.1.1:1",
            "https://luizfer1.github.io/homefinance/#hub=192.168.0.6:7777",
            "https://luizfer1.github.io/homefinance/#hub=255.255.255.255:65535",
        ] {
            let m = crate::ui_model::qr::matrix(url).unwrap();
            assert_eq!(module_px(&m, IP_QR_SIDE), 4.0, "{url}");
            assert!(4.0 * modules_with_quiet(&m) as f32 <= IP_QR_SIDE, "{url}");
        }
    }

    /// Monta a Conexao e diz quais nomes de medida foram desenhados.
    fn drawn(mut app: Model, dark: bool, width: f32, names: &[&'static str]) -> Vec<bool> {
        app.window_size = Size::new(width, 900.0);
        let mut cx = TestAppContext::single();
        let state = cx.new(|_| HubState::new(app));
        let (_view, window) = cx.add_window_view(|_, cx| Probe {
            state,
            focus: ConnectionFocus::new(cx),
            dark,
        });
        window.update(|w, cx| w.draw(cx).clear(cx));
        names
            .iter()
            .map(|n| window.debug_bounds(n).is_some())
            .collect()
    }

    #[test]
    fn aviso_de_troca_de_ip_aparece_com_qr_nos_dois_temas_e_some_sem_aviso() {
        use crate::hub::snapshot::IpChange;
        const NAMES: [&str; 2] = ["conexao-aviso-ip", "conexao-aviso-ip-qr"];
        for dark in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let mut app = running_app(dir.path());
            let mut snap = app.snapshot.clone();
            snap.ip_changed = Some(IpChange {
                from: std::net::Ipv4Addr::new(192, 168, 0, 5),
                to: std::net::Ipv4Addr::new(192, 168, 0, 12),
            });
            let _ = crate::ui_model::app::update(&mut app, Msg::Snapshot(Box::new(snap)));
            assert!(app.ip_qr_cache.as_ref().is_some_and(|(_, m)| m.is_some()));
            assert_eq!(drawn(app, dark, 960.0, &NAMES), vec![true, true]);
        }
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            drawn(running_app(dir.path()), true, 960.0, &NAMES),
            vec![false, false]
        );
    }

    fn app_with_activity(dir: &std::path::Path, text: &str, kind: ActivityKind) -> Model {
        let mut app = running_app(dir);
        app.snapshot.activity = vec![ActivityEntry {
            at: SystemTime::now(),
            kind,
            text: text.into(),
        }];
        app
    }

    fn center_y(b: &gpui::Bounds<gpui::Pixels>) -> f32 {
        f32::from(b.origin.y) + f32::from(b.size.height) / 2.0
    }

    #[test]
    fn aviso_longo_da_atividade_fica_na_linha_e_o_ponto_alinha_com_o_texto() {
        let long = "3 linhas ignoradas: vieram de uma versão mais nova do app, e este texto continua por muito mais do que cabe numa linha de atividade estreita";
        for window in [1440.0_f32, 960.0, 760.0] {
            let dir = tempfile::tempdir().unwrap();
            let app = app_with_activity(dir.path(), long, ActivityKind::Warning);
            let (_, b) = measure(
                app,
                window,
                &[
                    "atv-linha",
                    "atv-ponto",
                    "atv-texto",
                    "conexao-atividade-card",
                ],
            );
            let (row, dot, text, card) = (&b[0], &b[1], &b[2], &b[3]);
            // O texto nao passa da linha (reticencias), e a linha e de uma linha so.
            assert!(
                right(text) <= right(row) + 0.5,
                "{window}: texto passou da linha"
            );
            assert!(
                f32::from(text.size.height) < 24.0,
                "{window}: quebrou em varias linhas"
            );
            // Ponto centrado no texto: ate 1 px de diferenca, e nao rente a borda de baixo.
            assert!(
                (center_y(dot) - center_y(text)).abs() <= 1.0,
                "{window}: ponto em {} e texto em {}",
                center_y(dot),
                center_y(text)
            );
            assert!(
                right(row) <= right(card) + 0.5,
                "{window}: linha fora do card"
            );
        }
    }

    /// Linha curta com ponto (aviso) e sem ponto (informacao): o texto curto nao e esticado nem
    /// cortado.
    #[test]
    fn aviso_curto_da_atividade_cabe_inteiro() {
        let dir = tempfile::tempdir().unwrap();
        let app = app_with_activity(
            dir.path(),
            "1 linha ignorada: veio de uma versão mais nova do app",
            ActivityKind::Warning,
        );
        let (_, b) = measure(app, 1440.0, &["atv-linha", "atv-texto"]);
        // Folga de sobra na linha: com `truncate()`, o texto cortado ocuparia a linha toda.
        assert!(
            right(&b[1]) < right(&b[0]) - 1.0,
            "texto curto ocupou a linha toda (cortado?)"
        );
        assert!(f32::from(b[1].size.height) < 24.0);
        let dir = tempfile::tempdir().unwrap();
        let app = app_with_activity(dir.path(), "Pixel 8 sincronizou", ActivityKind::Info);
        let (_, b) = measure(app, 1440.0, &["atv-linha", "atv-texto"]);
        assert!(right(&b[1]) < right(&b[0]) - 1.0);
    }

    #[test]
    fn aviso_de_pareamento_fica_dentro_da_pilula_com_e_sem_codigo() {
        for window in [1440.0_f32, 960.0, 760.0] {
            for with_code in [false, true] {
                let dir = tempfile::tempdir().unwrap();
                let app = if with_code {
                    seen_app(dir.path())
                } else {
                    running_app(dir.path())
                };
                let (_, b) = measure(
                    app,
                    window,
                    &["conexao-aviso-pilula", "conexao-aviso-texto"],
                );
                assert!(
                    right(&b[1]) <= right(&b[0]),
                    "{window} (codigo: {with_code}): aviso passou da pilula"
                );
            }
        }
    }
}
