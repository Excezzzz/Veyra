//! Only install versioned, signed releases from the fixed repository.
use ring::digest::{Context, SHA256};
use std::{
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
use tempfile::NamedTempFile;

const REPO: &str = "https://github.com/Excezzzz/Veyra/releases/download";
const API: &str = "https://api.github.com/repos/Excezzzz/Veyra/releases?per_page=50";
const SIGNER: &str = "SHA256:XktVLBl6Ru1lV+OZNtSWYXNJpTs2tZ8CdT8ZoouEgh0";
#[derive(Default)]
pub enum State {
    #[default]
    Idle,
    Checking,
    Current,
    Ready(PathBuf),
    Failed,
}
fn invalid() -> io::Error {
    io::Error::other("Invalid release metadata or signature")
}
fn tool(name: &str) -> io::Result<Command> {
    #[cfg(unix)]
    {
        Ok(Command::new(Path::new("/usr/bin").join(name)))
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let mut buf = [0u16; 512];
        let n = unsafe {
            windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW(
                buf.as_mut_ptr(),
                buf.len() as u32,
            )
        } as usize;
        if n == 0 || n >= buf.len() {
            return Err(invalid());
        }
        let mut path = PathBuf::from(String::from_utf16(&buf[..n]).map_err(|_| invalid())?);
        if name == "ssh-keygen" {
            path.push("OpenSSH")
        }
        let mut cmd = Command::new(path.join(format!("{name}.exe")));
        cmd.creation_flags(0x08000000);
        Ok(cmd)
    }
}
fn download(dir: &Path, url: &str, max: u64) -> io::Result<NamedTempFile> {
    let file = NamedTempFile::new_in(dir)?;
    let status = tool("curl")?
        .args([
            "-q",
            "--fail",
            "--silent",
            "--location",
            "--max-redirs",
            "4",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--connect-timeout",
            "10",
            "--max-time",
            "300",
            "--user-agent",
            "Veyra-Updater",
            "--max-filesize",
            &max.to_string(),
            url,
        ])
        .env_remove("SSLKEYLOGFILE")
        .stdin(Stdio::null())
        .stdout(file.reopen()?)
        .status()?;
    if !status.success() || file.as_file().metadata()?.len() > max {
        return Err(invalid());
    }
    Ok(file)
}
type Version = (u32, u32, u32, u32);
fn version(text: &str) -> Option<Version> {
    let (core, beta) = match text.split_once("-beta.") {
        Some((core, n)) => (core, Some(n)),
        None => (text, None),
    };
    let num = |n: &str| n.parse::<u32>().ok().filter(|v| v.to_string() == n);
    let mut parts = core.split('.');
    let result = (
        num(parts.next()?)?,
        num(parts.next()?)?,
        num(parts.next()?)?,
        match beta {
            Some(n) => num(n)?.min(u32::MAX - 1),
            None => u32::MAX,
        },
    );
    parts.next().is_none().then_some(result)
}
pub fn packaged() -> bool {
    #[cfg(unix)]
    { crate::archive::system_package() }
    #[cfg(windows)]
    { false }
}
fn asset(v: &str) -> String {
    if packaged() {
        return if Path::new("/usr/lib/veyra/rpm").is_file() {
            format!("veyra-{v}-1.x86_64.rpm")
        } else {
            format!("veyra_{v}-1_amd64.deb")
        };
    }
    if cfg!(windows) {
        format!("veyra-{v}-windows-x64.exe")
    } else {
        format!("veyra-{v}-linux-x86_64.tar.gz")
    }
}
fn latest(list: &[serde_json::Value], current: &str) -> Option<String> {
    let installed = version(current)?;
    list.iter()
        .filter_map(|r| {
            let v = r["tag_name"].as_str()?.strip_prefix('v')?;
            let id = version(v)?;
            if id <= installed
                || r["draft"] != false
                || (!current.contains("-beta.") && (r["prerelease"] != false || v.contains('-')))
            {
                return None;
            }
            let file = asset(v);
            r["assets"]
                .as_array()?
                .iter()
                .any(|a| a["name"] == file)
                .then_some((id, v))
        })
        .max()
        .map(|(_, v)| v.to_owned())
}
fn verify(manifest: &Path, sig: &Path) -> io::Result<()> {
    let output = tool("ssh-keygen")?
        .args(["-Y", "check-novalidate", "-n", "veyra-release", "-s"])
        .arg(sig)
        .env("LC_ALL", "C")
        .stdin(File::open(manifest)?)
        .output()?;
    let expected = format!("Good \"veyra-release\" signature with ED25519 key {SIGNER}");
    if !output.status.success()
        || ![output.stdout, output.stderr]
            .iter()
            .any(|s| String::from_utf8_lossy(s).trim() == expected)
    {
        return Err(invalid());
    }
    Ok(())
}
fn digest(file: &Path) -> io::Result<String> {
    let mut f = File::open(file)?;
    let mut hash = Context::new(&SHA256);
    let mut bytes = [0; 65536];
    loop {
        let n = f.read(&mut bytes)?;
        if n == 0 {
            break;
        }
        hash.update(&bytes[..n]);
    }
    Ok(hash
        .finish()
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}
fn fetch(dir: &Path, v: &str) -> io::Result<PathBuf> {
    version(v).ok_or_else(invalid)?;
    let base = format!("{REPO}/v{v}");
    let manifest = download(dir, &format!("{base}/SHA256SUMS"), 65536)?;
    let sig = download(dir, &format!("{base}/SHA256SUMS.sig"), 8192)?;
    let name = asset(v);
    let hash = signed_hash(manifest.path(), sig.path(), &name)?;
    let path = dir.join(&name);
    if path.try_exists()? {
        if path.symlink_metadata()?.is_file() && digest(&path)? == hash {
            remember(dir, v, manifest.path(), sig.path())?;
            return Ok(path);
        }
        return Err(invalid());
    }
    let file = download(dir, &format!("{base}/{name}"), 512 << 20)?;
    if digest(file.path())? != hash {
        return Err(invalid());
    }
    file.as_file().sync_all()?;
    file.persist_noclobber(&path)?;
    remember(dir, v, manifest.path(), sig.path())?;
    Ok(path)
}
pub fn check(manual: bool) -> io::Result<Option<PathBuf>> {
    let dir = cache();
    fs::create_dir_all(&dir)?;
    let list = download(&dir, API, 4 << 20)?;
    let releases: Vec<serde_json::Value> = serde_json::from_reader(list.reopen()?)?;
    latest(&releases, env!("CARGO_PKG_VERSION"))
        .map(|v| {
            if fs::read_to_string(dir.join("failed")).ok().as_ref() == Some(&v) {
                if !manual {
                    return Err(invalid());
                }
                fs::remove_file(dir.join("failed"))?;
            }
            fetch(&dir, &v)
        })
        .transpose()
}

fn cache() -> PathBuf {
    crate::archive::home().join(".cache/veyra/updates")
}

fn remember(dir: &Path, v: &str, manifest: &Path, sig: &Path) -> io::Result<()> {
    use std::io::Write;
    for (name, input) in [("SHA256SUMS", manifest), ("SHA256SUMS.sig", sig)] {
        let mut f = NamedTempFile::new_in(dir)?;
        io::copy(&mut File::open(input)?, &mut f)?;
        f.as_file().sync_all()?;
        f.persist(dir.join(format!("{v}-{name}")))?;
    }
    if packaged() { return Ok(()); }
    let mut pending = NamedTempFile::new_in(dir)?;
    pending.write_all(v.as_bytes())?;
    pending.as_file().sync_all()?;
    pending.persist(dir.join("pending"))?;
    Ok(())
}

fn signed_hash(manifest: &Path, sig: &Path, name: &str) -> io::Result<String> {
    verify(manifest, sig)?;
    let sums = fs::read_to_string(manifest)?;
    let mut hashes = sums
        .lines()
        .filter_map(|l| l.strip_suffix(&format!("  {name}")));
    let hash = hashes.next().ok_or_else(invalid)?;
    if hashes.next().is_some() || hash.len() != 64 || !hash.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err(invalid());
    }
    Ok(hash.to_owned())
}

fn newer(v: &str, installed: &str) -> bool {
    version(v).is_some_and(|id| version(installed).is_some_and(|old| id > old))
        && (installed.contains("-beta.") || !v.contains('-'))
}

fn verified_copy(dir: &Path, v: &str) -> io::Result<NamedTempFile> {
    let name = asset(v);
    let hash = signed_hash(
        &dir.join(format!("{v}-SHA256SUMS")),
        &dir.join(format!("{v}-SHA256SUMS.sig")),
        &name,
    )?;
    let mut copy = NamedTempFile::new_in(dir)?;
    let source = File::open(dir.join(name))?;
    if !source.metadata()?.is_file()
        || io::copy(&mut source.take((512 << 20) + 1), &mut copy)? > 512 << 20
    {
        return Err(invalid());
    }
    if digest(copy.path())? != hash {
        return Err(invalid());
    }
    Ok(copy)
}

struct Replacement {
    target: PathBuf,
    backup: PathBuf,
    staged: NamedTempFile,
}
impl Replacement {
    fn prepare(target: &Path, source: impl Read) -> io::Result<Self> {
        let parent = target.parent().ok_or_else(invalid)?;
        let metadata = target.symlink_metadata()?;
        if !metadata.is_file() {
            return Err(invalid());
        }
        let mut staged = NamedTempFile::new_in(parent)?;
        if io::copy(&mut source.take((256 << 20) + 1), &mut staged)? > 256 << 20 {
            return Err(invalid());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            staged
                .as_file()
                .set_permissions(fs::Permissions::from_mode(0o755))?;
        }
        staged.as_file().sync_all()?;
        let mut backup = target.as_os_str().to_os_string();
        backup.push(".veyra-previous");
        Ok(Self {
            target: target.into(),
            backup: backup.into(),
            staged,
        })
    }
    fn swap(self) -> io::Result<(PathBuf, PathBuf)> {
        if self.backup.try_exists()? {
            fs::remove_file(&self.backup)?
        }
        #[cfg(unix)]
        fs::hard_link(&self.target, &self.backup)?;
        #[cfg(windows)]
        fs::rename(&self.target, &self.backup)?;
        if let Err(e) = self.staged.persist(&self.target) {
            #[cfg(windows)]
            fs::rename(&self.backup, &self.target)?;
            return Err(e.error);
        }
        Ok((self.target, self.backup))
    }
}
#[cfg(unix)]
fn prepare(exe: &Path, package: &NamedTempFile) -> io::Result<Vec<Replacement>> {
    let dir = exe.parent().ok_or_else(invalid)?;
    if exe != crate::archive::home().join(".local/bin/statusnik-vault") {
        return Err(invalid());
    }
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(package.reopen()?));
    let mut files = Vec::new();
    for item in tar.entries()? {
        let entry = item?;
        for name in ["statusnik-backup", "statusnik-sync", "statusnik-vault"] {
            if entry.path_bytes().as_ref() == format!("veyra/bin/{name}").as_bytes() {
                let target = dir.join(name);
                if !entry.header().entry_type().is_file()
                    || files.iter().any(|f: &Replacement| f.target == target)
                {
                    return Err(invalid());
                }
                files.push(Replacement::prepare(&target, entry)?);
                break;
            }
        }
    }
    if files.len() != 3 {
        return Err(invalid());
    }
    files.sort_by_key(|f| f.target == exe);
    Ok(files)
}
#[cfg(windows)]
fn prepare(exe: &Path, package: &NamedTempFile) -> io::Result<Vec<Replacement>> {
    Ok(vec![Replacement::prepare(exe, package.reopen()?)?])
}

fn replace(files: Vec<Replacement>, start: impl FnOnce() -> io::Result<()>) -> io::Result<()> {
    let mut applied = Vec::new();
    let result = (|| {
        for f in files {
            applied.push(f.swap()?);
        }
        start()
    })();
    if result.is_err() {
        let mut error = None;
        for (target, backup) in applied.into_iter().rev() {
            if let Err(e) = fs::rename(backup, target) {
                error = Some(e);
            }
        }
        if let Some(e) = error {
            return Err(e);
        }
    }
    result
}

fn child_token() -> Option<String> {
    let arg = std::env::args_os().nth(1)?.into_string().ok()?;
    let token = arg.strip_prefix("--updated=")?;
    (token.len() == 32 && token.bytes().all(|b| b.is_ascii_hexdigit())).then(|| token.to_owned())
}
#[cfg(windows)]
fn refresh_installed_version() -> io::Result<()> {
    use winreg::{RegKey, enums::*};
    let key = RegKey::predef(HKEY_CURRENT_USER).open_subkey_with_flags(
        r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Veyra",
        KEY_QUERY_VALUE | KEY_SET_VALUE | KEY_WOW64_64KEY,
    )?;
    let folder: String = key.get_value("InstallLocation")?;
    let version = env!("CARGO_PKG_VERSION");
    if std::env::current_exe()? == Path::new(&folder).join("Veyra.exe")
        && key.get_value::<String, _>("DisplayVersion")? != version
    {
        key.set_value("DisplayVersion", &version)?;
    }
    Ok(())
}

pub fn ready() {
    #[cfg(windows)]
    let _ = refresh_installed_version();
    if let Some(token) = child_token() {
        let _ = File::create_new(cache().join(format!("ready-{token}")));
    }
}
fn launch(exe: &Path, dir: &Path) -> io::Result<std::process::Child> {
    use ring::rand::{SecureRandom, SystemRandom};
    use std::time::{Duration, Instant};
    let mut random = [0; 16];
    SystemRandom::new()
        .fill(&mut random)
        .map_err(|_| invalid())?;
    let token = format!("{:032x}", u128::from_be_bytes(random));
    let ack = dir.join(format!("ready-{token}"));
    let mut command = Command::new(exe);
    command.arg(format!("--updated={token}"));
    if crate::tray::login_launch() {
        command.arg("--tray");
    }
    let mut child = command.spawn()?;
    let start = Instant::now();
    loop {
        if child.try_wait()?.is_some() {
            break;
        }
        if ack.is_file() {
            let _ = fs::remove_file(ack);
            return Ok(child);
        }
        if start.elapsed() > Duration::from_secs(30) {
            let _ = child.kill();
            let _ = child.wait();
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Err(io::Error::other("Updated desktop did not open"))
}
fn exclusive(path: &Path) -> io::Result<File> {
    let lock = File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)?;
    lock.try_lock()?;
    Ok(lock)
}
pub fn startup() -> bool {
    if packaged() { return false; }
    if child_token().is_some() {
        return false;
    }
    let dir = cache();
    let pending = dir.join("pending");
    if !pending.is_file() || !crate::desktop::auto_install_enabled() {
        return false;
    }
    let config = crate::archive::home().join(".config/statusnik-backup");
    let Ok(_update) = exclusive(&dir.join("install.lock")) else {
        return false;
    };
    let Ok(window) = exclusive(&config.join("window.lock")) else {
        return false;
    };
    #[cfg(unix)]
    let job = config.join("job.lock");
    #[cfg(windows)]
    let job = crate::archive::home().join("schedule.lock");
    let Ok(_job) = exclusive(&job) else {
        return false;
    };
    let Ok(v) = fs::read_to_string(&pending) else {
        return false;
    };
    if !newer(&v, env!("CARGO_PKG_VERSION")) {
        let _ = fs::remove_file(pending);
        return false;
    }
    let install = || -> io::Result<std::process::Child> {
        let exe = std::env::current_exe()?;
        let package = verified_copy(&dir, &v)?;
        let files = prepare(&exe, &package)?;
        fs::remove_file(&pending)?;
        let mut running = None;
        replace(files, || {
            drop(window);
            running = Some(launch(&exe, &dir)?);
            Ok(())
        })?;
        #[cfg(unix)]
        let _ = Command::new("/usr/bin/systemctl")
            .args(["--user", "try-restart", "statusnik-vault.service"])
            .status();
        running.ok_or_else(invalid)
    };
    match install() {
        Ok(child) => {
            let _ = fs::remove_file(dir.join("failed"));
            drop((_job, _update));
            // A systemd service with ExitType=main terminates the whole group
            // when the original process exits.
            #[cfg(unix)]
            {
                let mut child = child;
                let _ = child.wait();
            }
            #[cfg(windows)]
            drop(child);
            true
        }
        Err(_) => {
            let _ = fs::remove_file(pending);
            let _ = fs::write(dir.join("failed"), v);
            false
        }
    }
}
