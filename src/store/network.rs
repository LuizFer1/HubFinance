//! IP principal que o dono ja confirmou, em `meta`. E o que os celulares pareados conhecem: o
//! celular guarda o endereco do pareamento e nao descobre sozinho que o DHCP deu outro IP ao PC.
//!
//! Uma chave so (`confirmed_primary_ip`) e nao "ultimo IP visto": se a troca fosse gravada ao ser
//! detectada, reiniciar o PC antes do "Entendi" apagaria o aviso, e reiniciar e justamente o
//! caso comum da troca. O valor so muda no primeiro boot e quando o dono dispensa o aviso.

use std::net::Ipv4Addr;

use rusqlite::OptionalExtension as _;

use super::{Store, StoreError};

const KEY: &str = "confirmed_primary_ip";

/// O IP principal mudou desde o ultimo confirmado: `from` e o que os celulares ainda usam.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IpChange {
    pub from: Ipv4Addr,
    pub to: Ipv4Addr,
}

impl Store {
    /// Compara o IP principal atual com o confirmado. Sem nada guardado (hub novo, ou banco de
    /// antes desta versao), o atual vira o confirmado e nao ha aviso: nao ha celular apontando
    /// para um IP que o hub nunca registrou. Sem rede (`None`) nunca e troca nem grava nada: o
    /// Wi-Fi caiu, o IP que os celulares conhecem continua o mesmo.
    pub fn primary_ip_change(
        &self,
        current: Option<Ipv4Addr>,
    ) -> Result<Option<IpChange>, StoreError> {
        let Some(current) = current else {
            return Ok(None);
        };
        let conn = self.lock();
        let stored: Option<String> = conn
            .query_row("SELECT value FROM meta WHERE key = ?1", [KEY], |r| r.get(0))
            .optional()?;
        // Valor ilegivel (edicao manual, versao futura) vale como ausente: regrava com o atual em
        // vez de derrubar o boot por um aviso.
        match stored.and_then(|s| s.parse::<Ipv4Addr>().ok()) {
            Some(from) if from != current => Ok(Some(IpChange { from, to: current })),
            Some(_) => Ok(None),
            None => {
                write(&conn, current)?;
                Ok(None)
            }
        }
    }

    /// "Entendi": o IP atual passa a ser o que os celulares devem conhecer.
    pub fn confirm_primary_ip(&self, ip: Ipv4Addr) -> Result<(), StoreError> {
        write(&self.lock(), ip)
    }
}

fn write(conn: &rusqlite::Connection, ip: Ipv4Addr) -> Result<(), StoreError> {
    conn.execute(
        "INSERT INTO meta (key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        (KEY, ip.to_string()),
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: Ipv4Addr = Ipv4Addr::new(192, 168, 0, 5);
    const B: Ipv4Addr = Ipv4Addr::new(192, 168, 0, 6);

    fn open(dir: &tempfile::TempDir) -> Store {
        Store::open(&dir.path().join("hub.sqlite")).unwrap()
    }

    #[test]
    fn sem_ip_anterior_grava_e_nao_avisa() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(open(&dir).primary_ip_change(Some(A)).unwrap(), None);
        // Gravou: o proximo boot com outro IP avisa.
        assert_eq!(
            open(&dir).primary_ip_change(Some(B)).unwrap(),
            Some(IpChange { from: A, to: B })
        );
    }

    #[test]
    fn mesmo_ip_nao_avisa() {
        let dir = tempfile::tempdir().unwrap();
        open(&dir).primary_ip_change(Some(A)).unwrap();
        assert_eq!(open(&dir).primary_ip_change(Some(A)).unwrap(), None);
    }

    #[test]
    fn troca_continua_avisando_ate_dispensar_mesmo_reiniciando() {
        let dir = tempfile::tempdir().unwrap();
        open(&dir).primary_ip_change(Some(A)).unwrap();
        let change = Some(IpChange { from: A, to: B });
        assert_eq!(open(&dir).primary_ip_change(Some(B)).unwrap(), change);
        assert_eq!(open(&dir).primary_ip_change(Some(B)).unwrap(), change);
        open(&dir).confirm_primary_ip(B).unwrap();
        // A dispensa sobrevive a reabrir o banco.
        assert_eq!(open(&dir).primary_ip_change(Some(B)).unwrap(), None);
    }

    #[test]
    fn voltar_ao_ip_antigo_desfaz_o_aviso() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(&dir);
        store.primary_ip_change(Some(A)).unwrap();
        assert!(store.primary_ip_change(Some(B)).unwrap().is_some());
        assert_eq!(store.primary_ip_change(Some(A)).unwrap(), None);
    }

    #[test]
    fn sem_rede_nao_e_troca_nem_grava() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(&dir);
        assert_eq!(store.primary_ip_change(None).unwrap(), None);
        store.primary_ip_change(Some(A)).unwrap();
        assert_eq!(store.primary_ip_change(None).unwrap(), None);
        assert_eq!(
            store.primary_ip_change(Some(B)).unwrap(),
            Some(IpChange { from: A, to: B })
        );
    }

    #[test]
    fn valor_ilegivel_vale_como_ausente() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(&dir);
        store
            .lock()
            .execute("INSERT INTO meta (key, value) VALUES (?1, 'lixo')", [KEY])
            .unwrap();
        assert_eq!(store.primary_ip_change(Some(A)).unwrap(), None);
        assert_eq!(
            store.primary_ip_change(Some(B)).unwrap(),
            Some(IpChange { from: A, to: B })
        );
    }
}
