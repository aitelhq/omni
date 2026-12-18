//! Small-vault managed profile. PostgreSQL owns the encrypted pages and
//! serializes publication. An ephemeral SQLCipher file runs the same queries.
use super::{Result, Vault, snapshot};
use postgres::{Client, NoTls};
use serde::Deserialize;
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Managed {
    socket: PathBuf,
    port: u16,
    database: String,
    user: String,
    namespace: String,
}
impl Managed {
    fn connect(&self) -> Result<Client> {
        if !self.socket.is_absolute() || !self.socket.is_dir() || self.namespace.is_empty() {
            return Err("private PostgreSQL socket required".into());
        }
        Ok(Client::configure()
            .host(self.socket.to_str().ok_or("invalid socket")?)
            .port(self.port)
            .dbname(&self.database)
            .user(&self.user)
            .connect(NoTls)?)
    }
    pub fn import(&self, path: &Path, key: &Path) -> Result<()> {
        let dir = tempfile::tempdir()?;
        let copy = dir.path().join("snapshot");
        snapshot(path, &copy, key, false)?;
        let raw = fs::read(copy)?;
        let mut client = self.connect()?;
        let mut tx = client.transaction()?;
        tx.batch_execute("CREATE TABLE IF NOT EXISTS public.omni_vaults (name text PRIMARY KEY, revision bigint NOT NULL);
    CREATE TABLE IF NOT EXISTS public.omni_pages (name text REFERENCES public.omni_vaults(name) ON DELETE CASCADE, block bigint NOT NULL, data bytea NOT NULL, PRIMARY KEY(name,block))")?;
        tx.execute(
            "INSERT INTO public.omni_vaults VALUES($1,1)",
            &[&self.namespace],
        )?;
        self.write(&mut tx, &[], &raw)?;
        if self.read(&mut tx)? != raw {
            return Err("copy mismatch".into());
        }
        tx.commit()?;
        Ok(())
    }
    fn read(&self, tx: &mut postgres::Transaction<'_>) -> Result<Vec<u8>> {
        let mut raw = Vec::new();
        for (index, row) in tx
            .query(
                "SELECT block,data FROM public.omni_pages WHERE name=$1 ORDER BY block",
                &[&self.namespace],
            )?
            .iter()
            .enumerate()
        {
            if row.get::<_, i64>(0) != index as i64 {
                return Err("incomplete managed vault".into());
            }
            raw.extend_from_slice(row.get::<_, &[u8]>(1))
        }
        if raw.is_empty() {
            return Err("missing managed vault".into());
        }
        Ok(raw)
    }
    fn write(&self, tx: &mut postgres::Transaction<'_>, old: &[u8], raw: &[u8]) -> Result<()> {
        const BLOCK: usize = 1 << 20;
        for (i, data) in raw.chunks(BLOCK).enumerate() {
            let start = i * BLOCK;
            if old.get(start..start + data.len()) == Some(data)
                && old.len().min(start + BLOCK) == start + data.len()
            {
                continue;
            }
            tx.execute("INSERT INTO public.omni_pages VALUES($1,$2,$3) ON CONFLICT(name,block) DO UPDATE SET data=excluded.data",&[&self.namespace,&(i as i64),&data])?;
        }
        tx.execute(
            "DELETE FROM public.omni_pages WHERE name=$1 AND block>=$2",
            &[&self.namespace, &(raw.len().div_ceil(BLOCK) as i64)],
        )?;
        Ok(())
    }
    pub fn run<T>(&self, key: &Path, f: impl FnOnce(&mut Vault) -> Result<T>) -> Result<T> {
        let mut client = self.connect()?;
        let mut tx = client.transaction()?;
        tx.batch_execute("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")?;
        let revision: i64 = tx
            .query_one(
                "SELECT revision FROM public.omni_vaults WHERE name=$1",
                &[&self.namespace],
            )?
            .get(0);
        let old = self.read(&mut tx)?;
        tx.commit()?;
        let mut tmp = tempfile::NamedTempFile::new()?;
        tmp.write_all(&old)?;
        let mut vault = Vault::open(tmp.path(), key)?;
        let result = f(&mut vault);
        drop(vault);
        let new = fs::read(tmp.path())?;
        let mut tx = client.transaction()?;
        let live: i64 = tx
            .query_one(
                "SELECT revision FROM public.omni_vaults WHERE name=$1 FOR UPDATE",
                &[&self.namespace],
            )?
            .get(0);
        if live != revision {
            return Err("managed revision changed, retry".into());
        }
        if new != old {
            self.write(&mut tx, &old, &new)?;
            tx.execute(
                "UPDATE public.omni_vaults SET revision=revision+1 WHERE name=$1",
                &[&self.namespace],
            )?;
        }
        tx.commit()?;
        result
    }
    pub fn export(&self, key: &Path, out: &Path) -> Result<()> {
        self.run(key, |v| {
            snapshot(
                Path::new(v.0.path().ok_or("missing database")?),
                out,
                key,
                false,
            )
        })
    }
}
