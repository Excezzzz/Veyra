use crate::store;
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    net::Ipv4Addr,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
use windows_sys::Win32::NetworkManagement::IpHelper::{
    GetBestRoute2, GetIfEntry2, MIB_IF_ROW2, MIB_IPFORWARD_ROW2,
};
#[derive(Deserialize, Default)]
#[serde(default)]
struct Node {
    address: Option<Ipv4Addr>,
    port: Option<u16>,
    onboarded: bool,
    native: bool,
    sources: Vec<String>,
    extra_sources: Vec<String>,
    excludes: Vec<String>,
}
#[derive(Clone, Default)]
pub struct Job {
    pub profile: PathBuf,
    pub user: String,
    pub adapter: String,
    pub key: PathBuf,
    pub folder: PathBuf,
}
fn route(address: Ipv4Addr, adapter: &str) -> Result<Ipv4Addr> {
    ensure!(
        !adapter.trim().is_empty(),
        "Enter the Windows VPN adapter name"
    );
    use windows_sys::Win32::Networking::WinSock::{AF_INET, SOCKADDR_IN, SOCKADDR_INET};
    let mut dst = SOCKADDR_IN {
        sin_family: AF_INET,
        ..Default::default()
    };
    dst.sin_addr.S_un.S_addr = u32::from_ne_bytes(address.octets());
    let mut route = MIB_IPFORWARD_ROW2::default();
    let mut source = SOCKADDR_INET::default();
    let mut row = MIB_IF_ROW2::default();
    // Read the interface and source from the same route lookup. No probe packets.
    let ip = unsafe {
        ensure!(
            GetBestRoute2(
                std::ptr::null(),
                0,
                std::ptr::null(),
                &SOCKADDR_INET { Ipv4: dst },
                0,
                &mut route,
                &mut source
            ) == 0
                && source.si_family == AF_INET,
            "No VPN route"
        );
        row.InterfaceLuid = route.InterfaceLuid;
        ensure!(GetIfEntry2(&mut row) == 0, "Cannot inspect VPN adapter");
        Ipv4Addr::from(source.Ipv4.sin_addr.S_un.S_addr.to_ne_bytes())
    };
    let alias = String::from_utf16_lossy(
        &row.Alias[..row
            .Alias
            .iter()
            .position(|v| *v == 0)
            .unwrap_or(row.Alias.len())],
    );
    ensure!(
        alias.eq_ignore_ascii_case(adapter.trim())
            && row.InterfaceAndOperStatusFlags._bitfield & 1 == 0,
        "Route does not use the requested virtual adapter"
    );
    ensure!(
        !ip.is_unspecified() && !ip.is_loopback(),
        "Invalid VPN address"
    );
    Ok(ip)
}
impl Job {
    pub fn run(&self) -> Result<PathBuf> {
        let id = store::identity(&self.key)?;
        ensure!(self.folder.is_dir(), "Choose a backup directory");
        let alias = self
            .profile
            .file_stem()
            .and_then(|v| v.to_str())
            .context("Choose the node JSON")?;
        for name in [alias, self.user.as_str()] {
            ensure!(
                !name.is_empty()
                    && name.len() <= 63
                    && name.as_bytes()[0].is_ascii_alphanumeric()
                    && !name.contains("..")
                    && name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)),
                "Check SSH username and node name"
            );
        }
        ensure!(
            self.profile.metadata()?.len() < 1024 * 1024,
            "Profile too large"
        );
        let node: Node = serde_json::from_slice(&std::fs::read(&self.profile)?)?;
        let addr = node.address.context("Missing IPv4 address")?;
        let port = node.port.unwrap_or(22);
        ensure!(
            port > 0 && !addr.is_loopback() && !addr.is_unspecified() && !addr.is_multicast(),
            "Invalid endpoint"
        );
        let selection = if node.onboarded {
            node.sources
        } else {
            node.extra_sources
        };
        let hash = Sha256::digest(serde_json::to_vec(&(
            &selection,
            node.excludes,
            node.native,
        ))?);
        let remote = format!(
            r#"set -eu; f="$HOME/.local/bin/statusnik-backup"; test -f "$f"; test ! -L "$f"; echo 'abefb9aef65ba9491c44faa34e218b0fee03c33965ea02a1563dc63b6c0faf2f  '"$f" | sha256sum -c - >/dev/null; exec "$f" collect {alias} {hash:x}"#
        );
        let mut tmp = tempfile::NamedTempFile::new_in(&self.folder)?;
        let mut system = [0u16; 512];
        let n = unsafe {
            windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW(
                system.as_mut_ptr(),
                system.len() as u32,
            )
        } as usize;
        ensure!(n > 0 && n < system.len());
        let ssh = Path::new(&String::from_utf16(&system[..n])?).join("OpenSSH/ssh.exe");
        let source = route(addr, &self.adapter)?;
        let mut child = Command::new(ssh)
            .creation_flags(0x08000000)
            .args([
                "-F",
                "none",
                "-T",
                "-oBatchMode=yes",
                "-oStrictHostKeyChecking=yes",
                "-oClearAllForwardings=yes",
                "-oForwardAgent=no",
                "-oConnectTimeout=15",
                "-oServerAliveInterval=20",
                "-b",
                &source.to_string(),
                "-p",
                &port.to_string(),
                "-l",
                &self.user,
                &addr.to_string(),
                &remote,
            ])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
            .context("Install Windows OpenSSH Client")?;
        let result = store::encrypt(child.stdout.take().unwrap(), &id, tmp.as_file_mut());
        if result.is_err() {
            let _ = child.kill();
        }
        let status = child.wait()?;
        result?;
        ensure!(
            status.success(),
            "Backup failed. Check host key, SSH agent, node profile and worker version."
        );
        ensure!(route(addr, &self.adapter)? == source, "VPN route changed");
        let index = store::scan(tmp.path(), &id, None)?;
        for name in selection {
            let path = if let Some(rel) = name.strip_prefix('/') {
                format!("server-root/{rel}")
            } else {
                format!("custom/{name}")
            };
            ensure!(
                index.contains_key(&path)
                    || index
                        .keys()
                        .any(|k| k.strip_prefix(&path).is_some_and(|s| s.starts_with('/'))),
                "Missing selected source"
            );
        }
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_secs();
        let path = self.folder.join(format!("{alias}-{stamp}.tar.gz.age"));
        tmp.persist_noclobber(&path)?;
        Ok(path)
    }
}
