use super::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
struct Plan {
    system: bool,
    paths: Vec<String>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    host: String,
    active: String,
    profiles: BTreeMap<String, Plan>,
}
fn dir() -> PathBuf {
    home().join(".config/statusnik-vault")
}
fn read() -> Result<Config> {
    let p = dir().join("presets.json");
    let meta = p.symlink_metadata()?;
    ensure!(
        meta.is_file() && meta.uid() == unsafe { libc::getuid() } && meta.mode() & 0o077 == 0,
        "unsafe preset file"
    );
    Ok(serde_json::from_slice(&fs::read(p)?)?)
}
pub(super) fn validate(paths: &[String]) -> Result<()> {
    for (i, s) in paths.iter().enumerate() {
        let path = Path::new(s);
        ensure!(
            !s.is_empty()
                && !s.contains([',', '\n', '\r', '\0'])
                && !s.starts_with('/')
                && s.split('/').all(|c| !matches!(
                    c,
                    "" | "."
                        | ".."
                        | ".ssh"
                        | ".gnupg"
                        | ".git"
                        | "backups"
                        | ".supervisor"
                        | "textfile"
                        | "logs"
                        | "__pycache__"
                        | "telegram-backup"
                        | "statusnik-vault"
                        | "statusnik-backup"
                )),
            "invalid or excluded path"
        );
        ensure!(
            !matches!(s.as_str(), ".config" | ".local"),
            "select a specific subdirectory"
        );
        ensure!(
            paths[..i]
                .iter()
                .all(|other| !path.starts_with(other) && !Path::new(other).starts_with(path)),
            "overlapping paths"
        );
    }
    Ok(())
}
fn resolve(plan: &Plan) -> Result<Vec<PathBuf>> {
    resolve_paths(&plan.paths)
}
pub(super) fn resolve_paths(paths: &[String]) -> Result<Vec<PathBuf>> {
    validate(paths)?;
    let base = home().canonicalize()?;
    paths
        .iter()
        .map(|name| {
            let p = base.join(name);
            ensure!(
                p.canonicalize()? == p && (p.is_dir() || p.is_file()),
                "invalid path or symbolic link: {name}"
            );
            Ok(p)
        })
        .collect()
}
fn plan<'a>(cfg: &'a Config, n: &str) -> Result<&'a Plan> {
    cfg.profiles.get(n).context("unknown preset")
}
pub fn active(h: &str) -> Result<Vec<PathBuf>> {
    let cfg = read()?;
    ensure!(cfg.host == h, "preset host mismatch");
    let p = plan(&cfg, &cfg.active)?;
    ensure!(p.system, "daily backups require the system baseline");
    resolve(p)
}
pub fn cli(args: &[&str]) -> Result<()> {
    if args.is_empty() || args == ["help"] {
        println!(
            "preset init HOST | list | show NAME | new NAME [PATH...] | clone BASE NAME | add NAME PATH... | remove NAME PATH... | include NAME BASE | delete NAME | use NAME | export NAME\nPaths are relative to HOME. Daily plans inherit system. Export streams tar.gz to stdout."
        );
        return Ok(());
    }
    fs::create_dir_all(dir())?;
    let lock = File::options()
        .create(true)
        .append(true)
        .open(dir().join("presets.lock"))?;
    lock.try_lock()?;
    let file = dir().join("presets.json");
    let mut cfg = if let ["init", h] = args {
        ensure!(
            archive::nodes::valid_name(h) && !file.try_exists()?,
            "unknown host or already initialized"
        );
        let mut profiles = BTreeMap::new();
        for (name, system, paths) in [
            ("system", true, vec![]),
            ("documents", false, vec!["Documents"]),
            ("projects", false, vec!["Projects"]),
            ("web", false, vec!["www"]),
        ] {
            profiles.insert(
                name.into(),
                Plan {
                    system,
                    paths: paths.into_iter().map(String::from).collect(),
                },
            );
        }
        Config {
            host: h.to_string(),
            active: "system".into(),
            profiles,
        }
    } else {
        read()?
    };
    let custom = |n: &str| {
        !["system", "documents", "projects", "web"].contains(&n)
            && !n.is_empty()
            && n.len() <= 48
            && n.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    };
    match args {
        ["init", _] => {}
        ["list"] => {
            for (k, v) in &cfg.profiles {
                println!(
                    "{} {k}  system={}  paths={}",
                    if k == &cfg.active { "*" } else { " " },
                    v.system,
                    v.paths.len()
                );
            }
            return Ok(());
        }
        ["show", n] => {
            let p = plan(&cfg, n)?;
            if p.system {
                println!("{}", remote::sources(&cfg.host)?)
            }
            for path in &p.paths {
                println!("~/{}", path)
            }
            return Ok(());
        }
        ["new", n, paths @ ..] => {
            ensure!(custom(n) && !cfg.profiles.contains_key(*n));
            cfg.profiles.insert(
                n.to_string(),
                Plan {
                    system: false,
                    paths: paths.iter().map(|p| p.to_string()).collect(),
                },
            );
        }
        ["clone", base, n] => {
            ensure!(custom(n) && !cfg.profiles.contains_key(*n));
            cfg.profiles
                .insert(n.to_string(), plan(&cfg, base)?.clone());
        }
        [op @ ("add" | "remove"), n, paths @ ..] => {
            ensure!(
                custom(n) && !paths.is_empty(),
                "clone a built-in preset before editing it"
            );
            let p = cfg.profiles.get_mut(*n).context("unknown preset")?;
            for path in paths {
                if *op == "add" {
                    p.paths.push(path.to_string())
                } else {
                    let i = p
                        .paths
                        .iter()
                        .position(|v| v == path)
                        .context("missing path")?;
                    p.paths.remove(i);
                }
            }
        }
        ["include", n, base] => {
            ensure!(custom(n) && n != base);
            let extra = plan(&cfg, base)?.clone();
            let p = cfg.profiles.get_mut(*n).context("unknown preset")?;
            p.paths.extend(extra.paths);
            p.system |= extra.system;
        }
        ["delete", n] => {
            ensure!(
                custom(n) && *n != cfg.active,
                "cannot delete active or built-in preset"
            );
            cfg.profiles.remove(*n).context("unknown preset")?;
        }
        ["use", n] => {
            ensure!(
                plan(&cfg, n)?.system,
                "clone system to extend the daily backup; use export for standalone sets"
            );
            cfg.active = n.to_string();
        }
        ["export", n] => {
            use std::io::IsTerminal;
            ensure!(!io::stdout().is_terminal(), "redirect to an encrypted pipe");
            let p = plan(&cfg, n)?;
            let paths = resolve(p)?;
            ensure!(p.system || !paths.is_empty());
            return remote::collect_plan(&cfg.host, p.system, &paths);
        }
        _ => bail!("see preset help"),
    }
    for p in cfg.profiles.values() {
        validate(&p.paths)?;
    }
    resolve(plan(&cfg, &cfg.active)?)?;
    let mut tmp = NamedTempFile::new_in(dir())?;
    serde_json::to_writer_pretty(&mut tmp, &cfg)?;
    tmp.as_file().sync_all()?;
    if matches!(args, ["init", _]) {
        tmp.persist_noclobber(file)?;
    } else {
        tmp.persist(file)?;
    }
    File::open(dir())?.sync_all()?;
    println!("{} · active: {}", cfg.host, cfg.active);
    Ok(())
}
