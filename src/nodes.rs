use super::home;
use serde::{Deserialize, Serialize};
#[cfg(unix)]
use std::fs;
use std::{collections::BTreeMap, io, sync::LazyLock};
#[derive(Deserialize, Serialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Node {
    pub onboarded: bool,
    pub native: bool,
    pub direct_ssh: bool,
    pub order: u32,
    pub role: String,
    pub address: Option<std::net::Ipv4Addr>,
    pub port: Option<u16>,
    pub retention: Option<std::num::NonZeroUsize>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub extra_sources: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub excludes: Vec<String>,
    pub sources: Vec<String>,
    pub required: Vec<String>,
    pub json_file: String,
    pub conditional: BTreeMap<String, Vec<String>>,
    pub current: Vec<String>,
    pub legacy: Option<[String; 2]>,
    pub postgres: Option<[String; 4]>,
    pub latest: Option<[String; 3]>,
    pub report: String,
    pub restore: Vec<Plan>,
}
impl Node {
    pub fn selection(&self) -> &[String] {
        if self.onboarded {
            &self.sources
        } else {
            &self.extra_sources
        }
    }
}
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    pub title: String,
    pub containers: Vec<String>,
    pub base: String,
    pub mount: String,
    pub file: String,
    #[serde(default)]
    pub volume: String,
    #[serde(default)]
    pub single: bool,
    #[serde(default)]
    pub tree: bool,
    #[serde(default)]
    pub check_proxy: bool,
}
pub const DEFAULT_RETENTION: usize = 5;
pub fn retention(h: &str) -> usize {
    node(h)
        .and_then(|n| n.retention)
        .map_or(DEFAULT_RETENTION, |n| n.get())
}
pub fn valid_name(n: &str) -> bool {
    !n.is_empty()
        && n.len() <= 63
        && n.as_bytes()[0].is_ascii_alphanumeric()
        && n.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b))
        && !n.contains("..")
}
pub fn endpoint(value: &str) -> io::Result<std::net::SocketAddrV4> {
    let addr = value
        .parse::<std::net::SocketAddrV4>()
        .or_else(|_| value.parse().map(|ip| std::net::SocketAddrV4::new(ip, 22)))
        .map_err(|_| io::Error::other("expected IPv4[:port]"))?;
    if addr.port() == 0 {
        return Err(io::Error::other("invalid port"));
    }
    Ok(addr)
}
pub fn pending(host: &str) -> std::path::PathBuf {
    home()
        .join(".config/statusnik-backup/nodes")
        .join(format!("{host}.pending"))
}
#[cfg(unix)]
pub fn ip_command() -> &'static str {
    if std::path::Path::new("/usr/bin/ip").exists() {
        "/usr/bin/ip"
    } else {
        "/usr/sbin/ip"
    }
}
#[cfg(unix)]
pub fn interface() -> io::Result<String> {
    let path = home().join(".config/statusnik-backup/vpn-interface");
    if !path.try_exists()? {
        return Ok("wt0".into());
    }
    let name = fs::read_to_string(path)?.trim().to_owned();
    if !valid_name(&name) || name == "lo" || name.len() > 15 {
        return Err(io::Error::other("invalid VPN interface"));
    }
    Ok(name)
}
#[cfg(windows)]
fn load() -> io::Result<Vec<(String, Node)>> {
    crate::native::nodes()
}
#[cfg(unix)]
fn load() -> io::Result<Vec<(String, Node)>> {
    use std::os::unix::fs::MetadataExt;
    let dir = home().join(".config/statusnik-backup/nodes");
    if !dir.try_exists()? {
        return Ok(vec![]);
    }
    let mut nodes = vec![];
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if path.extension().and_then(|s| s.to_str()) != Some("json") {
            continue;
        }
        let id = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_default();
        let meta = path.symlink_metadata()?;
        if !valid_name(id)
            || !meta.is_file()
            || meta.mode() & 0o077 != 0
            || meta.uid() != unsafe { libc::getuid() }
        {
            return Err(io::Error::other("unsafe node profile"));
        }
        let node: Node = serde_json::from_slice(&fs::read(path.as_path())?)?;
        if (node.direct_ssh && !node.onboarded)
            || node.port == Some(0)
            || node.sources.iter().any(|s| {
                s.is_empty()
                    || s.contains([',', '\n', '\r', '\0'])
                    || s.split('/').any(|p| p == "..")
            })
        {
            return Err(io::Error::other("invalid node source or port"));
        }
        nodes.push((id.to_owned(), node));
    }
    nodes.sort_by_key(|(id, n)| (n.order, id.clone()));
    Ok(nodes)
}
static NODES: LazyLock<io::Result<Vec<(String, Node)>>> = LazyLock::new(load);
#[cfg(unix)]
pub fn check() -> io::Result<()> {
    NODES
        .as_ref()
        .map(|_| ())
        .map_err(|e| io::Error::other(format!("Node configuration: {e}")))
}
pub fn node(h: &str) -> Option<&'static Node> {
    NODES
        .as_ref()
        .ok()?
        .iter()
        .find(|(id, _)| id == h)
        .map(|p| &p.1)
}
pub static HOSTS: LazyLock<Vec<&'static str>> = LazyLock::new(|| {
    NODES
        .as_ref()
        .map(|v| v.iter().map(|p| p.0.as_str()).collect())
        .unwrap_or_default()
});

impl Plan {
    /// Narrow a configured restore scope. Never derive the mount from archive data.
    pub fn only(&self, path: &str) -> Option<Self> {
        let file = path.strip_prefix(&self.base)?.strip_prefix('/')?;
        if file.len() > 4096
            || file.chars().any(char::is_control)
            || file
                .split('/')
                .any(|p| matches!(p, "" | "." | ".." | ".statusnik-complete"))
            || (file != self.file && (!self.tree || self.single || self.check_proxy))
            || ["-wal", "-shm", "-journal"]
                .iter()
                .any(|suffix| file.ends_with(suffix))
        {
            return None;
        }
        let mut p = self.clone();
        p.file = file.into();
        p.tree = false;
        Some(p)
    }
}
pub fn restore_plan(node: &Node, files: &[super::Entry], label: &str) -> Option<(usize, Plan)> {
    let plans = &node.restore;
    if let Some(pair) = label.strip_prefix("@file:") {
        let (id, index) = pair.split_once(':')?;
        let id: usize = id.parse().ok()?;
        let f = files.get(index.parse::<usize>().ok()?)?;
        if f.bytes == 0 {
            return None;
        }
        return Some((
            id,
            if id == DATA_FILE {
                node.data_plan(&f.name)?
            } else {
                plans.get(id)?.only(&f.name)?
            },
        ));
    }
    let id = plans.iter().position(|p| p.title == label)?;
    Some((id, plans[id].clone()))
}

pub const DATA_FILE: usize = usize::MAX;
impl Node {
    pub fn data_plan(&self, name: &str) -> Option<Plan> {
        let (base, file) = name.split_once('/')?;
        let root = match base {
            "custom" => "~",
            "server-root" => "",
            _ => return None,
        };
        if name.len() > 4096
            || file.chars().any(char::is_control)
            || file.split('/').any(|p| {
                p.is_empty()
                    || p.starts_with('.')
                    || matches!(p, "backups" | "statusnik-vault" | "statusnik-backup")
            })
            || [".db", ".sqlite", ".sqlite3", "-wal", "-shm", "-journal"]
                .iter()
                .any(|x| file.to_ascii_lowercase().ends_with(x))
            || self
                .restore
                .iter()
                .any(|p| name.starts_with(&format!("{}/", p.base)))
            || !self.selection().iter().any(|s| {
                let path = if let Some(abs) = s.strip_prefix('/') {
                    format!("server-root/{abs}")
                } else {
                    format!("custom/{s}")
                };
                name == path || name.strip_prefix(&path).is_some_and(|p| p.starts_with('/'))
            })
        {
            return None;
        }
        Some(Plan {
            base: base.into(),
            file: file.into(),
            title: String::new(),
            mount: format!("{root}/{file}"),
            containers: vec![],
            single: true,
            volume: String::new(),
            tree: false,
            check_proxy: false,
        })
    }
}
