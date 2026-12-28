// The path is sent only on stdin. Walk from a held directory descriptor so a
// rename or a substituted symlink cannot redirect a read into another tree.
#[cfg(unix)]
use super::*;
#[cfg(unix)]
use std::io::{Read, Write};
#[cfg(unix)]
use std::process::Stdio;

#[cfg(unix)]
const MAX: u64 = 32 << 20;
#[cfg(unix)]
const READ: &str = r#"exec /usr/bin/python3 -IS -c '
import os,stat,sys
path=sys.stdin.buffer.readline(4098).rstrip(b"\n")
if not 0<len(path)<=4096: sys.exit(1)
root=b"/" if path.startswith(b"/") else os.fsencode(os.environ["HOME"])
parts=path.lstrip(b"/").split(b"/")
flags=os.O_RDONLY|os.O_NOFOLLOW|os.O_NONBLOCK
fd=os.open(root,flags|os.O_DIRECTORY)
for name in parts[:-1]:
    if name in (b"",b".",b".."): sys.exit(1)
    child=os.open(name,flags|os.O_DIRECTORY,dir_fd=fd)
    os.close(fd)
    fd=child
f=os.open(parts[-1],flags,dir_fd=fd)
s=os.fstat(f)
if not stat.S_ISREG(s.st_mode) or s.st_nlink!=1: sys.exit(1)
if s.st_size>33554432: sys.exit(42)
data=os.read(f,s.st_size+1)
if len(data)!=s.st_size or os.fstat(f).st_ctime_ns!=s.st_ctime_ns: sys.exit(1)
sys.stdout.buffer.write(b"VYR1"+len(data).to_bytes(4,"big")+data)
'"#;

#[cfg(unix)]
fn receive(mut cmd: Command, path: &str) -> Result<Arc<Session>> {
    if path.len() > 4096
        || path.chars().any(char::is_control)
        || path
            .strip_prefix('/')
            .unwrap_or(path)
            .split('/')
            .any(|p| matches!(p, "" | "." | ".." | ".ssh" | ".gnupg" | "statusnik-backup"))
    {
        return Err("Invalid remote path".into());
    }
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "SSH unavailable")?;
    let sent = writeln!(child.stdin.take().unwrap(), "{path}");
    let mut bytes = Vec::new();
    let read = child
        .stdout
        .take()
        .unwrap()
        .take(MAX + 9)
        .read_to_end(&mut bytes);
    if read.is_err() || bytes.len() as u64 > MAX + 8 {
        let _ = child.kill();
    }
    let status = child.wait().map_err(|_| "SSH failed")?;
    if status.code() == Some(42) || bytes.len() as u64 > MAX + 8 {
        return Err("Preview limit · 32 MiB / Лимит просмотра 32 МиБ".into());
    }
    if sent.is_err() || read.is_err() || !status.success() {
        return Err("Cannot read regular file. Check permissions and Python 3 on the server. Проверьте права, тип файла и Python 3 на сервере.".into());
    }
    if bytes.len() < 8
        || !bytes.starts_with(b"VYR1")
        || u32::from_be_bytes(bytes[4..8].try_into().unwrap()) as usize != bytes.len() - 8
    {
        return Err("Incomplete SSH response".into());
    }
    Session::live(path, &bytes[8..])
        .map(Arc::new)
        .map_err(|_| "Insufficient shared memory".into())
}
#[cfg(windows)]
pub(super) use crate::native::fetch;
#[cfg(unix)]
pub(super) fn fetch(alias: &str, endpoint: &str, direct: bool, path: &str) -> Result<Arc<Session>> {
    use archive::nodes;
    let addr = nodes::endpoint(endpoint).map_err(|_| "Invalid address")?;
    if !nodes::valid_name(alias)
        || nodes::node(alias).is_some_and(|n| {
            n.address != Some(*addr.ip())
                || n.port.unwrap_or(22) != addr.port()
                || n.direct_ssh != direct
        })
    {
        return Err("Server settings changed".into());
    }
    let mut cmd = Command::new("/usr/bin/timeout");
    cmd.env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", archive::home())
        .env("SSH_ASKPASS_REQUIRE", "never");
    if let Some(sock) = std::env::var_os("SSH_AUTH_SOCK") {
        cmd.env("SSH_AUTH_SOCK", sock);
    }
    cmd.args([
        "-k",
        "2",
        "40",
        "/usr/bin/ssh",
        "-T",
        "-oBatchMode=yes",
        "-oStrictHostKeyChecking=yes",
        "-oControlPath=none",
        "-oClearAllForwardings=yes",
        "-oForwardAgent=no",
        "-oForwardX11=no",
        "-oPermitLocalCommand=no",
        "-oConnectTimeout=12",
    ])
    .arg(format!("-oPort={}", addr.port()))
    .arg(format!("-oHostName={}", addr.ip()));
    if direct {
        cmd.arg("-oProxyCommand=none");
    } else {
        let worker = archive::home().join(".local/bin/statusnik-backup");
        let p = worker
            .to_str()
            .filter(|s| !s.contains(['\'', '%', '\n', '\r']))
            .ok_or("Invalid worker path")?;
        cmd.arg("-oProxyUseFdpass=yes").arg(format!(
            "-oProxyCommand='{p}' socket-at {} {}",
            addr.ip(),
            addr.port()
        ));
    }
    cmd.args([alias, READ]);
    receive(cmd, path)
}
