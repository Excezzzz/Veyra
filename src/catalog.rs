use crate::archive::{self, CopyInfo, Result};
use rusqlite::{Connection, params};
use serde::Serialize;

#[derive(Serialize, Clone)]
pub struct Event {
    pub at: i64,
    pub host: String,
    pub date: String,
    pub kind: String,
}

fn db() -> rusqlite::Result<Connection> {
    let root = archive::home().join(".local/share");
    let legacy = root.join("dev.maltronic.statusnik.vault");
    let path = if legacy.join("catalog.sqlite3").exists() {
        legacy
    } else {
        root.join("veyra")
    };
    let file = path.join("catalog.sqlite3");
    if path.is_symlink() || file.is_symlink() || std::fs::create_dir_all(&path).is_err() {
        return Err(rusqlite::Error::InvalidPath(file));
    }
    init(Connection::open(file)?)
}
fn init(db: Connection) -> rusqlite::Result<Connection> {
    db.execute_batch(
        "PRAGMA journal_mode=WAL;
    PRAGMA trusted_schema=OFF;
    PRAGMA temp_store=MEMORY;
    CREATE TABLE IF NOT EXISTS snapshots(
      host TEXT NOT NULL, day TEXT NOT NULL, size INTEGER NOT NULL, modified INTEGER NOT NULL,
      PRIMARY KEY(host, day)) WITHOUT ROWID;
    CREATE TABLE IF NOT EXISTS events(
      id INTEGER PRIMARY KEY, at INTEGER NOT NULL DEFAULT (unixepoch()), host TEXT NOT NULL,
      day TEXT NOT NULL, kind TEXT NOT NULL);",
    )?;
    Ok(db)
}

fn reconcile(c: &mut Connection, disk: Vec<CopyInfo>) -> rusqlite::Result<Vec<CopyInfo>> {
    let tx = c.transaction()?;
    tx.execute_batch("CREATE TEMP TABLE IF NOT EXISTS scan(host TEXT,day TEXT,size INTEGER,modified INTEGER,PRIMARY KEY(host,day)) WITHOUT ROWID; DELETE FROM scan;")?;
    {
        let mut insert = tx.prepare("INSERT INTO scan VALUES(?,?,?,?)")?;
        for s in disk {
            insert.execute(params![s.host, s.date, s.bytes as i64, s.modified])?;
        }
    }
    tx.execute_batch("INSERT INTO events(host,day,kind)
        SELECT s.host,s.day,CASE WHEN b.host IS NULL THEN 'added' ELSE 'changed' END
        FROM scan s LEFT JOIN snapshots b USING(host,day)
        WHERE b.host IS NULL OR b.size!=s.size OR b.modified!=s.modified;
        INSERT INTO events(host,day,kind)
        SELECT host,day,'missing' FROM snapshots WHERE (host,day) NOT IN (SELECT host,day FROM scan);
        DELETE FROM snapshots WHERE (host,day) NOT IN (SELECT host,day FROM scan);
        INSERT INTO snapshots SELECT * FROM scan WHERE true ON CONFLICT(host,day)
        DO UPDATE SET size=excluded.size, modified=excluded.modified
        WHERE size!=excluded.size OR modified!=excluded.modified;
        DELETE FROM events WHERE id <= (SELECT id FROM events ORDER BY id DESC LIMIT 1 OFFSET 1000);")?;
    tx.commit()?;
    c.prepare("SELECT host,day,size,modified FROM snapshots ORDER BY day DESC,host")?
        .query_map([], |r| {
            Ok(CopyInfo {
                host: r.get(0)?,
                date: r.get(1)?,
                bytes: r.get::<_, i64>(2)? as u64,
                modified: r.get(3)?,
            })
        })?
        .collect()
}

#[derive(Default)]
pub struct Store(Option<Connection>, Option<Vec<CopyInfo>>);
impl Store {
    fn connection(&mut self) -> rusqlite::Result<&mut Connection> {
        if self.0.is_none() {
            self.0 = Some(db()?);
        }
        Ok(self.0.as_mut().expect("connection initialized"))
    }
    pub fn refresh(&mut self) -> Result<Vec<CopyInfo>> {
        let disk = archive::scan().map_err(|_| "Не удалось прочитать каталог снимков")?;
        if self.1.as_ref() == Some(&disk) {
            return Ok(disk);
        }
        self.connection()
            .and_then(|c| reconcile(c, disk))
            .inspect(|list| self.1 = Some(list.clone()))
            .map_err(|_| "Не удалось обновить индекс SQLite".into())
    }

    pub fn events(&mut self) -> Result<Vec<Event>> {
        self.connection()
            .and_then(|c| {
                c.prepare("SELECT at,host,day,kind FROM events ORDER BY id DESC LIMIT 1000")?
                    .query_map([], |r| {
                        Ok(Event {
                            at: r.get(0)?,
                            host: r.get(1)?,
                            date: r.get(2)?,
                            kind: r.get(3)?,
                        })
                    })?
                    .collect()
            })
            .map_err(|_| "Не удалось прочитать журнал".into())
    }
}
