//! Texto da janela "O hub nao iniciou": a causa em portugues a partir da mensagem do nucleo.
//!
//! O nucleo manda uma `String` (`Status::Failed`); varios erros sao conhecidos e a pessoa nao
//! precisa ler `os error 10048`. O que nao reconhecemos aparece como veio: esconder a mensagem
//! deixaria o suporte sem pista. A porta sai da propria mensagem ("Porta N em uso"), nunca de
//! uma constante: com `HUBFINANCE_PORT` ou testes ela nao e a 7777.

/// Fecho que tranquiliza: nenhum destes erros apaga dados (o boot falha antes de escrever).
const SAFE: &str = "Seus dados estão seguros.";

/// A causa mostrada sob o titulo.
pub fn cause(message: &str) -> String {
    if let Some(port) = port_in_use(message) {
        return format!(
            "A porta {port} já está em uso por outro programa. Feche o programa ou reinicie o \
             computador e tente de novo. {SAFE}"
        );
    }
    let lower = message.to_lowercase();
    let denied = lower.contains("permission denied")
        || lower.contains("acesso negado")
        || lower.contains("access is denied")
        || lower.contains("os error 5)");
    let corrupt = lower.contains("not a database")
        || lower.contains("malformed")
        || lower.contains("corrupt")
        || lower.contains("file is encrypted");
    let on_database = lower.contains("banco");
    if on_database && corrupt {
        return format!(
            "O arquivo do banco de dados está corrompido ou não é um banco do HubFinance. \
             Restaure uma cópia ou mova o arquivo para outra pasta e tente de novo. {SAFE}"
        );
    }
    if denied {
        return format!(
            "O HubFinance não tem permissão para usar a pasta de dados. Libere o acesso à \
             pasta (ou abra o programa com outra conta) e tente de novo. {SAFE}"
        );
    }
    message.to_string()
}

/// `Some(n)` para "Porta n em uso" (o texto de `hub::run::bind`).
fn port_in_use(message: &str) -> Option<u16> {
    let rest = message.strip_prefix("Porta ")?;
    let digits = rest.strip_suffix(" em uso")?;
    digits.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn porta_em_uso_usa_o_texto_da_spec_com_a_porta_do_erro() {
        assert_eq!(
            cause("Porta 7777 em uso"),
            "A porta 7777 já está em uso por outro programa. Feche o programa ou reinicie o \
             computador e tente de novo. Seus dados estão seguros."
        );
        // Outra porta (variavel de desenvolvimento): a do erro, nunca uma fixa.
        assert!(cause("Porta 47790 em uso").starts_with("A porta 47790 já está"));
        assert!(!cause("Porta 47790 em uso").contains("7777"));
    }

    #[test]
    fn porta_com_lixo_nao_vira_porta() {
        assert_eq!(cause("Porta abc em uso"), "Porta abc em uso");
        assert_eq!(cause("Porta 99999 em uso"), "Porta 99999 em uso");
    }

    #[test]
    fn banco_corrompido() {
        let text = cause(
            "nao foi possivel abrir o banco em C:\\x\\hub.db: file is not a database (code 26)",
        );
        assert!(text.starts_with("O arquivo do banco de dados está corrompido"));
        assert!(text.ends_with("Seus dados estão seguros."));
    }

    #[test]
    fn pasta_sem_permissao() {
        for msg in [
            "nao foi possivel abrir o banco em C:\\x: Acesso negado. (os error 5)",
            "falha ao preparar o certificado: Permission denied (os error 13)",
        ] {
            assert!(
                cause(msg).starts_with("O HubFinance não tem permissão"),
                "{msg}"
            );
        }
    }

    #[test]
    fn erro_desconhecido_passa_como_veio() {
        assert_eq!(
            cause("nao foi possivel iniciar o runtime: boom"),
            "nao foi possivel iniciar o runtime: boom"
        );
        assert_eq!(cause(""), "");
    }
}
