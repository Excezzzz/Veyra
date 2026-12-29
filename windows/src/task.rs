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
    // schtasks' simple minute trigger defaults to AC power only. Use a
    // repeating interactive-user task so laptops can catch up on battery.
    let mut buf = [0u16; 512];
    let n = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
    ensure!(n > 0 && n < buf.len());
    let shell = PathBuf::from(String::from_utf16(&buf[..n])?)
        .join(r"WindowsPowerShell\v1.0\powershell.exe");
    // The script is constant. Pass the executable path as data, never shell source.
    let script = r#"
$ErrorActionPreference='Stop'
$service=New-Object -ComObject Schedule.Service
$service.Connect()
$task=$service.NewTask(0)
$task.Settings.DisallowStartIfOnBatteries=$false
$task.Settings.StopIfGoingOnBatteries=$false
$task.Settings.StartWhenAvailable=$true
$task.Settings.ExecutionTimeLimit='PT3H'
$task.Settings.MultipleInstances=2
$trigger=$task.Triggers.Create(1)
$trigger.StartBoundary=(Get-Date).AddMinutes(1).ToString('yyyy-MM-ddTHH:mm:ss')
$trigger.Repetition.Interval='PT5M'
$action=$task.Actions.Create(0)
$action.Path=$env:VEYRA_TASK_EXE
$action.Arguments='--background'
$user=[System.Security.Principal.WindowsIdentity]::GetCurrent().Name
$service.GetFolder('\').RegisterTaskDefinition($env:VEYRA_TASK_ID,$task,6,$user,$null,3) | Out-Null
"#;
    ensure!(
        Command::new(shell)
            .creation_flags(0x08000000)
            .env("VEYRA_TASK_ID", &id)
            .env("VEYRA_TASK_EXE", std::env::current_exe()?)
            .args([
                "-NoLogo",
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                script
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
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
