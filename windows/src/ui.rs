use crate::{
    browse::{self, Content, Preview, View},
    plans::{self, Job, Plan, Schedule},
    store,
};
use anyhow::Result;
use eframe::egui::{self, Color32, RichText, Ui};
use rfd::FileDialog;
use std::{path::PathBuf, sync::mpsc, time::Instant};

fn format_size(n: u64) -> String {
    if n < 1024 {
        format!("{n} B")
    } else if n < 1048576 {
        format!("{:.1} KiB", n as f64 / 1024.)
    } else {
        if n >= 1 << 30 {
            format!("{:.2} GiB", n as f64 / 1073741824.)
        } else {
            format!("{:.1} MiB", n as f64 / 1048576.)
        }
    }
}
enum Done {
    Rekey(Schedule, Result<Job>),
    Installed(Job, Result<()>),
    Trial,
    View(View),
    Scheduled(Schedule, Result<PathBuf>),
    Loaded(PathBuf, store::Index),
    Exported,
    Compared(bool),
    Checked(usize, usize),
    Created(PathBuf),
}
struct App {
    restore: crate::restore::Panel,
    sources: crate::sources::Panel,
    keep: usize,
    note: String,
    rotation: Option<usize>,
    replacement: PathBuf,
    destination: PathBuf,
    offline: bool,
    fresh: bool,
    setup: crate::connect::Setup,
    worker: PathBuf,
    confirm: bool,
    schedule: Option<Schedule>,
    paused: bool,
    interval: u64,
    address: String,
    directory: String,
    rows: browse::Rows,
    filter: String,
    preview: Option<Preview>,
    texture: Option<egui::TextureHandle>,
    job: Job,
    archive: PathBuf,
    files: Vec<(String, u64)>,
    search: String,
    notice: String,
    task: Option<mpsc::Receiver<Result<Done>>>,
    fingerprint: Option<String>,
    progress: Option<mpsc::Receiver<(usize, bool)>>,
    checks: Vec<(String, Option<bool>)>,
    tab: usize,
    start: Instant,
    speed: f32,
    dark: Option<bool>,
    indicator: Option<(egui::Rect, egui::Rect, Instant)>,
    current: Option<egui::Rect>,
    query: Option<String>,
    matches: Vec<usize>,
    removing: Option<usize>,
}
fn preferences() -> Option<PathBuf> {
    Some(
        PathBuf::from(std::env::var_os("LOCALAPPDATA")?)
            .join("Veyra")
            .join("appearance.json"),
    )
}
impl Default for App {
    fn default() -> Self {
        let schedule = Schedule::open();
        let (speed, dark) = preferences()
            .and_then(|path| std::fs::File::open(path).ok())
            .and_then(|f| {
                use std::io::Read;
                serde_json::from_reader::<_, (f32, Option<bool>)>(f.take(512)).ok()
            })
            .filter(|(s, _)| (0.0..=2.0).contains(s))
            .unwrap_or((1., None));
        let notice = schedule
            .as_ref()
            .err()
            .map(|e| format!("Schedule unavailable · {e}"))
            .unwrap_or_default();
        Self {
            restore: Default::default(),
            sources: Default::default(),
            keep: 0,
            note: String::new(),
            rotation: None,
            replacement: Default::default(),
            destination: Default::default(),
            offline: false,
            fresh: false,
            setup: Default::default(),
            worker: Default::default(),
            confirm: false,
            schedule: schedule.ok(),
            paused: false,
            interval: 0,
            address: "/".into(),
            directory: String::new(),
            rows: vec![],
            filter: String::new(),
            preview: None,
            texture: None,
            job: Job::default(),
            archive: PathBuf::new(),
            files: vec![],
            search: String::new(),
            notice,
            task: None,
            fingerprint: None,
            progress: None,
            checks: vec![],
            tab: 7,
            start: Instant::now(),
            speed,
            dark,
            indicator: None,
            current: None,
            query: None,
            matches: vec![],
            removing: None,
        }
    }
}
fn choice(
    ui: &mut Ui,
    label: &str,
    path: &mut PathBuf,
    pick: impl FnOnce() -> Option<PathBuf>,
) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        if ui
            .add_sized([168., 32.], egui::Button::new(label))
            .clicked()
        {
            if let Some(p) = pick() {
                *path = p;
                changed = true
            }
        }
        ui.add(
            egui::Label::new(if path.as_os_str().is_empty() {
                "Not selected".into()
            } else {
                path.display().to_string()
            })
            .truncate(),
        )
        .on_hover_text(path.display().to_string());
    });
    changed
}
impl App {
    fn overview(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.heading("Backup overview");
            if ui.button("Connect server").clicked() {
                self.load_job(Job::default());
                self.fresh = true;
                self.switch(1);
            }
            if ui.button("Open snapshot").clicked() {
                self.switch(0);
            }
        });
        let Some(s) = &self.schedule else { return };
        if s.plans.is_empty() {
            ui.add_space(28.);
            ui.heading("Start with a recovery key");
            ui.label("Choose or create an age identity, connect a server and save a plan.");
            if ui.button("Open Keys").clicked() {
                self.switch(2);
            }
            return;
        }
        let total = s
            .plans
            .iter()
            .flat_map(|p| &p.history)
            .fold(0u64, |sum, h| sum.saturating_add(h.size));
        let failures = s
            .plans
            .iter()
            .filter(|p| matches!(p.last, Some((_, false))))
            .count();
        let elapsed = if self.speed > 0. {
            self.start.elapsed().as_secs_f32() * self.speed
        } else {
            1.
        };
        let fraction = 1. - (1. - (elapsed / 0.4).min(1.)).powi(3);
        ui.label(format!(
            "{} plans    ·    {} tracked    ·    {} failed last runs",
            s.plans.len(),
            format_size((total as f64 * fraction as f64) as u64),
            failures
        ));
        ui.weak(
            "Last 28 days in UTC   ·   Filled squares mark successful runs. Red marks failures.",
        );
        let now = plans::now();
        let mut action = None;
        egui::ScrollArea::vertical().show(ui, |ui| {
            for (i, p) in s.plans.iter().enumerate() {
                ui.scope(|ui| {
                    self.reveal_row(ui, i);
                    ui.separator();
                    ui.horizontal_wrapped(|ui| {
                        ui.strong(
                            p.job
                                .profile
                                .file_stem()
                                .unwrap_or_default()
                                .to_string_lossy(),
                        );
                        ui.weak(&p.note);
                        if ui.button("Manage").clicked() {
                            action = Some((i, None));
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 3.;
                        let side = ((ui.available_width() - 84.) / 28.).clamp(6., 15.);
                        for j in 0..28 {
                            let day = (now / 86400).saturating_sub(27 - j);
                            let result = p.events.iter().find(|e| e.0 / 86400 == day).map(|e| e.1);
                            let (r, response) = ui
                                .allocate_exact_size(egui::vec2(side, side), egui::Sense::hover());
                            let color = match result {
                                Some(true) => ui.visuals().text_color(),
                                Some(false) => Color32::from_rgb(207, 75, 70),
                                None => ui.visuals().widgets.noninteractive.bg_stroke.color,
                            };
                            let f = ((elapsed - j as f32 * 0.009) / 0.14).clamp(0., 1.);
                            ui.painter().rect_filled(
                                r.shrink(side * 0.32 * (1. - f).powi(2)),
                                3.,
                                color.gamma_multiply(f),
                            );
                            response.on_hover_text(format!(
                                "{} days ago · {}",
                                27 - j,
                                match result {
                                    Some(true) => "Verified",
                                    Some(false) => "Failed",
                                    None => "No run",
                                }
                            ));
                        }
                    });
                    egui::CollapsingHeader::new("Recent runs")
                        .id_salt(("runs", i))
                        .show(ui, |ui| {
                            for (stamp, ok) in p.events.iter().take(20) {
                                ui.label(format!(
                                    "{} min ago    ·    {}",
                                    now.saturating_sub(*stamp) / 60,
                                    if *ok { "Verified" } else { "Failed" }
                                ));
                            }
                        });
                    if elapsed < 0.41 {
                        ui.ctx().request_repaint();
                    }
                    egui::CollapsingHeader::new(format!("Snapshot history ({})", p.history.len()))
                        .id_salt(i)
                        .show(ui, |ui| {
                            for h in &p.history {
                                if let Ok(path) = h.path(p) {
                                    ui.horizontal(|ui| {
                                        if ui.button("Open").clicked() {
                                            action = Some((i, Some(path.clone())));
                                        }
                                        ui.label(format_size(h.size));
                                        ui.add(
                                            egui::Label::new(
                                                path.file_name()
                                                    .unwrap_or_default()
                                                    .to_string_lossy(),
                                            )
                                            .truncate(),
                                        );
                                    });
                                }
                            }
                        });
                });
            }
        });
        if let Some((i, path)) = action {
            let p = s.plans[i].clone();
            self.edit_plan(p);
            if let Some(path) = path {
                self.archive = path;
                self.switch(0);
            }
        }
    }
    fn edit_plan(&mut self, p: Plan) {
        self.load_job(p.job);
        self.interval = p.interval;
        self.keep = p.keep;
        self.note = p.note;
        self.switch(1);
    }
    fn rotate_panel(&mut self, ui: &mut Ui) {
        let Some(s) = &self.schedule else { return };
        let mut start = None;
        egui::CollapsingHeader::new("Change a plan’s recovery key").show(ui,|ui|{
            ui.label("Re-encrypt tracked snapshots into an empty folder. The plan switches only after verification. Keep the old key for originals and untracked backups.");
            for (i,p) in s.plans.iter().enumerate(){
                let name=p.job.profile.file_stem().unwrap_or_default().to_string_lossy();
                if ui.selectable_label(self.rotation==Some(i),format!("{name} · {} tracked",p.history.len())).clicked(){self.rotation=Some(i);self.replacement.clear();self.destination.clear();self.offline=false;}
            }
            if let Some(i)=self.rotation && let Some(p)=s.plans.get(i){
                if choice(ui,"New age identity",&mut self.replacement,||FileDialog::new().pick_file()){self.offline=false;}
                choice(ui,"Empty folder",&mut self.destination,||FileDialog::new().pick_folder());
                ui.checkbox(&mut self.offline,"I saved a separate copy of the replacement key");
                if ui.add_enabled(self.offline&&!p.history.is_empty()&&!self.replacement.as_os_str().is_empty()&&!self.destination.as_os_str().is_empty(),egui::Button::new("Re-encrypt and switch plan")).clicked(){start=Some(i);}
            }
        });
        if let Some(i) = start {
            let mut s = self.schedule.take().unwrap();
            let key = self.replacement.clone();
            let dir = self.destination.clone();
            self.rotation = None;
            self.start(ui.ctx(), "Re-encrypting and verifying…", move || {
                let result = (|| -> Result<Job> {
                    let mut next = s.plans.clone();
                    next[i] = next[i].rekey(&key, &dir)?;
                    let job = next[i].job.clone();
                    s.save(next)?;
                    Ok(job)
                })();
                Ok(Done::Rekey(s, result))
            });
        }
    }

    fn theme(&mut self, ctx: &egui::Context) {
        let dark = *self
            .dark
            .get_or_insert_with(|| ctx.style().visuals.dark_mode);
        let duration = if self.speed > 0. {
            0.21 / self.speed
        } else {
            0.
        };
        let t = ctx.animate_value_with_time("theme".into(), if dark { 1. } else { 0. }, duration);
        let mix =
            |a: u8, b: u8| Color32::from_gray((a as f32 + (b as f32 - a as f32) * t).round() as u8);
        let bg = mix(255, 21);
        let line = mix(191, 81);
        let ink = mix(31, 237);
        let mut v = if dark {
            egui::Visuals::dark()
        } else {
            egui::Visuals::light()
        };
        v.panel_fill = bg;
        v.window_fill = bg;
        v.extreme_bg_color = bg;
        v.widgets.noninteractive.fg_stroke.color = ink;
        v.widgets.noninteractive.bg_stroke = egui::Stroke::new(1_f32, mix(221, 55));
        for (w, fill, stroke) in [
            (&mut v.widgets.inactive, bg, line),
            (&mut v.widgets.hovered, mix(246, 35), mix(92, 173)),
            (&mut v.widgets.active, mix(235, 46), ink),
            (&mut v.widgets.open, mix(246, 35), line),
        ] {
            w.expansion = 0.;
            w.corner_radius = 6.into();
            w.weak_bg_fill = fill;
            w.bg_fill = fill;
            w.bg_stroke = egui::Stroke::new(1_f32, stroke);
            w.fg_stroke.color = ink;
        }
        v.widgets.inactive.bg_fill = line;
        ctx.set_visuals(v);
    }

    fn navigation(&mut self, ui: &mut Ui) {
        let mut tabs = [egui::Rect::NOTHING; 8];
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = if ui.available_width() < 750. {
                10.
            } else {
                18.
            };
            for (i, title) in [
                (7, "Overview"),
                (4, "Plans"),
                (1, "Server"),
                (3, "Files"),
                (5, "Sources"),
                (0, "Snapshots"),
                (6, "Restore"),
                (2, "Keys"),
            ] {
                let text = RichText::new(title).size(if ui.max_rect().width() < 750. {
                    14.
                } else {
                    16.
                });
                let text = if self.tab == i {
                    text.strong()
                } else {
                    text.weak()
                };
                let b = ui.add_enabled(
                    self.task.is_none() && !self.restore.busy() && !self.sources.busy(),
                    egui::Button::new(text).frame(false),
                );
                if b.clicked() && self.tab != i {
                    self.switch(i);
                }
                tabs[i] = b.rect;
            }
        });
        let active = tabs[self.tab];
        let now = Instant::now();
        let slider = self.indicator.get_or_insert((active, active, now));
        if slider.1 != active {
            slider.0 = self.current.unwrap_or(active);
            slider.1 = active;
            slider.2 = now;
        }
        let t = if self.speed == 0. {
            1.
        } else {
            (slider.2.elapsed().as_secs_f32() * self.speed / 0.235).min(1.)
        };
        let edge = |a: f32, b: f32, leading: bool| {
            let p = if leading {
                (t / 0.88).min(1.)
            } else {
                ((t - 0.09) / 0.91).max(0.)
            };
            a + (b - a) * (1. - (1. - p).powi(3))
        };
        let rightward = slider.0.center().x < active.center().x;
        let mut rect = active;
        rect.min.x = edge(slider.0.min.x, active.min.x, !rightward);
        rect.max.x = edge(slider.0.max.x, active.max.x, rightward);
        self.current = Some(rect);
        if t < 1. {
            ui.ctx().request_repaint();
        }
        let y = active.bottom() + 6.;
        ui.painter().hline(
            ui.min_rect().left()..=ui.max_rect().right(),
            y,
            ui.visuals().widgets.noninteractive.bg_stroke,
        );
        ui.painter().hline(
            rect.left()..=rect.right(),
            y,
            (2., ui.visuals().text_color()),
        );
        ui.add_space(16.);
    }

    fn open_path(&mut self, ctx: &egui::Context, path: String) {
        let job = self.job.clone();
        let setup = self.fresh.then(|| self.setup.clone());
        self.start(ctx, "Reading over VPN…", move || {
            Ok(Done::View(job.browse(path, setup)?))
        });
    }
    fn remote(&mut self, ui: &mut Ui) {
        if !self.fresh && self.job.profile.as_os_str().is_empty() {
            ui.heading("Browse a Linux server");
            ui.label("Choose a profile, SSH user and VPN adapter under Server first.");
            if ui.button("Set up connection").clicked() {
                self.switch(1);
            }
            return;
        }
        let mut open = None;
        let mut toggle = None;
        ui.horizontal(|ui| {
            if self.fresh {
                ui.strong(&self.setup.address);
            } else {
                ui.strong(
                    self.job
                        .profile
                        .file_stem()
                        .unwrap_or_default()
                        .to_string_lossy(),
                );
            }
            ui.weak(format!("{}   ·   {}", self.job.user, self.job.adapter));
            if ui
                .button(if self.fresh {
                    format!("Review ({})", self.setup.paths.len())
                } else {
                    "Connection".into()
                })
                .clicked()
            {
                self.switch(1);
            }
        });
        ui.horizontal(|ui| {
            if ui
                .add_enabled(
                    self.directory != "/" && !self.directory.is_empty(),
                    egui::Button::new("Up"),
                )
                .clicked()
            {
                open = Some(
                    self.directory
                        .rsplit_once('/')
                        .map(|(p, _)| if p.is_empty() { "/" } else { p })
                        .unwrap_or("/")
                        .to_string(),
                );
            }
            let edit = ui.add(
                egui::TextEdit::singleline(&mut self.address)
                    .desired_width((ui.available_width() - 100.).max(60.))
                    .hint_text("/var/log"),
            );
            if ui.button("Open").clicked()
                || (edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)))
            {
                open = Some(self.address.clone());
            }
        });
        if !self.directory.is_empty() {
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.filter).hint_text("Filter this folder"),
                );
                ui.weak(format!("{} entries", self.rows.len()));
                ui.add(egui::Label::new(&self.directory).truncate())
                    .on_hover_text(&self.directory);
            });
            ui.separator();
            let query = self.filter.to_lowercase();
            let visible: Vec<_> = self
                .rows
                .iter()
                .filter(|(n, _, _)| query.is_empty() || n.to_lowercase().contains(&query))
                .collect();
            egui::ScrollArea::vertical()
                .id_salt(("remote", &self.directory, &self.filter))
                .show_rows(ui, 28., visible.len(), |ui, range| {
                    for (offset, i) in range.enumerate() {
                        let (name, dir, size) = visible[i];
                        let path = format!("{}/{}", self.directory.trim_end_matches('/'), name);
                        ui.horizontal(|ui| {
                            self.reveal_row(ui, offset);
                            ui.add_sized(
                                [85., 28.],
                                egui::Label::new(if *dir {
                                    "Folder".into()
                                } else {
                                    format_size(*size)
                                }),
                            );
                            if self.fresh {
                                let mut checked = self.setup.paths.contains(&path);
                                if ui
                                    .checkbox(&mut checked, "")
                                    .on_hover_text("Include in backup")
                                    .changed()
                                {
                                    toggle = Some(path.clone());
                                }
                            }
                            if ui
                                .add_sized(
                                    [(ui.available_width() - 90.).max(60.), 28.],
                                    egui::Label::new(name)
                                        .halign(egui::Align::LEFT)
                                        .truncate()
                                        .sense(egui::Sense::click()),
                                )
                                .on_hover_text(&path)
                                .clicked()
                            {
                                open = Some(path.clone());
                            }
                            if ui.small_button("Copy path").clicked() {
                                ui.ctx().copy_text(path);
                            }
                        });
                    }
                });
        } else {
            ui.weak("Enter a file or folder path. Only regular files and directories are shown.");
        }
        if let Some(path) = toggle {
            self.confirm = false;
            if let Some(i) = self.setup.paths.iter().position(|p| p == &path) {
                self.setup.paths.remove(i);
            } else {
                self.setup.paths.push(path);
            }
        }
        if let Some(path) = open {
            self.open_path(ui.ctx(), path);
        }
    }
    fn preview_panel(&mut self, ui: &mut Ui) {
        let Some(p) = &mut self.preview else { return };
        let close = ui
            .horizontal(|ui| {
                let close = ui.button("Back").clicked()
                    || ui.input(|i| {
                        i.key_pressed(egui::Key::Escape)
                            || i.pointer.button_clicked(egui::PointerButton::Extra1)
                    });
                ui.add(egui::Label::new(&p.name).truncate())
                    .on_hover_text(&p.name);
                if ui.button("Copy path").clicked() {
                    ui.ctx().copy_text(p.name.clone());
                }
                close
            })
            .inner;
        ui.separator();
        if close {
            self.preview = None;
            self.texture = None;
            self.start = Instant::now();
            return;
        }
        if p.masked {
            ui.heading("This file may contain credentials");
            ui.label("Reveal only if nobody else can see your screen.");
            if ui.button("Reveal content").clicked() {
                p.masked = false;
            }
            return;
        }
        if let Content::Pdf(pdf) = &mut p.content {
            pdf.show(ui);
            return;
        }
        egui::ScrollArea::both()
            .id_salt(("preview", &p.name))
            .show(ui, |ui| match &p.content {
                Content::Text(t) => {
                    ui.add(
                        egui::Label::new(RichText::new(t).monospace())
                            .selectable(true)
                            .extend(),
                    );
                }
                Content::Pdf(_) => unreachable!(),
                Content::Unsupported => {
                    ui.label("Preview unavailable for this file format.");
                }
                Content::Image(img) => {
                    let tex = self.texture.get_or_insert_with(|| {
                        ui.ctx().load_texture(
                            "preview",
                            egui::ColorImage::from_rgba_unmultiplied(
                                [img.width() as usize, img.height() as usize],
                                img.as_raw(),
                            ),
                            Default::default(),
                        )
                    });
                    ui.add(egui::Image::new(&*tex).max_width(ui.clip_rect().width()));
                }
            });
    }
    fn switch(&mut self, i: usize) {
        self.rotation = None;
        if self.tab == 6 && !self.restore.busy() {
            self.restore = Default::default();
        }
        self.tab = i;
        self.confirm = false;
        self.removing = None;
        self.preview = None;
        self.texture = None;
        self.start = Instant::now();
    }
    fn load_job(&mut self, job: Job) {
        self.fresh = false;
        self.confirm = false;
        self.setup = Default::default();
        self.keep = 0;
        self.note.clear();
        self.interval = 0;
        self.job = job;
        self.files.clear();
        self.checks.clear();
        self.rows.clear();
        self.directory.clear();
        self.address = "/".into();
        self.archive.clear();
        self.fingerprint = store::identity(&self.job.key)
            .ok()
            .map(|k| store::fingerprint(&k));
    }
    fn run_plan(&mut self, i: usize, ctx: &egui::Context) {
        let Some(mut schedule) = self.schedule.take() else {
            return;
        };
        self.start(ctx, "Running saved backup…", move || {
            let result = schedule.execute(i);
            Ok(Done::Scheduled(schedule, result))
        });
    }
    fn plans(&mut self, ui: &mut Ui) {
        ui.heading("Backup plans");
        ui.label("Due plans run one at a time while Veyra is open. Missed runs catch up once.");
        if ui.button("Add a server").clicked() {
            self.load_job(Job::default());
            self.interval = 0;
            self.fresh = true;
            self.switch(1);
            return;
        }
        let Some(schedule) = &self.schedule else {
            ui.label(if self.task.is_some() {
                "Backup in progress…"
            } else {
                "Schedule unavailable. Close other Veyra instances and reopen."
            });
            return;
        };
        let mut action = None;
        let now = plans::now();
        egui::ScrollArea::vertical().show(ui, |ui| {
            for (i, p) in schedule.plans.iter().enumerate() {
                ui.scope(|ui| {
                    self.reveal_row(ui, i);
                    ui.separator();
                    ui.horizontal_wrapped(|ui| {
                        ui.strong(
                            p.job
                                .profile
                                .file_stem()
                                .unwrap_or_default()
                                .to_string_lossy(),
                        );
                        ui.label(if p.interval == 0 {
                            "Manual".into()
                        } else {
                            format!(
                                "Every {} h   ·   next in {} min",
                                p.interval,
                                p.due.saturating_sub(now).div_ceil(60)
                            )
                        });
                        if let Some((at, ok)) = p.last {
                            ui.label(format!(
                                "{}   ·   {} min ago",
                                if ok { "Verified" } else { "Failed" },
                                now.saturating_sub(at) / 60
                            ));
                        }
                    });
                    ui.add(egui::Label::new(p.job.folder.display().to_string()).truncate());
                    ui.horizontal_wrapped(|ui| {
                        for (a, text) in [
                            "Edit",
                            "Run now",
                            "Latest backup",
                            if self.removing == Some(i) {
                                "Confirm removal"
                            } else {
                                "Remove"
                            },
                        ]
                        .iter()
                        .enumerate()
                        {
                            if ui
                                .add_enabled(a != 2 || p.latest.is_some(), egui::Button::new(*text))
                                .clicked()
                            {
                                action = Some((i, a));
                            }
                        }
                    });
                });
            }
        });
        if let Some((i, a)) = action {
            let p = schedule.plans[i].clone();
            match a {
                0 => {
                    self.edit_plan(p);
                }
                1 => self.run_plan(i, ui.ctx()),
                2 => {
                    self.load_job(p.job);
                    self.archive = p.latest.unwrap();
                    self.switch(0);
                }
                _ => {
                    if self.removing != Some(i) {
                        self.removing = Some(i);
                        return;
                    }
                    self.removing = None;
                    let mut next = schedule.plans.clone();
                    next.remove(i);
                    self.notice = match self.schedule.as_mut().unwrap().save(next) {
                        Ok(()) => "Plan removed. Backups kept.".into(),
                        Err(e) => e.to_string(),
                    };
                }
            }
        }
    }
    fn reveal_row(&self, ui: &mut Ui, index: usize) {
        if self.speed <= 0. {
            return;
        }
        let t = self.start.elapsed().as_secs_f32() * self.speed;
        let p = ((t - index.min(10) as f32 * 0.009) / 0.14).clamp(0., 1.);
        if p < 1. {
            ui.multiply_opacity(1. - 0.68 * (1. - p).powi(3));
            ui.ctx().request_repaint();
        }
    }

    fn start(
        &mut self,
        ctx: &egui::Context,
        label: &str,
        f: impl FnOnce() -> Result<Done> + Send + 'static,
    ) {
        let (tx, rx) = mpsc::channel();
        self.task = Some(rx);
        self.notice = label.into();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(f());
            ctx.request_repaint();
        });
    }
    fn poll(&mut self) {
        let Some(rx) = &self.task else { return };
        let result = match rx.try_recv() {
            Err(mpsc::TryRecvError::Empty) => return,
            Err(_) => Err(anyhow::anyhow!("Operation interrupted")),
            Ok(r) => r,
        };
        self.task = None;
        self.notice = match result {
            Ok(Done::Rekey(schedule, result)) => {
                self.schedule = Some(schedule);
                match result {
                    Ok(job) => {
                        self.load_job(job);
                        "Plan switched. Keep your old identity and original archives.".into()
                    }
                    Err(e) => {
                        format!("Plan unchanged. Check the destination for partial copies. {e:#}")
                    }
                }
            }
            Ok(Done::Trial) => "Trial verified. Temporary backup removed.".into(),
            Ok(Done::Installed(job, trial)) => {
                self.load_job(job);
                self.switch(1);
                match trial {
                    Ok(()) => "Installed and verified. Save a plan to enable scheduling.".into(),
                    Err(e) => format!("Worker installed. Trial failed · {e}"),
                }
            }
            Ok(Done::Scheduled(schedule, result)) => {
                self.schedule = Some(schedule);
                match result {
                    Ok(p) => format!("Backup verified · {}", p.display()),
                    Err(e) => {
                        self.paused = e.to_string().contains("Schedule paused");
                        format!("Plan failed · {e}")
                    }
                }
            }
            Ok(Done::View(view)) => {
                self.start = Instant::now();
                match view {
                    View::Directory(path, rows) => {
                        self.directory = path.clone();
                        self.address = path;
                        self.rows = rows;
                        self.filter.clear();
                        format!("{} entries", self.rows.len())
                    }
                    View::File(p) => {
                        if self.tab == 0 || self.tab == 3 {
                            self.preview = Some(p);
                        }
                        "File read successfully".into()
                    }
                }
            }
            Ok(Done::Loaded(p, index)) => {
                self.archive = p;
                self.search.clear();
                self.query = None;
                self.files = index.into_iter().collect();
                self.start = Instant::now();
                format!("Verified   ·   {} files", self.files.len())
            }
            Ok(Done::Created(path)) => {
                self.archive = path;
                self.files.clear();
                self.switch(0);
                format!("Backup verified and saved to {}", self.archive.display())
            }
            Ok(Done::Compared(true)) => "The selected keys match".into(),
            Ok(Done::Compared(false)) => "Different keys. Check your offline copy.".into(),
            Ok(Done::Checked(n, total)) => format!("{n} of {total} snapshots verified"),
            Ok(Done::Exported) => "File exported successfully".into(),
            Err(e) => format!("Could not finish   ·   {e}"),
        };
    }
    fn keys(&mut self, ui: &mut Ui) {
        self.rotate_panel(ui);
        if self.task.is_some() {
            return;
        }
        ui.heading("Recovery checks");
        ui.label("Compare your offline identity with the selected key, or test several snapshots without exporting files.");
        if let Some(fp) = &self.fingerprint {
            ui.horizontal(|ui| {
                ui.monospace(fp);
                if ui.button("Copy fingerprint").clicked() {
                    ui.ctx().copy_text(fp.clone())
                }
            });
        }
        let key = self.job.key.clone();
        ui.horizontal_wrapped(|ui| {
            if ui.button("Check offline copy…").clicked()
                && let Some(path) = FileDialog::new().pick_file()
            {
                let key = key.clone();
                self.start(ui.ctx(), "Comparing identities…", move || {
                    Ok(Done::Compared(store::compare(&key, &path)?))
                });
            }
            if ui.button("Verify snapshots…").clicked()
                && let Some(paths) = FileDialog::new()
                    .add_filter("Encrypted snapshots", &["age"])
                    .pick_files()
            {
                self.start = Instant::now();
                self.checks = paths
                    .iter()
                    .map(|p| {
                        (
                            p.file_name()
                                .unwrap_or_default()
                                .to_string_lossy()
                                .into_owned(),
                            None,
                        )
                    })
                    .collect();
                let (tx, rx) = mpsc::channel();
                self.progress = Some(rx);
                let ctx = ui.ctx().clone();
                self.start(ui.ctx(), "Verifying snapshots…", move || {
                    let id = store::identity(&key)?;
                    let mut passed = 0;
                    for (i, p) in paths.iter().enumerate() {
                        let ok = store::scan(p, &id, None).is_ok();
                        if ok {
                            passed += 1
                        }
                        if tx.send((i, ok)).is_err() {
                            break;
                        }
                        ctx.request_repaint();
                    }
                    Ok(Done::Checked(passed, paths.len()))
                });
            }
        });
        if !self.checks.is_empty() {
            let done = self.checks.iter().filter(|(_, r)| r.is_some()).count();
            let total = self.checks.len();
            let fraction = done as f32 / total as f32;
            let value = if self.speed > 0. {
                ui.ctx()
                    .animate_value_with_time("checks".into(), fraction, 0.18 / self.speed)
            } else {
                fraction
            };
            ui.add(egui::ProgressBar::new(value).text(format!("{done} / {total} checked")));
            egui::ScrollArea::vertical().show(ui, |ui| {
                for (i, (name, result)) in self.checks.iter().enumerate() {
                    ui.horizontal(|ui| {
                        self.reveal_row(ui, i);
                        ui.add_sized(
                            [110., 24.],
                            egui::Label::new(match result {
                                Some(true) => "Verified",
                                Some(false) => "Failed",
                                None if self.task.is_none() => "Not checked",
                                None if i == done => "Checking…",
                                None => "Queued",
                            }),
                        );
                        ui.add(egui::Label::new(name).truncate());
                    });
                }
            });
        }
    }
    fn snapshots(&mut self, ui: &mut Ui) {
        if choice(ui, "Choose snapshot", &mut self.archive, || {
            FileDialog::new()
                .add_filter("Encrypted snapshot", &["age"])
                .pick_file()
        }) {
            self.files.clear();
            self.notice.clear();
        }
        ui.horizontal(|ui| {
            if ui
                .add_enabled(
                    !self.archive.as_os_str().is_empty() && !self.job.key.as_os_str().is_empty(),
                    egui::Button::new("Verify and open"),
                )
                .clicked()
            {
                let path = self.archive.clone();
                let key = self.job.key.clone();
                self.files.clear();
                self.start(ui.ctx(), "Verifying archive…", move || {
                    let index = store::scan(&path, &store::identity(&key)?, None)?;
                    Ok(Done::Loaded(path, index))
                });
            }
            ui.add(
                egui::TextEdit::singleline(&mut self.search)
                    .hint_text("Search files or folders")
                    .desired_width(f32::INFINITY),
            );
        });
        ui.separator();
        if self.files.is_empty() {
            ui.add_space(45.);
            ui.vertical_centered(|ui| {
                ui.heading("Open an encrypted snapshot");
                ui.label("Choose your age identity and a .tar.gz.age backup.");
                ui.weak("Only the selected file is written to disk on export.");
            });
            return;
        }
        if self.query.as_ref() != Some(&self.search) {
            let query = self.search.to_lowercase();
            self.matches = self
                .files
                .iter()
                .enumerate()
                .filter(|(_, f)| query.is_empty() || f.0.to_lowercase().contains(&query))
                .map(|(i, _)| i)
                .collect();
            self.query = Some(self.search.clone());
        }
        if self.matches.is_empty() {
            ui.label("No matching files");
            return;
        }
        let t = if self.speed == 0. {
            1.
        } else {
            self.start.elapsed().as_secs_f32() * self.speed
        };
        if t < 0.3 {
            ui.ctx().request_repaint();
        }
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show_rows(ui, 30., self.matches.len(), |ui, range| {
                let len = range.len().max(1);
                for (row, i) in range.enumerate() {
                    let (name, size) = &self.files[self.matches[i]];
                    let mut restore = false;
                    let mut export = false;
                    let mut preview = false;
                    ui.horizontal(|ui| {
                        let p = ((t - 0.12 * row as f32 / len as f32) / 0.17).clamp(0., 1.);
                        ui.multiply_opacity(1. - 0.65 * (1. - p).powi(3));
                        ui.add_sized(
                            [(ui.available_width() - 390.).max(60.), 30.],
                            egui::Label::new(name).truncate().halign(egui::Align::LEFT),
                        )
                        .on_hover_text(name);
                        ui.add_sized(
                            [100., 30.],
                            egui::Label::new(
                                egui::emath::format_with_decimals_in_range(
                                    *size as f64 / 1024.,
                                    1..=1,
                                ) + " KiB",
                            ),
                        );
                        preview = ui
                            .add_enabled(*size <= store::LIMIT, egui::Button::new("Preview"))
                            .on_disabled_hover_text("Preview limit is 8 MiB")
                            .clicked();
                        export = ui.button("Export…").clicked();
                        restore = ui
                            .button("Restore…")
                            .on_hover_text("Review this file for server recovery")
                            .clicked();
                    });
                    if restore {
                        let path = name.clone();
                        self.switch(6);
                        self.restore.focus(path);
                        break;
                    }
                    if preview {
                        let key = self.job.key.clone();
                        let name = name.clone();
                        let path = self.archive.clone();
                        self.start(ui.ctx(), "Verifying and reading…", move || {
                            let bytes = store::preview(&path, &store::identity(&key)?, &name)?;
                            Ok(Done::View(View::File(Preview::new(name, bytes)?)))
                        });
                        break;
                    }
                    if export
                        && let Some(dest) = FileDialog::new()
                            .set_title("Export unencrypted file to a new path")
                            .save_file()
                    {
                        let name = name.clone();
                        let path = self.archive.clone();
                        let key = self.job.key.clone();
                        self.start(ui.ctx(), "Checking and exporting…", move || {
                            store::scan(&path, &store::identity(&key)?, Some((&name, &dest)))?;
                            Ok(Done::Exported)
                        });
                        break;
                    }
                }
            });
    }
    fn connect(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            if ui.button("Select files on server").clicked() {
                self.switch(3);
                self.open_path(ui.ctx(), "/".into());
            }
            ui.label(format!("{} sources", self.setup.paths.len()));
            ui.checkbox(&mut self.setup.native, "Native (bubblewrap)")
                .on_hover_text("Leave unchecked for Docker");
        });
        if crate::connect::WORKER.is_empty() {
            choice(ui, "Linux worker", &mut self.worker, || {
                FileDialog::new().pick_file()
            });
        }
        let mut remove = None;
        for (i, p) in self.setup.paths.iter().enumerate() {
            ui.horizontal(|ui| {
                if ui.small_button("Remove").clicked() {
                    remove = Some(i);
                }
                ui.add(egui::Label::new(p).truncate()).on_hover_text(p);
            });
        }
        if let Some(i) = remove {
            self.setup.paths.remove(i);
        }
        let runtime = if self.setup.native {
            "bubblewrap"
        } else {
            "Docker"
        };
        if let Err(e) = self.setup.profile() {
            ui.weak(e.to_string());
            return;
        }
        ui.label(format!("Install the Linux x64 worker on {}@{} using {runtime}, then test an encrypted backup. No network listener will be started.",self.job.user,self.setup.address));
        ui.checkbox(
            &mut self.confirm,
            "I verified the SSH host key and the sources above",
        );
        if ui
            .add_enabled(self.confirm, egui::Button::new("Install and test…"))
            .clicked()
            && let Some(path) = FileDialog::new()
                .set_title("Save new node profile")
                .set_file_name(format!("{}.json", self.setup.alias))
                .save_file()
        {
            let mut job = self.job.clone();
            job.profile = path;
            let setup = self.setup.clone();
            let worker = self.worker.clone();
            self.confirm = false;
            self.start(
                ui.ctx(),
                "Installing worker and testing backup…",
                move || {
                    job.install(&setup, &worker)?;
                    let trial = job.trial();
                    Ok(Done::Installed(job, trial))
                },
            );
        }
    }
    fn server(&mut self, ui: &mut Ui) {
        let old = self.job.clone();
        let old_setup = self.setup.clone();
        let was_fresh = self.fresh;
        ui.horizontal(|ui| {
            let mut tabs = Vec::new();
            for (fresh, title) in [(false, "Existing profile"), (true, "New Linux server")] {
                let b = ui.add(egui::Button::new(title).frame(false));
                if b.clicked() {
                    self.fresh = fresh;
                }
                tabs.push(b.rect);
            }
            let t = if self.speed > 0. {
                ui.ctx().animate_value_with_time(
                    "server-mode".into(),
                    u8::from(self.fresh) as f32,
                    0.18 / self.speed,
                )
            } else {
                u8::from(self.fresh) as f32
            };
            let t = t * t * (3. - 2. * t);
            let rect = egui::Rect::from_min_max(
                tabs[0].min.lerp(tabs[1].min, t),
                tabs[0].max.lerp(tabs[1].max, t),
            );
            ui.painter().rect_stroke(
                rect.expand2(egui::vec2(4., 0.)),
                6.,
                (1., ui.visuals().text_color()),
                egui::StrokeKind::Inside,
            );
        });
        ui.label("Use Windows OpenSSH with a verified host key and an active VPN.");
        if self.fresh {
            egui::Grid::new("setup").min_col_width(168.).show(ui, |ui| {
                ui.label("Node name");
                ui.text_edit_singleline(&mut self.setup.alias);
                ui.end_row();
                ui.label("IPv4 or IPv4:port");
                ui.text_edit_singleline(&mut self.setup.address);
                ui.end_row();
            });
        } else {
            choice(ui, "Node profile", &mut self.job.profile, || {
                FileDialog::new()
                    .add_filter("Node JSON", &["json"])
                    .pick_file()
            });
        }
        choice(ui, "Backup folder", &mut self.job.folder, || {
            FileDialog::new().pick_folder()
        });
        egui::Grid::new("fields")
            .min_col_width(168.)
            .show(ui, |ui| {
                ui.label("SSH username");
                ui.text_edit_singleline(&mut self.job.user);
                ui.end_row();
                ui.label("VPN adapter");
                ui.text_edit_singleline(&mut self.job.adapter);
                ui.end_row();
            });
        ui.weak(
            "Use the exact Windows adapter name. The backup stops if the route does not match.",
        );
        ui.add_space(14.);
        if old != self.job || old_setup != self.setup || was_fresh != self.fresh {
            self.confirm = false;
            if old_setup.address != self.setup.address
                || old.user != self.job.user
                || old.adapter != self.job.adapter
            {
                self.setup.paths.clear();
            }
            self.directory.clear();
            self.rows.clear();
            self.address = "/".into();
        }
        if old.profile != self.job.profile {
            self.note.clear();
            self.keep = 0;
            self.interval = 0;
            if let Some(plan) = self
                .schedule
                .as_ref()
                .and_then(|s| s.plans.iter().find(|p| p.job.profile == self.job.profile))
            {
                self.note = plan.note.clone();
                self.keep = plan.keep;
                self.interval = plan.interval;
            }
        }
        if self.fresh {
            let before = self.setup.clone();
            self.connect(ui);
            if before != self.setup {
                self.confirm = false;
            }
            return;
        }
        ui.horizontal_wrapped(|ui| {
            ui.label("Node note");
            ui.add(egui::TextEdit::singleline(&mut self.note).char_limit(100));
            let mut cleanup = self.keep > 0;
            if ui
                .checkbox(&mut cleanup, "Auto-delete old backups")
                .changed()
            {
                self.keep = if cleanup { 10 } else { 0 };
            }
            if cleanup {
                ui.label("Keep");
                ui.add(egui::DragValue::new(&mut self.keep).range(2..=365));
            }
        });
        if self.keep > 0 {
            ui.weak("Deletes older tracked copies after a successful plan run. Untracked files are kept.");
        }
        ui.horizontal_wrapped(|ui| {
            ui.label("Schedule");
            egui::ComboBox::from_id_salt("frequency")
                .selected_text(if self.interval == 0 {
                    "Manual".into()
                } else {
                    format!("Every {} h", self.interval)
                })
                .show_ui(ui, |ui| {
                    for h in [0, 1, 3, 6, 12, 24, 48, 168] {
                        ui.selectable_value(
                            &mut self.interval,
                            h,
                            if h == 0 {
                                "Manual".into()
                            } else {
                                format!("Every {h} h")
                            },
                        );
                    }
                });
            let existing = self
                .schedule
                .as_ref()
                .is_some_and(|s| s.plans.iter().any(|p| p.job.profile == self.job.profile));
            if ui
                .add_enabled(
                    self.schedule.is_some(),
                    egui::Button::new(if existing { "Update plan" } else { "Save plan" }),
                )
                .clicked()
            {
                let save = (|| -> Result<()> {
                    self.job.validate()?;
                    let mut p = Plan::new(self.job.clone(), self.interval)?;
                    p.note = self.note.clone();
                    p.keep = self.keep;
                    let schedule = self.schedule.as_mut().unwrap();
                    let mut next = schedule.plans.clone();
                    if let Some(old) = next.iter_mut().find(|old| old.job.profile == p.job.profile)
                    {
                        let mut updated = p;
                        if old.job.folder == updated.job.folder
                            && old.recipient == updated.recipient
                        {
                            updated.events = old.events.clone();
                            updated.history = old.history.clone();
                            updated.latest = old.latest.clone();
                            updated.last = old.last;
                        }
                        *old = updated;
                    } else {
                        next.push(p);
                    }
                    schedule.save(next)
                })();
                match save {
                    Ok(()) => {
                        self.notice = "Plan saved".into();
                        self.paused = false;
                        self.switch(4);
                    }
                    Err(e) => self.notice = e.to_string(),
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            if ui.button("Browse server").clicked() {
                self.switch(3);
                self.open_path(ui.ctx(), "/".into());
            }
            if ui.button("Test backup").clicked() {
                let job = self.job.clone();
                self.start(ui.ctx(), "Testing backup…", move || {
                    job.trial()?;
                    Ok(Done::Trial)
                });
            }
            if ui.button("Create encrypted backup").clicked() {
                let job = self.job.clone();
                self.start(ui.ctx(), "Receiving and verifying backup…", move || {
                    Ok(Done::Created(job.run()?))
                });
            }
        });
    }
}
impl eframe::App for App {
    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        if let Some(path) = preferences()
            && let Some(dir) = path.parent()
            && let Ok(mut temp) = tempfile::NamedTempFile::new_in(dir)
            && serde_json::to_writer(&mut temp, &(self.speed, self.dark)).is_ok()
        {
            let _ = temp.persist(path);
        }
    }
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.theme(ctx);
        self.poll();
        if (self.task.is_some() || self.restore.busy() || self.sources.busy())
            && ctx.input(|i| i.viewport().close_requested())
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.notice = "Wait for the current operation before exiting.".into();
        }
        if self.task.is_none()
            && !self.restore.busy()
            && !self.sources.busy()
            && !self.paused
            && let Some(s) = &self.schedule
        {
            let now = plans::now();
            if let Some(i) = s.plans.iter().position(|p| p.ready(now)) {
                self.run_plan(i, ctx);
            } else if s.plans.iter().any(|p| p.interval > 0) {
                ctx.request_repaint_after(std::time::Duration::from_secs(10));
            }
        }
        if let Some(rx) = &self.progress {
            for (i, ok) in rx.try_iter() {
                if let Some(row) = self.checks.get_mut(i) {
                    row.1 = Some(ok)
                }
            }
            if self.task.is_none() {
                self.progress = None;
            }
        }
        egui::TopBottomPanel::bottom("status").show(ctx, |ui| {
            ui.horizontal_wrapped(|ui| {
                if self.task.is_some() && self.speed > 0. {
                    ui.spinner();
                }
                ui.label(if self.notice.is_empty() {
                    "Veyra   /   Windows beta   ·   VPN required for server access"
                } else {
                    &self.notice
                });
            });
        });
        egui::CentralPanel::default().frame(egui::Frame::central_panel(&ctx.style()).inner_margin(24)).show(ctx,|ui|{
            ui.spacing_mut().item_spacing=egui::vec2(12.,10.);
            ui.spacing_mut().button_padding=egui::vec2(12.,7.);ui.spacing_mut().interact_size.y=30.;ui.spacing_mut().text_edit_width=270.;
            ui.horizontal(|ui|{
                let (mark,_)=ui.allocate_exact_size(egui::Vec2::splat(34.),egui::Sense::hover());
                let point=|x:f32,y:f32|mark.min+egui::vec2(x,y)*(34./128.);
                let ink=ui.visuals().strong_text_color();
                for (points,color) in [
                    (vec![point(14.,27.),point(39.,27.),point(77.,104.),point(51.,104.)],ink),
                    (vec![point(89.,27.),point(114.,27.),point(77.,104.),point(51.,104.)],ink),
                    (vec![point(47.,27.),point(81.,27.),point(64.,64.)],ui.visuals().weak_text_color())
                ]{ui.painter().add(egui::Shape::convex_polygon(points,color,egui::Stroke::NONE));}
                ui.label(RichText::new("Veyra").size(21.).strong());ui.weak("by maltronic.dev");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center),|ui|{
                    if ui.button(if self.dark==Some(true){"Light"}else{"Dark"}).clicked(){self.dark=Some(self.dark!=Some(true));}
                    ui.spacing_mut().slider_width=72.;ui.add(egui::Slider::new(&mut self.speed,0.0..=2.).step_by(0.25).text("Motion").suffix("×"));
                });
            });
            self.navigation(ui);
            ui.add_enabled_ui(self.task.is_none(),|ui|{
                self.reveal_row(ui,0);
                if self.preview.is_some(){self.preview_panel(ui);return}
                if self.tab==7{self.overview(ui);return}
                if self.tab==5{self.sources.show(ui,&self.job);return}
                if self.tab==6{egui::ScrollArea::vertical().id_salt("restore-page").show(ui,|ui|{
                    ui.add_enabled_ui(!self.restore.busy(),|ui|{
                        choice(ui,"Choose snapshot",&mut self.archive,||FileDialog::new().add_filter("Encrypted snapshot",&["age"]).pick_file()).then(||self.files.clear());
                        if ui.button("Server and key settings").clicked(){self.switch(1);}
                    });
                    self.restore.show(ui,&self.job,&self.archive);});return
                }
                if self.tab==3{self.remote(ui);return}
                if self.tab==4{self.plans(ui);return}
                if choice(ui,"Choose age identity",&mut self.job.key,||FileDialog::new().pick_file()){self.confirm=false;self.files.clear();self.checks.clear();self.notice.clear();self.fingerprint=store::identity(&self.job.key).ok().map(|k|store::fingerprint(&k));}
                if self.tab==0 {self.snapshots(ui)}else if self.tab==1 {egui::ScrollArea::vertical().show(ui,|ui|self.server(ui));}else{
                    if ui.button("Create new identity…").clicked() && let Some(path)=FileDialog::new().set_file_name("veyra-identity.txt").save_file(){
                        match store::generate(&path){
                            Ok(())=>{self.job.key=path;self.files.clear();self.checks.clear();self.fingerprint=store::identity(&self.job.key).ok().map(|k|store::fingerprint(&k));self.notice="Keep this secret identity offline. Losing it prevents recovery.".into();}
                            Err(e)=>self.notice=e.to_string()
                        }
                    }
                    egui::ScrollArea::vertical().show(ui,|ui|self.keys(ui));
                }
            });
        });
    }
}
pub fn open() -> Result<()> {
    let logo = crate::documents::svg(include_str!("../../ui/mark.svg"))?;
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_icon(egui::IconData {
                width: logo.width(),
                height: logo.height(),
                rgba: logo.into_raw(),
            })
            .with_inner_size([1000., 720.])
            .with_min_inner_size([650., 440.]),
        ..Default::default()
    };
    eframe::run_native(
        "Veyra",
        options,
        Box::new(|cc| {
            crate::tray::install(cc);
            Ok(Box::<App>::default())
        }),
    )
    .map_err(|e| anyhow::anyhow!("{e}"))
}
