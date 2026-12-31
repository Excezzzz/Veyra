#[allow(dead_code)]
#[path = "../../src/archive.rs"]
mod archive;
mod filter;
mod onboard;
mod presets;
mod remote;
mod restore;
#[path = "../../src/schedule.rs"]
mod schedule;
mod transport;
use anyhow::{Context, Result, bail, ensure};
use archive::{HOSTS, Session, home};
use schedule::Schedule;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    os::{fd::AsRawFd, unix::fs::MetadataExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};
use tempfile::NamedTempFile;

fn ip(h: &str) -> Result<std::net::Ipv4Addr> {
    ensure!(HOSTS.contains(&h));
    let ip = archive::nodes::node(h)
        .and_then(|n| n.address)
        .context("missing VPN address")?;
    check_route(ip)?;
    Ok(ip)
}
fn check_route(ip: std::net::Ipv4Addr) -> Result<()> {
    let route: Value = serde_json::from_slice(
        &Command::new(archive::nodes::ip_command())
            .args(["-j", "route", "get", &ip.to_string()])
            .output()?
            .stdout,
    )?;
    ensure!(
        route[0]["dev"] == archive::nodes::interface()?,
        "VPN route unavailable"
    );
    Ok(())
}
fn connect(ip: std::net::Ipv4Addr, port: u16) -> Result<()> {
    check_route(ip)?;
    use nix::sys::socket::{ControlMessage, MsgFlags, sendmsg};
    use socket2::{Domain, Socket, Type};
    let s = Socket::new(Domain::IPV4, Type::STREAM, None)?;
    s.bind_device(Some(archive::nodes::interface()?.as_bytes()))?;
    s.connect_timeout(
        &std::net::SocketAddrV4::new(ip, port).into(),
        Duration::from_secs(12),
    )?;
    s.set_nonblocking(false)?;
    sendmsg::<()>(
        1,
        &[io::IoSlice::new(&[0])],
        &[ControlMessage::ScmRights(&[s.as_raw_fd()])],
        MsgFlags::empty(),
        None,
    )?;
    Ok(())
}
fn ssh(h: &str, cmd: &str) -> Result<Command> {
    let n = archive::nodes::node(h).context("unknown host")?;
    ssh_at(h, ip(h)?, n.port.unwrap_or(22), cmd, false)
}
fn ssh_at(
    h: &str,
    addr: std::net::Ipv4Addr,
    port: u16,
    cmd: &str,
    direct: bool,
) -> Result<Command> {
    ensure!(archive::nodes::valid_name(h) && port > 0);
    let mut c = Command::new("/usr/bin/ssh");
    // Prevent an SSH configuration with SendEnv wildcards forwarding app secrets.
    c.env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", home());
    if let Some(sock) = std::env::var_os("SSH_AUTH_SOCK") {
        c.env("SSH_AUTH_SOCK", sock);
    }
    c.stderr(Stdio::null());
    c.args([
        "-oBatchMode=yes",
        "-oStrictHostKeyChecking=yes",
        "-oControlPath=none",
        "-oClearAllForwardings=yes",
        "-oForwardAgent=no",
        "-oForwardX11=no",
        "-oPermitLocalCommand=no",
        "-oConnectTimeout=15",
        "-oServerAliveInterval=20",
        "-T",
        &format!("-oPort={port}"),
        &format!("-oHostName={addr}"),
    ]);
    if direct {
        c.arg("-oProxyCommand=none");
    } else {
        check_route(addr)?;
        let exe = std::env::current_exe()?;
        let path = exe.to_str().context("invalid executable path")?;
        ensure!(!path.contains(['\'', '%', '\n', '\r']));
        c.args([
            "-oProxyUseFdpass=yes",
            &format!("-oProxyCommand='{path}' socket-at {addr} {port}"),
        ]);
    }
    c.args([h, cmd]);
    Ok(c)
}
fn run(c: &mut Command, b: &[u8]) -> Result<Vec<u8>> {
    let mut p = c
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let res = p.stdin.take().unwrap().write_all(b);
    let mut out = Vec::new();
    const MAX: u64 = 4 * 1024 * 1024;
    let read = p.stdout.take().unwrap().take(MAX + 1).read_to_end(&mut out);
    if read.is_err() || out.len() as u64 > MAX {
        let _ = p.kill();
    }
    let status = p.wait()?;
    res?;
    read?;
    ensure!(
        out.len() as u64 <= MAX && status.success(),
        "subprocess failed or response too large"
    );
    Ok(out)
}
fn key() -> PathBuf {
    home().join(".config/statusnik-backup/identity")
}
fn public(p: &Path) -> Result<String> {
    let m = p.symlink_metadata()?;
    ensure!(m.is_file() && m.uid() == unsafe { libc::getuid() } && m.mode() & 0o077 == 0);
    let data = run(
        Command::new(archive::age_tool("age-keygen"))
            .arg("-y")
            .arg(p),
        &[],
    )?;
    let s = std::str::from_utf8(&data)?.lines().next().context("key")?;
    ensure!(s.starts_with("age1") && s.len() == 62 && s.bytes().all(|c| c.is_ascii_alphanumeric()));
    Ok(s.into())
}
fn fingerprint(s: &str) -> String {
    format!("{:x}", Sha256::digest(s))[..16].into()
}
fn lock() -> Result<File> {
    let f = File::options()
        .create(true)
        .append(true)
        .open(home().join(".config/statusnik-backup/job.lock"))?;
    f.try_lock()
        .context("Другая операция Veyra уже выполняется")?;
    Ok(f)
}
fn age() -> Command {
    Command::new(archive::age_tool("age"))
}
fn rotate() -> Result<String> {
    ensure!(!HOSTS.is_empty(), "no nodes");
    let _lock = lock()?;
    replace_key(&key(), publish)
}
fn replace_key(identity: &Path, notify: impl FnOnce(&str) -> Result<()>) -> Result<String> {
    let old = public(identity)?;
    let mut tmp = NamedTempFile::new_in(identity.parent().unwrap())?;
    tmp.write_all(&run(
        &mut Command::new(archive::age_tool("age-keygen")),
        &[],
    )?)?;
    tmp.write_all(b"\n")?;
    tmp.write_all(&fs::read(identity)?)?;
    tmp.as_file().sync_all()?;
    let new = public(tmp.path())?;
    ensure!(new != old);
    for k in [&old, &new] {
        let mut probe = [0u8; 48];
        File::open("/dev/urandom")?.read_exact(&mut probe)?;
        let cipher = run(age().args(["-r", k]), &probe)?;
        ensure!(run(age().args(["-d", "-i"]).arg(tmp.path()), &cipher)? == probe);
    }
    notify(&new)?;
    tmp.persist(identity)?;
    File::open(identity.parent().unwrap())?.sync_all()?;
    Ok(fingerprint(&new))
}
fn publish(new: &str) -> Result<()> {
    let data = format!("{new}\n");
    let fp = fingerprint(new);
    for &h in HOSTS.iter() {
        let cmd = format!(
            r#"set -eu
 umask 077
 mkdir -p ~/backups/recipients
 cd ~/backups/recipients
 test "$(pwd -P)" = "$HOME/backups/recipients"
 f={fp}.pub
 t=$(mktemp .key.XXXXXXXX)
 trap 'rm -f "$t"' EXIT
 cat >"$t"
 mv -n "$t" "$f"
 test -f "$f" && test ! -L "$f"
 sha256sum "$f""#
        );
        let out = run(&mut ssh(h, &cmd)?, data.as_bytes())
            .with_context(|| format!("{h} не подтвердил ключ"))?;
        ensure!(out.starts_with(format!("{:x}", Sha256::digest(&data)).as_bytes()));
    }
    Ok(())
}
// Existing 1.5.7/1.5.8 nodes speak the same collection protocol.
const PREVIOUS_WORKER: &str = "32a125ab4fd6804376f0bbd90d9b385cd973ab335c93a5d2dbea1b90ac536322|c07c02cf66dde310e1ba1390f2569d4a58c67bbe58814c2c4ff3ec1dc8a22815|bbca961c635c1f78eb2b5fa662615e1ed90a48a4b6678ea10bbf9b4f020b2577|abefb9aef65ba9491c44faa34e218b0fee03c33965ea02a1563dc63b6c0faf2f";
fn remote(h: &str, action: &str) -> Result<std::process::Child> {
    let exe = std::env::current_exe()?;
    let bytes = fs::read(exe)?;
    if action == "collect" {
        let n = archive::nodes::node(h).context("unknown host")?;
        let expected = format!(
            " {:x}",
            Sha256::digest(serde_json::to_vec(&(n.selection(), &n.excludes, n.native))?)
        );
        let cmd = format!(
            r#"set -eu
 f="$HOME/.local/bin/statusnik-backup"
 test -f "$f" && test ! -L "$f"
 case "$(sha256sum < "$f" | cut -d " " -f1)" in {:x}|{PREVIOUS_WORKER}) ;; *) exit 1 ;; esac
 exec "$f" collect {h}{expected}"#,
            Sha256::digest(&bytes)
        );
        let mut connection = if n.direct_ssh {
            ssh_at(
                h,
                n.address.context("missing address")?,
                n.port.unwrap_or(22),
                &cmd,
                true,
            )?
        } else {
            ssh(h, &cmd)?
        };
        return Ok(connection
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()?);
    }
    let cmd = format!(
        r#"set -eu
 umask 077
 d=$(mktemp -d "$HOME/.vault.XXXXXXXX")
 trap 'rm -f "$d/worker"; rmdir "$d"' EXIT
 dd bs={} count=1 iflag=fullblock status=none >"$d/worker"
 echo '{:x}  '"$d/worker" | sha256sum -c - >/dev/null
 chmod 700 "$d/worker"
 "$d/worker" {action} {h}"#,
        bytes.len(),
        Sha256::digest(&bytes)
    );
    let mut p = ssh(h, &cmd)?
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    if p.stdin.as_mut().unwrap().write_all(&bytes).is_err() {
        drop(p.stdin.take());
        p.wait()?;
        bail!("SSH")
    };
    Ok(p)
}
fn main() {
    unsafe {
        libc::umask(0o077);
    }
    let args: Vec<_> = std::env::args().skip(1).collect();
    let a: Vec<_> = args.iter().map(String::as_str).collect();
    if let Err(e) = dispatch(&a) {
        eprintln!("Veyra: {e}");
        std::process::exit(1)
    }
}
fn dispatch(a: &[&str]) -> Result<()> {
    archive::nodes::check()?;
    let v = match a {
        [] | ["help"] | ["--help"] => {
            println!(
                "Veyra · init | add ALIAS VPN_IP DIRECTORY...
Veyra · node [--direct] list ALIAS IPv4[:port] PATH | node [--direct] install ALIAS IPv4[:port] PATH... (install-native for bubblewrap)
Veyra · node [--exclude MASK] [--direct] estimate ALIAS IPv4[:port] PATH...
Veyra · node [--exclude MASK | --clear-excludes] sources ALIAS PATH... | node clear-extras ALIAS | schedule HOST [DAYS LOCAL_HOUR] | move DIRECTORY
Veyra · server: preset help | transport list
Veyra · client: info | retention HOST COUNT | pull | trial HOST | verify | inspect HOST DATE
Transport: vpn HOST | domain HOST NAME PORT | serve HOST IP:PORT"
            );
            return Ok(());
        }
        ["--version"] => {
            println!("Veyra {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        ["init"] => {
            let dir = home().join(".config/statusnik-backup");
            fs::create_dir_all(dir.join("nodes"))?;
            if !key().try_exists()? {
                let mut f = NamedTempFile::new_in(&dir)?;
                f.write_all(&run(
                    &mut Command::new(archive::age_tool("age-keygen")),
                    &[],
                )?)?;
                f.as_file().sync_all()?;
                public(f.path())?;
                f.persist_noclobber(key())?;
            }
            json!({"fingerprint":fingerprint(&public(&key())?)})
        }
        ["add", host, addr, paths @ ..] => {
            ensure!(
                archive::nodes::valid_name(host) && !paths.is_empty(),
                "add ALIAS VPN_IP DIRECTORY..."
            );
            let addr: std::net::Ipv4Addr = addr.parse()?;
            for path in paths {
                ensure!(
                    path.split('/').all(archive::nodes::valid_name)
                        && !path
                            .split('/')
                            .any(|n| matches!(n, ".ssh" | ".gnupg" | "backups")),
                    "expected a relative directory under HOME"
                );
            }
            let dir = home().join(".config/statusnik-backup/nodes");
            fs::create_dir_all(&dir)?;
            let mut t = NamedTempFile::new_in(&dir)?;
            serde_json::to_writer_pretty(&mut t, &json!({"address":addr,"sources":paths}))?;
            t.as_file().sync_all()?;
            t.persist_noclobber(dir.join(format!("{host}.json")))?;
            json!({"created":host})
        }
        ["preset", args @ ..] => return presets::cli(args),
        ["transport", args @ ..] => return transport::cli(args),
        ["socket-at", addr, port] => return connect(addr.parse()?, port.parse()?),
        ["node", "--stdin"] => {
            let input: Vec<String> = serde_json::from_reader(io::stdin().take(1024 * 1024))?;
            let args = input.iter().map(String::as_str).collect::<Vec<_>>();
            let mut rest = &args[usize::from(args.starts_with(&["--clear-excludes"]))..];
            while let ["--exclude", _, tail @ ..] = rest {
                rest = tail;
            }
            let verb = rest.get(usize::from(rest.first() == Some(&"--direct")));
            ensure!(
                matches!(
                    verb,
                    Some(
                        &("estimate"
                            | "list"
                            | "sources"
                            | "clear-extras"
                            | "install"
                            | "batch"
                            | "batch-native"
                            | "install-native")
                    )
                ),
                "unknown client operation"
            );
            return onboard::dispatch(&args);
        }
        ["node", args @ ..] => return onboard::dispatch(args),
        ["snapshot", latest] => {
            let rules = serde_json::from_reader(io::stdin().take(1024 * 1024))?;
            return remote::snapshot(
                Path::new("/source"),
                io::stdout().lock(),
                serde_json::from_str(latest)?,
                rules,
            );
        }
        ["collect", h] => return remote::collect(h),
        ["collect", h, expected] => {
            let n = archive::nodes::node(h).context("unknown host")?;
            ensure!(
                format!(
                    "{:x}",
                    Sha256::digest(serde_json::to_vec(&(n.selection(), &n.excludes, n.native))?)
                ) == *expected,
                "source selection mismatch"
            );
            return remote::collect(h);
        }
        ["copy", mode, file] => {
            return restore::copy(mode, file, Path::new("/job"), Path::new("/live"));
        }
        ["receive", id, sz, count, mode, hash, h] => {
            return restore::receive(h, id.parse()?, sz.parse()?, count.parse()?, mode, hash);
        }
        ["schedule", h] => {
            ensure!(HOSTS.contains(h), "Unknown server");
            json!(Schedule::read(h)?)
        }
        ["schedule", h, days, hour] => {
            ensure!(HOSTS.contains(h), "Unknown server");
            let schedule = Schedule {
                days: days.parse()?,
                hour: hour.parse()?,
            }
            .validate()?;
            let _guard = lock()?;
            let path = Schedule::path(h);
            let dir = path.parent().context("missing schedule folder")?;
            fs::create_dir_all(dir)?;
            ensure!(!dir.is_symlink() && !path.is_symlink());
            let mut tmp = NamedTempFile::new_in(dir)?;
            serde_json::to_writer(&mut tmp, &schedule)?;
            tmp.as_file().sync_all()?;
            tmp.persist(path.as_path())?;
            File::open(dir)?.sync_all()?;
            json!(schedule)
        }
        ["retention", h, count] => {
            ensure!(HOSTS.contains(h), "Unknown server");
            let count = count.parse::<std::num::NonZeroUsize>()?;
            let _guard = lock()?;
            let dir = home().join(".config/statusnik-backup/nodes");
            let path = dir.join(format!("{h}.json"));
            let original = fs::read(&path)?;
            let mut profile: Value = serde_json::from_slice(&original)?;
            profile["retention"] = json!(count);
            serde_json::from_value::<archive::nodes::Node>(profile.clone())?;
            let mut tmp = NamedTempFile::new_in(&dir)?;
            serde_json::to_writer_pretty(&mut tmp, &profile)?;
            tmp.as_file().sync_all()?;
            ensure!(
                !path.is_symlink() && fs::read(&path)? == original,
                "Profile changed"
            );
            tmp.persist(path)?;
            File::open(dir)?.sync_all()?;
            json!(count)
        }
        ["info"] => {
            let schedules: std::collections::BTreeMap<_, _> =
                HOSTS.iter().map(|&h| (h, Schedule::read(h).ok())).collect();
            let limits: std::collections::BTreeMap<_, _> = HOSTS
                .iter()
                .map(|&h| (h, archive::nodes::retention(h)))
                .collect();
            let services: std::collections::BTreeMap<_, _> = HOSTS
                .iter()
                .map(|&h| {
                    (
                        h,
                        restore::plans(h)
                            .iter()
                            .map(|p| &p.title)
                            .collect::<Vec<_>>(),
                    )
                })
                .collect();
            json!({"schedules":schedules,"storage":archive::root().canonicalize().unwrap_or_else(|_|archive::root()),"key":fingerprint(&public(&key())?),"services":services,"retention":limits})
        }
        ["rotate"] => json!(rotate()?),
        [m @ ("check" | "apply"), h, date, label, revision @ ..] if revision.len() <= 1 => {
            let _lock = lock()?;
            let s = Session::open(h, date).map_err(anyhow::Error::msg)?;
            ensure!(
                revision.first().is_none_or(|id| *id == s.revision()),
                "snapshot changed"
            );
            verify(&s)?;
            if *m == "check" {
                json!(restore::send(&s, label, m, None)?)
            } else {
                restore::send(&s, label, "check", None)?;
                let expected = s.info.clone();
                let stamp = s.revision();
                let (_, plan) = archive::nodes::restore_plan(
                    archive::nodes::node(h).context("host")?,
                    &s.files,
                    label,
                )
                .context("plan")?;
                drop(s);
                let mut previous = None;
                download(
                    h,
                    &public(&key())?,
                    Download::Safeguard(&plan, &mut previous),
                )?;
                let s = Session::open(h, date).map_err(anyhow::Error::msg)?;
                ensure!(
                    s.info == expected && stamp == s.revision() && s.unchanged(),
                    "snapshot changed"
                );
                verify(&s)?;
                json!(restore::send(&s, label, m, previous)?)
            }
        }
        ["move", dir] => json!(relocate(Path::new(dir))?),
        ["pull"] => return pull(false),
        ["scheduled"] => return pull(true),
        ["verify"] => return verify_latest(),
        ["inspect", h, date] => {
            let s = Session::open(h, date).map_err(anyhow::Error::msg)?;
            verify(&s)?;
            json!(format!(
                "Снимок {h} за {date} проверен. Файлов — {}. Ошибок целостности не найдено.",
                s.files.len()
            ))
        }
        ["trial", h] => {
            let _guard = lock()?;
            return download(h, &public(&key())?, Download::Trial);
        }
        _ => bail!("unknown operation"),
    };
    println!("{v}");
    Ok(())
}
fn verify(s: &Session) -> Result<()> {
    let h = s.info.host.as_str();
    let node = archive::nodes::node(h).context("missing profile")?;
    ensure!(!s.files.is_empty(), "empty snapshot");
    let mut req: Vec<_> = node.required.iter().collect();
    let has = |p: &str| s.files.iter().any(|e| e.name.starts_with(p));
    if node
        .legacy
        .as_ref()
        .is_none_or(|[prev, now]| !has(prev) || has(now))
    {
        req.extend(&node.current);
    }
    for (prefix, files) in &node.conditional {
        if has(prefix) {
            req.extend(files);
        }
    }
    for p in req {
        ensure!(
            s.files.iter().any(|e| e.name == *p && e.bytes > 0),
            "missing {p}"
        )
    }
    for e in &s.files {
        let mut header = [0; 16];
        s.prefix(e, &mut header)?;
        if e.name == node.json_file {
            ensure!(e.bytes < 16 << 20);
            let mut b = vec![0; e.bytes as usize];
            s.prefix(e, &mut b)?;
            ensure!(serde_json::from_slice::<Value>(&b)?.is_object())
        }
        if node.postgres.as_ref().is_some_and(|pg| pg[3] == e.name) {
            ensure!(header.starts_with(b"PGDMP"))
        }
        if &header == b"SQLite format 3\0" {
            ensure!(e.bytes < archive::space()?);
            let mut t = NamedTempFile::new_in("/dev/shm")?;
            s.copy(e, t.as_file_mut())?;
            let db = rusqlite::Connection::open_with_flags(
                t.path(),
                rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
            )?;
            db.execute_batch(
                "pragma trusted_schema=off;pragma query_only=on;pragma temp_store=memory",
            )?;
            ensure!(db.query_row("pragma integrity_check", [], |r| r.get::<_, String>(0))? == "ok");
            db.query_row(
                "select 1 from sqlite_schema where type='table' limit 1",
                [],
                |_| Ok(()),
            )?;
        } else {
            ensure!(
                ![".db", ".sqlite", ".sqlite3"]
                    .iter()
                    .any(|x| e.name.ends_with(x))
            )
        }
    }
    Ok(())
}
fn verify_latest() -> Result<()> {
    let list = archive::scan()?;
    for &h in HOSTS.iter() {
        let e = list.iter().find(|e| e.host == h).context("archive")?;
        verify(&Session::open(h, &e.date).map_err(anyhow::Error::msg)?)?;
        println!("{h} ok");
    }
    Ok(())
}
fn free(p: &Path) -> Result<u64> {
    let s = nix::sys::statvfs::statvfs(p)?;
    Ok(s.blocks_available() * s.fragment_size())
}
enum Download<'a> {
    Daily,
    Trial,
    Safeguard(&'a archive::nodes::Plan, &'a mut Option<[u8; 32]>),
}
fn download(h: &str, k: &str, mode: Download<'_>) -> Result<()> {
    let trial = matches!(mode, Download::Trial);
    let daily = matches!(mode, Download::Daily);
    ensure!(HOSTS.contains(&h));
    let root = archive::root();
    if !root.is_symlink() {
        fs::create_dir_all(&root)?;
    }
    let dir = root.canonicalize()?.join(h);
    fs::create_dir_all(&dir)?;
    ensure!(!dir.is_symlink());
    let (day, _) = schedule::local_clock()?;
    let dest = dir.join(format!("{h}-{day}.tar.gz.age"));
    if daily && dest.try_exists()? {
        ensure!(dest.is_file() && !dest.is_symlink() && dest.metadata()?.len() > 0);
        return Ok(());
    }
    ensure!(free(&dir)? > 512 << 20, "Keep at least 512 MiB free");
    if daily {
        for entry in fs::read_dir(&dir)? {
            let file = entry?;
            if file
                .file_name()
                .to_string_lossy()
                .starts_with(".vault-part-")
                && file.file_type()?.is_file()
            {
                fs::remove_file(file.path())?;
            }
        }
    }
    let part = tempfile::Builder::new()
        .prefix(if trial {
            ".vault-test-"
        } else {
            ".vault-part-"
        })
        .tempfile_in(&dir)?;
    let mut p = if transport::configured(h)? {
        Command::new(std::env::current_exe()?)
            .args(["transport", "fetch", h])
            .stdout(Stdio::piped())
            .spawn()?
    } else {
        remote(h, "collect")?
    };
    drop(p.stdin.take());
    let mut encrypt = age()
        .args(["-r", k])
        .stdin(p.stdout.take().unwrap())
        .stdout(Stdio::piped())
        .spawn()?;
    let result = (|| -> Result<()> {
        let mut encrypted = encrypt.stdout.take().unwrap();
        let mut file = part.reopen()?;
        loop {
            let room = free(&dir)?.saturating_sub(512 << 20);
            ensure!(room > 0, "Not enough space for backup");
            let chunk = room.min(16 << 20);
            if io::copy(&mut encrypted.by_ref().take(chunk), &mut file)? < chunk {
                break;
            }
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = encrypt.kill();
        let _ = p.kill();
    }
    let encrypted = encrypt.wait()?;
    let sent = p.wait()?;
    result?;
    ensure!(sent.success() && encrypted.success(), "transfer {h}");
    part.as_file().sync_all()?;
    let info = archive::CopyInfo {
        host: h.into(),
        date: day,
        bytes: part.as_file().metadata()?.len(),
        modified: 0,
    };
    let session = Session::decrypt(info, part.path(), &key()).map_err(anyhow::Error::msg)?;
    verify(&session)?;
    let node = archive::nodes::node(h).context("missing profile")?;
    {
        for name in node.selection() {
            let path = onboard::archive_path(name);
            ensure!(
                session
                    .files
                    .iter()
                    .any(|e| Path::new(&e.name).starts_with(&path)),
                "selected source is empty or missing from snapshot"
            );
        }
        let marker = archive::nodes::pending(h);
        if trial && marker.try_exists()? {
            fs::remove_file(marker)?;
        }
    }
    if let Download::Safeguard(plan, previous) = mode {
        let main = format!("{}/{}", plan.base, plan.file);
        ensure!(
            session.files.iter().any(|e| e.name == main && e.bytes > 0),
            "recovery point lacks service data"
        );
        if plan.containers.is_empty() {
            let e = session
                .files
                .iter()
                .find(|e| e.name == main)
                .context("file")?;
            let mut hash = Sha256::new();
            io::copy(&mut session.reader(e)?, &mut hash)?;
            *previous = Some(hash.finalize().into());
        }
        drop(session);
        return publish_safeguard(part, &dir, h);
    }
    drop(session);
    if trial {
        println!("{}", json!({"verified":true}));
    } else {
        println!("{h} verified");
    }
    if !trial {
        part.persist_noclobber(dest)?;
        File::open(&dir)?.sync_all()?;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_secs() as i64;
        for old in archive::safeguards()?
            .into_iter()
            .filter(|v| v.host == h && v.modified > 0 && v.modified < now - 7 * 86400)
        {
            fs::remove_file(dir.join(format!("{h}-{}.tar.gz.age", old.date)))?;
        }
        for old in archive::scan()?
            .iter()
            .filter(|e| e.host == h)
            .skip(archive::nodes::retention(h))
        {
            fs::remove_file(dir.join(format!("{h}-{}.tar.gz.age", old.date)))?
        }
    }
    Ok(())
}
fn pull(scheduled: bool) -> Result<()> {
    ensure!(!HOSTS.is_empty(), "no nodes");
    let _lock = lock()?;
    let k = public(&key())?;
    let mut ok = true;
    let (today, hour) = schedule::local_clock()?;
    let copies = archive::scan()?;
    for &h in HOSTS.iter() {
        if archive::nodes::pending(h).try_exists()? {
            if !scheduled {
                ok = false;
                eprintln!("{h}: run trial before backup");
            }
            continue;
        }
        if scheduled {
            let Ok(schedule) = Schedule::read(h) else {
                ok = false;
                eprintln!("{h}: invalid schedule");
                continue;
            };
            if !schedule.due(
                &today,
                hour,
                copies.iter().find(|c| c.host == h).map(|c| c.date.as_str()),
            ) {
                continue;
            }
        }
        if download(h, &k, Download::Daily).is_err() {
            ok = false;
            eprintln!("{h}: backup failed; run trial for diagnostics")
        }
    }
    let mut map = json!({});
    for e in archive::scan()? {
        if map[&e.host].is_null() {
            map[e.host] = json!(e.modified)
        }
    }
    if home()
        .join(".config/statusnik-backup/report-statusnik")
        .is_file()
    {
        for &h in HOSTS.iter() {
            let path = &archive::nodes::node(h).context("host")?.report;
            if path.is_empty() || ip(h).is_err() {
                continue;
            }
            ensure!(path.split('/').all(|c| {
                !c.is_empty()
                    && c != ".."
                    && c != "."
                    && c.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
            }));
            run(
                &mut ssh(
                    h,
                    &format!(
                        "set -eu; umask 077; t=$(mktemp {path}.XXXXXXXX); cat > $t && mv -f $t {path}"
                    ),
                )?,
                &serde_json::to_vec(&map)?,
            )?;
        }
    }
    ensure!(ok);
    Ok(())
}

// Publish a new root only after every encrypted file has arrived intact.
fn relocate(path: &Path) -> Result<PathBuf> {
    let _guard = lock()?;
    if !archive::root().is_symlink() {
        fs::create_dir_all(archive::root())?;
    }
    let old = archive::root().canonicalize()?;
    let dest = path.canonicalize()?;
    if old == dest {
        return Ok(dest);
    }
    ensure!(
        !dest.starts_with(&old) && !old.starts_with(&dest),
        "Choose a separate folder"
    );
    let meta = dest.metadata()?;
    ensure!(
        meta.uid() == unsafe { libc::getuid() }
            && meta.mode() & 0o022 == 0
            && dest.read_dir()?.next().is_none(),
        "Choose an empty directory owned by you"
    );
    let stage = tempfile::Builder::new()
        .prefix(".vault-")
        .tempdir_in(&dest)?;
    let mut originals = Vec::new();
    for item in archive::scan()?.into_iter().chain(archive::safeguards()?) {
        let rel = Path::new(&item.host).join(format!("{}-{}.tar.gz.age", item.host, item.date));
        let src = old.join(&rel);
        let target = stage.path().join(&rel);
        ensure!(src.symlink_metadata()?.is_file());
        fs::create_dir_all(target.parent().unwrap())?;
        if let Err(e) = fs::hard_link(&src, &target) {
            if e.kind() != io::ErrorKind::CrossesDevices {
                return Err(e.into());
            }
            let mut out = File::create_new(&target)?;
            io::copy(&mut File::open(&src)?, &mut out)?;
            out.set_times(fs::FileTimes::new().set_modified(src.metadata()?.modified()?))?;
            out.sync_all()?;
            ensure!(digest(&src)? == digest(&target)?);
        }
        originals.push(src);
    }
    let link = archive::storage_link();
    let config = link.parent().unwrap();
    let tmp = tempfile::tempdir_in(config)?;
    let next = tmp.path().join("storage");
    std::os::unix::fs::symlink(&dest, &next)?;
    for &h in HOSTS.iter() {
        let dir = stage.path().join(h);
        if dir.exists() {
            File::open(&dir)?.sync_all()?;
            fs::rename(dir, dest.join(h))?;
        }
    }
    File::open(&dest)?.sync_all()?;
    fs::rename(next, link.clone())?;
    File::open(config)?.sync_all()?;
    for src in originals {
        fs::remove_file(src)?;
    }
    Ok(dest)
}
fn digest(p: &Path) -> Result<Vec<u8>> {
    let mut hash = Sha256::new();
    io::copy(&mut File::open(p)?, &mut hash)?;
    Ok(hash.finalize().to_vec())
}

fn publish_safeguard(part: NamedTempFile, dir: &Path, h: &str) -> Result<()> {
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_nanos();
    part.persist_noclobber(dir.join(format!("{h}-before-{ts}.tar.gz.age")))?;
    File::open(dir)?.sync_all()?;
    Ok(())
}
