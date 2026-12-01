//! Atualizacao automatica assinada (spec 2026-11-28 §10): versao, release e assinatura puras
//! (`release`) e a consulta com download verificado (`client`).

pub mod client;
pub mod install;
pub mod release;

/// Chave publica que assina as atualizacoes. Sem ela o hub so avisa da versao nova e nunca baixa
/// nem instala (falha fechado). Trocar o arquivo depois faz todo hub instalado recusar
/// atualizacao, entao so o passo D1 do plano mexe aqui.
// TODO(D1): Some(*include_bytes!("../../assets/update.pub")) — passo do dono no plano
pub const PUBLIC_KEY: Option<[u8; 32]> = None;

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn chave_publica_em_uso_quando_o_arquivo_existe() {
        let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/update.pub");
        if let Ok(bytes) = std::fs::read(file) {
            assert_eq!(PUBLIC_KEY.map(|k| k.to_vec()), Some(bytes));
        }
    }
}
