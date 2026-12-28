use std::sync::atomic::{AtomicBool, Ordering};
pub static RUSSIAN: AtomicBool = AtomicBool::new(false);

pub fn russian() -> bool {
    RUSSIAN.load(Ordering::Relaxed)
}
pub fn tr(en: &'static str, ru: &'static str) -> &'static str {
    if russian() { ru } else { en }
}

#[cfg(windows)]
fn preference() -> Option<std::path::PathBuf> {
    Some(std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("Veyra/language"))
}
#[cfg(windows)]
pub fn init() {
    let ru = match preference()
        .and_then(|path| std::fs::read(path).ok())
        .as_deref()
    {
        Some(b"ru") => true,
        Some(b"en") => false,
        _ => unsafe {
            windows_sys::Win32::Globalization::GetUserDefaultUILanguage() & 0x3ff == 0x19
        },
    };
    RUSSIAN.store(ru, Ordering::Relaxed);
}
#[cfg(windows)]
pub fn toggle() -> anyhow::Result<()> {
    use std::io::Write;
    let path = preference().ok_or_else(|| anyhow::anyhow!("LOCALAPPDATA"))?;
    let ru = !russian();
    let mut tmp = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
    tmp.write_all(if ru { b"ru" } else { b"en" })?;
    tmp.persist(path)?;
    RUSSIAN.store(ru, Ordering::Relaxed);
    Ok(())
}
