use std::path::PathBuf;
#[derive(Clone, Default, serde::Serialize, serde::Deserialize, PartialEq)]
pub struct Job {
    #[serde(default)]
    pub direct: bool,
    pub profile: PathBuf,
    pub user: String,
    pub adapter: String,
    pub key: PathBuf,
    pub folder: PathBuf,
}
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Serialize, Deserialize, Clone)]
pub struct Plan {
    pub job: Job,
    #[serde(default)]
    pub keep: usize,
    #[serde(default)]
    pub history: Vec<crate::history::Snapshot>,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub events: Vec<(u64, bool)>,
    #[serde(default)]
    pub hour: Option<u8>,
    pub interval: u64,
    pub due: u64,
    pub last: Option<(u64, bool)>,
    pub latest: Option<PathBuf>,
    pub profile_hash: String,
    pub recipient: String,
}
pub fn next_due(now: u64, days: u64, hour: u8) -> u64 {
    use chrono::TimeZone;
    let fallback = now.saturating_add(days.saturating_mul(86400));
    let Some(date) = chrono::Local
        .timestamp_opt(now as i64, 0)
        .single()
        .and_then(|d| d.date_naive().checked_add_days(chrono::Days::new(days)))
    else {
        return fallback;
    };
    let Some(local) = date.and_hms_opt(hour.into(), 0, 0) else {
        return fallback;
    };
    (0..=3)
        .find_map(|i| {
            chrono::Local
                .from_local_datetime(&(local + chrono::Duration::hours(i)))
                .earliest()
        })
        .map_or(fallback, |v| v.timestamp() as u64)
}
pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
impl Plan {
    pub fn new(job: Job, interval: u64) -> Result<Self> {
        ensure!(
            matches!(interval, 0 | 1 | 3 | 6 | 12 | 24 | 48 | 168),
            crate::locale::tr("Invalid interval", "Неверный интервал")
        );
        ensure!(
            job.profile.metadata()?.len() < 1024 * 1024,
            crate::locale::tr("Profile too large", "Слишком большой профиль")
        );
        let profile_hash = format!("{:x}", Sha256::digest(fs::read(&job.profile)?));
        let recipient = crate::store::identity(&job.key)?.to_public().to_string();
        Ok(Self {
            job,
            keep: 0,
            history: vec![],
            note: String::new(),
            events: vec![],
            hour: None,
            interval,
            due: now() + interval * 3600,
            last: None,
            latest: None,
            profile_hash,
            recipient,
        })
    }
    pub fn ready(&self, time: u64) -> bool {
        self.interval != 0 && time >= self.due
    }
    pub fn record(&mut self, time: u64, output: Option<PathBuf>) {
        self.events.insert(0, (time, output.is_some()));
        self.events.truncate(672);
        self.last = Some((time, output.is_some()));
        if output.is_some() {
            self.latest = output;
        } else if self.interval != 0 {
            // A failed attempt does not consume today's scheduled backup.
            self.due = time.saturating_add(300);
            return;
        }
        self.due = match self.hour {
            Some(hour) if self.interval >= 24 => next_due(time, self.interval / 24, hour),
            _ => time.saturating_add(self.interval.saturating_mul(3600)),
        };
    }
}
pub struct Schedule {
    pub paused: bool,
    _lock: File,
    path: PathBuf,
    pub plans: Vec<Plan>,
}
impl Drop for Schedule {
    fn drop(&mut self) {
        let _ = self._lock.unlock();
    }
}
impl Schedule {
    #[cfg(windows)]
    pub fn open() -> Result<Self> {
        let dir = PathBuf::from(std::env::var_os("LOCALAPPDATA").context(crate::locale::tr(
            "Local app data unavailable",
            "Папка локальных данных недоступна",
        ))?)
        .join("Veyra");
        Self::at(dir)
    }
    fn at(dir: PathBuf) -> Result<Self> {
        fs::create_dir_all(&dir)?;
        let lock = File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(dir.join("schedule.lock"))?;
        lock.try_lock().context(crate::locale::tr(
            "Another Veyra scheduler is running",
            "Другой планировщик Veyra уже запущен",
        ))?;
        let path = dir.join("plans.json");
        let plans: Vec<Plan> = match File::open(&path) {
            Ok(file) => {
                ensure!(
                    file.metadata()?.len() <= 16 * 1024 * 1024,
                    crate::locale::tr("Schedule too large", "Слишком большое расписание")
                );
                serde_json::from_reader(file).context(crate::locale::tr(
                    "Unreadable schedule",
                    "Не удалось прочитать расписание",
                ))?
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => vec![],
            Err(e) => return Err(e.into()),
        };
        ensure!(
            plans.len() <= 128
                && plans
                    .iter()
                    .all(|p| (matches!(p.interval, 0 | 1 | 3 | 6 | 12)
                        || (p.interval <= 365 * 24 && p.interval % 24 == 0))
                        && p.hour.is_none_or(|h| h < 24)
                        && (p.keep == 0 || (2..=365).contains(&p.keep))
                        && p.history
                            .iter()
                            .map(|h| h.stamp)
                            .collect::<std::collections::BTreeSet<_>>()
                            .len()
                            == p.history.len()),
            crate::locale::tr(
                "Invalid plan settings or duplicate history entries",
                "Ошибка настроек плана или повторяющиеся записи истории"
            )
        );
        Ok(Self {
            paused: false,
            _lock: lock,
            path,
            plans,
        })
    }
    pub fn save(&mut self, next: Vec<Plan>) -> Result<()> {
        ensure!(
            next.len() <= 128,
            crate::locale::tr("Maximum 128 plans", "Не более 128 планов")
        );
        let mut tmp = tempfile::NamedTempFile::new_in(self.path.parent().unwrap())?;
        serde_json::to_writer(&mut tmp, &next)?;
        ensure!(
            tmp.as_file().metadata()?.len() <= 16 * 1024 * 1024,
            crate::locale::tr("Schedule too large", "Слишком большое расписание")
        );
        tmp.as_file().sync_all()?;
        tmp.persist(&self.path)?;
        self.plans = next;
        Ok(())
    }
    #[cfg(windows)]
    pub fn execute(&mut self, i: usize) -> Result<PathBuf> {
        let mut plans = self.plans.clone();
        let p = &mut plans[i];
        let result = p.job.collect(Some((&p.profile_hash, &p.recipient)));
        p.record(now(), result.as_ref().ok().cloned());
        let cleanup = match &result {
            Ok(path) => p.remember(path).and_then(|_| p.prune()),
            Err(_) => Ok(()),
        };
        self.paused = true;
        self.save(plans).context(crate::locale::tr(
            "Cannot save result. Schedule paused",
            "Не удалось сохранить результат. Расписание приостановлено",
        ))?;
        self.paused = false;
        cleanup.context(crate::locale::tr(
            "Backup saved but history or cleanup failed",
            "Копия сохранена, но произошла ошибка записи истории или очистки",
        ))?;
        result
    }
}
