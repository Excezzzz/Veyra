use anyhow::{Result, ensure};
use sha2::{Digest, Sha256};
use std::net::{Ipv4Addr, SocketAddrV4};
pub const HASH: &str = include_str!("../worker.sha256").trim_ascii();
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
                "Select the Linux worker from Veyra 1.5.7",
                "Выберите серверный модуль Linux из Veyra 1.5.7"
            )
        );
        Ok(format!(
            r#"set -eu
umask 077
d=$(mktemp -d "$HOME/.vault.XXXXXXXX")
trap 'rm -f "$d/worker"; rmdir "$d"' EXIT
head -c {} >"$d/worker"
echo '{HASH}  '"$d/worker" | sha256sum -c - >/dev/null
chmod 700 "$d/worker"
"$d/worker" node receive-install {}"#,
            worker.len(),
            self.alias
        ))
    }
}
