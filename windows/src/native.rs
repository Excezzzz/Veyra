//! Windows services behind the same GPUI desktop used on Linux.
use crate::{
    Session,
    archive::{CopyInfo, nodes::Node},
    connect, desktop,
    plans::{self, Job, Plan, Schedule},
    store,
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
type Response<T> = Result<T, String>;
pub type Data = io::Cursor<Vec<u8>>;
pub trait MemoryRead {
    fn read_exact_at(&self, out: &mut [u8], pos: u64) -> io::Result<()>;
}
impl MemoryRead for Data {
    fn read_exact_at(&self, out: &mut [u8], pos: u64) -> io::Result<()> {
        self.get_ref()
            .get(pos as usize..)
            .ok_or(io::ErrorKind::UnexpectedEof)?
            .read_exact(out)
    }
}
pub fn space() -> io::Result<u64> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut status = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    if unsafe { GlobalMemoryStatusEx(&mut status) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(memory_budget(status.ullAvailPhys, status.ullAvailPageFile))
}
fn memory_budget(available: u64, commit: u64) -> u64 {
    crate::archive::archive_budget(available.min(commit))
}
pub fn home() -> PathBuf {
    PathBuf::from(std::env::var_os("LOCALAPPDATA").expect("LOCALAPPDATA")).join("Veyra")
}
fn config() -> PathBuf {
    home().join(".config/statusnik-backup")
}
pub fn root() -> PathBuf {
    fs::read_to_string(config().join("storage"))
        .map(PathBuf::from)
        .unwrap_or_else(|_| home().join("Backups"))
}
fn key() -> PathBuf {
    let initial = config().join("identity");
    read_plans()
        .ok()
        .and_then(|ps| {
            ps.into_iter()
                .find(|p| p.job.key.starts_with(config().join("identities")))
                .map(|p| p.job.key)
        })
        .unwrap_or(initial)
}
pub fn safe_name(name: &str) -> bool {
    !name.contains(['\\', ':', '<', '>', '"', '|', '?', '*'])
        && !name.chars().any(char::is_control)
        && name.split('/').all(|c| {
            let stem = c
                .split('.')
                .next()
                .unwrap_or("")
                .trim_end()
                .to_ascii_uppercase();
            !c.is_empty()
                && !c.ends_with(['.', ' '])
                && !matches!(
                    stem.as_str(),
                    "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
                )
                && !((stem.starts_with("COM") || stem.starts_with("LPT"))
                    && stem.chars().count() == 4
                    && stem.ends_with([
                        '0', '1', '2', '3', '4', '5', '6', '7', '8', '9', '¹', '²', '³',
                    ]))
        })
}
fn read_plans() -> io::Result<Vec<Plan>> {
    let file = match fs::File::open(home().join("plans.json")) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(vec![]),
        Err(e) => return Err(e),
    };
    if file.metadata()?.len() > 16 << 20 {
        return Err(io::Error::other("Invalid schedule"));
    }
    Ok(serde_json::from_reader(file)?)
}
fn alias(p: &Plan) -> &str {
    p.job
        .profile
        .file_stem()
        .and_then(|n| n.to_str())
        .unwrap_or_default()
}
pub fn nodes() -> io::Result<Vec<(String, Node)>> {
    let mut nodes = vec![];
    for p in read_plans()? {
        let id = alias(&p);
        if !connect::name(id)
            || !safe_name(id)
            || nodes
                .iter()
                .any(|(n, _): &(String, Node)| n.eq_ignore_ascii_case(id))
        {
            return Err(io::Error::other("Invalid or duplicate server"));
        }
        let data = profile(&p).map_err(io::Error::other)?;
        let mut n: Node = serde_json::from_slice(&data)?;
        n.retention = std::num::NonZeroUsize::new(p.keep);
        nodes.push((id.into(), n))
    }
    Ok(nodes)
}
fn profile(p: &Plan) -> Result<Vec<u8>> {
    use sha2::{Digest, Sha256};
    ensure!(p.job.profile.metadata()?.len() < 1 << 20);
    let bytes = fs::read(&p.job.profile)?;
    ensure!(
        format!("{:x}", Sha256::digest(&bytes)) == p.profile_hash,
        "Profile changed"
    );
    Ok(bytes)
}
fn plan(host: &str) -> Result<Plan> {
    let p = read_plans()?
        .into_iter()
        .find(|p| alias(p) == host)
        .context("Unknown server")?;
    profile(&p)?;
    ensure!(
        store::identity(&p.job.key)?.to_public().to_string() == p.recipient,
        "Key changed"
    );
    Ok(p)
}
fn info(p: &Plan, t: u64, bytes: u64) -> io::Result<CopyInfo> {
    let time = chrono::DateTime::from_timestamp(i64::try_from(t).map_err(io::Error::other)?, 0)
        .ok_or(io::ErrorKind::InvalidData)?;
    Ok(CopyInfo {
        host: alias(p).into(),
        date: time
            .with_timezone(&chrono::Local)
            .format("%Y-%m-%d %H:%M:%S")
            .to_string(),
        bytes,
        modified: t as i64,
    })
}
pub fn scan() -> io::Result<Vec<CopyInfo>> {
    let mut list = vec![];
    for p in read_plans()? {
        for item in &p.history {
            let path = item.path(&p).map_err(io::Error::other)?;
            if path.try_exists()? {
                list.push(info(&p, item.stamp, item.size)?);
            }
        }
    }
    list.sort_by_key(|c| std::cmp::Reverse(c.modified));
    Ok(list)
}
pub fn safeguards() -> io::Result<Vec<CopyInfo>> {
    let mut list = vec![];
    for p in read_plans()? {
        let dir = p.job.folder.join("before-restore");
        if !dir.try_exists()? {
            continue;
        }
        for item in fs::read_dir(dir)? {
            let item = item?;
            if !item.file_type()?.is_file() {
                continue;
            }
            if let Some(t) = item.file_name().to_str().and_then(|s| {
                s.strip_prefix(&format!("{}-", alias(&p)))?
                    .strip_suffix(".tar.gz.age")?
                    .parse::<u64>()
                    .ok()
            }) {
                let mut c = info(&p, t, item.metadata()?.len())?;
                c.date = format!("before-{t}");
                list.push(c)
            }
        }
    }
    Ok(list)
}
type Stamp = (u64, u64, i64, i64);
pub fn snapshot(h: &str, d: &str) -> Response<(CopyInfo, PathBuf, PathBuf, Stamp)> {
    (|| -> Result<_> {
        let p = plan(h)?;
        let (c, path) = if d.starts_with("before-") {
            let c = safeguards()?
                .into_iter()
                .find(|c| c.host == h && c.date == d)
                .context("Missing recovery snapshot")?;
            let path = p
                .job
                .folder
                .join("before-restore")
                .join(format!("{h}-{}.tar.gz.age", c.modified));
            (c, path)
        } else {
            let item = p
                .history
                .iter()
                .find(|i| info(&p, i.stamp, i.size).is_ok_and(|c| c.date == d))
                .context("Unknown snapshot")?;
            (info(&p, item.stamp, item.size)?, item.checked(&p)?)
        };
        let hash = crate::restore::revision(&path)?;
        let mut words = hash
            .chunks_exact(8)
            .map(|s| u64::from_le_bytes(s.try_into().unwrap()));
        let stamp = (
            words.next().unwrap(),
            words.next().unwrap(),
            words.next().unwrap() as i64,
            words.next().unwrap() as i64,
        );
        Ok((c, path, p.job.key, stamp))
    })()
    .map_err(|e| e.to_string())
}
pub fn png(img: image::RgbaImage) -> Response<Vec<u8>> {
    let mut out = Data::default();
    img.write_to(&mut out, image::ImageFormat::Png)
        .map_err(|_| "PNG")?;
    Ok(out.into_inner())
}
pub fn compare_identity(path: &Path) -> Response<bool> {
    store::compare(&key(), path).map_err(|e| e.to_string())
}
pub fn online() -> bool {
    read_plans().is_ok_and(|ps| ps.iter().any(|p| p.job.validate().is_ok()))
}
static BUSY: AtomicBool = AtomicBool::new(false);
static FAILED: AtomicBool = AtomicBool::new(false);
pub fn scheduled(all: bool) -> Result<()> {
    ensure!(!BUSY.swap(true, Ordering::AcqRel), "Already running");
    let result = (|| -> Result<()> {
        let _guard = SAVE.lock().unwrap();
        let mut s = Schedule::open()?;
        let mut failed = false;
        for i in 0..s.plans.len() {
            if (all || s.plans[i].ready(plans::now())) && s.execute(i).is_err() {
                failed = true;
                if s.paused {
                    break;
                }
            }
        }
        ensure!(!failed, "Backup failed");
        Ok(())
    })();
    FAILED.store(result.is_err(), Ordering::Release);
    BUSY.store(false, Ordering::Release);
    result
}
pub fn request(mode: &str) -> Response<Value> {
    let flag = config().join("enabled");
    match mode {
        "on" | "off" => {
            crate::task::configure(&config(), mode == "on").map_err(|e| e.to_string())?
        }
        "now" => scheduled(true).map_err(|e| e.to_string())?,
        "status" => {}
        _ => return Err("Unknown request".into()),
    }
    let ps = read_plans().map_err(|e| e.to_string())?;
    let vpn = ps.iter().filter(|p| !p.job.direct).find(|p| {
        p.job
            .endpoint(Some(&p.profile_hash))
            .is_ok_and(|(_, _, ip, _)| p.job.source(ip).is_ok())
    });
    Ok(
        json!({"enabled":flag.exists(),"running":flag.exists()&&crate::task::active(&config()),"syncing":BUSY.load(Ordering::Acquire),"failed":FAILED.load(Ordering::Acquire),"vpn":vpn.is_some(),"tunnel":{"name":vpn.map(|p|&p.job.adapter)}}),
    )
}
pub fn relaunch() -> Result<()> {
    ensure!(!BUSY.load(Ordering::Acquire), "Wait for backup to finish");
    std::process::Command::new(std::env::current_exe()?)
        .arg("--relaunch")
        .spawn()?;
    Ok(())
}
pub fn start() {
    if crate::update::startup() {
        return;
    }
    crate::locale::init();
    if let Err(e) = run() {
        eprintln!("{e}");
        std::process::exit(1)
    }
}
pub fn configure_background(on: bool) -> Result<()> {
    fs::create_dir_all(config())?;
    crate::task::configure(&config(), on)
}
pub fn migrate_schedule() -> Result<()> {
    crate::task::migrate(&config())
}
pub fn background_tick() -> Result<()> {
    if !crate::task::allowed(&config()) {
        return Ok(());
    }
    let _ = migrate_schedule();
    let lock = fs::File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(config().join("window.lock"))?;
    match lock.try_lock() {
        Ok(()) => {
            lock.unlock()?;
            scheduled(false)
        }
        Err(std::fs::TryLockError::WouldBlock) => Ok(()),
        Err(e) => Err(e.into()),
    }
}
fn run() -> Result<()> {
    fs::create_dir_all(config().join("nodes"))?;
    let lock = fs::File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(config().join("window.lock"))?;
    let waiting = std::env::args_os()
        .nth(1)
        .is_some_and(|s| s == "--relaunch");
    let start = std::time::Instant::now();
    while let Err(e) = lock.try_lock() {
        if waiting
            && start.elapsed().as_secs() < 10
            && matches!(e, std::fs::TryLockError::WouldBlock)
        {
            std::thread::sleep(std::time::Duration::from_millis(100));
            continue;
        }
        if matches!(e, std::fs::TryLockError::WouldBlock) {
            if !crate::tray::login_launch() { crate::tray::activate(); }
            return Ok(());
        }
        return Err(e.into());
    }
    std::thread::spawn(|| {
        let _ = migrate_schedule();
        loop {
            std::thread::sleep(std::time::Duration::from_secs(30));
            if config().join("enabled").exists() && !BUSY.load(Ordering::Acquire) {
                let _ = scheduled(false);
            }
        }
    });
    desktop::run();
    Ok(())
}
static SAVE: Mutex<()> = Mutex::new(());
static CONNECTION: Mutex<Option<(String, String, bool)>> = Mutex::new(None);
pub fn connection(user: &str, adapter: &str, direct: bool) -> Response<()> {
    if !connect::name(user) || (!direct && adapter.is_empty()) {
        return Err(crate::locale::tr(
            "Check SSH user and VPN adapter",
            "Проверьте имя SSH и адаптер VPN",
        )
        .into());
    }
    *CONNECTION.lock().unwrap() = Some((user.into(), adapter.into(), direct));
    Ok(())
}
fn job(h: &str, direct: bool) -> Result<Job> {
    ensure!(
        safe_name(h) && connect::name(h) && !h.contains('/'),
        "Invalid server name"
    );
    if read_plans()?.iter().any(|p| alias(p) == h) {
        let j = plan(h)?.job;
        ensure!(j.direct == direct, "Connection mode changed");
        return Ok(j);
    }
    let (user, adapter, selected) = CONNECTION
        .lock()
        .unwrap()
        .clone()
        .context("Enter SSH credentials")?;
    ensure!(direct == selected);
    Ok(Job {
        user,
        adapter,
        direct,
        profile: config().join("nodes").join(format!("{h}.json")),
        folder: root().join(h),
        key: key(),
    })
}
fn remote(h: &str, addr: &str, direct: bool, path: &str) -> Result<Vec<u8>> {
    let j = job(h, direct)?;
    let setup = connect::Setup {
        alias: h.into(),
        address: addr.into(),
        paths: vec![],
        native: false,
    };
    let ep = setup.endpoint()?;
    if j.profile.exists() {
        let (_, _, ip, port) = j.endpoint(None)?;
        ensure!(ep == (ip, port), "Endpoint changed")
    }
    j.read_remote(&path.replace('\\', "/"), Some(setup))
}
pub(crate) fn fetch(h: &str, addr: &str, direct: bool, path: &str) -> Response<Arc<Session>> {
    let b = remote(h, addr, direct, path).map_err(|e| e.to_string())?;
    if b.len() < 9
        || !b.starts_with(b"VYR2")
        || b[8] != b'F'
        || u32::from_be_bytes(b[4..8].try_into().unwrap()) as usize != b.len() - 8
    {
        return Err("Invalid SSH response".into());
    }
    Session::live(path, &b[9..])
        .map(Arc::new)
        .map_err(|e| e.to_string())
}
fn update(h: &str, op: impl FnOnce(&mut Plan) -> Result<Value>) -> Result<Value> {
    let mut schedule = Schedule::open()?;
    let mut next = schedule.plans.clone();
    let p = next
        .iter_mut()
        .find(|p| alias(p) == h)
        .context("Unknown server")?;
    profile(p)?;
    let result = op(p)?;
    schedule.save(next)?;
    Ok(result)
}
fn install(
    h: &str,
    addr: &str,
    direct: bool,
    native: bool,
    paths: &[String],
    masks: &[String],
) -> Result<()> {
    let j = job(h, direct)?;
    let setup = connect::Setup {
        alias: h.into(),
        address: addr.into(),
        paths: paths.to_vec(),
        native,
    };
    ensure!(!j.profile.try_exists()?, "Profile already exists");
    fs::create_dir_all(&j.folder)?;
    let installed = j.install_filtered(&setup, Path::new(""), masks);
    if !j.profile.try_exists()? {
        return installed;
    }
    let _guard = SAVE.lock().unwrap();
    let mut s = Schedule::open()?;
    let mut next = s.plans.clone();
    ensure!(!next.iter().any(|p| alias(p).eq_ignore_ascii_case(h)));
    let mut p = Plan::new(j, 0)?;
    p.keep = 5;
    next.push(p);
    s.save(next)?;
    installed
}
fn estimate(setup: &connect::Setup, direct: bool, masks: &[String]) -> Result<Value> {
    use std::{io::Write, process::Stdio};
    let j = job(&setup.alias, direct)?;
    let cmd = setup
        .command(connect::WORKER)?
        .replace("receive-install", "receive-estimate");
    let (ip, port) = setup.endpoint()?;
    let (mut ssh, source) = j.ssh(ip, port, &cmd)?;
    let mut child = ssh.stdin(Stdio::piped()).spawn()?;
    let mut input = child.stdin.take().unwrap();
    let sent = input.write_all(connect::WORKER).and_then(|_| {
        serde_json::to_writer(&mut input, &(&setup.paths, masks)).map_err(io::Error::other)
    });
    drop(input);
    let mut bytes = Vec::new();
    child
        .stdout
        .take()
        .unwrap()
        .take(65537)
        .read_to_end(&mut bytes)?;
    ensure!(
        child.wait()?.success() && sent.is_ok() && bytes.len() <= 65536 && j.source(ip)? == source,
        "Estimate failed"
    );
    Ok(serde_json::from_slice(&bytes)?)
}
pub fn node_job(args: &[&str]) -> Response<Value> {
    node_request(args).map_err(|e| e.to_string())
}
fn node_request(mut args: &[&str]) -> Result<Value> {
    let mut direct = false;
    let mut masks = vec![];
    loop {
        match args {
            ["--clear-excludes", r @ ..] => args = r,
            ["--direct", r @ ..] => {
                direct = true;
                args = r
            }
            ["--exclude", v, r @ ..] => {
                masks.push(v.to_string());
                args = r
            }
            _ => break,
        }
    }
    match args {
        ["list", h, addr, path] => {
            let bytes = remote(h, addr, direct, path)?;
            let crate::browse::View::Directory(_, rows) =
                crate::browse::parse(path.to_string(), &bytes)?
            else {
                anyhow::bail!("Not a directory")
            };
            Ok(Value::Array(
                rows.into_iter()
                    .filter(|(name, _, _)| !name.contains('\\'))
                    .map(|(name, dir, _)| json!({"name":name,"dir":dir}))
                    .collect(),
            ))
        }
        [op @ ("sources" | "clear-extras"), h, paths @ ..] => update(h, |p| {
            let _ = op;
            crate::sources::change(
                &p.job,
                paths.iter().map(|x| x.replace('\\', "/")).collect(),
                masks,
            )?;
            p.profile_hash = Plan::new(p.job.clone(), 0)?.profile_hash;
            Ok(json!({}))
        }),
        [op, h, addr, paths @ ..] => {
            let paths = paths
                .iter()
                .map(|x| x.replace('\\', "/"))
                .collect::<Vec<_>>();
            match *op {
                "estimate" => estimate(
                    &connect::Setup {
                        alias: h.to_string(),
                        address: addr.to_string(),
                        native: false,
                        paths,
                    },
                    direct,
                    &masks,
                ),
                "install" | "install-native" => {
                    install(h, addr, direct, op.ends_with("native"), &paths, &masks)?;
                    Ok(json!({}))
                }
                "batch" | "batch-native" => {
                    let targets: Vec<(String, String)> = serde_json::from_str(addr)?;
                    ensure!((2..=16).contains(&targets.len()));
                    let mut unique = std::collections::BTreeSet::new();
                    ensure!(
                        targets.iter().all(|(name, _)| safe_name(name)
                            && connect::name(name)
                            && unique.insert(name.to_ascii_lowercase())),
                        "Duplicate or invalid server names"
                    );
                    let mut result = vec![];
                    for chunk in targets.chunks(4) {
                        std::thread::scope(|s| {
                            let handles = chunk
                                .iter()
                                .map(|(name, addr)| {
                                    s.spawn(|| {
                                        install(
                                            name,
                                            addr,
                                            direct,
                                            op.ends_with("native"),
                                            &paths,
                                            &masks,
                                        )
                                    })
                                })
                                .collect::<Vec<_>>();
                            for handle in handles {
                                result.push(matches!(handle.join(), Ok(Ok(()))))
                            }
                        });
                    }
                    Ok(json!({"installed":result}))
                }
                _ => anyhow::bail!("Unknown operation"),
            }
        }
        _ => anyhow::bail!("Invalid operation"),
    }
}
pub fn backup_job(args: &[&str]) -> Response<Value> {
    backup(args).map_err(|e| e.to_string())
}
fn backup(args: &[&str]) -> Result<Value> {
    match args {
        ["move", dest] => relocate(Path::new(dest), false),
        ["rotate"] => {
            let dir = root().join(format!("rotation-{}", plans::now()));
            fs::create_dir(&dir)?;
            relocate(&dir, true)
        }
        ["init"] => {
            if !key().try_exists()? {
                store::generate(&key())?
            }
            store::identity(&key())?;
            fs::create_dir_all(root())?;
            Ok(json!({}))
        }
        ["info"] => {
            let mut out = json!({"storage":root(),"services":{},"retention":{},"schedules":{}});
            if key().exists() {
                out["key"] = json!(store::fingerprint(&store::identity(&key())?));
            }
            for p in read_plans()? {
                let id = alias(&p);
                let node: Node = serde_json::from_slice(&profile(&p)?)?;
                out["services"][id] =
                    json!(node.restore.iter().map(|r| &r.title).collect::<Vec<_>>());
                out["retention"][id] = json!(p.keep);
                out["schedules"][id] =
                    json!({"days":(p.interval/24).max(1),"hour":p.hour.unwrap_or(0)});
            }
            Ok(out)
        }
        ["trial", h] => {
            let p = plan(h)?;
            p.job.trial()?;
            if p.interval == 0 && p.history.is_empty() {
                update(h, |p| {
                    p.interval = 24;
                    p.hour = Some(0);
                    p.due = plans::now();
                    Ok(Value::Null)
                })?;
            }
            Ok(json!({}))
        }
        ["inspect", h, d] => {
            let (_, path, key, _) = snapshot(h, d).map_err(anyhow::Error::msg)?;
            store::scan(&path, &store::identity(&key)?, None)?;
            Ok(json!(true))
        }
        ["retention", h, v] => update(h, |p| {
            let keep = v.parse()?;
            ensure!((2..=365).contains(&keep));
            p.keep = keep;
            Ok(json!(keep))
        }),
        ["schedule", h, days, hour] => update(h, |p| {
            let days = days.parse::<u64>()?;
            let hour = hour.parse::<u8>()?;
            ensure!((1..=365).contains(&days) && hour < 24);
            p.interval = days * 24;
            p.hour = Some(hour);
            p.due = plans::next_due(plans::now(), 1, hour);
            Ok(json!({"days":days,"hour":hour}))
        }),
        [verb @ ("check" | "apply"), h, date, service, rev] => {
            let session = Session::open(h, date).map_err(anyhow::Error::msg)?;
            ensure!(session.revision() == *rev, "Snapshot changed");
            let p = plan(h)?;
            let node: Node = serde_json::from_slice(&profile(&p)?)?;
            let (id, _) = crate::archive::nodes::restore_plan(&node, &session.files, service)
                .context("Invalid restore scope")?;
            let name = service
                .strip_prefix("@file:")
                .and_then(|x| x.split_once(':'))
                .and_then(|(_, i)| session.files.get(i.parse::<usize>().ok()?))
                .map(|f| f.name.clone());
            drop(session);
            let (_, path, _, stamp) = snapshot(h, date).map_err(anyhow::Error::msg)?;
            let (a, b, c, d) = stamp;
            ensure!(format!("{a}-{b}-{c}-{d}") == *rev);
            let mut hash = [0; 32];
            for (dst, n) in hash.chunks_exact_mut(8).zip([a, b, c as u64, d as u64]) {
                dst.copy_from_slice(&n.to_le_bytes());
            }
            Ok(json!(crate::restore::recover(
                p.job,
                path,
                id,
                name.as_deref(),
                (*verb == "apply").then(|| h.to_string()),
                hash
            )?))
        }
        _ => anyhow::bail!("Operation unavailable"),
    }
}

// Copy into a new tree. Commit all plan paths together only after verification.
// Original encrypted archives and keys remain available for rollback.
fn relocate(dest: &Path, rotate: bool) -> Result<Value> {
    use std::io::Write;
    let mut schedule = Schedule::open()?;
    ensure!(
        dest.is_dir() && dest.read_dir()?.next().is_none(),
        "Choose an empty directory"
    );
    let replacement = if rotate {
        ensure!(!schedule.plans.is_empty(), "No plans");
        let dir = config().join("identities");
        fs::create_dir_all(&dir)?;
        let path = dir.join(format!("identity-{}", plans::now()));
        store::generate(&path)?;
        Some(path)
    } else {
        None
    };
    let mut next = Vec::new();
    for p in &schedule.plans {
        profile(p)?;
        let id = alias(p);
        ensure!(connect::name(id) && safe_name(id) && !id.contains('/'));
        ensure!(
            !p.job.profile.with_extension("pending").try_exists()?
                && !p
                    .job
                    .profile
                    .with_extension("sources-pending")
                    .try_exists()?,
            "Finish pending changes first"
        );
        let folder = dest.join(id);
        fs::create_dir(&folder)?;
        let mut n = p.clone();
        if let Some(k) = &replacement {
            ensure!(
                p.job.key == key(),
                "Use --classic to handle independent keys separately"
            );
            if p.history.is_empty() {
                n.job.key = k.clone();
                n.recipient = store::identity(k)?.to_public().to_string();
                n.job.folder = folder.clone();
                n.latest = None;
            } else {
                n = p.rekey(k, &folder)?;
            }
        } else {
            n.job.folder = folder.clone();
            n.latest = None;
            for row in &p.history {
                let src = row.checked(p)?;
                let mut tmp = tempfile::NamedTempFile::new_in(&folder)?;
                io::copy(&mut fs::File::open(src)?, &mut tmp)?;
                tmp.as_file().sync_all()?;
                tmp.persist_noclobber(row.path(&n)?)?;
                let path = row.checked(&n)?;
                if n.latest.is_none() {
                    n.latest = Some(path);
                }
            }
        }
        let previous = p.job.folder.join("before-restore");
        if previous.try_exists()? {
            for entry in fs::read_dir(&previous)? {
                let entry = entry?;
                let file = entry.file_name();
                let Some(name) = file.to_str() else { continue };
                if !entry.file_type()?.is_file()
                    || !name
                        .strip_prefix(&format!("{id}-"))
                        .and_then(|s| s.strip_suffix(".tar.gz.age"))
                        .is_some_and(|s| s.parse::<u64>().is_ok())
                {
                    continue;
                }
                let out = folder.join("before-restore");
                fs::create_dir_all(&out)?;
                let mut tmp = tempfile::NamedTempFile::new_in(&out)?;
                let old = store::identity(&p.job.key)?;
                let new = store::identity(&n.job.key)?;
                let input = age::Decryptor::new(io::BufReader::new(fs::File::open(entry.path())?))?
                    .decrypt(std::iter::once(&old as &dyn age::Identity))?;
                store::encrypt(input, &new, tmp.as_file_mut())?;
                store::scan(tmp.path(), &new, None)?;
                tmp.persist_noclobber(out.join(name))?;
            }
        }
        next.push(n);
    }
    let mut cfg = tempfile::NamedTempFile::new_in(config())?;
    cfg.write_all(dest.to_str().context("Invalid folder")?.as_bytes())?;
    cfg.as_file().sync_all()?;
    schedule.save(next)?;
    cfg.persist(config().join("storage"))
        .context("Plans updated. Could not save the default folder for new servers.")?;
    Ok(if let Some(k) = replacement {
        json!(store::fingerprint(&store::identity(&k)?))
    } else {
        json!(true)
    })
}
