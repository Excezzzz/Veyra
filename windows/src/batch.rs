use crate::{
    connect::{self, Setup},
    locale::tr,
    plans::Job,
};
use anyhow::{Result, ensure};
use eframe::egui;
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    thread,
};

const PARALLEL: usize = 4;

fn reserved(alias: &str) -> bool {
    let upper = alias
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_uppercase();
    matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || matches!(
            upper.as_bytes(),
            [b'C', b'O', b'M', b'1'..=b'9'] | [b'L', b'P', b'T', b'1'..=b'9']
        )
}

fn nodes(input: &str, template: &Setup, dir: &Path) -> Result<Vec<(Setup, PathBuf)>> {
    let mut names = HashSet::new();
    let mut endpoints = HashSet::new();
    let mut out = Vec::new();
    for (i, line) in input.lines().enumerate() {
        let mut fields = line.split_whitespace();
        let Some(alias) = fields.next() else { continue };
        let row = format!("{} {}", tr("Line", "Строка"), i + 1);
        ensure!(
            out.len() < 16,
            "{}",
            tr("Maximum 16 nodes", "Не более 16 узлов")
        );
        let address = fields.next().unwrap_or_default();
        ensure!(
            !address.is_empty() && fields.next().is_none(),
            "{row} · {}",
            tr("Expected name and IPv4[:port]", "Укажите имя и IPv4[:порт]")
        );
        ensure!(
            connect::name(alias)
                && !alias.ends_with('.')
                && !reserved(alias)
                && names.insert(alias.to_ascii_lowercase()),
            "{row} · {}",
            tr(
                "Invalid or duplicate profile name",
                "Недопустимое или повторное имя профиля"
            )
        );
        let setup = Setup {
            alias: alias.into(),
            address: address.into(),
            ..template.clone()
        };
        let endpoint = setup.endpoint().map_err(|_| {
            anyhow::anyhow!(
                "{row} · {}",
                tr("Invalid IPv4 or port", "Неверный IPv4 или порт")
            )
        })?;
        ensure!(
            endpoints.insert(endpoint),
            "{row} · {}",
            tr("Duplicate SSH endpoint", "Адрес SSH повторяется")
        );
        setup.profile().map_err(|_| {
            anyhow::anyhow!(
                "{}",
                tr(
                    "Check the shared source paths above",
                    "Проверьте общие пути источников выше"
                )
            )
        })?;
        let profile = dir.join(format!("{alias}.json"));
        ensure!(
            !profile.try_exists()? && !profile.with_extension("sources-pending").try_exists()?,
            "{row} · {}",
            tr(
                "Profile or pending update already exists",
                "Профиль или незавершённое обновление уже существует"
            )
        );
        out.push((setup, profile));
    }
    ensure!(
        out.len() >= 2,
        "{}",
        tr("Enter at least two nodes", "Введите хотя бы два узла")
    );
    Ok(out)
}

#[derive(PartialEq)]
struct Review {
    job: Job,
    setup: Setup,
    worker: PathBuf,
    nodes: Vec<(Setup, PathBuf)>,
}

enum State {
    Queued,
    Installing,
    Testing,
    Verified,
    InstallFailed(String),
    TrialFailed(String),
    Interrupted,
}

impl State {
    fn label(&self) -> String {
        match self {
            Self::Queued => tr("Queued", "В очереди").into(),
            Self::Installing => tr("Installing…", "Установка…").into(),
            Self::Testing => tr("Testing…", "Проверка…").into(),
            Self::Verified => tr("Trial passed", "Проверка пройдена").into(),
            Self::InstallFailed(e) => format!(
                "{} · {e}",
                tr("Install unconfirmed", "Установка не подтверждена")
            ),
            Self::TrialFailed(e) => format!(
                "{} · {e}",
                tr("Installed, trial failed", "Установлено, ошибка проверки")
            ),
            Self::Interrupted => tr("Interrupted, check node", "Прервано, проверьте узел").into(),
        }
    }
}

struct Row {
    setup: Setup,
    job: Job,
    state: Mutex<State>,
}

impl Row {
    fn update(&self, state: State, ctx: &egui::Context) {
        *self.state.lock().unwrap() = state;
        ctx.request_repaint();
    }

    fn deploy(&self, worker: &Path, ctx: &egui::Context) -> State {
        self.update(State::Installing, ctx);
        if let Err(e) = self.job.install(&self.setup, worker) {
            return State::InstallFailed(e.to_string());
        }
        self.update(State::Testing, ctx);
        match self.job.trial() {
            Ok(()) => State::Verified,
            Err(e) => State::TrialFailed(e.to_string()),
        }
    }
}

#[derive(Default)]
pub struct Panel {
    input: String,
    dir: PathBuf,
    review: Option<Review>,
    error: Option<String>,
    rows: Arc<Vec<Row>>,
    workers: Vec<thread::JoinHandle<()>>,
}

impl Panel {
    pub fn busy(&self) -> bool {
        self.workers.iter().any(|w| !w.is_finished())
    }

    fn start(&mut self, review: Review, ctx: &egui::Context) {
        self.rows = Arc::new(
            review
                .nodes
                .into_iter()
                .map(|(setup, profile)| Row {
                    setup,
                    job: Job {
                        profile,
                        ..review.job.clone()
                    },
                    state: Mutex::new(State::Queued),
                })
                .collect(),
        );
        self.workers.clear();
        let next = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        for _ in 0..PARALLEL.min(self.rows.len()) {
            let rows = self.rows.clone();
            let next = next.clone();
            let ctx = ctx.clone();
            let worker = review.worker.clone();
            match thread::Builder::new().spawn(move || {
                while let Some(row) =
                    rows.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
                {
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        row.deploy(&worker, &ctx)
                    }))
                    .unwrap_or(State::Interrupted);
                    row.update(result, &ctx);
                }
            }) {
                Ok(handle) => self.workers.push(handle),
                Err(e) if self.workers.is_empty() => {
                    self.error = Some(e.to_string());
                    self.rows = Arc::default();
                    break;
                }
                Err(_) => break,
            }
        }
    }

    pub fn show(&mut self, ui: &mut egui::Ui, job: &Job, setup: &Setup, worker: &Path) {
        let busy = self.busy();
        if busy {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(250));
        }
        ui.separator();
        ui.collapsing(tr("Install on 2–16 nodes", "Установить на 2–16 узлов"), |ui| {
            if !self.rows.is_empty() {
                ui.strong(tr("Last batch", "Последняя группа"));
                for row in self.rows.iter() {
                    let state = row.state.lock().unwrap().label();
                    ui.label(format!("{} · {} · {state}", row.setup.alias, row.setup.address))
                        .on_hover_text(row.job.profile.display().to_string());
                }
            }
            if busy { return; }
            ui.label(tr("Only listed nodes will be used. One name and IPv4[:port] per line. All share the sources and settings above.", "Только узлы из списка. В каждой строке имя и IPv4[:порт]. Источники и настройки выше общие для всех."));
            let mut changed = ui.add(egui::TextEdit::multiline(&mut self.input)
                .desired_rows(4).desired_width(f32::INFINITY)
                .hint_text("alpha 192.0.2.1\nbeta 192.0.2.2:2222")).changed();
            ui.horizontal_wrapped(|ui| {
                if ui.button(tr("Profile folder…", "Папка профилей…")).clicked()
                    && let Some(dir) = rfd::FileDialog::new().pick_folder() {
                    self.dir = dir;
                    changed = true;
                }
                ui.label(self.dir.display().to_string());
            });
            if changed || self.review.as_ref().is_some_and(|r| r.job != *job || r.setup != *setup || r.worker != worker) {
                self.review = None;
                self.error = None;
            }
            if self.review.is_none() && ui.button(tr("Review batch", "Проверить список")).clicked() {
                let check = || -> Result<Review> {
                    ensure!(self.dir.is_dir(), "{}", tr("Choose a profile folder", "Выберите папку профилей"));
                    ensure!(connect::name(&job.user) && (job.direct || !job.adapter.trim().is_empty()), "{}", tr("Check SSH user and VPN adapter", "Проверьте пользователя SSH и адаптер VPN"));
                    ensure!(job.folder.is_dir() && job.key.is_file(), "{}", tr("Choose backup folder and key", "Выберите папку копий и ключ"));
                    ensure!(!connect::WORKER.is_empty() || worker.is_file(), "{}", tr("Choose Linux worker", "Выберите модуль Linux"));
                    Ok(Review { job: job.clone(), setup: setup.clone(), worker: worker.into(), nodes: nodes(&self.input, setup, &self.dir)? })
                };
                match check() {
                    Ok(r) => { self.review = Some(r); self.error = None; }
                    Err(e) => self.error = Some(e.to_string()),
                }
            }
            if let Some(r) = &self.review {
                let route = if job.direct { tr("Direct SSH without VPN", "Прямой SSH без VPN") } else { &job.adapter };
                let runtime = if setup.native { "bubblewrap" } else { "Docker" };
                ui.strong(format!("{route} · {runtime} · {}", job.user));
                for (s, path) in &r.nodes {
                    ui.label(format!("{} → {}", s.address, path.file_name().unwrap().to_string_lossy()));
                }
                ui.label(tr("Confirm you verified every SSH host key and shared source path. Install the Linux worker and test a temporary backup on each node, up to four at once.", "Подтвердите проверку ключей SSH всех серверов и общих путей. На каждом узле будет установлен модуль Linux и проверена временная копия, до четырёх узлов одновременно."));
                if ui.button(format!("{} ({})", tr("Confirm install and test", "Подтвердить установку и проверку"), r.nodes.len())).clicked() {
                    let review = self.review.take().unwrap();
                    match nodes(&self.input, setup, &self.dir) {
                        Ok(_) => self.start(review, ui.ctx()),
                        Err(e) => self.error = Some(e.to_string()),
                    }
                }
            }
            if let Some(error) = &self.error {
                ui.colored_label(ui.visuals().error_fg_color, error);
            }
        });
    }
}
