#![cfg_attr(windows, windows_subsystem = "windows")]
#[cfg(windows)]
mod backup;
mod browse;
mod connect;
mod documents;
mod history;
mod plans;
#[path = "../../src/privacy.rs"]
mod privacy;
#[cfg(windows)]
mod restore;
#[cfg(windows)]
mod sources;
mod store;
#[cfg(windows)]
mod tray;
#[cfg(windows)]
mod ui;

fn run() -> anyhow::Result<()> {
    let args: Vec<_> = std::env::args_os()
        .skip(1)
        .map(std::path::PathBuf::from)
        .collect();
    match args.as_slice() {
        [op, key, archive] if op == std::path::Path::new("--verify") => {
            store::scan(archive, &store::identity(key)?, None)?;
            Ok(())
        }
        #[cfg(windows)]
        [op] if op == std::path::Path::new("--scheduled") => {
            let mut schedule = plans::Schedule::open()?;
            let mut failed = false;
            for i in 0..schedule.plans.len() {
                if schedule.plans[i].ready(plans::now()) && schedule.execute(i).is_err() {
                    failed = true;
                }
            }
            anyhow::ensure!(!failed, "Scheduled job failed");
            Ok(())
        }
        #[cfg(windows)]
        [op, profile, user, adapter, key, folder] if op == std::path::Path::new("--backup") => {
            plans::Job {
                profile: profile.clone(),
                user: user.to_string_lossy().into(),
                adapter: adapter.to_string_lossy().into(),
                key: key.clone(),
                folder: folder.clone(),
            }
            .run()?;
            Ok(())
        }
        #[cfg(windows)]
        [] => ui::open(),
        _ => anyhow::bail!("Invalid arguments"),
    }
}
fn main() -> std::process::ExitCode {
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            if std::env::args_os().len() == 1 {
                eprintln!("{e}");
            }
            std::process::ExitCode::FAILURE
        }
    }
}
