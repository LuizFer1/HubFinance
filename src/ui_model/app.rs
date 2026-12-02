//! Estado e mensagens da janela. O estado e o ultimo snapshot do nucleo mais o que e da
//! propria tela: tela atual, tema, janela (id, maximizada), se esta fechando. Nada aqui e tipo de
//! toolkit: o que o toolkit precisa guardar (QR, caches, texturas) mora ao lado, no adaptador.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use time::macros::format_description;
use time::{OffsetDateTime, UtcOffset};

use crate::assistant::secret::Secret;
use crate::assistant::settings::ProviderChoice;
use crate::config::{self, ThemeMode, UiPrefs};
use crate::dashboard::contract::Book;
use crate::dashboard::dataset::{Dataset, avatar_bytes};
use crate::dashboard::desk::{DeskView, build_desk};
use crate::dashboard::grafite::{GrafiteView, build_grafite};
use crate::dashboard::list::{Filters, NONE_KEY, TypeFilter};
use crate::dashboard::people::{DeviceInfo, Person, people};
use crate::dashboard::periods::{month_label, month_window};
use crate::dashboard::view::{
    PAGE_STEP, ReservesView, TransactionsView, build_reserves, build_transactions,
};
use crate::desktop::{Desktop, DesktopEvent};
use crate::hub::snapshot::{DeviceView, Snapshot, Status, UpdateStatus};
use crate::hub::{AssistantCommand, Command, HubHandle, UpdateCommand};
use crate::store::erase::{Area, AreaSet};
use crate::ui_model::analysis::{self, awaiting_cloud_consent};
use crate::ui_model::assistant_setup::SetupStep;
use crate::ui_model::connect::{self, ConnectFlow, ConnectStep, PhoneOs, is_up};
use crate::ui_model::countdown::Countdown;
use crate::ui_model::effect::Effect;
use crate::ui_model::motion::{Motion, Scene, ShownToast};
use crate::ui_model::update_idle::{Idle, should_install};
use crate::ui_model::window::{ResizeEdge, Size, WindowId};
use crate::ui_model::{assistant_setup, keys, shell};

/// Quanto tempo "Copiado" fica no botao, como no prototipo.
pub const COPIED_FOR: Duration = Duration::from_millis(1600);

/// Quanto tempo o toast de "Desfazer" fica na tela antes de a revogacao ser enviada. Corre num
/// `Countdown`: mouse ou foco no toast param o relogio (spec 6.8).
pub const UNDO_FOR: Duration = Duration::from_secs(10);

/// Quanto tempo um aviso sem acao ("Pixel da Ana conectado") fica na tela.
pub const NOTICE_FOR: Duration = Duration::from_secs(4);

/// Remocao confirmada mas ainda nao enviada ao nucleo.
///
/// Revogacao adiada, e nao "revogar e des-revogar": durante os 10 s o celular nunca recebe
/// `401` (que a fatia 3 do app poderia tratar descartando a chave, e ai "Desfazer" mentiria).
/// Custo aceito: se o hub cair nesse prazo, a remocao nao aconteceu e a pessoa reaparece.
///
/// Apagar uma conversa da Analise usa o mesmo adiamento: um "Desfazer" so na tela, e o mesmo
/// caminho de envio (prazo, troca de tela, fechar, desligar).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingRemoval {
    /// Id do aparelho, ou da conversa em `DeleteConversation`.
    pub target_id: String,
    pub toast: String,
    /// Prazo do "Desfazer"; pausa enquanto o mouse ou o foco estao no toast (`Msg::ToastHover`).
    pub countdown: Countdown,
    /// Mouse em cima do toast. Guardado por fonte: com um so interruptor, o mouse que sai
    /// religaria o prazo com o foco de teclado ainda dentro (e o inverso).
    pub hovered: bool,
    /// Foco de teclado dentro do toast; o prazo so volta quando mouse e foco estao fora.
    pub focused: bool,
    pub action: PendingAction,
}

impl PendingRemoval {
    /// Pausa com mouse OU foco; retoma so quando os dois saem.
    fn sync_pause(&mut self, now: Instant) {
        if self.hovered || self.focused {
            self.countdown.pause(now);
        } else {
            self.countdown.resume(now);
        }
    }

    /// O aparelho que esta saindo (some da lista na hora); `None` para conversa. Pelo tipo da
    /// acao, e nao so pelo id: um id de conversa nunca pode esconder um aparelho.
    pub fn device_id(&self) -> Option<&str> {
        match self.action {
            PendingAction::Remove(_) | PendingAction::Erase(_) => Some(&self.target_id),
            PendingAction::DeleteConversation => None,
        }
    }

    /// A conversa que esta sendo apagada (some da lista na hora).
    pub fn conversation_id(&self) -> Option<&str> {
        match self.action {
            PendingAction::DeleteConversation => Some(&self.target_id),
            PendingAction::Remove(_) | PendingAction::Erase(_) => None,
        }
    }
}

/// O que sai para o nucleo quando o prazo do "Desfazer" vence. Remocao e apagar andam juntos:
/// desfazer cancela os dois, e nada foi enviado antes disso.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PendingAction {
    /// Aparelho ativo: revoga e apaga `AreaSet` (vazio = so remove, mantendo os dados).
    Remove(AreaSet),
    /// Aparelho ja removido: so apaga as areas.
    Erase(AreaSet),
    /// "Apagar" de uma conversa da Analise. Se era a aberta, ela so some da tela
    /// (`ui_model::analysis::open_conversation`): nenhum `Close` nosso sai antes do prazo, porque
    /// fechar interromperia uma resposta chegando e "Desfazer" nao a traria de volta. Outras
    /// acoes da pessoa nesse meio tempo ainda interrompem a resposta escondida, como sempre
    /// fizeram: `NewConversation` ("Conversar sobre isso"), `Open` de outra conversa e a troca
    /// de conta (que fecha a conversa da outra conta).
    DeleteConversation,
}

/// Os tres passos do fluxo "Confirmar, Dados, Revisar". Aparelho ja removido com dados
/// (`orphans`) abre direto em `Data`: nao ha o que confirmar da remocao.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RemoveStep {
    Confirm,
    Data,
    Review,
}

/// O que fazer com os dados do aparelho: tudo-ou-nada, como no design (o comando ao nucleo
/// continua recebendo um `AreaSet`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RemoveChoice {
    #[default]
    Keep,
    EraseAll,
}

/// Modal aberto para este aparelho. `Keep` (o padrao) deixa `selected` vazio e confirma direto;
/// `EraseAll` preenche `selected` com as areas que tem dados e exige passar por `Review`, em
/// vermelho, antes de qualquer envio.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoveDialog {
    pub device_id: String,
    pub step: RemoveStep,
    pub choice: RemoveChoice,
    pub selected: AreaSet,
}

/// Tamanho inicial da janela (`ui::run`); vale ate o primeiro evento de redimensionamento.
pub const INITIAL_SIZE: Size = Size::new(1440.0, 900.0);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CopyTarget {
    Address,
    /// Impressao digital da CA (tela Conexao): o dono confere com o que o celular mostra.
    Fingerprint,
    /// Pagina do guia do certificado (`http://<ip>:7778`), no passo 2 do "Conectar um celular".
    Guide,
    /// Pastas de Ajustes > Sobre: copiaveis mesmo sem rede, ao contrario dos enderecos.
    DataDir,
    LogsDir,
    /// Fallback quando o navegador nao abre: a URL das releases com "Copiar".
    ReleasesUrl,
    /// "Copiar" de uma resposta do assistente; qual delas fica em `App::copied_reply`. Nao
    /// passa por `Msg::Copy` (o texto depende da mensagem): sai por `CopyReply`.
    Reply,
    /// "Copiar prévia" de "O que o assistente vê": o texto inteiro, nunca o mascarado (e o que
    /// de fato sairia; "Ocultar valores" e so de quem olha a tela).
    Envelope,
}

/// Painel visivel da Analise na janela estreita (segmentado [Achados | Conversa]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AnalysisTab {
    #[default]
    Findings,
    Chat,
}

/// Foto decodificada e o data URI de onde veio: so decodifica de novo quando o URI muda. A
/// textura do toolkit mora no lado do toolkit, com a mesma chave.
pub struct Avatar {
    pub uri: String,
    pub bytes: Vec<u8>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Screen {
    #[default]
    Dashboard,
    Transactions,
    Reserves,
    Analysis,
    Connection,
    /// Ajustes: tema, ocultar valores, iniciar com o Windows, assistente e sobre.
    Settings,
}

impl Screen {
    /// Tela de dados da conta, com valores em R$: e onde o olho "Ocultar valores" aparece e
    /// onde Ctrl+H alterna (decisao do dono de 25/11: ocultar vale em toda tela de dados).
    /// Aparelhos e Ajustes sao do hub e nao mostram dinheiro. Um lugar so para o botao e o
    /// atalho nao divergirem.
    pub(crate) fn shows_values(self) -> bool {
        matches!(
            self,
            Screen::Dashboard | Screen::Transactions | Screen::Reserves | Screen::Analysis
        )
    }
}

pub struct App {
    pub(crate) handle: HubHandle,
    pub(crate) snapshot: Snapshot,
    /// Sobe a cada vez que o que os graficos desenharam deixa de valer (dados, mes, tema, olho,
    /// janela nova). O toolkit guarda a geometria em cache e a descarta quando o numero muda:
    /// o modelo nao conhece o cache, so avisa que ele envelheceu.
    pub(crate) charts_epoch: u32,
    pub(crate) closing: bool,
    /// Fuso local lido uma vez no `main`, antes de existirem outras threads.
    pub(crate) offset: UtcOffset,
    /// `None` enquanto nao ha janela (boot por `--autostart`, ou fechada); sem ela os botoes
    /// da barra nao fazem nada (e o `warn!` sai uma vez so).
    pub(crate) window: Option<WindowId>,
    pub(crate) warned_no_window: bool,
    /// `CloseRequested` com bandeja: a janela some mas `window` so zera no `WindowClosed`. Neste
    /// intervalo a tela Conexao nao esta visivel, e o `step` nao pode rearmar o codigo visto.
    pub(crate) window_hiding: bool,
    /// Maximizada, a moldura de redimensionar some: borda de janela maximizada nao arrasta.
    pub(crate) maximized: bool,
    /// Botao pressionado na barra de titulo e ainda sem arrasto: o arrasto so comeca quando o
    /// mouse anda, para o duplo clique (maximizar) nao ser engolido pelo laco de movimento do
    /// Windows.
    pub(crate) title_pressed: bool,
    /// A preferencia (Escuro, Claro ou Sistema); o que se desenha sai de `theme` + `system_dark`.
    pub(crate) theme: ThemeMode,
    /// O sistema esta no escuro? So pesa com `ThemeMode::System`. Nasce do registro (ou escuro,
    /// o padrao do design, quando o sistema nao diz) e segue as trocas avisadas.
    pub(crate) system_dark: bool,
    pub(crate) screen: Screen,
    /// Onde fica o `ui.json` (o diretorio de dados do hub).
    pub(crate) prefs_dir: PathBuf,
    /// Tamanho da janela: o toolkit nao tem `auto-fit`, entao a tela decide colunas por ele.
    pub(crate) window_size: Size,
    /// Linhas de "Usuarios conectados", recalculadas so quando aparelhos ou dataset mudam.
    pub(crate) people: Vec<Person>,
    /// `device_id` -> foto.
    pub(crate) avatars: HashMap<String, Avatar>,
    /// Qual campo mostra "Copiado" e ate quando.
    pub(crate) copied: Option<(CopyTarget, Instant)>,
    /// Linha sob o mouse em "Usuarios conectados" (hover de 4 %).
    pub(crate) hover_row: Option<String>,
    /// Modal "Remover ...?" (ou "Dados de ...", para aparelho ja removido) aberto.
    pub(crate) confirm_remove: Option<RemoveDialog>,
    pub(crate) pending_removal: Option<PendingRemoval>,
    /// "Depois" no aviso de aparelhos removidos com dados: so esta sessao, nada e gravado. O
    /// aviso volta na proxima abertura porque a deteccao e derivada do banco.
    pub(crate) orphans_postponed: bool,
    /// "Hoje" (`YYYY-MM-DD`) no fuso local: a unica leitura de relogio que decide algo na tela
    /// (mes corrente, tag "Parcial"). Nasce no boot e e reconferida a cada tique.
    pub(crate) today: String,
    /// Os 12 meses navegaveis (`month_window(today)`), o mais antigo primeiro.
    pub(crate) months: Vec<String>,
    /// Indice em `months`; 11 = mes corrente.
    pub(crate) month_idx: usize,
    /// Linhas da tabela de Lancamentos que a tela mostra. Vive aqui e nao no modelo da tela
    /// porque `rebuild` (snapshot novo, olho) refaz o modelo e voltaria a 50 no meio da rolagem;
    /// so mes e filtro novos voltam ao passo inicial.
    pub(crate) visible_rows: usize,
    /// Conta do dashboard (seletor Pessoal | Comercial). So estado de UI: nada e gravado, e a
    /// janela sempre abre na pessoal.
    pub(crate) book: Book,
    /// O dataset do snapshot visto por `book`: toda tela e contagem le daqui, nunca do total
    /// (`Dataset::for_book`). Recalculado em `rebuild`, junto com os modelos de tela.
    pub(crate) scope: Dataset,
    /// Filtros da tela Lancamentos; sobrevivem a troca de mes.
    pub(crate) filters: Filters,
    /// Modelos de tela, recalculados so quando dados, mes, filtros ou "hoje" mudam: desenhar
    /// um quadro nunca percorre o dataset.
    pub(crate) dashboard: GrafiteView,
    /// O Dashboard do redesenho (`dashboard::desk`), recalculado junto com `dashboard`: a tela
    /// so le este modelo, nunca o dataset.
    pub(crate) desk: DeskView,
    /// "Ver todas as N" de "Próximas saídas" abriu a lista no lugar. Volta a fechar ao trocar
    /// de mes ou de conta, nao a cada sync (fecharia na cara de quem esta lendo).
    pub(crate) upcoming_expanded: bool,
    pub(crate) transactions: TransactionsView,
    /// Tela Reservas: sem mes escolhido (saldos sao acumulados), so depende de dados e "hoje".
    pub(crate) reserves: ReservesView,
    /// Tela Analise: achados da conta aberta (`advisor`), recalculados com os dados e o "hoje".
    pub(crate) analysis: crate::advisor::Analysis,
    /// Previa "Ver o que o assistente vê" aberta: o texto exato de `envelope::render`, sem
    /// mascara (a tela mascara ao desenhar; o que sai é sempre o texto inteiro). Fica guardado
    /// para `rebuild` poder refrescá-lo: dados novos com a prévia aberta não podem deixá-la
    /// mostrando um envelope que já não é o que seria enviado.
    pub(crate) envelope_preview: Option<String>,
    /// Menu de categoria da tela Lancamentos aberto.
    pub(crate) cat_menu_open: bool,
    /// `user_id` -> foto, para as linhas e os chips de autor (`avatars` e por aparelho).
    pub(crate) user_avatars: HashMap<String, Avatar>,
    /// `open::that_detached` falhou: a linha da versao mostra a URL com "Copiar".
    pub(crate) releases_open_failed: bool,
    /// Bandeja, "iniciar com o Windows" (ou `Headless`, sem nada disso). `Rc`: o `TrayIcon`
    /// vive na thread principal, a mesma do `update`.
    pub(crate) desktop: Rc<dyn Desktop>,
    /// Ultimo texto mandado ao tooltip da bandeja.
    pub(crate) tooltip: String,
    /// Ultimo desenho mandado ao icone da bandeja; nasce `Normal`, que e o do `install`.
    pub(crate) tray_icon: crate::desktop::tray::TrayIcon,
    /// Tema da barra com que `tray_icon` foi desenhado: trocar a barra de tema sem trocar o
    /// estado deixaria o desenho claro sobre barra clara (quase invisivel).
    tray_taskbar_dark: Option<bool>,
    /// Ultimo menu mandado a bandeja (so o que o sistema aceitou); vazio ate o primeiro envio.
    tray_menu: Vec<crate::desktop::tray::MenuEntry>,
    /// O hub ja chegou a subir nesta execucao. Antes disso um `Failed` e falha de boot (janela de
    /// erro propria); depois, e uma falha de "Ligar hub" e fica no card de status.
    ever_up: bool,
    /// Mensagem da falha de boot enquanto ela vale. Fica durante o "Tentar de novo" (status
    /// `Starting`), para a janela de erro nao piscar para a janela principal e voltar.
    boot_error: Option<String>,
    /// As tres animacoes (scrim, toast, cursor) e o "Reduzir movimento".
    pub(crate) motion: Motion,
    /// "Iniciar com o Windows" como o sistema diz (cache do registro, lido no boot e depois de
    /// cada troca); `None` = sistema sem a opcao, e a secao some de Ajustes.
    pub(crate) autostart: Option<bool>,
    /// O que o `ui.json` lembra (`Some(false)` = desligado de proposito); vai junto em toda
    /// gravacao do arquivo para trocar o tema nao apagar a decisao.
    pub(crate) autostart_pref: Option<bool>,
    /// "Atualizar automaticamente" no `ui.json`; `None` = `config::AUTO_UPDATE_DEFAULT`.
    pub(crate) auto_update_pref: Option<bool>,
    /// A ultima troca da opcao falhou no sistema: a linha em Ajustes avisa.
    pub(crate) autostart_failed: bool,
    /// "Ocultar valores" (todas as telas de dados), so o estado da sessao: quem grava no
    /// `ui.json` e `hide_on_open`.
    pub(crate) hide_values: bool,
    /// Preferencia "Ocultar valores ao abrir" (o `hide_values` do `ui.json`). Separada do estado
    /// da sessao: o olho do cabecalho muda so `hide_values`, e so o interruptor de Ajustes grava.
    pub(crate) hide_on_open: bool,
    /// Texto digitado no chat da Analise.
    pub(crate) chat_input: String,
    /// Painel da Analise no segmentado da janela estreita.
    pub(crate) analysis_tab: AnalysisTab,
    /// Filtro do painel de achados (Todos/Alertas/Atenção/Bons sinais).
    pub(crate) finding_filter: analysis::FindingFilter,
    /// Quando os achados foram recalculados pela ultima vez ("Calculado neste computador às").
    pub(crate) analysis_at: Option<OffsetDateTime>,
    /// A resposta cujo "Copiar" virou "Copiado" (`CopyTarget::Reply`).
    pub(crate) copied_reply: Option<String>,
    /// Dialogo "Configurar assistente" (8.6); `None` = fechado.
    pub(crate) assistant_setup: Option<crate::ui_model::assistant_setup::AssistantSetup>,
    /// A previa de envio a nuvem aberta (8.5), pela conversa que ela mostra. Presa ao id: so
    /// aparece enquanto essa conversa for a aberta e ainda esperar aprovacao; reabrir do
    /// historico uma conversa local com a nuvem configurada nao a faz saltar sozinha.
    pub(crate) consent_preview: Option<String>,
    /// "Conversar" na nuvem pediu a previa: ela abre quando o snapshot trouxer a conversa nova.
    /// Guarda a conversa aberta no clique, para nao abrir a previa de outra que o snapshot
    /// anterior ao comando ainda traga.
    pub(crate) preview_after: Option<Option<String>>,
    /// A chave do OpenRouter que a pessoa esta digitando no dialogo. Vive so aqui e so ate o
    /// ultimo botao (`Configure` a leva ao nucleo e o campo esvazia na hora) ou ate o dialogo
    /// fechar por qualquer caminho (`close_setup`); nunca vai para log nem Debug (por isso a
    /// `Secret` nas mensagens e no comando).
    pub(crate) key_input: String,
    /// O envelope desta conta agora (nunca mascarado), recalculado so em `rebuild`: a previa, o
    /// envio e o aviso "os dados mudaram" (spec 3) leem o mesmo texto sem refazer as agregacoes
    /// a cada quadro. O aviso compara com o envelope guardado na conversa, entao vale tambem
    /// para conversa reaberta do historico e nao dispara com sync de outra conta.
    pub(crate) envelope_now: String,
    /// Quantos itens de cada grupo `envelope_now` leva, para o "Vai junto" do dialogo.
    pub(crate) envelope_counts: crate::assistant::envelope::Counts,
    /// A conversa em que a ultima mensagem pediu a previa ("Mostrar o resumo antes de enviar"):
    /// abre quando o snapshot trouxer a conversa de novo esperando aprovacao. Presa ao id.
    pub(crate) preview_next: Option<String>,
    /// "Apagar todas" armado: o segundo clique antes do prazo apaga. Expira no `Tick`, para um
    /// clique esquecido nao deixar o botao perigoso armado para sempre.
    pub(crate) confirm_delete_all: Option<Instant>,
    /// Conversas cujo `Delete` ja saiu para o nucleo e que o snapshot ainda traz: continuam
    /// escondidas ate um snapshot sem elas (senao reapareceriam por um instante depois do
    /// prazo do "Desfazer") ou ate um erro novo do assistente, quando o apagar falhou e a
    /// conversa volta junto com o aviso.
    pub(crate) deleting: HashSet<String>,
    /// Fluxo "Conectar um celular" (spec 8.4): passo, sistema escolhido e se e o dialogo ou o
    /// fluxo em tela. `None` = fechado (o fluxo em tela, sem aparelho, nasce no passo 1).
    pub(crate) connect: Option<ConnectFlow>,
    /// Pode haver um codigo valendo por causa desta visita a tela Conexao: marcado ao pedir
    /// (`IssueToken`, antes de o snapshot voltar) e ao ver um no snapshot. Sair da tela com a
    /// marca cancela o codigo no nucleo, mesmo que ele nunca tenha chegado a ser desenhado.
    pub(crate) pairing_seen: bool,
    /// O ultimo codigo (`display`) que a tela viu nesta visita: sem ele no snapshot, o cartao
    /// mostra "expirado" com ele riscado, e nao "antes de gerar". Sai da tela, zera.
    pub(crate) pairing_last: Option<String>,
    /// Matriz do QR do codigo ativo, chaveada pelo token: gerada uma vez por codigo, nao a cada
    /// quadro. `None` dentro do par = URL que nao cabe num QR.
    pub(crate) qr_cache: Option<(String, Option<crate::ui_model::qr::QrMatrix>)>,
    /// Sistema escolhido no "Ver como" do cartao do certificado. Proprio da tela: nao cria
    /// `ConnectFlow`, que tem efeitos (dialogo aberto, atalhos bloqueados, Esc cancela).
    pub(crate) cert_os: PhoneOs,
    /// Menu "Ver como" da tela Conexao aberto.
    pub(crate) cert_menu_open: bool,
    /// Aviso curto sem "Desfazer" e o prazo dele. Separado do `pending_removal` de proposito:
    /// aquele vira comando para o nucleo ao vencer, trocar de tela ou fechar.
    pub(crate) notice: Option<(String, Instant)>,
    /// O auxiliar esta sendo preparado (copia + inicio, fora do `update`): o hub so desliga
    /// depois de `InstallPrepared`. Preparar antes do `Shutdown` e o que deixa uma falha
    /// cancelavel; depois dele o hub ja estaria parado e sumiria sem aviso.
    pub(crate) install_preparing: bool,
    /// A ultima preparacao falhou: o hub ocioso nao tenta de novo sozinho (seria um laco a
    /// cada tique); so o botao "Reiniciar e atualizar" tenta.
    pub(crate) install_blocked: bool,
    /// Quando a janela viu o ultimo sync mudar, para a regra de ociosidade. A fonte e
    /// `Snapshot.last_sync_at` (todo push e pull, vazio ou rejeitado, nao so as linhas da
    /// atividade); `last_sync_entry` guarda o carimbo visto, para detectar o novo.
    last_sync: Option<Instant>,
    last_sync_entry: Option<std::time::SystemTime>,
}

#[derive(Debug, Clone)]
pub enum Msg {
    /// Em `Box`: o snapshot e grande e as outras mensagens nao precisam carregar o tamanho dele.
    Snapshot(Box<Snapshot>),
    IssueToken,
    /// Redesenha a contagem regressiva e os "ha 3 min"; confere a virada do dia.
    Tick,
    PrevMonth,
    NextMonth,
    /// "Ir para o mês atual" do vazio de Lançamentos: o último mês da janela.
    CurrentMonth,
    /// Seletor Pessoal | Comercial.
    SelectBook(Book),
    /// Olho do cabecalho (e Ctrl+H): "Ocultar valores" / "Mostrar valores".
    ToggleHideValues,
    /// Interruptor "Ocultar valores ao abrir" de Ajustes: unico que grava a preferencia.
    SetHideOnOpen(bool),
    /// Interruptor "Atualizar automaticamente": grava e avisa o nucleo.
    SetAutoUpdate(bool),
    /// "Reiniciar e atualizar": entrega o instalador ao auxiliar e so entao desliga com ordem.
    ApplyUpdate,
    /// "Procurar agora" / "Tentar de novo": acao explicita, vale com a opcao desligada.
    CheckUpdate,
    /// O auxiliar foi iniciado: agora o hub pode desligar.
    InstallPrepared,
    /// Nao foi possivel preparar o auxiliar: o hub segue ligado e a pessoa ve o motivo.
    InstallFailed(String),
    /// "Abrir pasta" de Ajustes > Sobre.
    OpenFolder(crate::ui_model::settings::FolderTarget),
    /// "Reduzir movimento" de Ajustes.
    ToggleReduceMotion,
    /// Um quadro do relogio de animacao do toolkit, so enquanto alguma animacao anda.
    Frame(Instant),
    /// "Ver todas as N" de "Próximas saídas": abre a lista inteira no card.
    ExpandUpcoming,
    /// Abre ou fecha o menu de categoria (o botao alterna, como no prototipo).
    ToggleCategoryMenu,
    CloseCategoryMenu,
    /// `None` = todas; `Some("")` = "Sem categoria".
    PickCategory(Option<String>),
    /// Chip de autor; `""` = "Sem autor".
    ToggleAuthor(String),
    /// "Todos" dos chips de autor.
    AllAuthors,
    SetType(TypeFilter),
    ClearFilters,
    /// "Carregar mais" da tabela de Lancamentos: mais um passo de linhas.
    LoadMore,
    CloseRequested,
    ForceExit,
    /// O toolkit abriu a janela e respondeu: a janela existe e pode ser consultada.
    WindowOpened(WindowId),
    /// O toolkit fechou a janela (`close_events`): o id morreu com ela.
    WindowClosed(WindowId),
    /// Bandeja, menu ou segunda execucao: abrir a janela (ou traze-la) e "Desligar o hub", o
    /// unico caminho que encerra o processo quando ha bandeja.
    Desktop(DesktopEvent),
    TitlePressed,
    TitleReleased,
    TitleMoved,
    Minimize,
    ToggleMaximize,
    Maximized(bool),
    /// A janela mudou de tamanho (arrasto, Win+seta, encaixe): guarda a largura e reconsulta
    /// se esta maximizada.
    Resized(Size),
    Resize(ResizeEdge),
    SelectScreen(Screen),
    SetTheme(ThemeMode),
    /// "Configurar" do assistente (Ajustes e o painel da Analise): abre o dialogo em passos.
    ConfigureAssistant,
    /// O sistema trocou entre escuro e claro (assinatura do toolkit), ou respondeu a
    /// consulta do boot.
    SystemTheme(bool),
    /// "Iniciar com o Windows" de Ajustes.
    SetAutostart(bool),
    Copy(CopyTarget),
    CopyExpired,
    /// "Copiar" de uma resposta do assistente (id da mensagem).
    CopyReply(String),
    /// Segmentado [Achados | Conversa] da Analise na janela estreita.
    AnalysisTab(AnalysisTab),
    /// Segmentado de filtro do painel de achados.
    SetFindingFilter(analysis::FindingFilter),
    /// "Perguntar ao assistente" num achado (indice na lista inteira).
    AskAboutFinding(usize),
    /// "Versoes no GitHub" de Ajustes > Sobre.
    OpenReleases,
    /// "Abrir página da versão": a página da release dessa versão (spec §10.5).
    OpenReleasePage(String),
    /// O sistema recusou abrir o navegador (devolvida por `Effect::OpenUrl`).
    OpenUrlFailed,
    HoverRow(String),
    UnhoverRow(String),
    AskRemove(String),
    /// Radio do passo "Dados": "Apagar tudo" marca as areas que tem dados, "Manter tudo" (o
    /// padrao) desmarca.
    ChooseRemove(RemoveChoice),
    /// "Continuar": Confirmar -> Dados; em Dados, "Manter tudo" confirma direto e "Apagar tudo"
    /// vai a Revisar; em Revisar confirma.
    RemoveContinue,
    /// "Voltar" de Revisar e de Dados (aparelho ja removido nao tem passo anterior).
    RemoveBack,
    /// Mouse entrou (`true`) ou saiu (`false`) do toast do "Desfazer".
    ToastHover(bool),
    /// Foco de teclado entrou ou saiu do toast; pausa junto com o mouse (`ToastHover`).
    ToastFocus(bool),
    CancelRemove,
    /// X do toast: dispensa o aviso. No "Desfazer" isso encerra o prazo (a remocao sai agora):
    /// fechar o toast e dar o assunto por resolvido.
    DismissToast,
    ConfirmRemove,
    UndoRemove,
    /// "Decidir" do aviso: abre o modal do primeiro aparelho removido com dados.
    DecideOrphan,
    /// "Depois" do aviso.
    PostponeOrphans,
    /// "Ver o que o assistente vê" (tela Análise).
    ShowEnvelope,
    CloseEnvelope,
    /// "Conversar sobre isso": nova conversa com o envelope atual.
    StartConversation,
    ChatInput(String),
    ChatSubmit,
    ChatStop,
    ChatRetry,
    OpenConversation(String),
    CloseConversation,
    DeleteConversation(String),
    /// "Apagar" da lista de conversas: some na hora, com "Desfazer" de 5 s, e so entao sai.
    AskDeleteConversation(String),
    /// Dois cliques: o primeiro arma (`confirm_delete_all`), o segundo apaga.
    DeleteAllConversations,
    /// "x", "Cancelar", Esc ou scrim do dialogo "Configurar assistente".
    CloseAssistantSetup,
    /// Radio do passo 1: onde roda (so rascunho).
    SetupChoice(ProviderChoice),
    /// "Continuar" do passo 1.
    SetupNext,
    /// "Voltar" do passo 2.
    SetupBack,
    /// Campo "Porta" do Ollama (so rascunho; filtra digitos).
    SetupPort(String),
    /// "Testar conexao": lista os modelos do Ollama na porta do campo.
    SetupTest,
    SetupLocalModel(String),
    /// Campo "Modelo" da nuvem (so rascunho).
    SetupCloudModel(String),
    /// "Nao permitir que o provedor guarde ou treine" (so rascunho).
    SetupDeny(bool),
    /// O ultimo botao ("Usar Ollama local", "Usar OpenRouter", "Desligar assistente").
    SetupFinish,
    /// Texto do campo da chave; `Secret` para um `{:?}` de mensagem nao vazar a chave.
    KeyInput(crate::assistant::secret::Secret),
    /// "Trocar" ao lado da chave salva: o campo abre vazio para a chave nova.
    SetupReplaceKey,
    /// Interruptor "Mostrar o resumo antes de enviar" (so rascunho).
    SetupPreviewEvery(bool),
    /// "Desligar assistente" do passo 2: escolhe "Desligado" e grava na hora.
    SetupDisable,
    /// "Remover" da chave salva (grava na hora: apagar nao precisa de previa).
    RemoveKey,
    /// "Ver previa e enviar" do pe da conversa que espera aprovacao.
    ShowCloudPreview,
    /// "Cancelar" da previa: apaga so a abertura recem-criada; o resto so fecha.
    CancelPreview,
    /// Esc ou scrim da previa: so fecha, nunca apaga.
    ClosePreview,
    /// "Enviar ao OpenRouter" da previa: a pessoa viu o que sai e libera o envio desta conversa.
    ApproveCloudSend,
    /// "Conectar um celular" (cabecalho, Resumo, vazios e bandeja): so leva a tela Conexao, que
    /// tem o pareamento fixo; nao abre dialogo nem fluxo.
    ConnectPhone,
    /// Abre o dialogo de tres passos (so a iced manda; a tela nova tem o pareamento fixo).
    OpenConnectDialog,
    /// "Continuar" / "Já instalei": entrar no passo 3 ja pede o codigo.
    ConnectNext,
    ConnectBack,
    /// Segmentado Android | iPhone do passo 2.
    ConnectOs(PhoneOs),
    /// Abre/fecha o menu "Ver como".
    ToggleCertMenu,
    /// Clique fora do menu "Ver como".
    CloseCertMenu,
    /// "x", Esc ou clique no scrim: fecha o dialogo e cancela o codigo pendente.
    ConnectClose,
    /// Desliga o servidor mantendo o processo (`Status::Off`).
    StopHub,
    /// Liga de novo o servidor parado.
    StartHub,
    /// "Tentar de novo" depois de um boot que falhou.
    RestartHub,
    /// Tecla que nenhum widget consumiu; `keys::shortcut` decide o que ela faz.
    KeyPressed(crate::ui_model::keys::KeyPress),
    /// Tab e Shift+Tab entre os campos de texto.
    FocusNext,
    FocusPrevious,
    Noop,
}

impl App {
    pub(crate) fn new(
        handle: HubHandle,
        offset: UtcOffset,
        prefs: UiPrefs,
        prefs_dir: PathBuf,
        desktop: Rc<dyn Desktop>,
    ) -> App {
        let snapshot = handle.snapshot.borrow().clone();
        // Sem resposta do sistema: o que ele dizia na ultima gravacao, ou escuro (o padrao do
        // design) se nunca houve.
        let saved = prefs.theme != ThemeMode::System || prefs.system_dark;
        let system_dark = desktop.system_dark().unwrap_or(saved);
        let taskbar_dark = desktop.taskbar_dark();
        let mut app = App {
            handle,
            snapshot,
            charts_epoch: 0,
            closing: false,
            offset,
            window: None,
            warned_no_window: false,
            window_hiding: false,
            install_preparing: false,
            install_blocked: false,
            last_sync: None,
            last_sync_entry: None,
            maximized: false,
            title_pressed: false,
            theme: prefs.theme,
            system_dark,
            screen: Screen::default(),
            prefs_dir,
            window_size: INITIAL_SIZE,
            people: Vec::new(),
            avatars: HashMap::new(),
            copied: None,
            hover_row: None,
            confirm_remove: None,
            pending_removal: None,
            orphans_postponed: false,
            today: String::new(),
            months: Vec::new(),
            month_idx: 0,
            visible_rows: PAGE_STEP,
            book: Book::Personal,
            scope: Dataset::default(),
            filters: Filters::default(),
            dashboard: GrafiteView::default(),
            desk: DeskView::default(),
            upcoming_expanded: false,
            transactions: TransactionsView::default(),
            reserves: ReservesView::default(),
            analysis: crate::advisor::Analysis::default(),
            envelope_preview: None,
            cat_menu_open: false,
            user_avatars: HashMap::new(),
            releases_open_failed: false,
            autostart: desktop.autostart(),
            autostart_pref: prefs.autostart,
            auto_update_pref: prefs.auto_update,
            autostart_failed: false,
            hide_values: prefs.hide_values,
            hide_on_open: prefs.hide_values,
            chat_input: String::new(),
            analysis_tab: AnalysisTab::Findings,
            finding_filter: analysis::FindingFilter::All,
            analysis_at: None,
            copied_reply: None,
            assistant_setup: None,
            consent_preview: None,
            preview_after: None,
            key_input: String::new(),
            envelope_now: String::new(),
            envelope_counts: crate::assistant::envelope::Counts::default(),
            preview_next: None,
            confirm_delete_all: None,
            deleting: HashSet::new(),
            connect: None,
            pairing_seen: false,
            pairing_last: None,
            qr_cache: None,
            cert_os: PhoneOs::default(),
            cert_menu_open: false,
            notice: None,
            desktop,
            tooltip: String::new(),
            tray_icon: crate::desktop::tray::TrayIcon::Normal,
            tray_taskbar_dark: taskbar_dark,
            tray_menu: Vec::new(),
            ever_up: false,
            boot_error: None,
            motion: Motion::new(prefs.reduce_motion, Instant::now()),
        };
        app.refresh_people();
        // Um nucleo que ja falhou antes de a UI nascer (porta ocupada responde em ms) nao manda
        // snapshot novo: o estado inicial decide.
        app.note_boot();
        app.sync_tray();
        app.set_today(local_today(offset));
        app
    }

    /// O que vai para o `ui.json`. Toda gravacao leva o arquivo inteiro: montar `UiPrefs` campo
    /// a campo em cada mensagem fazia trocar o tema apagar a escolha de outra opcao.
    fn prefs(&self) -> UiPrefs {
        UiPrefs {
            theme: self.theme,
            system_dark: self.theme == ThemeMode::System && self.system_dark,
            autostart: self.autostart_pref,
            auto_update: self.auto_update_pref,
            hide_values: self.hide_on_open,
            reduce_motion: self.motion.reduce(),
        }
    }

    /// Algum dialogo sobre o scrim. O mesmo criterio do Esc e dos atalhos bloqueados
    /// (`keys::shortcut`) e da pilha de `shell::root`.
    pub(crate) fn any_dialog_open(&self) -> bool {
        self.confirm_remove.is_some()
            || self.envelope_preview.is_some()
            || connect::dialog_open(self)
            || self.assistant_setup.is_some()
            || analysis::shown_consent(self).is_some()
    }

    /// O que as animacoes olham: dialogo, toast (o "Desfazer" ganha do aviso, como na tela) e
    /// resposta chegando com a Analise na tela.
    fn scene(&self) -> Scene {
        let toast = match (&self.pending_removal, &self.notice) {
            (Some(pending), _) => Some(ShownToast {
                text: pending.toast.clone(),
                undo: true,
            }),
            (None, Some((notice, _))) => Some(ShownToast {
                text: notice.clone(),
                undo: false,
            }),
            (None, None) => None,
        };
        let assistant = &self.snapshot.assistant;
        Scene {
            dialog: self.any_dialog_open(),
            toast,
            streaming: self.screen == Screen::Analysis
                && assistant.busy
                && assistant.streaming.is_some(),
        }
    }

    /// Tooltip e icone da bandeja a partir do snapshot; cada um so vai ao sistema quando muda
    /// (`Shell_NotifyIcon` a cada snapshot seria desperdicio, e trocar o icone pisca a barra).
    fn sync_tray(&mut self) {
        let active = self.snapshot.devices.iter().filter(|d| !d.revoked).count();
        let text = crate::desktop::tray::tooltip(&self.snapshot.status, active);
        // O cache so guarda o que o sistema aceitou: recusado, o proximo snapshot ou tique
        // tenta de novo, em vez de a bandeja ficar presa no estado velho.
        if text != self.tooltip && self.desktop.set_tooltip(&text) {
            self.tooltip = text;
        }
        let menu = crate::desktop::tray::menu_entries(&self.snapshot.status, self.autostart);
        if menu != self.tray_menu && self.desktop.set_menu(&menu) {
            self.tray_menu = menu;
        }
        let icon = crate::desktop::tray::icon_for(&self.snapshot.status);
        let bar = self.desktop.taskbar_dark();
        if (icon != self.tray_icon || bar != self.tray_taskbar_dark)
            && self.desktop.set_icon(icon, bar)
        {
            self.tray_icon = icon;
            self.tray_taskbar_dark = bar;
        }
    }

    /// Atualiza `ever_up`/`boot_error` com o status atual. Chamado a cada snapshot.
    fn note_boot(&mut self) {
        match &self.snapshot.status {
            Status::Failed(msg) if !self.ever_up => self.boot_error = Some(msg.clone()),
            Status::Failed(_) | Status::Starting => {}
            _ => {
                self.ever_up = true;
                self.boot_error = None;
            }
        }
    }

    /// A janela e a de "O hub nao iniciou"? Verdade da primeira falha ate o hub subir.
    pub(crate) fn boot_failed(&self) -> bool {
        self.boot_error.is_some()
    }

    /// A causa em portugues da falha de boot (vazio fora dela).
    pub(crate) fn boot_cause(&self) -> String {
        self.boot_error
            .as_deref()
            .map(crate::ui_model::boot_error::cause)
            .unwrap_or_default()
    }

    /// Mes escolhido no seletor.
    pub(crate) fn month(&self) -> &str {
        self.months.get(self.month_idx).map_or("", String::as_str)
    }

    /// Troca "hoje". A janela de 12 meses anda junto; o mes escolhido continua o mesmo se
    /// ainda estiver nela (quem olhava agosto continua em agosto), senao vai para o corrente.
    pub(crate) fn set_today(&mut self, today: String) {
        if today == self.today {
            return;
        }
        let previous = self.month().to_string();
        self.months = month_window(&today);
        let last = self.months.len().saturating_sub(1);
        self.month_idx = self
            .months
            .iter()
            .position(|m| *m == previous)
            .unwrap_or(last);
        // Mudou de mes (o anterior saiu da janela): outra lista, volta a 50.
        if self.month() != previous {
            self.visible_rows = PAGE_STEP;
        }
        self.today = today;
        self.rebuild();
    }

    /// Recalcula as tres telas de dados a partir do snapshot atual.
    pub(crate) fn rebuild(&mut self) {
        // A conta comercial pode sumir do hub (linha apagada) com ela selecionada: sem a
        // linha o seletor desaparece, entao quem ficou nela nao teria como voltar.
        if self.book == Book::Business && !self.snapshot.dashboard.has_business_book() {
            self.select_book(Book::Personal);
        }
        self.scope = self.snapshot.dashboard.for_book(self.book);
        self.analysis = crate::advisor::analyze(&self.scope, &self.today);
        // So exibicao: a hora nao decide nada.
        self.analysis_at = Some(OffsetDateTime::now_utc());
        let envelope = self.compute_envelope();
        self.envelope_counts = crate::assistant::envelope::counts(&envelope);
        self.envelope_now = crate::assistant::envelope::render(&envelope);
        if self.envelope_preview.is_some() {
            self.envelope_preview = Some(self.current_envelope());
        }
        self.rebuild_valued();
        self.refresh_user_avatars();
        self.clear_charts();
        tracing::trace!("telas recalculadas para {}", self.month());
    }

    /// As telas cujo modelo traz o dinheiro ja formatado: Resumo, Lancamentos e Reservas.
    /// "Ocultar valores" refaz as tres juntas, nao so a da vez: trocar de tela com o olho ligado
    /// tem de chegar numa tela ja mascarada. A Analise fica de fora de proposito: os achados
    /// guardam o texto real (vao no envelope do assistente) e a tela os mascara ao desenhar.
    fn rebuild_valued(&mut self) {
        let month = self.month().to_string();
        self.transactions = build_transactions(
            &self.scope,
            &self.today,
            &month,
            &self.filters,
            self.hide_values,
        );
        self.transactions.visible_rows = self.visible_rows;
        // O "· N aparelhos" da linha Parcial dos Lancamentos: so aparelhos ativos que ja
        // enviaram. Vem do snapshot, nao do dataset; refazer o modelo sem isto o zeraria.
        self.transactions.synced_devices = self
            .snapshot
            .devices
            .iter()
            .filter(|d| !d.revoked && d.last_push_at.is_some())
            .count();
        self.reserves = build_reserves(&self.scope, &self.today, &month, self.hide_values);
        self.rebuild_dashboard();
    }

    /// Abre o dialogo "Configurar assistente" com o que esta gravado. Ja aberto, fica como esta
    /// (nao perde o que a pessoa digitou).
    fn open_setup(&mut self) {
        if self.assistant_setup.is_none() {
            self.assistant_setup = Some(crate::ui_model::assistant_setup::AssistantSetup::open(
                &self.snapshot.assistant.settings,
            ));
        }
    }

    /// Fecha o dialogo por qualquer caminho ("Cancelar", "x", scrim, Esc, gravacao que deu
    /// certo, janela fechada): a chave digitada e nao gravada nao fica na memoria.
    pub(crate) fn close_setup(&mut self) {
        self.assistant_setup = None;
        self.key_input.clear();
    }

    /// Um snapshot novo chegou: o dialogo acompanha o gravado (campo que a pessoa nao mexeu) e
    /// termina a gravacao pendente (fecha se deu certo; com erro, fica aberto mostrando-o). A
    /// previa pedida abre quando a conversa nova aparece esperando aprovacao.
    fn sync_assistant_dialogs(&mut self) {
        let view = &self.snapshot.assistant;
        let mut done = false;
        let hub_down = matches!(self.snapshot.status, Status::Failed(_) | Status::Stopped);
        if let Some(setup) = self.assistant_setup.as_mut() {
            setup.resync(&view.settings);
            match (&view.configure_result, setup.saving) {
                (Some((n, result)), Some(expected)) if *n == expected => {
                    setup.saving = None;
                    match result {
                        Ok(()) => done = true,
                        Err(msg) => setup.error = Some(msg.clone()),
                    }
                }
                // O nucleo caiu com a gravacao no ar: a resposta nunca vira. O botao volta e o
                // dialogo diz por que, em vez de "Salvando..." para sempre.
                (_, Some(_)) if hub_down => {
                    setup.saving = None;
                    setup.error = Some(HUB_DOWN_SAVE.into());
                }
                _ => {}
            }
        }
        if done {
            self.close_setup();
        }
        if let Some(before) = self.preview_after.clone() {
            let open_id = self.snapshot.assistant.open.as_ref().map(|o| o.id.clone());
            if open_id.is_some() && open_id != before {
                self.preview_after = None;
                if let Some(open) = awaiting_cloud_consent(self) {
                    self.consent_preview = Some(open.id.clone());
                }
            }
        }
        if let Some(id) = self.preview_next.clone() {
            match awaiting_cloud_consent(self) {
                Some(open) if open.id == id => {
                    self.preview_next = None;
                    self.consent_preview = Some(id);
                }
                // Outra conversa aberta, ou a pedida saiu: o pedido caducou.
                _ if self
                    .snapshot
                    .assistant
                    .open
                    .as_ref()
                    .is_none_or(|o| o.id != id) =>
                {
                    self.preview_next = None;
                }
                _ => {}
            }
        }
        // A conversa da previa saiu da tela (fechada, apagada, aprovada em outro lugar): a
        // previa fecha junto, e nunca passa a mostrar outra conversa.
        if self
            .consent_preview
            .as_ref()
            .is_some_and(|id| awaiting_cloud_consent(self).is_none_or(|o| &o.id != id))
        {
            self.consent_preview = None;
        }
    }

    /// O texto que o assistente recebe nesta conta agora; a prévia e o envio usam este mesmo.
    pub(crate) fn current_envelope(&self) -> String {
        self.envelope_now.clone()
    }

    fn compute_envelope(&self) -> crate::assistant::envelope::Envelope {
        crate::assistant::envelope::build(&self.analysis, &self.scope, &self.today, self.book)
    }

    /// So o Resumo (o `grafite`): o modelo depende do mes, da conta e de "Ocultar valores".
    fn rebuild_dashboard(&mut self) {
        self.dashboard = build_grafite(
            &self.scope,
            &self.today,
            self.month(),
            self.book,
            self.hide_values,
        );
        // O Dashboard do design e sempre da conta pessoal, com o card "Negocio" da comercial
        // ao lado; `scope` ja e a da conta escolhida, entao so a outra e refeita (a que nao e a
        // escolhida): pessoal quando se olha a comercial e vice-versa.
        let personal =
            (self.book != Book::Personal).then(|| self.snapshot.dashboard.for_book(Book::Personal));
        let has_business = self.snapshot.dashboard.has_business_book();
        let business_owned = (has_business && self.book != Book::Business)
            .then(|| self.snapshot.dashboard.for_book(Book::Business));
        let business = if has_business && self.book == Book::Business {
            Some(&self.scope)
        } else {
            business_owned.as_ref()
        };
        self.desk = build_desk(
            personal.as_ref().unwrap_or(&self.scope),
            business,
            &self.today,
            self.month(),
            self.hide_values,
        );
    }

    /// Troca a conta. Os filtros de categoria apontam para linhas da conta anterior e a
    /// escolha de categoria/autor nao faz sentido na outra, entao voltam ao padrao.
    fn select_book(&mut self, book: Book) {
        if self.book == book {
            return;
        }
        // A conversa aberta e de uma conta so; ficar aberta na outra deixaria uma resposta
        // chegando para numeros que sumiram da tela. Fechar cancela o que estiver em andamento
        // e a guarda na lista. Aqui (e nao no clique) porque `rebuild` tambem troca de conta
        // quando a comercial some do hub.
        if self
            .snapshot
            .assistant
            .open
            .as_ref()
            .is_some_and(|c| c.book != book)
        {
            send_assistant(self, AssistantCommand::Close);
        }
        self.book = book;
        self.filters = Filters::default();
        // Filtros limpos e outra lista: a paginacao volta ao primeiro quadro (vale tambem para a
        // volta automatica a Pessoal feita por `rebuild`).
        self.visible_rows = PAGE_STEP;
        self.cat_menu_open = false;
        self.upcoming_expanded = false;
    }

    /// Muda os filtros e recalcula so se mudaram de fato.
    fn set_filters(&mut self, change: impl FnOnce(&mut Filters)) {
        let before = self.filters.clone();
        change(&mut self.filters);
        if self.filters != before {
            self.visible_rows = PAGE_STEP;
            self.rebuild();
        }
    }

    /// Fotos dos perfis vivos, decodificadas so quando o data URI muda.
    fn refresh_user_avatars(&mut self) {
        let wanted: Vec<(String, String)> = self
            .snapshot
            .dashboard
            .alive_users()
            .into_iter()
            .filter_map(|user| Some((user.id.clone(), user.avatar.clone()?)))
            .collect();
        self.user_avatars = sync_avatars(std::mem::take(&mut self.user_avatars), wanted);
    }

    /// O sistema trocou (ou disse pela primeira vez) entre escuro e claro.
    fn set_system_dark(&mut self, dark: bool) {
        self.system_dark = dark;
    }

    /// As cores e os rotulos dos graficos estao gravados na geometria em cache do toolkit;
    /// subir o numero faz o toolkit descarta-la antes do proximo quadro.
    fn clear_charts(&mut self) {
        self.charts_epoch = self.charts_epoch.wrapping_add(1);
    }

    /// Pessoas e fotos a partir do snapshot atual. A foto so e decodificada de novo quando o
    /// data URI muda: decodificar base64 de 60 KB a cada push seria desperdicio.
    pub(crate) fn refresh_people(&mut self) {
        let infos: Vec<DeviceInfo> = self.snapshot.devices.iter().map(DeviceInfo::from).collect();
        self.people = people(&self.snapshot.dashboard, &infos);
        let wanted: Vec<(String, String)> = self
            .people
            .iter()
            .filter_map(|p| Some((p.device_id.clone(), p.avatar_uri.clone()?)))
            .collect();
        self.avatars = sync_avatars(std::mem::take(&mut self.avatars), wanted);
    }

    /// Pessoas que a tela mostra: sem a da remocao pendente (ela some na hora, como no design).
    pub(crate) fn visible_people(&self) -> impl Iterator<Item = &Person> {
        let pending = self
            .pending_removal
            .as_ref()
            .and_then(PendingRemoval::device_id);
        self.people
            .iter()
            .filter(move |p| Some(p.device_id.as_str()) != pending)
    }

    pub(crate) fn device(&self, device_id: &str) -> Option<&DeviceView> {
        self.snapshot
            .devices
            .iter()
            .find(|d| d.device_id == device_id)
    }

    /// Aparelhos removidos que ainda tem dados a decidir, menos o que ja tem um apagar
    /// pendente (some na hora, como a pessoa removida).
    pub(crate) fn orphans(&self) -> Vec<&DeviceView> {
        let pending = self
            .pending_removal
            .as_ref()
            .and_then(PendingRemoval::device_id);
        self.snapshot
            .devices
            .iter()
            .filter(|d| d.is_orphan() && Some(d.device_id.as_str()) != pending)
            .collect()
    }

    /// Envia a remocao (e o apagar) pendente agora (prazo vencido, outra remocao, troca de
    /// tela ou fechamento).
    fn commit_pending(&mut self) {
        if let Some(pending) = self.pending_removal.take() {
            let target_id = pending.target_id;
            let command = match pending.action {
                PendingAction::Remove(erase) => Command::RemoveDevice {
                    device_id: target_id,
                    erase,
                },
                PendingAction::Erase(areas) => Command::EraseDeviceData {
                    device_id: target_id,
                    areas,
                },
                PendingAction::DeleteConversation => {
                    self.deleting.insert(target_id.clone());
                    Command::Assistant(AssistantCommand::Delete(target_id))
                }
            };
            let _ = self.handle.commands.send(command);
        }
    }

    /// Conversa fora da tela: com "Desfazer" pendente ou com o `Delete` ja enviado e ainda nao
    /// refletido no snapshot.
    pub(crate) fn conversation_hidden(&self, id: &str) -> bool {
        self.pending_removal
            .as_ref()
            .and_then(PendingRemoval::conversation_id)
            == Some(id)
            || self.deleting.contains(id)
    }

    /// Fecha o fluxo e cancela o codigo no nucleo. Sempre manda o cancelamento, mesmo sem
    /// codigo no snapshot: um `IssuePairingToken` recem-enviado pode nao ter voltado ainda, e o
    /// canal e ordenado, entao o cancelamento chega depois dele.
    fn close_connect(&mut self) {
        self.connect = None;
        let _ = self.handle.commands.send(Command::CancelPairingToken);
    }

    /// O fluxo esta na tela agora (dialogo ou em tela)? So entao um aparelho novo o encerra.
    fn connect_showing(&self) -> bool {
        connect::dialog_open(self) || connect::shows_in_screen_flow(self)
    }

    /// "Copiado" ainda vale para este campo?
    pub(crate) fn is_copied(&self, target: CopyTarget) -> bool {
        self.copied
            .is_some_and(|(t, until)| t == target && Instant::now() < until)
    }
}

/// Abre ou traz a janela. Com janela: desminimiza e pede foco (clique na bandeja e segunda
/// execucao dao ao processo o direito de foco; se o Windows recusar, o botao pisca).
fn open_or_focus(app: &App) -> Vec<Effect> {
    match app.window {
        Some(_) => vec![Effect::FocusWindow],
        None => vec![Effect::OpenWindow],
    }
}

/// Desligamento com ordem (o `CloseRequested` da 1.0.0): remocao pendente, `Shutdown`,
/// `Stopped` ou 5 s. Idempotente por `closing`.
fn begin_shutdown(app: &mut App) -> Vec<Effect> {
    if app.closing {
        return vec![];
    }
    app.closing = true;
    // Antes do `Shutdown`, no mesmo canal: o nucleo processa em ordem.
    app.commit_pending();
    // Nucleo ja parado (ou morto): nao ha por que esperar o snapshot `Stopped`.
    if app.handle.commands.send(Command::Shutdown).is_err() {
        return vec![Effect::Exit];
    }
    // Garantia: se o nucleo travar, o processo sai mesmo assim em 5 s.
    vec![Effect::After(Duration::from_secs(5), Msg::ForceExit)]
}

/// A frase da spec §10.6 para uma falha de atualizacao. `UpdateStatus::Failed` carrega so o
/// motivo; o prefixo e da view.
pub(crate) fn update_failed_line(reason: &str) -> String {
    format!("Não deu para atualizar: {reason}")
}

/// Pede a instalacao: so com a versao pronta e fora de um desligamento ou preparo em curso.
/// Nao desliga ainda: o auxiliar nasce primeiro, e so `InstallPrepared` segue para o
/// `Shutdown`. Uma falha ali deixa o hub de pe.
fn begin_install(app: &mut App) -> Vec<Effect> {
    if app.closing
        || app.install_preparing
        || !matches!(
            app.snapshot.update,
            UpdateStatus::Ready(_) | UpdateStatus::Failed(_)
        )
    {
        return vec![];
    }
    let Some(setup) = app.snapshot.update_setup.clone() else {
        return vec![];
    };
    app.install_preparing = true;
    vec![Effect::PrepareInstall {
        setup,
        window_open: app.window.is_some() && !app.window_hiding,
    }]
}

impl App {
    /// Guarda quando o ultimo sync aconteceu: o `last_sync_at` do nucleo mudou.
    fn note_sync(&mut self) {
        let newest = self.snapshot.last_sync_at;
        if newest != self.last_sync_entry {
            self.last_sync_entry = newest;
            if newest.is_some() {
                self.last_sync = Some(Instant::now());
            }
        }
    }

    /// Hub livre para se atualizar sozinho (spec §10.4).
    fn idle_to_install(&self, now: Instant) -> bool {
        should_install(
            Idle {
                auto: self.auto_update_pref.unwrap_or(config::AUTO_UPDATE_DEFAULT),
                window_open: self.window.is_some(),
                last_sync: self.last_sync,
                remove_pending: self.pending_removal.is_some(),
                assistant_busy: self.snapshot.assistant.busy,
            },
            now,
        )
    }
}

/// O `update` do modelo: a transicao e os efeitos que ela pede. Quem executa os efeitos e o
/// toolkit; aqui nada abre janela, grava arquivo nem fala com o sistema.
pub fn update(app: &mut App, message: Msg) -> Vec<Effect> {
    let effects = step(app, message);
    // Sem janela nao chegam quadros: o que comecou agora (um toast que expirou com a janela
    // fechada, por exemplo) termina aqui, e nao aparece pela metade ao reabrir. Um
    // `OpenWindow` no mesmo passo conta como janela: ela abre ja com a animacao andando.
    if app.window.is_none() && !effects.iter().any(|e| matches!(e, Effect::OpenWindow)) {
        app.motion.settle();
    }
    effects
}

/// Uma mensagem: transicao de estado mais a limpeza posterior, devolvendo os efeitos. As
/// mensagens que disparam outras (`ConnectPhone`, atalhos) usam este, e nao `update`: o
/// `settle` so vale depois de todos os efeitos do passo inteiro.
pub(crate) fn step(app: &mut App, message: Msg) -> Vec<Effect> {
    let effects = handle(app, message);
    // Fluxo aberto que deixou de estar na tela (outra tela, "Desfazer" que trouxe um aparelho de
    // volta, nucleo que caiu): fecha e cancela o codigo, que nao pode valer sem ninguem ver.
    if app.connect.is_some() && !app.connect_showing() {
        app.close_connect();
    }
    // Pareamento fixo da tela Conexao: o codigo visto vale so enquanto a tela esta aberta. Ao
    // sair, cancela no nucleo (nenhum codigo pode ficar valendo sem ninguem ver) e zera.
    if app.screen == Screen::Connection && !app.window_hiding {
        if let Some(p) = &app.snapshot.pairing {
            app.pairing_seen = true;
            app.pairing_last = Some(p.display.clone());
        }
    } else {
        app.pairing_last = None;
        app.qr_cache = None;
        if app.pairing_seen {
            app.pairing_seen = false;
            let _ = app.handle.commands.send(Command::CancelPairingToken);
        }
    }
    // QR uma vez por codigo: so recalcula quando o token muda.
    let wanted = (app.screen == Screen::Connection && !app.window_hiding)
        .then_some(app.snapshot.pairing.as_ref())
        .flatten();
    match wanted {
        Some(p) if app.qr_cache.as_ref().map(|(t, _)| t) != Some(&p.token) => {
            app.qr_cache = Some((p.token.clone(), crate::ui_model::qr::matrix(&p.qr_url)));
        }
        _ => {}
    }
    // Uma vez por mensagem, depois de tudo: a deteccao de "abriu agora" nao depende de qual
    // dos cinco dialogos (ou qual caminho, snapshot incluso) mudou o estado.
    let scene = app.scene();
    app.motion.sync(scene, Instant::now());
    effects
}

fn handle(app: &mut App, message: Msg) -> Vec<Effect> {
    match message {
        Msg::Snapshot(s) => {
            // Aparelho novo enquanto o fluxo esta na tela: o pareamento terminou. Pelos ids ativos
            // (um aparelho removido pode parear de novo) e so com o nucleo ja no ar antes: no
            // primeiro `Running` depois do boot todo aparelho seria "novo".
            let paired = (is_up(&app.snapshot)
                && (app.connect_showing()
                    || (app.screen == Screen::Connection && app.snapshot.pairing.is_some())))
            .then(|| {
                s.devices
                    .iter()
                    // Parear de novo com o mesmo `deviceId` ainda ativo mantem o id (UPSERT)
                    // e so troca o `paired_at`: conta como novo tambem.
                    .find(|d| {
                        !d.revoked
                            && !app.snapshot.devices.iter().any(|o| {
                                !o.revoked
                                    && o.device_id == d.device_id
                                    && o.paired_at == d.paired_at
                            })
                    })
                    .map(|d| d.name.clone())
            })
            .flatten();
            if let Some(name) = paired {
                // O codigo foi consumido, mas um "Gerar outro codigo" pode ter saido antes do
                // snapshot chegar: cancela mesmo assim, para nenhum codigo ficar valendo.
                app.close_connect();
                app.pairing_seen = false;
                app.pairing_last = None;
                app.notice = Some((format!("{name} conectado"), Instant::now() + NOTICE_FOR));
            }
            let stopped = s.status == Status::Stopped;
            let was_failed = matches!(app.snapshot.status, Status::Failed(_));
            let was_boot_failed = app.boot_failed();
            let people_changed = !std::sync::Arc::ptr_eq(&s.dashboard, &app.snapshot.dashboard)
                || s.devices != app.snapshot.devices;
            // Apagar que falhou volta com um erro novo: a conversa reaparece junto do aviso.
            let new_error = s.assistant.last_error.is_some()
                && s.assistant.last_error != app.snapshot.assistant.last_error;
            if new_error {
                app.deleting.clear();
            } else {
                let still_there = |id: &String| {
                    s.assistant.conversations.iter().any(|c| &c.id == id)
                        || s.assistant.open.as_ref().is_some_and(|o| &o.id == id)
                };
                app.deleting.retain(still_there);
            }
            app.snapshot = *s;
            app.note_sync();
            app.note_boot();
            app.sync_assistant_dialogs();
            if people_changed {
                app.refresh_people();
                app.rebuild();
            }
            app.sync_tray();
            if stopped && app.closing {
                return vec![Effect::Exit];
            }
            // Boot por `--autostart` que falhou (porta ocupada, banco): sem janela ninguem
            // veria; o tooltip diz "com erro" e a janela abre sozinha. So na transicao para
            // `Failed`: quem fechar a janela depois de ver o erro nao a ve voltar sozinha.
            let failed = matches!(app.snapshot.status, Status::Failed(_));
            // O "Conectar um celular" aberto quando o hub cai fecha: o codigo nao vale mais, e
            // o dialogo nao reaparece sozinho por cima do card de falha.
            if failed && !was_failed && app.connect.is_some() {
                app.close_connect();
            }
            if failed && !was_failed && app.window.is_none() && !app.closing {
                return open_or_focus(app);
            }
            // A janela de erro e outra (menor, sem Maximizar): ao sair da falha de boot com a
            // janela aberta, quem executa o efeito compara o tipo e troca pela principal. Na
            // entrada nao se pede nada: a janela ja aberta so passa a mostrar o erro.
            if was_boot_failed && !app.boot_failed() && app.window.is_some() && !app.closing {
                return vec![Effect::OpenWindow];
            }
            vec![]
        }
        Msg::IssueToken => {
            // Marca ja no pedido: o codigo pode nascer e a pessoa sair antes do snapshot voltar.
            if app.screen == Screen::Connection {
                app.pairing_seen = true;
            }
            let _ = app.handle.commands.send(Command::IssuePairingToken);
            vec![]
        }
        Msg::CheckUpdate => {
            let _ = app
                .handle
                .commands
                .send(Command::Update(UpdateCommand::Check));
            vec![]
        }
        Msg::ApplyUpdate => {
            // O botao e uma ordem da pessoa: vale mesmo depois de uma falha que bloqueou o
            // automatico.
            app.install_blocked = false;
            begin_install(app)
        }
        Msg::InstallPrepared => {
            app.install_preparing = false;
            begin_shutdown(app)
        }
        Msg::InstallFailed(reason) => {
            app.install_preparing = false;
            app.install_blocked = true;
            // O nucleo publica o `Failed(motivo)` e a linha da atividade (spec §10.4 item 6):
            // sem isso o estado seguiria `Ready` enquanto a instalacao automatica esta travada.
            let _ = app
                .handle
                .commands
                .send(Command::Update(UpdateCommand::InstallFailed(
                    reason.clone(),
                )));
            app.notice = Some((update_failed_line(&reason), Instant::now() + NOTICE_FOR));
            vec![]
        }
        Msg::Tick => {
            // Ocioso: instala sozinho. So olha quando ha versao pronta (barato nos outros tiques).
            if matches!(app.snapshot.update, UpdateStatus::Ready(_))
                && !app.closing
                && !app.install_blocked
                && app.idle_to_install(Instant::now())
            {
                return begin_install(app);
            }
            if app
                .notice
                .as_ref()
                .is_some_and(|(_, until)| Instant::now() >= *until)
            {
                app.notice = None;
            }
            if app
                .pending_removal
                .as_ref()
                .is_some_and(|p| p.countdown.expired(Instant::now()))
            {
                app.commit_pending();
            }
            if app
                .confirm_delete_all
                .is_some_and(|deadline| Instant::now() >= deadline)
            {
                app.confirm_delete_all = None;
            }
            app.set_today(local_today(app.offset));
            // Tooltip ou icone que a bandeja recusou antes tenta de novo; sem pendencia, nada vai
            // ao sistema.
            app.sync_tray();
            // No Windows a troca do tema do sistema nao chega pelo toolkit (ver
            // `desktop::appearance`): com "Sistema" ativo, o tique confere.
            if app.theme == ThemeMode::System
                && let Some(dark) = app.desktop.system_dark()
                && dark != app.system_dark
            {
                app.set_system_dark(dark);
            }
            vec![]
        }
        Msg::PrevMonth => {
            if app.month_idx > 0 {
                app.month_idx -= 1;
                app.visible_rows = PAGE_STEP;
                app.upcoming_expanded = false;
                app.rebuild();
            }
            vec![]
        }
        Msg::NextMonth => {
            if app.month_idx + 1 < app.months.len() {
                app.month_idx += 1;
                app.visible_rows = PAGE_STEP;
                app.upcoming_expanded = false;
                app.rebuild();
            }
            vec![]
        }
        Msg::CurrentMonth => {
            let last = app.months.len().saturating_sub(1);
            if app.month_idx != last {
                app.month_idx = last;
                app.visible_rows = PAGE_STEP;
                app.upcoming_expanded = false;
                app.rebuild();
            }
            vec![]
        }
        Msg::SelectBook(book) => {
            // Comercial so com a conta existindo: a mensagem vem de um botao que so existe
            // nesse caso, mas o estado nao deve depender disso.
            let allowed = book == Book::Personal || app.snapshot.dashboard.has_business_book();
            if allowed && book != app.book {
                app.select_book(book);
                app.rebuild();
            }
            vec![]
        }
        Msg::ExpandUpcoming => {
            app.upcoming_expanded = true;
            vec![]
        }
        Msg::CloseRequested => {
            // Sem bandeja (Linux/macOS, ou bandeja que nao subiu) nao haveria como voltar:
            // fechar desliga, como na 1.0.0.
            if !app.desktop.has_tray() {
                return begin_shutdown(app);
            }
            // Com bandeja, fechar e so fechar: o hub segue sincronizando. A remocao pendente
            // sai agora para nao depender de a janela voltar.
            app.commit_pending();
            // O "Conectar um celular" fecha junto: o codigo nao fica valendo sem janela, e o
            // dialogo nao reaparece sozinho quando ela voltar.
            if app.connect.is_some() {
                app.close_connect();
            }
            // Pareamento fixo da tela Conexao: a tela segue sendo Conexao com a janela fechada,
            // entao o `step` nao ve "saiu da tela"; sem cancelar aqui o codigo ficaria valendo
            // sem ninguem olhando.
            app.window_hiding = true;
            app.cert_menu_open = false;
            if app.pairing_seen {
                app.pairing_seen = false;
                app.pairing_last = None;
                app.qr_cache = None;
                let _ = app.handle.commands.send(Command::CancelPairingToken);
            }
            // Os dialogos do assistente tambem: a chave digitada nao fica na memoria de uma
            // janela fechada, e a previa nao reaparece sozinha.
            app.close_setup();
            app.consent_preview = None;
            // Os outros dialogos tambem, como na troca de tela: o envelope e a remocao nao
            // reaparecem sozinhos quando a janela voltar, nem a previa agendada para depois.
            app.preview_after = None;
            app.preview_next = None;
            app.envelope_preview = None;
            app.confirm_remove = None;
            vec![Effect::CloseWindow]
        }
        Msg::Desktop(DesktopEvent::Quit) => begin_shutdown(app),
        Msg::Desktop(DesktopEvent::StopServer) => step(app, Msg::StopHub),
        Msg::Desktop(DesktopEvent::StartServer) => step(app, Msg::StartHub),
        // O sistema e a fonte da verdade (a pessoa pode ter mudado o registro por fora).
        Msg::Desktop(DesktopEvent::ToggleAutostart) => {
            let system = app.desktop.autostart();
            if system.is_some() {
                app.autostart = system;
            }
            let now = system.or(app.autostart).unwrap_or(false);
            let effects = step(app, Msg::SetAutostart(!now));
            // O muda inverte a marca do item a cada clique, aconteca o que acontecer: se o
            // registro recusou ou ja estava assim, o modelo nao muda e o cache esconderia a
            // divergencia. Invalidar forca reenviar o menu com o valor real do sistema.
            app.tray_menu.clear();
            app.sync_tray();
            effects
        }
        Msg::Desktop(DesktopEvent::OpenWindow) => open_or_focus(app),
        Msg::Desktop(DesktopEvent::ConnectPhone) => {
            // Desligando: nao abre janela nem gera codigo que ninguem vai usar.
            if app.closing {
                return vec![];
            }
            // A janela primeiro: o `ConnectPhone` le o estado da tela, nao da janela, entao
            // vale com ela fechada, e o dialogo ja esta montado quando ela aparece.
            let open = open_or_focus(app);
            // Com um dialogo aberto (remocao, previa, assistente) a pessoa esta no meio de algo:
            // so traz a janela, sem trocar de tela por baixo dele nem fecha-lo.
            if app.any_dialog_open() {
                return open;
            }
            let connect = step(app, Msg::ConnectPhone);
            open.into_iter().chain(connect).collect()
        }
        Msg::Desktop(DesktopEvent::CopyAddress) => {
            // Sem endereco (sem rede local) nao ha o que copiar; o icone ja esta com o ponto
            // de atencao e o tooltip diz "sem rede".
            if let Some(url) = connect::hub_url(&app.snapshot)
                && let Err(err) = app.desktop.copy_text(&url)
            {
                tracing::warn!("copiar endereco pela bandeja: {err}");
            }
            vec![]
        }
        // O porque do "despertador" esta em `effects::task`.
        Msg::ForceExit => vec![Effect::Exit],
        Msg::WindowOpened(id) => {
            if app.window == Some(id) {
                app.window_hiding = false;
                vec![Effect::QueryMaximized]
            } else {
                vec![]
            }
        }
        Msg::WindowClosed(id) => {
            if app.window == Some(id) {
                app.window = None;
                app.window_hiding = false;
                app.maximized = false;
                app.window_size = INITIAL_SIZE;
                // A geometria em cache pertence ao compositor, que morreu com a janela.
                app.clear_charts();
                // Sem janela nao ha quadros: o que andava termina aqui, nao ao reabrir.
                app.motion.settle();
            }
            vec![]
        }
        Msg::TitlePressed => {
            app.title_pressed = true;
            vec![]
        }
        Msg::TitleReleased => {
            app.title_pressed = false;
            vec![]
        }
        Msg::TitleMoved => {
            if !app.title_pressed {
                return vec![];
            }
            // O laco de movimento do sistema consome o soltar do botao: sem zerar aqui, o
            // proximo movimento sem botao comecaria outro arrasto.
            app.title_pressed = false;
            vec![Effect::StartDrag]
        }
        Msg::Minimize => vec![Effect::Minimize],
        Msg::ToggleMaximize => {
            app.title_pressed = false;
            vec![Effect::ToggleMaximize]
        }
        Msg::Maximized(maximized) => {
            app.maximized = maximized;
            vec![]
        }
        Msg::Resized(size) => {
            app.window_size = size;
            vec![Effect::QueryMaximized]
        }
        // So de um toolkit: o adaptador dele executa o arrasto antes do modelo, porque a borda e do
        // sistema de janelas dele e nao e um `Effect` (no GPUI nao existe esta mensagem).
        Msg::Resize(_) => vec![],
        Msg::SelectScreen(screen) => {
            let top = vec![Effect::ScrollToTop];
            // Clicar na tela em que ja se esta so volta ao topo: a pessoa nao saiu dela, entao
            // a remocao pendente segue com o "Desfazer" e a chave digitada fica no campo.
            if screen == app.screen {
                return top;
            }
            app.commit_pending();
            // Sair de Aparelhos com o fluxo aberto e fecha-lo: o codigo nao fica valendo sem
            // ninguem olhando para ele.
            if app.connect.is_some() {
                app.close_connect();
            }
            // O dialogo do assistente nao sobrevive a troca de tela (o scrim ja impede o
            // clique; isto cobre qualquer outro caminho), e a chave digitada vai junto. A
            // previa tambem: ela e da conversa da Analise, e nao reaparece sozinha ao voltar.
            app.close_setup();
            app.consent_preview = None;
            app.preview_after = None;
            app.preview_next = None;
            app.screen = screen;
            app.cat_menu_open = false;
            app.cert_menu_open = false;
            top
        }
        Msg::ConnectPhone => step(app, Msg::SelectScreen(Screen::Connection)),
        Msg::OpenConnectDialog => {
            let task = step(app, Msg::SelectScreen(Screen::Connection));
            // Hub que nao subiu: a casca mostra o card de falha no lugar de Aparelhos, e um
            // codigo nao teria quem o emitir. O fluxo nem abre.
            if shell::failure(app).is_some() {
                return task;
            }
            let modal = !connect::in_screen_case(app);
            if app.connect.is_none_or(|f| f.modal != modal) {
                app.connect = Some(ConnectFlow::new(modal));
            }
            task
        }
        Msg::ConnectNext => {
            let modal = !connect::in_screen_case(app);
            let up = is_up(&app.snapshot);
            let flow = app.connect.get_or_insert_with(|| ConnectFlow::new(modal));
            if let Some(step) = flow.step.next() {
                flow.step = step;
                // O codigo nasce ao entrar no passo, sem clique extra. Com o nucleo fora do ar o
                // passo mostra "Gerar codigo" desabilitado ate ele subir.
                if step == ConnectStep::Pair && up {
                    let _ = app.handle.commands.send(Command::IssuePairingToken);
                }
            }
            vec![]
        }
        Msg::ConnectBack => {
            let mut left_pair = false;
            if let Some(flow) = app.connect.as_mut()
                && let Some(step) = flow.step.back()
            {
                left_pair = flow.step == ConnectStep::Pair;
                flow.step = step;
            }
            // Sair do passo 3 tira o QR da tela: o codigo deixa de valer; voltar ao passo 3
            // pede outro.
            if left_pair {
                let _ = app.handle.commands.send(Command::CancelPairingToken);
            }
            vec![]
        }
        Msg::ToggleCertMenu => {
            app.cert_menu_open = !app.cert_menu_open;
            vec![]
        }
        Msg::CloseCertMenu => {
            app.cert_menu_open = false;
            vec![]
        }
        Msg::ConnectOs(os) => {
            // So guarda a escolha: criar o fluxo aqui abria o dialogo (invisivel na GPUI) e
            // bloqueava os atalhos. Um fluxo ja aberto acompanha.
            app.cert_os = os;
            app.cert_menu_open = false;
            if let Some(flow) = app.connect.as_mut() {
                flow.os = os;
            }
            vec![]
        }
        Msg::ConnectClose => {
            app.close_connect();
            vec![]
        }
        Msg::StopHub => {
            let _ = app.handle.commands.send(Command::StopServer);
            vec![]
        }
        Msg::StartHub => {
            let _ = app.handle.commands.send(Command::StartServer);
            vec![]
        }
        Msg::RestartHub => {
            let _ = app.handle.commands.send(Command::Restart);
            vec![]
        }
        Msg::ConfigureAssistant => {
            // O dialogo e uma camada da janela: abre por cima de Ajustes ou da Analise, sem
            // trocar de tela.
            app.open_setup();
            vec![]
        }
        Msg::ToggleCategoryMenu => {
            app.cat_menu_open = !app.cat_menu_open;
            vec![]
        }
        Msg::CloseCategoryMenu => {
            app.cat_menu_open = false;
            vec![]
        }
        Msg::PickCategory(category) => {
            app.cat_menu_open = false;
            app.set_filters(|f| f.category = category);
            vec![]
        }
        Msg::ToggleAuthor(key) => {
            // Todos os chips da tela: perfis vivos e, se aparecer, "Sem autor".
            let mut all: Vec<String> = app
                .transactions
                .authors
                .iter()
                .map(|a| a.id.clone())
                .collect();
            if app.transactions.unauthored_chip {
                all.push(NONE_KEY.to_string());
            }
            app.set_filters(|f| f.toggle_author(&key, &all));
            vec![]
        }
        Msg::AllAuthors => {
            app.set_filters(|f| f.authors.clear());
            vec![]
        }
        Msg::SetType(kind) => {
            app.set_filters(|f| f.kind = kind);
            vec![]
        }
        Msg::LoadMore => {
            if app.transactions.has_more() {
                app.visible_rows =
                    super::transactions::load_more(app.visible_rows, app.transactions.list.count);
                app.transactions.visible_rows = app.visible_rows;
            }
            vec![]
        }
        Msg::ClearFilters => {
            app.cat_menu_open = false;
            app.set_filters(Filters::clear);
            vec![]
        }
        Msg::ToggleHideValues => {
            app.hide_values = !app.hide_values;
            app.rebuild_valued();
            // Os rotulos em R$ dos graficos estao gravados na geometria em cache.
            app.clear_charts();
            // So a sessao: quem grava a preferencia e `SetHideOnOpen`.
            vec![]
        }
        Msg::SetHideOnOpen(on) => {
            if app.hide_on_open == on {
                return vec![];
            }
            app.hide_on_open = on;
            vec![Effect::SavePrefs(app.prefs())]
        }
        Msg::OpenFolder(target) => {
            vec![Effect::OpenFolder(crate::ui_model::settings::folder_path(
                &app.snapshot,
                target,
            ))]
        }
        Msg::SetTheme(mode) => {
            if mode == app.theme {
                return vec![];
            }
            app.theme = mode;
            // Ao escolher "Sistema" o valor guardado pode ser velho (o tique so consulta com
            // "Sistema" ativo): le de novo antes de desenhar.
            if mode == ThemeMode::System
                && let Some(dark) = app.desktop.system_dark()
            {
                app.system_dark = dark;
            }
            vec![Effect::SavePrefs(app.prefs())]
        }
        Msg::SystemTheme(dark) => {
            // Onde o registro responde (Windows), so ele manda: o aviso do winit la chega
            // atrasado ou com o valor anterior (ver `desktop::appearance`), e aceita-lo fazia
            // o tema piscar entre o velho e o novo, sobretudo com alto contraste.
            if app.desktop.system_dark().is_some() {
                return vec![];
            }
            app.set_system_dark(dark);
            vec![]
        }
        Msg::SetAutoUpdate(on) => {
            if app.auto_update_pref.unwrap_or(config::AUTO_UPDATE_DEFAULT) == on
                && app.auto_update_pref.is_some()
            {
                return vec![];
            }
            app.auto_update_pref = Some(on);
            let _ = app
                .handle
                .commands
                .send(Command::Update(UpdateCommand::SetAuto(on)));
            vec![Effect::SavePrefs(app.prefs())]
        }
        Msg::SetAutostart(enabled) => {
            if app.autostart == Some(enabled) {
                return vec![];
            }
            match app.desktop.set_autostart(enabled) {
                Ok(()) => {
                    app.autostart = Some(enabled);
                    app.autostart_pref = Some(enabled);
                    app.autostart_failed = false;
                    // O item marcavel do menu da bandeja segue o novo valor.
                    app.sync_tray();
                    vec![Effect::SavePrefs(app.prefs())]
                }
                Err(err) => {
                    tracing::warn!("iniciar com o Windows: {err}");
                    app.autostart_failed = true;
                    vec![]
                }
            }
        }
        Msg::Copy(target) => {
            let text = match target {
                CopyTarget::Address => connect::hub_url(&app.snapshot),
                CopyTarget::Fingerprint => app.snapshot.ca_fingerprint.clone(),
                CopyTarget::Guide => connect::guide_url(&app.snapshot),
                CopyTarget::DataDir => Some(app.snapshot.data_dir.display().to_string()),
                CopyTarget::LogsDir => Some(
                    config::logs_dir(&app.snapshot.data_dir)
                        .display()
                        .to_string(),
                ),
                CopyTarget::ReleasesUrl => Some(config::RELEASES_URL.to_string()),
                // Sai por `CopyReply`, que sabe qual resposta.
                CopyTarget::Reply => None,
                CopyTarget::Envelope => app.envelope_preview.clone(),
            };
            let Some(text) = text else {
                return vec![];
            };
            app.copied = Some((target, Instant::now() + COPIED_FOR));
            // O toolkit nao devolve falha da area de transferencia; o rotulo vira "Copiado" mesmo
            // assim (limite aceito na spec).
            vec![
                Effect::CopyToClipboard(text),
                Effect::After(COPIED_FOR, Msg::CopyExpired),
            ]
        }
        Msg::OpenReleases => {
            // O navegador do usuario vai ao GitHub por um clique dele; este processo nao abre
            // socket. A falha volta como `OpenUrlFailed` para virar estado na tela.
            vec![Effect::OpenUrl(config::RELEASES_URL.to_string())]
        }
        Msg::OpenReleasePage(version) => {
            // Versao fora do formato (veio de fora) cai na lista de releases, que e fixa.
            let url = config::release_page_url(&version)
                .unwrap_or_else(|| config::RELEASES_URL.to_string());
            vec![Effect::OpenUrl(url)]
        }
        Msg::OpenUrlFailed => {
            app.releases_open_failed = true;
            vec![]
        }
        Msg::CopyReply(id) => {
            let Some(m) = analysis::open_conversation(app)
                .and_then(|o| o.messages.iter().find(|m| m.id == id))
            else {
                return vec![];
            };
            // O mesmo texto da tela: mascarado com o olho ligado (decisao registrada em
            // `MaskedReply::copy`). Calculado aqui, pela mesma regra que o desenho usa, para o
            // modelo nao depender do cache que o toolkit guarda.
            let copy = analysis::masked_reply(&m.content, app.hide_values).copy;
            app.copied = Some((CopyTarget::Reply, Instant::now() + COPIED_FOR));
            app.copied_reply = Some(id);
            vec![
                Effect::CopyToClipboard(copy),
                Effect::After(COPIED_FOR, Msg::CopyExpired),
            ]
        }
        Msg::AnalysisTab(tab) => {
            app.analysis_tab = tab;
            vec![]
        }
        Msg::SetFindingFilter(filter) => {
            app.finding_filter = filter;
            vec![]
        }
        Msg::AskAboutFinding(index) => {
            let Some(question) = app.analysis.findings.get(index).map(analysis::ask_question)
            else {
                return vec![];
            };
            let effects = step(app, Msg::StartConversation);
            // A pergunta fica pronta no campo, nao enviada: na nuvem o envio so pode sair depois
            // da previa aprovada, e na local a abertura automatica ja esta a caminho. Sem
            // assistente configurado o dialogo de configuracao abriu e nao ha conversa.
            if app.assistant_setup.is_none() {
                app.chat_input = question;
            }
            effects
        }
        Msg::CopyExpired => {
            // Um segundo clique adiou o prazo: o timer do primeiro nao apaga o do segundo.
            if app.copied.is_some_and(|(_, until)| Instant::now() >= until) {
                app.copied = None;
            }
            vec![]
        }
        Msg::HoverRow(id) => {
            app.hover_row = Some(id);
            vec![]
        }
        Msg::UnhoverRow(id) => {
            // Saida de uma linha pode chegar depois da entrada na vizinha.
            if app.hover_row.as_ref() == Some(&id) {
                app.hover_row = None;
            }
            vec![]
        }
        Msg::AskRemove(device_id) => {
            // Aparelho ja removido (com dados a decidir) nao tem remocao a confirmar.
            let step = if app.device(&device_id).is_some_and(|d| d.revoked) {
                RemoveStep::Data
            } else {
                RemoveStep::Confirm
            };
            app.confirm_remove = Some(RemoveDialog {
                device_id,
                step,
                choice: RemoveChoice::Keep,
                selected: AreaSet::default(),
            });
            vec![]
        }
        Msg::ChooseRemove(choice) => {
            let with_data: AreaSet = app
                .confirm_remove
                .as_ref()
                .and_then(|d| app.device(&d.device_id))
                .map(|d| {
                    Area::ALL
                        .into_iter()
                        .filter(|a| d.data.items(*a) > 0)
                        .collect()
                })
                .unwrap_or_default();
            if let Some(dialog) = app.confirm_remove.as_mut() {
                dialog.choice = choice;
                dialog.selected = match choice {
                    RemoveChoice::Keep => AreaSet::default(),
                    RemoveChoice::EraseAll => with_data,
                };
            }
            vec![]
        }
        Msg::RemoveContinue => {
            let Some(dialog) = app.confirm_remove.as_mut() else {
                return vec![];
            };
            match dialog.step {
                RemoveStep::Confirm => dialog.step = RemoveStep::Data,
                // "Manter tudo" nao tem o que revisar: confirma direto, como sempre.
                RemoveStep::Data if dialog.selected.is_empty() => {
                    return step(app, Msg::ConfirmRemove);
                }
                RemoveStep::Data => dialog.step = RemoveStep::Review,
                RemoveStep::Review => return step(app, Msg::ConfirmRemove),
            }
            vec![]
        }
        Msg::RemoveBack => {
            let orphan = app
                .confirm_remove
                .as_ref()
                .and_then(|d| app.device(&d.device_id))
                .is_some_and(|d| d.revoked);
            if let Some(dialog) = app.confirm_remove.as_mut() {
                dialog.step = match dialog.step {
                    RemoveStep::Review => RemoveStep::Data,
                    // Aparelho removido comecou em Dados: nao ha passo antes.
                    RemoveStep::Data if !orphan => RemoveStep::Confirm,
                    other => other,
                };
            }
            vec![]
        }
        Msg::ToastHover(hovering) => {
            if let Some(pending) = app.pending_removal.as_mut() {
                pending.hovered = hovering;
                pending.sync_pause(Instant::now());
            }
            vec![]
        }
        Msg::ToastFocus(focused) => {
            if let Some(pending) = app.pending_removal.as_mut() {
                pending.focused = focused;
                pending.sync_pause(Instant::now());
            }
            vec![]
        }
        Msg::CancelRemove => {
            app.confirm_remove = None;
            vec![]
        }
        Msg::DismissToast => {
            if app.pending_removal.is_some() {
                app.commit_pending();
            } else {
                app.notice = None;
            }
            vec![]
        }
        Msg::ShowEnvelope => {
            app.envelope_preview = Some(app.current_envelope());
            vec![]
        }
        Msg::CloseEnvelope => {
            app.envelope_preview = None;
            vec![]
        }
        Msg::ConfirmRemove => {
            let Some(dialog) = app.confirm_remove.take() else {
                return vec![];
            };
            // Apagar algo exige ter passado por Revisar (vermelho, com as contagens): sem isso,
            // uma mensagem fora de ordem apagaria sem a confirmacao explicita.
            if !dialog.selected.is_empty() && dialog.step != RemoveStep::Review {
                app.confirm_remove = Some(RemoveDialog {
                    step: RemoveStep::Review,
                    ..dialog
                });
                return vec![];
            }
            let Some(device) = app.device(&dialog.device_id) else {
                return vec![];
            };
            let (orphan, data, device_name) =
                (device.revoked, device.data.clone(), device.name.clone());
            if orphan && dialog.selected.is_empty() {
                // "Manter tudo" de aparelho ja removido: nada destrutivo, entra na hora.
                let _ = app
                    .handle
                    .commands
                    .send(Command::KeepDeviceData(dialog.device_id));
                return vec![];
            }
            let base = if orphan {
                format!("Dados de {device_name}")
            } else {
                app.people
                    .iter()
                    .find(|p| p.device_id == dialog.device_id)
                    .map_or_else(|| "Aparelho removido do hub".to_string(), removal_toast)
            };
            // So uma remocao desfazivel por vez: a anterior vai agora.
            app.commit_pending();
            let toast = crate::ui_model::remove::toast_text(&base, &data, dialog.selected);
            let action = if orphan {
                PendingAction::Erase(dialog.selected)
            } else {
                PendingAction::Remove(dialog.selected)
            };
            app.pending_removal = Some(PendingRemoval {
                target_id: dialog.device_id,
                toast,
                countdown: Countdown::new(UNDO_FOR, Instant::now()),
                hovered: false,
                focused: false,
                action,
            });
            vec![]
        }
        Msg::UndoRemove => {
            // Nada foi enviado ao nucleo: desfazer e so esquecer. Vale para a remocao e para
            // o apagar, que saem juntos no mesmo comando, e para a conversa.
            app.pending_removal = None;
            vec![]
        }
        Msg::DecideOrphan => {
            let first = app.orphans().first().map(|d| d.device_id.clone());
            if let Some(device_id) = first {
                return step(app, Msg::AskRemove(device_id));
            }
            vec![]
        }
        Msg::PostponeOrphans => {
            app.orphans_postponed = true;
            vec![]
        }
        Msg::StartConversation => {
            let settings = &app.snapshot.assistant.settings;
            let Some(destination) = settings
                .destination()
                .filter(|_| settings.model().is_some())
                // Nuvem sem chave so falharia na primeira resposta; a configuracao explica.
                .filter(|d| !d.is_cloud() || app.snapshot.assistant.has_key)
            else {
                app.open_setup();
                return vec![];
            };
            app.chat_input.clear();
            // Na janela estreita a conversa nova fica a vista, e nao atras do segmentado.
            app.analysis_tab = AnalysisTab::Chat;
            let title = format!("Análise de {}", month_label(&app.analysis.month));
            // O envelope sai inteiro, nunca o mascarado: "Ocultar valores" e so de quem olha.
            let envelope = app.current_envelope();
            send_assistant(
                app,
                AssistantCommand::NewConversation {
                    book: app.book,
                    title,
                    envelope,
                },
            );
            // A nuvem so envia depois da previa aprovada na tela (`ApproveCloudSend`); o modelo
            // local nao precisa de consentimento e ja pede a resposta de abertura.
            if destination.is_cloud() {
                // A previa abre em dialogo quando a conversa nova chegar no snapshot.
                app.preview_after =
                    Some(app.snapshot.assistant.open.as_ref().map(|o| o.id.clone()));
            } else {
                send_assistant(app, AssistantCommand::Resend);
            }
            vec![]
        }
        Msg::ChatInput(text) => {
            app.chat_input = text;
            vec![]
        }
        Msg::ChatSubmit => {
            let text = app.chat_input.trim().to_string();
            // Sem conversa visivel (nenhuma, de outra conta ou escondida pelo apagar) a
            // pergunta iria para uma conversa que a pessoa nao esta vendo.
            if text.is_empty()
                || analysis::open_conversation(app).is_none()
                || app.snapshot.assistant.busy
                || awaiting_cloud_consent(app).is_some()
            {
                return vec![];
            }
            app.chat_input.clear();
            // Com "Mostrar o resumo antes de enviar" a nuvem espera a previa de cada mensagem: ela
            // abre sozinha quando o snapshot trouxer a conversa esperando.
            let settings = &app.snapshot.assistant.settings;
            if settings.cloud.preview_every_message
                && settings.destination().is_some_and(|d| d.is_cloud())
            {
                app.preview_next = analysis::open_conversation(app).map(|o| o.id.clone());
            }
            send_assistant(app, AssistantCommand::Send(text));
            vec![]
        }
        Msg::ChatStop => {
            send_assistant(app, AssistantCommand::Cancel);
            vec![]
        }
        Msg::ChatRetry => {
            if !app.snapshot.assistant.busy
                && awaiting_cloud_consent(app).is_none()
                && analysis::open_conversation(app).is_some()
            {
                send_assistant(app, AssistantCommand::Resend);
            }
            vec![]
        }
        Msg::OpenConversation(id) => {
            app.analysis_tab = AnalysisTab::Chat;
            send_assistant(app, AssistantCommand::Open(id));
            vec![]
        }
        Msg::CloseConversation => {
            send_assistant(app, AssistantCommand::Close);
            vec![]
        }
        Msg::DeleteConversation(id) => {
            send_assistant(app, AssistantCommand::Delete(id));
            vec![]
        }
        Msg::AskDeleteConversation(id) => {
            if app
                .pending_removal
                .as_ref()
                .and_then(PendingRemoval::conversation_id)
                == Some(id.as_str())
            {
                return vec![];
            }
            // So um "Desfazer" por vez: o anterior (de conversa ou de aparelho) vai agora, e o
            // toast passa a ser desta.
            app.commit_pending();
            if app.hover_row.as_deref() == Some(id.as_str()) {
                app.hover_row = None;
            }
            app.pending_removal = Some(PendingRemoval {
                target_id: id,
                toast: "Conversa apagada".to_string(),
                countdown: Countdown::new(UNDO_FOR, Instant::now()),
                hovered: false,
                focused: false,
                action: PendingAction::DeleteConversation,
            });
            vec![]
        }
        Msg::DeleteAllConversations => {
            let armed = app
                .confirm_delete_all
                .take()
                .is_some_and(|deadline| Instant::now() < deadline);
            if armed {
                // A conversa com "Desfazer" pendente some junto; o pendente sai antes para nao
                // chegar depois do `DeleteAll` com um id que ja nao existe. Remocao de aparelho
                // pendente nao tem nada com isso e continua com o seu "Desfazer".
                if app
                    .pending_removal
                    .as_ref()
                    .is_some_and(|p| p.conversation_id().is_some())
                {
                    app.commit_pending();
                }
                send_assistant(app, AssistantCommand::DeleteAll);
            } else {
                app.confirm_delete_all = Some(Instant::now() + DELETE_ALL_ARMED_FOR);
            }
            vec![]
        }
        Msg::CloseAssistantSetup => {
            app.close_setup();
            vec![]
        }
        Msg::SetupChoice(choice) => {
            if let Some(setup) = app.assistant_setup.as_mut()
                && setup.saving.is_none()
            {
                setup.draft.choice = choice;
            }
            vec![]
        }
        Msg::SetupNext => {
            let view = &app.snapshot.assistant;
            let mut test = None;
            if let Some(setup) = app.assistant_setup.as_mut()
                && setup.saving.is_none()
                && setup.draft.choice != ProviderChoice::None
            {
                setup.step = SetupStep::Details;
                // Entrar no passo do Ollama ja testa a porta, se ninguem testou esta: sem a
                // lista o passo mostraria so "clique em Testar conexao".
                if setup.draft.choice == ProviderChoice::Local
                    && !view.listing
                    && setup
                        .draft
                        .port()
                        .is_some_and(|p| view.models_port != Some(p))
                {
                    test = setup.draft.port();
                }
            }
            if let Some(port) = test {
                send_assistant(app, AssistantCommand::ListModels(port));
            }
            vec![]
        }
        Msg::SetupBack => {
            if let Some(setup) = app.assistant_setup.as_mut()
                && setup.saving.is_none()
            {
                setup.step = SetupStep::Where;
            }
            vec![]
        }
        Msg::SetupPort(text) => {
            if let Some(setup) = app.assistant_setup.as_mut() {
                setup.draft.port_input = text
                    .chars()
                    .filter(char::is_ascii_digit)
                    .take(PORT_DIGITS)
                    .collect();
            }
            vec![]
        }
        Msg::SetupTest => {
            // A lista vem da porta que esta no campo, mesmo sem gravar: e o teste dela.
            let port = app
                .assistant_setup
                .as_ref()
                .and_then(|s| s.draft.port())
                .filter(|_| !app.snapshot.assistant.listing);
            if let Some(port) = port {
                send_assistant(app, AssistantCommand::ListModels(port));
            }
            vec![]
        }
        Msg::SetupLocalModel(model) => {
            if let Some(setup) = app.assistant_setup.as_mut() {
                setup.draft.local_model = Some(model);
            }
            vec![]
        }
        Msg::SetupCloudModel(text) => {
            if let Some(setup) = app.assistant_setup.as_mut() {
                setup.draft.cloud_model = text;
            }
            vec![]
        }
        Msg::SetupDeny(deny) => {
            if let Some(setup) = app.assistant_setup.as_mut() {
                setup.draft.deny = deny;
            }
            vec![]
        }
        Msg::SetupFinish => {
            let Some(setup) = app.assistant_setup.as_ref() else {
                return vec![];
            };
            if !assistant_setup::can_finish(app, setup) {
                return vec![];
            }
            let saved = &app.snapshot.assistant.settings;
            let Some(settings) =
                crate::ui_model::assistant_setup::settings_to_save(saved, &setup.draft)
            else {
                return vec![];
            };
            // `take`: o campo esvazia no mesmo instante. A chave so vai com a nuvem: escolher o
            // Ollama com uma chave digitada no passo da nuvem nao a grava.
            let key = std::mem::take(&mut app.key_input);
            let key = (setup.draft.choice == ProviderChoice::Cloud && !key.trim().is_empty())
                .then(|| Secret::new(key));
            if key.is_none() && settings == *saved {
                // Nada a gravar: o gravado ja e isto.
                app.close_setup();
                return vec![];
            }
            // Hub fora do ar: o comando nao teria quem o grave. A chave digitada ja saiu do
            // campo (`take`) e nao volta: digitar de novo e mais seguro que guarda-la.
            if matches!(app.snapshot.status, Status::Failed(_) | Status::Stopped) {
                if let Some(setup) = app.assistant_setup.as_mut() {
                    setup.error = Some(HUB_DOWN_SAVE.into());
                }
                return vec![];
            }
            let expected = app
                .snapshot
                .assistant
                .configure_result
                .as_ref()
                .map_or(0, |(n, _)| *n)
                .wrapping_add(1);
            if let Some(setup) = app.assistant_setup.as_mut() {
                setup.saving = Some(expected);
                setup.error = None;
            }
            send_assistant(app, AssistantCommand::Configure { settings, key });
            vec![]
        }
        Msg::SetupReplaceKey => {
            if let Some(setup) = app.assistant_setup.as_mut()
                && setup.saving.is_none()
            {
                setup.replacing_key = true;
            }
            vec![]
        }
        Msg::SetupPreviewEvery(on) => {
            if let Some(setup) = app.assistant_setup.as_mut() {
                setup.draft.preview_every = on;
            }
            vec![]
        }
        Msg::SetupDisable => {
            if let Some(setup) = app.assistant_setup.as_mut()
                && setup.saving.is_none()
            {
                setup.draft.choice = ProviderChoice::None;
            }
            step(app, Msg::SetupFinish)
        }
        Msg::KeyInput(key) => {
            app.key_input = key.expose().to_string();
            vec![]
        }
        Msg::RemoveKey => {
            if app
                .assistant_setup
                .as_ref()
                .is_some_and(|s| s.saving.is_some())
            {
                return vec![];
            }
            app.key_input.clear();
            send_assistant(app, AssistantCommand::SaveKey(Secret::new(String::new())));
            vec![]
        }
        Msg::ShowCloudPreview => {
            if let Some(open) = awaiting_cloud_consent(app) {
                app.consent_preview = Some(open.id.clone());
            }
            vec![]
        }
        Msg::CancelPreview => {
            // So o "Cancelar": a abertura recem-criada, sem nada saido, some; o resto so fecha
            // a previa (`cancel_preview_message`).
            let busy = app.snapshot.assistant.busy;
            let cancel = analysis::shown_consent(app)
                .and_then(|open| analysis::cancel_preview_message(open, busy));
            app.consent_preview = None;
            match cancel {
                Some(message) => step(app, message),
                None => vec![],
            }
        }
        Msg::ClosePreview => {
            // Esc e o scrim: um gesto rapido nao apaga nada. A conversa continua esperando,
            // com "Ver previa e enviar" no pe.
            app.consent_preview = None;
            vec![]
        }
        Msg::ApproveCloudSend => {
            // O id vai junto: o nucleo so libera se for a conversa ainda aberta. E so a conversa
            // que a previa mostra: um clique que chega depois de abrir outra nao aprova esta.
            if let Some(open) = analysis::shown_consent(app) {
                let id = open.id.clone();
                app.consent_preview = None;
                send_assistant(app, AssistantCommand::ApproveCloudSend(id));
            }
            vec![]
        }
        Msg::KeyPressed(press) => match keys::shortcut(app, &press) {
            Some(message) => step(app, message),
            None => vec![],
        },
        Msg::FocusNext => vec![Effect::FocusNext],
        Msg::FocusPrevious => vec![Effect::FocusPrevious],
        Msg::Noop => vec![],
        Msg::Frame(at) => {
            app.motion.frame(at);
            vec![]
        }
        Msg::ToggleReduceMotion => {
            let reduce = !app.motion.reduce();
            app.motion.set_reduce(reduce);
            vec![Effect::SavePrefs(app.prefs())]
        }
    }
}

/// Quanto tempo "Apagar todas" fica armado depois do primeiro clique.
pub(crate) const DELETE_ALL_ARMED_FOR: Duration = Duration::from_secs(3);

/// Por que o dialogo nao gravou com o nucleo fora do ar.
pub(crate) const HUB_DOWN_SAVE: &str =
    "O hub não está rodando, então a configuração não foi gravada.";

/// A porta mais alta (65535) tem 5 digitos.
const PORT_DIGITS: usize = 5;

/// Pedido ao assistente no nucleo. Falha de envio (nucleo ja desligado) e ignorada como nos
/// outros comandos: a janela fecha junto.
fn send_assistant(app: &App, command: AssistantCommand) {
    let _ = app.handle.commands.send(Command::Assistant(command));
}

/// "Ana foi removida do hub". O genero e uma heuristica (a do prototipo): nome de pessoa
/// terminado em "a" e feminino; nome de aparelho (sem perfil conhecido) e sempre masculino
/// ("o Pixel 7").
pub(crate) fn removal_toast(person: &Person) -> String {
    format!(
        "{} foi {} do hub",
        person.display_name,
        if is_feminine(person) {
            "removida"
        } else {
            "removido"
        }
    )
}

/// A heuristica de genero de `removal_toast`, compartilhada com os textos do modal Remover para
/// o toast e o dialogo nunca discordarem sobre a mesma pessoa.
pub(crate) fn is_feminine(person: &Person) -> bool {
    person.user_known && person.display_name.trim_end().ends_with(['a', 'A'])
}

/// "Hoje" no fuso local, `YYYY-MM-DD`. Relogio so para exibicao e recorte, nunca para merge.
fn local_today(offset: UtcOffset) -> String {
    OffsetDateTime::now_utc()
        .to_offset(offset)
        .date()
        .format(format_description!("[year]-[month]-[day]"))
        .unwrap_or_default()
}

/// Fotos de um conjunto (aparelhos ou perfis) a partir dos pares `(chave, data URI)`: reaproveita
/// a foto quando o URI nao mudou, e so decodifica o que e novo ou trocou. A textura do toolkit
/// e refeita no lado do toolkit, a partir destes bytes.
fn sync_avatars(
    mut old: HashMap<String, Avatar>,
    wanted: Vec<(String, String)>,
) -> HashMap<String, Avatar> {
    let mut avatars = HashMap::new();
    for (key, uri) in wanted {
        match old.remove(&key) {
            Some(prev) if prev.uri == uri => {
                avatars.insert(key, prev);
            }
            _ => {
                let Some(bytes) = avatar_bytes(&uri) else {
                    continue;
                };
                avatars.insert(key, Avatar { uri, bytes });
            }
        }
    }
    avatars
}

#[cfg(test)]
pub(crate) mod tests {
    use tokio::sync::{mpsc, watch};

    use crate::dashboard::money::{MASK, leaks};
    use crate::desktop::{Fake, Headless};
    use crate::store::erase::DeviceData;
    use crate::ui_model::motion;

    use super::*;

    /// App de teste com canais de verdade e a integracao do sistema escolhida: o receptor de
    /// comandos fica com o teste.
    pub(crate) fn app_with_desktop(
        snapshot: Snapshot,
        prefs_dir: PathBuf,
        desktop: Rc<dyn Desktop>,
    ) -> (
        App,
        mpsc::UnboundedReceiver<Command>,
        watch::Sender<Snapshot>,
    ) {
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let (snap_tx, snap_rx) = watch::channel(snapshot);
        let handle = HubHandle {
            commands: cmd_tx,
            snapshot: snap_rx,
        };
        let app = App::new(
            handle,
            UtcOffset::UTC,
            UiPrefs::default(),
            prefs_dir,
            desktop,
        );
        (app, cmd_rx, snap_tx)
    }

    /// Sem bandeja: o comportamento da 1.0.0 (fechar desliga). Os testes antigos usam este.
    pub(crate) fn app_with(
        snapshot: Snapshot,
        prefs_dir: PathBuf,
    ) -> (
        App,
        mpsc::UnboundedReceiver<Command>,
        watch::Sender<Snapshot>,
    ) {
        app_with_desktop(snapshot, prefs_dir, Rc::new(Headless))
    }

    /// Com bandeja (o `Fake`) e janela aberta.
    pub(crate) fn with_tray(
        dir: &std::path::Path,
    ) -> (App, Rc<Fake>, mpsc::UnboundedReceiver<Command>) {
        let fake = Rc::new(Fake::with_tray());
        let (mut app, rx, _tx) =
            app_with_desktop(Snapshot::default(), dir.to_path_buf(), fake.clone());
        app.window = Some(WindowId(1));
        (app, fake, rx)
    }

    /// Espera a thread de `save_prefs` gravar o que o teste quer ver.
    pub(crate) fn wait_prefs(dir: &std::path::Path, done: impl Fn(&UiPrefs) -> bool) {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !done(&UiPrefs::load(dir)) {
            assert!(std::time::Instant::now() < deadline, "ui.json nao gravado");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn alternar_ocultar_refaz_reservas_e_nao_mexe_no_que_vai_ao_assistente() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _rx, _tx) = app_with_reserves(dir.path());
        let _ = update(&mut app, Msg::SelectScreen(Screen::Transactions));
        let shown_reserves = app.reserves.clone();
        let envelope = app.current_envelope();
        let findings = format!("{:?}", app.analysis);
        assert!(leaks(&format!("{shown_reserves:#?}")).is_some());

        // Alternar em Lancamentos refaz Reservas tambem: trocar de tela depois chega mascarado.
        let _ = update(&mut app, Msg::ToggleHideValues);
        assert_eq!(leaks(&format!("{:#?}", app.reserves)), None);
        assert_eq!(
            app.reserves.movements.first().map(|m| m.amount.as_str()),
            Some(MASK)
        );
        assert_eq!(app.reserves.totals, shown_reserves.totals);
        // O envelope e os achados guardam os valores reais: a Analise mascara so ao desenhar.
        // `rebuild` com o olho ligado e o caminho de snapshot novo, mes ou conta: recalcula os
        // achados e o envelope, que tem de sair igual (a meta da emergencia no envelope e o
        // "Faltam R$ ..." do achado vem do `emergency_view`, que eles pedem sempre visivel).
        assert!(findings.contains("R$ "), "{findings}");
        assert!(envelope.contains("R$ "), "{envelope}");
        app.rebuild();
        assert_eq!(app.current_envelope(), envelope);
        assert!(!envelope.contains('•'));
        assert_eq!(format!("{:?}", app.analysis), findings);
        assert_eq!(leaks(&format!("{:#?}", app.reserves)), None);
        assert_eq!(leaks(&format!("{:#?}", app.transactions)), None);

        let _ = update(&mut app, Msg::ToggleHideValues);
        assert_eq!(app.reserves, shown_reserves);
    }

    #[test]
    fn nasce_com_valores_ocultos_das_preferencias() {
        let dir = tempfile::tempdir().unwrap();
        let (cmd_tx, _rx) = mpsc::unbounded_channel();
        let (_tx, snap_rx) = watch::channel(Snapshot {
            dashboard: std::sync::Arc::new(crate::dashboard::fixtures()),
            ..Snapshot::default()
        });
        let app = App::new(
            HubHandle {
                commands: cmd_tx,
                snapshot: snap_rx,
            },
            UtcOffset::UTC,
            UiPrefs {
                hide_values: true,
                ..UiPrefs::default()
            },
            dir.path().to_path_buf(),
            Rc::new(Headless),
        );
        assert!(app.hide_values);
        assert!(app.dashboard.hidden);
        assert_eq!(app.dashboard.header.hide_toggle, "Mostrar valores");
    }

    #[test]
    fn barra_de_titulo_so_arrasta_depois_de_pressionar() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _rx, _tx) = app_with(Snapshot::default(), dir.path().to_path_buf());
        // Mover sem botao: nada.
        let _ = update(&mut app, Msg::TitleMoved);
        assert!(!app.title_pressed);
        let _ = update(&mut app, Msg::TitlePressed);
        assert!(app.title_pressed);
        // Mover com botao: arrasta uma vez e esquece o botao (o sistema engole o soltar).
        let _ = update(&mut app, Msg::TitleMoved);
        assert!(!app.title_pressed);
        // Duplo clique tambem esquece o botao.
        let _ = update(&mut app, Msg::TitlePressed);
        let _ = update(&mut app, Msg::ToggleMaximize);
        assert!(!app.title_pressed);
    }

    #[test]
    fn copiar_marca_o_campo_e_expira() {
        let dir = tempfile::tempdir().unwrap();
        let snap = Snapshot {
            addresses: vec![std::net::Ipv4Addr::new(192, 168, 0, 12)],
            https_port: 7777,
            http_port: 7778,
            ..Snapshot::default()
        };
        let (mut app, _rx, _tx) = app_with(snap, dir.path().to_path_buf());
        let _ = update(&mut app, Msg::Copy(CopyTarget::Address));
        assert!(app.is_copied(CopyTarget::Address));
        assert!(!app.is_copied(CopyTarget::Guide));
        // Timer chegou antes do prazo (outro clique adiou): continua.
        let _ = update(&mut app, Msg::CopyExpired);
        assert!(app.copied.is_some());
        app.copied = Some((CopyTarget::Address, Instant::now()));
        let _ = update(&mut app, Msg::CopyExpired);
        assert!(app.copied.is_none());
    }

    #[test]
    fn copiar_as_pastas_funciona_sem_rede() {
        let dir = tempfile::tempdir().unwrap();
        let snap = Snapshot {
            data_dir: PathBuf::from("C:/x/HubFinance/data"),
            ..Snapshot::default()
        };
        assert!(snap.addresses.is_empty());
        let (mut app, _rx, _tx) = app_with(snap, dir.path().to_path_buf());
        let _ = update(&mut app, Msg::Copy(CopyTarget::DataDir));
        assert!(app.is_copied(CopyTarget::DataDir));
        assert!(!app.is_copied(CopyTarget::Address));
        let _ = update(&mut app, Msg::Copy(CopyTarget::LogsDir));
        assert!(app.is_copied(CopyTarget::LogsDir));
        assert!(!app.is_copied(CopyTarget::DataDir));
    }

    #[test]
    fn nasce_sem_falha_ao_abrir_o_navegador() {
        let dir = tempfile::tempdir().unwrap();
        let (app, _rx, _tx) = app_with(Snapshot::default(), dir.path().to_path_buf());
        assert!(!app.releases_open_failed);
    }

    #[test]
    fn checar_atualizacao_envia_o_comando_de_checagem() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, mut rx, _tx) = app_with(Snapshot::default(), dir.path().to_path_buf());
        let _ = update(&mut app, Msg::CheckUpdate);
        assert!(matches!(
            rx.try_recv(),
            Ok(Command::Update(UpdateCommand::Check))
        ));
    }

    #[test]
    fn pagina_da_versao_abre_a_tag_da_release() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _rx, _tx) = app_with(Snapshot::default(), dir.path().to_path_buf());
        let fx = update(&mut app, Msg::OpenReleasePage("1.6.0".into()));
        assert!(matches!(
            fx.as_slice(),
            [Effect::OpenUrl(u)] if u == "https://github.com/LuizFer1/HubFinance/releases/tag/v1.6.0"
        ));
        let fx = update(&mut app, Msg::OpenReleasePage("1.6 &x".into()));
        assert!(matches!(
            fx.as_slice(),
            [Effect::OpenUrl(u)] if u == config::RELEASES_URL
        ));
    }

    #[test]
    fn falha_ao_abrir_o_navegador_liga_o_fallback() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _rx, _tx) = app_with(Snapshot::default(), dir.path().to_path_buf());
        let _ = update(&mut app, Msg::OpenUrlFailed);
        assert!(app.releases_open_failed);
    }

    #[test]
    fn copiar_sem_rede_nao_faz_nada() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _rx, _tx) = app_with(Snapshot::default(), dir.path().to_path_buf());
        let _ = update(&mut app, Msg::Copy(CopyTarget::Address));
        assert!(app.copied.is_none());
    }

    #[test]
    fn hover_de_linha_tolera_saida_atrasada() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _rx, _tx) = app_with(Snapshot::default(), dir.path().to_path_buf());
        let _ = update(&mut app, Msg::HoverRow("A".into()));
        let _ = update(&mut app, Msg::HoverRow("B".into()));
        let _ = update(&mut app, Msg::UnhoverRow("A".into()));
        assert_eq!(app.hover_row.as_deref(), Some("B"));
        let _ = update(&mut app, Msg::UnhoverRow("B".into()));
        assert_eq!(app.hover_row, None);
    }

    #[test]
    fn snapshot_novo_recalcula_pessoas_e_fotos() {
        use crate::dashboard::dataset::{Dataset, RawRow};
        use crate::hub::snapshot::DeviceView;

        let dir = tempfile::tempdir().unwrap();
        let (mut app, _rx, _tx) = app_with(Snapshot::default(), dir.path().to_path_buf());
        assert!(app.people.is_empty());

        let user = "01HZZZZZZZZZZZZZZZZZZZZZP1";
        let mut ds = Dataset::default();
        ds.apply([RawRow {
            table: "users".into(),
            id: user.into(),
            deleted_at: None,
            seq: 1,
            data: serde_json::json!({
                "name": "Ana",
                "color": "fuchsia",
                "avatar": "data:image/png;base64,iVBORw0KGgo="
            })
            .to_string(),
        }]);
        let device = DeviceView {
            device_id: "D1".into(),
            name: "Pixel da Ana".into(),
            paired_at: "2026-09-01T10:00:00Z".into(),
            last_seen_at: None,
            last_push_at: None,
            last_pull_at: None,
            revoked: false,
            user_id: Some(user.into()),
            ..DeviceView::default()
        };
        let snap = Snapshot {
            devices: vec![device],
            dashboard: std::sync::Arc::new(ds),
            ..Snapshot::default()
        };
        let _ = update(&mut app, Msg::Snapshot(Box::new(snap)));
        assert_eq!(app.people.len(), 1);
        assert_eq!(app.people[0].display_name, "Ana");
        assert!(app.avatars.contains_key("D1"));
    }

    pub(crate) fn app_with_two_people(
        dir: &std::path::Path,
    ) -> (
        App,
        mpsc::UnboundedReceiver<Command>,
        watch::Sender<Snapshot>,
    ) {
        use crate::hub::snapshot::DeviceView;
        let device = |id: &str, name: &str| DeviceView {
            device_id: id.into(),
            name: name.into(),
            paired_at: "2026-09-01T10:00:00Z".into(),
            last_seen_at: None,
            last_push_at: None,
            last_pull_at: None,
            revoked: false,
            user_id: None,
            ..DeviceView::default()
        };
        let snap = Snapshot {
            devices: vec![device("D1", "Pixel 7"), device("D2", "iPhone 13")],
            ..Snapshot::default()
        };
        app_with(snap, dir.to_path_buf())
    }

    pub(crate) fn revoked(rx: &mut mpsc::UnboundedReceiver<Command>) -> Vec<String> {
        let mut out = Vec::new();
        while let Ok(cmd) = rx.try_recv() {
            if let Command::RemoveDevice { device_id, .. } = cmd {
                out.push(device_id);
            }
        }
        out
    }

    // --- Conectar um celular ---

    pub(crate) fn phone(id: &str, name: &str) -> DeviceView {
        DeviceView {
            device_id: id.into(),
            name: name.into(),
            paired_at: "2026-10-03T10:00:00Z".into(),
            ..DeviceView::default()
        }
    }

    pub(crate) fn running_with(devices: Vec<DeviceView>) -> Snapshot {
        Snapshot {
            status: Status::Running,
            addresses: vec![std::net::Ipv4Addr::new(192, 168, 0, 12)],
            https_port: 7777,
            http_port: 7778,
            devices,
            ..Snapshot::default()
        }
    }

    #[test]
    fn conectar_com_aparelho_abre_o_dialogo_em_aparelhos_no_passo_1() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _rx, _tx) = app_with(
            running_with(vec![phone("D1", "Pixel 7")]),
            dir.path().to_path_buf(),
        );
        let _ = update(&mut app, Msg::OpenConnectDialog);
        assert_eq!(app.screen, Screen::Connection);
        assert_eq!(app.connect, Some(ConnectFlow::new(true)));
        assert!(connect::dialog_open(&app));
        assert!(!connect::shows_in_screen_flow(&app));
    }

    #[test]
    fn conectar_sem_aparelho_abre_o_fluxo_em_tela() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _rx, _tx) = app_with(running_with(vec![]), dir.path().to_path_buf());
        let _ = update(&mut app, Msg::OpenConnectDialog);
        assert_eq!(app.screen, Screen::Connection);
        assert_eq!(app.connect, Some(ConnectFlow::new(false)));
        assert!(connect::shows_in_screen_flow(&app));
        assert!(!connect::dialog_open(&app));
        // O botao dos vazios leva ao mesmo lugar.
        app.screen = Screen::Dashboard;
        app.connect = None;
        let _ = update(&mut app, Msg::OpenConnectDialog);
        assert!(connect::shows_in_screen_flow(&app));
    }

    #[test]
    fn continuar_e_voltar_andam_e_o_codigo_e_pedido_ao_entrar_no_passo_3() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, mut rx, _tx) = app_with(
            running_with(vec![phone("D1", "Pixel 7")]),
            dir.path().to_path_buf(),
        );
        let _ = update(&mut app, Msg::OpenConnectDialog);
        let _ = update(&mut app, Msg::ConnectBack);
        assert_eq!(app.connect.map(|f| f.step), Some(ConnectStep::WiFi));
        let _ = update(&mut app, Msg::ConnectNext);
        assert_eq!(app.connect.map(|f| f.step), Some(ConnectStep::Certificate));
        assert!(drain(&mut rx).is_empty(), "nada sai antes do passo 3");
        let _ = update(&mut app, Msg::ConnectNext);
        assert_eq!(app.connect.map(|f| f.step), Some(ConnectStep::Pair));
        assert_eq!(drain(&mut rx), vec![Command::IssuePairingToken]);
        // Continuar no ultimo passo nao faz nada.
        let _ = update(&mut app, Msg::ConnectNext);
        assert!(drain(&mut rx).is_empty());
        let _ = update(&mut app, Msg::ConnectBack);
        assert_eq!(app.connect.map(|f| f.step), Some(ConnectStep::Certificate));
        // Voltar do passo 3 cancela o codigo; voltar do 2 nao manda nada.
        assert_eq!(drain(&mut rx), vec![Command::CancelPairingToken]);
        let _ = update(&mut app, Msg::ConnectBack);
        assert!(drain(&mut rx).is_empty());
    }

    #[test]
    fn hub_fora_do_ar_nao_pede_codigo_ao_entrar_no_passo_3() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, mut rx, _tx) = app_with(Snapshot::default(), dir.path().to_path_buf());
        app.screen = Screen::Connection;
        app.connect = Some(ConnectFlow::new(true));
        let _ = update(&mut app, Msg::ConnectNext);
        let _ = update(&mut app, Msg::ConnectNext);
        assert_eq!(app.connect.map(|f| f.step), Some(ConnectStep::Pair));
        assert!(drain(&mut rx).is_empty());
    }

    #[test]
    fn segmentado_troca_o_sistema_do_passo_2() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _rx, _tx) = app_with(
            running_with(vec![phone("D1", "Pixel 7")]),
            dir.path().to_path_buf(),
        );
        let _ = update(&mut app, Msg::OpenConnectDialog);
        let _ = update(&mut app, Msg::ConnectNext);
        let _ = update(&mut app, Msg::ConnectOs(PhoneOs::Iphone));
        assert_eq!(app.connect.map(|f| f.os), Some(PhoneOs::Iphone));
        assert_eq!(app.connect.map(|f| f.step), Some(ConnectStep::Certificate));
        let _ = update(&mut app, Msg::ConnectOs(PhoneOs::Android));
        assert_eq!(app.connect.map(|f| f.os), Some(PhoneOs::Android));
    }

    #[test]
    fn fechar_ou_sair_da_tela_cancela_o_codigo() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, mut rx, _tx) = app_with(
            running_with(vec![phone("D1", "Pixel 7")]),
            dir.path().to_path_buf(),
        );
        let _ = update(&mut app, Msg::OpenConnectDialog);
        let _ = update(&mut app, Msg::ConnectClose);
        assert_eq!(app.connect, None);
        assert_eq!(drain(&mut rx), vec![Command::CancelPairingToken]);

        let _ = update(&mut app, Msg::OpenConnectDialog);
        let _ = update(&mut app, Msg::SelectScreen(Screen::Dashboard));
        assert_eq!(app.connect, None);
        assert_eq!(drain(&mut rx), vec![Command::CancelPairingToken]);
        // Sem fluxo aberto, trocar de tela nao manda nada.
        let _ = update(&mut app, Msg::SelectScreen(Screen::Connection));
        let _ = update(&mut app, Msg::SelectScreen(Screen::Dashboard));
        assert!(drain(&mut rx).is_empty());
    }

    #[test]
    fn aparelho_novo_fecha_o_dialogo_e_mostra_o_aviso() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, mut rx, _tx) = app_with(
            running_with(vec![phone("D1", "Pixel 7")]),
            dir.path().to_path_buf(),
        );
        let _ = update(&mut app, Msg::OpenConnectDialog);
        let _ = update(&mut app, Msg::ConnectNext);
        let _ = update(&mut app, Msg::ConnectNext);
        let _ = drain(&mut rx);
        let snap = running_with(vec![phone("D1", "Pixel 7"), phone("D2", "Pixel da Ana")]);
        let _ = update(&mut app, Msg::Snapshot(Box::new(snap)));
        assert_eq!(app.connect, None);
        assert_eq!(
            app.notice.as_ref().map(|(text, _)| text.as_str()),
            Some("Pixel da Ana conectado")
        );
        // Cancela mesmo assim: um "Gerar outro codigo" pode ter saido antes do snapshot.
        assert_eq!(drain(&mut rx), vec![Command::CancelPairingToken]);
        // O aviso some no tique depois do prazo.
        let _ = update(&mut app, Msg::Tick);
        assert!(app.notice.is_some());
        if let Some((_, until)) = app.notice.as_mut() {
            *until = Instant::now();
        }
        let _ = update(&mut app, Msg::Tick);
        assert_eq!(app.notice, None);
    }

    #[test]
    fn parear_de_novo_o_mesmo_aparelho_tambem_fecha_o_dialogo() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _rx, _tx) = app_with(
            running_with(vec![phone("D1", "Pixel 7")]),
            dir.path().to_path_buf(),
        );
        let _ = update(&mut app, Msg::OpenConnectDialog);
        // Mesmo id, ainda ativo, `paired_at` novo (o UPSERT do pareamento).
        let mut again = phone("D1", "Pixel 7");
        again.paired_at = "2026-11-26T10:00:00Z".into();
        let _ = update(&mut app, Msg::Snapshot(Box::new(running_with(vec![again]))));
        assert_eq!(app.connect, None);
        assert_eq!(
            app.notice.as_ref().map(|(text, _)| text.as_str()),
            Some("Pixel 7 conectado")
        );
        // Um snapshot qualquer (mesmo `paired_at`) nao e pareamento.
        app.notice = None;
        let _ = update(&mut app, Msg::OpenConnectDialog);
        let snap = app.snapshot.clone();
        let _ = update(&mut app, Msg::Snapshot(Box::new(snap)));
        assert!(app.connect.is_some());
        assert_eq!(app.notice, None);
    }

    #[test]
    fn remocao_pendente_nao_troca_a_lista_pelo_fluxo_e_desfazer_cancela_o_codigo() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, mut rx, _tx) = app_with(
            running_with(vec![phone("D1", "Pixel 7")]),
            dir.path().to_path_buf(),
        );
        app.refresh_people();
        app.screen = Screen::Connection;
        let _ = update(&mut app, Msg::AskRemove("D1".into()));
        let _ = update(&mut app, Msg::ConfirmRemove);
        // Durante o "Desfazer" o aparelho ainda conta: a lista fica, sem o fluxo em tela.
        assert!(!connect::in_screen_case(&app));
        assert!(!connect::shows_in_screen_flow(&app));
        // Fluxo em tela no passo 3 (como antes desta correcao) que o "Desfazer" esconderia.
        app.connect = Some(ConnectFlow {
            step: ConnectStep::Pair,
            ..ConnectFlow::new(false)
        });
        let _ = drain(&mut rx);
        let _ = update(&mut app, Msg::UndoRemove);
        assert_eq!(app.connect, None);
        assert_eq!(drain(&mut rx), vec![Command::CancelPairingToken]);
        // Depois que a remocao sai e o snapshot a reflete, o fluxo ocupa a tela.
        let mut gone = phone("D1", "Pixel 7");
        gone.revoked = true;
        let _ = update(&mut app, Msg::Snapshot(Box::new(running_with(vec![gone]))));
        assert!(connect::shows_in_screen_flow(&app));
    }

    #[test]
    fn primeiro_aparelho_encerra_o_fluxo_em_tela() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _rx, _tx) = app_with(running_with(vec![]), dir.path().to_path_buf());
        app.screen = Screen::Connection;
        // Fluxo em tela sem nenhum clique ainda (`connect` vazio): mesmo assim fecha e avisa.
        let snap = running_with(vec![phone("D1", "Pixel 8")]);
        let _ = update(&mut app, Msg::Snapshot(Box::new(snap)));
        assert_eq!(
            app.notice.as_ref().map(|(text, _)| text.as_str()),
            Some("Pixel 8 conectado")
        );
        assert!(!connect::shows_in_screen_flow(&app));
    }

    #[test]
    fn aparelhos_do_boot_ou_sem_fluxo_aberto_nao_viram_aviso() {
        let dir = tempfile::tempdir().unwrap();
        // Boot: o snapshot inicial (`Starting`) vem sem aparelhos e o primeiro `Running` os
        // traz todos.
        let (mut app, _rx, _tx) = app_with(Snapshot::default(), dir.path().to_path_buf());
        app.screen = Screen::Connection;
        let snap = running_with(vec![phone("D1", "Pixel 7")]);
        let _ = update(&mut app, Msg::Snapshot(Box::new(snap)));
        assert_eq!(app.notice, None);
        // Fora de Aparelhos, sem fluxo: um aparelho novo nao gera aviso.
        app.screen = Screen::Dashboard;
        let snap = running_with(vec![phone("D1", "Pixel 7"), phone("D2", "iPhone")]);
        let _ = update(&mut app, Msg::Snapshot(Box::new(snap)));
        assert_eq!(app.notice, None);
    }

    #[test]
    fn remover_pede_confirmacao_e_cancelar_nao_faz_nada() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, mut rx, _tx) = app_with_two_people(dir.path());
        let _ = update(&mut app, Msg::AskRemove("D1".into()));
        assert_eq!(
            app.confirm_remove.as_ref().map(|d| d.device_id.as_str()),
            Some("D1")
        );
        let _ = update(&mut app, Msg::CancelRemove);
        assert_eq!(app.confirm_remove, None);
        assert_eq!(app.pending_removal, None);
        assert!(revoked(&mut rx).is_empty());
        assert_eq!(app.visible_people().count(), 2);
    }

    #[test]
    fn confirmar_esconde_a_linha_e_desfazer_nao_envia_nada() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, mut rx, _tx) = app_with_two_people(dir.path());
        let _ = update(&mut app, Msg::AskRemove("D1".into()));
        let _ = update(&mut app, Msg::ConfirmRemove);
        assert_eq!(app.confirm_remove, None);
        let pending = app.pending_removal.clone().unwrap();
        assert_eq!(pending.device_id(), Some("D1"));
        assert_eq!(pending.toast, "Pixel 7 foi removido do hub");
        assert_eq!(
            app.visible_people()
                .map(|p| p.device_id.as_str())
                .collect::<Vec<_>>(),
            vec!["D2"]
        );
        // Tique antes do prazo: nada sai.
        let _ = update(&mut app, Msg::Tick);
        assert!(revoked(&mut rx).is_empty());
        let _ = update(&mut app, Msg::UndoRemove);
        assert_eq!(app.pending_removal, None);
        assert_eq!(app.visible_people().count(), 2);
        assert!(revoked(&mut rx).is_empty());
    }

    #[test]
    fn prazo_vencido_envia_a_revogacao() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, mut rx, _tx) = app_with_two_people(dir.path());
        let _ = update(&mut app, Msg::AskRemove("D1".into()));
        let _ = update(&mut app, Msg::ConfirmRemove);
        app.pending_removal.as_mut().unwrap().countdown =
            Countdown::new(Duration::ZERO, Instant::now());
        let _ = update(&mut app, Msg::Tick);
        assert_eq!(revoked(&mut rx), vec!["D1".to_string()]);
        assert_eq!(app.pending_removal, None);
    }

    #[test]
    fn fechar_o_toast_do_desfazer_envia_a_remocao_agora() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, mut rx, _tx) = app_with_two_people(dir.path());
        let _ = update(&mut app, Msg::AskRemove("D1".into()));
        let _ = update(&mut app, Msg::ConfirmRemove);
        assert!(drain(&mut rx).is_empty(), "nada sai antes do X");
        let _ = update(&mut app, Msg::DismissToast);
        assert_eq!(revoked(&mut rx), vec!["D1".to_string()]);
        assert_eq!(app.pending_removal, None);
    }

    #[test]
    fn prazo_do_desfazer_e_10_s_e_pausa_com_o_mouse_no_toast() {
        assert_eq!(UNDO_FOR, Duration::from_secs(10));
        let dir = tempfile::tempdir().unwrap();
        let (mut app, mut rx, _tx) = app_with_two_people(dir.path());
        let _ = update(&mut app, Msg::AskRemove("D1".into()));
        let _ = update(&mut app, Msg::ConfirmRemove);
        let _ = update(&mut app, Msg::ToastHover(true));
        assert!(app.pending_removal.as_ref().unwrap().countdown.paused());
        // Prazo ja vencido pelo relogio (20 s corridos), mas pausado aos 5 s: so a pausa impede o
        // envio. Sem ela este mesmo `Tick` enviaria.
        let start = Instant::now()
            .checked_sub(Duration::from_secs(20))
            .expect("relogio com menos de 20 s");
        let mut countdown = Countdown::new(UNDO_FOR, start);
        countdown.pause(start + Duration::from_secs(5));
        app.pending_removal.as_mut().unwrap().countdown = countdown;
        let _ = update(&mut app, Msg::Tick);
        assert!(app.pending_removal.is_some());
        assert!(revoked(&mut rx).is_empty());
        // Soltando o mouse, volta a correr de onde parou: faltam ~5 s, nao 0 nem 10.
        let _ = update(&mut app, Msg::ToastHover(false));
        let pending = app.pending_removal.as_ref().unwrap();
        assert!(!pending.countdown.paused());
        let left = pending.countdown.remaining(Instant::now());
        assert!(left > Duration::from_secs(4) && left <= Duration::from_secs(5));
        let _ = update(&mut app, Msg::Tick);
        assert!(revoked(&mut rx).is_empty());
        // Esgotado o restante, o envio sai.
        app.pending_removal.as_mut().unwrap().countdown =
            Countdown::new(Duration::ZERO, Instant::now());
        let _ = update(&mut app, Msg::Tick);
        assert_eq!(revoked(&mut rx), vec!["D1".to_string()]);
        // Sem remocao pendente, passar o mouse nao faz nada.
        let _ = update(&mut app, Msg::UndoRemove);
        let _ = update(&mut app, Msg::ToastHover(true));
        assert_eq!(app.pending_removal, None);
    }

    #[test]
    fn prazo_so_volta_quando_mouse_e_foco_saem() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _rx, _tx) = app_with_two_people(dir.path());
        let _ = update(&mut app, Msg::AskRemove("D1".into()));
        let _ = update(&mut app, Msg::ConfirmRemove);
        let paused = |app: &App| app.pending_removal.as_ref().unwrap().countdown.paused();
        let _ = update(&mut app, Msg::ToastHover(true));
        let _ = update(&mut app, Msg::ToastFocus(true));
        let _ = update(&mut app, Msg::ToastHover(false));
        assert!(paused(&app), "o foco ainda esta dentro");
        let _ = update(&mut app, Msg::ToastHover(true));
        let _ = update(&mut app, Msg::ToastFocus(false));
        assert!(paused(&app), "o mouse ainda esta em cima");
        let _ = update(&mut app, Msg::ToastHover(false));
        assert!(!paused(&app));
    }

    #[test]
    fn outra_remocao_ou_trocar_de_tela_envia_a_pendente() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, mut rx, _tx) = app_with_two_people(dir.path());
        app.screen = Screen::Connection;
        let _ = update(&mut app, Msg::AskRemove("D1".into()));
        let _ = update(&mut app, Msg::ConfirmRemove);
        let _ = update(&mut app, Msg::AskRemove("D2".into()));
        let _ = update(&mut app, Msg::ConfirmRemove);
        assert_eq!(revoked(&mut rx), vec!["D1".to_string()]);
        assert_eq!(
            app.pending_removal.as_ref().unwrap().device_id(),
            Some("D2")
        );
        let _ = update(&mut app, Msg::SelectScreen(Screen::Dashboard));
        assert_eq!(revoked(&mut rx), vec!["D2".to_string()]);
    }

    #[test]
    fn clicar_na_tela_atual_so_volta_ao_topo() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, mut rx, _tx) = app_with_two_people(dir.path());
        app.screen = Screen::Connection;
        let _ = update(&mut app, Msg::AskRemove("D1".into()));
        let _ = update(&mut app, Msg::ConfirmRemove);
        app.key_input = "sk-rascunho".into();
        let effects = step(&mut app, Msg::SelectScreen(Screen::Connection));
        // Volta ao topo, mas a remocao continua pendente (com "Desfazer") e nada saiu.
        assert!(matches!(effects.as_slice(), [Effect::ScrollToTop]));
        assert!(revoked(&mut rx).is_empty());
        assert_eq!(
            app.pending_removal
                .as_ref()
                .and_then(PendingRemoval::device_id),
            Some("D1")
        );
        assert_eq!(app.key_input, "sk-rascunho");
        let _ = update(&mut app, Msg::UndoRemove);
        assert_eq!(app.pending_removal, None);
    }

    #[test]
    fn fechar_com_remocao_pendente_revoga_antes_do_shutdown() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, mut rx, _tx) = app_with_two_people(dir.path());
        let _ = update(&mut app, Msg::AskRemove("D1".into()));
        let _ = update(&mut app, Msg::ConfirmRemove);
        let _ = update(&mut app, Msg::CloseRequested);
        assert!(matches!(
            rx.try_recv(),
            Ok(Command::RemoveDevice { device_id, .. }) if device_id == "D1"
        ));
        assert!(matches!(rx.try_recv(), Ok(Command::Shutdown)));
    }

    // --- modal por area, desfazer e aviso de aparelho removido ---

    pub(crate) fn data() -> DeviceData {
        DeviceData {
            budgets: 3,
            transactions: 100,
            internal_transfers: 4,
            reserves: 2,
            reserve_movements: 14,
            recurrences: 1,
            adjustments: 2,
            ..DeviceData::default()
        }
    }

    pub(crate) fn view(
        id: &str,
        name: &str,
        revoked: bool,
        kept: bool,
        data: DeviceData,
    ) -> DeviceView {
        DeviceView {
            device_id: id.into(),
            name: name.into(),
            paired_at: "2026-09-01T10:00:00Z".into(),
            revoked,
            data_kept: kept,
            data,
            ..DeviceView::default()
        }
    }

    pub(crate) fn app_with_data(
        dir: &std::path::Path,
        devices: Vec<DeviceView>,
    ) -> (
        App,
        mpsc::UnboundedReceiver<Command>,
        watch::Sender<Snapshot>,
    ) {
        let snap = Snapshot {
            devices,
            ..Snapshot::default()
        };
        app_with(snap, dir.to_path_buf())
    }

    pub(crate) fn drain(rx: &mut mpsc::UnboundedReceiver<Command>) -> Vec<Command> {
        let mut out = Vec::new();
        while let Ok(cmd) = rx.try_recv() {
            out.push(cmd);
        }
        out
    }

    pub(crate) fn only(area: Area) -> AreaSet {
        [area].into_iter().collect()
    }

    #[test]
    fn nada_marcado_manda_remove_device_vazio() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, mut rx, _tx) = app_with_data(
            dir.path(),
            vec![view("D1", "Pixel 7", false, false, data())],
        );
        let _ = update(&mut app, Msg::AskRemove("D1".into()));
        let _ = update(&mut app, Msg::RemoveContinue);
        assert_eq!(app.confirm_remove.as_ref().unwrap().step, RemoveStep::Data);
        let _ = update(&mut app, Msg::RemoveContinue);
        // Manter tudo e o padrao: nao ha passo de revisao.
        assert_eq!(app.confirm_remove, None);
        app.pending_removal.as_mut().unwrap().countdown =
            Countdown::new(Duration::ZERO, Instant::now());
        let _ = update(&mut app, Msg::Tick);
        assert_eq!(
            drain(&mut rx),
            vec![Command::RemoveDevice {
                device_id: "D1".into(),
                erase: AreaSet::default()
            }]
        );
    }

    #[test]
    fn marcar_area_exige_o_passo_2_e_voltar_nao_envia_nada() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, mut rx, _tx) = app_with_data(
            dir.path(),
            vec![view("D1", "Pixel 7", false, false, data())],
        );
        let _ = update(&mut app, Msg::AskRemove("D1".into()));
        assert_eq!(
            app.confirm_remove.as_ref().unwrap().step,
            RemoveStep::Confirm
        );
        let _ = update(&mut app, Msg::RemoveContinue);
        let _ = update(&mut app, Msg::ChooseRemove(RemoveChoice::EraseAll));
        let dialog = app.confirm_remove.clone().unwrap();
        assert_eq!(dialog.selected, AreaSet::all());
        assert_eq!(dialog.step, RemoveStep::Data);
        // Mensagem fora de ordem: confirmar em Dados com area marcada nao apaga nada.
        let _ = update(&mut app, Msg::ConfirmRemove);
        assert_eq!(app.pending_removal, None);
        assert_eq!(
            app.confirm_remove.as_ref().unwrap().step,
            RemoveStep::Review
        );
        let _ = update(&mut app, Msg::RemoveBack);
        assert_eq!(app.confirm_remove.as_ref().unwrap().step, RemoveStep::Data);
        let _ = update(&mut app, Msg::RemoveContinue);
        assert_eq!(
            app.confirm_remove.as_ref().unwrap().step,
            RemoveStep::Review
        );
        let _ = update(&mut app, Msg::RemoveBack);
        let _ = update(&mut app, Msg::CancelRemove);
        assert_eq!(app.confirm_remove, None);
        assert_eq!(app.pending_removal, None);
        assert!(drain(&mut rx).is_empty());
    }

    #[test]
    fn area_sem_dados_fica_desabilitada() {
        let dir = tempfile::tempdir().unwrap();
        let only_budgets = DeviceData {
            budgets: 2,
            ..DeviceData::default()
        };
        let (mut app, _rx, _tx) = app_with_data(
            dir.path(),
            vec![view("D1", "Pixel 7", false, false, only_budgets)],
        );
        let _ = update(&mut app, Msg::AskRemove("D1".into()));
        assert!(app.confirm_remove.as_ref().unwrap().selected.is_empty());
        // "Apagar tudo" marca so as areas que tem dados; "Manter tudo" desmarca.
        let _ = update(&mut app, Msg::ChooseRemove(RemoveChoice::EraseAll));
        assert_eq!(
            app.confirm_remove.as_ref().unwrap().selected,
            only(Area::Budgets)
        );
        let _ = update(&mut app, Msg::ChooseRemove(RemoveChoice::Keep));
        assert!(app.confirm_remove.as_ref().unwrap().selected.is_empty());
        let _ = update(&mut app, Msg::ChooseRemove(RemoveChoice::EraseAll));
        assert_eq!(
            app.confirm_remove.as_ref().unwrap().selected,
            only(Area::Budgets)
        );
    }

    #[test]
    fn desfazer_cancela_a_remocao_e_o_apagar() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, mut rx, _tx) = app_with_data(
            dir.path(),
            vec![view("D1", "Pixel 7", false, false, data())],
        );
        let _ = update(&mut app, Msg::AskRemove("D1".into()));
        let _ = update(&mut app, Msg::RemoveContinue);
        let _ = update(&mut app, Msg::ChooseRemove(RemoveChoice::EraseAll));
        let _ = update(&mut app, Msg::RemoveContinue);
        let _ = update(&mut app, Msg::ConfirmRemove);
        assert_eq!(app.visible_people().count(), 0);
        let _ = update(&mut app, Msg::UndoRemove);
        assert_eq!(app.pending_removal, None);
        assert_eq!(app.visible_people().count(), 1);
        let _ = update(&mut app, Msg::Tick);
        let _ = update(&mut app, Msg::SelectScreen(Screen::Dashboard));
        assert!(drain(&mut rx).is_empty());
    }

    #[test]
    fn aparelho_orfao_abre_em_dados_e_voltar_nao_sai_dele() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _rx, _tx) = app_with_data(
            dir.path(),
            vec![view("ORFAO", "Orfao", true, false, data())],
        );
        let _ = update(&mut app, Msg::DecideOrphan);
        assert_eq!(app.confirm_remove.as_ref().unwrap().step, RemoveStep::Data);
        let _ = update(&mut app, Msg::RemoveBack);
        assert_eq!(app.confirm_remove.as_ref().unwrap().step, RemoveStep::Data);
        app.confirm_remove = None;
        let _ = update(&mut app, Msg::AskRemove("ORFAO".into()));
        assert_eq!(app.confirm_remove.as_ref().unwrap().step, RemoveStep::Data);
        let _ = update(&mut app, Msg::RemoveBack);
        assert_eq!(app.confirm_remove.as_ref().unwrap().step, RemoveStep::Data);
    }

    #[test]
    fn decidir_apagar_de_removido_tem_desfazer_e_nao_revoga() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, mut rx, _tx) = app_with_data(
            dir.path(),
            vec![view("ORFAO", "Orfao", true, false, data())],
        );
        let _ = update(&mut app, Msg::DecideOrphan);
        let _ = update(&mut app, Msg::ChooseRemove(RemoveChoice::EraseAll));
        let _ = update(&mut app, Msg::RemoveContinue);
        assert_eq!(
            crate::ui_model::remove::confirm_label(&data(), AreaSet::all(), true),
            "Apagar 122 itens"
        );
        let _ = update(&mut app, Msg::ConfirmRemove);
        // O aparelho some do aviso na hora (apagar pendente), mas nada saiu.
        assert!(app.orphans().is_empty());
        assert!(drain(&mut rx).is_empty());
        let _ = update(&mut app, Msg::UndoRemove);
        assert_eq!(app.orphans().len(), 1);
        let _ = update(&mut app, Msg::DecideOrphan);
        let _ = update(&mut app, Msg::ChooseRemove(RemoveChoice::EraseAll));
        let _ = update(&mut app, Msg::RemoveContinue);
        let _ = update(&mut app, Msg::ConfirmRemove);
        app.pending_removal.as_mut().unwrap().countdown =
            Countdown::new(Duration::ZERO, Instant::now());
        let _ = update(&mut app, Msg::Tick);
        assert_eq!(
            drain(&mut rx),
            vec![Command::EraseDeviceData {
                device_id: "ORFAO".into(),
                areas: AreaSet::all()
            }]
        );
    }

    #[test]
    fn genero_do_toast() {
        use crate::dashboard::people::Person;
        let person = |name: &str, known: bool| Person {
            device_id: "D".into(),
            display_name: name.into(),
            color: None,
            color_name: None,
            avatar_uri: None,
            device_name: "Pixel".into(),
            paired_at: String::new(),
            last_seen_at: None,
            user_known: known,
        };
        assert_eq!(
            removal_toast(&person("Ana", true)),
            "Ana foi removida do hub"
        );
        assert_eq!(
            removal_toast(&person("Luiz", true)),
            "Luiz foi removido do hub"
        );
        assert_eq!(
            removal_toast(&person("Pixel da Ana", false)),
            "Pixel da Ana foi removido do hub"
        );
    }

    /// App com o dataset de exemplo e "hoje" fixo em 24 de setembro de 2026.
    pub(crate) fn app_with_fixtures(
        dir: &std::path::Path,
    ) -> (
        App,
        mpsc::UnboundedReceiver<Command>,
        watch::Sender<Snapshot>,
    ) {
        use crate::hub::snapshot::DeviceView;
        let device = |id: &str, push: Option<&str>, revoked: bool| DeviceView {
            device_id: id.into(),
            name: format!("Aparelho {id}"),
            paired_at: "2026-09-01T10:00:00Z".into(),
            last_seen_at: None,
            last_push_at: push.map(Into::into),
            last_pull_at: None,
            revoked,
            user_id: None,
            ..DeviceView::default()
        };
        let snap = Snapshot {
            devices: vec![
                device("D1", Some("2026-09-24T10:00:00Z"), false),
                device("D2", None, false),
                device("D3", Some("2026-09-01T10:00:00Z"), true),
            ],
            dashboard: std::sync::Arc::new(crate::dashboard::fixtures()),
            ..Snapshot::default()
        };
        let (mut app, rx, tx) = app_with(snap, dir.to_path_buf());
        app.set_today("2026-09-24".into());
        (app, rx, tx)
    }

    #[test]
    fn nasce_no_mes_corrente_com_as_telas_calculadas() {
        let dir = tempfile::tempdir().unwrap();
        let (app, _rx, _tx) = app_with_fixtures(dir.path());
        assert_eq!(app.months.len(), 12);
        assert_eq!(app.month_idx, 11);
        assert_eq!(app.month(), "2026-09");
        assert_eq!(app.dashboard.month, "2026-09");
        assert!(app.dashboard.is_current);
        assert_eq!(
            app.dashboard.header.partial.as_deref(),
            Some("Parcial · até 24 set")
        );
        assert_eq!(app.transactions.list.count, 7);
        // So D1: D2 nunca enviou, D3 foi revogado.
        assert_eq!(app.transactions.synced_devices, 1);
    }

    #[test]
    fn paginacao_carrega_mais_e_volta_ao_trocar_mes_ou_filtro() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _rx, _tx) = app_with_fixtures(dir.path());
        assert_eq!(app.transactions.visible_rows, 50);
        assert!(!app.transactions.has_more());
        let _ = update(&mut app, Msg::LoadMore);
        assert_eq!(app.visible_rows, 50, "nada a carregar");
        app.visible_rows = 2;
        app.rebuild();
        assert_eq!(app.transactions.shown_count(), 2);
        assert!(app.transactions.has_more());
        assert!(
            app.transactions
                .showing_label()
                .starts_with("Mostrando 2 de 7")
        );
        let rows: usize = app
            .transactions
            .shown_groups()
            .iter()
            .map(|(_, r)| r.len())
            .sum();
        assert_eq!(rows, 2);
        let _ = update(&mut app, Msg::LoadMore);
        assert_eq!(app.visible_rows, 52);
        assert!(!app.transactions.has_more());
        app.visible_rows = 2;
        let _ = update(&mut app, Msg::PrevMonth);
        assert_eq!(app.visible_rows, 50);
        app.visible_rows = 2;
        let _ = update(&mut app, Msg::SetType(TypeFilter::Income));
        assert_eq!(app.visible_rows, 50);
        app.visible_rows = 80;
        let _ = update(&mut app, Msg::ToggleHideValues);
        assert_eq!(app.transactions.visible_rows, 80);
    }

    /// Snapshot da Grafite com 40 entradas a mais em novembro (60 linhas) e uma conta comercial:
    /// o corte padrao de 50 e a troca de conta passam a existir de verdade.
    fn grafite_60_snapshot() -> Snapshot {
        use crate::dashboard::dataset::{BOOKS, TRANSACTIONS};
        use crate::dashboard::{dataset_from, grafite_rows};
        let mut rows = grafite_rows();
        for i in 0..40 {
            rows.push((
                TRANSACTIONS,
                format!("1105-{i:02}-EXTRA"),
                serde_json::json!({ "kind": "income", "description": "x", "amountMinor": 100,
                    "occurredOn": "2026-11-05" }),
            ));
        }
        rows.push((
            BOOKS,
            "BK".to_string(),
            serde_json::json!({ "kind": "business", "name": "Padaria", "color": "amber",
                "icon": "storefront" }),
        ));
        Snapshot {
            dashboard: std::sync::Arc::new(dataset_from(rows)),
            ..Snapshot::default()
        }
    }

    #[test]
    fn paginacao_da_grafite_corta_em_50_carrega_mais_e_volta_ao_trocar_de_mes_conta_ou_filtro() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _rx, _tx) = app_with(grafite_60_snapshot(), dir.path().to_path_buf());
        app.set_today(crate::dashboard::GRAFITE_TODAY.into());
        assert_eq!(app.month(), "2026-11");
        assert_eq!(app.transactions.list.count, 60);
        assert_eq!(app.transactions.shown_count(), 50);
        assert!(app.transactions.has_more());
        let _ = update(&mut app, Msg::LoadMore);
        assert_eq!(app.visible_rows, 100);
        assert_eq!(app.transactions.shown_count(), 60);
        assert!(!app.transactions.has_more());
        // Mes: volta a 50 (e o rebuild preserva o que foi carregado enquanto nada muda).
        let _ = update(&mut app, Msg::PrevMonth);
        assert_eq!(app.visible_rows, 50);
        let _ = update(&mut app, Msg::NextMonth);
        let _ = update(&mut app, Msg::LoadMore);
        assert_eq!(app.visible_rows, 100);
        // Filtro.
        let _ = update(&mut app, Msg::SetType(TypeFilter::Income));
        assert_eq!(app.visible_rows, 50);
        // Conta: Pessoal -> Comercial (a lista de la e outra, com filtros limpos).
        let _ = update(&mut app, Msg::ClearFilters);
        let _ = update(&mut app, Msg::LoadMore);
        assert_eq!(app.visible_rows, 100);
        let _ = update(&mut app, Msg::SelectBook(Book::Business));
        assert_eq!(app.book, Book::Business);
        assert_eq!(app.visible_rows, 50);
        assert_eq!(app.transactions.visible_rows, 50);
        // Virada de "hoje" que tira o mes escolhido da janela: outro mes, volta a 50.
        let _ = update(&mut app, Msg::SelectBook(Book::Personal));
        let _ = update(&mut app, Msg::LoadMore);
        assert_eq!(app.visible_rows, 100);
        app.set_today("2028-03-10".into());
        assert_eq!(app.month(), "2028-03");
        assert_eq!(app.visible_rows, 50);
    }

    #[test]
    fn mes_atual_vai_ao_ultimo_mes_e_zera_a_paginacao() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _rx, _tx) = app_with_fixtures(dir.path());
        let last = app.months.len() - 1;
        // Ja no ultimo mes: nao mexe em nada (nem no que o usuario carregou).
        app.visible_rows = 100;
        app.upcoming_expanded = true;
        let _ = update(&mut app, Msg::CurrentMonth);
        assert_eq!(app.month_idx, last);
        assert_eq!(app.visible_rows, 100);
        assert!(app.upcoming_expanded);
        // Longe do ultimo: vai a ele, zera a paginacao e recolhe "Proximas saidas".
        let _ = update(&mut app, Msg::PrevMonth);
        let _ = update(&mut app, Msg::PrevMonth);
        app.visible_rows = 150;
        app.upcoming_expanded = true;
        let _ = update(&mut app, Msg::CurrentMonth);
        assert_eq!(app.month_idx, last);
        assert_eq!(app.visible_rows, PAGE_STEP);
        assert!(!app.upcoming_expanded);
    }

    #[test]
    fn seletor_de_mes_satura_nos_limites() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _rx, _tx) = app_with_fixtures(dir.path());
        let _ = update(&mut app, Msg::NextMonth);
        assert_eq!(app.month_idx, 11, "nao passa do corrente");
        let _ = update(&mut app, Msg::PrevMonth);
        assert_eq!(app.month(), "2026-08");
        assert_eq!(app.dashboard.month, "2026-08");
        assert!(!app.dashboard.is_current);
        assert_eq!(app.dashboard.header.partial, None);
        assert!(app.dashboard.whats_next.is_none());
        assert_eq!(app.transactions.month, "2026-08");
        for _ in 0..20 {
            let _ = update(&mut app, Msg::PrevMonth);
        }
        assert_eq!(app.month_idx, 0);
        assert_eq!(app.month(), "2025-10");
        let _ = update(&mut app, Msg::NextMonth);
        assert_eq!(app.month(), "2025-11");
    }

    #[test]
    fn virada_do_dia_anda_a_janela_e_mantem_o_mes() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _rx, _tx) = app_with_fixtures(dir.path());
        let _ = update(&mut app, Msg::PrevMonth);
        app.set_today("2026-10-01".into());
        assert_eq!(app.months.last().map(String::as_str), Some("2026-10"));
        assert_eq!(app.month(), "2026-08");
        assert_eq!(app.month_idx, 9);
        // O mes escolhido saiu da janela: volta ao corrente.
        app.set_today("2027-12-01".into());
        assert_eq!(app.month_idx, 11);
        assert_eq!(app.month(), "2027-12");
        assert_eq!(app.dashboard.month, "2027-12");
        assert!(app.dashboard.is_current);
    }

    #[test]
    fn snapshot_com_dataset_novo_recalcula_as_telas() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _rx, _tx) = app_with(Snapshot::default(), dir.path().to_path_buf());
        app.set_today("2026-09-24".into());
        assert!(app.dashboard.is_empty);
        let snap = Snapshot {
            dashboard: std::sync::Arc::new(crate::dashboard::fixtures()),
            ..Snapshot::default()
        };
        let _ = update(&mut app, Msg::Snapshot(Box::new(snap)));
        assert!(!app.dashboard.is_empty);
        assert_eq!(
            app.dashboard.recent.lines.len(),
            crate::dashboard::grafite::RECENT_LINES
        );
    }

    #[test]
    fn ver_todas_abre_no_lugar_sobrevive_ao_sync_e_fecha_ao_trocar_de_mes() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _rx, _tx) = app_with_fixtures(dir.path());
        assert!(!app.upcoming_expanded);
        let _ = update(&mut app, Msg::ExpandUpcoming);
        assert!(app.upcoming_expanded);
        // Um sync novo recalcula a tela mas nao fecha a lista de quem esta lendo.
        let snap = Snapshot {
            dashboard: std::sync::Arc::new(crate::dashboard::fixtures()),
            ..Snapshot::default()
        };
        let _ = update(&mut app, Msg::Snapshot(Box::new(snap)));
        assert!(app.upcoming_expanded);
        let _ = update(&mut app, Msg::PrevMonth);
        assert!(!app.upcoming_expanded);
    }

    #[test]
    fn fotos_dos_perfis_por_user_id() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _rx, _tx) = app_with_fixtures(dir.path());
        assert!(app.user_avatars.is_empty());
        let mut ds = (*app.snapshot.dashboard).clone();
        ds.apply([crate::dashboard::dataset::RawRow {
            table: "users".into(),
            id: "U1".into(),
            deleted_at: None,
            seq: 1000,
            data: serde_json::json!({
                "name": "Ana",
                "color": "fuchsia",
                "avatar": "data:image/png;base64,iVBORw0KGgo="
            })
            .to_string(),
        }]);
        let snap = Snapshot {
            dashboard: std::sync::Arc::new(ds),
            ..app.snapshot.clone()
        };
        let _ = update(&mut app, Msg::Snapshot(Box::new(snap)));
        assert!(app.user_avatars.contains_key("U1"));
        assert!(!app.user_avatars.contains_key("U2"));
    }

    #[test]
    fn menu_de_categoria_abre_fecha_e_escolhe() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _rx, _tx) = app_with_fixtures(dir.path());
        let _ = update(&mut app, Msg::ToggleCategoryMenu);
        assert!(app.cat_menu_open);
        let _ = update(&mut app, Msg::ToggleCategoryMenu);
        assert!(!app.cat_menu_open);
        let _ = update(&mut app, Msg::ToggleCategoryMenu);
        let _ = update(&mut app, Msg::CloseCategoryMenu);
        assert!(!app.cat_menu_open, "clicar fora fecha");
        let _ = update(&mut app, Msg::ToggleCategoryMenu);
        let _ = update(&mut app, Msg::PickCategory(Some("C1".into())));
        assert!(!app.cat_menu_open, "escolher fecha");
        assert_eq!(app.filters.category.as_deref(), Some("C1"));
        assert_eq!(app.transactions.list.count, 1);
        assert_eq!(
            app.transactions
                .selected_category
                .as_ref()
                .map(|c| c.name.as_str()),
            Some("Alimentação")
        );
        let _ = update(&mut app, Msg::PickCategory(Some(String::new())));
        assert_eq!(
            app.transactions.list.count, 2,
            "sem categoria: nula e apagada"
        );
        app.screen = Screen::Transactions;
        let _ = update(&mut app, Msg::ToggleCategoryMenu);
        let _ = update(&mut app, Msg::SelectScreen(Screen::Dashboard));
        assert!(!app.cat_menu_open, "trocar de tela fecha");
    }

    #[test]
    fn chips_de_autor_e_tipo() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _rx, _tx) = app_with_fixtures(dir.path());
        // Setembro tem lancamento sem autor: ha tres chips (Ana, Luiz, Sem autor).
        assert!(app.transactions.unauthored_chip);
        let _ = update(&mut app, Msg::ToggleAuthor("U1".into()));
        assert_eq!(app.transactions.list.count, 3);
        let _ = update(&mut app, Msg::ToggleAuthor("U2".into()));
        assert_eq!(app.filters.authors.len(), 2, "falta o Sem autor");
        let _ = update(&mut app, Msg::ToggleAuthor(String::new()));
        assert!(app.filters.authors.is_empty(), "todos marcados = Todos");
        assert_eq!(app.transactions.list.count, 7);
        let _ = update(&mut app, Msg::ToggleAuthor("U2".into()));
        let _ = update(&mut app, Msg::AllAuthors);
        assert!(app.filters.authors.is_empty());
        let _ = update(&mut app, Msg::SetType(TypeFilter::Income));
        assert_eq!(app.transactions.list.count, 1);
        let _ = update(&mut app, Msg::SetType(TypeFilter::All));
        assert!(!app.filters.is_active());
    }

    #[test]
    fn filtros_sobrevivem_a_troca_de_mes_e_limpar_zera() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _rx, _tx) = app_with_fixtures(dir.path());
        let _ = update(&mut app, Msg::PickCategory(Some("C2".into())));
        let _ = update(&mut app, Msg::SetType(TypeFilter::Expense));
        let _ = update(&mut app, Msg::PrevMonth);
        assert_eq!(app.filters.category.as_deref(), Some("C2"));
        assert_eq!(app.filters.kind, TypeFilter::Expense);
        assert_eq!(app.transactions.month, "2026-08");
        assert_eq!(app.transactions.list.count, 1, "aluguel de agosto");
        let _ = update(&mut app, Msg::ToggleCategoryMenu);
        let _ = update(&mut app, Msg::ClearFilters);
        assert_eq!(app.filters, Filters::default());
        assert!(!app.cat_menu_open);
        assert_eq!(app.transactions.list.count, 3);
    }

    /// App com `fixtures_with_reserves()` e "hoje" fixo em 24 de setembro de 2026.
    pub(crate) fn app_with_reserves(
        dir: &std::path::Path,
    ) -> (
        App,
        mpsc::UnboundedReceiver<Command>,
        watch::Sender<Snapshot>,
    ) {
        let snap = Snapshot {
            dashboard: std::sync::Arc::new(crate::dashboard::fixtures_with_reserves()),
            ..Snapshot::default()
        };
        let (mut app, rx, tx) = app_with(snap, dir.to_path_buf());
        app.set_today("2026-09-24".into());
        (app, rx, tx)
    }

    #[test]
    fn tela_reservas_nasce_vazia_e_recalcula_com_o_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _rx, _tx) = app_with(Snapshot::default(), dir.path().to_path_buf());
        assert!(app.reserves.is_empty);
        let _ = update(&mut app, Msg::SelectScreen(Screen::Reserves));
        assert_eq!(app.screen, Screen::Reserves);
        app.set_today("2026-09-24".into());
        let snap = Snapshot {
            dashboard: std::sync::Arc::new(crate::dashboard::fixtures_with_reserves()),
            ..Snapshot::default()
        };
        let _ = update(&mut app, Msg::Snapshot(Box::new(snap)));
        assert_eq!(app.reserves.reserve_count, 6);
        assert_eq!(app.reserves.current_month, "2026-09");
    }

    #[test]
    fn mes_anterior_recalcula_a_tela_reservas() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _rx, _tx) = app_with_reserves(dir.path());
        let _ = update(&mut app, Msg::SelectScreen(Screen::Reserves));
        assert_eq!(app.reserves.current_month, "2026-09");
        assert_eq!(app.reserves.totals.total_minor, 603_000);
        let _ = update(&mut app, Msg::PrevMonth);
        assert_eq!(app.reserves.current_month, "2026-08");
        let ago = build_reserves(&app.scope, "2026-09-24", "2026-08", false);
        assert_eq!(app.reserves, ago);
        // Fim de agosto: 603.000 menos o que entrou em setembro (238.000 - 5.000, so vivas).
        assert_eq!(app.reserves.totals.total_minor, 370_000);
        assert!(!app.reserves.partial);
        assert!(
            app.reserves
                .movements
                .iter()
                .all(|m| m.occurred_on.starts_with("2026-08"))
        );
    }

    #[test]
    fn app_nasce_com_reservas_padrao() {
        let dir = tempfile::tempdir().unwrap();
        let (cmd_tx, _rx) = mpsc::unbounded_channel();
        let (_tx, snap_rx) = watch::channel(Snapshot::default());
        let app = App::new(
            HubHandle {
                commands: cmd_tx,
                snapshot: snap_rx,
            },
            UtcOffset::UTC,
            UiPrefs::default(),
            dir.path().to_path_buf(),
            Rc::new(Headless),
        );
        // `new` ja chama `set_today` (que recalcula): o modelo nao e o `default()`, e o de um
        // hub sem reservas, com a janela de hoje.
        assert!(app.reserves.is_empty);
        assert_eq!(app.reserves.reserve_count, 0);
        assert_eq!(app.reserves.months.len(), 12);
        assert_eq!(app.reserves.emergency, None);
    }

    #[test]
    fn com_bandeja_fechar_a_janela_fecha_o_conectar_um_celular() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _fake, mut rx) = with_tray(dir.path());
        app.screen = Screen::Connection;
        app.connect = Some(ConnectFlow::new(true));
        let _ = update(&mut app, Msg::CloseRequested);
        assert_eq!(app.connect, None);
        assert_eq!(drain(&mut rx), vec![Command::CancelPairingToken]);
        assert!(!app.closing);
    }

    #[test]
    fn com_bandeja_fechar_a_janela_na_tela_conexao_cancela_o_codigo_visto() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _fake, mut rx) = with_tray(dir.path());
        app.screen = Screen::Connection;
        app.cert_menu_open = true;
        let _ = step(&mut app, Msg::Snapshot(Box::new(pairing_snapshot(vec![]))));
        assert!(app.pairing_seen && app.pairing_last.is_some() && app.qr_cache.is_some());
        let _ = step(&mut app, Msg::CloseRequested);
        assert!(!app.pairing_seen && app.pairing_last.is_none() && app.qr_cache.is_none());
        assert!(!app.cert_menu_open, "o menu nao reaparece com a janela");
        assert_eq!(drain(&mut rx), vec![Command::CancelPairingToken]);
        assert!(!app.closing);
        // O nucleo ainda nao processou o Cancel: o snapshot segue com o codigo e o `step`
        // nao pode rearmar o visto nem recalcular o QR com a janela escondida.
        let _ = step(&mut app, Msg::Snapshot(Box::new(pairing_snapshot(vec![]))));
        let _ = step(&mut app, Msg::Tick);
        assert!(!app.pairing_seen && app.pairing_last.is_none() && app.qr_cache.is_none());
        assert!(drain(&mut rx).is_empty(), "Cancel uma vez so");
    }

    #[test]
    fn sem_bandeja_fechar_continua_desligando() {
        // `fechar_manda_shutdown_uma_vez` e `fechar_com_remocao_pendente_revoga_antes_do_shutdown`
        // ja cobrem; este fixa que `Headless` e o que os mantem validos.
        let dir = tempfile::tempdir().unwrap();
        let (mut app, mut rx, _tx) = app_with(Snapshot::default(), dir.path().to_path_buf());
        assert!(!app.desktop.has_tray());
        let _ = update(&mut app, Msg::CloseRequested);
        assert!(app.closing);
        assert!(matches!(rx.try_recv(), Ok(Command::Shutdown)));
    }

    #[test]
    fn desligar_pela_bandeja_manda_shutdown_uma_vez() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _fake, mut rx) = with_tray(dir.path());
        let _ = update(&mut app, Msg::Desktop(DesktopEvent::Quit));
        let _ = update(&mut app, Msg::Desktop(DesktopEvent::Quit));
        assert!(app.closing);
        assert!(matches!(rx.try_recv(), Ok(Command::Shutdown)));
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn stopped_so_sai_quando_esta_desligando() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _fake, _rx) = with_tray(dir.path());
        let stopped = Snapshot {
            status: Status::Stopped,
            ..Snapshot::default()
        };
        // Sem `closing`, um `Stopped` (nucleo caiu) nao encerra a bandeja: a pessoa ve o estado.
        let _ = update(&mut app, Msg::Snapshot(Box::new(stopped)));
        assert!(!app.closing);
    }

    fn ready_snapshot() -> Snapshot {
        Snapshot {
            update: UpdateStatus::Ready("1.6.0".into()),
            update_setup: Some(PathBuf::from("C:/u/HubFinance_1.6.0_x64-setup.exe")),
            ..Snapshot::default()
        }
    }

    #[test]
    fn atualizar_prepara_o_auxiliar_antes_de_desligar_o_nucleo() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _fake, mut rx) = with_tray(dir.path());
        let _ = update(&mut app, Msg::Snapshot(Box::new(ready_snapshot())));
        app.window = None;
        let effects = update(&mut app, Msg::ApplyUpdate);
        assert!(matches!(
            effects.as_slice(),
            [Effect::PrepareInstall {
                window_open: false,
                ..
            }]
        ));
        // Ainda nao desligou: se o auxiliar nao nascer, o hub tem de continuar de pe.
        assert!(!app.closing);
        assert!(rx.try_recv().is_err());
        let _ = update(&mut app, Msg::InstallPrepared);
        assert!(app.closing);
        assert!(matches!(rx.try_recv(), Ok(Command::Shutdown)));
        let stopped = Snapshot {
            status: Status::Stopped,
            ..ready_snapshot()
        };
        let effects = update(&mut app, Msg::Snapshot(Box::new(stopped)));
        assert!(matches!(effects.as_slice(), [Effect::Exit]));
    }

    #[test]
    fn auxiliar_que_nao_nasceu_cancela_o_desligamento_e_trava_o_automatico() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _fake, mut rx) = with_tray(dir.path());
        let _ = update(&mut app, Msg::Snapshot(Box::new(ready_snapshot())));
        app.window = None;
        let _ = update(&mut app, Msg::Tick);
        assert!(app.install_preparing);
        let effects = update(&mut app, Msg::InstallFailed("disco cheio".into()));
        assert!(effects.is_empty());
        assert!(!app.closing && !app.install_preparing);
        assert!(
            app.notice
                .as_ref()
                .is_some_and(|(text, _)| text == "Não deu para atualizar: disco cheio")
        );
        // O nucleo recebe o motivo cru (sem prefixo) para publicar `Failed` e logar.
        assert!(matches!(
            rx.try_recv(),
            Ok(Command::Update(UpdateCommand::InstallFailed(r))) if r == "disco cheio"
        ));
        assert!(rx.try_recv().is_err(), "o nucleo nao pode receber Shutdown");
        // Ocioso, nao tenta de novo a cada tique...
        assert!(update(&mut app, Msg::Tick).is_empty());
        assert!(!app.install_preparing);
        // ...mas o botao e uma ordem da pessoa e tenta.
        let effects = update(&mut app, Msg::ApplyUpdate);
        assert!(matches!(
            effects.as_slice(),
            [Effect::PrepareInstall { .. }]
        ));
    }

    #[test]
    fn versao_que_ja_falhou_no_auxiliar_so_instala_pelo_botao() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _fake, _rx) = with_tray(dir.path());
        let failed = Snapshot {
            update: UpdateStatus::Failed("o instalador terminou com erro (código 1)".into()),
            ..ready_snapshot()
        };
        let _ = update(&mut app, Msg::Snapshot(Box::new(failed)));
        app.window = None;
        assert!(update(&mut app, Msg::Tick).is_empty());
        assert!(!app.install_preparing);
        let effects = update(&mut app, Msg::ApplyUpdate);
        assert!(matches!(
            effects.as_slice(),
            [Effect::PrepareInstall { .. }]
        ));
    }

    #[test]
    fn atualizar_sem_versao_pronta_nao_faz_nada() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _fake, mut rx) = with_tray(dir.path());
        assert!(update(&mut app, Msg::ApplyUpdate).is_empty());
        assert!(!app.closing);
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn desligar_comum_nao_instala_nada() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _fake, _rx) = with_tray(dir.path());
        let _ = update(&mut app, Msg::Snapshot(Box::new(ready_snapshot())));
        let _ = update(&mut app, Msg::Desktop(DesktopEvent::Quit));
        let stopped = Snapshot {
            status: Status::Stopped,
            ..ready_snapshot()
        };
        let effects = update(&mut app, Msg::Snapshot(Box::new(stopped)));
        assert!(matches!(effects.as_slice(), [Effect::Exit]));
    }

    #[test]
    fn tique_ocioso_com_versao_pronta_comeca_a_instalar() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _fake, mut rx) = with_tray(dir.path());
        let _ = update(&mut app, Msg::Snapshot(Box::new(ready_snapshot())));
        app.window = None;
        let effects = update(&mut app, Msg::Tick);
        assert!(matches!(
            effects.as_slice(),
            [Effect::PrepareInstall { .. }]
        ));
        assert!(app.install_preparing);
        assert!(rx.try_recv().is_err());
        let _ = update(&mut app, Msg::InstallPrepared);
        assert!(app.closing);
        assert!(matches!(rx.try_recv(), Ok(Command::Shutdown)));
    }

    #[test]
    fn sync_recente_segura_a_instalacao_ociosa_ate_o_silencio() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _fake, _rx) = with_tray(dir.path());
        let snap = Snapshot {
            last_sync_at: Some(std::time::SystemTime::now()),
            ..ready_snapshot()
        };
        let _ = update(&mut app, Msg::Snapshot(Box::new(snap)));
        app.window = None;
        assert!(app.last_sync.is_some(), "a linha Sync deve ser notada");
        assert!(update(&mut app, Msg::Tick).is_empty());
        assert!(!app.closing && !app.install_preparing);
        // Passados os 10 min de silencio, instala. Instante no futuro: `checked_sub` do
        // relogio daria `None` num runner recem-ligado.
        assert!(!app.idle_to_install(Instant::now()));
        assert!(app.idle_to_install(Instant::now() + Duration::from_secs(11 * 60)));
    }

    #[test]
    fn sem_sync_visto_o_ultimo_sync_fica_vazio() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _fake, _rx) = with_tray(dir.path());
        let _ = update(&mut app, Msg::Snapshot(Box::new(ready_snapshot())));
        assert_eq!(app.last_sync, None);
    }

    #[test]
    fn remocao_pendente_segura_a_instalacao_ociosa() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _rx, _tx) = app_with_two_people(dir.path());
        let _ = update(&mut app, Msg::AskRemove("D1".into()));
        let _ = update(&mut app, Msg::ConfirmRemove);
        assert!(app.pending_removal.is_some());
        app.snapshot.update = UpdateStatus::Ready("1.6.0".into());
        app.snapshot.update_setup = ready_snapshot().update_setup;
        app.window = None;
        assert!(update(&mut app, Msg::Tick).is_empty());
        assert!(!app.closing && !app.install_preparing);
    }

    #[test]
    fn assistente_respondendo_segura_a_instalacao_ociosa() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _fake, _rx) = with_tray(dir.path());
        let mut snap = ready_snapshot();
        snap.assistant.busy = true;
        let _ = update(&mut app, Msg::Snapshot(Box::new(snap)));
        app.window = None;
        assert!(update(&mut app, Msg::Tick).is_empty());
        assert!(!app.closing && !app.install_preparing);
    }

    #[test]
    fn tique_com_janela_aberta_nao_instala() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _fake, _rx) = with_tray(dir.path());
        let _ = update(&mut app, Msg::Snapshot(Box::new(ready_snapshot())));
        app.window = Some(WindowId(1));
        let _ = update(&mut app, Msg::Tick);
        assert!(!app.closing);
    }

    #[test]
    fn tooltip_segue_o_snapshot_e_nao_repete() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, fake, _rx) = with_tray(dir.path());
        assert_eq!(fake.tooltip.borrow().as_str(), "HubFinance — iniciando");
        let snap = Snapshot {
            status: Status::Running,
            devices: vec![
                view("D1", "Pixel 7", false, false, DeviceData::default()),
                view("D2", "Antigo", true, true, DeviceData::default()),
            ],
            ..Snapshot::default()
        };
        let _ = update(&mut app, Msg::Snapshot(Box::new(snap.clone())));
        assert_eq!(
            fake.tooltip.borrow().as_str(),
            "HubFinance — ligado · 1 aparelho"
        );
        *fake.tooltip.borrow_mut() = String::new();
        let _ = update(&mut app, Msg::Snapshot(Box::new(snap)));
        assert_eq!(
            fake.tooltip.borrow().as_str(),
            "",
            "texto igual nao e reenviado"
        );
    }

    #[test]
    fn icone_da_bandeja_segue_o_estado_e_so_troca_quando_muda() {
        use crate::desktop::tray::TrayIcon;
        let dir = tempfile::tempdir().unwrap();
        let (mut app, fake, _rx) = with_tray(dir.path());
        assert!(
            fake.icons.borrow().is_empty(),
            "o boot ja nasce com o normal"
        );
        let snap = |status| Snapshot {
            status,
            ..Snapshot::default()
        };
        for status in [
            Status::Running,
            Status::NoNetwork,
            Status::NoNetwork,
            Status::Failed("porta".into()),
            Status::Failed("outra".into()),
            Status::Running,
        ] {
            let _ = update(&mut app, Msg::Snapshot(Box::new(snap(status))));
        }
        assert_eq!(
            *fake.icons.borrow(),
            [TrayIcon::Attention, TrayIcon::Error, TrayIcon::Normal]
        );
    }

    #[test]
    fn trocar_o_tema_da_barra_reaplica_o_icone() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, fake, _rx) = with_tray(dir.path());
        let before = fake.icons.borrow().len();
        let _ = update(&mut app, Msg::Tick);
        assert_eq!(fake.icons.borrow().len(), before, "sem mudanca nao manda");
        fake.taskbar_dark.set(Some(false));
        let _ = update(&mut app, Msg::Tick);
        assert_eq!(fake.icons.borrow().len(), before + 1);
        assert_eq!(
            fake.icon_bars.borrow().last().map(|(_, bar)| *bar),
            Some(Some(false)),
            "a variante clara foi pedida, nao so uma nova chamada"
        );
        let _ = update(&mut app, Msg::Tick);
        assert_eq!(fake.icons.borrow().len(), before + 1);
    }

    #[test]
    fn bandeja_que_recusa_tenta_de_novo_no_tique() {
        use crate::desktop::tray::TrayIcon;
        let dir = tempfile::tempdir().unwrap();
        let (mut app, fake, _rx) = with_tray(dir.path());
        fake.fail_tray.set(true);
        let snap = Snapshot {
            status: Status::NoNetwork,
            ..Snapshot::default()
        };
        let _ = update(&mut app, Msg::Snapshot(Box::new(snap)));
        assert_eq!(*fake.icons.borrow(), [TrayIcon::Attention]);
        assert_eq!(
            app.tray_icon,
            TrayIcon::Normal,
            "recusado nao entra no cache"
        );
        // Recusou de novo no tique: tenta, sem guardar.
        let _ = update(&mut app, Msg::Tick);
        assert_eq!(fake.icons.borrow().len(), 2);
        fake.fail_tray.set(false);
        let _ = update(&mut app, Msg::Tick);
        assert_eq!(app.tray_icon, TrayIcon::Attention);
        assert_eq!(
            fake.tooltip.borrow().as_str(),
            "HubFinance — ligado, sem rede"
        );
        assert_eq!(app.tooltip, "HubFinance — ligado, sem rede");
        // Aceito, o tique seguinte nao manda nada.
        let _ = update(&mut app, Msg::Tick);
        assert_eq!(fake.icons.borrow().len(), 3);
    }

    #[test]
    fn sem_janela_as_animacoes_terminam_na_hora() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _fake, _rx) = with_tray(dir.path());
        app.window = None;
        app.notice = Some(("Copiado".into(), Instant::now() + Duration::from_secs(5)));
        let _ = update(&mut app, Msg::Noop);
        assert!(!app.motion.animating());
        app.notice = None;
        let _ = update(&mut app, Msg::Noop);
        assert!(app.motion.toast().is_none(), "nada descendo para reabrir");
    }

    #[test]
    fn conectar_pela_bandeja_desligando_nao_faz_nada() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _fake, _rx) = with_tray(dir.path());
        app.window = None;
        app.closing = true;
        let _ = update(&mut app, Msg::Desktop(DesktopEvent::ConnectPhone));
        assert!(app.window.is_none());
        assert!(app.connect.is_none());
    }

    #[test]
    fn copiar_endereco_pela_bandeja_usa_o_sistema_e_sem_rede_nao_copia() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, fake, _rx) = with_tray(dir.path());
        app.window = None;
        let _ = update(&mut app, Msg::Desktop(DesktopEvent::CopyAddress));
        assert!(fake.copied.borrow().is_empty(), "sem endereco, nada");
        let snap = Snapshot {
            status: Status::Running,
            addresses: vec![std::net::Ipv4Addr::new(192, 168, 0, 12)],
            https_port: 7777,
            ..Snapshot::default()
        };
        let _ = update(&mut app, Msg::Snapshot(Box::new(snap)));
        let _ = update(&mut app, Msg::Desktop(DesktopEvent::CopyAddress));
        assert_eq!(*fake.copied.borrow(), ["https://192.168.0.12:7777"]);
        assert!(app.window.is_none(), "copiar nao abre a janela");
    }

    #[test]
    fn falha_ao_gravar_mantem_o_estado_e_avisa() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, fake, _rx) = with_tray(dir.path());
        fake.fail_autostart.set(true);
        let _ = update(&mut app, Msg::SetAutostart(true));
        assert_eq!(app.autostart, Some(false));
        assert_eq!(app.autostart_pref, None);
        assert!(app.autostart_failed);
        assert_eq!(UiPrefs::load(dir.path()).autostart, None);
    }

    #[test]
    fn fechar_manda_shutdown_uma_vez() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, mut rx, _tx) = app_with(Snapshot::default(), dir.path().to_path_buf());
        let _ = update(&mut app, Msg::CloseRequested);
        let _ = update(&mut app, Msg::CloseRequested);
        assert!(matches!(rx.try_recv(), Ok(Command::Shutdown)));
        assert!(rx.try_recv().is_err());
    }

    // ---- seletor Pessoal | Comercial ----

    /// Fixtures (pessoais) mais a conta comercial com um lancamento de receita de R$ 900.
    pub(crate) fn business_snapshot(with_book: bool, book_deleted: bool) -> Snapshot {
        use crate::dashboard::dataset::{ASSETS, BOOKS, DEBTS, RawRow, TRANSACTIONS};
        let mut ds = crate::dashboard::fixtures();
        let row =
            |table: &str, id: &str, deleted: Option<&str>, seq: i64, data: serde_json::Value| {
                RawRow {
                    table: table.into(),
                    id: id.into(),
                    deleted_at: deleted.map(Into::into),
                    seq,
                    data: data.to_string(),
                }
            };
        let mut rows = vec![row(
            TRANSACTIONS,
            "TB1",
            None,
            1000,
            serde_json::json!({
                "kind": "income", "description": "Venda", "amountMinor": 90000,
                "occurredOn": "2026-09-10", "book": "business"
            }),
        )];
        // Capital 3.000 (2.000 equipamento + 1.000 estoque) e divida 500 do negocio; o bem sem
        // `book` e pessoal e nao pode aparecer no painel.
        rows.extend([
            row(
                ASSETS,
                "AB1",
                None,
                1002,
                serde_json::json!({
                    "kind": "equipment", "name": "Forno", "valueMinor": 200000,
                    "acquiredOn": "2026-08-01", "book": "business"
                }),
            ),
            row(
                ASSETS,
                "AB2",
                None,
                1003,
                serde_json::json!({
                    "kind": "inventory", "name": "Farinha", "valueMinor": 100000,
                    "acquiredOn": "2026-09-01", "book": "business"
                }),
            ),
            row(
                ASSETS,
                "AP1",
                None,
                1004,
                serde_json::json!({
                    "kind": "investment", "name": "CDB", "valueMinor": 777700,
                    "acquiredOn": "2026-09-01"
                }),
            ),
            row(
                DEBTS,
                "DB1",
                None,
                1005,
                serde_json::json!({
                    "name": "Banco", "principalMinor": 900000, "balanceMinor": 50000,
                    "book": "business"
                }),
            ),
        ]);
        if with_book {
            rows.push(row(
                BOOKS,
                "B1",
                book_deleted.then_some("x"),
                1001,
                serde_json::json!({
                    "kind": "business", "name": "Padaria", "color": "amber", "icon": "storefront"
                }),
            ));
        }
        ds.apply(rows);
        Snapshot {
            dashboard: std::sync::Arc::new(ds),
            ..Snapshot::default()
        }
    }

    pub(crate) fn app_with_business(
        dir: &std::path::Path,
        with_book: bool,
        book_deleted: bool,
    ) -> (App, watch::Sender<Snapshot>) {
        let (mut app, _rx, tx) = app_with(
            business_snapshot(with_book, book_deleted),
            dir.to_path_buf(),
        );
        app.set_today("2026-09-24".into());
        // O `_rx` cai aqui: nenhum teste deste grupo envia comando.
        (app, tx)
    }

    #[test]
    fn desk_e_recalculado_com_o_mes_o_olho_e_a_conta_comercial() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _tx) = app_with_business(dir.path(), true, false);
        assert_eq!(app.desk.month, app.month());
        // A conta comercial existe: o card do Negocio aparece, na conta pessoal e na outra
        // (o Dashboard do design e sempre o da pessoal com o PJ ao lado).
        assert!(app.desk.business.is_some());
        let personal_balance = app.desk.how_am_i.balance.clone();
        let _ = update(&mut app, Msg::SelectBook(Book::Business));
        assert_eq!(app.desk.how_am_i.balance, personal_balance);
        let _ = update(&mut app, Msg::SelectBook(Book::Personal));
        let _ = update(&mut app, Msg::PrevMonth);
        assert_eq!(app.desk.month, app.month());
        let _ = update(&mut app, Msg::ToggleHideValues);
        assert!(app.desk.hidden);
        // Sem conta comercial, sem card.
        let (app, _tx) = app_with_business(dir.path(), false, false);
        assert!(app.desk.business.is_none());
    }

    #[test]
    fn bloco_negocio_so_aparece_na_conta_comercial() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _tx) = app_with_business(dir.path(), true, false);
        assert_eq!(app.dashboard.business, None);
        let _ = update(&mut app, Msg::SelectBook(Book::Business));
        let block = app
            .dashboard
            .business
            .clone()
            .expect("bloco na conta comercial");
        // Mesmos numeros do resumo da conta, e bens/dividas fora de receita e despesa.
        assert_eq!(block.income.value, app.dashboard.how_am_i.income.value);
        assert_eq!(block.expense.value, app.dashboard.how_am_i.expense.value);
        assert_eq!(
            app.dashboard.sections().first(),
            Some(&crate::dashboard::grafite::Section::Business)
        );
        let panel = crate::dashboard::business::business_panel(&app.scope, app.month());
        assert_eq!((panel.income_minor, panel.result_minor), (90_000, 90_000));
        assert_eq!(panel.equipment_minor, 200_000);
        assert_eq!(panel.inventory_minor, 100_000);
        assert_eq!(panel.investment_minor, 0);
        assert_eq!(panel.capital_minor, 300_000);
        assert_eq!(panel.debt_minor, 50_000);
        let _ = update(&mut app, Msg::SelectBook(Book::Personal));
        assert_eq!(app.dashboard.business, None);
    }

    #[test]
    fn tela_analise_calcula_achados_da_conta_aberta() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _rx, _tx) = app_with_fixtures(dir.path());
        let _ = update(&mut app, Msg::SelectScreen(Screen::Analysis));
        assert_eq!(app.screen, Screen::Analysis);
        assert_eq!(
            app.analysis,
            crate::advisor::analyze(&app.scope, &app.today)
        );
        assert!(
            !app.analysis.findings.is_empty(),
            "o dataset de exemplo gera achados"
        );
    }

    #[test]
    fn previa_aberta_acompanha_a_troca_de_conta_e_os_dados() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _tx) = app_with_business(dir.path(), true, false);
        let _ = update(&mut app, Msg::SelectScreen(Screen::Analysis));
        let _ = update(&mut app, Msg::ShowEnvelope);
        assert!(
            app.envelope_preview
                .as_deref()
                .unwrap()
                .contains("Conta: pessoal")
        );
        let _ = update(&mut app, Msg::SelectBook(Book::Business));
        let preview = app.envelope_preview.as_deref().unwrap();
        assert!(preview.contains("Conta: comercial"));
        assert_eq!(preview, app.current_envelope());
    }

    #[test]
    fn trocar_de_conta_limpa_os_filtros() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _tx) = app_with_business(dir.path(), true, false);
        let _ = update(&mut app, Msg::PickCategory(Some("C1".into())));
        assert_eq!(app.filters.category.as_deref(), Some("C1"));
        let _ = update(&mut app, Msg::SelectBook(Book::Business));
        assert_eq!(app.filters, Filters::default());
    }

    #[test]
    fn comercial_sem_conta_e_recusado() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _tx) = app_with_business(dir.path(), false, false);
        let _ = update(&mut app, Msg::SelectBook(Book::Business));
        assert_eq!(app.book, Book::Personal);
        assert_eq!(app.transactions.list.count, 7);
    }

    #[test]
    fn conta_comercial_apagada_com_ela_aberta_volta_para_a_pessoal() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _tx) = app_with_business(dir.path(), true, false);
        let _ = update(&mut app, Msg::SelectBook(Book::Business));
        assert_eq!(app.book, Book::Business);
        let _ = update(
            &mut app,
            Msg::Snapshot(Box::new(business_snapshot(true, true))),
        );
        assert_eq!(app.book, Book::Personal);
        assert_eq!(app.transactions.list.count, 7);
    }

    // ---- assistente: chat e configuracao ----

    use crate::assistant::settings::Settings;
    use crate::assistant::view::{ConversationSummary, MessageRole, MessageView, OpenConversation};

    pub(crate) fn local_settings(model: Option<&str>) -> Settings {
        let mut s = Settings {
            provider: ProviderChoice::Local,
            ..Settings::default()
        };
        s.local.model = model.map(Into::into);
        s
    }

    /// App de exemplo na tela Analise com o assistente local configurado.
    pub(crate) fn assistant_app(
        dir: &std::path::Path,
        settings: Settings,
    ) -> (App, mpsc::UnboundedReceiver<Command>) {
        let (mut app, mut rx, _tx) = app_with_fixtures(dir);
        let _ = update(&mut app, Msg::SelectScreen(Screen::Analysis));
        app.snapshot.assistant.settings = settings;
        assert!(drain(&mut rx).is_empty());
        (app, rx)
    }

    pub(crate) fn msg(role: MessageRole, content: &str) -> MessageView {
        MessageView {
            id: format!("m-{content}"),
            role,
            content: content.into(),
            sent_to_cloud: false,
            deny_data_collection: None,
            provider: None,
            model: None,
            tokens_in: None,
            tokens_out: None,
            interrupted: false,
        }
    }

    pub(crate) fn open_conv(book: Book, messages: Vec<MessageView>) -> OpenConversation {
        OpenConversation {
            id: "C1".into(),
            book,
            envelope: String::new(),
            messages,
            needs_cloud_consent: false,
        }
    }

    #[test]
    fn conversar_local_manda_o_envelope_da_previa_e_ja_pede_a_abertura() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, mut rx) = assistant_app(dir.path(), local_settings(Some("llama3.1:8b")));
        let env = app.current_envelope();
        let _ = update(&mut app, Msg::StartConversation);
        let sent = drain(&mut rx);
        assert_eq!(
            sent,
            vec![
                Command::Assistant(AssistantCommand::NewConversation {
                    book: app.book,
                    title: format!("Análise de {}", month_label(&app.analysis.month)),
                    envelope: env,
                }),
                Command::Assistant(AssistantCommand::Resend),
            ]
        );
        assert!(app.assistant_setup.is_none());
    }

    #[test]
    fn conversar_com_valores_ocultos_continua_mandando_o_envelope_inteiro() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, mut rx) = assistant_app(dir.path(), local_settings(Some("m")));
        let _ = update(&mut app, Msg::ToggleHideValues);
        assert!(app.hide_values);
        let _ = update(&mut app, Msg::StartConversation);
        let Some(Command::Assistant(AssistantCommand::NewConversation { envelope, .. })) =
            drain(&mut rx).into_iter().next()
        else {
            panic!("esperava NewConversation");
        };
        assert_eq!(envelope, app.current_envelope());
        assert!(envelope.contains("R$ "), "o envelope nunca vai mascarado");
    }

    #[test]
    fn conversar_sem_destino_ou_sem_modelo_abre_a_configuracao_e_nao_manda_nada() {
        let dir = tempfile::tempdir().unwrap();
        for settings in [Settings::default(), local_settings(None)] {
            let (mut app, mut rx) = assistant_app(dir.path(), settings);
            assert!(app.assistant_setup.is_none());
            let _ = update(&mut app, Msg::StartConversation);
            assert!(app.assistant_setup.is_some());
            assert!(drain(&mut rx).is_empty());
        }
    }

    #[test]
    fn enviar_vazio_ou_ocupado_nao_manda_nada_e_enviar_manda_aparado() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, mut rx) = assistant_app(dir.path(), local_settings(Some("m")));
        for blank in ["", "   ", "\n\t "] {
            app.chat_input = blank.into();
            let _ = update(&mut app, Msg::ChatSubmit);
        }
        assert!(drain(&mut rx).is_empty());

        app.snapshot.assistant.busy = true;
        app.chat_input = "e agora?".into();
        let _ = update(&mut app, Msg::ChatSubmit);
        assert!(drain(&mut rx).is_empty());
        assert_eq!(
            app.chat_input, "e agora?",
            "o texto fica para quando liberar"
        );

        app.snapshot.assistant.busy = false;
        app.chat_input = "  e agora?  ".into();
        // Sem conversa visivel nao ha para onde mandar.
        let _ = update(&mut app, Msg::ChatSubmit);
        assert!(drain(&mut rx).is_empty());
        app.snapshot.assistant.open = Some(open_conv(Book::Personal, vec![]));
        let _ = update(&mut app, Msg::ChatSubmit);
        assert_eq!(
            drain(&mut rx),
            vec![Command::Assistant(AssistantCommand::Send(
                "e agora?".into()
            ))]
        );
        assert!(app.chat_input.is_empty());
    }

    #[test]
    fn parar_tentar_de_novo_abrir_fechar_e_apagar_mandam_o_comando_certo() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, mut rx) = assistant_app(dir.path(), local_settings(Some("m")));
        // "Tentar de novo" sem conversa visivel nao reenvia nada.
        let _ = update(&mut app, Msg::ChatRetry);
        assert!(drain(&mut rx).is_empty());
        app.snapshot.assistant.open = Some(open_conv(Book::Personal, vec![]));
        let _ = update(&mut app, Msg::ChatStop);
        let _ = update(&mut app, Msg::ChatRetry);
        let _ = update(&mut app, Msg::OpenConversation("C9".into()));
        let _ = update(&mut app, Msg::CloseConversation);
        let _ = update(&mut app, Msg::DeleteConversation("C9".into()));
        assert_eq!(
            drain(&mut rx),
            [
                AssistantCommand::Cancel,
                AssistantCommand::Resend,
                AssistantCommand::Open("C9".into()),
                AssistantCommand::Close,
                AssistantCommand::Delete("C9".into()),
            ]
            .map(Command::Assistant)
        );
        // "Tentar de novo" com resposta chegando nao reenvia.
        app.snapshot.assistant.busy = true;
        let _ = update(&mut app, Msg::ChatRetry);
        assert!(drain(&mut rx).is_empty());
    }

    #[test]
    fn apagar_todas_pede_segundo_clique_dentro_do_prazo() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, mut rx) = assistant_app(dir.path(), local_settings(Some("m")));
        let _ = update(&mut app, Msg::DeleteAllConversations);
        assert!(app.confirm_delete_all.is_some());
        assert!(drain(&mut rx).is_empty());
        let _ = update(&mut app, Msg::DeleteAllConversations);
        assert_eq!(
            drain(&mut rx),
            vec![Command::Assistant(AssistantCommand::DeleteAll)]
        );
        assert!(app.confirm_delete_all.is_none());

        // Prazo vencido: o clique so arma de novo, e o tique desarma.
        app.confirm_delete_all = Some(Instant::now() - Duration::from_millis(1));
        let _ = update(&mut app, Msg::DeleteAllConversations);
        assert!(drain(&mut rx).is_empty());
        assert!(app.confirm_delete_all.is_some());
        app.confirm_delete_all = Some(Instant::now() - Duration::from_millis(1));
        let _ = update(&mut app, Msg::Tick);
        assert!(app.confirm_delete_all.is_none());
    }

    pub(crate) fn setup(app: &App) -> &crate::ui_model::assistant_setup::AssistantSetup {
        app.assistant_setup.as_ref().expect("dialogo aberto")
    }

    /// O snapshot depois de o nucleo terminar a gravacao: `configure_result` com o numero
    /// seguinte, e com sucesso a configuracao e a gravada.
    pub(crate) fn configured(app: &App, saved: Option<&Settings>, error: Option<&str>) -> Msg {
        let mut s = app.snapshot.clone();
        let n = s.assistant.configure_result.as_ref().map_or(0, |(n, _)| *n) + 1;
        s.assistant.configure_result = Some((n, error.map_or(Ok(()), |e| Err(e.to_string()))));
        if let Some(saved) = saved {
            s.assistant.settings = saved.clone();
        }
        s.assistant.last_error = error.map(Into::into);
        Msg::Snapshot(Box::new(s))
    }

    #[test]
    fn trocar_chave_previa_e_desligar_pelo_passo_dois() {
        let dir = tempfile::tempdir().unwrap();
        let mut saved = Settings {
            provider: ProviderChoice::Cloud,
            ..Settings::default()
        };
        saved.cloud.enabled = true;
        let (mut app, mut rx) = assistant_app(dir.path(), saved.clone());
        app.snapshot.assistant.has_key = true;
        let _ = update(&mut app, Msg::ConfigureAssistant);
        assert!(!setup(&app).replacing_key);
        let _ = update(&mut app, Msg::SetupReplaceKey);
        assert!(setup(&app).replacing_key);
        let _ = update(&mut app, Msg::SetupPreviewEvery(true));
        assert!(setup(&app).draft.preview_every);
        let _ = update(&mut app, Msg::SetupNext);
        let _ = update(&mut app, Msg::SetupFinish);
        let sent = drain(&mut rx);
        let [Command::Assistant(AssistantCommand::Configure { settings, key })] = &sent[..] else {
            panic!("{sent:?}");
        };
        assert!(settings.cloud.preview_every_message);
        assert!(key.is_none(), "sem chave digitada nada vai junto");
        // Desligar pelo passo 2 grava na hora, com a nuvem desligada.
        let (mut app, mut rx) = assistant_app(dir.path(), saved);
        let _ = update(&mut app, Msg::ConfigureAssistant);
        let _ = update(&mut app, Msg::SetupNext);
        let _ = update(&mut app, Msg::SetupDisable);
        let sent = drain(&mut rx);
        let [Command::Assistant(AssistantCommand::Configure { settings, .. })] = &sent[..] else {
            panic!("{sent:?}");
        };
        assert_eq!(settings.provider, ProviderChoice::None);
        assert!(!settings.cloud.enabled);
    }

    #[test]
    fn copiar_previa_leva_o_texto_inteiro_mesmo_com_valores_ocultos() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _rx) = assistant_app(dir.path(), Settings::default());
        app.hide_values = true;
        app.envelope_preview = Some("Receita R$ 1.000,00".into());
        let effects = update(&mut app, Msg::Copy(CopyTarget::Envelope));
        assert!(matches!(
            &effects[0],
            Effect::CopyToClipboard(t) if t == "Receita R$ 1.000,00"
        ));
    }

    #[test]
    fn gerar_de_novo_nao_passa_pela_previa_mesmo_com_interruptor() {
        let dir = tempfile::tempdir().unwrap();
        let mut st = Settings {
            provider: ProviderChoice::Cloud,
            ..Settings::default()
        };
        st.cloud.enabled = true;
        st.cloud.preview_every_message = true;
        let (mut app, mut rx) = assistant_app(dir.path(), st);
        let mut snap = app.snapshot.clone();
        snap.assistant.open = Some(OpenConversation {
            id: "C1".into(),
            book: app.book,
            envelope: "e".into(),
            messages: vec![msg(MessageRole::User, "oi")],
            needs_cloud_consent: false,
        });
        let _ = update(&mut app, Msg::Snapshot(Box::new(snap)));
        let _ = update(&mut app, Msg::ChatRetry);
        assert!(app.preview_next.is_none());
        assert_eq!(
            drain(&mut rx),
            vec![Command::Assistant(AssistantCommand::Resend)]
        );
    }

    #[test]
    fn segunda_mensagem_na_nuvem_com_interruptor_abre_a_previa_quando_voltar() {
        let dir = tempfile::tempdir().unwrap();
        let mut st = Settings {
            provider: ProviderChoice::Cloud,
            ..Settings::default()
        };
        st.cloud.enabled = true;
        st.cloud.preview_every_message = true;
        let (mut app, mut rx) = assistant_app(dir.path(), st);
        let mut snap = app.snapshot.clone();
        snap.assistant.open = Some(OpenConversation {
            id: "C1".into(),
            book: app.book,
            envelope: "e".into(),
            messages: vec![
                msg(MessageRole::User, "oi"),
                msg(MessageRole::Assistant, "ola"),
            ],
            needs_cloud_consent: false,
        });
        let _ = update(&mut app, Msg::Snapshot(Box::new(snap.clone())));
        let _ = update(&mut app, Msg::ChatInput("e agora?".into()));
        let _ = update(&mut app, Msg::ChatSubmit);
        assert_eq!(app.preview_next.as_deref(), Some("C1"));
        assert!(app.consent_preview.is_none());
        drain(&mut rx);
        // O nucleo devolve a conversa esperando a previa: ela abre sozinha.
        if let Some(o) = snap.assistant.open.as_mut() {
            o.needs_cloud_consent = true;
        }
        let _ = update(&mut app, Msg::Snapshot(Box::new(snap)));
        assert_eq!(app.consent_preview.as_deref(), Some("C1"));
        assert!(app.preview_next.is_none());
    }

    #[test]
    fn desligado_sem_nada_a_gravar_so_fecha() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, mut rx) = assistant_app(dir.path(), Settings::default());
        let _ = update(&mut app, Msg::ConfigureAssistant);
        let _ = update(&mut app, Msg::SetupFinish);
        assert!(drain(&mut rx).is_empty());
        assert!(app.assistant_setup.is_none());
    }

    #[test]
    fn a_chave_digitada_e_limpa_ao_fechar_por_qualquer_caminho() {
        use crate::assistant::secret::Secret;
        let dir = tempfile::tempdir().unwrap();
        let esc = crate::ui_model::keys::KeyPress {
            key: crate::ui_model::keys::Key::Escape,
            ctrl: false,
            shift: false,
            alt: false,
            repeat: false,
        };
        let closes = [
            Msg::CloseAssistantSetup,
            Msg::KeyPressed(esc),
            Msg::SelectScreen(Screen::Dashboard),
        ];
        for close in closes {
            let (mut app, mut rx) = cloud_app(dir.path());
            app.snapshot.assistant.has_key = false;
            let _ = update(&mut app, Msg::ConfigureAssistant);
            let _ = update(&mut app, Msg::SetupChoice(ProviderChoice::Cloud));
            let _ = update(&mut app, Msg::SetupNext);
            let _ = update(&mut app, Msg::KeyInput(Secret::new("sk-or-y".into())));
            let label = format!("{close:?}");
            let _ = update(&mut app, close);
            assert!(app.assistant_setup.is_none(), "{label}");
            assert!(app.key_input.is_empty(), "{label}");
            assert!(drain(&mut rx).is_empty(), "{label}: nada e gravado");
        }
        // Janela fechada para a bandeja.
        let (mut app, _fake, mut rx) = with_tray(dir.path());
        let _ = update(&mut app, Msg::ConfigureAssistant);
        let _ = update(&mut app, Msg::KeyInput(Secret::new("sk-or-z".into())));
        let _ = update(&mut app, Msg::CloseRequested);
        assert!(app.assistant_setup.is_none());
        assert!(app.key_input.is_empty());
        assert!(drain(&mut rx).is_empty());
        // "Remover" apaga a chave salva na hora.
        let (mut app, mut rx) = cloud_app(dir.path());
        let _ = update(&mut app, Msg::ConfigureAssistant);
        let _ = update(&mut app, Msg::RemoveKey);
        assert_eq!(
            drain(&mut rx),
            vec![Command::Assistant(AssistantCommand::SaveKey(Secret::new(
                String::new()
            )))]
        );
    }

    #[test]
    fn rascunho_digitado_sobrevive_ao_snapshot_do_boot_e_o_intocado_acompanha() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, mut rx) = assistant_app(dir.path(), Settings::default());
        // Dialogo aberto com o snapshot padrao (o nucleo ainda nao subiu).
        let _ = update(&mut app, Msg::ConfigureAssistant);
        let _ = update(&mut app, Msg::SetupPort("11500".into()));
        let mut boot = local_settings(Some("llama"));
        boot.local.port = 12345;
        boot.cloud.model = "x/modelo".into();
        let snap = snapshot_with(&app, |s| *s = boot.clone());
        let _ = update(&mut app, snap);
        let draft = &setup(&app).draft;
        assert_eq!(draft.port_input, "11500", "o digitado fica");
        assert_eq!(draft.choice, ProviderChoice::Local, "o intocado acompanha");
        assert_eq!(draft.local_model.as_deref(), Some("llama"));
        assert_eq!(draft.cloud_model, "x/modelo");
        let _ = update(&mut app, Msg::SetupNext);
        let _ = drain(&mut rx);
        app.snapshot.assistant.models = Some(Ok(vec!["llama".into()]));
        app.snapshot.assistant.models_port = Some(11500);
        let _ = update(&mut app, Msg::SetupFinish);
        let mut expected = boot.clone();
        expected.local.port = 11500;
        assert_eq!(
            drain(&mut rx),
            vec![Command::Assistant(AssistantCommand::Configure {
                settings: expected,
                key: None,
            })]
        );
    }

    #[test]
    fn porta_do_dialogo_tem_no_maximo_5_digitos() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _rx) = assistant_app(dir.path(), Settings::default());
        let _ = update(&mut app, Msg::ConfigureAssistant);
        let _ = update(&mut app, Msg::SetupPort("1234567".into()));
        assert_eq!(setup(&app).draft.port_input, "12345");
    }

    #[test]
    fn ollama_so_grava_com_modelo_da_lista_desta_porta() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, mut rx) = assistant_app(dir.path(), Settings::default());
        let _ = update(&mut app, Msg::ConfigureAssistant);
        let _ = update(&mut app, Msg::SetupChoice(ProviderChoice::Local));
        let _ = update(&mut app, Msg::SetupNext);
        let _ = update(&mut app, Msg::SetupLocalModel("llama".into()));
        let _ = drain(&mut rx);
        // Lista de outra porta, ou sem o modelo escolhido: nao grava.
        app.snapshot.assistant.models = Some(Ok(vec!["llama".into()]));
        app.snapshot.assistant.models_port = Some(11500);
        let _ = update(&mut app, Msg::SetupFinish);
        app.snapshot.assistant.models_port = Some(11434);
        app.snapshot.assistant.models = Some(Ok(vec!["qwen".into()]));
        let _ = update(&mut app, Msg::SetupFinish);
        app.snapshot.assistant.models = Some(Err("sem Ollama".into()));
        let _ = update(&mut app, Msg::SetupFinish);
        assert!(drain(&mut rx).is_empty());
        app.snapshot.assistant.models = Some(Ok(vec!["qwen".into(), "llama".into()]));
        let _ = update(&mut app, Msg::SetupFinish);
        assert_eq!(drain(&mut rx).len(), 1);
    }

    #[test]
    fn chave_so_com_espacos_nao_conta_e_remover_limpa_o_campo() {
        use crate::assistant::secret::Secret;
        let dir = tempfile::tempdir().unwrap();
        let (mut app, mut rx) = assistant_app(dir.path(), Settings::default());
        let _ = update(&mut app, Msg::ConfigureAssistant);
        let _ = update(&mut app, Msg::SetupChoice(ProviderChoice::Cloud));
        let _ = update(&mut app, Msg::SetupNext);
        let _ = update(&mut app, Msg::KeyInput(Secret::new("   ".into())));
        let _ = update(&mut app, Msg::SetupFinish);
        assert!(drain(&mut rx).is_empty());
        assert!(app.assistant_setup.is_some());
        let _ = update(&mut app, Msg::KeyInput(Secret::new("sk-or-x".into())));
        let _ = update(&mut app, Msg::RemoveKey);
        assert!(app.key_input.is_empty());
        assert_eq!(
            drain(&mut rx),
            vec![Command::Assistant(AssistantCommand::SaveKey(Secret::new(
                String::new()
            )))]
        );
        // Gravando: "Remover" nao faz nada.
        if let Some(s) = app.assistant_setup.as_mut() {
            s.saving = Some(1);
        }
        let _ = update(&mut app, Msg::RemoveKey);
        assert!(drain(&mut rx).is_empty());
    }

    #[test]
    fn nada_mudou_nada_e_gravado_no_ollama_e_na_nuvem() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, mut rx) = assistant_app(dir.path(), local_settings(Some("m")));
        app.snapshot.assistant.models = Some(Ok(vec!["m".into()]));
        app.snapshot.assistant.models_port = Some(11434);
        let _ = update(&mut app, Msg::ConfigureAssistant);
        let _ = update(&mut app, Msg::SetupNext);
        let _ = update(&mut app, Msg::SetupFinish);
        assert!(drain(&mut rx).is_empty());
        assert!(app.assistant_setup.is_none());

        let (mut app, mut rx) = cloud_app(dir.path());
        let _ = update(&mut app, Msg::ConfigureAssistant);
        let _ = update(&mut app, Msg::SetupNext);
        let _ = update(&mut app, Msg::SetupFinish);
        assert!(drain(&mut rx).is_empty());
        assert!(app.assistant_setup.is_none());
    }

    #[test]
    fn chave_digitada_com_ollama_escolhido_nao_vai() {
        use crate::assistant::secret::Secret;
        let dir = tempfile::tempdir().unwrap();
        let (mut app, mut rx) = assistant_app(dir.path(), Settings::default());
        let _ = update(&mut app, Msg::ConfigureAssistant);
        let _ = update(&mut app, Msg::SetupChoice(ProviderChoice::Cloud));
        let _ = update(&mut app, Msg::SetupNext);
        let _ = update(&mut app, Msg::KeyInput(Secret::new("sk-or-x".into())));
        let _ = update(&mut app, Msg::SetupBack);
        let _ = update(&mut app, Msg::SetupChoice(ProviderChoice::Local));
        let _ = update(&mut app, Msg::SetupNext);
        let _ = update(&mut app, Msg::SetupLocalModel("m".into()));
        app.snapshot.assistant.models = Some(Ok(vec!["m".into()]));
        app.snapshot.assistant.models_port = Some(11434);
        let _ = drain(&mut rx);
        let _ = update(&mut app, Msg::SetupFinish);
        assert_eq!(
            drain(&mut rx),
            vec![Command::Assistant(AssistantCommand::Configure {
                settings: local_settings(Some("m")),
                key: None,
            })]
        );
        assert!(app.key_input.is_empty());
    }

    #[test]
    fn resultado_de_outra_gravacao_nao_fecha_o_dialogo() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, mut rx) = assistant_app(dir.path(), local_settings(Some("m")));
        // Uma gravacao anterior ja terminou com erro (numero 1).
        app.snapshot.assistant.configure_result = Some((1, Err("antigo".into())));
        let _ = update(&mut app, Msg::ConfigureAssistant);
        let _ = update(&mut app, Msg::SetupChoice(ProviderChoice::None));
        let _ = update(&mut app, Msg::SetupFinish);
        assert_eq!(setup(&app).saving, Some(2));
        let _ = drain(&mut rx);
        // Snapshot que ainda traz o resultado 1: o dialogo continua esperando o 2.
        let same = Msg::Snapshot(Box::new(app.snapshot.clone()));
        let _ = update(&mut app, same);
        assert_eq!(setup(&app).saving, Some(2));
        assert_eq!(setup(&app).error, None);
        let off = Settings {
            provider: ProviderChoice::None,
            ..local_settings(Some("m"))
        };
        let done = configured(&app, Some(&off), None);
        let _ = update(&mut app, done);
        assert!(app.assistant_setup.is_none());
    }

    // ---- nuvem: configuracao, chave e previa ----

    pub(crate) fn cloud_settings() -> Settings {
        let mut s = Settings {
            provider: ProviderChoice::Cloud,
            ..Settings::default()
        };
        s.cloud.enabled = true;
        s
    }

    pub(crate) fn cloud_app(dir: &std::path::Path) -> (App, mpsc::UnboundedReceiver<Command>) {
        let (mut app, rx) = assistant_app(dir, cloud_settings());
        app.snapshot.assistant.has_key = true;
        (app, rx)
    }

    pub(crate) fn awaiting_conv(book: Book, envelope: &str) -> OpenConversation {
        OpenConversation {
            id: "C1".into(),
            book,
            envelope: envelope.into(),
            messages: vec![msg(
                MessageRole::User,
                crate::assistant::prompt::OPENING_REQUEST,
            )],
            needs_cloud_consent: true,
        }
    }

    #[test]
    fn conversar_na_nuvem_cria_a_conversa_mas_nao_pede_a_abertura() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, mut rx) = cloud_app(dir.path());
        let env = app.current_envelope();
        let _ = update(&mut app, Msg::StartConversation);
        // Sem `Resend`: o primeiro envio so sai depois da previa aprovada na tela.
        assert_eq!(
            drain(&mut rx),
            vec![Command::Assistant(AssistantCommand::NewConversation {
                book: app.book,
                title: format!("Análise de {}", month_label(&app.analysis.month)),
                envelope: env,
            })]
        );
    }

    #[test]
    fn nuvem_desligada_ou_sem_chave_abre_a_configuracao_em_vez_de_conversar() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, mut rx) = cloud_app(dir.path());
        app.snapshot.assistant.has_key = false;
        let _ = update(&mut app, Msg::StartConversation);
        assert!(app.assistant_setup.is_some());
        assert!(drain(&mut rx).is_empty());

        let (mut app, mut rx) = cloud_app(dir.path());
        app.snapshot.assistant.settings.cloud.enabled = false;
        let _ = update(&mut app, Msg::StartConversation);
        assert!(app.assistant_setup.is_some());
        assert!(drain(&mut rx).is_empty());
    }

    #[test]
    fn previa_aprovada_manda_o_id_da_conversa_e_so_quando_ha_o_que_aprovar() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, mut rx) = cloud_app(dir.path());
        // Nada aberto: o clique nao manda nada.
        let _ = update(&mut app, Msg::ApproveCloudSend);
        assert!(drain(&mut rx).is_empty());

        app.snapshot.assistant.open = Some(awaiting_conv(app.book, "ENV DA CONVERSA"));
        assert!(super::awaiting_cloud_consent(&app).is_some());
        // Aprovar e so da previa aberta, presa a conversa.
        app.consent_preview = Some("C1".into());
        let _ = update(&mut app, Msg::ApproveCloudSend);
        assert_eq!(
            drain(&mut rx),
            vec![Command::Assistant(AssistantCommand::ApproveCloudSend(
                "C1".into()
            ))]
        );

        // Enquanto espera, nem pergunta nova nem "Tentar de novo" saem.
        app.chat_input = "e agora?".into();
        let _ = update(&mut app, Msg::ChatSubmit);
        let _ = update(&mut app, Msg::ChatRetry);
        assert!(drain(&mut rx).is_empty());
        assert_eq!(app.chat_input, "e agora?");

        // Conversa da outra conta, ja aprovada, ou destino local: nao ha o que aprovar.
        app.snapshot.assistant.open = Some(awaiting_conv(Book::Business, "E"));
        assert!(super::awaiting_cloud_consent(&app).is_none());
        let mut approved = awaiting_conv(app.book, "E");
        approved.needs_cloud_consent = false;
        app.snapshot.assistant.open = Some(approved);
        assert!(super::awaiting_cloud_consent(&app).is_none());
        app.snapshot.assistant.open = Some(awaiting_conv(app.book, "E"));
        app.snapshot.assistant.settings = local_settings(Some("m"));
        assert!(super::awaiting_cloud_consent(&app).is_none());
        let _ = update(&mut app, Msg::ApproveCloudSend);
        let _ = update(&mut app, Msg::ChatRetry);
        assert_eq!(
            drain(&mut rx),
            vec![Command::Assistant(AssistantCommand::Resend)]
        );
    }

    pub(crate) fn snapshot_with(app: &App, change: impl FnOnce(&mut Settings)) -> Msg {
        let mut s = app.snapshot.clone();
        change(&mut s.assistant.settings);
        Msg::Snapshot(Box::new(s))
    }

    #[test]
    fn previa_nao_abre_com_snapshot_que_ainda_traz_a_conversa_anterior() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, mut rx) = cloud_app(dir.path());
        // A conversa anterior (C1) esta aberta e tambem espera aprovacao.
        app.snapshot.assistant.open = Some(awaiting_conv(app.book, "ENV"));
        let _ = update(&mut app, Msg::StartConversation);
        let _ = drain(&mut rx);
        assert_eq!(app.preview_after, Some(Some("C1".into())));
        // O snapshot de antes do comando ainda traz C1: a previa nao abre para ela.
        let old = Msg::Snapshot(Box::new(app.snapshot.clone()));
        let _ = update(&mut app, old);
        assert!(app.consent_preview.is_none());
        // Chega a conversa nova: abre para ela.
        let snap = {
            let mut s = app.snapshot.clone();
            let mut fresh = awaiting_conv(app.book, "ENV");
            fresh.id = "C2".into();
            s.assistant.open = Some(fresh);
            Msg::Snapshot(Box::new(s))
        };
        let _ = update(&mut app, snap);
        assert_eq!(app.consent_preview.as_deref(), Some("C2"));
        // Trocar de tela fecha a previa e esquece o pedido.
        let _ = update(&mut app, Msg::SelectScreen(Screen::Dashboard));
        assert!(app.consent_preview.is_none());
        assert!(app.preview_after.is_none());
    }

    pub(crate) fn summary(id: &str, book: Book) -> ConversationSummary {
        ConversationSummary {
            id: id.into(),
            book,
            title: format!("Conversa {id}"),
            created_at: String::new(),
        }
    }

    #[test]
    fn apagar_conversa_sai_no_prazo_na_troca_de_tela_e_antes_do_shutdown() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, mut rx) = assistant_app(dir.path(), local_settings(Some("m")));
        let delete = |id: &str| Command::Assistant(AssistantCommand::Delete(id.into()));
        // Prazo: antes dele nada sai.
        let _ = update(&mut app, Msg::AskDeleteConversation("C1".into()));
        let _ = update(&mut app, Msg::Tick);
        assert!(drain(&mut rx).is_empty());
        app.pending_removal.as_mut().unwrap().countdown =
            Countdown::new(Duration::ZERO, Instant::now());
        let _ = update(&mut app, Msg::Tick);
        assert_eq!(drain(&mut rx), [delete("C1")]);
        // Troca de tela.
        let _ = update(&mut app, Msg::AskDeleteConversation("C2".into()));
        let _ = update(&mut app, Msg::SelectScreen(Screen::Dashboard));
        assert_eq!(drain(&mut rx), [delete("C2")]);
        // Outro apagar manda o anterior.
        let _ = update(&mut app, Msg::AskDeleteConversation("C3".into()));
        let _ = update(&mut app, Msg::AskDeleteConversation("C4".into()));
        assert_eq!(drain(&mut rx), [delete("C3")]);
        // Fechar (sem bandeja, desliga): o apagar sai antes do `Shutdown`.
        let _ = update(&mut app, Msg::CloseRequested);
        assert_eq!(drain(&mut rx), [delete("C4"), Command::Shutdown]);
    }

    pub(crate) fn deliver(app: &mut App, change: impl FnOnce(&mut Snapshot)) {
        let mut snap = app.snapshot.clone();
        change(&mut snap);
        let _ = update(app, Msg::Snapshot(Box::new(snap)));
    }

    #[test]
    fn apagar_que_falhou_traz_a_conversa_de_volta_com_o_aviso() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _rx) = assistant_app(dir.path(), local_settings(Some("m")));
        app.snapshot.assistant.conversations = vec![summary("P1", Book::Personal)];
        let _ = update(&mut app, Msg::AskDeleteConversation("P1".into()));
        app.pending_removal.as_mut().unwrap().countdown =
            Countdown::new(Duration::ZERO, Instant::now());
        let _ = update(&mut app, Msg::Tick);
        assert!(conversation_ids(&app).is_empty());
        deliver(&mut app, |s| {
            s.assistant.last_error = Some("Não foi possível apagar.".into());
        });
        assert_eq!(conversation_ids(&app), ["P1"]);
        assert!(app.deleting.is_empty());
    }

    #[test]
    fn apagar_de_novo_a_mesma_conversa_nao_reinicia_o_prazo() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, mut rx) = assistant_app(dir.path(), local_settings(Some("m")));
        let _ = update(&mut app, Msg::AskDeleteConversation("C1".into()));
        let countdown = app.pending_removal.as_ref().unwrap().countdown;
        let _ = update(&mut app, Msg::AskDeleteConversation("C1".into()));
        assert_eq!(app.pending_removal.as_ref().unwrap().countdown, countdown);
        assert!(drain(&mut rx).is_empty());
    }

    #[test]
    fn conversa_pendente_sobrevive_a_troca_de_conta_e_sai_no_prazo() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, mut rx, _tx) =
            app_with(business_snapshot(true, false), dir.path().to_path_buf());
        app.snapshot.assistant.conversations = vec![summary("P1", Book::Personal)];
        let _ = update(&mut app, Msg::AskDeleteConversation("P1".into()));
        let _ = update(&mut app, Msg::SelectBook(Book::Business));
        let _ = update(&mut app, Msg::SelectBook(Book::Personal));
        assert!(conversation_ids(&app).is_empty());
        assert!(
            !drain(&mut rx)
                .iter()
                .any(|c| matches!(c, Command::Assistant(AssistantCommand::Delete(_))))
        );
        app.pending_removal.as_mut().unwrap().countdown =
            Countdown::new(Duration::ZERO, Instant::now());
        let _ = update(&mut app, Msg::Tick);
        assert!(
            drain(&mut rx).contains(&Command::Assistant(AssistantCommand::Delete("P1".into())))
        );
        assert!(conversation_ids(&app).is_empty());
    }

    #[test]
    fn com_bandeja_fechar_e_desligar_mandam_a_conversa_pendente() {
        let dir = tempfile::tempdir().unwrap();
        let delete = Command::Assistant(AssistantCommand::Delete("C1".into()));
        let (mut app, _fake, mut rx) = with_tray(dir.path());
        let _ = update(&mut app, Msg::AskDeleteConversation("C1".into()));
        let _ = update(&mut app, Msg::CloseRequested);
        assert_eq!(drain(&mut rx), std::slice::from_ref(&delete));
        assert!(!app.closing);
        let _ = update(&mut app, Msg::AskDeleteConversation("C1".into()));
        let _ = update(&mut app, Msg::Desktop(DesktopEvent::Quit));
        assert_eq!(drain(&mut rx), [delete, Command::Shutdown]);
    }

    #[test]
    fn conversa_depois_de_aparelho_manda_o_aparelho_e_o_toast_e_da_conversa() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, mut rx, _tx) = app_with_two_people(dir.path());
        let _ = update(&mut app, Msg::AskRemove("D1".into()));
        let _ = update(&mut app, Msg::ConfirmRemove);
        let _ = update(&mut app, Msg::AskDeleteConversation("C1".into()));
        assert!(matches!(
            drain(&mut rx).as_slice(),
            [Command::RemoveDevice { device_id, .. }] if device_id == "D1"
        ));
        let pending = app.pending_removal.clone().unwrap();
        assert_eq!(pending.conversation_id(), Some("C1"));
        assert_eq!(pending.toast, "Conversa apagada");
        // Desfazer vale para a conversa; a remocao ja saiu.
        let _ = update(&mut app, Msg::UndoRemove);
        assert!(drain(&mut rx).is_empty());
    }

    #[test]
    fn aparelho_depois_de_conversa_manda_a_conversa_e_o_toast_e_do_aparelho() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, mut rx, _tx) = app_with_two_people(dir.path());
        let _ = update(&mut app, Msg::AskDeleteConversation("C1".into()));
        let _ = update(&mut app, Msg::AskRemove("D1".into()));
        let _ = update(&mut app, Msg::ConfirmRemove);
        assert_eq!(
            drain(&mut rx),
            [Command::Assistant(AssistantCommand::Delete("C1".into()))]
        );
        let pending = app.pending_removal.clone().unwrap();
        assert_eq!(pending.device_id(), Some("D1"));
        assert_eq!(pending.toast, "Pixel 7 foi removido do hub");
        let _ = update(&mut app, Msg::UndoRemove);
        assert!(drain(&mut rx).is_empty());
        assert_eq!(app.pending_removal, None);
    }

    #[test]
    fn apagar_todas_nao_manda_a_remocao_de_aparelho_pendente() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, mut rx, _tx) = app_with_two_people(dir.path());
        let _ = update(&mut app, Msg::AskRemove("D1".into()));
        let _ = update(&mut app, Msg::ConfirmRemove);
        let _ = update(&mut app, Msg::DeleteAllConversations);
        let _ = update(&mut app, Msg::DeleteAllConversations);
        assert_eq!(
            drain(&mut rx),
            [Command::Assistant(AssistantCommand::DeleteAll)]
        );
        assert_eq!(
            app.pending_removal.as_ref().unwrap().device_id(),
            Some("D1")
        );
    }

    #[test]
    fn esconder_a_conversa_limpa_o_hover_da_linha() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _rx) = assistant_app(dir.path(), local_settings(Some("m")));
        app.hover_row = Some("C1".into());
        let _ = update(&mut app, Msg::AskDeleteConversation("C1".into()));
        assert_eq!(app.hover_row, None);
    }

    #[test]
    fn apagar_todas_manda_o_apagar_pendente_antes() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, mut rx) = assistant_app(dir.path(), local_settings(Some("m")));
        let _ = update(&mut app, Msg::AskDeleteConversation("C1".into()));
        let _ = update(&mut app, Msg::DeleteAllConversations);
        let _ = update(&mut app, Msg::DeleteAllConversations);
        assert_eq!(
            drain(&mut rx),
            [
                AssistantCommand::Delete("C1".into()),
                AssistantCommand::DeleteAll
            ]
            .map(Command::Assistant)
        );
    }

    #[test]
    fn trocar_de_conta_fecha_a_conversa_aberta_da_outra() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _tx) = app_with_business(dir.path(), true, false);
        // `app_with_business` descarta o receptor; troca por um canal nosso.
        let (cmd_tx, mut rx) = mpsc::unbounded_channel();
        app.handle.commands = cmd_tx;
        app.snapshot.assistant.open = Some(open_conv(Book::Personal, vec![]));
        // Conversa da conta que fica: nada a fechar.
        let _ = update(&mut app, Msg::SelectBook(Book::Personal));
        assert!(drain(&mut rx).is_empty());
        let _ = update(&mut app, Msg::SelectBook(Book::Business));
        assert_eq!(app.book, Book::Business);
        assert_eq!(
            drain(&mut rx),
            vec![Command::Assistant(AssistantCommand::Close)]
        );
        // Sem conversa aberta, trocar de conta nao manda nada.
        app.snapshot.assistant.open = None;
        let _ = update(&mut app, Msg::SelectBook(Book::Personal));
        assert!(drain(&mut rx).is_empty());
    }

    pub(crate) fn conversation_ids(app: &App) -> Vec<String> {
        analysis::conversations_of_book(app)
            .iter()
            .map(|c| c.id.clone())
            .collect()
    }

    #[test]
    fn previa_presa_a_outra_conversa_nao_aprova_a_aberta() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, mut rx) = cloud_app(dir.path());
        app.snapshot.assistant.open = Some(awaiting_conv(app.book, "ENV"));
        app.consent_preview = Some("C0".into());
        assert!(analysis::shown_consent(&app).is_none());
        let _ = update(&mut app, Msg::ApproveCloudSend);
        assert!(drain(&mut rx).is_empty());
        // Um snapshot depois, a previa da conversa que saiu da tela fecha.
        let snap = Msg::Snapshot(Box::new(app.snapshot.clone()));
        let _ = update(&mut app, snap);
        assert!(app.consent_preview.is_none());
    }

    #[test]
    fn lista_de_conversas_e_so_da_conta_aberta() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _rx) = assistant_app(dir.path(), local_settings(Some("m")));
        app.snapshot.assistant.conversations = vec![
            summary("P1", Book::Personal),
            summary("B1", Book::Business),
            summary("P2", Book::Personal),
        ];
        let ids = |app: &App| {
            analysis::conversations_of_book(app)
                .iter()
                .map(|c| c.id.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(&app), ["P1", "P2"]);
        app.book = Book::Business;
        assert_eq!(ids(&app), ["B1"]);
    }

    #[test]
    fn conversa_apagada_continua_escondida_ate_o_snapshot_sem_ela() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, mut rx) = assistant_app(dir.path(), local_settings(Some("m")));
        let open = open_conv(Book::Personal, vec![]);
        let id = open.id.clone();
        app.snapshot.assistant.open = Some(open);
        app.snapshot.assistant.conversations =
            vec![summary(&id, Book::Personal), summary("P2", Book::Personal)];
        let _ = update(&mut app, Msg::AskDeleteConversation(id.clone()));
        app.pending_removal.as_mut().unwrap().countdown =
            Countdown::new(Duration::ZERO, Instant::now());
        let _ = update(&mut app, Msg::Tick);
        assert_eq!(
            drain(&mut rx),
            [Command::Assistant(AssistantCommand::Delete(id.clone()))]
        );
        // O nucleo ainda nao processou: o snapshot traz a conversa, e ela segue fora da tela.
        assert_eq!(conversation_ids(&app), ["P2"]);
        assert!(analysis::open_conversation(&app).is_none());
        deliver(&mut app, |_| {});
        assert_eq!(conversation_ids(&app), ["P2"]);
        assert!(analysis::open_conversation(&app).is_none());
        // Snapshot sem ela: o id sai do conjunto.
        deliver(&mut app, |s| {
            s.assistant.open = None;
            s.assistant.conversations.retain(|c| c.id != id);
        });
        assert!(app.deleting.is_empty());
        assert_eq!(conversation_ids(&app), ["P2"]);
    }

    #[test]
    fn conversa_de_outra_conta_nao_aparece_como_aberta() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _rx) = assistant_app(dir.path(), local_settings(Some("m")));
        app.snapshot.assistant.open = Some(open_conv(Book::Business, vec![]));
        assert!(analysis::open_conversation(&app).is_none());
        app.book = Book::Business;
        assert!(analysis::open_conversation(&app).is_some());
    }

    #[test]
    fn aviso_de_dados_mudados_compara_o_envelope_da_conversa_com_o_de_agora() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _rx) = assistant_app(dir.path(), local_settings(Some("m")));
        let changed = analysis::data_changed;
        assert!(!changed(&app), "sem conversa aberta nao ha aviso");

        // O nucleo publica a conversa com o envelope que a UI mandou.
        let mut open = open_conv(app.book, vec![]);
        open.envelope = app.current_envelope();
        app.snapshot.assistant.open = Some(open);
        assert!(!changed(&app));

        // Sync que nao mexe nos numeros desta conta (outro `Arc`, mesmo conteudo): sem aviso.
        let mut snap = app.snapshot.clone();
        snap.dashboard = std::sync::Arc::new(crate::dashboard::fixtures());
        let _ = update(&mut app, Msg::Snapshot(Box::new(snap)));
        assert!(!changed(&app));

        // Dados que mudam o envelope: aviso.
        let before = app.current_envelope();
        let mut snap = app.snapshot.clone();
        snap.dashboard = std::sync::Arc::new(crate::dashboard::fixtures_grafite());
        let _ = update(&mut app, Msg::Snapshot(Box::new(snap)));
        assert_ne!(
            app.current_envelope(),
            before,
            "o teste precisa de dados que mudem o envelope"
        );
        assert!(changed(&app));

        // Conversa antiga reaberta, de quando os dados eram outros: aviso tambem.
        let mut old = open_conv(app.book, vec![]);
        old.envelope = "envelope antigo".into();
        app.snapshot.assistant.open = Some(old);
        assert!(changed(&app));

        // Conversa da outra conta nao e mostrada, entao nao avisa.
        let mut other = open_conv(Book::Business, vec![]);
        other.envelope = "envelope antigo".into();
        app.snapshot.assistant.open = Some(other);
        assert!(!changed(&app));
    }

    #[test]
    fn nuvem_leva_a_chave_digitada_no_mesmo_comando_e_a_limpa_na_hora() {
        use crate::assistant::secret::Secret;
        let dir = tempfile::tempdir().unwrap();
        let (mut app, mut rx) = assistant_app(dir.path(), Settings::default());
        let _ = update(&mut app, Msg::ConfigureAssistant);
        let _ = update(&mut app, Msg::SetupChoice(ProviderChoice::Cloud));
        let _ = update(&mut app, Msg::SetupNext);
        // A nuvem nao lista modelos (seria trafego antes de pergunta).
        assert!(drain(&mut rx).is_empty());
        // Sem chave nenhuma o ultimo botao nao grava.
        let _ = update(&mut app, Msg::SetupFinish);
        assert!(drain(&mut rx).is_empty());
        let _ = update(&mut app, Msg::KeyInput(Secret::new("sk-or-segredo".into())));
        assert!(drain(&mut rx).is_empty(), "digitar nao salva");
        let _ = update(&mut app, Msg::SetupCloudModel(" openai/gpt-4o ".into()));
        let _ = update(&mut app, Msg::SetupDeny(false));
        let _ = update(&mut app, Msg::SetupFinish);
        assert!(
            app.key_input.is_empty(),
            "a chave nao fica no estado da tela"
        );
        let mut expected = Settings {
            provider: ProviderChoice::Cloud,
            ..Settings::default()
        };
        expected.cloud.enabled = true;
        expected.cloud.model = "openai/gpt-4o".into();
        expected.cloud.deny_data_collection = false;
        let sent = drain(&mut rx);
        assert_eq!(
            sent,
            vec![Command::Assistant(AssistantCommand::Configure {
                settings: expected,
                key: Some(Secret::new("sk-or-segredo".into())),
            })]
        );
        // O Debug do que foi mandado (e de qualquer mensagem) nunca mostra a chave.
        assert!(!format!("{sent:?}").contains("segredo"));
        let typed = Msg::KeyInput(Secret::new("sk-or-segredo".into()));
        assert!(!format!("{typed:?}").contains("segredo"));
    }

    #[test]
    fn hub_fora_do_ar_nao_deixa_o_salvando_preso() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, mut rx) = assistant_app(dir.path(), local_settings(Some("m")));
        let _ = update(&mut app, Msg::ConfigureAssistant);
        let _ = update(&mut app, Msg::SetupChoice(ProviderChoice::None));
        let _ = update(&mut app, Msg::SetupFinish);
        assert_eq!(setup(&app).saving, Some(1));
        let _ = drain(&mut rx);
        // O nucleo caiu antes de responder.
        let mut down = app.snapshot.clone();
        down.status = Status::Failed("porta ocupada".into());
        let _ = update(&mut app, Msg::Snapshot(Box::new(down)));
        assert_eq!(setup(&app).saving, None);
        assert_eq!(
            setup(&app).error.as_deref(),
            Some(crate::ui_model::app::HUB_DOWN_SAVE)
        );
        // Tentar de novo com ele fora: nao manda nada e o erro continua.
        let _ = update(&mut app, Msg::SetupFinish);
        assert!(drain(&mut rx).is_empty());
        assert_eq!(setup(&app).saving, None);
        assert_eq!(
            setup(&app).error.as_deref(),
            Some(crate::ui_model::app::HUB_DOWN_SAVE)
        );
    }

    #[test]
    fn apagar_conversa_some_na_hora_e_desfazer_nao_envia_nada() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, mut rx) = assistant_app(dir.path(), local_settings(Some("m")));
        app.snapshot.assistant.conversations =
            vec![summary("P1", Book::Personal), summary("P2", Book::Personal)];
        let _ = update(&mut app, Msg::AskDeleteConversation("P1".into()));
        assert_eq!(conversation_ids(&app), ["P2"]);
        assert!(drain(&mut rx).is_empty());
        // O toast monta pela raiz e o pendente nao esconde nenhum aparelho.
        assert_eq!(app.pending_removal.as_ref().unwrap().device_id(), None);
        let _ = update(&mut app, Msg::UndoRemove);
        assert_eq!(conversation_ids(&app), ["P1", "P2"]);
        assert!(drain(&mut rx).is_empty());
        assert_eq!(app.pending_removal, None);
    }

    #[test]
    fn dialogo_anda_pelos_passos_e_so_grava_no_ultimo_botao() {
        use crate::ui_model::assistant_setup::SetupStep;
        let dir = tempfile::tempdir().unwrap();
        let (mut app, mut rx) = assistant_app(dir.path(), Settings::default());
        let _ = update(&mut app, Msg::ConfigureAssistant);
        assert_eq!(setup(&app).step, SetupStep::Where);
        assert_eq!(setup(&app).draft.choice, ProviderChoice::None);
        // Escolher no passo 1 nao grava nada.
        let _ = update(&mut app, Msg::SetupChoice(ProviderChoice::Local));
        assert!(drain(&mut rx).is_empty());
        // Entrar no passo do Ollama ja testa a porta do campo.
        let _ = update(&mut app, Msg::SetupNext);
        assert_eq!(setup(&app).step, SetupStep::Details);
        assert_eq!(
            drain(&mut rx),
            vec![Command::Assistant(AssistantCommand::ListModels(11434))]
        );
        let _ = update(&mut app, Msg::SetupBack);
        assert_eq!(setup(&app).step, SetupStep::Where);
        let _ = update(&mut app, Msg::SetupNext);
        let _ = drain(&mut rx);
        // A porta filtra digitos e o teste usa a porta do campo, sem gravar.
        let _ = update(&mut app, Msg::SetupPort("11a5b00".into()));
        assert_eq!(setup(&app).draft.port_input, "11500");
        let _ = update(&mut app, Msg::SetupTest);
        assert_eq!(
            drain(&mut rx),
            vec![Command::Assistant(AssistantCommand::ListModels(11500))]
        );
        // Testando: o botao nao manda outro pedido.
        app.snapshot.assistant.listing = true;
        let _ = update(&mut app, Msg::SetupTest);
        assert!(drain(&mut rx).is_empty());
        app.snapshot.assistant.listing = false;
        // Porta invalida nao testa.
        let _ = update(&mut app, Msg::SetupPort("0".into()));
        let _ = update(&mut app, Msg::SetupTest);
        assert!(drain(&mut rx).is_empty());
        let _ = update(&mut app, Msg::SetupPort("11500".into()));
        app.snapshot.assistant.models = Some(Ok(vec!["llama3.1:8b".into()]));
        app.snapshot.assistant.models_port = Some(11500);
        // Sem modelo escolhido o ultimo botao nao grava.
        let _ = update(&mut app, Msg::SetupFinish);
        assert!(drain(&mut rx).is_empty());
        let _ = update(&mut app, Msg::SetupLocalModel("llama3.1:8b".into()));
        let _ = update(&mut app, Msg::SetupFinish);
        let mut expected = local_settings(Some("llama3.1:8b"));
        expected.local.port = 11500;
        assert_eq!(
            drain(&mut rx),
            vec![Command::Assistant(AssistantCommand::Configure {
                settings: expected.clone(),
                key: None,
            })]
        );
        // Espera o nucleo: aberto e "Salvando..." ate o snapshot com a gravacao.
        assert_eq!(setup(&app).saving, Some(1));
        let _ = update(&mut app, Msg::SetupFinish);
        assert!(
            drain(&mut rx).is_empty(),
            "um clique a mais nao grava de novo"
        );
        let done = configured(&app, Some(&expected), None);
        let _ = update(&mut app, done);
        assert!(app.assistant_setup.is_none());
    }

    #[test]
    fn apagar_a_conversa_aberta_so_a_esconde_e_desfazer_a_mostra_de_novo() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, mut rx) = assistant_app(dir.path(), local_settings(Some("m")));
        let open = open_conv(Book::Personal, vec![]);
        let id = open.id.clone();
        app.snapshot.assistant.open = Some(open);
        let _ = update(&mut app, Msg::AskDeleteConversation(id));
        assert!(analysis::open_conversation(&app).is_none());
        // Nada sai antes do prazo: nem `Close`, que interromperia a resposta.
        assert!(drain(&mut rx).is_empty());
        let _ = update(&mut app, Msg::UndoRemove);
        assert!(analysis::open_conversation(&app).is_some());
        assert!(drain(&mut rx).is_empty());
    }

    #[test]
    fn cancelar_a_previa_apaga_a_conversa_que_nunca_foi_respondida() {
        use crate::assistant::prompt::OPENING_REQUEST;
        use crate::assistant::view::MessageRole;
        use crate::ui_model::analysis::tests::{conversation_with, msg};
        let opening = || {
            let mut m = msg(MessageRole::User, None);
            m.content = OPENING_REQUEST.into();
            m
        };
        let fresh = conversation_with(vec![opening()]);
        let failed = conversation_with(vec![opening(), msg(MessageRole::Error, None)]);
        use crate::hub::{AssistantCommand, Command};
        let dir = tempfile::tempdir().unwrap();
        let (mut app, mut rx, _tx) = app_with_fixtures(dir.path());
        let _ = update(&mut app, Msg::SelectScreen(Screen::Analysis));
        let mut cloud = Settings {
            provider: ProviderChoice::Cloud,
            ..Settings::default()
        };
        cloud.cloud.enabled = true;
        app.snapshot.assistant.settings = cloud;
        let mut failed = failed;
        failed.book = app.book;
        app.snapshot.assistant.open = Some(failed);
        app.consent_preview = Some("C1".into());
        while rx.try_recv().is_ok() {}
        // Esc/scrim e "Cancelar" so fecham a previa: nada sai para o nucleo.
        let _ = update(&mut app, Msg::ClosePreview);
        assert!(app.consent_preview.is_none());
        app.consent_preview = Some("C1".into());
        let _ = update(&mut app, Msg::CancelPreview);
        assert!(app.consent_preview.is_none());
        assert!(
            rx.try_recv().is_err(),
            "a conversa com erro nao foi apagada"
        );

        // Resposta local chegando e a troca para a nuvem: nao ha o que aprovar ainda, a previa
        // nao aparece e o "Cancelar" nao apaga nada.
        let mut streaming = fresh;
        streaming.book = app.book;
        app.snapshot.assistant.open = Some(streaming);
        app.snapshot.assistant.busy = true;
        app.consent_preview = Some("C1".into());
        assert!(awaiting_cloud_consent(&app).is_none());
        let _ = update(&mut app, Msg::CancelPreview);
        assert!(
            rx.try_recv().is_err(),
            "a conversa com resposta chegando ficou"
        );
        // Terminada a resposta, a abertura sozinha e apagada pelo "Cancelar".
        app.snapshot.assistant.busy = false;
        app.consent_preview = Some("C1".into());
        let _ = update(&mut app, Msg::CancelPreview);
        assert!(matches!(
            rx.try_recv(),
            Ok(Command::Assistant(AssistantCommand::Delete(id))) if id == "C1"
        ));
    }

    #[test]
    fn previa_com_valores_ocultos_avisa_que_o_envio_leva_os_reais() {
        use crate::ui_model::app::tests::app_with_fixtures;
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _rx, _tx) = app_with_fixtures(dir.path());
        app.hide_values = false;
        assert_eq!(analysis::hidden_values_note(&app), None);
        app.hide_values = true;
        assert_eq!(
            analysis::hidden_values_note(&app),
            Some("Os valores estão ocultos na tela; o envio leva os valores reais.")
        );
    }

    #[test]
    fn previa_mascara_valores_so_na_tela_e_o_envio_continua_inteiro() {
        use crate::ui_model::app::tests::app_with_fixtures;
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _rx, _tx) = app_with_fixtures(dir.path());
        let _ = update(&mut app, Msg::ShowEnvelope);
        let full = app.current_envelope();
        assert!(full.contains("R$ "), "o envelope do exemplo traz dinheiro");

        app.hide_values = false;
        assert_eq!(analysis::preview_text(&app).as_deref(), Some(full.as_str()));

        app.hide_values = true;
        let shown = analysis::preview_text(&app).expect("previa aberta");
        let leaked = shown
            .match_indices("R$ ")
            .any(|(i, _)| shown[i + 3..].starts_with(|c: char| c.is_ascii_digit()));
        assert!(!leaked, "valor apareceu na previa com valores ocultos");
        assert!(shown.contains(MASK));
        // O texto que sai (e o guardado na previa) nunca e o mascarado.
        assert_eq!(app.current_envelope(), full);
        assert_eq!(app.envelope_preview.as_deref(), Some(full.as_str()));
    }

    #[test]
    fn copiar_a_resposta_leva_o_texto_mascarado_com_o_olho_ligado() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _rx, _tx) = app_with_fixtures(dir.path());
        let _ = update(&mut app, Msg::SelectScreen(Screen::Analysis));
        let mut reply = msg(MessageRole::Assistant, "Gastou **R$ 1.234,56** no mercado.");
        reply.id = "R1".into();
        let open = open_conv(app.book, vec![msg(MessageRole::User, "oi"), reply]);
        deliver(&mut app, |s| s.assistant.open = Some(open));
        // Olho desligado: o fonte da resposta, como veio.
        app.hide_values = false;
        let effects = step(&mut app, Msg::CopyReply("R1".into()));
        assert!(matches!(
            effects.as_slice(),
            [Effect::CopyToClipboard(text), Effect::After(_, Msg::CopyExpired)]
                if text == "Gastou **R$ 1.234,56** no mercado."
        ));
        // Olho ligado: o texto desenhado, com a mascara e sem as marcas do Markdown. O valor
        // real nunca chega a area de transferencia.
        let _ = update(&mut app, Msg::ToggleHideValues);
        assert!(app.hide_values);
        let effects = step(&mut app, Msg::CopyReply("R1".into()));
        let expected = format!("Gastou {MASK} no mercado.");
        assert!(matches!(
            effects.as_slice(),
            [Effect::CopyToClipboard(text), Effect::After(_, Msg::CopyExpired)]
                if *text == expected && !text.contains("1.234")
        ));
        // Mensagem que nao esta na conversa aberta: nada a copiar.
        assert!(step(&mut app, Msg::CopyReply("ZZ".into())).is_empty());
    }

    #[test]
    fn a_geometria_dos_graficos_envelhece_em_rebuild_olho_e_janela_fechada() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _rx, _tx) = app_with_fixtures(dir.path());
        let before = app.charts_epoch;
        app.rebuild();
        assert!(app.charts_epoch != before, "rebuild");
        let before = app.charts_epoch;
        let _ = update(&mut app, Msg::ToggleHideValues);
        assert!(app.charts_epoch != before, "olho");
        let before = app.charts_epoch;
        let id = WindowId(7);
        app.window = Some(id);
        let _ = update(&mut app, Msg::WindowClosed(id));
        assert!(app.charts_epoch != before, "janela fechada");
    }

    #[test]
    fn erro_ao_gravar_fica_no_dialogo_e_no_banner_da_analise() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, mut rx) = assistant_app(dir.path(), local_settings(Some("m")));
        let _ = update(&mut app, Msg::ConfigureAssistant);
        let _ = update(&mut app, Msg::SetupChoice(ProviderChoice::None));
        // "Desligado" termina no passo 1.
        let _ = update(&mut app, Msg::SetupFinish);
        let off = Settings {
            provider: ProviderChoice::None,
            ..local_settings(Some("m"))
        };
        assert_eq!(
            drain(&mut rx),
            vec![Command::Assistant(AssistantCommand::Configure {
                settings: off,
                key: None,
            })]
        );
        let failed = configured(
            &app,
            None,
            Some("Não foi possível salvar a configuração do assistente."),
        );
        let _ = update(&mut app, failed);
        // Aberto, sem "Salvando...", com o erro.
        assert_eq!(setup(&app).saving, None);
        assert!(app.assistant_setup.is_some());
    }

    // --- testes que vieram da cola do toolkit: o modelo decide, o toolkit so monta ---

    fn count_effects(effects: &[Effect], is: impl Fn(&Effect) -> bool) -> usize {
        effects.iter().filter(|e| is(e)).count()
    }

    #[test]
    fn dialogo_liga_os_quadros_so_durante_a_entrada() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _rx, _tx) = app_with_fixtures(dir.path());
        // Com janela: sem ela as animacoes terminam na hora.
        app.window = Some(WindowId(1));
        assert!(!app.motion.animating(), "parada, sem quadros");
        let _ = update(&mut app, Msg::ShowEnvelope);
        assert!(app.any_dialog_open());
        assert!(app.motion.animating());
        let _ = update(&mut app, Msg::Frame(Instant::now() + motion::SCRIM_IN));
        assert!(!app.motion.animating());
        assert_eq!(app.motion.scrim(), 1.0);
    }

    #[test]
    fn trocar_de_tela() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _rx, _tx) = app_with(Snapshot::default(), dir.path().to_path_buf());
        // Toda tela da navegacao, Ajustes inclusive; cada troca volta a rolagem ao topo, porque o
        // cabecalho fixo nao rola e so o conteudo tem posicao.
        for screen in shell::NAV_ORDER {
            let effects = step(&mut app, Msg::SelectScreen(screen));
            assert_eq!(app.screen, screen);
            assert!(
                matches!(effects.as_slice(), [Effect::ScrollToTop]),
                "{screen:?}"
            );
        }
        assert_eq!(app.screen, Screen::Settings);
    }

    #[test]
    fn configurar_o_assistente_abre_o_dialogo_sem_trocar_de_tela() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _rx, _tx) = app_with(Snapshot::default(), dir.path().to_path_buf());
        let _ = update(&mut app, Msg::SelectScreen(Screen::Settings));
        assert_eq!(app.screen, Screen::Settings);
        let _ = update(&mut app, Msg::ConfigureAssistant);
        assert_eq!(app.screen, Screen::Settings);
        assert!(app.assistant_setup.is_some());
        // Ja aberto: nao refaz os rascunhos que a pessoa digitou.
        let _ = update(&mut app, Msg::SetupPort("1234".into()));
        let _ = update(&mut app, Msg::ConfigureAssistant);
        assert_eq!(
            app.assistant_setup
                .as_ref()
                .map(|s| s.draft.port_input.as_str()),
            Some("1234")
        );
    }

    #[test]
    fn apagar_tudo_marca_as_quatro_e_a_confirmacao_mostra_as_contagens() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, mut rx, _tx) = app_with_data(
            dir.path(),
            vec![view("D1", "Pixel 7", false, false, data())],
        );
        let _ = update(&mut app, Msg::AskRemove("D1".into()));
        let _ = update(&mut app, Msg::RemoveContinue);
        let _ = update(&mut app, Msg::ChooseRemove(RemoveChoice::EraseAll));
        assert_eq!(
            app.confirm_remove.as_ref().unwrap().selected,
            AreaSet::all()
        );
        let _ = update(&mut app, Msg::RemoveContinue);
        // O passo 3 traz as contagens nos textos.
        let selected = app.confirm_remove.as_ref().unwrap().selected;
        let text = crate::ui_model::remove::confirm_text(&data(), selected);
        assert!(text.contains("3 metas"), "{text}");
        assert!(text.contains("100 lançamentos"), "{text}");
        assert!(text.contains("2 reservas com 14 movimentos"), "{text}");
        assert!(text.contains("1 recorrência com 2 reajustes"), "{text}");
        assert_eq!(
            crate::ui_model::remove::confirm_label(&data(), selected, false),
            "Remover e apagar 122 itens"
        );
        let _ = update(&mut app, Msg::ConfirmRemove);
        assert!(
            app.pending_removal
                .as_ref()
                .unwrap()
                .toast
                .ends_with("122 itens apagados")
        );
        assert!(drain(&mut rx).is_empty(), "nada sai antes do prazo");
        app.pending_removal.as_mut().unwrap().countdown =
            Countdown::new(Duration::ZERO, Instant::now());
        let _ = update(&mut app, Msg::Tick);
        assert_eq!(
            drain(&mut rx),
            vec![Command::RemoveDevice {
                device_id: "D1".into(),
                erase: AreaSet::all()
            }]
        );
    }

    #[test]
    fn aviso_so_para_removido_com_dados_sem_decisao() {
        let dir = tempfile::tempdir().unwrap();
        let devices = vec![
            view("ATIVO", "Ativo", false, false, data()),
            view("ORFAO", "Orfao", true, false, data()),
            view("MANTIDO", "Mantido", true, true, data()),
            view("VAZIO", "Vazio", true, false, DeviceData::default()),
        ];
        let (mut app, _rx, _tx) = app_with_data(dir.path(), devices);
        let ids: Vec<_> = app.orphans().iter().map(|d| d.device_id.clone()).collect();
        assert_eq!(ids, vec!["ORFAO"]);
        assert!(!app.orphans_postponed);
        // Banco sem revogados: nada.
        let (app2, _rx2, _tx2) = app_with_data(
            dir.path(),
            vec![view("ATIVO", "Ativo", false, false, data())],
        );
        assert!(app2.orphans().is_empty());
        // "Depois" esconde nesta sessao e nao grava nada.
        let _ = update(&mut app, Msg::PostponeOrphans);
        assert!(app.orphans_postponed);
        assert_eq!(app.orphans().len(), 1);
    }

    #[test]
    fn depois_nao_envia_comando_e_o_aviso_volta_na_reabertura() {
        let dir = tempfile::tempdir().unwrap();
        let orphan = view("ORFAO", "Orfao", true, false, data());
        let (mut app, mut rx, _tx) = app_with_data(dir.path(), vec![orphan.clone()]);
        let _ = update(&mut app, Msg::PostponeOrphans);
        assert!(app.orphans_postponed);
        assert!(drain(&mut rx).is_empty());
        // Nova abertura: estado novo, mesmo banco.
        let (app2, _rx2, _tx2) = app_with_data(dir.path(), vec![orphan]);
        assert!(!app2.orphans_postponed);
        assert_eq!(app2.orphans().len(), 1);
    }

    #[test]
    fn decidir_manter_tudo_de_removido_envia_keep_na_hora() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, mut rx, _tx) = app_with_data(
            dir.path(),
            vec![view("ORFAO", "Orfao", true, false, data())],
        );
        let _ = update(&mut app, Msg::DecideOrphan);
        assert_eq!(
            app.confirm_remove.as_ref().map(|d| d.device_id.as_str()),
            Some("ORFAO")
        );
        let _ = update(&mut app, Msg::RemoveContinue);
        assert_eq!(
            drain(&mut rx),
            vec![Command::KeepDeviceData("ORFAO".into())]
        );
        assert_eq!(app.confirm_remove, None);
        assert_eq!(app.pending_removal, None);
    }

    #[test]
    fn abre_na_pessoal_sem_misturar_o_comercial() {
        let dir = tempfile::tempdir().unwrap();
        let (app, _tx) = app_with_business(dir.path(), true, false);
        assert_eq!(app.book, Book::Personal);
        // As fixtures tem 7 lancamentos; o comercial nao entra na contagem nem na lista.
        assert_eq!(app.transactions.list.count, 7);
        assert_eq!(
            shell::transactions_count(&app),
            crate::dashboard::fixtures().alive_transactions().count()
        );
        let plain = crate::dashboard::grafite::build_grafite(
            &crate::dashboard::fixtures(),
            "2026-09-24",
            "2026-09",
            Book::Personal,
            false,
        );
        assert_eq!(app.dashboard.how_am_i, plain.how_am_i);
    }

    #[test]
    fn escolher_comercial_mostra_so_a_conta_comercial_e_volta() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _tx) = app_with_business(dir.path(), true, false);
        let _ = update(&mut app, Msg::SelectBook(Book::Business));
        assert_eq!(app.book, Book::Business);
        assert_eq!(app.dashboard.how_am_i.income.value, "R$ 900,00");
        assert_eq!(app.dashboard.how_am_i.expense.value, "R$ 0,00");
        assert_eq!(app.transactions.list.count, 1);
        assert_eq!(shell::transactions_count(&app), 1);
        assert_eq!(
            shell::titles(&app).1,
            "Padaria · somente leitura · dados do último sync"
        );
        let _ = update(&mut app, Msg::SelectBook(Book::Personal));
        assert_eq!(app.book, Book::Personal);
        assert_eq!(app.transactions.list.count, 7);
    }

    #[test]
    fn seletor_de_conta_aparece_na_analise_e_troca_os_achados() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _tx) = app_with_business(dir.path(), true, false);
        let _ = update(&mut app, Msg::SelectScreen(Screen::Analysis));
        let _ = update(&mut app, Msg::SelectBook(Book::Business));
        assert_eq!(
            app.analysis,
            crate::advisor::analyze(&app.scope, &app.today)
        );
    }

    #[test]
    fn previa_mostra_exatamente_o_render_do_envelope() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _rx, _tx) = app_with_fixtures(dir.path());
        let _ = update(&mut app, Msg::SelectScreen(Screen::Analysis));
        assert!(app.envelope_preview.is_none());
        let _ = update(&mut app, Msg::ShowEnvelope);
        let expected = crate::assistant::envelope::render(&crate::assistant::envelope::build(
            &app.analysis,
            &app.scope,
            &app.today,
            app.book,
        ));
        assert_eq!(app.envelope_preview.as_deref(), Some(expected.as_str()));
        assert_eq!(
            app.envelope_preview.as_deref(),
            Some(app.current_envelope().as_str())
        );
        assert!(
            expected.contains("R$ "),
            "o exemplo traz dinheiro no envelope"
        );
        let _ = update(&mut app, Msg::CloseEnvelope);
        assert!(app.envelope_preview.is_none());
    }

    #[test]
    fn previa_mostra_o_envelope_da_propria_conversa_e_mascara_so_na_tela() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _rx) = cloud_app(dir.path());
        // O envelope guardado na conversa (nao o de agora) e o que a previa mostra.
        let env = "Gasto R$ 1.234,56 em mercado.";
        app.snapshot.assistant.open = Some(awaiting_conv(app.book, env));
        app.hide_values = false;
        let open = awaiting_cloud_consent(&app).unwrap();
        let shown = analysis::preview_shown(&app, open);
        assert!(shown.starts_with(env), "{shown}");
        assert_eq!(open.envelope, env, "o que sai nunca e mascarado");
        app.hide_values = true;
        let open = awaiting_cloud_consent(&app).unwrap();
        let shown = analysis::preview_shown(&app, open);
        assert!(!shown.contains("1.234"), "{shown}");
        assert_eq!(open.envelope, env);
    }

    #[test]
    fn previa_mostra_o_mesmo_que_vai_no_pedido_incluindo_as_mensagens_anteriores() {
        use crate::assistant::prompt::{MAX_TURNS, Role};
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _rx) = cloud_app(dir.path());
        // Conversa respondida no modelo local e agora na nuvem: 12 pares e a pergunta pendente.
        let mut conv = awaiting_conv(app.book, "ENV DA CONVERSA");
        conv.messages.clear();
        for i in 0..12 {
            conv.messages
                .push(msg(MessageRole::User, &format!("pergunta-{i}")));
            conv.messages
                .push(msg(MessageRole::Assistant, &format!("resposta-{i}")));
        }
        conv.messages
            .push(msg(MessageRole::Error, "falha-que-nao-vai"));
        conv.messages
            .push(msg(MessageRole::User, "pergunta-pendente"));
        app.snapshot.assistant.open = Some(conv);
        let open = awaiting_cloud_consent(&app).unwrap();
        let body = analysis::preview_body(open);
        let payload = open.payload();
        // A janela corta o comeco (e avanca ate uma pergunta): nem tudo cabe.
        assert!(payload.len() > 2 && payload.len() <= 1 + MAX_TURNS * 2);
        assert!(body.starts_with("ENV DA CONVERSA"));
        // Cada turno do pedido aparece na previa, na mesma ordem e com o mesmo texto.
        let mut from = 0;
        for turn in payload.iter().skip(1) {
            let who = if turn.role == Role::Assistant {
                "Assistente"
            } else {
                "Você"
            };
            let line = format!("{who}: {}", turn.content);
            let at = body[from..].find(&line).unwrap_or_else(|| panic!("{line}"));
            from += at + line.len();
        }
        // O que a janela corta e o erro (que nunca vai ao modelo) tambem nao aparecem.
        assert!(!body.contains("pergunta-0\n") && !body.contains("pergunta-0:"));
        assert!(!body.contains("falha-que-nao-vai"));
        assert!(body.ends_with("Você: pergunta-pendente"));
        // Com mensagens anteriores a introducao deixa de falar so da pergunta de abertura.
        assert!(!analysis::PREVIEW_INTRO_EARLIER.contains("pergunta de abertura"));
    }

    #[test]
    fn previa_abre_em_dialogo_ao_conversar_na_nuvem_e_mostra_o_payload() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, mut rx) = cloud_app(dir.path());
        let _ = update(&mut app, Msg::StartConversation);
        let _ = drain(&mut rx);
        assert!(app.consent_preview.is_none());
        // O snapshot com a conversa nova esperando aprovacao abre a previa.
        let snap = {
            let mut s = app.snapshot.clone();
            s.assistant.open = Some(awaiting_conv(app.book, "ENV DA CONVERSA"));
            Msg::Snapshot(Box::new(s))
        };
        let _ = update(&mut app, snap);
        assert_eq!(app.consent_preview.as_deref(), Some("C1"));
        let open = analysis::shown_consent(&app).expect("previa aberta");
        // O texto do dialogo e o do payload (a mesma montagem do envio).
        let body = analysis::preview_body(open);
        for turn in open.payload().iter().skip(1) {
            assert!(body.contains(&turn.content), "{}", turn.content);
        }
        assert!(body.starts_with("ENV DA CONVERSA"));
        // "Cancelar": a abertura recem-criada (nada saiu) some e a previa fecha.
        let _ = update(&mut app, Msg::CancelPreview);
        assert!(app.consent_preview.is_none());
        assert_eq!(
            drain(&mut rx),
            vec![Command::Assistant(AssistantCommand::Delete("C1".into()))]
        );
    }

    #[test]
    fn conversa_reaberta_esperando_aprovacao_nao_abre_a_previa_sozinha() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, mut rx) = cloud_app(dir.path());
        let snap = {
            let mut s = app.snapshot.clone();
            s.assistant.open = Some(awaiting_conv(app.book, "ENV"));
            Msg::Snapshot(Box::new(s))
        };
        let _ = update(&mut app, snap);
        assert!(app.consent_preview.is_none());
        assert!(analysis::shown_consent(&app).is_none());
        // O pe da conversa leva a ela.
        let _ = update(&mut app, Msg::ShowCloudPreview);
        assert_eq!(app.consent_preview.as_deref(), Some("C1"));
        let _ = update(&mut app, Msg::ApproveCloudSend);
        assert!(app.consent_preview.is_none());
        assert_eq!(
            drain(&mut rx),
            vec![Command::Assistant(AssistantCommand::ApproveCloudSend(
                "C1".into()
            ))]
        );
    }

    #[test]
    fn conectar_um_celular_nao_aparece_com_o_hub_em_falha() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, mut rx, _tx) = app_with(
            running_with(vec![phone("D1", "Pixel 7")]),
            dir.path().to_path_buf(),
        );
        let _ = update(&mut app, Msg::OpenConnectDialog);
        assert!(connect::dialog_open(&app));
        let _ = drain(&mut rx);
        // O hub cai com o dialogo aberto: ele fecha e o codigo e cancelado.
        let mut failed = running_with(vec![phone("D1", "Pixel 7")]);
        failed.status = Status::Failed("porta ocupada".into());
        let _ = update(&mut app, Msg::Snapshot(Box::new(failed)));
        assert_eq!(app.connect, None);
        assert!(drain(&mut rx).contains(&Command::CancelPairingToken));
        assert!(!connect::dialog_open(&app));
        // Pedir de novo (bandeja, estado vazio) leva a Aparelhos, com o card de falha, sem fluxo.
        let _ = update(&mut app, Msg::OpenConnectDialog);
        assert_eq!(app.screen, Screen::Connection);
        assert_eq!(app.connect, None);
        // Mesmo com um fluxo modal sobrando, o dialogo nao monta por cima da falha.
        app.connect = Some(ConnectFlow::new(true));
        assert!(!connect::dialog_open(&app));
        assert!(!app.any_dialog_open());
    }

    #[test]
    fn com_bandeja_fechar_fecha_a_janela_e_nao_desliga() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _fake, mut rx) = with_tray(dir.path());
        let id = app.window.unwrap();
        let effects = update(&mut app, Msg::CloseRequested);
        assert!(matches!(effects.as_slice(), [Effect::CloseWindow]));
        assert!(!app.closing);
        assert!(
            rx.try_recv().is_err(),
            "nenhum comando, muito menos Shutdown"
        );
        // A janela so some quando o toolkit confirma o fechamento.
        assert_eq!(app.window, Some(id));
        let _ = update(&mut app, Msg::WindowClosed(WindowId(99)));
        assert_eq!(app.window, Some(id), "outra janela nao e a nossa");
        app.maximized = true;
        app.window_size = Size::new(800.0, 600.0);
        let _ = update(&mut app, Msg::WindowClosed(id));
        assert_eq!(app.window, None);
        assert!(!app.maximized);
        assert_eq!(app.window_size, INITIAL_SIZE);
    }

    #[test]
    fn com_bandeja_fechar_envia_a_remocao_pendente_sem_shutdown() {
        let dir = tempfile::tempdir().unwrap();
        let fake = Rc::new(Fake::with_tray());
        let (mut app, mut rx, _tx) = app_with_desktop(
            Snapshot {
                devices: vec![view("D1", "Pixel 7", false, false, data())],
                ..Snapshot::default()
            },
            dir.path().to_path_buf(),
            fake,
        );
        app.window = Some(WindowId(1));
        let _ = update(&mut app, Msg::AskRemove("D1".into()));
        let _ = update(&mut app, Msg::ConfirmRemove);
        assert!(app.pending_removal.is_some());
        let effects = update(&mut app, Msg::CloseRequested);
        assert!(!effects.iter().any(|e| matches!(e, Effect::Exit)));
        assert!(matches!(
            rx.try_recv(),
            Ok(Command::RemoveDevice { device_id, .. }) if device_id == "D1"
        ));
        assert!(rx.try_recv().is_err());
        assert_eq!(app.pending_removal, None);
        assert!(!app.closing);
    }

    #[test]
    fn com_bandeja_fechar_zera_previa_envelope_e_remocao() {
        let dir = tempfile::tempdir().unwrap();
        let fake = Rc::new(Fake::with_tray());
        let (mut app, _rx, _tx) = app_with_desktop(
            Snapshot {
                devices: vec![view("D1", "Pixel 7", false, false, data())],
                ..Snapshot::default()
            },
            dir.path().to_path_buf(),
            fake,
        );
        app.window = Some(WindowId(1));
        let _ = update(&mut app, Msg::AskRemove("D1".into()));
        let _ = update(&mut app, Msg::ShowEnvelope);
        app.preview_after = Some(Some("C1".into()));
        assert!(app.confirm_remove.is_some());
        assert!(app.envelope_preview.is_some());
        let _ = update(&mut app, Msg::CloseRequested);
        assert!(!app.closing);
        assert!(app.confirm_remove.is_none());
        assert!(app.envelope_preview.is_none());
        assert!(app.preview_after.is_none());
        assert!(!app.any_dialog_open());
    }

    // --- o contrato de efeitos que o executor de cada toolkit consome ---

    #[test]
    fn abrir_sem_janela_pede_uma_e_com_janela_pede_foco() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _fake, _rx) = with_tray(dir.path());
        app.window = None;
        let effects = update(&mut app, Msg::Desktop(DesktopEvent::OpenWindow));
        assert!(matches!(effects.as_slice(), [Effect::OpenWindow]));
        app.window = Some(WindowId(1));
        let effects = update(&mut app, Msg::Desktop(DesktopEvent::OpenWindow));
        assert!(matches!(effects.as_slice(), [Effect::FocusWindow]));
    }

    #[test]
    fn conectar_pela_bandeja_com_dialogo_aberto_so_pede_a_janela() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _fake, _rx) = with_tray(dir.path());
        app.screen = Screen::Analysis;
        app.envelope_preview = Some("envelope".into());
        assert!(app.any_dialog_open());
        app.window = None;
        let effects = update(&mut app, Msg::Desktop(DesktopEvent::ConnectPhone));
        assert!(matches!(effects.as_slice(), [Effect::OpenWindow]));
        assert_eq!(app.screen, Screen::Analysis, "a tela por baixo nao muda");
        assert!(app.connect.is_none());
        assert!(app.envelope_preview.is_some(), "o dialogo continua");
        // Com a janela aberta so traz o foco.
        app.window = Some(WindowId(1));
        let effects = update(&mut app, Msg::Desktop(DesktopEvent::ConnectPhone));
        assert!(matches!(effects.as_slice(), [Effect::FocusWindow]));
        assert_eq!(app.screen, Screen::Analysis);
        assert!(app.connect.is_none());
    }

    #[test]
    fn conectar_so_troca_de_tela_e_cancela_o_codigo_ao_sair() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, mut rx, _tx) = app_with_two_people(dir.path());
        app.screen = Screen::Dashboard;
        let _ = update(&mut app, Msg::ConnectPhone);
        assert_eq!(app.screen, Screen::Connection);
        assert!(app.connect.is_none());
        // Codigo visto na tela: sair dela o cancela uma vez.
        app.pairing_seen = true;
        let _ = drain(&mut rx);
        let _ = update(&mut app, Msg::SelectScreen(Screen::Dashboard));
        assert!(!app.pairing_seen);
        assert_eq!(drain(&mut rx), vec![Command::CancelPairingToken]);
        let _ = update(&mut app, Msg::SelectScreen(Screen::Reserves));
        assert!(drain(&mut rx).is_empty());
    }

    fn pairing_snapshot(devices: Vec<DeviceView>) -> Snapshot {
        Snapshot {
            pairing: Some(crate::hub::snapshot::PairingView {
                token: "483921".into(),
                display: "483 921".into(),
                expires_at: std::time::SystemTime::now() + Duration::from_secs(270),
                qr_url: "http://192.168.0.12:7778/p/483921".into(),
            }),
            ..running_with(devices)
        }
    }

    #[test]
    fn ver_como_so_guarda_o_sistema_sem_abrir_dialogo_nem_cancelar_o_codigo() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, mut rx, _tx) = app_with(
            running_with(vec![phone("D1", "Pixel 7")]),
            dir.path().to_path_buf(),
        );
        app.screen = Screen::Connection;
        let _ = update(&mut app, Msg::ConnectOs(PhoneOs::Iphone));
        assert_eq!(app.cert_os, PhoneOs::Iphone);
        let _ = update(&mut app, Msg::ToggleCertMenu);
        assert!(app.cert_menu_open);
        let _ = update(&mut app, Msg::CloseCertMenu);
        assert!(!app.cert_menu_open);
        let _ = update(&mut app, Msg::ToggleCertMenu);
        let _ = update(&mut app, Msg::ConnectOs(PhoneOs::Iphone));
        assert!(!app.cert_menu_open, "escolher fecha");
        assert!(app.connect.is_none(), "nenhum fluxo nasce do seletor");
        assert!(!app.any_dialog_open(), "os atalhos seguem valendo");
        assert!(drain(&mut rx).is_empty(), "nada de cancelar o codigo");
        // Sem aparelho nenhum o fluxo em tela invisivel tambem nao nasce.
        let (mut app, _rx, _tx) = app_with(running_with(vec![]), dir.path().to_path_buf());
        app.screen = Screen::Connection;
        let _ = update(&mut app, Msg::ConnectOs(PhoneOs::Android));
        assert!(app.connect.is_none());
    }

    #[test]
    fn snapshot_com_codigo_na_tela_marca_a_visita_e_guarda_o_qr_uma_vez() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, mut rx, _tx) = app_with(
            running_with(vec![phone("D1", "Pixel 7")]),
            dir.path().to_path_buf(),
        );
        app.screen = Screen::Connection;
        assert!(!app.pairing_seen);
        let _ = update(
            &mut app,
            Msg::Snapshot(Box::new(pairing_snapshot(vec![phone("D1", "Pixel 7")]))),
        );
        assert!(app.pairing_seen);
        assert_eq!(app.pairing_last.as_deref(), Some("483 921"));
        assert_eq!(
            app.qr_cache.as_ref().map(|(t, _)| t.as_str()),
            Some("483921")
        );
        // Sair cancela uma vez e zera tudo.
        let _ = drain(&mut rx);
        let _ = update(&mut app, Msg::SelectScreen(Screen::Dashboard));
        assert_eq!(drain(&mut rx), vec![Command::CancelPairingToken]);
        assert!(!app.pairing_seen && app.pairing_last.is_none() && app.qr_cache.is_none());
    }

    #[test]
    fn gerar_e_sair_antes_do_snapshot_ainda_cancela_o_codigo() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, mut rx, _tx) = app_with_two_people(dir.path());
        app.screen = Screen::Connection;
        let _ = drain(&mut rx);
        let _ = update(&mut app, Msg::IssueToken);
        assert!(app.pairing_seen, "o pedido ja marca a visita");
        let _ = update(&mut app, Msg::SelectScreen(Screen::Dashboard));
        assert_eq!(
            drain(&mut rx),
            vec![Command::IssuePairingToken, Command::CancelPairingToken]
        );
        assert!(!app.pairing_seen);
    }

    #[test]
    fn aparelho_novo_com_o_codigo_na_tela_mostra_o_aviso_e_zera_a_visita() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, mut rx, _tx) = app_with(
            running_with(vec![phone("D1", "Pixel 7")]),
            dir.path().to_path_buf(),
        );
        app.screen = Screen::Connection;
        let _ = update(
            &mut app,
            Msg::Snapshot(Box::new(pairing_snapshot(vec![phone("D1", "Pixel 7")]))),
        );
        let _ = drain(&mut rx);
        let snap = running_with(vec![phone("D1", "Pixel 7"), phone("D2", "Pixel da Ana")]);
        let _ = update(&mut app, Msg::Snapshot(Box::new(snap)));
        assert_eq!(
            app.notice.as_ref().map(|(text, _)| text.as_str()),
            Some("Pixel da Ana conectado")
        );
        assert!(!app.pairing_seen);
        assert!(app.pairing_last.is_none());
        assert!(drain(&mut rx).contains(&Command::CancelPairingToken));
    }

    #[test]
    fn conectar_pela_bandeja_pede_a_janela_e_leva_a_tela_conexao() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _fake, _rx) = with_tray(dir.path());
        app.window = None;
        app.screen = Screen::Dashboard;
        let effects = update(&mut app, Msg::Desktop(DesktopEvent::ConnectPhone));
        assert_eq!(
            count_effects(&effects, |e| matches!(e, Effect::OpenWindow)),
            1
        );
        assert_eq!(
            count_effects(&effects, |e| matches!(e, Effect::FocusWindow)),
            0
        );
        assert_eq!(app.screen, Screen::Connection);
        assert!(app.connect.is_none(), "a bandeja so leva a tela Conexao");
        // Com a janela aberta: so o foco, e o fluxo nao recomeca.
        app.window = Some(WindowId(1));
        let effects = update(&mut app, Msg::Desktop(DesktopEvent::ConnectPhone));
        assert_eq!(
            count_effects(&effects, |e| matches!(e, Effect::OpenWindow)),
            0
        );
        assert_eq!(
            count_effects(&effects, |e| matches!(e, Effect::FocusWindow)),
            1
        );
        assert_eq!(app.screen, Screen::Connection);
        assert!(app.connect.is_none(), "a bandeja so leva a tela Conexao");
    }

    #[test]
    fn falha_do_nucleo_pede_a_janela_so_na_transicao_para_failed() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _fake, _rx) = with_tray(dir.path());
        let opens =
            |effects: &[Effect]| count_effects(effects, |e| matches!(e, Effect::OpenWindow));
        let failed = || {
            Msg::Snapshot(Box::new(Snapshot {
                status: Status::Failed("porta ocupada".into()),
                ..Snapshot::default()
            }))
        };
        let running = || {
            Msg::Snapshot(Box::new(Snapshot {
                status: Status::Running,
                ..Snapshot::default()
            }))
        };
        // Com janela, a transicao nao pede outra.
        assert!(app.window.is_some());
        assert_eq!(opens(&update(&mut app, failed())), 0);
        let _ = update(&mut app, running());
        // Sem janela, a transicao pede uma ("falha silenciosa no login e o pior resultado").
        app.window = None;
        assert_eq!(opens(&update(&mut app, failed())), 1);
        // A pessoa viu o erro e fechou: outro snapshot ainda `Failed` nao reabre.
        app.window = None;
        assert_eq!(opens(&update(&mut app, failed())), 0);
        // Desligando: nao reabre.
        let _ = update(&mut app, running());
        app.closing = true;
        assert_eq!(opens(&update(&mut app, failed())), 0);
    }

    fn status_msg(status: Status) -> Msg {
        Msg::Snapshot(Box::new(Snapshot {
            status,
            ..Snapshot::default()
        }))
    }

    #[test]
    fn falha_de_boot_vale_ate_o_hub_subir_e_sobrevive_ao_tentar_de_novo() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _fake, _rx) = with_tray(dir.path());
        assert!(!app.boot_failed());
        let _ = update(
            &mut app,
            status_msg(Status::Failed("Porta 47790 em uso".into())),
        );
        assert!(app.boot_failed());
        assert!(app.boot_cause().starts_with("A porta 47790 já está em uso"));
        // "Tentar de novo": Starting nao troca de janela nem apaga a causa.
        let effects = update(&mut app, status_msg(Status::Starting));
        assert!(app.boot_failed());
        assert!(!effects.iter().any(|e| matches!(e, Effect::OpenWindow)));
        // Subiu: sai da janela de erro e pede a principal (o efeito troca a janela).
        let effects = update(&mut app, status_msg(Status::Running));
        assert!(!app.boot_failed());
        assert_eq!(
            count_effects(&effects, |e| matches!(e, Effect::OpenWindow)),
            1
        );
        // Depois de ter subido, outra falha ("Ligar hub") nao e falha de boot.
        let _ = update(
            &mut app,
            status_msg(Status::Failed("Porta 1 em uso".into())),
        );
        assert!(!app.boot_failed());
    }

    #[test]
    fn falha_antes_da_ui_nascer_ja_e_falha_de_boot() {
        let dir = tempfile::tempdir().unwrap();
        let snap = Snapshot {
            status: Status::Failed("Porta 7777 em uso".into()),
            ..Snapshot::default()
        };
        let (app, _rx, _tx) =
            app_with_desktop(snap, dir.path().to_path_buf(), Rc::new(Fake::with_tray()));
        assert!(app.boot_failed());
    }

    #[test]
    fn eventos_do_menu_mandam_os_comandos_equivalentes() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, fake, mut rx) = with_tray(dir.path());
        let _ = update(&mut app, Msg::Desktop(DesktopEvent::StopServer));
        let _ = update(&mut app, Msg::Desktop(DesktopEvent::StartServer));
        assert_eq!(drain(&mut rx), [Command::StopServer, Command::StartServer]);
        fake.autostart.set(Some(false));
        let _ = update(&mut app, Msg::Desktop(DesktopEvent::ToggleAutostart));
        assert_eq!(fake.autostart.get(), Some(true));
        let _ = update(&mut app, Msg::Desktop(DesktopEvent::ToggleAutostart));
        assert_eq!(fake.autostart.get(), Some(false));
    }

    #[test]
    fn alternar_autostart_recusado_reenvia_o_menu_com_a_marca_do_sistema() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, fake, _rx) = with_tray(dir.path());
        fake.autostart.set(Some(false));
        fake.fail_autostart.set(true);
        let before = fake.menus.borrow().len();
        let _ = update(&mut app, Msg::Desktop(DesktopEvent::ToggleAutostart));
        let menus = fake.menus.borrow();
        assert_eq!(menus.len(), before + 1, "menu reenviado apesar da falha");
        let last = menus.last().unwrap();
        let checked = last.iter().find_map(|e| match e {
            crate::desktop::tray::MenuEntry::Item {
                id: crate::desktop::tray::MENU_AUTOSTART,
                checked,
                ..
            } => Some(*checked),
            _ => None,
        });
        assert_eq!(checked, Some(Some(false)));
    }

    #[test]
    fn menu_da_bandeja_e_refeito_so_quando_os_itens_mudam() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, fake, _rx) = with_tray(dir.path());
        let before = fake.menus.borrow().len();
        let _ = update(&mut app, status_msg(Status::Running));
        let _ = update(&mut app, status_msg(Status::Running));
        let after_running = fake.menus.borrow().len();
        assert!(after_running <= before + 1);
        let _ = update(&mut app, status_msg(Status::Off));
        assert_eq!(fake.menus.borrow().len(), after_running + 1);
        let last = fake.menus.borrow().last().cloned().unwrap();
        assert!(last.iter().any(|e| matches!(
            e,
            crate::desktop::tray::MenuEntry::Item { label, .. } if label == "Ligar hub"
        )));
    }

    fn save_prefs_of(effects: &[Effect]) -> Vec<UiPrefs> {
        effects
            .iter()
            .filter_map(|e| match e {
                Effect::SavePrefs(p) => Some(p.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn alternar_ocultar_pede_a_gravacao_e_refaz_o_dashboard() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _rx, _tx) = app_with_fixtures(dir.path());
        assert!(!app.hide_values);
        assert!(!app.dashboard.hidden);
        assert_eq!(app.dashboard.header.hide_toggle, "Ocultar valores");
        let shown = format!("{:?}", app.dashboard.how_am_i);
        assert!(shown.contains("R$ "), "{shown}");
        assert_eq!(app.transactions.list.income_label, "+R$ 6.500,00");
        assert_eq!(app.transactions.synced_devices, 1);
        let shown_transactions = app.transactions.clone();
        let base = app.prefs();

        // O olho vale so na sessao: nao grava.
        let effects = update(&mut app, Msg::ToggleHideValues);
        assert!(save_prefs_of(&effects).is_empty());
        assert!(app.hide_values);
        assert!(!app.hide_on_open);
        assert!(app.dashboard.hidden);
        assert_eq!(app.dashboard.header.hide_toggle, "Mostrar valores");
        assert_eq!(app.dashboard.month, app.month());
        let hidden = format!("{:?}", app.dashboard.how_am_i);
        assert!(hidden.contains("•••"), "{hidden}");
        assert_eq!(app.screen, Screen::Dashboard);
        assert_eq!(leaks(&format!("{:#?}", app.transactions)), None);
        assert_eq!(app.transactions.list.income_label, MASK);
        assert_eq!(app.transactions.synced_devices, 1);
        assert_eq!(app.transactions.list.count, shown_transactions.list.count);

        // Trocar o tema leva a escolha junto (a gravacao e do arquivo inteiro).
        let effects = update(&mut app, Msg::SetTheme(ThemeMode::Light));
        assert_eq!(
            save_prefs_of(&effects),
            vec![UiPrefs {
                theme: ThemeMode::Light,
                ..base.clone()
            }]
        );

        // O interruptor de Ajustes e o que grava.
        let effects = update(&mut app, Msg::SetHideOnOpen(true));
        assert_eq!(
            save_prefs_of(&effects),
            vec![UiPrefs {
                theme: ThemeMode::Light,
                hide_values: true,
                ..base.clone()
            }]
        );
        assert!(save_prefs_of(&update(&mut app, Msg::SetHideOnOpen(true))).is_empty());
        let effects = update(&mut app, Msg::ToggleHideValues);
        assert!(save_prefs_of(&effects).is_empty());
        assert!(!app.dashboard.hidden);
        assert_eq!(app.transactions, shown_transactions);
    }

    #[test]
    fn abrir_pasta_pede_a_pasta_do_snapshot() {
        use crate::ui_model::settings::FolderTarget;
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _rx, _tx) = app_with_fixtures(dir.path());
        let effects = update(&mut app, Msg::OpenFolder(FolderTarget::Logs));
        match effects.as_slice() {
            [Effect::OpenFolder(p)] => {
                assert_eq!(p, &config::logs_dir(&app.snapshot.data_dir));
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn reduzir_movimento_pede_a_gravacao_e_sobrevive_a_outra_preferencia() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _rx, _tx) = app_with_fixtures(dir.path());
        let base = app.prefs();
        let effects = update(&mut app, Msg::ToggleReduceMotion);
        assert!(app.motion.reduce());
        assert_eq!(
            save_prefs_of(&effects),
            vec![UiPrefs {
                reduce_motion: true,
                ..base.clone()
            }]
        );
        let _ = update(&mut app, Msg::ShowEnvelope);
        assert!(!app.motion.animating(), "sem animacao com a opcao ligada");
        assert_eq!(app.motion.scrim(), 1.0);
        // A gravacao e do arquivo inteiro: trocar o olho nao apaga a escolha.
        let effects = update(&mut app, Msg::SetHideOnOpen(true));
        assert_eq!(
            save_prefs_of(&effects),
            vec![UiPrefs {
                reduce_motion: true,
                hide_values: true,
                ..base.clone()
            }]
        );
        let effects = update(&mut app, Msg::ToggleReduceMotion);
        assert_eq!(
            save_prefs_of(&effects),
            vec![UiPrefs {
                reduce_motion: false,
                hide_values: true,
                ..base
            }]
        );
    }

    #[test]
    fn trocar_o_tema_preserva_a_preferencia_de_autostart_nos_efeitos() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, fake, _rx) = with_tray(dir.path());
        fake.autostart.set(Some(true));
        app.autostart = Some(true);
        let base = app.prefs();
        let effects = update(&mut app, Msg::SetAutostart(false));
        assert_eq!(
            save_prefs_of(&effects),
            vec![UiPrefs {
                autostart: Some(false),
                ..base.clone()
            }]
        );
        let effects = update(&mut app, Msg::SetTheme(ThemeMode::Light));
        assert_eq!(
            save_prefs_of(&effects),
            vec![UiPrefs {
                theme: ThemeMode::Light,
                autostart: Some(false),
                ..base
            }]
        );
    }

    #[test]
    fn ligar_iniciar_com_o_windows_pede_a_gravacao_no_sistema_e_no_ui_json() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, fake, _rx) = with_tray(dir.path());
        assert_eq!(app.autostart, Some(false));
        let base = app.prefs();
        let effects = update(&mut app, Msg::SetAutostart(true));
        assert_eq!(fake.autostart.get(), Some(true));
        assert_eq!(app.autostart, Some(true));
        assert_eq!(app.autostart_pref, Some(true));
        assert!(!app.autostart_failed);
        assert_eq!(
            save_prefs_of(&effects),
            vec![UiPrefs {
                autostart: Some(true),
                ..base
            }]
        );
    }

    #[test]
    fn tema_sistema_segue_o_sistema_no_modelo_e_so_a_escolha_grava() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, fake, _rx) = with_tray(dir.path());
        fake.system_dark.set(Some(false));
        let effects = update(&mut app, Msg::SetTheme(ThemeMode::System));
        assert_eq!(app.theme, ThemeMode::System);
        // Escolher "Sistema" le o sistema na hora: claro, sem esperar o tique.
        assert!(!app.system_dark);
        assert_eq!(save_prefs_of(&effects).len(), 1);
        assert_eq!(save_prefs_of(&effects)[0].theme, ThemeMode::System);

        // O sistema vai para o escuro: o tique percebe (caminho do Windows), sem gravar.
        fake.system_dark.set(Some(true));
        let effects = update(&mut app, Msg::Tick);
        assert!(app.system_dark);
        assert!(save_prefs_of(&effects).is_empty());
        // Com o registro respondendo, o aviso do toolkit e ignorado: ele chega velho no Windows.
        let _ = update(&mut app, Msg::SystemTheme(false));
        assert!(app.system_dark);
        // Sem registro (Linux), o aviso do toolkit troca.
        fake.system_dark.set(None);
        let effects = update(&mut app, Msg::SystemTheme(false));
        assert!(!app.system_dark);
        assert!(save_prefs_of(&effects).is_empty());
        // Sem registro e sem aviso, o tique nao mexe.
        let _ = update(&mut app, Msg::Tick);
        assert!(!app.system_dark);
        assert_eq!(app.theme, ThemeMode::System);
    }

    #[test]
    fn tema_fixo_ignora_o_sistema() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, fake, _rx) = with_tray(dir.path());
        fake.system_dark.set(Some(false));
        assert_eq!(app.theme, ThemeMode::Dark);
        let was_dark = app.system_dark;
        let _ = update(&mut app, Msg::Tick);
        assert_eq!(app.system_dark, was_dark, "o tique nao le o sistema");
        fake.system_dark.set(None);
        let _ = update(&mut app, Msg::SystemTheme(!was_dark));
        assert_eq!(app.theme, ThemeMode::Dark);
        // Voltar a "Sistema" usa o que o sistema disse por ultimo.
        fake.system_dark.set(Some(false));
        let _ = update(&mut app, Msg::SetTheme(ThemeMode::System));
        assert_eq!(app.theme, ThemeMode::System);
        assert!(!app.system_dark);
    }

    // ---- Analise: perguntar sobre um achado e filtro ----

    fn finding_for_test(title: &str) -> crate::advisor::Finding {
        crate::advisor::Finding {
            kind: crate::advisor::FindingKind::Pace,
            severity: crate::advisor::Severity::Alert,
            title: title.into(),
            detail: String::new(),
            action: None,
            figures: Vec::new(),
            impact_minor: 0,
        }
    }

    #[test]
    fn perguntar_sobre_achado_com_assistente_local_pede_conversa_e_deixa_a_pergunta_pronta() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, mut rx) = assistant_app(dir.path(), local_settings(Some("m")));
        app.analysis.findings = vec![finding_for_test("Primeiro"), finding_for_test("Segundo")];
        app.analysis_tab = AnalysisTab::Findings;
        let _ = update(&mut app, Msg::AskAboutFinding(1));
        let sent = drain(&mut rx);
        assert!(
            sent.iter().any(|c| matches!(
                c,
                Command::Assistant(AssistantCommand::NewConversation { .. })
            )),
            "a conversa nova e pedida: {sent:?}"
        );
        assert_eq!(
            app.chat_input,
            analysis::ask_question(&app.analysis.findings[1])
        );
        assert_eq!(app.analysis_tab, AnalysisTab::Chat);
        assert!(app.assistant_setup.is_none());
    }

    #[test]
    fn perguntar_sobre_achado_com_assistente_desligado_abre_a_configuracao() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, mut rx) = assistant_app(dir.path(), Settings::default());
        app.analysis.findings = vec![finding_for_test("Primeiro")];
        let _ = update(&mut app, Msg::AskAboutFinding(0));
        assert!(app.assistant_setup.is_some());
        assert!(app.chat_input.is_empty());
        assert!(drain(&mut rx).is_empty());
    }

    #[test]
    fn perguntar_sobre_indice_fora_da_lista_nao_muda_nada() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, mut rx) = assistant_app(dir.path(), local_settings(Some("m")));
        app.analysis.findings = vec![finding_for_test("Primeiro")];
        app.analysis_tab = AnalysisTab::Findings;
        let effects = update(&mut app, Msg::AskAboutFinding(5));
        assert!(effects.is_empty());
        assert!(drain(&mut rx).is_empty());
        assert!(app.chat_input.is_empty());
        assert_eq!(app.analysis_tab, AnalysisTab::Findings);
        assert!(app.assistant_setup.is_none());
    }

    #[test]
    fn filtro_de_achados_sobrevive_ao_rebuild_e_a_hora_do_calculo_fica_marcada() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _rx, _tx) = app_with_fixtures(dir.path());
        let only = analysis::FindingFilter::Only(crate::advisor::Severity::Attention);
        let _ = update(&mut app, Msg::SetFindingFilter(only));
        app.analysis_at = None;
        app.rebuild();
        assert_eq!(app.finding_filter, only);
        assert!(app.analysis_at.is_some());
    }
}
