use age::{
    secrecy::{ExposeSecret, SecretString},
    x25519::Identity,
};
use anyhow::{Context, Result, ensure};
use std::{
    collections::BTreeMap,
    fs::File,
    io::{self, Read, Write},
    path::Path,
};
use tempfile::NamedTempFile;

pub fn generate(path: &Path) -> Result<()> {
    let mut f = File::create_new(path)?;
    writeln!(f, "{}", compatible_key().to_string().expose_secret())?;
    f.sync_all()?;
    Ok(())
}
pub fn identity(path: &Path) -> Result<Identity> {
    let mut text = String::new();
    File::open(path)?.take(8192).read_to_string(&mut text)?;
    let secret = SecretString::from(text);
    secret
        .expose_secret()
        .lines()
        .map(str::trim)
        .find(|s| s.starts_with("AGE-SECRET-KEY-1"))
        .and_then(|s| s.parse().ok())
        .context(crate::locale::tr(
            "Choose an X25519 age identity",
            "Выберите ключ age X25519",
        ))
}
pub fn encrypt(mut source: impl Read, key: &Identity, out: &mut File) -> Result<()> {
    let recipient = key.to_public();
    let mut stream = age::Encryptor::with_recipients(std::iter::once(&recipient as _))?
        .wrap_output(&mut *out)?;
    io::copy(&mut source, &mut stream)?;
    stream.finish()?;
    out.sync_all()?;
    Ok(())
}
pub type Index = BTreeMap<String, u64>;
// Never join an untrusted archive name to a local destination.
pub fn scan(path: &Path, key: &Identity, export: Option<(&str, &Path)>) -> Result<Index> {
    read_archive(path, key, export, None)
}
pub const LIMIT: u64 = 8 << 20;
pub fn preview(path: &Path, key: &Identity, name: &str) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let index = read_archive(path, key, None, Some((name, &mut bytes)))?;
    ensure!(
        index.contains_key(name),
        crate::locale::tr("File missing", "Файл отсутствует")
    );
    Ok(bytes)
}
fn read_archive(
    path: &Path,
    key: &Identity,
    export: Option<(&str, &Path)>,
    mut preview: Option<(&str, &mut Vec<u8>)>,
) -> Result<Index> {
    let input = age::Decryptor::new(io::BufReader::new(File::open(path)?))?
        .decrypt(std::iter::once(key as &dyn age::Identity))?;
    let mut decoded = flate2::read::MultiGzDecoder::new(input);
    let mut index = Index::new();
    let mut output = None;
    let mut names = 0usize;
    let mut tar = tar::Archive::new(&mut decoded);
    for entry in tar.entries()? {
        let mut entry = entry?;
        let kind = entry.header().entry_type();
        if !kind.is_file() {
            continue;
        }
        let name = String::from_utf8(entry.path_bytes().into_owned())?;
        names += name.len();
        ensure!(
            name.len() <= 4096 && names <= 32 * 1024 * 1024 && index.len() < 100000,
            crate::locale::tr("Archive index too large", "Слишком большой индекс архива")
        );
        ensure!(
            !name.contains(['\\', ':'])
                && !name.chars().any(char::is_control)
                && name.split('/').all(|c| !matches!(c, "" | "." | "..")),
            crate::locale::tr("Unsafe archive path", "Небезопасный путь в архиве")
        );
        ensure!(
            index.insert(name.clone(), entry.size()).is_none(),
            crate::locale::tr("Duplicate entry", "Повторяющаяся запись")
        );
        if let Some((wanted, buf)) = &mut preview
            && *wanted == name
        {
            ensure!(
                entry.size() <= LIMIT,
                crate::locale::tr("Preview limit is 8 MiB", "Лимит просмотра 8 МиБ")
            );
            ensure!(
                entry.read_to_end(buf)? as u64 == index[&name],
                crate::locale::tr("Incomplete file", "Файл неполный")
            );
        }
        if let Some((wanted, dest)) = export.filter(|(n, _)| *n == name) {
            let mut tmp = NamedTempFile::new_in(dest.parent().context(crate::locale::tr(
                "Choose a local folder",
                "Выберите локальную папку",
            ))?)?;
            ensure!(
                io::copy(&mut entry, &mut tmp)? == index[wanted],
                crate::locale::tr("Incomplete file", "Файл неполный")
            );
            output = Some(tmp);
        }
    }
    // Consume the gzip trailer and the authenticated final age chunk before publishing.
    io::copy(&mut decoded, &mut io::sink())?;
    ensure!(
        !index.is_empty(),
        crate::locale::tr("No regular files", "Нет обычных файлов")
    );
    if let Some((_, dest)) = export {
        let tmp = output.context(crate::locale::tr("File missing", "Файл отсутствует"))?;
        tmp.as_file().sync_all()?;
        tmp.persist_noclobber(dest)?;
    }
    Ok(index)
}

// Linux Veyra identities use the age X25519 format.
#[allow(deprecated)]
fn compatible_key() -> Identity {
    Identity::generate()
}

pub fn fingerprint(key: &Identity) -> String {
    use sha2::{Digest, Sha256};
    format!(
        "{:x}",
        Sha256::digest(key.to_public().to_string().as_bytes())
    )[..16]
        .to_owned()
}

pub fn compare(a: &Path, b: &Path) -> Result<bool> {
    ensure!(
        a.canonicalize()? != b.canonicalize()?,
        crate::locale::tr(
            "Choose a separate identity copy",
            "Выберите отдельную копию ключа"
        )
    );
    Ok(identity(a)?.to_public().to_string() == identity(b)?.to_public().to_string())
}
