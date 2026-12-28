use super::*;
use walkdir::WalkDir;

pub fn validate(masks: &[String]) -> Result<()> {
    ensure!(
        masks.len() <= 64
            && masks.iter().all(|m| !m.is_empty()
                && m.len() <= 128
                && !m.contains('/')
                && !m.chars().any(char::is_control)
                && !m.chars().all(|c| c == '*')),
        "invalid exclusion mask"
    );
    Ok(())
}

// Case-sensitive basename glob with '*' as the only metacharacter.
fn matches(name: &str, pattern: &str) -> bool {
    let Some((head, rest)) = pattern.split_once('*') else {
        return name == pattern;
    };
    let Some(mut name) = name.strip_prefix(head) else {
        return false;
    };
    let mut parts = rest.split('*');
    let Some(name_end) = name.strip_suffix(parts.next_back().unwrap()) else {
        return false;
    };
    name = name_end;
    parts.all(|part| {
        if let Some((_, tail)) = name.split_once(part) {
            name = tail;
            true
        } else {
            false
        }
    })
}

pub fn skip(name: &Path, link: bool, roots: &[PathBuf], masks: &[String]) -> bool {
    let Some(base) = name.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    if let Ok(p) = name.strip_prefix("server-root") {
        if !onboard::allowed_root(p) || link {
            return true;
        }
    }
    if name.starts_with("custom") || name.starts_with("server-root") {
        if matches!(
            base,
            ".ssh" | ".gnupg" | "statusnik-backup" | "statusnik-vault"
        ) {
            return true;
        }
        if !masks.is_empty()
            && roots.iter().any(|r| name != r && name.starts_with(r))
            && masks.iter().any(|m| matches(base, m))
        {
            return true;
        }
    }
    matches!(
        base,
        ".git"
            | "__pycache__"
            | "logs"
            | "textfile"
            | ".supervisor"
            | "backups"
            | "telegram-backup"
    )
}

pub fn estimate(paths: &[String], masks: &[String]) -> Result<Value> {
    validate(masks)?;
    let mut files = 0u64;
    let mut bytes = 0u64;
    let mut links = std::collections::HashSet::new();
    for (path, src) in onboard::resolve(paths)?.iter().zip(paths) {
        let root = onboard::archive_path(src);
        let walker = WalkDir::new(path)
            .follow_root_links(false)
            .same_file_system(true)
            .into_iter()
            .filter_entry(|e| {
                let name = root.join(e.path().strip_prefix(path).unwrap());
                !skip(
                    &name,
                    e.file_type().is_symlink(),
                    std::slice::from_ref(&root),
                    masks,
                )
            });
        for entry in walker {
            let e = entry?;
            if !e.file_type().is_file()
                || remote::excluded_name(e.file_name().to_str().context("filename")?)
            {
                continue;
            }
            let meta = e.metadata()?;
            files += 1;
            if meta.nlink() == 1 || links.insert((meta.dev(), meta.ino())) {
                bytes = bytes.checked_add(meta.len()).context("size overflow")?;
            }
        }
    }
    Ok(json!({"files":files,"bytes":bytes}))
}
