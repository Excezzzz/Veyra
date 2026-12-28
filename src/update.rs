//! Download only. Never run a release asset, script or URL supplied by metadata.
use ring::digest::{Context, SHA256};
use std::{
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
use tempfile::NamedTempFile;

const REPO: &str = "https://github.com/Excezzzz/Veyra-by-maltronic/releases/download";
const API: &str = "https://api.github.com/repos/Excezzzz/Veyra-by-maltronic/releases?per_page=50";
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
fn asset(v: &str) -> String {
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
    verify(manifest.path(), sig.path())?;
    let name = asset(v);
    let sums = fs::read_to_string(manifest.path())?;
    let mut hashes = sums
        .lines()
        .filter_map(|l| l.strip_suffix(&format!("  {name}")));
    let hash = hashes.next().ok_or_else(invalid)?;
    if hashes.next().is_some() || hash.len() != 64 || !hash.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err(invalid());
    }
    let path = dir.join(&name);
    if path.try_exists()? {
        if path.symlink_metadata()?.is_file() && digest(&path)? == hash {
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
    Ok(path)
}
pub fn check() -> io::Result<Option<PathBuf>> {
    let dir = crate::archive::home().join(".cache/veyra/updates");
    fs::create_dir_all(&dir)?;
    let list = download(&dir, API, 4 << 20)?;
    let releases: Vec<serde_json::Value> = serde_json::from_reader(list.reopen()?)?;
    latest(&releases, env!("CARGO_PKG_VERSION"))
        .map(|v| fetch(&dir, &v))
        .transpose()
}
