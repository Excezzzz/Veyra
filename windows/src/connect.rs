use anyhow::{Result, ensure};
use sha2::{Digest, Sha256};
use std::net::{Ipv4Addr, SocketAddrV4};
pub const HASH: &str = include_str!("../worker.sha256").trim_ascii();
// Older signed releases installed the same SSH protocol on existing nodes.
const PREVIOUS: &str = "32a125ab4fd6804376f0bbd90d9b385cd973ab335c93a5d2dbea1b90ac536322|c07c02cf66dde310e1ba1390f2569d4a58c67bbe58814c2c4ff3ec1dc8a22815|bbca961c635c1f78eb2b5fa662615e1ed90a48a4b6678ea10bbf9b4f020b2577|abefb9aef65ba9491c44faa34e218b0fee03c33965ea02a1563dc63b6c0faf2f";
pub fn check_worker() -> String {
    format!(
        r#"set -eu; f="$HOME/.local/bin/statusnik-backup"; test -f "$f"; test ! -L "$f"; case "$(sha256sum < "$f" | cut -d " " -f1)" in {HASH}|{PREVIOUS}) ;; *) exit 1 ;; esac"#
    )
}
pub const WORKER: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/worker"));
#[derive(Default, Clone, PartialEq)]
pub struct Setup {
    pub alias: String,
    pub address: String,
    pub native: bool,
    pub paths: Vec<String>,
}
pub fn name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 63
        && s.as_bytes()[0].is_ascii_alphanumeric()
        && !s.contains("..")
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}
impl Setup {
    pub fn endpoint(&self) -> Result<(Ipv4Addr, u16)> {
        let addr = self
            .address
            .parse::<SocketAddrV4>()
            .or_else(|_| self.address.parse().map(|ip| SocketAddrV4::new(ip, 22)))
            .map_err(|_| {
                anyhow::anyhow!(crate::locale::tr(
                    "Enter IPv4 or IPv4:port",
                    "Введите IPv4 или IPv4:порт"
                ))
            })?;
        let ip = *addr.ip();
        ensure!(
            !ip.is_loopback()
                && !ip.is_unspecified()
                && !ip.is_multicast()
                && !ip.is_broadcast()
                && addr.port() > 0,
            crate::locale::tr("Invalid address", "Некорректный адрес")
        );
        Ok((ip, addr.port()))
    }
    pub fn profile(&self) -> Result<Vec<u8>> {
        self.profile_for(false)
    }
    pub fn profile_for(&self, direct: bool) -> Result<Vec<u8>> {
        let (ip, port) = self.endpoint()?;
        ensure!(
            name(&self.alias) && !self.alias.ends_with('.'),
            crate::locale::tr("Enter a valid node name", "Введите допустимое имя узла")
        );
        ensure!(
            !self.paths.is_empty() && self.paths.len() <= 128,
            crate::locale::tr("Choose 1 to 128 sources", "Выберите от 1 до 128 источников")
        );
        for (i, p) in self.paths.iter().enumerate() {
            crate::browse::validate(p)?;
            ensure!(
                p != "/"
                    && !self.paths[..i].iter().any(|q| q == p
                        || p.starts_with(&format!("{q}/"))
                        || q.starts_with(&format!("{p}/"))),
                crate::locale::tr(
                    "Choose separate paths without nested selections",
                    "Уберите вложенные и повторяющиеся пути"
                )
            );
        }
        Ok(serde_json::to_vec_pretty(
            &serde_json::json!({"direct_ssh":direct,"address":ip,"port":port,"sources":self.paths,"onboarded":true,"native":self.native}),
        )?)
    }
    pub fn command(&self, worker: &[u8]) -> Result<String> {
        self.profile()?;
        ensure!(
            format!("{:x}", Sha256::digest(worker)) == HASH,
            crate::locale::tr(
                "Select the Linux worker from Veyra 1.5.9",
                "Выберите серверный модуль Linux из Veyra 1.5.9"
            )
        );
        Ok(format!(
            r#"set -eu
umask 077
d=$(mktemp -d "$HOME/.vault.XXXXXXXX")
trap 'rm -f "$d/worker"; rmdir "$d"' EXIT
dd bs={} count=1 iflag=fullblock status=none >"$d/worker"
echo '{HASH}  '"$d/worker" | sha256sum -c - >/dev/null
chmod 700 "$d/worker"
"$d/worker" node receive-install {}"#,
            worker.len(),
            self.alias
        ))
    }
}


// Read only literal addressing fields. Never evaluate Include, Match exec,
// ProxyCommand or any of the user's shell directives.
#[cfg(windows)]
fn alias_fields(text: &str, alias: &str) -> Option<(String, Option<String>)> {
    if !name(alias) {
        return None;
    }
    let mut matched = false;
    let (mut addr, mut user, mut port) = (None, None, None);
    for line in text.lines() {
        let line = line.split('#').next()?.trim();
        let Some((field, value)) = line.split_once([' ', '\t', '=']) else {
            continue;
        };
        let value = value.trim_start().strip_prefix('=').unwrap_or(value).trim();
        match field.to_ascii_lowercase().as_str() {
            "host" => {
                matched = value
                    .split_whitespace()
                    .any(|a| a.eq_ignore_ascii_case(alias))
                    && !value.contains('!')
            }
            "match" => matched = false,
            "hostname" if matched && addr.is_none() => addr = Some(value.parse::<Ipv4Addr>().ok()?),
            "user" if matched && user.is_none() && name(value) => user = Some(value.to_string()),
            "port" if matched && port.is_none() => port = Some(value.parse::<u16>().ok()?),
            _ => {}
        }
    }
    let endpoint = SocketAddrV4::new(addr?, port.unwrap_or(22)).to_string();
    Setup {
        address: endpoint.clone(),
        ..Default::default()
    }
    .endpoint()
    .ok()?;
    Some((endpoint, user))
}
#[cfg(windows)]
pub fn import_alias(alias: &str) -> Option<(String, Option<String>)> {
    use std::io::Read;
    let path = std::env::home_dir()?.join(".ssh/config");
    let file = std::fs::File::open(path).ok()?;
    let mut config = String::new();
    file.take(1024 * 1024 + 1)
        .read_to_string(&mut config)
        .ok()?;
    if config.len() > 1024 * 1024 {
        return None;
    }
    alias_fields(&config, alias)
}
