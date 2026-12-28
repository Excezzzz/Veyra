use serde::Serialize;
#[cfg(unix)]
use std::path::PathBuf;
#[cfg(unix)]
use std::process::{Command, Stdio};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek, Write},
    path::{Component, Path},
};

#[cfg(unix)]
use std::os::unix::fs::{FileExt, MetadataExt, OpenOptionsExt};
#[cfg(unix)]
type Data = File;
#[cfg(windows)]
pub(crate) use crate::native::{Data, MemoryRead, home, root, safeguards, scan, space};
pub type Result<T> = std::result::Result<T, String>;
#[path = "nodes.rs"]
pub mod nodes;
pub use nodes::HOSTS;
#[cfg(unix)]
pub fn home() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").expect("HOME"))
}
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct CopyInfo {
    pub host: String,
    pub date: String,
    pub bytes: u64,
    pub modified: i64,
}
#[cfg(unix)]
fn valid(s: &str) -> bool {
    s.len() == 10
        && s.bytes().enumerate().all(|(i, b)| {
            if i == 4 || i == 7 {
                b == b'-'
            } else {
                b.is_ascii_digit()
            }
        })
}
#[cfg(unix)]
pub fn storage_link() -> PathBuf {
    home().join(".config/statusnik-backup/storage")
}
#[cfg(unix)]
pub fn root() -> PathBuf {
    let path = storage_link();
    if path.is_symlink() || path.exists() {
        path
    } else if home().join("Documents/backups").is_dir() {
        home().join("Documents/backups")
    } else {
        home().join("Backups/Veyra")
    }
}
#[cfg(unix)]
fn folder(h: &str) -> PathBuf {
    root().join(h)
}
#[cfg(unix)]
pub fn scan() -> io::Result<Vec<CopyInfo>> {
    scan_kind(false)
}
#[cfg(unix)]
pub fn safeguards() -> io::Result<Vec<CopyInfo>> {
    scan_kind(true)
}
#[cfg(unix)]
fn safeguard_id(id: &str) -> bool {
    id.strip_prefix("before-")
        .is_some_and(|s| s.len() == 19 && s.bytes().all(|c| c.is_ascii_digit()))
}
#[cfg(unix)]
fn scan_kind(safety: bool) -> io::Result<Vec<CopyInfo>> {
    let mut list = vec![];
    if root().is_symlink() {
        fs::metadata(root())?;
    }
    nodes::check()?;
    for &host in HOSTS.iter() {
        let dir = folder(host);
        if dir.is_symlink() {
            continue;
        }
        let entries = match fs::read_dir(dir) {
            Ok(v) => v,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        };
        for item in entries {
            let item = item?;
            let Ok(name) = item.file_name().into_string() else {
                continue;
            };
            let Some(date) = name
                .strip_prefix(&format!("{host}-"))
                .and_then(|s| s.strip_suffix(".tar.gz.age"))
                .filter(|s| if safety { safeguard_id(s) } else { valid(s) })
            else {
                continue;
            };
            let m = item.metadata()?;
            if m.is_file() && m.len() > 0 {
                list.push(CopyInfo {
                    host: host.into(),
                    date: date.into(),
                    bytes: m.len(),
                    modified: m.mtime(),
                });
            }
        }
    }
    list.sort_by(|a, b| b.date.cmp(&a.date).then(a.host.cmp(&b.host)));
    Ok(list)
}
#[derive(Clone, Serialize)]
pub struct Entry {
    pub name: String,
    pub bytes: u64,
    #[serde(skip)]
    start: u64,
}
pub struct Session {
    pub info: CopyInfo,
    pub files: Vec<Entry>,
    data: Data,
    stamp: (u64, u64, i64, i64),
}
#[cfg(unix)]
fn stamp(m: &fs::Metadata) -> (u64, u64, i64, i64) {
    (m.dev(), m.ino(), m.ctime(), m.ctime_nsec())
}
pub(crate) fn archive_budget(free: u64) -> u64 {
    free.saturating_sub((free / 4).max(512 << 20))
}
#[cfg(unix)]
pub(crate) fn space() -> io::Result<u64> {
    let mut v = std::mem::MaybeUninit::uninit();
    // statvfs initializes the output structure on success.
    if unsafe { libc::statvfs(c"/dev/shm".as_ptr(), v.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let v = unsafe { v.assume_init() };
    Ok(archive_budget(v.f_bavail.saturating_mul(v.f_frsize)))
}
fn index<R: Read>(source: R) -> io::Result<(Data, Vec<Entry>)> {
    #[cfg(unix)]
    let mut data = tempfile::tempfile_in("/dev/shm")?;
    #[cfg(windows)]
    let mut data = Data::default();
    let limit = space()?;
    let mut decoder =
        flate2::read::MultiGzDecoder::new(io::BufReader::with_capacity(256 * 1024, source));
    let mut buf = vec![0; 256 * 1024];
    let mut total = 0;
    loop {
        let n = decoder.read(&mut buf)?;
        if n == 0 {
            break;
        }
        total += n as u64;
        if total > limit {
            return Err(io::Error::other("size"));
        }
        #[cfg(windows)]
        {
            let buffer = data.get_mut();
            if total as usize > buffer.capacity() {
                let target = total.next_multiple_of(16 << 20).min(limit) as usize;
                buffer
                    .try_reserve_exact(target - buffer.len())
                    .map_err(io::Error::other)?;
            }
        }
        data.write_all(&buf[..n])?;
    }
    data.rewind()?;
    let mut files: BTreeMap<String, Entry> = BTreeMap::new();
    let mut archive = tar::Archive::new(&mut data);
    for item in archive.entries_with_seek()? {
        let item = item?;
        #[cfg(windows)]
        if item.path_bytes().contains(&b'\\') {
            return Err(io::Error::other("Invalid Windows path"));
        }
        let path = item.path()?;
        if path
            .components()
            .any(|c| !matches!(c, Component::Normal(_)))
            || path.as_os_str().as_encoded_bytes().len() > 4096
        {
            return Err(io::Error::other("path"));
        }
        let kind = item.header().entry_type();
        if kind.is_hard_link() {
            let name = path.to_str().ok_or(io::Error::other("name"))?.to_owned();
            let link = item.link_name()?.ok_or(io::Error::other("target"))?;
            let src = files
                .get(link.to_str().ok_or(io::Error::other("name"))?)
                .ok_or(io::Error::other("unknown target"))?;
            if files.len() >= 100000 || files.contains_key(&name) {
                return Err(io::Error::other("entry"));
            }
            files.insert(
                name.clone(),
                Entry {
                    name,
                    start: src.start,
                    bytes: src.bytes,
                },
            );
            continue;
        }
        if !kind.is_file() {
            continue;
        }
        let name = path.to_str().ok_or(io::Error::other("name"))?.to_owned();
        let start = item.raw_file_position();
        if start > total
            || item.size() > total - start
            || files.len() >= 100000
            || files.contains_key(&name)
        {
            return Err(io::Error::other("entry"));
        }
        files.insert(
            name.clone(),
            Entry {
                name,
                start,
                bytes: item.size(),
            },
        );
    }
    if files.is_empty() {
        return Err(io::Error::other("empty"));
    }
    Ok((data, files.into_values().collect()))
}
#[derive(Serialize)]
pub struct Preview {
    pub kind: &'static str,
    pub pages: u64,
    pub text: String,
}

// Complete UTF-8 characters on the page where they start.
fn text_page(buf: &[u8], continued: bool, step: usize) -> &[u8] {
    let boundary = |mut i: usize| {
        let end = (i + 3).min(buf.len());
        while i < end && buf[i] & 0xc0 == 0x80 {
            i += 1;
        }
        i
    };
    let start = if continued { boundary(0) } else { 0 };
    &buf[start..boundary(step.min(buf.len()))]
}
impl Session {
    #[allow(dead_code)]
    pub(crate) fn live(name: &str, bytes: &[u8]) -> io::Result<Self> {
        let len = bytes.len() as u64;
        if len > space()? {
            return Err(io::Error::other("memory"));
        }
        #[cfg(unix)]
        let mut data = tempfile::tempfile_in("/dev/shm")?;
        #[cfg(windows)]
        let mut data = Data::default();
        data.write_all(bytes)?;
        Ok(Self {
            #[cfg(unix)]
            stamp: stamp(&data.metadata()?),
            #[cfg(windows)]
            stamp: (0, 0, 0, 0),
            data,
            info: CopyInfo {
                host: String::new(),
                date: String::new(),
                bytes: len,
                modified: 0,
            },
            files: vec![Entry {
                name: name.to_owned(),
                bytes: len,
                start: 0,
            }],
        })
    }

    /// Compare entries in index order on the archive worker. Never materialize
    /// either entire file or store fingerprints of sensitive contents.
    pub fn changes_since(&self, older: &Session) -> io::Result<Vec<bool>> {
        let mut a = vec![0; 65536];
        let mut b = vec![0; a.len()];
        self.files
            .iter()
            .map(|new| {
                let Ok(i) = older.files.binary_search_by(|old| old.name.cmp(&new.name)) else {
                    return Ok(true);
                };
                let old = &older.files[i];
                if old.bytes != new.bytes {
                    return Ok(true);
                }
                let mut offset = 0;
                while offset < new.bytes {
                    let n = (new.bytes - offset).min(a.len() as u64) as usize;
                    self.data.read_exact_at(&mut a[..n], new.start + offset)?;
                    older.data.read_exact_at(&mut b[..n], old.start + offset)?;
                    if a[..n] != b[..n] {
                        return Ok(true);
                    }
                    offset += n as u64;
                }
                Ok(false)
            })
            .collect()
    }

    #[allow(dead_code)]
    pub fn window(&self, e: &Entry, offset: u64, len: usize) -> io::Result<Vec<u8>> {
        let mut bytes = vec![0; len.min(e.bytes.saturating_sub(offset) as usize)];
        if !bytes.is_empty() {
            self.data.read_exact_at(&mut bytes, e.start + offset)?
        }
        Ok(bytes)
    }
    #[allow(dead_code)]
    pub fn prefix(&self, e: &Entry, b: &mut [u8]) -> io::Result<()> {
        let n = b.len().min(e.bytes as usize);
        self.data.read_exact_at(&mut b[..n], e.start)
    }
    #[allow(dead_code)]
    #[cfg(unix)]
    pub fn reader(&self, e: &Entry) -> io::Result<impl Read> {
        let mut f = self.data.try_clone()?;
        f.seek(io::SeekFrom::Start(e.start))?;
        Ok(f.take(e.bytes))
    }
    #[cfg(unix)]
    pub fn path(&self) -> PathBuf {
        folder(&self.info.host).join(format!("{}-{}.tar.gz.age", self.info.host, self.info.date))
    }
    #[cfg(windows)]
    pub fn reader(&self, e: &Entry) -> io::Result<impl Read + '_> {
        Ok(&self.data.get_ref()[e.start as usize..(e.start + e.bytes) as usize])
    }
    #[cfg(windows)]
    pub fn open(host: &str, date: &str) -> Result<Self> {
        let (info, path, key, stamp) = crate::native::snapshot(host, date)?;
        let key = crate::store::identity(&key).map_err(|_| "Invalid age key")?;
        let file = File::open(&path).map_err(|_| "Archive unavailable")?;
        let source = age::Decryptor::new(io::BufReader::new(file))
            .map_err(|_| "Invalid archive")?
            .decrypt(std::iter::once(&key as &dyn age::Identity))
            .map_err(|_| "Wrong identity")?;
        let (data, files) =
            index(source).map_err(|_| "Invalid archive or memory limit exceeded")?;
        if files.iter().any(|e| !crate::native::safe_name(&e.name)) {
            return Err("Unsafe Windows filename".into());
        }
        let session = Self {
            data,
            files,
            info,
            stamp,
        };
        if !session.unchanged() {
            return Err("Snapshot changed".into());
        }
        Ok(session)
    }
    #[cfg(windows)]
    pub fn unchanged(&self) -> bool {
        crate::native::snapshot(&self.info.host, &self.info.date)
            .is_ok_and(|(_, _, _, s)| s == self.stamp)
    }
    pub fn revision(&self) -> String {
        let (device, inode, seconds, nanos) = self.stamp;
        format!("{device}-{inode}-{seconds}-{nanos}")
    }
    #[cfg(unix)]
    pub fn unchanged(&self) -> bool {
        fs::symlink_metadata(self.path()).is_ok_and(|m| stamp(&m) == self.stamp)
    }
    #[cfg(unix)]
    pub fn open(host: &str, date: &str) -> Result<Self> {
        let info = if safeguard_id(date) {
            safeguards()
        } else {
            scan()
        }
        .map_err(|_| "Ошибка чтения каталога")?
        .into_iter()
        .find(|x| x.host == host && x.date == date)
        .ok_or("Снимок не найден")?;
        let key = home().join(".config/statusnik-backup/identity");
        if !fs::symlink_metadata(&key).is_ok_and(|m| {
            m.is_file() && m.uid() == unsafe { libc::getuid() } && m.mode() & 0o077 == 0
        }) {
            return Err("Проверьте владельца ключа age и права 0600".into());
        }
        let path = folder(host).join(format!("{host}-{date}.tar.gz.age"));
        Self::decrypt(info, &path, &key)
    }
    #[cfg(unix)]
    pub fn decrypt(info: CopyInfo, path: &Path, key: &Path) -> Result<Self> {
        let input = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(path)
            .map_err(|_| "Архив недоступен")?;
        let stamp = stamp(&input.metadata().map_err(|_| "Ошибка чтения")?);
        let mut child = Command::new(home().join(".local/bin/age"))
            .arg("-d")
            .arg("-i")
            .arg(key)
            .stdin(input)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| "Не удалось запустить age")?;
        let result = index(child.stdout.take().unwrap());
        if !child.wait().is_ok_and(|s| s.success()) {
            return Err("Не удалось расшифровать архив. Проверьте ключ и свободную память.".into());
        }
        let (data, files) = result.map_err(|_| "Архив повреждён или превышает лимит памяти")?;
        Ok(Self {
            info,
            files,
            data,
            stamp,
        })
    }
    pub fn copy(&self, e: &Entry, out: &mut File) -> io::Result<()> {
        let mut buf = vec![0; 128 * 1024];
        let mut done = 0;
        while done < e.bytes {
            let n = (e.bytes - done).min(buf.len() as u64) as usize;
            self.data.read_exact_at(&mut buf[..n], e.start + done)?;
            out.write_all(&buf[..n])?;
            done += n as u64;
        }
        Ok(())
    }
    pub fn preview(&self, e: &Entry, page: u32) -> io::Result<Preview> {
        const STEP: u64 = 16384;
        let pos = u64::from(page) * STEP;
        if page > 0 && pos >= e.bytes {
            return Err(io::Error::other("page out of range"));
        }
        let mut buf = vec![0; (e.bytes - pos).min(STEP + 3) as usize];
        self.data.read_exact_at(&mut buf, e.start + pos)?;
        if page == 0 && buf.starts_with(b"SQLite format 3\0") {
            if e.bytes > space()? {
                return Err(io::Error::other("memory"));
            }
            #[cfg(unix)]
            let temp = {
                let mut temp = tempfile::NamedTempFile::new_in("/dev/shm")?;
                self.copy(e, temp.as_file_mut())?;
                temp
            };
            let tables = || -> rusqlite::Result<Vec<String>> {
                #[cfg(unix)]
                let db = rusqlite::Connection::open_with_flags(
                    temp.path(),
                    rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
                )?;
                #[cfg(windows)]
                let db = {
                    let mut db = rusqlite::Connection::open_in_memory()?;
                    let bytes =
                        &self.data.get_ref()[e.start as usize..(e.start + e.bytes) as usize];
                    db.deserialize_read_exact(rusqlite::MAIN_DB, bytes, bytes.len(), true)?;
                    let start = std::time::Instant::now();
                    db.progress_handler(20000, Some(move || start.elapsed().as_secs() >= 5))?;
                    db
                };
                db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA query_only=ON")?;
                let mut stmt=db.prepare("SELECT substr(coalesce(sql,name),1,4096) FROM sqlite_schema WHERE type IN ('table','index','view') ORDER BY type DESC,name LIMIT 257")?;
                stmt.query_map([], |r| r.get(0))?.collect()
            };
            let mut list = tables().map_err(io::Error::other)?;
            if list.len() > 256 {
                list[256] = "… Показаны первые 256 объектов".into();
            }
            return Ok(Preview {
                kind: "SQLite",
                pages: 1,
                text: list.join(";\n\n"),
            });
        }
        let pages = e.bytes.div_ceil(STEP).max(1);
        let part = text_page(&buf, page > 0, STEP as usize);
        if part.iter().any(|b| matches!(*b,0..=8|14..=31|127)) || std::str::from_utf8(part).is_err()
        {
            return Ok(Preview {
                kind: "Binary",
                pages: 1,
                text: String::new(),
            });
        }
        Ok(Preview {
            kind: "Текст",
            pages,
            text: String::from_utf8_lossy(part).into_owned(),
        })
    }
    pub fn export(&self, e: &Entry, path: &Path) -> Result<()> {
        let mut options = OpenOptions::new();
        #[cfg(unix)]
        options.mode(0o600);
        let mut out = options
            .write(true)
            .create_new(true)
            .open(path)
            .map_err(|_| "Выберите новое имя. Файлы не перезаписываются.")?;
        if self.copy(e, &mut out).and_then(|_| out.sync_all()).is_err() {
            let _ = fs::remove_file(path);
            return Err("Ошибка записи".into());
        }
        Ok(())
    }
}
