use super::*;
use std::os::unix::fs::{PermissionsExt, chown};
pub fn plans(h: &str) -> &'static [archive::nodes::Plan] {
    archive::nodes::node(h)
        .map(|p| p.restore.as_slice())
        .unwrap_or_default()
}
fn signature(p: &archive::nodes::Plan) -> Result<String> {
    Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(p)?)))
}
pub fn send(s: &Session, label: &str, mode: &str, previous: Option<[u8; 32]>) -> Result<String> {
    ensure!(matches!(mode, "check" | "apply"));
    let h = &s.info.host;
    let (id, plan) =
        archive::nodes::restore_plan(archive::nodes::node(h).context("host")?, &s.files, label)
            .context("plan")?;
    let single = label.starts_with("@file:");
    let wire_mode = if single {
        format!("{mode}-file")
    } else {
        mode.to_owned()
    };
    let (base, main) = (plan.base.as_str(), plan.file.as_str());
    let files: Vec<_> = s
        .files
        .iter()
        .filter_map(|e| e.name.strip_prefix(&format!("{base}/")).map(|n| (n, e)))
        .filter(|(n, _)| *n == main || plan.tree)
        .collect();
    ensure!(files.iter().any(|(n, e)| *n == main && e.bytes > 0) && s.unchanged());
    let mut p = remote(
        h,
        &format!(
            "receive {id} {} {} {wire_mode} {}",
            files
                .iter()
                .try_fold(0u64, |sum, (_, e)| sum.checked_add(e.bytes))
                .context("restore size overflow")?,
            files.len(),
            signature(&plan)?
        ),
    )?;
    let write = (|| -> Result<()> {
        let mut pipe = p.stdin.take().unwrap();
        if single {
            let path = format!("{base}/{main}");
            pipe.write_all(&(path.len() as u32).to_be_bytes())?;
            pipe.write_all(path.as_bytes())?;
        }
        if mode == "apply" {
            if id == archive::nodes::DATA_FILE {
                pipe.write_all(&previous.context("missing safeguard")?)?;
                let e = files[0].1;
                ensure!(io::copy(&mut s.reader(e)?, &mut pipe)? == e.bytes);
                return Ok(());
            }
            let mut t = tar::Builder::new(pipe);
            for (n, e) in files {
                let mut header = tar::Header::new_gnu();
                header.set_size(e.bytes);
                header.set_mode(0o600);
                header.set_cksum();
                t.append_data(&mut header, n, s.reader(e)?)?;
            }
            let mut end = tar::Header::new_gnu();
            end.set_size(0);
            end.set_mode(0o600);
            end.set_cksum();
            t.append_data(&mut end, ".statusnik-complete", io::empty())?;
            t.finish()?;
        }
        Ok(())
    })();
    let r = p.wait_with_output()?;
    ensure!(
        r.status.success(),
        "Проверьте контейнеры и ~/backups перед повтором"
    );
    write?;
    Ok(String::from_utf8(r.stdout)?.trim().into())
}
fn safe(n: &Path) -> Result<()> {
    ensure!(
        !n.as_os_str().is_empty()
            && n.components()
                .all(|c| matches!(c, std::path::Component::Normal(_)))
    );
    Ok(())
}
fn stage(input: impl Read, dir: &Path, mut size: u64, mut count: usize, main: &str) -> Result<()> {
    fs::create_dir(dir)?;
    let mut done = false;
    for f in tar::Archive::new(input).entries()? {
        let mut e = f?;
        ensure!(!done && e.header().entry_type().is_file());
        let n = e.path()?;
        safe(&n)?;
        if n.as_ref() == Path::new(".statusnik-complete") {
            ensure!(e.size() == 0);
            done = true;
            continue;
        }
        ensure!(count > 0 && size >= e.size());
        count -= 1;
        size -= e.size();
        let path = dir.join(n);
        fs::create_dir_all(path.parent().unwrap())?;
        let mut out = File::create_new(path)?;
        ensure!(io::copy(&mut e, &mut out)? == e.size());
        out.sync_all()?;
    }
    ensure!(done && size == 0 && count == 0 && dir.join(main).is_file());
    Ok(())
}
type Manifest = Vec<(PathBuf, Option<(u32, u32, u32)>)>;
fn checksum(path: &Path) -> Result<[u8; 32]> {
    let mut hash = Sha256::new();
    io::copy(&mut File::open(path)?, &mut hash)?;
    Ok(hash.finalize().into())
}

pub fn copy(mode: &str, main: &str, job: &Path, live: &Path) -> Result<()> {
    let src = job.join("new");
    let old = job.join("previous");
    let meta = old.join("manifest.json");
    ensure!(!live.is_symlink() && (live.is_file() || live.is_dir()));
    let single = live.is_file();
    let target = |n: &Path| -> Result<PathBuf> {
        safe(n)?;
        if single {
            ensure!(n == Path::new(main));
            return Ok(live.into());
        }
        let mut p = live.to_path_buf();
        for part in n.components() {
            p.push(part);
            ensure!(!p.is_symlink())
        }
        Ok(p)
    };
    if mode == "save" {
        fs::create_dir(&old)?;
        let mut names = std::collections::BTreeSet::new();
        for f in walkdir::WalkDir::new(&src) {
            let e = f?;
            if e.file_type().is_file() {
                names.insert(e.path().strip_prefix(&src)?.to_path_buf());
            }
        }
        if main.ends_with(".db") || main.ends_with(".sqlite3") || main.ends_with(".sqlite") {
            for x in ["-wal", "-shm", "-journal"] {
                ensure!(names.insert(format!("{main}{x}").into()))
            }
        }
        let mut files = Manifest::new();
        let mut hashes = Vec::new();
        for (i, n) in names.into_iter().enumerate() {
            let p = target(&n)?;
            if n == Path::new("storage-key-id") {
                ensure!(fs::read(&p)? == fs::read(src.join(&n))?)
            }
            let attrs = if p.try_exists()? {
                let st = p.metadata()?;
                ensure!(st.is_file() && st.nlink() == 1);
                let bak = old.join(i.to_string());
                fs::copy(p, &bak)?;
                File::open(&bak)?.sync_all()?;
                hashes.push(Some(checksum(&bak)?));
                Some((st.uid(), st.gid(), st.mode() & 0o777))
            } else {
                hashes.push(None);
                None
            };
            files.push((n, attrs))
        }
        ensure!(
            files
                .iter()
                .any(|(n, a)| n == Path::new(main) && a.is_some())
        );
        let mut f = File::create_new(meta)?;
        serde_json::to_writer(&mut f, &(files, hashes))?;
        f.sync_all()?;
        File::open(old)?.sync_all()?;
        return Ok(());
    }
    ensure!(matches!(mode, "apply" | "rollback"));
    ensure!(!old.is_symlink() && meta.symlink_metadata()?.is_file());
    let (files, hashes): (Manifest, Vec<Option<[u8; 32]>>) =
        serde_json::from_reader(File::open(meta)?)?;
    ensure!(files.len() == hashes.len());
    let default = files
        .iter()
        .find(|(n, _)| n == Path::new(main))
        .and_then(|x| x.1)
        .context("main")?;
    // Validate the entire recovery set before the first deletion or overwrite.
    let mut operations = Vec::with_capacity(files.len());
    let mut seen = std::collections::BTreeSet::new();
    for (i, (n, a)) in files.into_iter().enumerate() {
        ensure!(seen.insert(n.clone()) && a.is_some() == hashes[i].is_some());
        let dst = target(&n)?;
        let from = if mode == "apply" {
            src.join(&n)
        } else {
            old.join(i.to_string())
        };
        let sidecar = ["-wal", "-shm", "-journal"]
            .iter()
            .any(|suffix| n == Path::new(&format!("{main}{suffix}")))
            && (main.ends_with(".db") || main.ends_with(".sqlite3") || main.ends_with(".sqlite"));
        let should_remove = if mode == "rollback" {
            a.is_none()
        } else {
            sidecar
        };
        if should_remove {
            ensure!(!from.try_exists()?);
        } else {
            let st = from.symlink_metadata()?;
            ensure!(st.is_file() && st.nlink() == 1);
            if mode == "rollback" {
                ensure!(Some(checksum(&from)?) == hashes[i], "damaged rollback copy");
            }
        }
        if dst.try_exists()? {
            let st = dst.symlink_metadata()?;
            ensure!(st.is_file() && st.nlink() == 1);
        }
        operations.push((dst, from, should_remove, a));
    }
    for (dst, from, should_remove, a) in operations {
        if should_remove {
            if dst.try_exists()? {
                fs::remove_file(&dst)?;
                File::open(dst.parent().context("parent")?)?.sync_all()?;
            }
            continue;
        }
        ensure!(from.symlink_metadata()?.is_file(), "restore input missing");
        if single {
            use std::os::unix::fs::OpenOptionsExt;
            let mut input = File::open(from)?;
            let mut out = File::options()
                .write(true)
                .custom_flags(libc::O_NOFOLLOW)
                .open(dst)?;
            ensure!(out.metadata()?.nlink() == 1);
            out.set_len(0)?;
            io::copy(&mut input, &mut out)?;
            out.sync_all()?;
            continue;
        }
        let (uid, gid, perm) = a.unwrap_or(default);
        let dir = dst.parent().unwrap();
        for p in dir
            .ancestors()
            .take_while(|p| !p.exists())
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
        {
            fs::create_dir(p)?;
            chown(p, Some(uid), Some(gid))?
        }
        let mut tmp = NamedTempFile::new_in(dir)?;
        io::copy(&mut File::open(from)?, &mut tmp)?;
        chown(tmp.path(), Some(uid), Some(gid))?;
        tmp.as_file()
            .set_permissions(fs::Permissions::from_mode(perm))?;
        tmp.as_file().sync_all()?;
        tmp.persist(&dst)?;
        File::open(dir)?.sync_all()?;
    }
    Ok(())
}
fn docker(args: &[&str]) -> Result<Vec<u8>> {
    run(
        Command::new("timeout").args(["180", "docker"]).args(args),
        &[],
    )
}
fn inspect(n: &str) -> Result<Value> {
    Ok(serde_json::from_slice(&docker(&[
        "inspect",
        "-f",
        "{{json .}}",
        n,
    ])?)?)
}
fn healthy(c: &Value) -> bool {
    c["State"]["Running"] == true
        && c["State"]["Restarting"] != true
        && c["State"]["Health"]["Status"].as_str().unwrap_or("healthy") == "healthy"
}
fn start(names: &[&str]) -> Result<()> {
    let mut failed = false;
    for n in names.iter().rev() {
        failed |= docker(&["start", n]).is_err();
    }
    ensure!(!failed, "container startup failed");
    for _ in 0..45 {
        if names.iter().all(|n| inspect(n).is_ok_and(|c| healthy(&c))) {
            std::thread::sleep(Duration::from_secs(4));
            for n in names {
                ensure!(healthy(&inspect(n)?))
            }
            return Ok(());
        }
        std::thread::sleep(Duration::from_secs(2))
    }
    bail!("health")
}
pub fn receive(h: &str, id: usize, size: u64, count: usize, mode: &str, hash: &str) -> Result<()> {
    ensure!(unsafe { libc::getuid() } != 0 && home().canonicalize()? == home());
    ensure!(matches!(
        mode,
        "check" | "apply" | "check-file" | "apply-file"
    ));
    let preset = plans(h).get(id);
    let (plan, mode) = if let Some(action) = mode.strip_suffix("-file") {
        ensure!(count == 1 && size > 0);
        let mut input = io::stdin().lock();
        let mut len = [0; 4];
        input.read_exact(&mut len)?;
        let len = u32::from_be_bytes(len) as usize;
        ensure!((1..=4096).contains(&len));
        let mut bytes = vec![0; len];
        input.read_exact(&mut bytes)?;
        let path = String::from_utf8(bytes)?;
        let plan = if id == archive::nodes::DATA_FILE {
            archive::nodes::node(h).context("node")?.data_plan(&path)
        } else {
            preset.context("id")?.only(&path)
        };
        (plan.context("file outside restore scope")?, action)
    } else {
        (preset.context("id")?.clone(), mode)
    };
    ensure!(plan.tree || count == 1);
    ensure!(signature(&plan)? == hash, "restore profiles differ");
    let (base, mount, main) = (plan.base.as_str(), plan.mount.as_str(), plan.file.as_str());
    safe(Path::new(base))?;
    safe(Path::new(main))?;
    if id == archive::nodes::DATA_FILE {
        return data_file(h, &plan, size, mode);
    }
    let list: Vec<_> = plan.containers.iter().map(String::as_str).collect();
    let names = list.as_slice();
    ensure!(!names.is_empty() && names.iter().all(|n| archive::nodes::valid_name(n)));
    let (kind, source) = if !plan.volume.is_empty() {
        ("volume", plan.volume.clone())
    } else {
        let mut path = home().join(base);
        if plan.single {
            path.push(main)
        }
        ensure!(path.canonicalize()? == path);
        ("bind", path.to_string_lossy().into_owned())
    };
    for n in names {
        let c = inspect(n)?;
        ensure!(
            c["State"]["Running"] == true
                && c["Mounts"]
                    .as_array()
                    .context("mount")?
                    .iter()
                    .any(|m| m["Destination"] == mount
                        && m["Type"] == kind
                        && m[if kind == "volume" { "Name" } else { "Source" }] == source)
        )
    }
    docker(&["image", "inspect", "-f", "{{.Id}}", remote::IMAGE])?;
    ensure!(free(&home())?.saturating_sub(512 << 20) / 3 > size);
    let root = home().join("backups");
    ensure!(root.canonicalize()? == root && root.metadata()?.uid() == unsafe { libc::getuid() });
    let lock = File::open(&root)?;
    lock.try_lock()?;
    if mode == "check" {
        println!("Архив, базы, SSH, пути и место проверены. Изменений нет.");
        return Ok(());
    }
    ensure!(mode == "apply");
    let tmp = tempfile::Builder::new()
        .prefix(&format!("restore-{}-", names.last().unwrap()))
        .tempdir_in(root)?;
    let new = tmp.path().join("new");
    stage(io::stdin().lock(), &new, size, count, main)?;
    unsafe {
        libc::signal(libc::SIGHUP, libc::SIG_IGN);
    }
    if plan.check_proxy {
        docker(&[
            "run",
            "--rm",
            "--network=none",
            "--user",
            &format!("{}:{}", unsafe { libc::getuid() }, unsafe {
                libc::getgid()
            }),
            "--cap-drop=ALL",
            "-v",
            &format!("{}:/check:ro", new.display()),
            inspect(names[0])?["Image"].as_str().context("image")?,
            "haproxy",
            "-c",
            "-f",
            &format!("/check/{main}"),
        ])?;
    }
    let job = tmp.keep();
    let perform = |action: &str| -> Result<()> {
        ensure!(
            remote::docker()?
                .args([
                    "--cap-add=CHOWN",
                    "--cap-add=FOWNER",
                    "--mount",
                    &format!("type={kind},source={source},target=/live"),
                    "--mount",
                    &format!("type=bind,source={},target=/job", job.display()),
                    remote::IMAGE,
                    "copy",
                    action,
                    main
                ])
                .status()?
                .success()
        );
        Ok(())
    };
    let mut stopped = vec![];
    let mut changed = false;
    let result = (|| -> Result<()> {
        for n in names {
            stopped.push(*n);
            docker(&["stop", "-t", "40", n])?;
        }
        for n in names {
            ensure!(
                inspect(n)?["State"]["Running"] == false,
                "container still running"
            );
        }
        perform("save")?;
        changed = true;
        perform("apply")?;
        start(&stopped)
    })();
    let _ = fs::remove_dir_all(new);
    if result.is_err() {
        let rollback = (|| -> Result<()> {
            if changed {
                for n in names {
                    docker(&["stop", "-t", "40", n])?;
                }
                for n in names {
                    ensure!(
                        inspect(n)?["State"]["Running"] == false,
                        "container still running"
                    );
                }
                perform("rollback")?
            }
            Ok(())
        })();
        rollback.context("rollback failed; services left stopped for manual recovery")?;
        start(&stopped)?;
        bail!("Восстановление отменено")
    }
    println!("Запущено. Предыдущие данные в {}/previous", job.display());
    Ok(())
}


// Resolve each component from a held directory descriptor. Never follow a
// symlink substituted between checking the configured root and opening a file.
fn data_file(h: &str, plan: &archive::nodes::Plan, size: u64, mode: &str) -> Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let node = archive::nodes::node(h).context("node")?;
    let name = Path::new(&plan.base).join(&plan.file);
    let roots: Vec<_> = node
        .selection()
        .iter()
        .map(|s| onboard::archive_path(s))
        .collect();
    ensure!(!remote::excluded_name(
        name.file_name().unwrap().to_str().unwrap()
    ));
    for path in name.ancestors() {
        ensure!(!filter::skip(path, false, &roots, &node.excludes));
    }
    let absolute = if plan.base == "custom" {
        home().join(&plan.file)
    } else {
        Path::new("/").join(&plan.file)
    };
    let mut dir = File::open("/")?;
    let anchored = |d: &File| PathBuf::from(format!("/proc/self/fd/{}", d.as_raw_fd()));
    for c in absolute.parent().unwrap().strip_prefix("/")?.components() {
        dir = File::options()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(anchored(&dir).join(c))?;
    }
    let parent = anchored(&dir);
    let target = parent.join(absolute.file_name().context("name")?);
    let uid = unsafe { libc::getuid() };
    let m = dir.metadata()?;
    ensure!(m.uid() == uid && m.mode() & 0o022 == 0);
    dir.try_lock()?;
    let mut old = File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&target)?;
    let st = old.metadata()?;
    ensure!(st.is_file() && st.nlink() == 1 && st.uid() == uid && st.mode() & 0o7111 == 0);
    ensure!(free(&parent)?.saturating_sub(64 << 20) > size);
    if mode == "check" {
        println!("Проверен один файл. Изменений нет.");
        return Ok(());
    }
    ensure!(mode == "apply");
    let mut input = io::stdin().lock();
    let mut expected = [0u8; 32];
    input.read_exact(&mut expected)?;
    let mut temp = NamedTempFile::new_in(&parent)?;
    ensure!(io::copy(&mut input.by_ref().take(size), temp.as_file_mut())? == size);
    let mut hash = Sha256::new();
    io::copy(&mut old, &mut hash)?;
    ensure!(hash.finalize()[..] == expected, "file changed after backup");
    let next = temp.as_file();
    if next.metadata()?.gid() != st.gid() {
        chown(temp.path(), None, Some(st.gid()))?
    }
    next.set_permissions(fs::Permissions::from_mode(st.mode() & 0o777))?;
    next.sync_all()?;
    let current = target.symlink_metadata()?;
    ensure!(
        current.dev() == st.dev()
            && current.ino() == st.ino()
            && current.ctime() == st.ctime()
            && current.ctime_nsec() == st.ctime_nsec()
    );
    temp.persist(&target)?;
    dir.sync_all()?;
    println!("Файл восстановлен.");
    Ok(())
}
