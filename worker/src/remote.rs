use super::*;
use walkdir::WalkDir;
pub const IMAGE: &str = "statusnik-vault:empty-v1";
// The only executable is the read-only, hash-checked bind mount from SSH.
pub fn ensure_image() -> Result<()> {
    if !Command::new("docker")
        .args(["image", "inspect", IMAGE])
        .output()?
        .status
        .success()
    {
        let mut t = tar::Builder::new(Vec::new());
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(tar::EntryType::Directory);
        header.set_mode(0o1777);
        header.set_size(0);
        header.set_cksum();
        t.append_data(&mut header, "tmp", io::empty())?;
        run(
            Command::new("docker").args(["import", "-", IMAGE]),
            &t.into_inner()?,
        )?;
    }
    Ok(())
}
pub fn docker() -> Result<Command> {
    let mut c = Command::new("docker");
    c.args([
        "run",
        "--rm",
        "--pull=never",
        "--log-driver=none",
        "--network=none",
        "--read-only",
        "--cap-drop=ALL",
        "--cap-add=DAC_OVERRIDE",
        "--security-opt=no-new-privileges",
        "--memory=128m",
        "--entrypoint=/vault",
        "--mount",
        &format!(
            "type=bind,source={},target=/vault,readonly",
            std::env::current_exe()?.display()
        ),
    ]);
    Ok(c)
}
pub fn collect(h: &str) -> Result<()> {
    collect_plan(h, true, &presets::active(h)?)
}
pub fn sources(h: &str) -> Result<String> {
    Ok(archive::nodes::node(h)
        .context("unknown host")?
        .sources
        .join(" "))
}
pub fn collect_plan(h: &str, system: bool, paths: &[PathBuf]) -> Result<()> {
    let node = archive::nodes::node(h).context("unknown host")?;
    let selected;
    let paths = if system && (node.onboarded || !node.extra_sources.is_empty()) {
        let mut names = node.selection().to_vec();
        let base = home().canonicalize()?;
        for path in paths {
            names.push(path.strip_prefix(&base)?.to_str().context("source")?.into());
        }
        selected = onboard::resolve(&names)?;
        selected.as_slice()
    } else {
        paths
    };
    let mut c = if node.native {
        ensure!(node.onboarded && node.postgres.is_none());
        let mut c = Command::new("/usr/bin/bwrap");
        c.env_clear()
            .env("HOME", "/tmp")
            .args([
                "--unshare-all",
                "--die-with-parent",
                "--new-session",
                "--cap-drop",
                "ALL",
                "--dev",
                "/dev",
                "--tmpfs",
                "/tmp",
                "--ro-bind",
            ])
            .arg(std::env::current_exe()?)
            .arg("/vault");
        c
    } else {
        ensure_image()?;
        let mut c = docker()?;
        c.args([
            "--name",
            "vault-snapshot",
            "--cpus=0.4",
            "--tmpfs=/tmp:size=64m,noexec,nosuid,nodev",
        ]);
        c
    };
    for (i, path) in paths.iter().enumerate() {
        let name = if system && i < node.selection().len() {
            onboard::archive_path(&node.selection()[i])
        } else {
            onboard::archive_path(
                path.strip_prefix(home().canonicalize()?)?
                    .to_str()
                    .context("path")?,
            )
        };
        ensure!(
            !path.to_string_lossy().contains([',', '"', '\n', '\r']),
            "invalid bind path"
        );
        if node.native {
            c.arg("--ro-bind")
                .arg(path)
                .arg(Path::new("/source").join(name));
            continue;
        }
        c.arg("--mount").arg(format!(
            "type=bind,source={},target=/source/{},readonly,bind-recursive=disabled",
            path.display(),
            name.display()
        ));
    }
    ensure!(
        !system || !node.sources.is_empty() || !paths.is_empty(),
        "empty preset"
    );
    for item in node
        .sources
        .iter()
        .filter(|_| system && !node.onboarded)
        .map(String::as_str)
    {
        ensure!(!item.contains([',', '\n']) && !item.split('/').any(|v| v == ".."));
        let (name, kind, path) = match item.split_once('=') {
            Some((n, v)) => {
                ensure!(
                    Command::new("docker")
                        .args(["volume", "inspect", v])
                        .output()?
                        .status
                        .success(),
                    "missing volume {n}"
                );
                (n, "volume", v.into())
            }
            None => (item, "bind", home().join(item)),
        };
        c.arg("--mount").arg(format!(
            "type={kind},source={},target=/source/{},readonly",
            path.display(),
            name.trim_start_matches('/')
        ));
    }
    let _dump = if let Some([container, user, database, filename]) =
        node.postgres.as_ref().filter(|_| system)
    {
        ensure!(archive::nodes::valid_name(filename));
        let t = NamedTempFile::new_in(home().join("backups"))?;
        ensure!(
            Command::new("docker")
                .args(["exec", container, "pg_dump", "-U", user, "-Fc", database])
                .stdout(t.reopen()?)
                .status()?
                .success()
        );
        ensure!(
            Command::new("docker")
                .args(["exec", "-i", container, "pg_restore", "-l"])
                .stdin(t.reopen()?)
                .stdout(Stdio::null())
                .status()?
                .success()
        );
        c.arg("--mount").arg(format!(
            "type=bind,source={},target=/source/{filename},readonly",
            t.path().display()
        ));
        Some(t)
    } else {
        None
    };
    if node.native {
        c.arg("/vault");
    } else {
        c.args(["-i", IMAGE]);
    }
    let mut proc = c
        .args([
            "snapshot",
            &serde_json::to_string(&node.latest.as_ref().filter(|_| system))?,
        ])
        .stdin(Stdio::piped())
        .spawn()?;
    let roots = if system {
        node.selection()
            .iter()
            .map(|p| onboard::archive_path(p))
            .collect::<Vec<_>>()
    } else {
        vec![]
    };
    let sent = serde_json::to_writer(proc.stdin.take().unwrap(), &(roots, &node.excludes));
    let status = proc.wait()?;
    sent?;
    ensure!(status.success());
    Ok(())
}
pub(super) fn excluded_name(n: &str) -> bool {
    ["-wal", "-shm", "-journal", ".log", ".mmdb"]
        .iter()
        .any(|suffix| n.ends_with(suffix))
        || n.starts_with("geonames_")
}
pub fn snapshot(
    root: &Path,
    out: impl Write,
    latest_spec: Option<[String; 3]>,
    (roots, masks): (Vec<PathBuf>, Vec<String>),
) -> Result<()> {
    filter::validate(&masks)?;
    let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(
        out,
        flate2::Compression::new(2),
    ));
    tar.follow_symlinks(false);
    let mut links = std::collections::HashMap::new();
    for item in WalkDir::new(root)
        .min_depth(1)
        .sort_by_file_name()
        .into_iter()
        .filter_entry(|e| {
            !filter::skip(
                e.path().strip_prefix(root).unwrap(),
                e.file_type().is_symlink(),
                &roots,
                &masks,
            )
        })
    {
        let entry = item?;
        let p = entry.path();
        let name = p.strip_prefix(root)?;
        let n = entry.file_name().to_str().context("filename")?;
        if latest_spec
            .as_ref()
            .is_some_and(|s| name.starts_with(&s[0]))
            || excluded_name(n)
        {
            continue;
        }
        if entry.file_type().is_symlink() {
            ensure!(p.canonicalize()?.starts_with(root));
            tar.append_path_with_name(p, name)?;
            continue;
        }
        if entry.file_type().is_dir() {
            tar.append_dir(name, p)?;
            continue;
        }
        if !entry.file_type().is_file() {
            continue;
        }
        let meta = entry.metadata()?;
        if meta.nlink() > 1 {
            let key = (meta.dev(), meta.ino());
            if let Some(first) = links.get(&key) {
                let mut header = tar::Header::new_gnu();
                header.set_metadata(&meta);
                header.set_entry_type(tar::EntryType::Link);
                header.set_size(0);
                tar.append_link(&mut header, name, first)?;
                continue;
            }
            links.insert(key, name.to_path_buf());
        }
        let mut buf = [0; 16];
        if File::open(p)?.read(&mut buf)? == 16 && &buf == b"SQLite format 3\0" {
            let tmp = NamedTempFile::new_in("/tmp")?;
            let db = rusqlite::Connection::open_with_flags(
                p,
                rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
            )?;
            db.backup("main", tmp.path(), None::<fn(rusqlite::backup::Progress)>)?;
            let mut hdr = tar::Header::new_gnu();
            hdr.set_metadata(&p.metadata()?);
            hdr.set_size(tmp.as_file().metadata()?.len());
            hdr.set_cksum();
            tar.append_data(&mut hdr, name, tmp.reopen()?)?;
        } else {
            tar.append_path_with_name(p, name)?
        }
    }
    if let Some([dir, prefix, output]) = latest_spec {
        let latest = fs::read_dir(root.join(&dir).join("backups"))?
            .collect::<io::Result<Vec<_>>>()?
            .into_iter()
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with(&prefix)
                    && p.extension().is_some_and(|x| x == "sqlite3")
            })
            .max()
            .context("bot")?;
        ensure!(
            latest.symlink_metadata()?.is_file()
                && latest.metadata()?.modified()?.elapsed()? < Duration::from_secs(36 * 3600)
        );
        tar.append_path_with_name(latest, Path::new(&dir).join(output))?;
    }
    tar.into_inner()?.finish()?.flush()?;
    Ok(())
}
