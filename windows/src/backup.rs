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
fn route(address: Ipv4Addr, adapter: &str) -> Result<Ipv4Addr> {
    ensure!(
        !adapter.trim().is_empty(),
        crate::locale::tr(
            "Enter the Windows VPN adapter name",
            "Введите имя адаптера VPN в Windows"
        )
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
            crate::locale::tr("No VPN route", "Нет маршрута VPN")
        );
        row.InterfaceLuid = route.InterfaceLuid;
        ensure!(
            GetIfEntry2(&mut row) == 0,
            crate::locale::tr(
                "Cannot inspect VPN adapter",
                "Не удалось проверить адаптер VPN"
            )
        );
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
        crate::locale::tr(
            "Route does not use the requested virtual adapter",
            "Маршрут не проходит через указанный виртуальный адаптер"
        )
    );
    ensure!(
        !ip.is_unspecified() && !ip.is_loopback(),
        crate::locale::tr("Invalid VPN address", "Некорректный адрес VPN")
    );
    Ok(ip)
}
impl Job {
    pub(crate) fn endpoint(&self, expected: Option<&str>) -> Result<(&str, Node, Ipv4Addr, u16)> {
        let alias =
            self.profile
                .file_stem()
                .and_then(|v| v.to_str())
                .context(crate::locale::tr(
                    "Choose the node JSON",
                    "Выберите JSON-профиль узла",
                ))?;
        ensure!(
            crate::connect::name(alias),
            crate::locale::tr("Check node name", "Проверьте имя узла")
        );
        ensure!(
            self.profile.metadata()?.len() < 1024 * 1024,
            crate::locale::tr("Profile too large", "Слишком большой профиль")
        );
        let bytes = std::fs::read(&self.profile)?;
        if let Some(hash) = expected {
            ensure!(
                format!("{:x}", Sha256::digest(&bytes)) == hash,
                crate::locale::tr(
                    "Profile changed. Review and save the plan again.",
                    "Профиль изменился. Проверьте и сохраните план заново."
                )
            );
        }
        let node: Node = serde_json::from_slice(&bytes)?;
        let addr = node.address.context(crate::locale::tr(
            "Missing IPv4 address",
            "Не указан IPv4-адрес",
        ))?;
        let port = node.port.unwrap_or(22);
        ensure!(
            port > 0 && !addr.is_loopback() && !addr.is_unspecified() && !addr.is_multicast(),
            crate::locale::tr("Invalid endpoint", "Некорректный адрес или порт")
        );
        Ok((alias, node, addr, port))
    }
    pub(crate) fn source(&self, addr: Ipv4Addr) -> Result<Option<Ipv4Addr>> {
        if self.direct {
            Ok(None)
        } else {
            route(addr, &self.adapter).map(Some)
        }
    }
    pub(crate) fn ssh(
        &self,
        addr: Ipv4Addr,
        port: u16,
        remote: &str,
    ) -> Result<(Command, Option<Ipv4Addr>)> {
        ensure!(
            crate::connect::name(&self.user),
            crate::locale::tr("Check SSH username", "Проверьте имя пользователя SSH")
        );
        let mut system = [0u16; 512];
        let n = unsafe {
            windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW(
                system.as_mut_ptr(),
                system.len() as u32,
            )
        } as usize;
        ensure!(n > 0 && n < system.len());
        let ssh = Path::new(&String::from_utf16(&system[..n])?).join("OpenSSH/ssh.exe");
        let source = self.source(addr)?;
        let mut cmd = Command::new(ssh);
        cmd.creation_flags(0x08000000).args([
            "-F",
            "none",
            "-T",
            "-oBatchMode=yes",
            "-oStrictHostKeyChecking=yes",
            "-oClearAllForwardings=yes",
            "-oForwardAgent=no",
            "-oConnectTimeout=15",
            "-oServerAliveInterval=20",
        ]);
        if let Some(ip) = source {
            cmd.arg("-b").arg(ip.to_string());
        }
        cmd.args([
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
        self.install_filtered(setup, worker, &[])
    }
    pub fn install_filtered(
        &self,
        setup: &crate::connect::Setup,
        worker: &Path,
        masks: &[String],
    ) -> Result<()> {
        self.validate_install(setup)?;
        let mut bytes = setup.profile_for(self.direct)?;
        if !masks.is_empty() {
            let mut profile: serde_json::Value = serde_json::from_slice(&bytes)?;
            profile["excludes"] = serde_json::json!(masks);
            bytes = serde_json::to_vec(&profile)?;
        }
        let external;
        let worker = if crate::connect::WORKER.is_empty() {
            ensure!(
                worker.metadata()?.len() < 32 << 20,
                crate::locale::tr(
                    "Unexpected worker size",
                    "Неверный размер серверного модуля"
                )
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
        let mut tmp = tempfile::NamedTempFile::new_in(self.profile.parent().context(
            crate::locale::tr("Choose a profile folder", "Выберите папку для профилей"),
        )?)?;
        tmp.write_all(&bytes)?;
        tmp.as_file().sync_all()?;
        let marker = self.profile.with_extension("pending");
        ensure!(!self.profile.try_exists()?, "Profile already exists");
        let pending = std::fs::File::create_new(&marker)?;
        pending.sync_all()?;
        drop(pending);
        tmp.persist_noclobber(&self.profile)
            .context(crate::locale::tr(
                "Choose an unused profile name",
                "Выберите свободное имя профиля",
            ))?;
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .context(crate::locale::tr(
                "Profile saved. Install Windows OpenSSH Client",
                "Профиль сохранён. Установите клиент OpenSSH для Windows.",
            ))?;
        let mut input = child.stdin.take().unwrap();
        let write = input
            .write_all(worker)
            .and_then(|_| input.write_all(&bytes));
        drop(input);
        let status = child.wait()?;
        ensure!(
            write.is_ok() && status.success(),
            crate::locale::tr(
                "Could not confirm install. Local profile retained. Check SSH, runtime and paths before retrying.",
                "Установка не подтверждена. Профиль сохранён. Проверьте SSH, окружение и пути перед повтором."
            )
        );
        ensure!(
            self.source(addr)? == source,
            crate::locale::tr(
                "VPN route changed. Check installation.",
                "Маршрут VPN изменился. Проверьте установку."
            )
        );
        Ok(())
    }
    fn validate_install(&self, setup: &crate::connect::Setup) -> Result<()> {
        store::identity(&self.key)?;
        ensure!(
            self.folder.is_dir(),
            crate::locale::tr("Choose a backup directory", "Выберите папку для копий")
        );
        ensure!(
            self.profile.file_stem().and_then(|v| v.to_str()) == Some(&setup.alias),
            crate::locale::tr(
                "Profile filename must match the node name",
                "Имя файла профиля должно совпадать с именем узла"
            )
        );
        Ok(())
    }
    pub fn trial(&self) -> Result<()> {
        let temp = tempfile::tempdir_in(&self.folder)?;
        let mut trial = self.clone();
        trial.folder = temp.path().to_owned();
        let pin = format!("{:x}", Sha256::digest(std::fs::read(&self.profile)?));
        let recipient = store::identity(&self.key)?.to_public().to_string();
        trial.collect_inner(Some((&pin, &recipient)), true)?;
        self.endpoint(Some(&pin))?;
        ensure!(store::identity(&self.key)?.to_public().to_string() == recipient);
        temp.close()?;
        let marker = self.profile.with_extension("pending");
        if marker.try_exists()? {
            std::fs::remove_file(marker)?;
        }
        Ok(())
    }
    pub fn browse(
        &self,
        path: String,
        fresh: Option<crate::connect::Setup>,
    ) -> Result<browse::View> {
        let bytes = self.read_remote(&path, fresh)?;
        browse::parse(path, &bytes)
    }
    pub fn read_remote(&self, path: &str, fresh: Option<crate::connect::Setup>) -> Result<Vec<u8>> {
        browse::validate(path)?;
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
            .context(crate::locale::tr(
                "Install Windows OpenSSH Client",
                "Установите клиент OpenSSH для Windows",
            ))?;

        let mut stdout = child.stdout.take().unwrap();
        let mut stdin = child.stdin.take().unwrap();
        let path_copy = path.to_owned();
        let data = std::thread::spawn(move || -> Result<Vec<u8>> {
            writeln!(stdin, "{path_copy}")?;
            drop(stdin);
            let mut bytes = Vec::new();
            (&mut stdout)
                .take(crate::browse::LIVE_LIMIT + 10)
                .read_to_end(&mut bytes)?;
            ensure!(
                bytes.len() as u64 <= crate::browse::LIVE_LIMIT + 9,
                crate::locale::tr("Response too large", "Слишком большой ответ")
            );
            Ok(bytes)
        });
        let start = std::time::Instant::now();
        while child.try_wait()?.is_none() {
            if start.elapsed().as_secs() > 40 {
                let _ = child.kill();
                let _ = child.wait();
                anyhow::bail!(crate::locale::tr(
                    "Server read timed out",
                    "Истекло время ожидания ответа сервера"
                ));
            }
            std::thread::sleep(std::time::Duration::from_millis(40));
        }
        let status = child.wait()?;
        let bytes = data.join().map_err(|_| {
            anyhow::anyhow!(crate::locale::tr(
                "SSH interrupted",
                "SSH-соединение прервано"
            ))
        })??;
        ensure!(
            status.code() != Some(42),
            crate::locale::tr(
                "Limit of 32 MiB or 20,000 entries exceeded",
                "Превышено ограничение в 32 МиБ или 20 000 записей"
            )
        );
        ensure!(
            status.success(),
            crate::locale::tr(
                "Check SSH host key, agent, Python 3 and read access",
                "Проверьте ключ хоста, SSH-агент, Python 3 и права чтения"
            )
        );
        ensure!(
            self.source(addr)? == source,
            crate::locale::tr("VPN route changed", "Маршрут VPN изменился")
        );
        Ok(bytes)
    }
    pub fn validate(&self) -> Result<()> {
        self.endpoint(None)?;
        ensure!(
            (self.direct || !self.adapter.trim().is_empty()) && self.folder.is_dir(),
            crate::locale::tr(
                "Choose a VPN adapter and backup folder",
                "Выберите адаптер VPN и папку для копий"
            )
        );
        Ok(())
    }
    pub fn run(&self) -> Result<PathBuf> {
        self.collect(None)
    }
    pub fn collect(&self, pin: Option<(&str, &str)>) -> Result<PathBuf> {
        self.collect_inner(pin, false)
    }
    fn collect_inner(&self, pin: Option<(&str, &str)>, trial: bool) -> Result<PathBuf> {
        ensure!(
            trial || !self.profile.with_extension("pending").try_exists()?,
            crate::locale::tr(
                "Test this server first",
                "Сначала проверьте резервное копирование"
            )
        );
        ensure!(
            !self
                .profile
                .with_extension("sources-pending")
                .try_exists()?,
            crate::locale::tr(
                "Finish the pending source update first",
                "Сначала завершите обновление источников"
            )
        );
        let id = store::identity(&self.key)?;
        ensure!(
            self.folder.is_dir(),
            crate::locale::tr("Choose a backup directory", "Выберите папку для копий")
        );
        let (alias, node, addr, port) = self.endpoint(pin.map(|p| p.0))?;
        if let Some((_, recipient)) = pin {
            ensure!(
                id.to_public().to_string() == recipient,
                crate::locale::tr(
                    "Identity changed. Review the plan.",
                    "Ключ изменился. Проверьте план."
                )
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
        let mut child = cmd.stdin(Stdio::null()).spawn().context(crate::locale::tr(
            "Install Windows OpenSSH Client",
            "Установите клиент OpenSSH для Windows",
        ))?;
        let result = store::encrypt(child.stdout.take().unwrap(), &id, tmp.as_file_mut());
        if result.is_err() {
            let _ = child.kill();
        }
        let status = child.wait()?;
        result?;
        ensure!(
            status.success(),
            crate::locale::tr(
                "Backup failed. Check host key, SSH agent, node profile and worker version.",
                "Не удалось создать копию. Проверьте ключ хоста, SSH-агент, профиль и версию модуля."
            )
        );
        ensure!(
            self.source(addr)? == source,
            crate::locale::tr("VPN route changed", "Маршрут VPN изменился")
        );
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
                crate::locale::tr("Missing selected source", "Нет выбранного источника")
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
