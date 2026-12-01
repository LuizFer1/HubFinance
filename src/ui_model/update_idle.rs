//! Quando e seguro instalar a versao nova sozinho (spec 2026-11-28 §10.4). Puro: o relogio
//! entra por parametro, nunca `Instant::now()` aqui, para o teste nao depender do tempo real.

use std::time::{Duration, Instant};

/// Sem sync ha tanto tempo: um celular pode estar no meio de uma rodada e reiniciar o hub
/// nessa hora o faria falhar e tentar de novo, sem ganho nenhum.
#[allow(dead_code)] // usado na Tarefa 36b
pub const SYNC_QUIET: Duration = Duration::from_secs(10 * 60);

/// O que o `ui_model` sabe no instante da decisao.
#[derive(Clone, Copy, Debug)]
#[allow(dead_code)] // usado na Tarefa 36b
pub struct Idle {
    /// "Atualizar automaticamente" ligado. Desligado, so o botao "Reiniciar e atualizar" instala.
    pub auto: bool,
    pub window_open: bool,
    /// Fim do ultimo sync com um celular (`None` = nenhum desde que o hub subiu).
    pub last_sync: Option<Instant>,
    /// Uma remocao de dados aguardando o desligamento ordenado: perder o pedido deixaria o
    /// dado que a pessoa mandou apagar no disco.
    pub remove_pending: bool,
    /// Resposta do assistente em andamento: reiniciar a descartaria no meio.
    pub assistant_busy: bool,
}

#[allow(dead_code)] // usado na Tarefa 36b
pub fn should_install(idle: Idle, now: Instant) -> bool {
    if !idle.auto || idle.window_open || idle.remove_pending || idle.assistant_busy {
        return false;
    }
    match idle.last_sync {
        // `saturating_duration_since`: um `last_sync` no futuro conta como "agora", nunca
        // como "faz tempo" (e nao entra em panico como a subtracao de `Instant`).
        Some(at) => now.saturating_duration_since(at) >= SYNC_QUIET,
        None => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quiet() -> Idle {
        Idle {
            auto: true,
            window_open: false,
            last_sync: None,
            remove_pending: false,
            assistant_busy: false,
        }
    }

    #[test]
    fn livre_instala() {
        assert!(should_install(quiet(), Instant::now()));
    }

    #[test]
    fn automatico_desligado_nao_instala() {
        let idle = Idle {
            auto: false,
            ..quiet()
        };
        assert!(!should_install(idle, Instant::now()));
    }

    #[test]
    fn janela_aberta_nao_instala() {
        let idle = Idle {
            window_open: true,
            ..quiet()
        };
        assert!(!should_install(idle, Instant::now()));
    }

    #[test]
    fn remocao_pendente_nao_instala() {
        let idle = Idle {
            remove_pending: true,
            ..quiet()
        };
        assert!(!should_install(idle, Instant::now()));
    }

    #[test]
    fn assistente_respondendo_nao_instala() {
        let idle = Idle {
            assistant_busy: true,
            ..quiet()
        };
        assert!(!should_install(idle, Instant::now()));
    }

    #[test]
    fn sync_recente_espera_os_dez_minutos() {
        let base = Instant::now();
        let idle = Idle {
            last_sync: Some(base),
            ..quiet()
        };
        assert!(!should_install(idle, base));
        assert!(!should_install(
            idle,
            base + SYNC_QUIET - Duration::from_secs(1)
        ));
        assert!(should_install(idle, base + SYNC_QUIET));
    }

    #[test]
    fn sync_no_futuro_nao_instala() {
        let base = Instant::now();
        let idle = Idle {
            last_sync: Some(base + Duration::from_secs(5)),
            ..quiet()
        };
        assert!(!should_install(idle, base));
    }
}
