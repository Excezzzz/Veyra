use super::*;
use archive::nodes::{self, Node};
use std::{net::SocketAddrV4, os::unix::fs::PermissionsExt};

// Only the validated alias appears in remote commands. Paths travel over stdin.
const LIST: &str = r#"set -eu
IFS= read -r rel
case "$rel" in
  /*) dest="$rel";;
  "") dest="$HOME";;
  *) dest="$HOME/$rel";;
esac
cd -P "$dest"
test "$(pwd -P)" = "$dest"
LC_ALL=C find . -mindepth 1 -maxdepth 1 \( -type d -o -type f \) -printf '%y%f\0'"#;

// Apply the same exclusions to direct selection and recursive container walks.
pub(super) fn allowed_root(path: &Path) -> bool {
    ![
        "proc",
        "sys",
        "dev",
        "run",
        "var/run",
        "var/lib/docker",
        "var/lib/containerd",
        "etc/ssh",
        "etc/ssl/private",
        "etc/shadow",
        "etc/shadow-",
        "etc/gshadow",
        "etc/gshadow-",
        "etc/security/opasswd",
        "etc/letsencrypt",
        "etc/wireguard",
        "etc/netbird",
        "var/lib/netbird",
    ]
    .iter()
    .any(|prefix| path.starts_with(prefix))
}
fn browseable(path: &str) -> bool {
    if path.chars().any(char::is_control) {
        return false;
    }
    if path == "/" {
        return true;
    }
    let rel = path.strip_prefix('/').unwrap_or(path);
    (!path.starts_with('/') || allowed_root(Path::new(rel)))
        && (matches!(rel, ".config" | ".local") || presets::validate(&[rel.into()]).is_ok())
}

pub(super) fn archive_path(name: &str) -> PathBuf {
    if let Some(rel) = name.strip_prefix('/') {
        Path::new("server-root").join(rel)
    } else {
        Path::new("custom").join(name)
    }
}

fn listing(rel: &str, data: &[u8]) -> Result<Value> {
    ensure!(
        data.is_empty() || data.last() == Some(&0),
        "invalid listing"
    );
    let mut entries = Vec::new();
    for row in data.split(|b| *b == 0).filter(|r| !r.is_empty()) {
        ensure!(matches!(row[0], b'd' | b'f'), "invalid listing");
        let Ok(name) = std::str::from_utf8(&row[1..]) else {
            continue;
        };
        let path = if rel.is_empty() {
            name.into()
        } else {
            format!("{}/{name}", rel.trim_end_matches('/'))
        };
        if !name.contains('/')
            && browseable(&path)
            && (row[0] == b'd' || !remote::excluded_name(name))
        {
            ensure!(entries.len() < 20000, "directory listing too large");
            entries.push((row[0] != b'd', name));
        }
    }
    entries.sort_unstable();
    Ok(Value::Array(
        entries
            .into_iter()
            .map(|(file, name)| json!({"name":name,"dir":!file}))
            .collect(),
    ))
}

fn validate(paths: &[String]) -> Result<()> {
    ensure!(!paths.is_empty(), "select at least one source");
    for (i, s) in paths.iter().enumerate() {
        ensure!(
            browseable(s)
                && !matches!(
                    s.as_str(),
                    "/" | ".config" | ".local" | "/.config" | "/.local"
                ),
            "invalid or excluded source"
        );
        ensure!(
            !paths[..i]
                .iter()
                .any(|p| Path::new(s).starts_with(p) || Path::new(p).starts_with(s)),
            "overlapping sources"
        );
    }
    Ok(())
}

pub(super) fn resolve(paths: &[String]) -> Result<Vec<PathBuf>> {
    validate(paths)?;
    let base = home().canonicalize()?;
    let mut resolved: Vec<PathBuf> = Vec::new();
    for name in paths {
        let path = base.join(name);
        ensure!(
            path.canonicalize()? == path && (path.is_dir() || path.is_file()),
            "invalid path or symbolic link"
        );
        ensure!(
            !resolved
                .iter()
                .any(|other| path.starts_with(other) || other.starts_with(&path)),
            "overlapping home and absolute paths"
        );
        if name.starts_with('/') {
            ensure!(!base.starts_with(&path), "select a specific directory");
            if path.is_file() {
                File::open(&path)?;
            } else {
                fs::read_dir(&path)?;
            }
        }
        ensure!(
            !path.is_file() || !remote::excluded_name(name.rsplit('/').next().unwrap()),
            "excluded file"
        );
        resolved.push(path);
    }
    Ok(resolved)
}

fn profile(h: &str) -> PathBuf {
    home()
        .join(".config/statusnik-backup/nodes")
        .join(format!("{h}.json"))
}

fn stage(path: &Path, node: &Node) -> Result<NamedTempFile> {
    let dir = path.parent().unwrap();
    fs::create_dir_all(dir)?;
    let mut tmp = NamedTempFile::new_in(dir)?;
    serde_json::to_writer_pretty(&mut tmp, node)?;
    tmp.as_file().sync_all()?;
    Ok(tmp)
}

fn install_remote(h: &str, node: &Node) -> Result<()> {
    ensure!(node.onboarded && HOSTS.is_empty(), "expected a fresh host");
    filter::validate(&node.excludes)?;
    resolve(&node.sources)?;
    let available = if node.native {
        Command::new("/usr/bin/bwrap")
            .args([
                "--unshare-all",
                "--die-with-parent",
                "--ro-bind",
                "/usr",
                "/usr",
                "--ro-bind",
                "/lib",
                "/lib",
                "--ro-bind-try",
                "/lib64",
                "/lib64",
                "/usr/bin/true",
            ])
            .output()?
    } else {
        Command::new("docker")
            .args(["info", "--format", "{{.ServerVersion}}"])
            .output()?
    };
    ensure!(available.status.success(), "collector unavailable");
    let bin = home().join(".local/bin");
    fs::create_dir_all(&bin)?;
    let worker = bin.join("statusnik-backup");
    let path = profile(h);
    let config = stage(&path, node)?;
    let mut exe = NamedTempFile::new_in(&bin)?;
    io::copy(&mut File::open(std::env::current_exe()?)?, &mut exe)?;
    exe.as_file()
        .set_permissions(fs::Permissions::from_mode(0o700))?;
    exe.as_file().sync_all()?;
    exe.persist_noclobber(&worker)?;
    if let Err(e) = config.persist_noclobber(&path) {
        fs::remove_file(worker)?;
        return Err(e.into());
    }
    if let Err(e) = presets::cli(&["init", h]) {
        fs::remove_file(path)?;
        fs::remove_file(worker)?;
        return Err(e);
    }
    Ok(())
}

// Block scheduled and manual publication until a trial verifies this selection.
// Create the marker before sending changes, even if the SSH response is lost.
fn require_trial(h: &str) -> Result<()> {
    let path = nodes::pending(h);
    let marker = NamedTempFile::new_in(path.parent().unwrap())?;
    marker.persist(&path)?;
    File::open(path.parent().unwrap())?.sync_all()?;
    Ok(())
}

fn install(
    h: &str,
    addr: SocketAddrV4,
    direct: bool,
    native: bool,
    sources: Vec<String>,
    excludes: Vec<String>,
) -> Result<()> {
    ensure!(nodes::node(h).is_none(), "profile already exists");
    public(&key()).context("run veyra init first")?;
    let node = Node {
        address: Some(*addr.ip()),
        port: Some(addr.port()),
        onboarded: true,
        native,
        direct_ssh: direct,
        sources,
        excludes,
        ..Node::default()
    };
    let path = profile(h);
    let tmp = stage(&path, &node)?;
    let mut data = fs::read(std::env::current_exe()?)?;
    let cmd = format!(
        r#"set -eu
umask 077
d=$(mktemp -d "$HOME/.vault.XXXXXXXX")
trap 'rm -f "$d/worker"; rmdir "$d"' EXIT
dd bs={} count=1 iflag=fullblock status=none >"$d/worker"
echo '{:x}  '"$d/worker" | sha256sum -c - >/dev/null
chmod 700 "$d/worker"
"$d/worker" node receive-install {h}"#,
        data.len(),
        Sha256::digest(&data)
    );
    serde_json::to_writer(&mut data, &node)?;
    let mut ssh = ssh_at(h, *addr.ip(), addr.port(), &cmd, direct)?;
    require_trial(h)?;
    run(&mut ssh, &data)
        .context("SSH installation failed. Check host key, sources and existing installation")?;
    tmp.persist_noclobber(path)
        .context("installed remotely but local profile could not be saved")?;
    Ok(())
}

fn update(h: &str, paths: Vec<String>, excludes: Option<Vec<String>>, remote: bool) -> Result<()> {
    let path = profile(h);
    ensure!(nodes::node(h).is_some(), "unknown host");
    let original = fs::read(&path)?;
    let mut node: Node = serde_json::from_slice(&original)?;
    if paths.is_empty() {
        ensure!(
            !node.onboarded && !node.sources.is_empty(),
            "cannot clear required sources"
        );
    } else {
        validate(&paths)?;
        if remote {
            let mut combined = paths.clone();
            let base = home().canonicalize()?;
            for item in presets::active(h)? {
                combined.push(
                    item.strip_prefix(&base)?
                        .to_str()
                        .context("preset path")?
                        .to_owned(),
                );
            }
            resolve(&combined)?;
        }
    }
    if paths.is_empty() {
        node.excludes.clear()
    } else if let Some(masks) = excludes {
        filter::validate(&masks)?;
        node.excludes = masks;
    }
    if node.onboarded {
        node.sources = paths;
    } else {
        node.extra_sources = paths;
    }
    let tmp = stage(&path, &node)?;
    if !remote {
        require_trial(h)?;
        let cmd = format!(
            r#"set -eu
f="$HOME/.local/bin/statusnik-backup"
test -f "$f" && test ! -L "$f"
case "$(sha256sum < "$f" | cut -d " " -f1)" in {:x}|{PREVIOUS_WORKER}) ;; *) exit 1 ;; esac
exec "$f" node receive-sources {h}"#,
            Sha256::digest(fs::read(std::env::current_exe()?)?)
        );
        run(
            &mut ssh_at(
                h,
                node.address.context("missing address")?,
                node.port.unwrap_or(22),
                &cmd,
                node.direct_ssh,
            )?,
            &serde_json::to_vec(&(node.selection(), &node.excludes))?,
        )
        .context("SSH source update failed. Check worker version and selected paths")?;
    }
    ensure!(
        !path.is_symlink() && fs::read(&path)? == original,
        "profile changed"
    );
    tmp.persist(path)?;
    Ok(())
}

pub fn dispatch(args: &[&str]) -> Result<()> {
    let mut masks = args.starts_with(&["--clear-excludes"]).then(Vec::new);
    let mut args = &args[usize::from(masks.is_some())..];
    while let ["--exclude", mask, tail @ ..] = args {
        masks.get_or_insert_with(Vec::new).push(mask.to_string());
        args = tail;
    }
    if let Some(m) = &masks {
        filter::validate(m)?;
    }
    let direct = args.first() == Some(&"--direct");
    let [verb, h, rest @ ..] = &args[usize::from(direct)..] else {
        bail!("expected node operation and alias")
    };
    ensure!(nodes::valid_name(h), "invalid SSH alias");
    if *verb == "receive-estimate" {
        let (paths, masks): (Vec<String>, Vec<String>) =
            serde_json::from_reader(io::stdin().take(1024 * 1024))?;
        println!("{}", filter::estimate(&paths, &masks)?);
        return Ok(());
    }
    if matches!(*verb, "list" | "estimate")
        && let [addr, paths @ ..] = rest
    {
        let rel = paths.first().copied().unwrap_or("");
        ensure!(rel.is_empty() || browseable(rel), "invalid directory");
        let endpoint = nodes::endpoint(addr)?;
        if let Some(n) = nodes::node(h) {
            ensure!(
                n.address == Some(*endpoint.ip())
                    && n.port.unwrap_or(22) == endpoint.port()
                    && n.direct_ssh == direct,
                "connection differs from saved profile"
            );
        }
        if *verb == "estimate" {
            let paths = paths.iter().map(|p| p.to_string()).collect::<Vec<_>>();
            validate(&paths)?;
            let mut data = fs::read(std::env::current_exe()?)?;
            let cmd = format!(
                r#"set -eu
umask 077
d=$(mktemp -d "$HOME/.vault.XXXXXXXX")
trap 'rm -f "$d/worker"; rmdir "$d"' EXIT
dd bs={} count=1 iflag=fullblock status=none >"$d/worker"
echo '{:x}  '"$d/worker" | sha256sum -c - >/dev/null
chmod 700 "$d/worker"
timeout 120 "$d/worker" node receive-estimate {h}"#,
                data.len(),
                Sha256::digest(&data)
            );
            serde_json::to_writer(&mut data, &(paths, masks.unwrap_or_default()))?;
            let out = run(
                &mut ssh_at(h, *endpoint.ip(), endpoint.port(), &cmd, direct)?,
                &data,
            )?;
            let v: Value = serde_json::from_slice(&out)?;
            println!(
                "{}",
                json!({"bytes":v["bytes"].as_u64().context("size")?,"files":v["files"].as_u64().context("files")?})
            );
            return Ok(());
        }
        ensure!(paths.len() == 1);
        let mut ssh = ssh_at(h, *endpoint.ip(), endpoint.port(), LIST, direct)?;
        let data = run(&mut ssh, format!("{rel}\n").as_bytes())
            .context("cannot list directory over SSH")?;
        println!("{}", listing(rel, &data)?);
        return Ok(());
    }
    fs::create_dir_all(home().join(".config/statusnik-backup"))?;
    let _guard = lock()?;
    match (*verb, rest) {
        ("receive-install", []) if !direct => {
            return install_remote(h, &serde_json::from_reader(io::stdin())?);
        }
        ("receive-sources", []) if !direct => {
            #[derive(serde::Deserialize)]
            #[serde(untagged)]
            enum Selection {
                Legacy(Vec<String>),
                Rules((Vec<String>, Vec<String>)),
            }
            return match serde_json::from_reader(io::stdin().take(1024 * 1024))? {
                Selection::Legacy(paths) => update(h, paths, None, true),
                Selection::Rules((paths, masks)) => update(h, paths, Some(masks), true),
            };
        }
        ("batch" | "batch-native", [targets, paths @ ..]) => {
            let mut list: Vec<(String, String)> = serde_json::from_str(targets)?;
            ensure!((2..=16).contains(&list.len()) && list[0].0 == *h);
            let mut aliases = std::collections::BTreeSet::new();
            let mut addresses = std::collections::BTreeSet::new();
            for (host, addr) in &list {
                ensure!(
                    nodes::valid_name(host)
                        && nodes::node(host).is_none()
                        && aliases.insert(host.clone())
                        && addresses.insert(nodes::endpoint(addr)?)
                );
            }
            let paths = paths.iter().map(|s| s.to_string()).collect::<Vec<_>>();
            validate(&paths)?;
            let masks = masks.unwrap_or_default();
            let native = *verb == "batch-native";
            let mut result = Vec::new();
            for group in list.chunks_mut(4) {
                std::thread::scope(|scope| {
                    let jobs = group
                        .iter()
                        .map(|(alias, addr)| {
                            let sources = paths.clone();
                            let excludes = masks.clone();
                            scope.spawn(move || {
                                install(
                                    alias,
                                    nodes::endpoint(addr)?,
                                    direct,
                                    native,
                                    sources,
                                    excludes,
                                )
                            })
                        })
                        .collect::<Vec<_>>();
                    for job in jobs {
                        result.push(job.join().is_ok_and(|r| r.is_ok()))
                    }
                })
            }
            println!("{}", json!({"installed":result}));
            return Ok(());
        }
        ("install" | "install-native", [addr, paths @ ..]) => {
            let paths = paths.iter().map(|s| s.to_string()).collect::<Vec<_>>();
            validate(&paths)?;
            install(
                h,
                nodes::endpoint(addr)?,
                direct,
                *verb == "install-native",
                paths,
                masks.unwrap_or_default(),
            )?;
        }
        ("sources", paths) if !direct => {
            let paths = paths.iter().map(|s| s.to_string()).collect::<Vec<_>>();
            ensure!(
                !paths.is_empty(),
                "use clear-extras to remove all optional paths"
            );
            update(h, paths, masks, false)?;
        }
        ("clear-extras", []) if !direct => {
            update(h, vec![], None, false)?;
        }
        _ => bail!(
            "expected node [--direct] list ALIAS IPv4 RELPATH | [--direct] install ALIAS IPv4 PATH... | sources ALIAS PATH..."
        ),
    }
    println!("{}", json!({"node":h}));
    Ok(())
}
