use crate::{backup::Job, store};
use anyhow::Result;
use eframe::egui::{self, Color32, RichText, Ui};
use rfd::FileDialog;
use std::{path::PathBuf, sync::mpsc, time::Instant};

enum Done {
    Loaded(PathBuf, store::Index),
    Exported,
    Compared(bool),
    Checked(usize, usize),
    Created(PathBuf),
}
struct App {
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
}
impl Default for App {
    fn default() -> Self {
        Self {
            job: Job::default(),
            archive: PathBuf::new(),
            files: vec![],
            search: String::new(),
            notice: String::new(),
            task: None,
            fingerprint: None,
            progress: None,
            checks: vec![],
            tab: 0,
            start: Instant::now(),
            speed: 1.,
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
            Ok(Done::Loaded(p, index)) => {
                self.archive = p;
                self.search.clear();
                self.files = index.into_iter().collect();
                self.start = Instant::now();
                format!("Verified   ·   {} files", self.files.len())
            }
            Ok(Done::Created(path)) => {
                self.archive = path;
                self.files.clear();
                self.tab = 0;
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
        let query = self.search.to_lowercase();
        let indices: Vec<_> = self
            .files
            .iter()
            .enumerate()
            .filter(|(_, f)| query.is_empty() || f.0.to_lowercase().contains(&query))
            .map(|(i, _)| i)
            .collect();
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
            .show_rows(ui, 30., indices.len(), |ui, range| {
                let len = range.len().max(1);
                for (row, i) in range.enumerate() {
                    let (name, size) = &self.files[indices[i]];
                    let mut export = false;
                    ui.horizontal(|ui| {
                        let p = ((t - 0.12 * row as f32 / len as f32) / 0.17).clamp(0., 1.);
                        ui.set_opacity(1. - 0.65 * (1. - p).powi(3));
                        ui.add_sized(
                            [(ui.available_width() - 205.).max(60.), 30.],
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
                        export = ui.button("Export…").clicked();
                    });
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
    fn server(&mut self, ui: &mut Ui) {
        ui.heading("Back up a configured Linux server");
        ui.label("Requires a verified SSH host key, Windows OpenSSH and Veyra worker 1.5.5.");
        ui.add_space(10.);
        choice(ui, "Node profile", &mut self.job.profile, || {
            FileDialog::new()
                .add_filter("Node JSON", &["json"])
                .pick_file()
        });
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
        if ui.button("Create encrypted backup").clicked() {
            let job = self.job.clone();
            self.start(ui.ctx(), "Receiving and verifying backup…", move || {
                Ok(Done::Created(job.run()?))
            });
        }
    }
}
impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.poll();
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
                    "Veyra   /   Windows beta   ·   No automatic uploads"
                } else {
                    &self.notice
                });
            });
        });
        egui::CentralPanel::default().frame(egui::Frame::central_panel(&ctx.style()).inner_margin(24)).show(ctx,|ui|{
            ui.spacing_mut().item_spacing=egui::vec2(12.,10.);
            ui.spacing_mut().button_padding=egui::vec2(12.,7.);
            ui.horizontal(|ui|{
                let (mark,_)=ui.allocate_exact_size(egui::Vec2::splat(34.),egui::Sense::hover());
                let point=|x:f32,y:f32|mark.min+egui::vec2(x,y)*(34./128.);
                let ink=ui.visuals().strong_text_color();
                for (points,color) in [
                    (vec![point(14.,27.),point(39.,27.),point(77.,104.),point(51.,104.)],ink),
                    (vec![point(89.,27.),point(114.,27.),point(77.,104.),point(51.,104.)],ink),
                    (vec![point(47.,27.),point(81.,27.),point(64.,64.)],ui.visuals().weak_text_color())
                ]{ui.painter().add(egui::Shape::convex_polygon(points,color,egui::Stroke::NONE));}
                ui.heading("Veyra");ui.weak("by maltronic.dev");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center),|ui|{
                    ui.add(egui::Slider::new(&mut self.speed,0.0..=2.).step_by(0.25).text("Motion").suffix("×"));
                });
            });
            let mut tabs=Vec::new();
            ui.horizontal(|ui|{
                for (i,title) in ["Snapshots","Server backup","Keys"].iter().enumerate(){
                    let b=ui.add(egui::Button::new(RichText::new(*title).size(16.)).frame(false));
                    if b.clicked() && self.tab!=i {self.tab=i;self.start=Instant::now();}
                    tabs.push(b.rect);
                }
            });
            let active=tabs[self.tab];
            let duration=if self.speed==0.{0.}else{0.19/self.speed.max(0.5)};
            let left=ctx.animate_value_with_time("left".into(),active.left(),duration);
            let right=ctx.animate_value_with_time("right".into(),active.right(),duration);
            ui.painter().hline(left..=right,active.bottom(),(2.,Color32::from_rgb(89,143,225)));
            ui.add_space(8.);
            ui.add_enabled_ui(self.task.is_none(),|ui|{
                if choice(ui,"Choose age identity",&mut self.job.key,||FileDialog::new().pick_file()){self.files.clear();self.checks.clear();self.notice.clear();self.fingerprint=store::identity(&self.job.key).ok().map(|k|store::fingerprint(&k));}
                if self.tab==0 {self.snapshots(ui)}else if self.tab==1 {self.server(ui)}else{
                    if ui.button("Create new identity…").clicked() && let Some(path)=FileDialog::new().set_file_name("veyra-identity.txt").save_file(){
                        match store::generate(&path){
                            Ok(())=>{self.job.key=path;self.files.clear();self.checks.clear();self.fingerprint=store::identity(&self.job.key).ok().map(|k|store::fingerprint(&k));self.notice="Keep this secret identity offline. Losing it prevents recovery.".into();}
                            Err(e)=>self.notice=e.to_string()
                        }
                    }
                    self.keys(ui);
                }
            });
        });
    }
}
pub fn open() -> Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([960., 660.])
            .with_min_inner_size([650., 440.]),
        ..Default::default()
    };
    eframe::run_native("Veyra", options, Box::new(|_| Ok(Box::<App>::default())))
        .map_err(|e| anyhow::anyhow!("{e}"))
}
