#[cfg(unix)]
use std::process::Command;
mod archive;
mod update;
mod catalog;
mod media;
#[cfg(unix)]
mod sync;
#[cfg(unix)]
mod tray;
use archive::{CopyInfo, Entry, Result, Session};
#[cfg(windows)]
use native as sync;
#[cfg(windows)]
use native::{backup_job, compare_identity};
use serde_json::Value;
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
};
mod desktop;

// The archive worker owns the decrypted session. The UI never waits on a lock.
type Task<S> = Box<dyn FnOnce(&mut S) + Send>;
type Vault = Queue<VaultState>;
type Catalog = Queue<catalog::Store>;
#[derive(Default)]
struct VaultState {
    session: Option<Session>,
    verified: Option<String>,
}
struct Queue<S> {
    tx: mpsc::SyncSender<Task<S>>,
    pending: Arc<AtomicUsize>,
}
impl<S: Default + Send + 'static> Queue<S> {
    fn start() -> Self {
        let (tx, rx) = mpsc::sync_channel::<Task<S>>(2);
        std::thread::spawn(move || {
            let mut state = S::default();
            for job in rx {
                job(&mut state)
            }
        });
        Self {
            tx,
            pending: Arc::default(),
        }
    }
    async fn run<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut S) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let pending = self.pending.clone();
        pending.fetch_add(1, Ordering::SeqCst);
        if self
            .tx
            .try_send(Box::new(move |state| {
                let result = f(state);
                pending.fetch_sub(1, Ordering::SeqCst);
                let _ = tx.send(result);
            }))
            .is_err()
        {
            self.pending.fetch_sub(1, Ordering::SeqCst);
            return Err("Очередь операций занята".into());
        }
        rx.await.map_err(|_| "Обработчик архива завершился")?
    }
}

async fn worker<T: Send + 'static>(f: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    rx.await.map_err(|_| "Ошибка фоновой операции")?
}
#[cfg(unix)]
fn backup_job(args: &[&str]) -> Result<Value> {
    let out = Command::new(archive::worker_path())
        .args(args)
        // SSH and archive diagnostics may include paths, credentials or remote text.
        .stderr(std::process::Stdio::null())
        .output()
        .map_err(|_| "Недоступен модуль резервного копирования")?;
    if !out.status.success() {
        return Err(match args.first().copied() {
            Some("apply") => "Восстановление не подтверждено. Проверьте состояние контейнеров и копии до восстановления перед повтором.",
            Some("check") => "Проверка не пройдена. Проверьте VPN, профиль, Docker и свободное место.",
            Some("trial") => "Ошибка проверки. Проверьте соединение и доступ к выбранным файлам.",
            Some("move") => "Не удалось перенести копии. Проверьте права и свободное место.",
            Some("schedule" | "retention") => "Не удалось сохранить параметры сервера.",
            _ => "Операция не выполнена. Проверьте ключ, целостность архива и соединение.",
        }
        .into());
    }
    serde_json::from_slice(&out.stdout).map_err(|_| "Ошибка ответа".into())
}
async fn inspect_copy(host: String, date: String) -> Result<Value> {
    worker(move || backup_job(&["inspect", &host, &date])).await
}
async fn info() -> Result<Value> {
    worker(|| backup_job(&["info"])).await
}
async fn rotate(vault: Arc<Vault>, confirm: String) -> Result<Value> {
    if !matches!(confirm.as_str(), "ROTATE" | "СМЕНИТЬ") {
        return Err("Нет подтверждения".into());
    }
    vault
        .run(move |state| {
            if state.session.is_some() {
                return Err("Сначала закройте снимок".into());
            }
            if !sync::online() {
                return Err("Нет соединения VPN".into());
            }
            backup_job(&["rotate"])
        })
        .await
}
async fn lock(state: Arc<Vault>) -> Result<()> {
    state
        .run(|s| {
            *s = VaultState::default();
            Ok(())
        })
        .await
}
async fn file(
    vault: Arc<Vault>,
    index: usize,
    save: bool,
    page: Option<u32>,
    language: Option<String>,
    media_enabled: bool,
) -> Result<media::View> {
    vault
        .run(move |state| {
            let data = state.session.as_ref().ok_or("Архив закрыт")?;
            let entry = data.files.get(index).ok_or("Файл не найден")?;
            if save {
                let name = Path::new(&entry.name)
                    .file_name()
                    .ok_or("Нет имени файла")?
                    .to_string_lossy();
                if let Some(path) = rfd::FileDialog::new()
                    .set_title(if language.as_deref() == Some("ru") {
                        "Сохранить без шифрования"
                    } else {
                        "Save unencrypted"
                    })
                    .set_file_name(name)
                    .save_file()
                {
                    data.export(entry, &path)?;
                    return Ok((Value::from("Сохранено без шифрования с правами 0600"), None));
                }
                return Ok((Value::from(""), None));
            }
            media::preview(data, entry, page.unwrap_or_default(), media_enabled)
        })
        .await
}
async fn restore(
    vault: Arc<Vault>,
    service: String,
    apply: bool,
    confirm: String,
) -> Result<Value> {
    vault
        .run(move |state| {
            let data = state.session.as_ref().ok_or("Архив закрыт")?;
            if !sync::online() {
                return Err("Нет соединения VPN".into());
            }
            if !data.unchanged() || (apply && confirm != data.info.host) {
                return Err("Проверьте архив и имя сервера".into());
            }
            let verified = state.verified.take();
            if apply && verified.as_ref() != Some(&service) {
                return Err("Сначала проверьте выбранный сервис".into());
            }
            let result = backup_job(&[
                if apply { "apply" } else { "check" },
                &data.info.host,
                &data.info.date,
                &service,
                &data.revision(),
            ])?;
            if !apply {
                state.verified = Some(service);
            }
            Ok(result)
        })
        .await
}
async fn background(mode: String) -> Result<Value> {
    worker(move || sync::request(&mode)).await
}
async fn move_storage() -> Result<Value> {
    worker(|| {
        let Some(dir) = rfd::FileDialog::new()
            .set_title("Select an empty backup folder")
            .pick_folder()
        else {
            return Ok(Value::Null);
        };
        backup_job(&["move", dir.to_str().ok_or("Invalid folder name")?])
    })
    .await
}
#[cfg(unix)]
fn focus_niri(pid: Option<u32>) {
    if std::env::var_os("NIRI_SOCKET").is_some() {
        if let Ok(out) = Command::new("/usr/bin/niri")
            .args(["msg", "-j", "windows"])
            .output()
            && let Ok(windows) = serde_json::from_slice::<Vec<Value>>(&out.stdout)
            && let Some(id) = windows
                .iter()
                .find(|w| w["app_id"] == "statusnik-vault" && pid.is_none_or(|p| w["pid"] == p))
                .and_then(|w| w["id"].as_u64())
        {
            let _ = Command::new("/usr/bin/niri")
                .args(["msg", "action", "focus-window", "--id", &id.to_string()])
                .status();
        }
    }
}
#[cfg(unix)]
fn main() {
    unsafe {
        libc::umask(0o077);
    }
    if let Some(arg) = std::env::args_os().nth(1)
        && (arg == "--enable-autostart" || arg == "--disable-autostart")
    {
        if let Err(e) = tray::set_login(arg == "--enable-autostart") {
            eprintln!("{e}");
            std::process::exit(1);
        }
        return;
    }
    let folder = archive::home().join(".config/statusnik-backup");
    std::fs::create_dir_all(&folder).expect("Veyra config folder");
    if update::startup() {
        return;
    }
    let instance = std::fs::File::options()
        .append(true)
        .create(true)
        .open(folder.join("window.lock"))
        .expect("Veyra lock");
    if instance.try_lock().is_err() {
        if !tray::login_launch() && !tray::activate() {
            focus_niri(None);
        }
        return;
    }
    desktop::run();
}

// Compare public recipients only. Neither identity path is passed in argv.
#[cfg(unix)]
fn compare_identity(path: &Path) -> Result<bool> {
    use std::{
        fs::File,
        os::unix::fs::{MetadataExt, OpenOptionsExt},
        process::Stdio,
    };
    let home = archive::home();
    let read = |path: &Path| -> Result<_> {
        let file = File::options()
            .read(true)
            .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
            .open(path)
            .map_err(|_| "Cannot open identity")?;
        let m = file.metadata().map_err(|_| "Invalid identity")?;
        if !m.is_file() || m.len() > 8192 {
            return Err("Expected a small regular identity file".into());
        }
        let result = Command::new(archive::age_tool("age-keygen"))
            .arg("-y")
            .stdin(file)
            .stderr(Stdio::null())
            .output()
            .map_err(|_| "age-keygen unavailable")?;
        if !result.status.success()
            || !result.stdout.starts_with(b"age1")
            || result
                .stdout
                .split(|b| *b == b'\n')
                .filter(|l| !l.is_empty())
                .count()
                != 1
        {
            return Err("Expected one age identity".into());
        }
        Ok((m.dev(), m.ino(), result.stdout))
    };
    let a = read(&home.join(".config/statusnik-backup/identity"))?;
    let b = read(path)?;
    if (a.0, a.1) == (b.0, b.1) {
        return Err("Choose a separate copy / Выберите отдельную копию".into());
    }
    Ok(a.2 == b.2)
}
