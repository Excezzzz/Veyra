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
pub(crate) struct Node {
    pub(crate) address: Option<Ipv4Addr>,
    pub(crate) port: Option<u16>,
    pub(crate) onboarded: bool,
    pub(crate) native: bool,
    pub(crate) sources: Vec<String>,
    pub(crate) extra_sources: Vec<String>,
    pub(crate) excludes: Vec<String>,
}
use crate::{browse, plans::Job};
use std::io::{Read, Write};
pub(crate) fn route(address: Ipv4Addr, adapter: &str) -> Result<Ipv4Addr> {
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
    pub(crate) fn endpoint(&self, expected: Option<&str>) -> Result<(&str, Node, Ipv4Addr, u16)> {
        let alias = self
            .profile
            .file_stem()
            .and_then(|v| v.to_str())
            .context("Choose the node JSON")?;
        ensure!(crate::connect::name(alias), "Check node name");
        ensure!(
            self.profile.metadata()?.len() < 1024 * 1024,
            "Profile too large"
        );
        let bytes = std::fs::read(&self.profile)?;
        if let Some(hash) = expected {
            ensure!(
                format!("{:x}", Sha256::digest(&bytes)) == hash,
                "Profile changed. Review and save the plan again."
            );
        }
        let node: Node = serde_json::from_slice(&bytes)?;
        let addr = node.address.context("Missing IPv4 address")?;
        let port = node.port.unwrap_or(22);
        ensure!(
            port > 0 && !addr.is_loopback() && !addr.is_unspecified() && !addr.is_multicast(),
            "Invalid endpoint"
        );
        Ok((alias, node, addr, port))
    }
    pub(crate) fn ssh(
        &self,
        addr: Ipv4Addr,
        port: u16,
        remote: &str,
    ) -> Result<(Command, Ipv4Addr)> {
        ensure!(crate::connect::name(&self.user), "Check SSH username");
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
        let mut cmd = Command::new(ssh);
        cmd.creation_flags(0x08000000)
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
                remote,
            ])
            .stderr(Stdio::null())
            .stdout(Stdio::piped());
        Ok((cmd, source))
    }
    pub fn install(&self, setup: &crate::connect::Setup, worker: &Path) -> Result<()> {
        self.validate_install(setup)?;
        let bytes = setup.profile()?;
        let external;
        let worker = if crate::connect::WORKER.is_empty() {
            ensure!(
                worker.metadata()?.len() < 32 << 20,
                "Unexpected worker size"
            );
            external = std::fs::read(worker)?;
            &external[..]
        } else {
            crate::connect::WORKER
        };
        let remote = setup.command(worker)?;
        let (addr, port) = setup.endpoint()?;
        let (mut cmd, source) = self.ssh(addr, port, &remote)?;
        // Keep the exact profile for recovery if the SSH reply is lost.
        let mut tmp = tempfile::NamedTempFile::new_in(
            self.profile.parent().context("Choose a profile folder")?,
        )?;
        tmp.write_all(&bytes)?;
        tmp.as_file().sync_all()?;
        tmp.persist_noclobber(&self.profile)
            .context("Choose an unused profile name")?;
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .context("Profile saved. Install Windows OpenSSH Client")?;
        let mut input = child.stdin.take().unwrap();
        let write = input
            .write_all(worker)
            .and_then(|_| input.write_all(&bytes));
        drop(input);
        let status = child.wait()?;
        ensure!(
            write.is_ok() && status.success(),
            "Could not confirm install. Local profile retained. Check SSH, runtime and paths before retrying."
        );
        ensure!(
            route(addr, &self.adapter)? == source,
            "VPN route changed. Check installation."
        );
        Ok(())
    }
    fn validate_install(&self, setup: &crate::connect::Setup) -> Result<()> {
        store::identity(&self.key)?;
        ensure!(self.folder.is_dir(), "Choose a backup directory");
        ensure!(
            self.profile.file_stem().and_then(|v| v.to_str()) == Some(&setup.alias),
            "Profile filename must match the node name"
        );
        Ok(())
    }
    pub fn trial(&self) -> Result<()> {
        let temp = tempfile::tempdir_in(&self.folder)?;
        let mut trial = self.clone();
        trial.folder = temp.path().to_owned();
        trial.run()?;
        temp.close()?;
        Ok(())
    }
    pub fn browse(
        &self,
        path: String,
        fresh: Option<crate::connect::Setup>,
    ) -> Result<browse::View> {
        browse::validate(&path)?;
        let (addr, port) = if let Some(setup) = fresh {
            setup.endpoint()?
        } else {
            let (_, _, addr, port) = self.endpoint(None)?;
            (addr, port)
        };
        let (mut cmd, source) = self.ssh(addr, port, browse::SCRIPT)?;
        let mut child = cmd
            .stdin(Stdio::piped())
            .spawn()
            .context("Install Windows OpenSSH Client")?;

        let mut stdout = child.stdout.take().unwrap();
        let mut stdin = child.stdin.take().unwrap();
        let path_copy = path.clone();
        let data = std::thread::spawn(move || -> Result<Vec<u8>> {
            writeln!(stdin, "{path_copy}")?;
            drop(stdin);
            let mut bytes = Vec::new();
            (&mut stdout)
                .take(store::LIMIT + 10)
                .read_to_end(&mut bytes)?;
            ensure!(bytes.len() as u64 <= store::LIMIT + 9, "Response too large");
            Ok(bytes)
        });
        let start = std::time::Instant::now();
        while child.try_wait()?.is_none() {
            if start.elapsed().as_secs() > 40 {
                let _ = child.kill();
                let _ = child.wait();
                anyhow::bail!("Server read timed out");
            }
            std::thread::sleep(std::time::Duration::from_millis(40));
        }
        let status = child.wait()?;
        let bytes = data
            .join()
            .map_err(|_| anyhow::anyhow!("SSH interrupted"))??;
        ensure!(
            status.code() != Some(42),
            "Limit of 8 MiB or 20,000 entries exceeded"
        );
        ensure!(
            status.success(),
            "Check SSH host key, agent, Python 3 and read access"
        );
        ensure!(route(addr, &self.adapter)? == source, "VPN route changed");
        browse::parse(path, &bytes)
    }
    pub fn validate(&self) -> Result<()> {
        self.endpoint(None)?;
        ensure!(
            !self.adapter.trim().is_empty() && self.folder.is_dir(),
            "Choose a VPN adapter and backup folder"
        );
        Ok(())
    }
    pub fn run(&self) -> Result<PathBuf> {
        self.collect(None)
    }
    pub fn collect(&self, pin: Option<(&str, &str)>) -> Result<PathBuf> {
        ensure!(
            !self
                .profile
                .with_extension("sources-pending")
                .try_exists()?,
            "Finish the pending source update first"
        );
        let id = store::identity(&self.key)?;
        ensure!(self.folder.is_dir(), "Choose a backup directory");
        let (alias, node, addr, port) = self.endpoint(pin.map(|p| p.0))?;
        if let Some((_, recipient)) = pin {
            ensure!(
                id.to_public().to_string() == recipient,
                "Identity changed. Review the plan."
            );
        }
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
        let worker_hash = crate::connect::HASH;
        let remote = format!(
            r#"set -eu; f="$HOME/.local/bin/statusnik-backup"; test -f "$f"; test ! -L "$f"; echo '{worker_hash}  '"$f" | sha256sum -c - >/dev/null; exec "$f" collect {alias} {hash:x}"#
        );
        let mut tmp = tempfile::NamedTempFile::new_in(&self.folder)?;
        let (mut cmd, source) = self.ssh(addr, port, &remote)?;
        let mut child = cmd
            .stdin(Stdio::null())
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
