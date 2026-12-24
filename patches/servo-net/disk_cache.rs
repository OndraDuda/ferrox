/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Disková mezipaměť stažených souborů (úprava pro Ferrox).
//!
//! Původní verze ze Serva ukládala na disk až při ukončení (každý soubor zvlášť, pokaždé se
//! synchronizací disku), po přečtení záznam mazala a při zaplnění zahazovala nejnovější soubory.
//! Tahle verze:
//!
//! * ukládá průběžně na vlastním vlákně, po dávkách v jedné transakci – načítání stránek nezdržuje
//!   a po pádu o mezipaměť nepřijdeme
//! * čte přímo z databáze a záznam v ní nechává
//! * při zaplnění maže nejdéle nepoužité soubory
//! * ví, co na disku je (otisky adres v paměti), takže se na chybějící soubory vůbec neptá

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use log::{error, warn};
use malloc_size_of::{MallocSizeOf, MallocSizeOfOps};
use parking_lot::Mutex;
use rusqlite::{Connection, OptionalExtension, params};
use servo_config::pref;
use tokio::sync::RwLock as TokioRwLock;

use crate::http_cache::{CacheEntry, CacheKey, CachedResource, HttpCacheAssignment};

/// Verze formátu. Zvýšit při každé změně `CachedResource` nebo verze Serva – stará mezipaměť se
/// pak zahodí (je v binárním formátu bez popisu).
const FORMAT: i64 = 900_001;
/// Jak dlouho sbírat soubory k uložení do jedné transakce.
const BATCH: Duration = Duration::from_millis(400);
/// Větší soubory (videa, archivy) se na disk neukládají.
const MAX_ENTRY: usize = 12 * 1024 * 1024;
/// Čas posledního použití stačí s přesností na hodinu.
const TOUCH_AFTER: u64 = 3600;

enum Msg {
    Store(CacheKey, CacheEntry),
    Touch(String),
    Remove(String),
    Clear(Sender<()>),
    Flush(Box<dyn FnOnce() + Send>),
}

/// Co je na disku: otisk adresy → kdy se soubor naposledy použil. `None` = ještě se nenačetlo.
type Known = Mutex<Option<HashMap<u64, u64>>>;

/// Disková mezipaměť. Zapisuje jen vlákno `HttpDiskCache`, čte se zvláštním spojením.
pub(crate) struct DiskCache {
    path: PathBuf,
    writer: Mutex<Sender<Msg>>,
    reader: Mutex<Option<Connection>>,
    known: Arc<Known>,
}

impl MallocSizeOf for DiskCache {
    fn size_of(&self, _: &mut MallocSizeOfOps) -> usize {
        self.known
            .lock()
            .as_ref()
            .map_or(0, |known| known.capacity() * 16)
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs())
}

fn fingerprint(key: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    key.hash(&mut hasher);
    hasher.finish()
}

fn open(path: &Path) -> rusqlite::Result<Connection> {
    let db = Connection::open(path)?;
    db.busy_timeout(Duration::from_millis(250))?;
    Ok(db)
}

/// Otevře databázi pro zápis a připraví tabulku. Jiný formát → začít znovu.
fn open_writer(path: &Path) -> rusqlite::Result<Connection> {
    let db = open(path)?;
    // (velikost stránky se dá nastavit jen u prázdné databáze, jinak se tiše ignoruje)
    db.execute_batch(
        "PRAGMA page_size = 16384;
         PRAGMA journal_mode = WAL;
         PRAGMA synchronous = NORMAL;
         PRAGMA journal_size_limit = 33554432;",
    )?;
    let format: i64 = db.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if format != FORMAT {
        db.execute_batch(&format!(
            "DROP TABLE IF EXISTS disk_cache;
             DROP TABLE IF EXISTS cache;
             PRAGMA user_version = {FORMAT};"
        ))?;
    }
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS cache (
             key TEXT PRIMARY KEY NOT NULL,
             size INTEGER NOT NULL,
             used INTEGER NOT NULL,
             data BLOB NOT NULL
         );
         CREATE INDEX IF NOT EXISTS cache_used ON cache (used, size);",
    )?;
    Ok(db)
}

/// Vlákno, které zapisuje na disk.
struct Writer {
    db: Connection,
    known: Arc<Known>,
    total: u64,
    max: u64,
}

impl Writer {
    fn start(path: &Path, known: Arc<Known>, max: u64) -> Option<Self> {
        let db = open_writer(path)
            .or_else(|first| {
                // poškozený soubor → zahodit a založit nový (je to jen mezipaměť)
                warn!("Disk cache is unusable ({first}), starting a new one");
                for suffix in ["", "-wal", "-shm"] {
                    let mut file = path.as_os_str().to_owned();
                    file.push(suffix);
                    let _ = std::fs::remove_file(file);
                }
                open_writer(path)
            })
            .map_err(|error| error!("Could not open disk cache: {error}"))
            .ok()?;
        let mut writer = Self {
            db,
            known,
            total: 0,
            max,
        };
        writer
            .load()
            .map_err(|error| error!("Could not read disk cache index: {error}"))
            .ok()?;
        Some(writer)
    }

    fn load(&mut self) -> rusqlite::Result<()> {
        let mut map = HashMap::new();
        {
            let mut statement = self.db.prepare("SELECT key, used FROM cache")?;
            let mut rows = statement.query([])?;
            while let Some(row) = rows.next()? {
                map.insert(
                    fingerprint(row.get_ref(0)?.as_str()?),
                    row.get::<_, i64>(1)? as u64,
                );
            }
        }
        self.total = self.sum()?;
        *self.known.lock() = Some(map);
        Ok(())
    }

    fn sum(&self) -> rusqlite::Result<u64> {
        self.db
            .query_row("SELECT COALESCE(SUM(size), 0) FROM cache", [], |row| {
                row.get::<_, i64>(0)
            })
            .map(|sum| sum.max(0) as u64)
    }

    fn run(mut self, receiver: Receiver<Msg>) {
        while let Ok(first) = receiver.recv() {
            // chvíli počkat, co dalšího přijde (stránka stahuje desítky souborů najednou)
            let mut batch = vec![first];
            let deadline = Instant::now() + BATCH;
            while !matches!(batch.last(), Some(Msg::Flush(_) | Msg::Clear(_))) {
                match receiver.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                    Ok(message) => batch.push(message),
                    Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => break,
                }
            }
            if let Err(error) = self.apply(batch) {
                error!("Could not write to disk cache: {error}");
                let _ = self.db.execute_batch("ROLLBACK");
            }
        }
    }

    fn apply(&mut self, batch: Vec<Msg>) -> rusqlite::Result<()> {
        // potvrzení se posílají, až když je dávka opravdu zapsaná (nebo zápis selhal)
        let mut confirm: Vec<Box<dyn FnOnce() + Send>> = Vec::new();
        let mut clear = false;
        let mut stores: HashMap<String, CacheEntry> = HashMap::new();
        let mut touched = Vec::new();
        let mut removed = Vec::new();
        for message in batch {
            match message {
                // stejný soubor víckrát za sebou → stačí poslední podoba
                Msg::Store(key, entry) => {
                    stores.insert(key.as_ref().to_owned(), entry);
                },
                Msg::Touch(key) => touched.push(key),
                Msg::Remove(key) => {
                    stores.remove(&key);
                    removed.push(key);
                },
                Msg::Clear(done) => {
                    clear = true;
                    confirm.push(Box::new(move || {
                        let _ = done.send(());
                    }));
                },
                Msg::Flush(done) => confirm.push(done),
            }
        }
        let result = if clear {
            self.clear()
        } else {
            self.write(stores, touched, removed)
        };
        for done in confirm {
            done();
        }
        result
    }

    fn write(
        &mut self,
        stores: HashMap<String, CacheEntry>,
        touched: Vec<String>,
        removed: Vec<String>,
    ) -> rusqlite::Result<()> {
        // serializace mimo transakci – databáze je zamčená jen na samotný zápis
        let stores: Vec<(String, Vec<u8>)> = stores
            .into_iter()
            .filter_map(|(key, entry)| serialize(&entry).map(|data| (key, data)))
            .collect();
        if stores.is_empty() && touched.is_empty() && removed.is_empty() {
            return Ok(());
        }
        let time = now();
        let transaction = self.db.transaction()?;
        {
            let mut size = transaction.prepare_cached("SELECT size FROM cache WHERE key = ?1")?;
            let mut delete = transaction.prepare_cached("DELETE FROM cache WHERE key = ?1")?;
            for key in &removed {
                let old: Option<i64> = size.query_row([key], |row| row.get(0)).optional()?;
                if let Some(old) = old {
                    delete.execute([key])?;
                    self.total = self.total.saturating_sub(old.max(0) as u64);
                }
            }
            let mut insert = transaction.prepare_cached(
                "INSERT OR REPLACE INTO cache (key, size, used, data) VALUES (?1, ?2, ?3, ?4)",
            )?;
            for (key, data) in &stores {
                let old: Option<i64> = size.query_row([key], |row| row.get(0)).optional()?;
                let new = (key.len() + data.len()) as u64;
                insert.execute(params![key, new as i64, time as i64, data])?;
                self.total = self.total.saturating_sub(old.unwrap_or(0).max(0) as u64) + new;
            }
            let mut touch =
                transaction.prepare_cached("UPDATE cache SET used = ?2 WHERE key = ?1")?;
            for key in &touched {
                touch.execute(params![key, time as i64])?;
            }
        }
        transaction.commit()?;
        if let Some(known) = self.known.lock().as_mut() {
            for key in &removed {
                known.remove(&fingerprint(key));
            }
            for (key, _) in &stores {
                known.insert(fingerprint(key), time);
            }
        }
        if self.total > self.max {
            self.evict()?;
        }
        Ok(())
    }

    /// Uvolní místo na 90 % limitu – nejdřív jdou pryč nejdéle nepoužité soubory.
    fn evict(&mut self) -> rusqlite::Result<()> {
        // (skutečný součet: do stejné databáze může zapisovat i další okno)
        self.total = self.sum()?;
        let target = self.max / 10 * 9;
        let mut victims = Vec::new();
        {
            let mut left = self.total;
            let mut statement = self
                .db
                .prepare_cached("SELECT rowid, size, key FROM cache ORDER BY used")?;
            let mut rows = statement.query([])?;
            while left > target {
                let Some(row) = rows.next()? else { break };
                let size = row.get::<_, i64>(1)?.max(0) as u64;
                victims.push((row.get::<_, i64>(0)?, fingerprint(row.get_ref(2)?.as_str()?)));
                left = left.saturating_sub(size);
            }
            self.total = left;
        }
        let transaction = self.db.transaction()?;
        {
            let mut delete = transaction.prepare_cached("DELETE FROM cache WHERE rowid = ?1")?;
            for (rowid, _) in &victims {
                delete.execute([rowid])?;
            }
        }
        transaction.commit()?;
        if let Some(known) = self.known.lock().as_mut() {
            for (_, fingerprint) in &victims {
                known.remove(fingerprint);
            }
        }
        Ok(())
    }

    fn clear(&mut self) -> rusqlite::Result<()> {
        *self.known.lock() = Some(HashMap::new());
        self.total = 0;
        self.db.execute_batch("DELETE FROM cache; VACUUM;")?;
        // smazané stránky ať nezůstanou ani v pomocném souboru
        self.db
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
    }
}

/// Podoba pro disk; `None`, když není co ukládat.
fn serialize(entry: &CacheEntry) -> Option<Vec<u8>> {
    let entry = entry.blocking_read();
    let resources: Vec<&CachedResource> = entry
        .iter()
        .filter(|resource| resource.worth_storing())
        .collect();
    if resources.is_empty() || resources.iter().map(|r| r.body_len()).sum::<usize>() > MAX_ENTRY {
        return None;
    }
    postcard::to_stdvec(&resources).ok()
}

impl DiskCache {
    /// Zapne diskovou mezipaměť, když je nastavená cesta (`network_http_disk_cache`).
    pub(crate) fn new(assignment: HttpCacheAssignment) -> Option<Arc<DiskCache>> {
        let path = pref!(network_http_disk_cache);
        if path.is_empty() ||
            assignment != HttpCacheAssignment::Public ||
            servo_config::opts::get().temporary_storage
        {
            return None;
        }
        let path = PathBuf::from(path);
        let max = pref!(network_http_disk_cache_size).max(1024 * 1024);
        let known: Arc<Known> = Default::default();
        let (sender, receiver) = channel();
        {
            let (path, known) = (path.clone(), known.clone());
            std::thread::Builder::new()
                .name("HttpDiskCache".into())
                .spawn(move || {
                    if let Some(writer) = Writer::start(&path, known, max) {
                        writer.run(receiver);
                    }
                })
                .ok()?;
        }
        Some(Arc::new(DiskCache {
            path,
            writer: Mutex::new(sender),
            reader: Mutex::new(None),
            known,
        }))
    }

    fn send(&self, message: Msg) -> bool {
        self.writer.lock().send(message).is_ok()
    }

    /// Najde soubor na disku.
    pub(crate) async fn get(self: &Arc<Self>, key: CacheKey) -> Option<CacheEntry> {
        let used = match self.known.lock().as_ref() {
            Some(known) => Some(*known.get(&fingerprint(key.as_ref()))?),
            // seznam se ještě načítá (první desítky ms po startu) → zeptat se databáze
            None => None,
        };
        let cache = self.clone();
        tokio::task::spawn_blocking(move || cache.read(key.as_ref(), used))
            .await
            .ok()
            .flatten()
    }

    fn read(&self, key: &str, used: Option<u64>) -> Option<CacheEntry> {
        let mut reader = self.reader.lock();
        if reader.is_none() {
            if !self.path.exists() {
                return None;
            }
            let db = open(&self.path).ok()?;
            let _ = db.execute_batch("PRAGMA mmap_size = 134217728; PRAGMA query_only = 1;");
            *reader = Some(db);
        }
        let found: rusqlite::Result<Option<Result<Vec<CachedResource>, _>>> = reader
            .as_ref()?
            .prepare_cached("SELECT data FROM cache WHERE key = ?1")
            .and_then(|mut statement| {
                statement
                    .query_row([key], |row| {
                        Ok(postcard::from_bytes(row.get_ref(0)?.as_blob()?))
                    })
                    .optional()
            });
        drop(reader);
        match found {
            Ok(Some(Ok(resources))) => {
                if used.is_none_or(|used| used + TOUCH_AFTER < now()) {
                    self.send(Msg::Touch(key.to_owned()));
                }
                Some(Arc::new(TokioRwLock::new(resources)))
            },
            Ok(Some(Err(_))) => {
                self.send(Msg::Remove(key.to_owned()));
                None
            },
            _ => None,
        }
    }

    /// Uloží soubor (na pozadí).
    pub(crate) fn store(&self, key: CacheKey, entry: CacheEntry) {
        self.send(Msg::Store(key, entry));
    }

    /// Zapomene soubor (server ho změnil).
    pub(crate) fn remove(&self, key: &CacheKey) {
        let known = match self.known.lock().as_mut() {
            Some(known) => known.remove(&fingerprint(key.as_ref())).is_some(),
            None => true,
        };
        if known {
            self.send(Msg::Remove(key.as_ref().to_owned()));
        }
    }

    /// Smaže všechno a počká, až to bude hotové.
    pub(crate) fn clear(&self) {
        *self.known.lock() = Some(HashMap::new());
        let (sender, receiver) = channel();
        if self.send(Msg::Clear(sender)) {
            let _ = receiver.recv_timeout(Duration::from_secs(5));
        }
    }

    /// Dopíše rozpracované soubory (při zavírání prohlížeče), nejvýš `limit`.
    pub(crate) fn flush(&self, limit: Duration) {
        let (sender, receiver) = channel();
        let done = Box::new(move || {
            let _ = sender.send(());
        });
        if self.send(Msg::Flush(done)) {
            let _ = receiver.recv_timeout(limit);
        }
    }

    pub(crate) async fn flush_async(&self) {
        let (sender, receiver) = tokio::sync::oneshot::channel();
        let done = Box::new(move || {
            let _ = sender.send(());
        });
        if self.send(Msg::Flush(done)) {
            let _ = receiver.await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ferrox-cache-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("cache.sqlite3")
    }

    fn fill(writer: &mut Writer, count: i64, size: usize) {
        for i in 0..count {
            writer
                .db
                .execute(
                    "INSERT INTO cache VALUES (?1, ?2, ?3, ?4)",
                    params![format!("https://x.cz/{i}"), size as i64, i, vec![0u8; size]],
                )
                .unwrap();
        }
        writer.load().unwrap();
    }

    #[test]
    fn maze_nejdele_nepouzite() {
        let path = folder("evict");
        let mut writer = Writer::start(&path, Default::default(), 50_000).unwrap();
        fill(&mut writer, 100, 1000);
        writer.evict().unwrap();
        assert!(writer.total <= 45_000, "{}", writer.total);
        assert_eq!(writer.total, writer.sum().unwrap());
        // zůstaly ty nejnovější
        let oldest: i64 = writer
            .db
            .query_row("SELECT MIN(used) FROM cache", [], |row| row.get(0))
            .unwrap();
        assert_eq!(oldest, 55);
        let known = writer.known.lock();
        let known = known.as_ref().unwrap();
        assert!(known.contains_key(&fingerprint("https://x.cz/99")));
        assert!(!known.contains_key(&fingerprint("https://x.cz/0")));
    }

    #[test]
    fn prazdna_mezipamet_nad_limitem_se_nezasekne() {
        let path = folder("empty");
        let mut writer = Writer::start(&path, Default::default(), 1).unwrap();
        writer.total = 10;
        writer.evict().unwrap();
        assert_eq!(writer.total, 0);
    }

    #[test]
    fn poskozeny_soubor_se_zalozi_znovu() {
        let path = folder("broken");
        std::fs::write(&path, vec![7u8; 100_000]).unwrap();
        let mut writer = Writer::start(&path, Default::default(), 50_000).unwrap();
        fill(&mut writer, 3, 10);
        assert_eq!(writer.total, 30);
    }

    #[test]
    fn stary_format_se_zahodi() {
        let path = folder("format");
        let mut writer = Writer::start(&path, Default::default(), 50_000).unwrap();
        fill(&mut writer, 3, 10);
        writer.db.execute_batch("PRAGMA user_version = 1").unwrap();
        drop(writer);
        let writer = Writer::start(&path, Default::default(), 50_000).unwrap();
        assert_eq!(writer.total, 0);
        assert!(writer.known.lock().as_ref().unwrap().is_empty());
    }

    #[test]
    fn smazani() {
        let path = folder("clear");
        let mut writer = Writer::start(&path, Default::default(), 50_000_000).unwrap();
        fill(&mut writer, 2000, 5000);
        writer.clear().unwrap();
        assert_eq!(writer.sum().unwrap(), 0);
        drop(writer);
        assert!(std::fs::metadata(&path).unwrap().len() < 200_000);
    }
}
