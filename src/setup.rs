use super::*;
use std::collections::BTreeSet;

// Keep aliases and source paths out of process listings and desktop logs.
#[cfg(windows)]
use crate::native::node_job;
#[cfg(unix)]
fn node_job(args: &[&str]) -> Result<Value> {
    use std::{io::Write, process::Stdio};
    let mut child = Command::new(archive::home().join(".local/bin/statusnik-backup"))
        .args(["node", "--stdin"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "Worker unavailable")?;
    let request = serde_json::to_vec(args).map_err(|_| "Invalid source selection")?;
    let sent = child.stdin.take().unwrap().write_all(&request);
    let response = child.wait_with_output().map_err(|_| "Worker failed")?;
    if sent.is_err() || !response.status.success() {
        return Err("Check SSH, the verified host key, selected paths and worker version. Проверьте SSH, ключ сервера, пути и версию модуля.".into());
    }
    serde_json::from_slice(&response.stdout).map_err(|_| "Invalid worker response".into())
}

#[derive(Clone)]
pub(super) struct Target {
    alias: String,
    addr: String,
    direct: bool,
    editing: bool,
}

#[derive(Deserialize)]
struct Item {
    name: String,
    dir: bool,
}

pub(super) struct Setup {
    pub(super) file: Option<String>,
    pub(super) live: Option<Arc<Session>>,
    pub(super) pending: bool,
    position: usize,
    trail: places::Trail,
    native: bool,
    extra: Vec<(Entity<InputState>, Entity<InputState>)>,
    batch: Vec<(String, String)>,
    results: Vec<(String, bool, bool)>,
    #[cfg(windows)]
    user: Entity<InputState>,
    #[cfg(windows)]
    adapter: Entity<InputState>,
    alias: Entity<InputState>,
    addr: Entity<InputState>,
    direct: bool,
    pub(super) target: Option<Target>,
    path: String,
    entries: Vec<Item>,
    located: Option<String>,
    only_selected: bool,
    filter: Entity<InputState>,
    masks: Entity<InputState>,
    original_masks: String,
    estimate: Option<(u64, u64)>,
    visible: Vec<usize>,
    scroll: gpui::UniformListScrollHandle,
    original: BTreeSet<String>,
    selected: BTreeSet<String>,
    saved: bool,
    review: bool,
    verified: bool,
}

pub(super) fn display_path(p: &str) -> String {
    if p.starts_with('/') {
        p.to_owned()
    } else {
        format!("~/{p}")
    }
}
impl Setup {
    pub(super) fn back_hint(&self, desk: &Desk) -> &'static str {
        if self.file.is_some() {
            desk.tr("Back to folder", "К папке")
        } else if self.review && !self.saved {
            desk.tr("Edit selection", "Изменить выбор")
        } else if !self.saved && self.target.as_ref().is_some_and(|t| !t.editing) {
            desk.tr("Connection settings", "Параметры подключения")
        } else {
            desk.tr("Back", "Назад")
        }
    }
    pub(super) fn back_step(&mut self) -> bool {
        if self.saved {
            return false;
        }
        if self.review {
            self.review = false;
        } else if self.target.as_ref().is_some_and(|t| !t.editing) {
            self.target = None;
            self.entries.clear();
            self.visible.clear();
        } else {
            return false;
        }
        true
    }

    pub(super) fn new(w: &mut Window, cx: &mut Context<Desk>, hint: &str) -> Self {
        let filter = input(w, cx, hint);
        let masks = input(w, cx, "*.tmp, cache, *.bak");
        cx.subscribe(&masks, |s: &mut Desk, _, e: &InputEvent, cx| {
            if matches!(e, InputEvent::Change) {
                s.setup.estimate = None;
                cx.notify()
            }
        })
        .detach();
        cx.subscribe_in(&filter, w, |s: &mut Desk, _, event: &InputEvent, w, cx| {
            if matches!(event, InputEvent::PressEnter { .. })
                && s.setup.browsing()
                && s.setup.visible.len() == 1
                && !s.busy
            {
                let e = &s.setup.entries[s.setup.visible[0]];
                if e.dir {
                    let path = Path::new(&s.setup.path)
                        .join(&e.name)
                        .to_string_lossy()
                        .into_owned();
                    let t = s.setup.target.clone().unwrap();
                    s.setup.filter.update(cx, |v, cx| v.set_value("", w, cx));
                    s.browse_server(t, path, cx)
                } else {
                    let path = Path::new(&s.setup.path)
                        .join(&e.name)
                        .to_string_lossy()
                        .into_owned();
                    s.open_live(path, false, cx)
                }
            }
            if matches!(event, InputEvent::Change) {
                s.setup.refilter(cx);
                cx.notify()
            }
        })
        .detach();
        Self {
            file: None,
            live: None,
            pending: false,
            position: 0,
            trail: Default::default(),
            filter,
            masks,
            original_masks: String::new(),
            estimate: None,
            visible: vec![],
            scroll: Default::default(),
            original: Default::default(),
            native: false,
            extra: vec![],
            batch: vec![],
            results: vec![],
            #[cfg(windows)]
            user:input(w,cx,"deploy"),
            #[cfg(windows)]
            adapter:input(w,cx,"WireGuard"),
            alias: input(w, cx, "web-01"),
            addr: input(w, cx, "192.0.2.10:22"),
            direct: false,
            target: None,
            path: String::new(),
            entries: vec![],
            located: None,
            only_selected: false,
            selected: BTreeSet::new(),
            saved: false,
            review: false,
            verified: false,
        }
    }
    pub(super) fn browsing(&self) -> bool {
        self.file.is_none() && !self.pending && self.target.is_some() && !self.saved && !self.review
    }
    pub(super) fn address(&self) -> String {
        display_path(&self.path)
    }
    pub(super) fn focus_search(&self, w: &mut Window, cx: &mut Context<Desk>) {
        self.filter.update(cx, |v, cx| {
            v.focus(w, cx);
            v.select_all(w, cx)
        })
    }
    fn refilter(&mut self, cx: &Context<Desk>) {
        let q = self.filter.read(cx).value().trim().to_lowercase();
        self.scroll = Default::default();
        self.visible = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| {
                if !explorer::matches(&e.name, &q) {
                    return false;
                }
                if !self.only_selected {
                    return true;
                }
                let p = Path::new(&self.path).join(&e.name);
                self.selected
                    .iter()
                    .any(|a| p.starts_with(a) || Path::new(a).starts_with(&p))
            })
            .map(|(i, _)| i)
            .collect()
    }
    fn toggle(&mut self, path: String) {
        self.estimate = None;
        if !self.selected.remove(&path) {
            self.selected
                .retain(|p| !Path::new(p).starts_with(&path) && !Path::new(&path).starts_with(p));
            self.selected.insert(path);
        }
    }
}

impl Desk {
    pub(super) fn start_setup(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.setup = Setup::new(w, cx, self.tr("Search in folder…", "Поиск в папке…"));
        self.push(SetupPage, w, cx)
    }
    pub(super) fn jump_server(&mut self, raw: &str, w: &mut Window, cx: &mut Context<Self>) {
        if !self.setup.browsing() {
            return;
        }
        let Some(path) = explorer::resolve(&self.setup.path, raw, true) else {
            self.message = self
                .tr("Invalid server path", "Некорректный путь на сервере")
                .into();
            return;
        };
        self.setup.filter.update(cx, |v, cx| v.set_value("", w, cx));
        self.list_server(self.setup.target.clone().unwrap(), path, true, None, cx)
    }
    pub(super) fn visit_server(&mut self, p: String, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(t) = self.setup.target.clone() {
            self.setup.filter.update(cx, |v, cx| v.set_value("", w, cx));
            self.browse_server(t, p, cx)
        }
    }
    fn browse_server(&mut self, target: Target, path: String, cx: &mut Context<Self>) {
        self.list_server(target, path, false, None, cx)
    }
    pub(super) fn travel_server(
        &mut self,
        forward: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !forward && !self.setup.filter.read(cx).value().is_empty() {
            self.setup.filter.update(cx, |v, cx| v.set_value("", w, cx));
            return true;
        }
        let Some((i, p)) = self.setup.trail.next(forward) else {
            return false;
        };
        self.setup.filter.update(cx, |v, cx| v.set_value("", w, cx));
        self.list_server(self.setup.target.clone().unwrap(), p, false, Some(i), cx);
        true
    }
    fn list_server(
        &mut self,
        target: Target,
        path: String,
        typed: bool,
        step: Option<usize>,
        cx: &mut Context<Self>,
    ) {
        if target.editing && self.setup.target.is_none() {
            self.setup.target = Some(target.clone());
            self.setup.pending = true;
        }
        let t = target.clone();
        #[cfg(windows)]
        let path=if path.is_empty(){"/".into()}else{path.replace('\\',"/")};
        let rel = path;
        self.job(
            cx,
            worker(move || {
                let list = |rel: &str| -> Result<Vec<Item>> {
                    let mut args: Vec<&str> = Vec::new();
                    if t.direct {
                        args.push("--direct");
                    }
                    args.extend(["list", &t.alias, &t.addr, rel]);
                    serde_json::from_value::<Vec<Item>>(node_job(&args)?)
                        .map_err(|_| "Invalid file list".into())
                };
                match list(&rel) {
                    Ok(entries) => Ok((rel, entries, None)),
                    Err(err) if typed => {
                        let p = Path::new(&rel);
                        let parent = p
                            .parent()
                            .and_then(Path::to_str)
                            .ok_or_else(|| err.clone())?;
                        let name = p
                            .file_name()
                            .and_then(|n| n.to_str())
                            .ok_or_else(|| err.clone())?;
                        let mut entries = list(parent)?;
                        let i = entries
                            .iter()
                            .position(|e| !e.dir && e.name == name)
                            .ok_or(err)?;
                        entries[..=i].rotate_right(1);
                        Ok((parent.to_string(), entries, Some(name.to_string())))
                    }
                    Err(err) => Err(err),
                }
            }),
            move |s, (path, entries, located), cx| {
                s.editing_path = false;
                s.setup.only_selected = false;
                s.setup.located = located;
                if !s.setup.pending && s.setup.target.is_some() {
                    s.remember(&target.alias, true, s.setup.path.clone());
                }
                if s.setup.target.is_none() {
                    s.setup.trail = Default::default();
                }
                if let Some(i) = step {
                    s.setup.trail.commit(i)
                } else {
                    s.setup.trail.visit(&path)
                }
                s.setup.pending = false;
                s.setup.target = Some(target);
                s.setup.path = path;
                s.setup.entries = entries;
                s.motion.rows = Some(std::time::Instant::now());
                s.setup.refilter(cx);
            },
        );
    }
    fn plan_server(&mut self, estimate: bool, cx: &mut Context<Self>) {
        let Some(t) = self.setup.target.clone() else {
            return;
        };
        let paths = self.setup.selected.clone();
        let raw = self.setup.masks.read(cx).value().to_string();
        let masks = raw
            .split(',')
            .map(str::trim)
            .filter(|m| !m.is_empty())
            .map(str::to_owned)
            .collect::<Vec<_>>();
        if masks.len() > 64
            || masks.iter().any(|m| {
                m.contains('/')
                    || m.len() > 128
                    || m.chars().any(char::is_control)
                    || m.chars().all(|c| c == '*')
            })
        {
            self.message = self
                .tr("Invalid filename mask", "Проверьте маски имён файлов")
                .into();
            return;
        }
        if paths.is_empty() && !archive::nodes::node(&t.alias).is_some_and(|n| !n.onboarded) {
            return;
        }
        let native = self.setup.native;
        let batch = self.setup.batch.clone();
        let encoded = serde_json::to_string(&batch).expect("string pairs");
        let original_paths = paths.clone();
        self.job(
            cx,
            worker(move || {
                let mut args: Vec<&str> = Vec::new();
                if masks.is_empty() {
                    args.push("--clear-excludes");
                }
                for m in &masks {
                    args.extend(["--exclude", m.as_str()]);
                }
                if estimate {
                    if t.direct {
                        args.push("--direct");
                    }
                    args.extend(["estimate", &t.alias, &t.addr]);
                } else if t.editing {
                    args.extend([
                        if paths.is_empty() {
                            "clear-extras"
                        } else {
                            "sources"
                        },
                        &t.alias,
                    ]);
                } else {
                    backup_job(&["init"])?;
                    if t.direct {
                        args.push("--direct");
                    }
                    if batch.len() > 1 {
                        args.extend([
                            if native { "batch-native" } else { "batch" },
                            &t.alias,
                            &encoded,
                        ]);
                    } else {
                        args.extend([
                            if native { "install-native" } else { "install" },
                            &t.alias,
                            &t.addr,
                        ]);
                    }
                }
                args.extend(paths.iter().map(String::as_str));
                let mut v = node_job(&args)?;
                if !estimate && !t.editing {
                    let mut results = vec![];
                    for (i, (alias, _)) in batch.iter().enumerate() {
                        let installed = batch.len() == 1 || v["installed"][i] == true;
                        let verified = installed && backup_job(&["trial", alias]).is_ok();
                        results.push((alias.clone(), installed, verified));
                    }
                    v["results"] = serde_json::json!(results);
                }
                Ok(v)
            }),
            move |s, v, cx| {
                if estimate {
                    if s.setup.masks.read(cx).value().as_ref() != raw
                        || s.setup.selected != original_paths
                    {
                        return;
                    }
                    s.setup.estimate = Some((
                        v["files"].as_u64().unwrap_or_default(),
                        v["bytes"].as_u64().unwrap_or_default(),
                    ));
                    return;
                }
                if let Some(t) = &s.setup.target {
                    s.mask_edits.insert(
                        t.alias.clone(),
                        if s.setup.selected.is_empty() {
                            String::new()
                        } else {
                            raw
                        },
                    );
                    s.source_edits
                        .insert(t.alias.clone(), s.setup.selected.clone());
                }
                s.setup.results = serde_json::from_value(v["results"].clone()).unwrap_or_default();
                s.setup.verified =
                    !s.setup.results.is_empty() && s.setup.results.iter().all(|r| r.2);
                s.setup.saved = true;
                s.setup.entries.clear();
            },
        )
    }

    pub(super) fn close_live(&mut self) {
        if self.setup.file.take().is_none() {
            return;
        }
        self.setup.live = None;
        self.epoch += 1;
        self.revealed = false;
        self.protected = false;
        self.document = None;
        self.picture = None;
        self.preview = Value::Null;
        self.zoom = false;
    }
    fn open_live(&mut self, path: String, reveal: bool, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(t) = self.setup.target.clone() else {
            return;
        };
        let Some(position) = self.setup.visible.iter().position(|&i| {
            let e = &self.setup.entries[i];
            !e.dir && Path::new(&self.setup.path).join(&e.name) == Path::new(&path)
        }) else {
            return;
        };
        self.close_live();
        self.message.clear();
        self.setup.position = position;
        self.setup.located = self
            .setup
            .entries
            .get(self.setup.visible[position])
            .map(|e| e.name.clone());
        let epoch = self.epoch;
        self.setup.file = Some(path.clone());
        self.protected = !reveal && (!self.prefs.auto_preview || requires_reveal(&path));
        self.revealed = reveal;
        self.preview = Value::Null;
        if self.protected {
            cx.notify();
            return;
        }
        let enabled = self.prefs.media_enabled;
        self.job(
            cx,
            worker(move || {
                let session = live::fetch(&t.alias, &t.addr, t.direct, &path)?;
                let view = media::preview(&session, &session.files[0], 0, enabled)?;
                Ok((session, view))
            }),
            move |s, (session, (v, pic)), _| {
                if s.epoch != epoch || s.setup.file.is_none() {
                    return;
                }
                s.epoch += 1;
                if !reveal
                    && (v["kind"] == "SQLite"
                        || v["sensitive"] == true
                        || sensitive_text(v["text"].as_str().unwrap_or_default()))
                {
                    s.protected = true;
                    return;
                }
                s.setup.live = Some(session);
                s.document = document::Document::new(0, s.epoch, &v);
                s.preview = v;
                s.picture = pic;
            },
        );
    }
    fn neighbor(&self, forward: bool) -> Option<String> {
        let form = &self.setup;
        let mut files = form
            .visible
            .iter()
            .enumerate()
            .filter(|(_, i)| !form.entries[**i].dir);
        let (_, i) = if forward {
            files.find(|(pos, _)| *pos > form.position)
        } else {
            files.rfind(|(pos, _)| *pos < form.position)
        }?;
        Some(
            Path::new(&form.path)
                .join(&form.entries[*i].name)
                .to_string_lossy()
                .into_owned(),
        )
    }
    fn live_view(&self, path: &str, cx: &Context<Self>) -> AnyElement {
        let selected = path.to_owned();
        let kind = self.preview["kind"].as_str().unwrap_or_default();
        let mut panel = col()
            .flex_1()
            .gap_3()
            .child(
                row()
                    .child(Icon::new(I::File))
                    .child(div().flex_1().truncate().child(display_path(path)))
                    .when_some(self.setup.live.as_ref(), |b, f| {
                        b.child(self.muted(format!("{} · {}", kind, bytes(f.files[0].bytes))))
                    })
                    .when(!self.busy, |b| {
                        b.when_some(self.neighbor(false), |b, p| {
                            b.child(self.btn(
                                "live-previous",
                                "",
                                I::ChevronLeft,
                                false,
                                cx,
                                move |s, _, cx| s.open_live(p.clone(), false, cx),
                            ))
                        })
                        .when_some(self.neighbor(true), |b, p| {
                            b.child(self.btn(
                                "live-next",
                                "",
                                I::ChevronRight,
                                false,
                                cx,
                                move |s, _, cx| s.open_live(p.clone(), false, cx),
                            ))
                        })
                    })
                    .when(!self.busy && !self.protected, |b| {
                        b.child(self.btn(
                            "reload-live",
                            self.tr("Refresh", "Обновить"),
                            I::RefreshCw,
                            false,
                            cx,
                            move |s, _, cx| s.open_live(selected.clone(), false, cx),
                        ))
                    }),
            )
            .child(div().h(px(1.)).bg(rgb(self.line())));
        let path = path.to_owned();
        if self.protected {
            panel = panel
                .child(self.muted(self.tr(
                    "This file may contain secrets.",
                    "Файл может содержать секретные данные.",
                )))
                .child(row().child(self.btn(
                    "reveal-live",
                    self.tr("Show contents", "Показать содержимое"),
                    I::Eye,
                    false,
                    cx,
                    move |s, _, cx| s.open_live(path.clone(), true, cx),
                )));
        } else if self.document.is_some() {
            panel = panel.child(self.document_view(cx))
        } else if let Some(pic) = &self.picture {
            panel = panel.child(
                gpui::img(pic.clone())
                    .w_full()
                    .flex_1()
                    .min_h_0()
                    .object_fit(gpui::ObjectFit::Contain),
            )
        } else if self.preview.is_null() || kind == "Binary" {
            panel = panel.child(self.muted(if self.busy {
                self.tr("Reading file…", "Чтение файла…")
            } else {
                self.tr("Preview unavailable", "Предпросмотр недоступен")
            }))
        } else {
            panel = panel.child(
                div()
                    .id(("live-text", self.epoch))
                    .flex_1()
                    .overflow_scroll()
                    .child(
                        div()
                            .font_family("Noto Sans Mono")
                            .text_size(rems(0.85))
                            .child(self.preview["text"].as_str().unwrap_or_default().to_owned()),
                    ),
            )
        }
        self.enter(panel, ("live-preview", self.epoch))
    }
    fn setup_switch(
        &self,
        group: usize,
        labels: [(&'static str, I); 2],
        cx: &Context<Self>,
    ) -> Div {
        let selected = if group == 0 {
            self.setup.direct
        } else {
            self.setup.native
        };
        let position = self
            .motion
            .mode_position(group, selected, self.prefs.speed());
        let target = std::rc::Rc::new(std::cell::Cell::new(None::<Bounds<gpui::Pixels>>));
        let paint = target.clone();
        let ink = rgb(self.selection_color());
        row()
            .relative()
            .flex_wrap()
            .gap_1()
            .children(labels.into_iter().enumerate().map(|(i, (text, icon))| {
                let active = selected == (i == 1);
                row()
                    .id(("setup-mode", group * 2 + i))
                    .px_3()
                    .h(rems(2.1))
                    .rounded_md()
                    .cursor_pointer()
                    .text_size(rems(0.82))
                    .text_color(rgb(if active { self.fg() } else { self.dim() }))
                    .child(Icon::new(icon).size(rems(0.96)))
                    .child(text)
                    .on_click(cx.listener(move |s, _, _, cx| {
                        if active || s.busy {
                            return;
                        }
                        let from = s.motion.mode_position(group, selected, s.prefs.speed());
                        s.motion.modes[group] =
                            s.prefs.motion.then(|| (std::time::Instant::now(), from));
                        if group == 0 {
                            s.setup.direct = i == 1
                        } else {
                            s.setup.native = i == 1
                        }
                        cx.notify()
                    }))
            }))
            .on_children_prepainted(move |bounds, _, _| {
                if let [a, b, ..] = bounds.as_slice() {
                    let mut r = *a;
                    r.origin.x += (b.left() - a.left()) * position;
                    r.origin.y += (b.top() - a.top()) * position;
                    r.size.width += (b.size.width - a.size.width) * position;
                    target.set(Some(r));
                }
            })
            .child(
                gpui::canvas(
                    |_, _, _| (),
                    move |_, _, w, _| {
                        if let Some(b) = paint.get() {
                            w.paint_quad(
                                gpui::outline(b, ink, Default::default()).corner_radii(px(6.)),
                            );
                        }
                    },
                )
                .absolute()
                .inset_0(),
            )
    }
    pub(super) fn setup_page(&self, cx: &Context<Self>) -> AnyElement {
        let form = &self.setup;
        if let Some(path) = &form.file {
            return self.live_view(path, cx);
        }
        if form.pending
            && let Some(t) = form.target.clone()
        {
            return col()
                .gap_3()
                .child(row().child(Icon::new(I::Folder)).child(t.alias.clone()))
                .child(if self.busy {
                    self.muted(self.tr("Loading folder…", "Загружаю папку…"))
                        .into_any_element()
                } else {
                    row()
                        .child(self.btn(
                            "retry-list",
                            self.tr("Retry", "Повторить"),
                            I::RefreshCw,
                            false,
                            cx,
                            move |s, _, cx| s.browse_server(t.clone(), String::new(), cx),
                        ))
                        .into_any_element()
                })
                .into_any_element();
        }
        let mut body = self
            .card()
            .bg(gpui::rgba(0))
            .w_full()
            .gap_3()
            .text_size(rems(0.86))
            .flex_shrink_0();
        if let Some(t) = &form.target {
            let legacy = archive::nodes::node(&t.alias).filter(|n| !n.onboarded);
            let masks = form.masks.read(cx).value().to_string();
            let changed = form.original != form.selected || masks != form.original_masks;
            body = body
                .child(
                    row()
                        .gap_2()
                        .child(Icon::new(I::Server).text_color(rgb(self.accent())))
                        .child(
                            div()
                                .text_size(rems(1.05))
                                .font_weight(FontWeight::MEDIUM)
                                .child(t.alias.clone()),
                        )
                        .child(self.muted(&t.addr).flex_1())
                        .child(
                            self.muted(if t.direct { "SSH" } else { "VPN · SSH" })
                                .px_2()
                                .py_1()
                                .rounded_md()
                                .bg(rgb(self.hot())),
                        ),
                )
                .when_some(legacy, |b, n| {
                    b.child(
                        row()
                            .gap_2()
                            .child(
                                Icon::new(I::ShieldCheck)
                                    .size(rems(0.9))
                                    .text_color(rgb(self.dim())),
                            )
                            .child(self.muted(format!(
                                "{} · {}",
                                self.tr("System sources kept", "Системные источники сохранены"),
                                n.sources.len()
                            ))),
                    )
                });
            if form.saved {
                let alias = t.alias.clone();
                let retry = form.results.clone();
                let partial = retry.iter().any(|r| !r.1);
                for (host, ok, test) in &form.results {
                    body = body.child(
                        row()
                            .child(Icon::new(if *test { I::Check } else { I::Server }))
                            .child(host.clone())
                            .child(div().flex_1())
                            .child(self.muted(if !ok {
                                self.tr(
                                    "Install unconfirmed · check SSH and paths",
                                    "Установка не подтверждена · проверьте SSH и пути",
                                )
                            } else if *test {
                                self.tr("Test passed", "Проверка пройдена")
                            } else {
                                self.tr("Installed · test failed", "Установлено · ошибка проверки")
                            })),
                    );
                }
                let state = if partial {
                    self.tr("Check deployment results", "Проверьте результаты установки")
                } else if form.verified {
                    self.tr("Backup verified", "Копия проверена")
                } else {
                    self.tr("Sources saved", "Источники сохранены")
                };
                let detail = if partial {
                    self.tr(
                        "Check failed servers before retrying. Successful installs are kept.",
                        "Успешные установки сохранены. Перед повтором проверьте остальные серверы.",
                    )
                } else if !form.verified {
                    self.tr("Run a test to enable backups. It leaves existing snapshots untouched.","Запустите проверку, чтобы включить копирование. Сохранённые снимки останутся без изменений.")
                } else if t.editing {
                    self.tr(
                        "The next backup will use these paths.",
                        "Следующая копия будет создана с новым набором файлов.",
                    )
                } else {
                    self.tr(
                        "Back up the identity offline and restart Veyra to load the server.",
                        "Сохраните ключ отдельно и перезапустите Veyra, чтобы загрузить профиль.",
                    )
                };
                body = body
                    .child(div().font_weight(FontWeight::MEDIUM).child(state))
                    .child(self.muted(detail))
                    .child(
                        row()
                            .flex_wrap()
                            .when(
                                !form.verified && (t.editing || retry.iter().any(|r| r.1 && !r.2)),
                                |r| {
                                    r.child(self.btn(
                                        "trial-node",
                                        self.tr("Test backup", "Проверить копию"),
                                        I::ShieldCheck,
                                        true,
                                        cx,
                                        move |s, _, cx| {
                                            let alias = alias.clone();
                                            s.setup.verified = false;
                                            s.job(
                                                cx,
                                                {
                                                    let mut status = retry.clone();
                                                    worker(move || {
                                                        if status.is_empty() {
                                                            backup_job(&["trial", &alias])?;
                                                        }
                                                        for (h, installed, passed) in &mut status {
                                                            if *installed && !*passed {
                                                                *passed = backup_job(&["trial", h])
                                                                    .is_ok()
                                                            }
                                                        }
                                                        Ok(status)
                                                    })
                                                },
                                                |s, status, _| {
                                                    s.setup.verified = status.iter().all(|r| r.2);
                                                    s.setup.results = status
                                                },
                                            );
                                        },
                                    ))
                                },
                            )
                            .when(t.editing, |r| {
                                r.child(self.btn(
                                    "done-edit",
                                    self.tr("Back to servers", "К серверам"),
                                    I::ArrowLeft,
                                    form.verified,
                                    cx,
                                    |s, w, cx| s.return_page(w, cx),
                                ))
                            })
                            .when(!t.editing, |r| {
                                r.child(self.btn(
                                    "reload-app",
                                    self.tr("Restart Veyra", "Перезапустить Veyra"),
                                    I::RefreshCw,
                                    false,
                                    cx,
                                    |s, _, cx| {
                                        s.job(
                                            cx,
                                            worker(|| {
                                                #[cfg(unix)]
                                                if sync::system(&[
                                                    "is-active",
                                                    "--quiet",
                                                    sync::UNIT,
                                                ]) && !sync::system(&["try-restart", sync::UNIT])
                                                {
                                                    return Err("Scheduler restart failed".into());
                                                }
                                                Ok(())
                                            }),
                                            |s, _, _cx| {
                                                #[cfg(windows)]
                                                match crate::native::relaunch() {
                                                    Ok(()) => return _cx.quit(),
                                                    Err(e) => {s.message=e.to_string();return}
                                                }
                                                #[cfg(unix)]
                                                use std::os::unix::process::CommandExt;
                                                #[cfg(unix)]
                                                if let Ok(exe) = std::env::current_exe() {
                                                    let _ = Command::new(exe).exec();
                                                }
                                                #[cfg(unix)]
                                                {s.message = "Restart Veyra manually".into();}
                                            },
                                        )
                                    },
                                ))
                            }),
                    );
            } else if form.review {
                body = body
                    .when(!t.editing, |b| {
                        b.child(self.muted(if form.native {
                            "Native · bubblewrap"
                        } else {
                            "Docker"
                        }))
                        .children(form.batch.iter().map(|(h, a)| {
                            row()
                                .child(Icon::new(I::Server))
                                .child(h.clone())
                                .child(self.muted(a))
                        }))
                    })
                    .child(self.tr("Review selected paths", "Проверьте выбранные пути"))
                    .child(self.muted(self.tr(
                        "Check the selected folders for credentials before saving.",
                        "Проверьте, нет ли в выбранных папках паролей и ключей.",
                    )))
                    .when(form.selected.is_empty(), |r| {
                        r.child(self.tr(
                            "Remove all additional paths",
                            "Убрать все дополнительные пути",
                        ))
                    })
                    .children(form.selected.iter().map(|p| {
                        row()
                            .gap_2()
                            .child(Icon::new(I::Check))
                            .child(display_path(p))
                    }))
                    .children(
                        form.original
                            .difference(&form.selected)
                            .map(|p| self.muted(format!("−  {}", display_path(p)))),
                    )
                    .when_some(form.estimate, |r, (n, b)| {
                        r.child(self.muted(format!(
                            "{} · {n} · {}",
                            self.tr("Files before compression", "Файлов до сжатия"),
                            bytes(b)
                        )))
                    })
                    .when(!form.selected.is_empty() && !masks.is_empty(), |r| {
                        r.child(
                            self.muted(format!("{} · {masks}", self.tr("Exclude", "Исключить"))),
                        )
                    })
                    .child(row().flex_wrap().child(div().flex_1()).child(self.btn(
                        "save-node",
                        if t.editing {
                            self.tr("Update sources", "Сохранить выбор")
                        } else {
                            self.tr("Install and test", "Установить и проверить")
                        },
                        I::Check,
                        true,
                        cx,
                        |s, _, cx| s.plan_server(false, cx),
                    )));
            } else {
                let up = Path::new(&form.path)
                    .parent()
                    .and_then(Path::to_str)
                    .unwrap_or(&form.path)
                    .to_string();
                let target = t.clone();
                let can_save = changed && (!form.selected.is_empty() || legacy.is_some());

                body = body.child(
                    row()
                        .flex_wrap()
                        .gap_1()
                        .child(self.places(&t.alias, true, &form.path, cx))
                        .children(
                            [
                                ("", I::Folder, self.tr("Home", "Домой")),
                                ("/", I::Server, self.tr("Entire server", "Весь сервер")),
                            ]
                            .into_iter()
                            .enumerate()
                            .map(|(i, (dest, icon, label))| {
                                let target = t.clone();
                                self.btn(
                                    ("source-root", i),
                                    label,
                                    icon,
                                    form.path.starts_with('/') == (i == 1),
                                    cx,
                                    move |s, w, cx| {
                                        s.setup.filter.update(cx, |v, cx| v.set_value("", w, cx));
                                        s.browse_server(target.clone(), dest.into(), cx)
                                    },
                                )
                            }),
                        ),
                );
                body = body
                    .child(
                        row()
                            .gap_2()
                            .child(self.btn(
                                if form.path.is_empty() || form.path == "/" {
                                    "remote-refresh"
                                } else {
                                    "remote-up"
                                },
                                "",
                                if form.path.is_empty() || form.path == "/" {
                                    I::RefreshCw
                                } else {
                                    I::ArrowUp
                                },
                                false,
                                cx,
                                move |s, w, cx| {
                                    s.setup.filter.update(cx, |v, cx| v.set_value("", w, cx));
                                    s.browse_server(target.clone(), up.clone(), cx)
                                },
                            ))
                            .child(self.address_bar(cx))
                            .child(
                                div().w(relative(0.30)).max_w(rems(24.)).child(
                                    Input::new(&form.filter)
                                        .focus_bordered(false)
                                        .prefix(Icon::new(I::Search))
                                        .cleanable(true),
                                ),
                            ),
                    )
                    .child(
                        row()
                            .min_h(rems(2.4))
                            .flex_wrap()
                            .pb_1()
                            .border_b_1()
                            .border_color(rgb(self.line()))
                            .child(div().flex_1().child(format!(
                                "{} {}   ·   {} {}",
                                self.tr("Items", "Объектов"),
                                form.visible.len(),
                                self.tr("Selected", "Выбрано"),
                                form.selected.len()
                            )))
                            .child(self.btn(
                                "only-selected",
                                self.tr("Selected", "Выбранные"),
                                I::ListFilter,
                                form.only_selected,
                                cx,
                                |s, _, cx| {
                                    s.setup.only_selected ^= true;
                                    s.setup.refilter(cx);
                                },
                            ))
                            .when(changed, |r| {
                                r.child(self.btn(
                                    "reset-picks",
                                    self.tr("Reset", "Сбросить"),
                                    I::RotateCcw,
                                    false,
                                    cx,
                                    |s, w, cx| {
                                        s.setup.estimate = None;
                                        s.setup.selected = s.setup.original.clone();
                                        let orig = s.setup.original_masks.clone();
                                        s.setup.masks.update(cx, |v, cx| v.set_value(orig, w, cx));
                                        s.setup.refilter(cx)
                                    },
                                ))
                            })
                            .when(can_save, |r| {
                                r.child(self.btn(
                                    "review-node",
                                    self.tr("Review", "Продолжить"),
                                    I::ChevronRight,
                                    true,
                                    cx,
                                    |s, _, _| s.setup.review = true,
                                ))
                            }),
                    )
                    .when(!form.selected.is_empty(), |r| {
                        r.child(
                            row()
                                .flex_wrap()
                                .child(self.muted(
                                    self.tr("Exclude inside folders", "Исключить внутри папок"),
                                ))
                                .child(
                                    div().flex_1().min_w(rems(10.)).child(
                                        Input::new(&form.masks)
                                            .focus_bordered(false)
                                            .cleanable(true),
                                    ),
                                )
                                .child(self.btn(
                                    "estimate",
                                    self.tr("Estimate size", "Оценить объём"),
                                    I::RefreshCw,
                                    false,
                                    cx,
                                    |s, _, cx| s.plan_server(true, cx),
                                )),
                        )
                        .when_some(form.estimate, |r, (n, b)| {
                            r.child(self.muted(format!(
                                "{} · {n} {} · {}",
                                bytes(b),
                                self.tr("files", "файлов"),
                                self.tr(
                                    "Selected paths before compression",
                                    "Выбранные пути до сжатия"
                                )
                            )))
                        })
                    })
                    .when(form.visible.is_empty(), |r| {
                        r.child(self.muted(self.tr("No matching files", "Нет подходящих файлов")))
                    })
                    .child(
                        uniform_list(
                            "remote-entries",
                            form.visible.len(),
                            cx.processor(|s, range: std::ops::Range<usize>, _, cx| {
                                let count = range.len();
                                range
                                    .enumerate()
                                    .map(|(position, index)| {
                                        let i = s.setup.visible[index];
                                        let e = &s.setup.entries[i];
                                        let path = if s.setup.path.is_empty() {
                                            e.name.clone()
                                        } else {
                                            format!(
                                                "{}/{}",
                                                s.setup.path.trim_end_matches('/'),
                                                e.name
                                            )
                                        };
                                        let pick = path.clone();
                                        let selected = s.setup.selected.contains(&path);
                                        let parent =
                                            s.setup.selected.iter().find_map(|p| {
                                                Path::new(&path).strip_prefix(p).ok()
                                            });
                                        let covered = !selected && parent.is_some();
                                        let excluded = covered
                                            && parent.is_some_and(|p| {
                                                excluded_by(p, &s.setup.masks.read(cx).value())
                                            });
                                        row()
                                            .opacity(s.row_opacity(position, count))
                                            .h(rems(2.4))
                                            .w_full()
                                            .rounded_md()
                                            .px_1()
                                            .id(("source-row", i))
                                            .border_1()
                                            .border_color(gpui::rgba(0))
                                            .when(
                                                selected
                                                    || s.setup.located.as_ref() == Some(&e.name),
                                                |r| {
                                                    r.border_color(rgb(s.selection_color()))
                                                        .font_weight(FontWeight::MEDIUM)
                                                },
                                            )
                                            .when(
                                                !selected
                                                    && s.setup.located.as_ref() != Some(&e.name),
                                                |r| r.hover(|r| r.border_color(rgb(s.line()))),
                                            )
                                            .overflow_hidden()
                                            .child(div().w(rems(3.)).when(
                                                !matches!(
                                                    path.as_str(),
                                                    ".config" | ".local" | "/.config" | "/.local"
                                                ),
                                                |r| {
                                                    r.child(s.btn(
                                                        ("select-source", i),
                                                        "",
                                                        if excluded {
                                                            I::X
                                                        } else if selected || covered {
                                                            I::SquareCheck
                                                        } else {
                                                            I::Square
                                                        },
                                                        selected,
                                                        cx,
                                                        move |s, _, cx| {
                                                            if !covered {
                                                                s.setup.toggle(pick.clone());
                                                                if s.setup.only_selected {
                                                                    s.setup.refilter(cx)
                                                                }
                                                            }
                                                        },
                                                    ))
                                                },
                                            ))
                                            .child({
                                                let dir = e.dir;
                                                let tip = display_path(&path);
                                                row()
                                                    .id(("open-source", i))
                                                    .flex_1()
                                                    .min_w_0()
                                                    .h_full()
                                                    .px_2()
                                                    .rounded_md()
                                                    .cursor_pointer()
                                                    .child(
                                                        Icon::new(if dir {
                                                            I::Folder
                                                        } else {
                                                            I::File
                                                        })
                                                        .size(rems(1.)),
                                                    )
                                                    .child(
                                                        div()
                                                            .flex_1()
                                                            .truncate()
                                                            .child(e.name.clone()),
                                                    )
                                                    .when(covered, |r| {
                                                        r.child(s.muted(if excluded {
                                                            s.tr(
                                                                "Excluded by mask",
                                                                "По маске исключено",
                                                            )
                                                        } else {
                                                            s.tr("Included", "В составе папки")
                                                        }))
                                                    })
                                                    .when(dir, |r| {
                                                        r.child(
                                                            Icon::new(I::ChevronRight)
                                                                .size(rems(1.)),
                                                        )
                                                    })
                                                    .tooltip(move |w, cx| {
                                                        gpui_component::tooltip::Tooltip::new(
                                                            tip.clone(),
                                                        )
                                                        .build(w, cx)
                                                    })
                                                    .on_click(cx.listener(move |s, _, w, cx| {
                                                        if s.busy {
                                                            return;
                                                        }
                                                        if dir {
                                                            if let Some(t) = s.setup.target.clone()
                                                            {
                                                                s.setup
                                                                    .filter
                                                                    .update(cx, |v, cx| {
                                                                        v.set_value("", w, cx)
                                                                    });
                                                                s.browse_server(t, path.clone(), cx)
                                                            }
                                                        } else {
                                                            s.open_live(path.clone(), false, cx)
                                                        }
                                                        cx.notify()
                                                    }))
                                            })
                                    })
                                    .map(|item| div().py(px(1.)).child(item))
                                    .collect()
                            }),
                        )
                        .track_scroll(&form.scroll)
                        .h(rems(17.))
                        .flex_shrink_0(),
                    )
                    .when(!form.selected.is_empty(), |r| {
                        r.child(
                            self.muted(self.tr("Included paths", "Выбранные пути"))
                                .pt_2()
                                .border_t_1()
                                .border_color(rgb(self.line())),
                        )
                    })
                    .children(form.selected.iter().enumerate().map(|(i, p)| {
                        let pick = p.clone();
                        row()
                            .gap_2()
                            .child(Icon::new(I::Check).text_color(rgb(self.accent())))
                            .child(div().flex_1().truncate().child(display_path(p)))
                            .child(self.btn(
                                ("remove-pick", i),
                                "",
                                I::X,
                                false,
                                cx,
                                move |s, _, cx| {
                                    s.setup.estimate = None;
                                    s.setup.selected.remove(&pick);
                                    s.setup.refilter(cx);
                                },
                            ))
                    }));
            }
        } else {
            body=body.p_5().gap_4()
                .child(row().child(Icon::new(I::Server)).child(div().font_weight(FontWeight::MEDIUM).child(self.tr("Linux server","Linux-сервер"))))
                .child(self.muted(self.tr("Verify the host key and configure SSH key authentication first.","Перед подключением проверьте ключ сервера и настройте вход по SSH-ключу.")))
                .child(row().gap_2().child(col().flex_1().gap_1().child(self.tr("SSH alias","Псевдоним SSH")).child(Input::new(&form.alias).focus_bordered(false)))
                .child(col().flex_1().gap_1().child(self.tr("IPv4 and port","IPv4 и порт")).child(Input::new(&form.addr).focus_bordered(false))).when(!form.extra.is_empty(),|r|r.child(div().w(rems(2.)))))
                .children(form.extra.iter().enumerate().map(|(i,(host,addr))|row().gap_2().child(div().flex_1().child(Input::new(host).focus_bordered(false))).child(div().flex_1().child(Input::new(addr).focus_bordered(false))).child(self.btn(("drop-target",i),"",I::X,false,cx,move|s,_,cx|{s.setup.extra.remove(i);cx.notify()}))))
                .when(form.extra.len()<15,|b|b.child(row().child(self.btn("another",self.tr("Add another server","Ещё сервер"),I::Plus,false,cx,|s,w,cx|{s.setup.extra.push((input(w,cx,"SSH"),input(w,cx,"IPv4:22")));cx.notify()}))))
                .when(!form.extra.is_empty(),|b|b.child(self.muted(self.tr("Browse the first server. All servers receive the same paths and filters.","Выбор файлов на первом сервере. Пути и фильтры применятся ко всем серверам."))))
                .child(div().pt_3().border_t_1().border_color(rgb(self.line())).font_weight(FontWeight::MEDIUM).child(self.tr("Connection mode","Способ подключения")))
                .child(self.setup_switch(0,[("VPN + SSH",I::ShieldCheck),(self.tr("SSH without VPN","SSH без VPN"),I::Server)],cx))
                .child(self.muted(if form.direct{self.tr("Uses existing SSH directly. No VPN route check. No ports will be opened.","Прямое соединение SSH без проверки маршрута VPN. Новые порты не открываются.")}else{self.tr("Only through the configured VPN. No direct fallback.","Только через выбранный VPN. При разрыве прямого подключения не будет.")}))
                .child(div().pt_3().border_t_1().border_color(rgb(self.line())).font_weight(FontWeight::MEDIUM).child(self.tr("Collector","Сборщик копий")))
                ;
            #[cfg(windows)]
            {body=body.child(row().gap_2().child(col().flex_1().gap_1().child(self.tr("SSH user","Пользователь SSH")).child(Input::new(&form.user).focus_bordered(false)))
                .when(!form.direct,|r|r.child(col().flex_1().gap_1().child(self.tr("VPN adapter","Адаптер VPN")).child(Input::new(&form.adapter).focus_bordered(false)))));}
            #[cfg(windows)]
            {
                body = body.child(row().child(self.btn(
                    "import-ssh-alias", self.tr("Fill from SSH alias", "Заполнить по псевдониму SSH"),
                    I::ArrowDownUp, false, cx, |s, w, cx| {
                        let alias = s.setup.alias.read(cx).value();
                        let Some((addr, user)) = crate::connect::import_alias(alias.trim()) else {
                            s.message = s.tr("No literal IPv4 for this alias in .ssh/config", "В .ssh/config нет IPv4 для этого псевдонима").into();
                            cx.notify();
                            return;
                        };
                        s.setup.addr.update(cx, |v, cx| v.set_value(addr, w, cx));
                        if let Some(user) = user {
                            s.setup.user.update(cx, |v, cx| v.set_value(user, w, cx));
                        }
                        s.message.clear();
                        cx.notify();
                    },
                )));
            }
            body=body.child(self.setup_switch(1,[("Docker",I::Server),(self.tr("Native","Нативный"),I::Monitor)],cx))
                .child(self.muted(if form.native{self.tr("Requires bubblewrap and access to the files as the SSH user.","Нужны bubblewrap и права SSH-пользователя на чтение файлов.")}else{self.tr("Requires Docker access. Runs only during collection.","Нужен доступ к Docker. Контейнер запускается на время копирования.")}))
                .child(row().justify_end().child(self.btn("connect",self.tr("Browse files","Выбрать файлы"),I::Folder,true,cx,|s,_,cx|{
                    let alias=s.setup.alias.read(cx).value().trim().to_string();
                    let addr=s.setup.addr.read(cx).value().trim().to_string();
                    if !archive::nodes::valid_name(&alias){s.message=s.tr("Check the SSH alias","Проверьте псевдоним SSH").into();return}
                    if archive::nodes::node(&alias).is_some(){s.message=s.tr("Server already configured","Сервер уже добавлен").into();return}
                    if archive::nodes::endpoint(&addr).is_err(){s.message=s.tr("Check the IPv4 address and port","Проверьте IPv4-адрес и порт").into();return}
                    let mut batch=vec![(alias.clone(),addr.clone())];
                    for (h,a) in &s.setup.extra{
                        let h=h.read(cx).value().trim().to_owned();let a=a.read(cx).value().trim().to_owned();
                        if !archive::nodes::valid_name(&h)||archive::nodes::node(&h).is_some()||archive::nodes::endpoint(&a).is_err()||batch.iter().any(|(x,y)|x==&h || archive::nodes::endpoint(y).ok()==archive::nodes::endpoint(&a).ok()){
                            s.message=s.tr("Check server names, addresses and duplicates","Проверьте имена, адреса и повторы серверов").into();return
                        }
                        batch.push((h,a))
                    }
                    #[cfg(windows)]
                    if let Err(e)=crate::native::connection(s.setup.user.read(cx).value().trim(),s.setup.adapter.read(cx).value().trim(),s.setup.direct){s.message=e;return}
                    s.setup.batch=batch;
                    s.setup.selected.clear();s.setup.estimate=None;s.browse_server(Target{alias,addr,direct:s.setup.direct,editing:false},String::new(),cx)
                })));
        }
        col()
            .id("setup-page")
            .overflow_y_scroll()
            .child(body)
            .into_any_element()
    }

    pub(super) fn schedule_rows(&self, width: f32, cx: &Context<Self>) -> impl IntoElement {
        col()
            .gap(rems(if self.prefs.compact { 0.4 } else { 0.75 }))
            .children(archive::HOSTS.iter().enumerate().map(|(i, &h)| {
                let plan = &self.data.info["schedules"][h];
                let days = plan["days"].as_u64().unwrap_or(1);
                let hour = plan["hour"].as_u64().unwrap_or(0);
                let mut intervals = vec![1, 2, 3, 5, 7, 14, 30, days];
                intervals.sort_unstable();
                intervals.dedup();
                let n = archive::nodes::node(h).unwrap();
                let open = self.expanded_server == Some(i);
                let limit = self.limit(h);
                let mut limits = vec![5, 7, 10, 14, 21, 30, 60, 90, 180, 365, limit];
                limits.sort_unstable();
                limits.dedup();
                let mode = if self.data.status["domains"]
                    .as_array()
                    .is_some_and(|a| a.iter().any(|v| v == h))
                {
                    "mTLS"
                } else if n.direct_ssh {
                    "SSH"
                } else {
                    "VPN · SSH"
                };
                let frequency = if days == 1 {
                    self.tr("Daily", "Ежедневно").to_string()
                } else {
                    format!(
                        "{} {} {}",
                        self.tr("Every", "Каждые"),
                        days,
                        self.tr("days", "дн.")
                    )
                };
                let summary = format!(
                    "{mode}   ·   {frequency} {hour:02}:00   ·   {} {limit}",
                    self.tr("Limit", "Лимит")
                );
                let copies = self
                    .data
                    .copies
                    .iter()
                    .filter(|c| c.host == h)
                    .collect::<Vec<_>>();
                let header = row()
                    .gap_2()
                    .flex_wrap()
                    .child(
                        row()
                            .when(width < 40., |r| r.w_full().flex_shrink_0())
                            .when(width >= 40., |r| r.flex_1().min_w_0())
                            .gap_3()
                            .id(("expand-server", i))
                            .cursor_pointer()
                            .child(
                                div()
                                    .p_2()
                                    .rounded_md()
                                    .border_1()
                                    .border_color(rgb(self.line()))
                                    .child(Icon::new(I::Server).size(rems(1.))),
                            )
                            .child(
                                col()
                                    .flex_1()
                                    .gap_1()
                                    .child(div().font_weight(FontWeight::MEDIUM).child(h))
                                    .child(self.muted(summary)),
                            )
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.toggle_server(i);
                                cx.notify()
                            })),
                    )
                    .when(width >= 61., |r| {
                        r.child(
                            col()
                                .w(rems(if width >= 78. { 16. } else { 11. }))
                                .gap_1()
                                .child(
                                    self.muted(
                                        copies
                                            .first()
                                            .map(|c| format!("{} · {}", c.date, bytes(c.bytes)))
                                            .unwrap_or_else(|| {
                                                self.tr("No snapshots", "Нет снимков").into()
                                            }),
                                    ),
                                )
                                .child(self.versions(i, &copies, limit, cx)),
                        )
                    })
                    .when(
                        archive::nodes::pending(h).try_exists().unwrap_or(true),
                        |r| {
                            r.child(self.btn(
                                ("retry-trial", i),
                                self.tr("Test backup", "Проверить"),
                                I::ShieldCheck,
                                true,
                                cx,
                                move |s, _, cx| {
                                    s.job(
                                        cx,
                                        worker(move || backup_job(&["trial", h])),
                                        |s, _, _| s.message = s.tr("Verified", "Проверено").into(),
                                    );
                                },
                            ))
                        },
                    )
                    .when(n.address.is_some(), |r| {
                        r.child(self.btn(
                            ("edit-node", i),
                            self.tr("Files", "Файлы"),
                            I::Folder,
                            false,
                            cx,
                            move |s, w, cx| {
                                s.start_setup(w, cx);
                                if let Some(addr) = n.address {
                                    s.setup.selected =
                                        s.source_edits.get(h).cloned().unwrap_or_else(|| {
                                            n.selection().iter().cloned().collect()
                                        });
                                    s.setup.original = s.setup.selected.clone();
                                    let masks = s
                                        .mask_edits
                                        .get(h)
                                        .cloned()
                                        .unwrap_or_else(|| n.excludes.join(", "));
                                    s.setup.original_masks = masks.clone();
                                    s.setup.masks.update(cx, |v, cx| v.set_value(masks, w, cx));
                                    s.browse_server(
                                        Target {
                                            alias: h.into(),
                                            addr: format!("{}:{}", addr, n.port.unwrap_or(22)),
                                            direct: n.direct_ssh,
                                            editing: true,
                                        },
                                        String::new(),
                                        cx,
                                    )
                                }
                            },
                        ))
                    })
                    .child(self.btn(
                        ("server-options", i),
                        self.tr("Settings", "Настройки"),
                        if open { I::ChevronUp } else { I::ChevronDown },
                        open,
                        cx,
                        move |s, _, _| s.toggle_server(i),
                    ));
                let setting =
                    |label: &'static str| row().min_h(rems(2.6)).child(div().flex_1().child(label));
                self.card()
                    .opacity(self.row_opacity(i, archive::HOSTS.len()))
                    .py(rems(if self.prefs.compact { 0.55 } else { 1.05 }))
                    .px(rems(if width >= 61. { 1.25 } else { 0.9 }))
                    .flex_shrink_0()
                    .child(header)
                    .when(open || self.motion.folds.contains_key(&i), |b| {
                        b.child(
                            self.reveal(
                                col()
                                    .pt_2()
                                    .border_t_1()
                                    .border_color(rgb(self.line()))
                                    .child(
                                        col()
                                            .gap_2()
                                            .py_2()
                                            .child(div().font_weight(FontWeight::MEDIUM).child(
                                                self.tr("Server note", "Комментарий к серверу"),
                                            ))
                                            .child(if self.editing_comment.as_deref() == Some(h) {
                                                row()
                                                    .flex_wrap()
                                                    .child(
                                                        div().flex_1().min_w(rems(10.)).child(
                                                            Input::new(&self.comment)
                                                                .focus_bordered(false)
                                                                .cleanable(true),
                                                        ),
                                                    )
                                                    .child(self.btn(
                                                        "save-comment",
                                                        self.tr("Save", "Сохранить"),
                                                        I::Check,
                                                        true,
                                                        cx,
                                                        |s, _, cx| s.save_comment(cx),
                                                    ))
                                                    .child(self.btn(
                                                        "cancel-comment",
                                                        self.tr("Cancel", "Отмена"),
                                                        I::X,
                                                        false,
                                                        cx,
                                                        |s, _, _| s.editing_comment = None,
                                                    ))
                                            } else {
                                                let note =
                                                    self.prefs.comments.get(h).unwrap_or(&n.role);
                                                row()
                                                    .child(div().flex_1().min_w_0().child(
                                                        if note.is_empty() {
                                                            self.tr(
                                                                "Shown on Overview",
                                                                "Отображается на главной",
                                                            )
                                                            .to_string()
                                                        } else {
                                                            note.clone()
                                                        },
                                                    ))
                                                    .child(self.btn(
                                                        ("edit-comment", i),
                                                        self.tr("Edit", "Изменить"),
                                                        I::Pencil,
                                                        false,
                                                        cx,
                                                        move |s, w, cx| {
                                                            let text = s
                                                                .prefs
                                                                .comments
                                                                .get(h)
                                                                .cloned()
                                                                .or_else(|| {
                                                                    archive::nodes::node(h)
                                                                        .map(|n| n.role.clone())
                                                                })
                                                                .unwrap_or_default();
                                                            s.editing_comment = Some(h.into());
                                                            s.comment.update(cx, |v, cx| {
                                                                v.set_value(text, w, cx);
                                                                v.focus(w, cx)
                                                            });
                                                        },
                                                    ))
                                            }),
                                    )
                                    .child(
                                        div()
                                            .pt_3()
                                            .border_t_1()
                                            .border_color(rgb(self.line()))
                                            .font_weight(FontWeight::MEDIUM)
                                            .child(
                                                self.tr(
                                                    "Backup schedule",
                                                    "Расписание копирования",
                                                ),
                                            ),
                                    )
                                    .child(
                                        setting(self.tr("Backup interval", "Периодичность")).child(
                                            self.picker(
                                                ("days", i),
                                                &days.to_string(),
                                                intervals
                                                    .into_iter()
                                                    .map(|d| {
                                                        (
                                                            d.to_string(),
                                                            format!(
                                                                "{} {}",
                                                                d,
                                                                self.tr("d", "дн.")
                                                            ),
                                                        )
                                                    })
                                                    .collect(),
                                                cx,
                                                move |s, d, _, cx| {
                                                    s.set_schedule(h, d, hour.to_string(), cx)
                                                },
                                            ),
                                        ),
                                    )
                                    .child(
                                        setting(self.tr("Start time", "Время начала")).child(
                                            self.picker(
                                                ("hour", i),
                                                &hour.to_string(),
                                                (0..24)
                                                    .map(|v| (v.to_string(), format!("{v:02}:00")))
                                                    .collect(),
                                                cx,
                                                move |s, v, _, cx| {
                                                    s.set_schedule(h, days.to_string(), v, cx)
                                                },
                                            ),
                                        ),
                                    )
                                    .child(
                                        setting(
                                            self.tr("Snapshots to keep", "Сколько копий хранить"),
                                        )
                                        .child(
                                            self.picker(
                                                ("keep", i),
                                                &limit.to_string(),
                                                limits
                                                    .into_iter()
                                                    .map(|v| (v.to_string(), v.to_string()))
                                                    .collect(),
                                                cx,
                                                move |s, value, _, cx| {
                                                    s.job(
                                                        cx,
                                                        worker(move || {
                                                            backup_job(&["retention", h, &value])
                                                        }),
                                                        move |s, v, cx| {
                                                            s.data.info["retention"][h] = v;
                                                            s.message = s
                                                                .tr(
                                                                    "Retention saved",
                                                                    "Лимит сохранён",
                                                                )
                                                                .into();
                                                            s.refresh(cx)
                                                        },
                                                    )
                                                },
                                            ),
                                        ),
                                    )
                                    .child(self.muted(self.tr(
                                        "Old copies are removed after the next verified backup.",
                                        "Лишние копии удаляются после проверки следующего снимка.",
                                    )))
                                    .pb_2(),
                                i,
                            ),
                        )
                    })
            }))
    }
    fn set_schedule(
        &mut self,
        h: &'static str,
        days: String,
        hour: String,
        cx: &mut Context<Self>,
    ) {
        self.job(
            cx,
            worker(move || backup_job(&["schedule", h, &days, &hour])),
            move |s, v, _| {
                s.data.info["schedules"][h] = v;
                s.message = s.tr("Schedule saved", "Расписание сохранено").into();
            },
        )
    }
}

// Case-sensitive basename glob with '*' as the only metacharacter.
fn mask_matches(name: &str, pattern: &str) -> bool {
    let Some((head, rest)) = pattern.split_once('*') else {
        return name == pattern;
    };
    let Some(mut name) = name.strip_prefix(head) else {
        return false;
    };
    let mut parts = rest.split('*');
    let Some(name_end) = name.strip_suffix(parts.next_back().unwrap()) else {
        return false;
    };
    name = name_end;
    parts.all(|part| {
        if let Some((_, tail)) = name.split_once(part) {
            name = tail;
            true
        } else {
            false
        }
    })
}

fn excluded_by(relative: &Path, raw: &str) -> bool {
    relative.iter().filter_map(|s| s.to_str()).any(|name| {
        raw.split(',')
            .map(str::trim)
            .any(|mask| mask_matches(name, mask))
    })
}
