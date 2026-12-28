// Optional, read-only snapshot stream. No remote path selection, shell or restore.
use super::*;
use rustls::{
    ClientConfig, RootCertStore, ServerConfig, StreamOwned, server::WebPkiClientVerifier,
};
use std::io::BufReader;
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;

fn dir(h: &str) -> Result<PathBuf> {
    ensure!(HOSTS.contains(&h), "unknown host");
    Ok(home().join(".config/statusnik-backup/tls").join(h))
}
pub fn configured(h: &str) -> Result<bool> {
    Ok(dir(h)?.join("endpoint").try_exists()?)
}
fn certs(p: PathBuf) -> Result<Vec<rustls::pki_types::CertificateDer<'static>>> {
    Ok(rustls_pemfile::certs(&mut BufReader::new(File::open(p)?)).collect::<io::Result<_>>()?)
}
fn identity(p: &Path) -> Result<rustls::pki_types::PrivateKeyDer<'static>> {
    let key = p.join("key.pem");
    let m = key.symlink_metadata()?;
    ensure!(
        m.is_file() && m.uid() == unsafe { libc::getuid() } && m.mode() & 0o077 == 0,
        "key.pem must be private"
    );
    rustls_pemfile::private_key(&mut BufReader::new(File::open(key)?))?
        .context("missing private key")
}
fn roots(p: &Path) -> Result<RootCertStore> {
    let mut roots = RootCertStore::empty();
    for cert in certs(p.join("ca.pem"))? {
        roots.add(cert)?;
    }
    ensure!(!roots.is_empty());
    Ok(roots)
}
fn client(p: &Path) -> Result<ClientConfig> {
    Ok(
        ClientConfig::builder_with_provider(
            Arc::new(rustls::crypto::aws_lc_rs::default_provider()),
        )
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_root_certificates(roots(p)?)
        .with_client_auth_cert(certs(p.join("cert.pem"))?, identity(p)?)?,
    )
}
fn request(h: &str) -> String {
    format!("vault/1 snapshot {h}\n")
}
fn send(mut stream: impl Read + Write, h: &str) -> Result<()> {
    let expected = request(h);
    let mut b = vec![0; expected.len()];
    stream.read_exact(&mut b)?;
    ensure!(b == expected.as_bytes());
    let mut proc = Command::new(std::env::current_exe()?)
        .args(["collect", h])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut src = proc.stdout.take().unwrap();
    let sent = (|| -> Result<()> {
        let mut buf = [0; 65536];
        loop {
            let n = src.read(&mut buf)?;
            if n == 0 {
                break;
            }
            stream.write_all(&(n as u32).to_be_bytes())?;
            stream.write_all(&buf[..n])?;
        }
        Ok(())
    })();
    drop(src);
    let status = proc.wait()?;
    sent?;
    ensure!(status.success());
    stream.write_all(&0u32.to_be_bytes())?;
    stream.flush()?;
    Ok(())
}
fn receive(mut stream: impl Read + Write, h: &str, mut out: impl Write) -> Result<()> {
    stream.write_all(request(h).as_bytes())?;
    stream.flush()?;
    let mut buf = [0; 65536];
    let mut bytes = 0u64;
    loop {
        let mut header = [0; 4];
        stream.read_exact(&mut header)?;
        let n = u32::from_be_bytes(header) as usize;
        if n == 0 {
            ensure!(bytes > 0);
            return Ok(());
        }
        bytes = bytes
            .checked_add(n as u64)
            .context("transfer size overflow")?;
        ensure!(n <= buf.len());
        stream.read_exact(&mut buf[..n])?;
        out.write_all(&buf[..n])?;
    }
}
fn serve(h: &str, addr: &str) -> Result<()> {
    let p = dir(h)?;
    let auth = WebPkiClientVerifier::builder_with_provider(
        Arc::new(roots(&p)?),
        Arc::new(rustls::crypto::aws_lc_rs::default_provider()),
    )
    .build()?;
    let config = Arc::new(
        ServerConfig::builder_with_provider(
            Arc::new(rustls::crypto::aws_lc_rs::default_provider()),
        )
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_client_cert_verifier(auth)
        .with_single_cert(certs(p.join("cert.pem"))?, identity(&p)?)?,
    );
    let listener = TcpListener::bind(addr.parse::<std::net::SocketAddr>()?)?;
    for socket in listener.incoming() {
        let socket = socket?;
        socket.set_read_timeout(Some(Duration::from_secs(8)))?;
        socket.set_write_timeout(Some(Duration::from_secs(60)))?;
        let conn = rustls::ServerConnection::new(config.clone())?;
        if send(StreamOwned::new(conn, socket), h).is_err() {
            eprintln!("Vault: TLS session incomplete");
        }
    }
    Ok(())
}
fn endpoint(domain: &str, port: &str) -> Result<u16> {
    ensure!(domain.contains('.') && domain.parse::<std::net::IpAddr>().is_err());
    rustls::pki_types::DnsName::try_from(domain)?;
    let port = port.parse()?;
    ensure!(port > 0);
    Ok(port)
}
fn fetch(h: &str) -> Result<()> {
    let path = dir(h)?;
    let text = fs::read_to_string(path.join("endpoint"))?;
    let (domain, port) = text.split_once(':').context("endpoint")?;
    let port = endpoint(domain, port)?;
    let session =
        rustls::ClientConnection::new(Arc::new(client(&path)?), domain.to_owned().try_into()?)?;
    // Keep dynamically loaded NSS modules outside the static worker.
    let resolved = run(
        Command::new("/usr/bin/timeout").args(["15", "/usr/bin/getent", "--", "ahosts", domain]),
        &[],
    )?;
    let socket = std::str::from_utf8(&resolved)?
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let ip = fields.next()?.parse().ok()?;
            (fields.next()? == "STREAM").then_some(SocketAddr::new(ip, port))
        })
        .take(8)
        .find_map(|addr| TcpStream::connect_timeout(&addr, Duration::from_secs(10)).ok())
        .context("server unreachable")?;
    socket.set_read_timeout(Some(Duration::from_secs(180)))?;
    socket.set_write_timeout(Some(Duration::from_secs(15)))?;
    receive(StreamOwned::new(session, socket), h, io::stdout().lock())
}
pub fn cli(args: &[&str]) -> Result<()> {
    match args {
        ["serve", h, addr] => serve(h, addr),
        ["fetch", h] => {
            use std::io::IsTerminal;
            ensure!(!io::stdout().is_terminal());
            fetch(h)
        }
        ["domain", h, name, port] => {
            ensure!(
                !archive::nodes::node(h).is_some_and(|n| n.direct_ssh),
                "direct SSH profile requires reconfiguration first"
            );
            let path = dir(h)?;
            let port = endpoint(name, port)?;
            client(&path)?;
            let mut tmp = NamedTempFile::new_in(&path)?;
            write!(tmp, "{name}:{port}")?;
            tmp.as_file().sync_all()?;
            tmp.persist(path.join("endpoint"))?;
            Ok(())
        }
        ["vpn", h] => {
            ensure!(
                !archive::nodes::node(h).is_some_and(|n| n.direct_ssh),
                "direct SSH profile requires a verified VPN address and reconfiguration"
            );
            if configured(h)? {
                fs::remove_file(dir(h)?.join("endpoint"))?;
            }
            Ok(())
        }
        ["list"] => {
            for &h in HOSTS.iter() {
                println!(
                    "{h} {}",
                    if configured(h)? {
                        "domain"
                    } else if archive::nodes::node(h).is_some_and(|n| n.direct_ssh) {
                        "direct-ssh"
                    } else {
                        "vpn"
                    }
                );
            }
            Ok(())
        }
        _ => bail!("transport list | vpn HOST | domain HOST NAME PORT | serve HOST IP:PORT"),
    }
}
