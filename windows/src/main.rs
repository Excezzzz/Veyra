#![cfg_attr(windows, windows_subsystem = "windows")]
#[cfg(windows)]
mod backup;
#[cfg(windows)]
mod batch;
mod browse;
mod connect;
mod documents;
mod history;
mod locale;
mod motion;
#[cfg(windows)]
mod native;
mod plans;
#[path = "../../src/privacy.rs"]
mod privacy;
#[cfg(windows)]
mod restore;
#[cfg(windows)]
mod sources;
mod store;
#[cfg(windows)]
mod task;
#[cfg(windows)]
mod tray;
#[cfg(windows)]
mod ui;
#[cfg(windows)]
include!("../../src/main.rs");

fn run() -> anyhow::Result<()> {
    let args: Vec<_> = std::env::args_os()
        .skip(1)
        .map(std::path::PathBuf::from)
        .collect();
    match args.as_slice() {
        #[cfg(windows)]
        [op] if op == std::path::Path::new("--enable-autostart") => Ok(tray::set_login(true)?),
        #[cfg(windows)]
        [op] if op == std::path::Path::new("--disable-autostart") => Ok(tray::set_login(false)?),
        [op, key, archive] if op == std::path::Path::new("--verify") => {
            store::scan(archive, &store::identity(key)?, None)?;
            Ok(())
        }
        #[cfg(windows)]
        [op] if op == std::path::Path::new("--migrate-schedule") => native::migrate_schedule(),
        #[cfg(windows)]
        [op] if op == std::path::Path::new("--enable-schedule") => native::configure_background(true),
        #[cfg(windows)]
        [op] if op == std::path::Path::new("--disable-schedule") => native::configure_background(false),
        #[cfg(windows)]
        [op] if op == std::path::Path::new("--scheduled") => native::scheduled(false),
        #[cfg(windows)]
        [op] if op == std::path::Path::new("--background") => native::background_tick(),
        #[cfg(windows)]
        [op, profile, user, adapter, key, folder]
            if op == std::path::Path::new("--backup") || op == std::path::Path::new("--trial") =>
        {
            let job = plans::Job {
                direct: false,
                profile: profile.clone(),
                user: user.to_string_lossy().into(),
                adapter: adapter.to_string_lossy().into(),
                key: key.clone(),
                folder: folder.clone(),
            };
            job.validate()?;
            if op == std::path::Path::new("--trial") {
                return job.trial();
            }
            job.run()?;
            Ok(())
        }
        #[cfg(windows)]
        [op, profile, user, key, folder]
            if op == std::path::Path::new("--backup-direct")
                || op == std::path::Path::new("--trial-direct") =>
        {
            let job = plans::Job {
                direct: true,
                profile: profile.clone(),
                user: user.to_string_lossy().into(),
                adapter: String::new(),
                key: key.clone(),
                folder: folder.clone(),
            };
            job.validate()?;
            if op == std::path::Path::new("--trial-direct") {
                return job.trial();
            }
            job.run()?;
            Ok(())
        }
        #[cfg(windows)]
        [op] if op == std::path::Path::new("--classic") => {
            locale::init();
            ui::open()
        }
        _ => anyhow::bail!("Invalid arguments"),
    }
}
fn main() -> std::process::ExitCode {
    #[cfg(windows)]
    if tray::login_launch() || std::env::args_os().len() == 1
        || (std::env::args_os().len() == 2
            && std::env::args_os().nth(1).is_some_and(|s| {
                s == "--relaunch" || s.to_string_lossy().starts_with("--updated=")
            }))
    {
        native::start();
        return std::process::ExitCode::SUCCESS;
    }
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
