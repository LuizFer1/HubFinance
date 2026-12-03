# CLAUDE.md — HubFinance

Hub de sync do HomeFinance: programa desktop em Rust (GPUI) que roda no computador do
usuário, guarda a versão mais recente de cada linha que os celulares enviam e devolve a cada um
o que ele ainda não viu. Chame de **hub**, nunca de servidor.

A documentação (arquitetura, specs, planos) fica em `D:\Projetos Pessoais\HomeFinance\docs\desktop\`,
fora deste repositório. Leia `ARCHITECTURE.md` antes de tocar em `src/`.

## Comandos

`cargo run` · `cargo test` · `cargo clippy --all-targets -- -D warnings` · `cargo fmt --check`.
`RUST_LOG=debug cargo run` para log detalhado; o log vai para o console **e** para
`<data_dir>/logs/hub.AAAA-MM-DD.log` (7 arquivos, rotação diária). Nunca logar chave, hash,
token de pareamento nem linha inteira — a atividade da janela é espelhada no arquivo.
`HUBFINANCE_DATA_DIR=<dir>` muda o diretório de dados (padrão: `%LOCALAPPDATA%\HubFinance\data`).
`--autostart` é como o Windows abre o hub (valor `Run`): só o ícone na bandeja, sem janela; sai
na hora se a opção "Iniciar com o Windows" estiver desligada. `cargo run` nunca registra o
autostart sozinho (build debug ou `HUBFINANCE_DATA_DIR` definido contam como desenvolvimento);
**nunca rode um build release de `target\` sem `HUBFINANCE_DATA_DIR`**: ele gravaria
`target\release\hub_finance.exe` no `Run` da máquina.

`scripts/freeze-inter.sh` e `scripts/oklch.py` são geração offline (fontes com `tnum` congelado
e tabela de cores); o resultado é commitado e `assets/fonts` é vendorizado com as licenças. O
binário nunca baixa nada. `scripts/e2e.sh` e `scripts/seed-dashboard.sh <ip> <token>` falam
com um hub de verdade por curl.

## Restrições de produto (inegociáveis)

- O hub **nunca edita dado**: toda mutação nasce num celular; o hub só aplica LWW por linha.
  **Única exceção:** ao desconectar um aparelho (ou decidir sobre um já removido), a pedido
  explícito do usuário, o hub grava *tombstones* das áreas que ele escolheu (metas,
  transferências, reservas, recorrências; `store/erase.rs`). O tombstone tem HLC derivado da
  própria linha (`protocol::hlc::tombstone_after`, sem relógio de parede), `origin` = id do hub
  (`meta.hub_device_id`) e `seq` novo; nunca `DELETE`, nunca categorias, formas de pagamento nem
  perfil, nunca por conta própria. O critério de "linha do aparelho" é **provisório, não
  confirmado pelo dono**, e vive numa função só (`owned_by`).
- **Nada fora da LAN.** Nenhuma dependência que telefone para casa, nenhum relay. Abrir o
  navegador numa URL fixa é ação do usuário executada pelo sistema. A bandeja, o mutex de
  instância única e a chave `Run` são Win32 local. O sync continua só na LAN.
  **Duas exceções: o assistente de análise e a atualização automática.**
  **Atualização automática** (spec 2026-11-28, seção 10): o módulo `update/` consulta a API de
  releases e baixa o instalador do GitHub, só no destino fixo de `config.rs`, e só com a opção
  "Atualizar automaticamente" ligada (padrão `config::AUTO_UPDATE_DEFAULT`) ou quando o usuário
  aperta "Procurar agora". O instalador só roda depois de conferida a assinatura ed25519 contra
  a chave pública embutida (`assets/update.pub`). Em desenvolvimento a consulta automática
  nunca roda.
  **Assistente de análise** (spec 2026-11-25). É o usuário quem decide ligar ou
  não a nuvem: ela vem desligada e só envia algo depois que ele liga o interruptor e informa a
  própria chave do OpenRouter. O que sai é o envelope de achados e agregados
  (`assistant::envelope::render`), visto na prévia antes do primeiro envio de cada conversa —
  nunca lançamentos individuais, descrições, nomes de pessoa, de aparelho ou de forma de
  pagamento, nem datas exatas. O destino é `config::OPENROUTER_BASE_URL`, fixo. O modelo local
  só fala com loopback (`assistant::destination`) e não conta como saída da máquina.
- **Opcional.** App com sync desligado é completo; hub desligado não degrada nenhum celular.
- **Uma regra para todas as tabelas.** Linhas são JSON opaco; tabela ou campo novo no celular
  sincroniza sem código novo aqui.

## Invariantes

- HLC tem largura fixa (`millis(13)-counter(4 hex)-deviceId(26)`); comparação de string é a
  comparação semântica. Nunca parseie para comparar.
- `id` são 26 caracteres Crockford — **não** ULID estrito: ids determinísticos do app usam o
  alfabeto inteiro na primeira posição.
- A escrita do hub (apagar dados de aparelho) é uma transação `BEGIN IMMEDIATE` que revoga e
  apaga juntos e é idempotente; a contagem do modal e a escrita saem do mesmo plano
  (`store/erase.rs::plan`), para o número mostrado ser o número apagado.
- `seq` só é atribuído a linha aceita, dentro da transação do lote, e só cresce.
- `dirty` é removido ao armazenar e nunca devolvido.
- `epoch` nasce com o banco e só muda se o banco for apagado.
- A chave do aparelho nunca é gravada: só `sha256` hex.
- Linha fora do contrato de campos é ignorada e contada no dashboard; nunca derruba sync nem
  janela.
- Fechar a janela não desliga o hub quando há bandeja (Windows); só "Sair" no menu do
  ícone ("Desligar hub"/"Ligar hub" param e sobem só o servidor; o processo segue vivo). Sem
  bandeja (Linux/macOS, ou bandeja que não subiu) fechar desliga. A remoção pendente
  ("Desfazer") sai antes de fechar a janela e antes do `Shutdown`. Para sair, o processo só
  encerra por `cx.quit()`, disparado pelo `Effect::Exit` (`gui/effects.rs`); nunca saia por
  outro caminho (`process::exit`, fechar a última janela): sem janela o laço do GPUI segue vivo
  de propósito, e a bandeja só some se o `Effect::Exit` rodar.
- A versão é uma só: `version` do `Cargo.toml` (`config::VERSION`); a tag é `v<versão>` e
  `release.yml` falha se diferirem. Toda release tem seção no `CHANGELOG.md`.

## Layering

`protocol/` é puro (sem rusqlite, axum, tokio, gpui). `store/` é o único módulo com rusqlite;
`server/` o único com axum; `gui/` o único com gpui, gpui-component e gpui_platform (spec
2026-11-28). `ui_model/` é puro (estado `App`, `Msg`, `Effect` e `update`, sem toolkit): a `gui/`
só lê o `App` e manda `Msg`; os `Effect` são executados em `gui/effects.rs`. `dashboard/` é puro
(sem rusqlite, axum, tokio, gpui): contrato de campos, dataset e agregações; a UI deriva as telas
dele. `advisor/` é puro como `dashboard/` (lê só `dashboard/`). `assistant/` é o único módulo além
de `store/` com rusqlite, e só abre o `assistant.db` (nunca o banco de sync; `store/` nunca abre o
dele). `assistant/` e `update/` são os únicos com `ureq`; `update/release.rs` é puro e sem
`use crate::`, incluído pelos exemplos.
`gui/` comanda o assistente só por `Command::Assistant` e lê o estado só de `Snapshot.assistant`;
pode usar os tipos e as funções puras de `assistant/` (envelope, prompt, settings, view). `hub/`
liga tudo numa thread com runtime tokio e publica `Snapshot` por `watch`; a UI só renderiza o
snapshot e envia `Command`. `desktop/` é o único com `tray-icon`, `image` e `windows-sys` (bandeja,
instância única, chave `Run` e a leitura de `HKCU\…\Themes\Personalize\AppsUseLightTheme` para o
tema "Sistema", consultada pela UI periodicamente porque o aviso de troca de tema da janela não é
confiável no Windows), sem gpui, rusqlite, axum nem tokio; fala com `gui/` por um trait
(`Desktop`, com `Fake` nos testes) e por um canal de `DesktopEvent`. Tudo que é Win32 fica em
`cfg(windows)` com um caminho `not(windows)` que compila (o CI roda clippy nos três sistemas);
nenhum teste cria bandeja, mutex nem valor no registro, nem lê o tema do registro (o `Fake` informa
`system_dark`). `logging.rs` e `main.rs` são os únicos com
`tracing-subscriber`/`tracing-appender`; `gui/` abre o navegador só por `open::that_detached`, com
URL de host e esquema fixos em `config.rs` (`Effect::OpenUrl` só leva `config::RELEASES_URL` ou
`config::release_page_url`, versão validada) e abre pastas por `Effect::OpenFolder`.

## Convenções

- Comentários, commits e textos de UI em português; identificadores em inglês. Comentário
  explica *por que* a regra existe e o que quebra sem ela.
- Commits pequenos e convencionais (`feat(store):`, `fix(server):`, `test(protocol):`), assunto
  sem acento. **Sem co-autor** (`Co-Authored-By`) e sem "Generated with Claude Code". Autor é
  sempre `Luiz Fernando <luisferndantas@outlook.com>` (config local do repo); nunca `--author`
  nem `-c user.email`.
- `git add` por caminho explícito; nunca `-A` nem `.`. `Cargo.lock` é commitado.
- Erros com `thiserror`; sem `unwrap`/`expect` fora de testes e de `main`.
- Testes colocados em `#[cfg(test)] mod tests` no próprio arquivo; sem rede, sem janela, sem o
  diretório do usuário (use `tempfile`).
