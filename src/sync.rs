use serde_json::{Value, json};
use std::process::Command;
pub const UNIT: &str = "statusnik-vault.service";
pub const JOB: &str = "statusnik-backup.service";
fn probe(name: &str) -> Option<Value> {
    if !std::path::Path::new("/sys/class/net").join(name).exists() {
        return None;
    }
    let result = if name == "wt0" {
        Command::new("/usr/bin/timeout")
            .args(["5", "/usr/bin/netbird", "status", "--json"])
            .output()
    } else {
        Command::new(super::archive::nodes::ip_command())
            .args(["-j", "-d", "-4", "addr", "show", "dev", name, "up"])
            .output()
    }
    .ok()?;
    if !result.status.success() {
        return None;
    }
    serde_json::from_slice(&result.stdout).ok()
}
fn connected(name: &str, v: &Value) -> bool {
    if name != "wt0" {
        return v[0]["addr_info"][0]["local"].is_string();
    }
    v["daemonStatus"] == "Connected"
        && v["netbirdIp"].as_str().is_some_and(|s| {
            s.split('/')
                .next()
                .is_some_and(|ip| ip.parse::<std::net::Ipv4Addr>().is_ok())
        })
}
pub fn online() -> bool {
    super::archive::nodes::interface()
        .is_ok_and(|name| probe(&name).is_some_and(|v| connected(&name, &v)))
}
fn peer_online(v: &Value, addr: std::net::Ipv4Addr) -> bool {
    v["peers"]["details"].as_array().is_some_and(|peers| {
        peers.iter().any(|peer| {
            peer["status"] == "Connected"
                && peer["netbirdIp"]
                    .as_str()
                    .and_then(|s| s.split('/').next()?.parse().ok())
                    == Some(addr)
        })
    })
}
// Only local aliases and interface labels may reach desktop state.
fn tunnel(name: &str, v: &Value) -> Value {
    let up = connected(name, v);
    let kind = if name == "wt0" {
        "NetBird"
    } else {
        match v[0]["linkinfo"]["info_kind"].as_str() {
            Some("wireguard") => "WireGuard",
            Some("tun") => "TUN",
            _ => "VPN",
        }
    };
    let peers = if name == "wt0" && up && v["peers"]["details"].is_array() {
        Some(
            super::archive::HOSTS
                .iter()
                .copied()
                .filter(|h| {
                    !independent(h)
                        && super::archive::nodes::node(h)
                            .and_then(|n| n.address)
                            .is_some_and(|ip| peer_online(v, ip))
                })
                .collect::<Vec<_>>(),
        )
    } else {
        None
    };
    json!({"up":up,"kind":kind,"interface":name,"peers":peers})
}
pub fn domain(h: &str) -> bool {
    super::archive::home()
        .join(".config/statusnik-backup/tls")
        .join(h)
        .join("endpoint")
        .is_file()
}
pub fn independent(h: &str) -> bool {
    domain(h) || super::archive::nodes::node(h).is_some_and(|n| n.direct_ssh)
}
pub fn system(args: &[&str]) -> bool {
    Command::new("/usr/bin/systemctl")
        .arg("--user")
        .args(args)
        .output()
        .is_ok_and(|r| r.status.success())
}
pub fn state() -> Value {
    let job = Command::new("/usr/bin/systemctl")
        .args([
            "--user",
            "show",
            JOB,
            "veyra-scheduled.service",
            "-p",
            "ActiveState",
            "-p",
            "Result",
        ])
        .output()
        .ok()
        .map(|r| String::from_utf8_lossy(&r.stdout).to_string())
        .unwrap_or_default();
    let domains: Vec<_> = super::archive::HOSTS
        .iter()
        .copied()
        .filter(|h| domain(h))
        .collect();
    let vpn = super::archive::nodes::interface()
        .map(|name| tunnel(&name, &probe(&name).unwrap_or_default()))
        .unwrap_or_default();
    json!({"tunnel":vpn,"domains":domains,"enabled":system(&["is-enabled","--quiet",UNIT]),"running":system(&["is-active","--quiet",UNIT]),"vpn":vpn["up"]==true,"syncing":job.contains("ActiveState=activating"),"failed":job.contains("ActiveState=failed")})
}
pub fn request(mode: &str) -> Result<Value, String> {
    if matches!(mode, "on" | "now") && super::archive::system_package() {
        system(&["daemon-reload"]);
    }
    match mode {
        "on" | "off" => {
            if !system(&[
                if mode == "on" { "enable" } else { "disable" },
                "--now",
                UNIT,
            ]) {
                return Err("systemd не смог переключить фоновую службу".into());
            }
        }
        "now" => {
            if !online() && !super::archive::HOSTS.iter().any(|h| independent(h)) {
                return Err("Нет подключения VPN. Передача остановлена.".into());
            }
            if !system(&["start", "--no-block", JOB]) {
                return Err("Не удалось запустить синхронизацию".into());
            }
        }
        "status" => {}
        _ => return Err("Неизвестная операция".into()),
    }
    Ok(state())
}
