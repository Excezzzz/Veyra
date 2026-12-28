use crate::{backup, connect, plans::Job, store};
use anyhow::{Context, Result, ensure};
use eframe::egui;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{self, Read, Seek, Write},
    os::windows::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    thread,
};

// Field order and serialized defaults are part of the Linux worker signature.
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Plan {
    title: String,
    containers: Vec<String>,
    base: String,
    mount: String,
    file: String,
    #[serde(default)]
    volume: String,
    #[serde(default)]
    single: bool,
    #[serde(default)]
    tree: bool,
    #[serde(default)]
    check_proxy: bool,
}
#[derive(Default, Deserialize)]
#[serde(default)]
struct Profile {
    onboarded: bool,
    sources: Vec<String>,
    extra_sources: Vec<String>,
    restore: Vec<Plan>,
    required: Vec<String>,
    current: Vec<String>,
    legacy: Option<[String; 2]>,
    conditional: BTreeMap<String, Vec<String>>,
    json_file: String,
    postgres: Option<[String; 4]>,
}

fn under<'a>(name: &'a str, base: &str) -> Option<&'a str> {
    name.strip_prefix(base)?.strip_prefix('/')
}
fn sqlite_integrity(bytes: &[u8]) -> Result<()> {
    let mut db = rusqlite::Connection::open_in_memory()?;
    db.deserialize_read_exact(rusqlite::MAIN_DB, bytes, bytes.len(), true)?;
    db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA query_only=ON; PRAGMA temp_store=MEMORY")?;
    let started = std::time::Instant::now();
    db.progress_handler(20000, Some(move || started.elapsed().as_secs() > 60))?;
    ensure!(
        db.query_row("PRAGMA integrity_check", [], |row| row.get::<_, String>(0))? == "ok",
        "SQLite integrity check failed"
    );
    db.query_row(
        "SELECT 1 FROM sqlite_schema WHERE type='table' LIMIT 1",
        [],
        |_| Ok(()),
    )?;
    Ok(())
}
fn sidecar(name: &str) -> bool {
    ["-wal", "-shm", "-journal"]
        .iter()
        .any(|suffix| name.to_ascii_lowercase().ends_with(suffix))
}
fn database(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    [".db", ".sqlite", ".sqlite3", "-wal", "-shm", "-journal"]
        .iter()
        .any(|suffix| lower.ends_with(suffix))
}
impl Profile {
    fn data(&self, name: &str) -> Option<Plan> {
        let (base, file) = name.split_once('/')?;
        let root = match base {
            "custom" => "~",
            "server-root" => "",
            _ => return None,
        };
        let sources = if self.onboarded {
            &self.sources
        } else {
            &self.extra_sources
        };
        if name.len() > 4096
            || name.chars().any(char::is_control)
            || database(name)
            || file.split('/').any(|p| {
                p.is_empty()
                    || p.starts_with('.')
                    || matches!(p, "backups" | "statusnik-vault" | "statusnik-backup")
            })
            || self.restore.iter().any(|p| under(name, &p.base).is_some())
            || !sources.iter().any(|source| {
                let path = match source.strip_prefix('/') {
                    Some(abs) => format!("server-root/{abs}"),
                    None => format!("custom/{source}"),
                };
                name == path || under(name, &path).is_some()
            })
        {
            return None;
        }
        Some(Plan {
            title: String::new(),
            containers: vec![],
            base: base.into(),
            mount: format!("{root}/{file}"),
            file: file.into(),
            volume: String::new(),
            single: true,
            tree: false,
            check_proxy: false,
        })
    }

    fn validate(&self, index: &store::Index) -> Result<()> {
        let has = |p: &str| index.keys().any(|name| name.starts_with(p));
        let mut required: Vec<_> = self.required.iter().collect();
        if self
            .legacy
            .as_ref()
            .is_none_or(|[prev, now]| !has(prev) || has(now))
        {
            required.extend(&self.current);
        }
        for (prefix, files) in &self.conditional {
            if has(prefix) {
                required.extend(files);
            }
        }
        ensure!(
            required
                .iter()
                .all(|n| index.get(*n).is_some_and(|s| *s > 0)),
            "Missing required server data"
        );
        Ok(())
    }
}

const DATA: usize = usize::MAX;
#[derive(Clone)]
struct Target {
    id: usize,
    plan: Plan,
    narrowed: bool,
    count: usize,
    bytes: u64,
}
impl Target {
    fn main(&self) -> String {
        format!("{}/{}", self.plan.base, self.plan.file)
    }
    fn relative<'a>(&self, name: &'a str) -> Option<&'a str> {
        under(name, &self.plan.base).filter(|n| self.plan.tree || *n == self.plan.file)
    }
    fn new(profile: &Profile, index: &store::Index, id: usize, path: Option<&str>) -> Result<Self> {
        let mut plan = if id == DATA {
            profile
                .data(path.context("Choose a file")?)
                .context("Outside permitted data sources")?
        } else {
            let p = profile.restore.get(id).context("Unknown service")?;
            ensure!(!p.containers.is_empty(), "Missing service containers");
            p.clone()
        };
        if let Some(name) = path {
            let file = under(name, &plan.base).context("Outside service scope")?;
            ensure!(
                name.len() <= 4096
                    && (file == plan.file || (plan.tree && !plan.single && !plan.check_proxy)),
                "Outside service scope"
            );
            plan.file = file.into();
            plan.tree = false;
        }
        let mut target = Self {
            id,
            plan,
            narrowed: path.is_some(),
            bytes: 0,
            count: 0,
        };
        ensure!(
            index.get(&target.main()).is_some_and(|s| *s > 0),
            "Missing or empty main file"
        );
        for (name, size) in index {
            if let Some(rel) = target.relative(name) {
                ensure!(
                    !rel.split('/').any(|p| p == ".statusnik-complete"),
                    "Reserved worker filename"
                );
                ensure!(
                    !sidecar(rel),
                    "SQLite sidecars cannot be restored separately"
                );
                target.bytes = target.bytes.checked_add(*size).context("Size overflow")?;
                target.count += 1;
            }
        }
        ensure!(
            target.bytes < 4 << 30,
            "Worker restore limit is under 4 GiB"
        );
        Ok(target)
    }
    fn command(&self, alias: &str, apply: bool) -> Result<String> {
        let signature = Sha256::digest(serde_json::to_vec(&self.plan)?);
        let mode = if apply { "apply" } else { "check" };
        let suffix = if self.narrowed { "-file" } else { "" };
        let hash = connect::HASH;
        // Only the validated alias, counts and hashes enter the remote shell.
        Ok(format!(
            r#"set -eu
umask 077
f="$HOME/.local/bin/statusnik-backup"
test -f "$f" && test ! -L "$f" || exit 1
echo '{hash}  '"$f" | sha256sum -c - >/dev/null
exec "$f" receive {} {} {} {mode}{suffix} {signature:x} {alias}"#,
            self.id, self.bytes, self.count
        ))
    }
}

struct Snapshot {
    job: Job,
    archive: PathBuf,
    alias: String,
    endpoint: String,
    profile: Profile,
    pin: String,
    recipient: String,
    revision: [u8; 32],
    index: store::Index,
}

// Deny concurrent writers and replacements while verifying and streaming.
fn locked(path: &Path) -> Result<File> {
    ensure!(
        path.symlink_metadata()?.is_file(),
        "Choose a regular snapshot file"
    );
    Ok(File::options().read(true).share_mode(1).open(path)?)
}
fn digest(file: &mut File) -> Result<[u8; 32]> {
    let mut hash = Sha256::new();
    io::copy(file, &mut hash)?;
    file.rewind()?;
    Ok(hash.finalize().into())
}
fn matches_node(alias: &str, archive: &Path) -> bool {
    archive
        .file_name()
        .and_then(|n| n.to_str())
        .and_then(|n| n.strip_prefix(alias))
        .and_then(|n| n.strip_prefix('-'))
        .and_then(|n| n.strip_suffix(".tar.gz.age"))
        .is_some_and(|stamp| {
            let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
            digits(stamp)
                || stamp
                    .strip_prefix("before-")
                    .is_some_and(|s| s.len() == 19 && digits(s))
                || stamp.len() == 10
                    && stamp.bytes().enumerate().all(|(i, b)| {
                        if matches!(i, 4 | 7) {
                            b == b'-'
                        } else {
                            b.is_ascii_digit()
                        }
                    })
        })
}

fn visit(
    file: &mut File,
    key: &age::x25519::Identity,
    mut process: impl FnMut(&str, u64, &mut dyn Read) -> Result<()>,
) -> Result<()> {
    file.rewind()?;
    let input = age::Decryptor::new(io::BufReader::new(file))?
        .decrypt(std::iter::once(key as &dyn age::Identity))?;
    let mut decoded = flate2::read::MultiGzDecoder::new(input);
    for entry in tar::Archive::new(&mut decoded).entries()? {
        let mut entry = entry?;
        if entry.header().entry_type().is_file() {
            let name = String::from_utf8(entry.path_bytes().into_owned())?;
            process(&name, entry.size(), &mut entry)?;
        }
    }
    io::copy(&mut decoded, &mut io::sink())?;
    Ok(())
}

impl Snapshot {
    fn open(job: Job, archive: PathBuf) -> Result<Self> {
        ensure!(
            !job.profile.with_extension("sources-pending").try_exists()?,
            "Finish the pending source update first"
        );
        job.validate()?;
        let bytes = fs::read(&job.profile)?;
        let pin = format!("{:x}", Sha256::digest(&bytes));
        let (alias, _, addr, port) = job.endpoint(Some(&pin))?;
        ensure!(
            matches_node(alias, &archive),
            "Choose a snapshot named for this node"
        );
        let profile: Profile = serde_json::from_slice(&bytes)?;
        let key = store::identity(&job.key)?;
        let mut file = locked(&archive)?;
        let revision = digest(&mut file)?;
        let index = store::scan(&archive, &key, None)?;
        profile.validate(&index)?;
        Ok(Self {
            alias: alias.into(),
            endpoint: format!("{}@{addr}:{port}", job.user),
            job,
            archive,
            profile,
            pin,
            recipient: key.to_public().to_string(),
            revision,
            index,
        })
    }

    fn inspect(
        &self,
        file: &mut File,
        key: &age::x25519::Identity,
        target: &Target,
    ) -> Result<[u8; 32]> {
        let mut main = None;
        let main_path = target.main();
        visit(file, key, |name, size, input| {
            let selected = target.relative(name).is_some();
            let json = name == self.profile.json_file;
            let pg = self.profile.postgres.as_ref().is_some_and(|p| p[3] == name);
            if !selected && !json && !pg {
                return Ok(());
            }
            let mut prefix = [0; 16];
            let n = size.min(16) as usize;
            input.read_exact(&mut prefix[..n])?;
            if selected && &prefix == b"SQLite format 3\0" {
                ensure!(
                    target.id != DATA && !json && !pg && size <= 128 << 20,
                    "SQLite restore requires a configured service and at most 128 MiB"
                );
                let mut bytes = Vec::with_capacity(size as usize);
                bytes.extend_from_slice(&prefix);
                input.read_to_end(&mut bytes)?;
                ensure!(bytes.len() as u64 == size, "Truncated database");
                sqlite_integrity(&bytes)?;
                if name == main_path {
                    main = Some(Sha256::digest(&bytes).into());
                }
                return Ok(());
            }
            ensure!(!selected || !database(name), "Invalid SQLite header");
            ensure!(
                !pg || prefix.starts_with(b"PGDMP"),
                "Invalid PostgreSQL dump"
            );
            let mut body = prefix[..n].chain(input);
            if json {
                ensure!(size < 16 << 20, "Profile JSON too large");
                let mut bytes = Vec::new();
                body.read_to_end(&mut bytes)?;
                ensure!(
                    serde_json::from_slice::<serde_json::Value>(&bytes)?.is_object(),
                    "Invalid profile JSON"
                );
                ensure!(bytes.len() as u64 == size, "Incomplete profile JSON");
                if name == main_path {
                    main = Some(Sha256::digest(bytes).into());
                }
            } else if selected && name == main_path {
                let mut hash = Sha256::new();
                ensure!(
                    io::copy(&mut body, &mut hash)? == size,
                    "Truncated main file"
                );
                main = Some(hash.finalize().into());
            }
            Ok(())
        })?;
        main.context("Recovery point lacks the main file")
    }

    fn run(&self, target: &Target, confirmation: Option<String>) -> Result<Outcome> {
        if let Some(ref typed) = confirmation {
            ensure!(typed == &self.alias, "Type the node name exactly");
        }
        let mut file = locked(&self.archive)?;
        ensure!(
            digest(&mut file)? == self.revision,
            "Snapshot changed. Reload it."
        );
        let key = store::identity(&self.job.key)?;
        ensure!(
            key.to_public().to_string() == self.recipient,
            "Identity changed. Reload the snapshot."
        );
        self.inspect(&mut file, &key, target)?;
        self.send(target, None)?;
        if confirmation.is_none() {
            return Ok(Outcome::Checked);
        }
        let mut job = self.job.clone();
        job.folder.push("before-restore");
        fs::create_dir_all(&job.folder)?;
        let saved = job
            .collect(Some((&self.pin, &self.recipient)))
            .context("Recovery backup failed")?;
        let mut backup = locked(&saved)?;
        let index = store::scan(&saved, &key, None)?;
        self.profile.validate(&index)?;
        ensure!(
            index.get(&target.main()).is_some_and(|s| *s > 0),
            "Empty or missing recovery file"
        );
        let previous = self.inspect(&mut backup, &key, target)?;
        self.send(target, Some((&mut file, &key, previous)))
            .with_context(|| {
                format!(
                    "Restore unconfirmed. Check the server before retrying. Backup at {}",
                    saved.display()
                )
            })?;
        Ok(Outcome::Restored(saved))
    }

    fn send(
        &self,
        target: &Target,
        payload: Option<(&mut File, &age::x25519::Identity, [u8; 32])>,
    ) -> Result<()> {
        let (alias, _, addr, port) = self.job.endpoint(Some(&self.pin))?;
        let remote = target.command(alias, payload.is_some())?;
        let (mut cmd, source) = self.job.ssh(addr, port, &remote)?;
        let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::null()).spawn()?;
        let write = (|| -> Result<()> {
            let mut out = child.stdin.take().context("Missing SSH input")?;
            if target.narrowed {
                let path = target.main();
                out.write_all(&(path.len() as u32).to_be_bytes())?;
                out.write_all(path.as_bytes())?;
            }
            if let Some((file, key, previous)) = payload {
                if target.id == DATA {
                    out.write_all(&previous)?;
                    visit(file, key, |name, size, input| {
                        if target.relative(name).is_some() {
                            ensure!(
                                size == target.bytes && io::copy(input, &mut out)? == size,
                                "Truncated restore data"
                            );
                        }
                        Ok(())
                    })?;
                } else {
                    let mut tar = tar::Builder::new(out);
                    visit(file, key, |name, size, input| {
                        if let Some(rel) = target.relative(name) {
                            append(&mut tar, rel, size, input)?;
                        }
                        Ok(())
                    })?;
                    append(&mut tar, ".statusnik-complete", 0, io::empty())?;
                    tar.finish()?;
                }
            }
            Ok(())
        })();
        let status = child.wait()?;
        write?;
        ensure!(
            status.success(),
            "Worker refused restore or SSH failed. Check host key, worker version, profile, access and disk space."
        );
        ensure!(
            backup::route(addr, &self.job.adapter)? == source,
            "VPN route changed"
        );
        Ok(())
    }
}
fn append<W: Write>(
    tar: &mut tar::Builder<W>,
    name: &str,
    size: u64,
    input: impl Read,
) -> Result<()> {
    let mut header = tar::Header::new_gnu();
    header.set_size(size);
    header.set_mode(0o600);
    header.set_cksum();
    tar.append_data(&mut header, name, input)?;
    Ok(())
}

enum Outcome {
    Loaded(Arc<Snapshot>),
    Checked,
    Restored(PathBuf),
}
#[derive(Default)]
pub struct Panel {
    task: Option<thread::JoinHandle<Result<Outcome>>>,
    snapshot: Option<Arc<Snapshot>>,
    target: Option<Target>,
    filter: String,
    checked: bool,
    confirm: String,
    status: String,
}
impl Panel {
    pub fn focus(&mut self, path: String) {
        *self = Self {
            filter: path,
            ..Default::default()
        };
    }
    pub fn busy(&self) -> bool {
        self.task.as_ref().is_some_and(|t| !t.is_finished())
    }
    fn start(
        &mut self,
        ui: &egui::Ui,
        status: &str,
        work: impl FnOnce() -> Result<Outcome> + Send + 'static,
    ) {
        self.checked = false;
        self.confirm.clear();
        self.status = status.into();
        let ctx = ui.ctx().clone();
        self.task = Some(thread::spawn(move || {
            let result = work();
            ctx.request_repaint();
            result
        }));
    }
    fn select(&mut self, result: Result<Target>) {
        self.checked = false;
        self.confirm.clear();
        self.status.clear();
        self.target = match result {
            Ok(target) => Some(target),
            Err(e) => {
                self.status = e.to_string();
                None
            }
        };
    }
    pub fn show(&mut self, ui: &mut egui::Ui, job: &Job, archive: &Path) {
        ui.heading("Restore to server");
        if self.busy() {
            ui.spinner();
            ui.label(&self.status);
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(200));
            return;
        }
        if let Some(handle) = self.task.take() {
            let result = handle
                .join()
                .unwrap_or_else(|_| Err(anyhow::anyhow!("Interrupted. Verify server state.")));
            self.status = match result {
                Ok(Outcome::Loaded(snapshot)) => {
                    self.snapshot = Some(snapshot);
                    String::new()
                }
                Ok(Outcome::Checked) => {
                    self.checked = true;
                    "Check passed. No server files changed.".into()
                }
                Ok(Outcome::Restored(path)) => {
                    format!("Restored. Encrypted recovery copy at {}", path.display())
                }
                Err(e) => format!("{e:#}"),
            };
        }
        if self
            .snapshot
            .as_ref()
            .is_some_and(|s| s.job != *job || s.archive != archive)
        {
            let status = if self.checked {
                String::new()
            } else {
                std::mem::take(&mut self.status)
            };
            *self = Self {
                status,
                ..Default::default()
            };
        }
        if !self.status.is_empty() {
            ui.label(&self.status);
        }
        if archive.as_os_str().is_empty() || job.profile.as_os_str().is_empty() {
            ui.label("Choose a server profile and an encrypted snapshot first.");
            return;
        }
        ui.label(archive.display().to_string());
        ui.label(format!(
            "Profile   {}   ·   VPN   {}",
            job.profile.display(),
            job.adapter
        ));
        if ui.button("Load and verify snapshot").clicked() {
            let filter = std::mem::take(&mut self.filter);
            self.focus(filter);
            let job = job.clone();
            let archive = archive.to_owned();
            self.start(ui, "Verifying snapshot…", move || {
                Ok(Outcome::Loaded(Arc::new(Snapshot::open(job, archive)?)))
            });
            return;
        }
        let Some(s) = self.snapshot.clone() else {
            return;
        };
        ui.separator();
        ui.strong(format!("{}   ·   {}", s.alias, s.endpoint));
        if let Some(target) = self.target.clone() {
            ui.label(format!(
                "{}   ·   {} files   ·   {} bytes",
                target.main(),
                target.count,
                target.bytes
            ));
            ui.label(format!("Destination   {}", target.plan.mount));
            if target.plan.tree {
                ui.label("The full service tree in this snapshot will be written.");
            }
            if target.id != DATA {
                ui.label(format!(
                    "Service   {}   ·   Containers will restart   {}",
                    target.plan.title,
                    target.plan.containers.join(", ")
                ));
            }
            if ui.button("Change selection").clicked() {
                self.target = None;
                self.checked = false;
                self.confirm.clear();
                self.status.clear();
                return;
            }
            if !self.checked {
                if ui.button("Check on server without changes").clicked() {
                    self.start(ui, "Checking snapshot and server…", move || {
                        s.run(&target, None)
                    });
                }
                return;
            }
            ui.label(format!(
                "Existing data will be overwritten after a fresh encrypted backup in {}.",
                job.folder.join("before-restore").display()
            ));
            ui.label(format!("Type {} to confirm", s.alias));
            ui.text_edit_singleline(&mut self.confirm);
            if ui
                .add_enabled(
                    self.confirm == s.alias,
                    egui::Button::new("Back up and restore"),
                )
                .clicked()
            {
                let typed = std::mem::take(&mut self.confirm);
                self.start(
                    ui,
                    "Rechecking, backing up and restoring. Keep Veyra open…",
                    move || s.run(&target, Some(typed)),
                );
            }
            return;
        }
        for (id, p) in s.profile.restore.iter().enumerate() {
            if ui
                .button(format!("Restore service   ·   {}", p.title))
                .clicked()
            {
                self.select(Target::new(&s.profile, &s.index, id, None));
            }
        }
        ui.label("Single file   ·   SQLite requires a configured service.");
        ui.add(egui::TextEdit::singleline(&mut self.filter).hint_text("Filter by archive path"));
        let mut shown = 0;
        egui::ScrollArea::vertical()
            .max_height(280.)
            .show(ui, |ui| {
                for (name, size) in &s.index {
                    if *size == 0 || !name.contains(&self.filter) || sidecar(name) {
                        continue;
                    }
                    let mut choice = |id, label: String| {
                        if ui.selectable_label(false, label).clicked() {
                            self.select(Target::new(&s.profile, &s.index, id, Some(name)));
                        }
                        shown += 1;
                    };
                    if s.profile.data(name).is_some() {
                        choice(DATA, name.clone());
                    }
                    for (id, p) in s.profile.restore.iter().enumerate() {
                        if under(name, &p.base).is_some_and(|file| {
                            file == p.file || (p.tree && !p.single && !p.check_proxy)
                        }) {
                            choice(id, format!("{}   ·   {name}", p.title));
                        }
                    }
                    if shown >= 100 {
                        ui.weak("Filter to see more files.");
                        break;
                    }
                }
                if shown == 0 {
                    ui.weak("No eligible files match this profile and filter.");
                }
            });
    }
}

// Exercise only the local half of the protocol. Never create an SSH process here.
