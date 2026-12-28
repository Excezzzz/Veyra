//! Per-user Windows Task Scheduler registration. The task only runs in an
//! interactive session and never receives credentials or profile arguments.
use anyhow::{Context, Result, ensure};
use std::{
    fs,
    io::Write,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;

fn tool() -> Result<Command> {
    let mut buf = [0u16; 512];
    let n = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
    ensure!(n > 0 && n < buf.len());
    let mut cmd = Command::new(PathBuf::from(String::from_utf16(&buf[..n])?).join("schtasks.exe"));
    cmd.creation_flags(0x08000000)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    Ok(cmd)
}
fn name(base: &Path) -> Result<String> {
    let path = base.join("task-id");
    if !path.try_exists()? {
        let id = tempfile::Builder::new().rand_bytes(24).tempfile_in(base)?;
        let text = id.path().file_name().unwrap().to_string_lossy();
        let mut tmp = tempfile::NamedTempFile::new_in(base)?;
        tmp.write_all(text.as_bytes())?;
        tmp.as_file().sync_all()?;
        tmp.persist_noclobber(&path)?;
    }
    let id = fs::read_to_string(path)?;
    ensure!(
        id.starts_with(".tmp")
            && id.len() == 28
            && id[4..].bytes().all(|b| b.is_ascii_alphanumeric()),
        "Invalid scheduler ID"
    );
    Ok(format!("Veyra-{}", &id[4..]))
}
fn action() -> Result<String> {
    let exe = std::env::current_exe()?;
    let path = exe.to_str().context("Unsupported executable path")?;
    ensure!(
        !path.contains(['%', '"', '\n', '\r']) && path.encode_utf16().count() < 240,
        "Move Veyra to a shorter permanent path"
    );
    Ok(format!("\"{path}\" --background"))
}
pub fn active(base: &Path) -> bool {
    if !base.join("task-id").is_file() {
        return false;
    }
    (|| -> Result<bool> {
        let id = name(base)?;
        Ok(fs::read_to_string(base.join("enabled"))? == action()?
            && tool()?.args(["/Query", "/TN", &id]).status()?.success())
    })()
    .unwrap_or(false)
}
pub fn configure(base: &Path, on: bool) -> Result<()> {
    let flag = base.join("enabled");
    if !on {
        if flag.try_exists()? {
            fs::remove_file(flag)?;
        }
        if base.join("task-id").try_exists()? {
            let id = name(base)?;
            if tool()?.args(["/Query", "/TN", &id]).status()?.success() {
                ensure!(
                    tool()?
                        .args(["/Delete", "/TN", &id, "/F"])
                        .status()?
                        .success(),
                    "Could not unregister the background task"
                );
            }
        }
        return Ok(());
    }
    let id = name(base)?;
    let cmd = action()?;
    let mut tmp = tempfile::NamedTempFile::new_in(base)?;
    tmp.write_all(cmd.as_bytes())?;
    tmp.as_file().sync_all()?;
    ensure!(
        tool()?
            .args([
                "/Create", "/TN", &id, "/TR", &cmd, "/SC", "MINUTE", "/MO", "5", "/IT", "/RL",
                "LIMITED", "/F"
            ])
            .status()?
            .success(),
        crate::locale::tr(
            "Windows Task Scheduler rejected the task. Check your account permissions.",
            "Планировщик Windows отклонил задачу. Проверьте права учётной записи."
        )
    );
    tmp.persist(flag)?;
    Ok(())
}
pub fn allowed(base: &Path) -> bool {
    fs::read_to_string(base.join("enabled"))
        .ok()
        .zip(action().ok())
        .is_some_and(|(a, b)| a == b)
}
