//! IP que o dono ja confirmou, em `meta`. E o que os celulares pareados conhecem: o celular guarda
//! o endereco do pareamento e nao descobre sozinho que o DHCP deu outro IP ao PC.
//!
//! Uma chave so (`confirmed_primary_ip`) e nao "ultimo IP visto": se a troca fosse gravada ao ser
//! detectada, reiniciar o PC antes do "Entendi" apagaria o aviso, e reiniciar e justamente o
//! caso comum da troca. O valor muda no primeiro boot, no "Entendi", sem aparelho ativo e no
//! pareamento do unico aparelho ativo.

use std::net::Ipv4Addr;

use rusqlite::OptionalExtension as _;

use super::{Store, StoreError};

const KEY: &str = "confirmed_primary_ip";

impl Store {
    /// Devolve o IP confirmado quando ele **nao** esta mais entre os IPs da maquina (`all`): so
    /// entao os celulares pareados ficaram sem caminho. O hub escuta em `0.0.0.0` e o certificado
    /// cobre todos os IPs descobertos, entao o IP antigo como secundario (VPN virou a rota padrao,
    /// por exemplo) ainda funciona e nao merece aviso.
    ///
    /// `primary` e o IP da rota padrao; quem chama passa `None` quando ele nao veio da rota (sem
    /// rede, ou so adaptadores virtuais), e entao nada e decidido nem gravado: gravar um
    /// 192.168.56.1 do VirtualBox como confirmado faria o proximo boot avisar errado.
    ///
    /// Sem nada guardado (hub novo, banco de antes desta versao) ou sem aparelho ativo, o
    /// principal vira o confirmado sem aviso: nao ha celular apontando para o IP antigo.
    ///
    /// Caso raro aceito: celulares atualizados pelo QR sem o "Entendi" e o PC volta ao IP antigo;
    /// o aviso some (o confirmado voltou a valer) e os celulares ficam no IP novo, que nao existe
    /// mais. O app nao tem como avisar o hub, e o mesmo QR resolve de novo.
    pub fn confirmed_ip_missing(
        &self,
        primary: Option<Ipv4Addr>,
        all: &[Ipv4Addr],
    ) -> Result<Option<Ipv4Addr>, StoreError> {
        let Some(primary) = primary else {
            return Ok(None);
        };
        let conn = self.lock();
        let stored: Option<String> = conn
            .query_row("SELECT value FROM meta WHERE key = ?1", [KEY], |r| r.get(0))
            .optional()?;
        let active: i64 = conn.query_row(
            "SELECT COUNT(*) FROM devices WHERE revoked_at IS NULL",
            [],
            |r| r.get(0),
        )?;
        // Valor ilegivel (edicao manual, versao futura) vale como ausente: regrava com o atual em
        // vez de derrubar o boot por um aviso.
        match stored.and_then(|s| s.parse::<Ipv4Addr>().ok()) {
            Some(confirmed) if all.contains(&confirmed) => Ok(None),
            Some(confirmed) if active > 0 => Ok(Some(confirmed)),
            _ => {
                write(&conn, primary)?;
                Ok(None)
            }
        }
    }

    /// "Entendi" (ou pareamento do unico aparelho): este IP passa a ser o que os celulares
    /// conhecem.
    pub fn confirm_primary_ip(&self, ip: Ipv4Addr) -> Result<(), StoreError> {
        write(&self.lock(), ip)
    }

    /// Quantos aparelhos nao revogados: com um so, quem acabou de parear ja tem o IP atual.
    pub fn active_devices(&self) -> Result<i64, StoreError> {
        Ok(self.lock().query_row(
            "SELECT COUNT(*) FROM devices WHERE revoked_at IS NULL",
            [],
            |r| r.get(0),
        )?)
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
    const VPN: Ipv4Addr = Ipv4Addr::new(10, 8, 0, 2);

    fn open(dir: &tempfile::TempDir) -> Store {
        Store::open(&dir.path().join("hub.sqlite")).unwrap()
    }

    fn with_device(store: &Store) {
        store
            .lock()
            .execute(
                "INSERT INTO devices (device_id, name, key_hash, paired_at)
                 VALUES ('D', 'Pixel', 'h', '2026-12-01T00:00:00Z')",
                [],
            )
            .unwrap();
    }

    fn stored(store: &Store) -> Option<String> {
        store
            .lock()
            .query_row("SELECT value FROM meta WHERE key = ?1", [KEY], |r| r.get(0))
            .optional()
            .unwrap()
    }

    /// Boot: so o principal na lista.
    fn check(store: &Store, ip: Ipv4Addr) -> Option<Ipv4Addr> {
        store.confirmed_ip_missing(Some(ip), &[ip]).unwrap()
    }

    #[test]
    fn sem_ip_anterior_grava_e_nao_avisa() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(&dir);
        with_device(&store);
        assert_eq!(check(&store, A), None);
        assert_eq!(check(&open(&dir), B), Some(A));
    }

    #[test]
    fn mesmo_ip_nao_avisa() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(&dir);
        with_device(&store);
        check(&store, A);
        assert_eq!(check(&open(&dir), A), None);
    }

    #[test]
    fn troca_continua_avisando_ate_dispensar_mesmo_reiniciando() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(&dir);
        with_device(&store);
        check(&store, A);
        assert_eq!(check(&open(&dir), B), Some(A));
        assert_eq!(check(&open(&dir), B), Some(A));
        open(&dir).confirm_primary_ip(B).unwrap();
        // A dispensa sobrevive a reabrir o banco.
        assert_eq!(check(&open(&dir), B), None);
    }

    #[test]
    fn ip_antigo_ainda_secundario_nao_avisa() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(&dir);
        with_device(&store);
        check(&store, A);
        assert_eq!(store.confirmed_ip_missing(Some(B), &[B, A]).unwrap(), None);
        // A VPN virou a rota padrao, mas a placa da casa continua com o IP confirmado.
        assert_eq!(
            store.confirmed_ip_missing(Some(VPN), &[VPN, A]).unwrap(),
            None
        );
        assert_eq!(stored(&store).as_deref(), Some("192.168.0.5"));
    }

    #[test]
    fn sem_rota_padrao_nao_decide_nem_grava() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(&dir);
        with_device(&store);
        // So o adaptador do VirtualBox: quem chama passa `None` como principal.
        let virtual_only = Ipv4Addr::new(192, 168, 56, 1);
        assert_eq!(
            store.confirmed_ip_missing(None, &[virtual_only]).unwrap(),
            None
        );
        assert_eq!(stored(&store), None);
        check(&store, A);
        assert_eq!(store.confirmed_ip_missing(None, &[]).unwrap(), None);
        assert_eq!(stored(&store).as_deref(), Some("192.168.0.5"));
    }

    #[test]
    fn sem_aparelho_ativo_confirma_o_novo_sem_avisar() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(&dir);
        check(&store, A);
        assert_eq!(check(&store, B), None);
        assert_eq!(stored(&store).as_deref(), Some("192.168.0.6"));
        assert_eq!(store.active_devices().unwrap(), 0);
    }

    #[test]
    fn valor_ilegivel_vale_como_ausente() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(&dir);
        with_device(&store);
        store
            .lock()
            .execute("INSERT INTO meta (key, value) VALUES (?1, 'lixo')", [KEY])
            .unwrap();
        assert_eq!(check(&store, A), None);
        assert_eq!(check(&store, B), Some(A));
    }
}
