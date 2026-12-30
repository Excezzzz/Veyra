use super::*;
#[path = "document.rs"]
mod document;
#[path = "explorer.rs"]
mod explorer;
#[path = "live.rs"]
mod live;
#[path = "places.rs"]
mod places;
#[path = "recovery.rs"]
mod recovery;
#[path = "setup.rs"]
mod setup;
use gpui::{
    Animation, AnimationExt, AnyElement, Bounds, Context, Div, Entity, FontWeight, Window,
    WindowBounds, WindowOptions, div, prelude::*, px, relative, rems, rgb, size, uniform_list,
};
use gpui_component::calendar::{Calendar, CalendarEvent, CalendarState, Date, Matcher};
use gpui_component::scroll::ScrollableElement;
use gpui_component::{
    Icon, Root, Theme, ThemeMode,
    input::{Input, InputEvent, InputState, Textarea, TextareaState},
};
use gpui_kit_assets::IconName as I;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap},
    fs,
    time::Duration,
};
const COLORS: [u32; 6] = [0xa5afff, 0x78c4ff, 0x62d8bd, 0xffbf75, 0xff91ae, 0xd8d8d8];
#[derive(Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Prefs {
    language: String,
    theme: usize,
    accent: usize,
    compact: bool,
    auto_updates: bool,
    auto_install: bool,
    auto_preview: bool,
    media_enabled: bool,
    close_to_tray: bool,
    period: usize,
    show_totals: bool,
    wrap: bool,
    folded: bool,
    scale: i32,
    motion: bool,
    motion_speed: u16,
    stars: Vec<String>,
    comments: BTreeMap<String, String>,
    places: BTreeMap<String, Vec<String>>,
}
impl Default for Prefs {
    fn default() -> Self {
        Self {
            language: "en".into(),
            theme: 0,
            accent: 5,
            compact: false,
            auto_updates: false,
            auto_install: false,
            auto_preview: true,
            media_enabled: true,
            close_to_tray: true,
            period: 7,
            show_totals: false,
            wrap: true,
            folded: false,
            scale: 110,
            motion: true,
            motion_speed: 100,
            stars: vec![],
            comments: Default::default(),
            places: Default::default(),
        }
    }
}
pub(super) fn auto_install_enabled() -> bool {
    let prefs = Prefs::load();
    prefs.auto_updates && prefs.auto_install
}
impl Prefs {
    fn speed(&self) -> f32 {
        self.motion_speed.clamp(50, 200) as f32 / 100.
    }
    fn duration(&self, ms: u64) -> Duration {
        Duration::from_millis(ms).div_f32(self.speed())
    }

    fn path() -> std::path::PathBuf {
        archive::home().join(".config/statusnik-backup/interface.json")
    }
    fn load() -> Self {
        if let Ok(data) = fs::read(Self::path()) {
            if let Ok(p) = serde_json::from_slice(&data) {
                return p;
            }
        }
        Self::default()
    }
    fn save(&self) -> std::io::Result<()> {
        let path = Self::path();
        let f = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
        serde_json::to_writer(&f, self)?;
        f.persist(path)?;
        Ok(())
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Home,
    History,
    Activity,
    Keys,
    Settings,
    SetupPage,
    Files,
    Restore,
    Rotate,
}
use Page::*;
#[derive(Clone)]
struct Row {
    label: String,
    dir: bool,
    index: usize,
    bytes: u64,
}
#[derive(Default)]
struct Data {
    seen: BTreeMap<String, std::collections::BTreeSet<String>>,
    disk: HashMap<String, usize>,
    copies: Vec<CopyInfo>,
    safeguards: Vec<CopyInfo>,
    events: Vec<catalog::Event>,
    event_hosts: std::collections::BTreeSet<String>,
    stamps: Vec<String>,
    saved: Vec<String>,
    deltas: Vec<Option<i128>>,
    distribution: Vec<u64>,
    info: Value,
    status: Value,
}
#[derive(Default)]
struct Motion {
    rail: std::rc::Rc<RailMarker>,
    modes: [Option<(std::time::Instant,f32)>;2],
    chart_selector: [Option<(std::time::Instant, f32)>; 2],
    tab: Option<(std::time::Instant, [f32; 4])>,
    summary: Option<(usize, bool, bool, bool)>,
    summary_start: Option<std::time::Instant>,
    rows: Option<std::time::Instant>,
    folds: BTreeMap<usize, Fold>,
    totals: Option<std::time::Instant>,
    chart: Option<std::time::Instant>,
    grid: Option<std::time::Instant>,
    theme: Option<(std::time::Instant, f32)>,
    darkness: f32,
    ready: bool,
}
struct Fold {
    start: std::time::Instant,
    from: f32,
    height: std::rc::Rc<std::cell::Cell<f32>>,
}
impl Fold {
    fn fraction(&self, open: bool, speed: f32) -> f32 {
        let t = ease(self.start.elapsed().as_secs_f32() * speed / 0.22);
        self.from + (u8::from(open) as f32 - self.from) * t
    }
}
fn revealed_share(offset: f32, share: f32, progress: f32) -> f32 {
    (progress - offset).clamp(0., share)
}
fn ease(t: f32) -> f32 {
    1. - (1. - t.clamp(0., 1.)).powi(3)
}
fn wave(elapsed: f32, index: usize, count: usize, spread: f32, duration: f32) -> f32 {
    ease((elapsed - spread * index as f32 / count.saturating_sub(1).max(1) as f32) / duration)
}
#[derive(Default)]
struct RailMarker {
    target: std::cell::Cell<Option<(usize, Bounds<gpui::Pixels>)>>,
    state: std::cell::Cell<Option<(usize, f32, f32, std::time::Instant)>>,
}
impl RailMarker {
    fn paint(&self, w: &mut Window, speed: f32, ink: gpui::Rgba) {
        let Some((id, mut bounds)) = self.target.take() else {
            self.state.set(None);
            return;
        };
        let goal = f32::from(bounds.top());
        let now = std::time::Instant::now();
        let (last, mut y, mut velocity, time) = self.state.get().unwrap_or((id, goal, 0., now));
        // Retarget from the last painted frame. Scrolling a settled row tracks it exactly.
        if speed == 0. || (id == last && velocity == 0.) {
            y = goal;
            velocity = 0.;
        } else {
            let dt = if id != last { 0.001 } else { (now-time).as_secs_f32().min(0.06)*speed };
            let delta = y-goal;
            let impulse = (velocity+delta*30.)*dt;
            let decay = (-30.*dt).exp();
            y = goal+(delta+impulse)*decay;
            velocity = (velocity-30.*impulse)*decay;
            if (goal-y).abs() < 0.12 && velocity.abs() < 4. {
                y = goal;
                velocity = 0.;
            } else {
                w.request_animation_frame();
            }
        }
        self.state.set(Some((id,y,velocity,now)));
        bounds.origin.y=px(y);
        w.paint_quad(gpui::outline(bounds,ink,Default::default()).corner_radii(px(6.)));
    }
}
fn row_fade(ms: f32, index: usize, count: usize) -> f32 {
    let spread = (count.saturating_sub(1) as f32 * 22.).min(120.);
    let delay = spread * index as f32 / count.saturating_sub(1).max(1) as f32;
    let t = ((ms - delay) / 170.).clamp(0., 1.);
    0.48 + 0.52 * t * t * (3. - 2. * t)
}
fn grid_fade(ms: f32, week: usize, day: usize, weeks: usize) -> f32 {
    // A soft wave fans out from the middle row without moving click targets.
    let phase = week as f32 / weeks.saturating_sub(1).max(1) as f32;
    let delay = phase * 210. + day.abs_diff(3) as f32 * 16.;
    ((ms - delay) / 170.).clamp(0., 1.)
}
fn mix(light: u32, dark: u32, t: f32) -> u32 {
    if t <= 0. {
        return light;
    }
    if t >= 1. {
        return dark;
    }
    let channel = |shift: u32| {
        let a = ((light >> shift) & 255) as f32;
        let b = ((dark >> shift) & 255) as f32;
        ((a + (b - a) * t).round() as u32) << shift
    };
    channel(16) | channel(8) | channel(0)
}
fn tab_weights(index: usize, from: [f32; 4], progress: f32) -> [f32; 4] {
    std::array::from_fn(|i| from[i] + (u8::from(index == i) as f32 - from[i]) * ease(progress))
}
impl Motion {
    fn mode_position(&self,group:usize,selected:bool,speed:f32)->f32{
        let goal=u8::from(selected) as f32;
        self.modes[group].map_or(goal,|(start,from)|{
            let t=(start.elapsed().as_secs_f32()*speed/0.23).min(1.);
            from+(goal-from)*t*t*(3.-2.*t)
        })
    }
    fn weights(&self, index: usize, speed: f32) -> [f32; 4] {
        let (from, t) = self.tab.map_or(([0.; 4], 1.), |(start, from)| {
            (from, start.elapsed().as_secs_f32() * speed / 0.2)
        });
        tab_weights(index, from, t)
    }

    fn start(&mut self) {
        let now = std::time::Instant::now();
        self.rows = Some(now);
        self.totals = Some(now);
        self.chart = Some(now);
        self.grid = Some(now);
    }
    fn tick(&mut self, prefs: &Prefs, home: bool, dark: bool, w: &Window) {
        let enabled = prefs.motion;
        let speed = prefs.speed();
        self.folds
            .retain(|_, fold| enabled && fold.start.elapsed() < prefs.duration(220));
        let goal = if dark { 1. } else { 0. };
        if !enabled || !home {
            self.chart = None;
            self.grid = None;
        }
        if !enabled {
            self.theme = None;
            self.rows = None;
            self.totals = None;
        }
        if !enabled
            || self
                .tab
                .is_some_and(|(t, _)| t.elapsed() >= prefs.duration(200))
        {
            self.tab = None;
        }
        let mut active = !self.folds.is_empty() || self.tab.is_some();
        for entry in &mut self.modes {
            if !enabled || entry.is_some_and(|(t,_)|t.elapsed()>=prefs.duration(230)){*entry=None}
            active |= entry.is_some();
        }
        for entry in &mut self.chart_selector {
            if !enabled || !home || entry.is_some_and(|(t, _)| t.elapsed() >= prefs.duration(190)) {
                *entry = None
            }
            active |= entry.is_some();
        }
        for (start, ms) in [
            (&mut self.summary_start, 390),
            (&mut self.rows, 290),
            (&mut self.totals, 400),
            (&mut self.chart, 360),
            (&mut self.grid, 430),
        ] {
            if start.is_some_and(|t| t.elapsed() >= prefs.duration(ms)) {
                *start = None
            }
            active |= start.is_some();
        }
        self.darkness = goal;
        if let Some((start, from)) = self.theme {
            let progress = start.elapsed().as_secs_f32() * speed / 0.24;
            if progress < 1. {
                let t = progress * progress * (3. - 2. * progress);
                self.darkness = from + (goal - from) * t;
                active = true
            } else {
                self.theme = None
            }
        }
        if active {
            w.request_animation_frame()
        }
    }
}

struct Desk {
    login_enabled: bool,
    motion: Motion,
    recovery: Option<recovery::Recovery>,
    recent: BTreeMap<String, Vec<String>>,
    comment: Entity<InputState>,
    editing_comment: Option<String>,
    trail: places::Trail,
    mask_edits: HashMap<String, String>,
    settings_section: usize,
    expanded_server: Option<usize>,
    setup: setup::Setup,
    source_edits: HashMap<String, std::collections::BTreeSet<String>>,
    history_scroll: gpui::UniformListScrollHandle,
    files_scroll: gpui::UniformListScrollHandle,
    event_kind: String,
    event_host: String,
    events_scroll: gpui::UniformListScrollHandle,
    reader: Option<(usize, String, bool, Entity<TextareaState>)>,
    largest: Vec<usize>,
    buckets: [(usize, u64); 7],
    updates: update::State,
    prefs: Prefs,
    vault: Arc<Vault>,
    catalog: Arc<Catalog>,
    data: Data,
    page: Page,
    stack: Vec<(Page, String, String, String)>,
    filter: String,
    date: String,
    active: Option<CopyInfo>,
    files: Vec<Entry>,
    folder: String,
    rows: Vec<Row>,
    selected: Option<usize>,
    preview: Value,
    document: Option<document::Document>,
    picture: Option<Arc<gpui::Image>>,
    zoom: bool,
    protected: bool,
    revealed: bool,
    num: u32,
    changed: Vec<bool>,
    swipe: Option<(std::time::Instant, f32, bool)>,
    rail_motion: Option<(std::time::Instant, f32)>,
    changes: bool,
    by_size: bool,
    calendar: Option<Entity<CalendarState>>,
    activity_page: usize,
    hover_day: Option<usize>,
    late: bool,
    starred: bool,
    address: Entity<InputState>,
    editing_path: bool,
    scoped_search: bool,
    search: Entity<InputState>,
    confirm: Entity<InputState>,
    find: Entity<InputState>,
    query: String,
    needle: String,
    busy: bool,
    polling: bool,
    message: String,
    toast: Option<(String, usize)>,
    toast_id: usize,
    checking: Option<(String, String, usize, usize)>,
    verified_copies: HashMap<String, (String, i64, bool)>,
    service: String,
    restore_result: Option<String>,
    restore_running: bool,
    verified: bool,
    epoch: usize,
    dark: bool,
}
#[path = "privacy.rs"]
mod privacy;
use self::privacy::requires_reveal;
pub(super) use self::privacy::sensitive_text;
// Compare only hosts present on both dates. Opposite changes must not cancel out.
fn size_change(copies: &[CopyInfo], before: &str, after: &str) -> Option<(u64, u64)> {
    copies
        .iter()
        .filter(|c| calendar_day(&c.date) == after)
        .filter_map(|c| {
            copies
                .iter()
                .find(|old| calendar_day(&old.date) == before && old.host == c.host)
                .map(|old| {
                    (
                        c.bytes.saturating_sub(old.bytes),
                        old.bytes.saturating_sub(c.bytes),
                    )
                })
        })
        .reduce(|a, b| (a.0 + b.0, a.1 + b.1))
}

fn row() -> Div {
    div().flex().flex_row().items_center().gap_2()
}
fn col() -> Div {
    div().flex().flex_col().min_w_0().min_h_0()
}
// The catalog is newest first. Compare with the previous available copy of the same host, even across gaps.
fn copy_deltas(copies: &[CopyInfo]) -> Vec<Option<i128>> {
    let mut older = HashMap::new();
    let mut result = vec![None; copies.len()];
    for (i, c) in copies.iter().enumerate().rev() {
        result[i] = older
            .insert(c.host.as_str(), c.bytes)
            .map(|size| i128::from(c.bytes) - i128::from(size));
    }
    result
}
// Use the midpoint of each tied rank. Outliers cannot wash out the rest of the catalog.
fn intensity(sizes: &[u64], n: u64) -> usize {
    if sizes.is_empty() {
        return 2;
    }
    let start = sizes.partition_point(|&v| v < n);
    let end = sizes.partition_point(|&v| v <= n);
    ((start + end) * 5 / (2 * sizes.len())).min(4)
}
fn bytes(n: u64) -> String {
    sized(n, 1.)
}
fn sized(n: u64, progress: f32) -> String {
    let mut v = n as f64;
    let mut i = 0;
    while v >= 1024. && i < 4 {
        v /= 1024.;
        i += 1
    }
    let precise = v < 10. && i > 0;
    v *= progress.clamp(0., 1.) as f64;
    if precise {
        return format!("{v:.2} {}", ["B", "KiB", "MiB", "GiB", "TiB"][i]);
    }
    format!("{v:.1} {}", ["B", "KiB", "MiB", "GiB", "TiB"][i])
}
fn time(t: i64, fmt: &str) -> String {
    chrono::DateTime::from_timestamp(t, 0)
        .map(|v| v.with_timezone(&chrono::Local).format(fmt).to_string())
        .unwrap_or_default()
}
fn day_window(len: usize, slots: usize, selected: Option<usize>) -> usize {
    let last = len.saturating_sub(slots);
    selected.map_or(last, |i| i.saturating_sub(slots / 2).min(last))
}
// Windows schedules can retain several snapshots on the same calendar day.
fn calendar_day(id: &str) -> &str {
    id.split_once(' ').map_or(id, |(date, _)| date)
}
fn display_date(raw: &str, ru: bool) -> String {
    if ru && let Ok(d) = chrono::NaiveDate::parse_from_str(raw, "%Y-%m-%d") {
        return d.format("%d.%m.%Y").to_string();
    }
    raw.into()
}
fn snapshot_label(c: &CopyInfo) -> String {
    if c.date.starts_with("before-") {
        time(c.modified, "%d.%m.%Y %H:%M:%S")
    } else {
        c.date.clone()
    }
}
fn today() -> String {
    time(chrono::Utc::now().timestamp(), "%F")
}
fn input(w: &mut Window, cx: &mut Context<Desk>, hint: &str) -> Entity<InputState> {
    cx.new(|cx| InputState::new(w, cx).placeholder(hint.to_owned()))
}
impl Desk {
    fn new(w: &mut Window, cx: &mut Context<Self>) -> Self {
        let prefs = Prefs::load();
        cx.observe_window_activation(w, |s, w, cx| {
            if !w.is_window_active() && s.setup.file.is_some() {
                s.close_live();
                cx.notify()
            }
            if !w.is_window_active() && s.selected.is_some() {
                s.hide_preview(w, cx);
                cx.notify();
            }
        })
        .detach();
        let search = input(w, cx, "Search…");
        let comment = input(
            w,
            cx,
            if prefs.language == "ru" {
                "Комментарий к серверу"
            } else {
                "Server note"
            },
        );
        cx.subscribe(&comment, |s: &mut Self, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::PressEnter { .. }) {
                s.save_comment(cx);
                cx.notify()
            }
        })
        .detach();
        let confirm = input(w, cx, "Confirm");
        cx.subscribe(&confirm, |_: &mut Self, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify()
            }
        })
        .detach();
        let find = input(w, cx, "Find in page…");
        let address = input(w, cx, "/");
        cx.subscribe_in(&address, w, |s: &mut Self, _, ev: &InputEvent, w, cx| {
            match ev {
                InputEvent::Focus => {
                    s.editing_path = true;
                    cx.defer_in(w, |s, w, cx| {
                        if s.editing_path {
                            s.address.update(cx, |v, cx| v.select_all(w, cx));
                        }
                    });
                }
                InputEvent::Blur => s.editing_path = false,
                InputEvent::PressEnter { .. } => s.go_address(w, cx),
                InputEvent::Change => {}
            }
            cx.notify()
        })
        .detach();
        cx.subscribe_in(&search, w, |s: &mut Self, e, event: &InputEvent, w, cx| {
            if matches!(event, InputEvent::PressEnter { .. })
                && s.page == Files
                && !s.busy
                && !s.query.is_empty()
                && let Some(i) = s.rows.iter().find(|r| !r.dir).map(|r| r.index)
            {
                s.open_result(i, w, cx);
            }
            if matches!(event, InputEvent::Change) {
                s.query = e.read(cx).value().trim().to_lowercase();
                s.rebuild();
                cx.notify()
            }
        })
        .detach();
        cx.subscribe(&find, |s: &mut Self, e, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                s.needle = e.read(cx).value().to_lowercase();
                cx.notify()
            }
        })
        .detach();
        cx.observe_window_appearance(w, |s, w, cx| {
            if s.prefs.theme == 0 {
                s.style(w, cx);
                cx.notify()
            }
        })
        .detach();
        let mut s = Self {
            login_enabled: tray::login_enabled(),
            motion: Motion::default(),
            comment,
            editing_comment: None,
            recovery: None,
            recent: Default::default(),
            trail: Default::default(),
            mask_edits: Default::default(),
            settings_section: 0,
            expanded_server: None,
            setup: setup::Setup::new(w, cx, "Search"),
            source_edits: Default::default(),
            history_scroll: Default::default(),
            files_scroll: Default::default(),
            event_kind: String::new(),
            event_host: String::new(),
            events_scroll: Default::default(),
            reader: None,
            largest: vec![],
            buckets: [(0, 0); 7],
            updates: update::State::Idle,
            prefs,
            address,
            editing_path: false,
            scoped_search: false,
            search,
            confirm,
            find,
            page: Home,
            stack: vec![],
            vault: Arc::new(Vault::start()),
            catalog: Arc::new(Catalog::start()),
            data: Data {
                copies: archive::scan().unwrap_or_default(),
                ..Default::default()
            },
            filter: String::new(),
            date: String::new(),
            active: None,
            files: vec![],
            folder: String::new(),
            rows: vec![],
            selected: None,
            preview: Value::Null,
            picture: None,
            document: None,
            zoom: false,
            protected: false,
            revealed: false,
            num: 0,
            changed: vec![],
            swipe: None,
            rail_motion: None,
            changes: false,
            by_size: false,
            calendar: None,
            activity_page: 0,
            hover_day: None,
            late: false,
            starred: false,
            query: String::new(),
            needle: String::new(),
            busy: false,
            polling: false,
            message: String::new(),
            toast: None,
            toast_id: 0,
            checking: None,
            verified_copies: HashMap::new(),
            service: String::new(),
            restore_result: None,
            restore_running: false,
            verified: false,
            epoch: 0,
            dark: true,
        };
        s.style(w, cx);
        s.refresh(cx);
        if s.prefs.auto_updates {
            s.check_updates(false, cx);
        }
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(86400)).await;
                if this.update(cx, |s, cx| {
                    if s.prefs.auto_updates {
                        s.check_updates(false, cx);
                    }
                }).is_err() { break; }
            }
        }).detach();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_secs(15))
                    .await;
                if this.update(cx, |s, cx| s.refresh(cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        s
    }
    fn tr(&self, en: &'static str, ru: &'static str) -> &'static str {
        if self.prefs.language == "ru" { ru } else { en }
    }
    fn style(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let mode = match self.prefs.theme {
            1 => ThemeMode::Light,
            2 => ThemeMode::Dark,
            _ => w.appearance().into(),
        };
        let dark = mode == ThemeMode::Dark;
        if self.motion.ready && dark != self.dark && self.prefs.motion {
            self.motion.theme = Some((std::time::Instant::now(), self.motion.darkness));
        } else if !self.motion.ready {
            self.motion.darkness = if dark { 1. } else { 0. };
        }
        self.motion.ready = true;
        self.dark = dark;
        #[cfg(windows)]
        tray::CLOSE.store(self.prefs.close_to_tray,Ordering::Relaxed);
        #[cfg(unix)]
        crate::tray::theme(self.dark);
        crate::tray::RU.store(
            self.prefs.language == "ru",
            std::sync::atomic::Ordering::Relaxed,
        );
        gpui_component::set_locale(&self.prefs.language);
        for (input, hint) in [
            (&self.search, self.tr("Search…", "Поиск…")),
            (&self.confirm, self.tr("Confirm", "Подтверждение")),
            (&self.find, self.tr("Find in page…", "Найти на странице…")),
        ] {
            input.update(cx, |v, cx| v.set_placeholder(hint, w, cx));
        }
        Theme::change(mode, Some(w), cx);
        Theme::global_mut(cx).colors.selection = gpui::rgba((self.accent() << 8) | 86).into();
        Theme::global_mut(cx).font_size = px(self.prefs.scale.clamp(90, 160) as f32 * 0.16);
    }
    fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.polling || self.busy {
            return;
        }
        self.polling = true;
        let cat = self.catalog.clone();
        cx.spawn(async move |this, cx| {
            let result: Result<Data> = async {
                let (copies, events) = cat.run(|db| Ok((db.refresh()?, db.events()?))).await?;
                let mut seen =
                    std::collections::BTreeMap::<String, std::collections::BTreeSet<String>>::new();
                for e in &events {
                    if matches!(e.kind.as_str(), "added" | "changed") {
                        seen.entry(calendar_day(&e.date).to_owned())
                            .or_default()
                            .insert(e.host.clone());
                    }
                }
                let mut disk = HashMap::<String, usize>::new();
                for c in &copies {
                    seen.entry(calendar_day(&c.date).to_owned())
                        .or_default()
                        .insert(c.host.clone());
                    *disk.entry(calendar_day(&c.date).to_owned()).or_default() += 1;
                }
                Ok(Data {
                    seen,
                    disk,
                    distribution: {
                        let mut sizes: Vec<_> = copies.iter().map(|c| c.bytes).collect();
                        sizes.sort_unstable();
                        sizes
                    },
                    deltas: copy_deltas(&copies),
                    event_hosts: events.iter().map(|e| e.host.clone()).collect(),
                    stamps: events
                        .iter()
                        .map(|e| time(e.at, "%d.%m %H:%M:%S"))
                        .collect(),
                    saved: copies
                        .iter()
                        .map(|c| time(c.modified, "%d %b, %H:%M"))
                        .collect(),
                    safeguards: archive::safeguards()
                        .map_err(|_| "Ошибка чтения временных копий")?,
                    copies,
                    events,
                    info: if archive::HOSTS.is_empty()
                        && matches!(
                            archive::home()
                                .join(".config/statusnik-backup/identity")
                                .try_exists(),
                            Ok(false)
                        ) {
                        serde_json::json!({"storage":archive::root()})
                    } else {
                        info().await?
                    },
                    status: background("status".into()).await?,
                })
            }
            .await;
            let _ = this.update(cx, |s, cx| {
                s.polling = false;
                match result {
                    Ok(data) => {
                        if s.data.status["syncing"] == true && data.status["syncing"] == false {
                            s.message = if data.status["failed"] == true {
                                s.tr(
                                    "Sync failed. Check Activity.",
                                    "Ошибка синхронизации. Проверьте журнал.",
                                )
                            } else {
                                s.tr("Sync complete", "Синхронизация завершена")
                            }
                            .into();
                        } else if s.data.status["vpn"] == true && data.status["vpn"] == false {
                            s.message = s
                                .tr(
                                    "VPN disconnected. VPN backups paused.",
                                    "Нет VPN. Копии по VPN приостановлены.",
                                )
                                .into();
                        } else if s.data.status["vpn"] == false && data.status["vpn"] == true {
                            s.message = s.tr("VPN connected", "VPN подключён").into();
                        }
                        if s.page == Home && s.data.seen.is_empty() && !data.seen.is_empty() {
                            s.motion.start();
                        }
                        s.data = data;
                    }
                    Err(e) => s.message = e,
                }
                cx.notify()
            });
        })
        .detach()
    }
    fn job<T: 'static>(
        &mut self,
        cx: &mut Context<Self>,
        future: impl Future<Output = Result<T>> + 'static,
        done: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
    ) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.message.clear();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = future.await;
            let _ = this.update(cx, |s, cx| {
                s.busy = false;
                if s.restore_running {
                    s.restore_running = false;
                    if let Err(message) = &result {
                        s.restore_result = Some(message.clone());
                    }
                    s.refresh(cx);
                }
                match result {
                    Ok(v) => done(s, v, cx),
                    Err(e) if e.contains("Condition failed:") && e.contains(".sqlite3") => s
                        .message =
                        s.tr(
                            "Verification failed. A database file has an invalid SQLite header.",
                            "Проверка не пройдена. Некорректный заголовок базы SQLite.",
                        )
                        .into(),
                    Err(e) => s.message = e,
                }
                cx.notify()
            });
        })
        .detach()
    }
    fn location(&self) -> Option<String> {
        match self.page {
            Files if self.active.is_some() && self.recovery.is_none() => {
                Some(if self.folder.is_empty() {
                    "/".into()
                } else {
                    format!("/{}", self.folder.trim_end_matches('/'))
                })
            }
            SetupPage if self.setup.browsing() => Some(self.setup.address()),
            _ => None,
        }
    }
    fn edit_address(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(path) = self.location() else { return };
        self.editing_path = true;
        self.address.update(cx, |v, cx| {
            v.set_value(path, w, cx);
            v.focus(w, cx);
            v.select_all(w, cx)
        });
        cx.notify();
    }
    fn go_address(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.editing_path || self.busy {
            return;
        }
        let raw = self.address.read(cx).value().to_string();
        if self.page == SetupPage {
            w.blur(cx);
            self.jump_server(&raw, w, cx);
            return;
        }
        if self.page != Files {
            return;
        }
        let Some(path) = explorer::resolve(&self.folder, &raw, false) else {
            self.message = self.tr("Invalid path", "Некорректный путь").into();
            return;
        };
        let dir = if path.is_empty() {
            String::new()
        } else {
            format!("{path}/")
        };
        if dir.is_empty() || self.files.iter().any(|e| e.name.starts_with(&dir)) {
            w.blur(cx);
            self.changes = false;
            self.browse(dir, w, cx);
        } else if let Some(index) = self.files.iter().position(|f| f.name == path) {
            w.blur(cx);
            self.changes = false;
            self.browse(
                path.rsplit_once('/')
                    .map(|(p, _)| format!("{p}/"))
                    .unwrap_or_default(),
                w,
                cx,
            );
            self.open_result(index, w, cx);
        } else {
            self.message = self
                .tr("Path not in this snapshot", "Путь не найден в снимке")
                .into();
        }
        cx.notify()
    }
    fn open_result(&mut self, index: usize, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(i) = self.rows.iter().position(|r| !r.dir && r.index == index) {
            self.files_scroll
                .scroll_to_item(i, gpui::ScrollStrategy::Center);
        }
        self.show(index, w, cx);
        cx.notify();
    }
    fn address_bar(&self, cx: &Context<Self>) -> Div {
        row()
            .flex_1()
            .min_w_0()
            .gap_1()
            .rounded_md()
            .border_1()
            .border_color(rgb(if self.editing_path {
                self.dim()
            } else {
                self.line()
            }))
            .pl_2()
            .child(
                Icon::new(I::Folder)
                    .size(rems(0.94))
                    .text_color(rgb(self.dim())),
            )
            .child(
                div().min_w_0().flex_1().child(
                    Input::new(&self.address)
                        .appearance(false)
                        .focus_bordered(false),
                ),
            )
            .child(
                self.btn("copy-location", "", I::Copy, false, cx, |s, _, cx| {
                    if let Some(path) = s.location() {
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(path));
                        s.message = s.tr("Path copied", "Путь скопирован").into();
                    }
                }),
            )
    }
    fn selection_color(&self) -> u32 {
        if self.prefs.accent != 5 {
            self.accent()
        } else if self.dark {
            0x939393
        } else {
            0x777777
        }
    }
    fn selected_ink(&self) -> u32 {
        self.tone(0x101217, 0xffffff)
    }
    fn rebuild(&mut self) {
        if self.page != Files {
            return;
        }
        self.files_scroll = Default::default();
        self.largest.clear();
        self.buckets = [(0, 0); 7];
        let mut dirs = BTreeMap::new();
        let mut items = vec![];
        for (index, f) in self.files.iter().enumerate() {
            if self.changes && !self.changed.get(index).copied().unwrap_or(true) {
                continue;
            }
            let label = if self.query.is_empty() {
                let Some(tail) = f.name.strip_prefix(&self.folder) else {
                    continue;
                };
                tail
            } else if (!self.scoped_search || f.name.starts_with(&self.folder))
                && explorer::matches(&f.name, &self.query)
            {
                &f.name
            } else {
                continue;
            };
            self.largest.push(index);
            let idx = match f
                .name
                .rsplit('.')
                .next()
                .unwrap_or("")
                .to_ascii_lowercase()
                .as_str()
            {
                "sqlite" | "db" | "sqlite3" | "dump" => 0,
                "json" | "yaml" | "yml" | "conf" | "toml" | "env" | "ini" => 1,
                "js" | "sh" | "py" | "rs" | "ts" | "go" => 2,
                "svg" | "png" | "jpeg" | "jpg" | "bmp" | "gif" | "webp" => 3,
                "txt" | "pdf" | "md" | "csv" | "docx" | "odt" => 4,
                "zip" | "tar" | "gz" | "xz" | "rar" | "7z" | "zst" | "bz2" => 5,
                _ => 6,
            };
            self.buckets[idx].0 += 1;
            self.buckets[idx].1 += f.bytes;

            if self.query.is_empty()
                && let Some((dir, _)) = label.split_once('/')
            {
                *dirs.entry(dir.to_owned()).or_insert(0u64) += f.bytes;
                continue;
            }
            items.push(Row {
                index,
                label: label.to_owned(),
                bytes: f.bytes,
                dir: false,
            });
        }
        if self.largest.len() > 10 {
            self.largest
                .select_nth_unstable_by_key(10, |&i| (std::cmp::Reverse(self.files[i].bytes), i));
            self.largest.truncate(10);
        }
        self.largest
            .sort_by_key(|&i| (std::cmp::Reverse(self.files[i].bytes), i));
        self.rows = dirs
            .into_iter()
            .map(|(label, bytes)| Row {
                index: 0,
                label,
                bytes,
                dir: true,
            })
            .chain(items)
            .collect();
        if self.by_size {
            self.rows
                .sort_by_key(|r| (!r.dir, std::cmp::Reverse(r.bytes)))
        }
    }
    fn accent(&self) -> u32 {
        let i = self.prefs.accent.min(5);
        if self.dark {
            COLORS[i]
        } else {
            [0x505cca, 0x1265ac, 0x04765e, 0x995300, 0xb42b5d, 0x45464a][i]
        }
    }
    fn tone(&self, dark: u32, light: u32) -> u32 {
        mix(light, dark, self.motion.darkness)
    }
    fn fg(&self) -> u32 {
        mix(0x191b22, 0xeeeeee, ease((self.motion.darkness - 0.45) * 7.))
    }
    fn success(&self) -> u32 {
        self.tone(0x64cca1, 0x096544)
    }
    fn dim(&self) -> u32 {
        mix(0x565c6a, 0xa0a0a0, ease((self.motion.darkness - 0.45) * 7.))
    }
    fn panel(&self) -> u32 {
        self.tone(0x0c0c0c, 0xf7f8fb)
    }
    fn line(&self) -> u32 {
        self.tone(0x252525, 0xe0e2e8)
    }
    fn hot(&self) -> u32 {
        self.tone(0x181818, 0xe7ebf3)
    }
    fn row_opacity(&self, index: usize, count: usize) -> f32 {
        self.motion.rows.map_or(1., |start| {
            row_fade(
                start.elapsed().as_secs_f32() * 1000. * self.prefs.speed(),
                index,
                count,
            )
        })
    }
    fn animated_size(&self, n: u64) -> String {
        sized(
            n,
            self.motion.totals.map_or(1., |t| {
                ease(t.elapsed().as_secs_f32() * self.prefs.speed() / 0.4)
            }),
        )
    }
    fn toggle_server(&mut self, i: usize) {
        self.editing_comment = None;
        let old = self.expanded_server;
        let next = (old != Some(i)).then_some(i);
        if self.prefs.motion {
            for id in old.into_iter().chain(next) {
                let open = old == Some(id);
                let prev = self.motion.folds.remove(&id);
                let from = prev.as_ref().map_or(u8::from(open) as f32, |f| {
                    f.fraction(open, self.prefs.speed())
                });
                self.motion.folds.insert(
                    id,
                    Fold {
                        start: std::time::Instant::now(),
                        from,
                        height: prev.map(|f| f.height).unwrap_or_default(),
                    },
                );
            }
        }
        self.expanded_server = next;
    }
    fn reveal(&self, inner: Div, i: usize) -> Div {
        let Some(fold) = self.motion.folds.get(&i) else {
            return inner;
        };
        let fraction = fold.fraction(self.expanded_server == Some(i), self.prefs.speed());
        let height = fold.height.clone();
        div()
            .w_full()
            .when(height.get() > 0. || fold.from == 0., |b| {
                b.h(px(height.get() * fraction))
            })
            .overflow_hidden()
            .opacity(fraction)
            .child(inner.w_full().flex_shrink_0())
            .on_children_prepainted(move |bounds, _, _| {
                if let Some(b) = bounds.first() {
                    height.set(b.size.height.into())
                }
            })
    }
    fn enter(&self, element: Div, id: (&'static str, usize)) -> AnyElement {
        if !self.prefs.motion {
            return element.into_any_element();
        }
        element
            .with_animation(id, Animation::new(self.prefs.duration(145)), |el, t| {
                let rest = 1. - ease(t);
                el.opacity(1. - 0.42 * rest)
            })
            .into_any_element()
    }
    fn card(&self) -> Div {
        col()
            .rounded_lg()
            .border_1()
            .border_color(rgb(self.line()))
            .p_4()
            .gap_2()
    }
    fn muted(&self, t: impl Into<String>) -> Div {
        div()
            .text_color(rgb(self.dim()))
            .text_size(rems(0.76))
            .child(t.into())
    }
    fn btn(
        &self,
        id: impl Into<gpui::ElementId>,
        label: impl Into<String>,
        icon: I,
        active: bool,
        cx: &Context<Self>,
        f: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> AnyElement {
        let hover = self.hot();
        let text = label.into();
        let id = id.into();
        let name = match &id {
            gpui::ElementId::Name(n) | gpui::ElementId::NamedInteger(n, _) => n.as_ref(),
            _ => "",
        };
        let nav = matches!(
            name,
            "overview" | "copies" | "keys" | "activity" | "preferences" | "rail-node"
        );
        let sliding = nav;
        let marker_id = match &id {
            gpui::ElementId::NamedInteger(_, i) if nav => *i as usize + 5,
            _ => match name { "overview"=>0, "copies"=>1, "activity"=>2,"keys"=>3,_=>4 },
        };
        let primary = matches!(
            name,
            "add-node"
                | "first-node"
                | "connect"
                | "review-node"
                | "save-node"
                | "trial-node"
                | "save-recovery"
                | "review-recovery"
                | "confirm-export"
                | "apply"
                | "save-comment"
                | "dry-run"
                | "reveal"
        );
        let outline = matches!(
            name,
            "refresh"
                | "verify-all"
                | "move"
                | "restore"
                | "reset"
                | "done-edit"
                | "edit-node"
                | "server-options"
                | "local-copy"
                | "estimate"
                | "service"
                | "edit-comment"
                | "cancel-comment"
                | "cancel-export"
                | "cancel-restore"
        );
        let disabled = name == "apply" && !active;
        let selected_source = name == "select-source" && active;
        let icon_only = text.is_empty() && !nav;
        let tip = if name == "edit-comment" {
            self.tr("Edit server note", "Изменить комментарий")
                .to_string()
        } else if let gpui::ElementId::NamedInteger(n, i) = &id
            && n.as_ref() == "rail-node"
        {
            archive::HOSTS[*i as usize].to_owned()
        } else if let gpui::ElementId::Name(name) = &id {
            match name.as_ref() {
                "live-previous" => self.tr("Previous file", "Предыдущий файл"),
                "live-next" => self.tr("Next file", "Следующий файл"),
                "overview" => self.tr("Overview", "Обзор"),
                "copies" => self.tr("Snapshots", "Снимки"),
                "keys" => self.tr("Keys", "Ключи"),
                "activity" => self.tr("Activity", "Журнал"),
                "preferences" => self.tr("Settings", "Настройки"),
                "cancel-comment" => self.tr("Cancel", "Отмена"),
                "clear" => self.tr("Dismiss", "Закрыть"),
                "refresh" => self.tr("Refresh", "Обновить"),
                "favorites" => self.tr("Starred only", "Только избранные"),
                "up" => self.tr("Go up", "Выше"),
                "wrap" => self.tr("Wrap", "Перенос"),
                "mask" => self.tr("Hide", "Скрыть"),
                "copy" => self.tr("Copy page", "Копировать"),
                "diff" => self.tr("Changes only", "Только изменения"),
                "root" => self.tr("Archive root", "Корень архива"),
                "close-preview" => self.tr("Close preview", "Закрыть просмотр"),
                "remove-pick" => self.tr("Remove", "Убрать"),
                "earlier-activity" => self.tr("Previous period", "Предыдущий период"),
                "later-activity" => self.tr("Next period", "Следующий период"),
                "pin-place" => self.tr(
                    "Toggle favorite folder",
                    "Добавить или убрать папку из избранного",
                ),
                "copy-location" => self.tr("Copy current path", "Скопировать текущий путь"),
                "remote-up" => self.tr("Parent folder", "На уровень выше"),
                "remote-refresh" => self.tr("Refresh folder", "Обновить папку"),
                v => v,
            }
            .to_owned()
        } else {
            String::new()
        };
        row()
            .id(id)
            .flex_shrink_0()
            .cursor_pointer()
            .rounded_md()
            .px_2()
            .h(rems(2.1))
            .justify_start()
            .when(icon_only, |r| r.w(rems(2.1)).px_0().justify_center())
            .when(outline, |r| {
                r.border_1()
                    .border_color(rgb(self.line()))
                    .px_3()
                    .font_weight(FontWeight::MEDIUM)
            })
            .when(nav && active, |r| {
                let marker = self.motion.rail.clone();
                r.relative().child(gpui::canvas(move |b, w, _| {
                    let visible = b.intersect(&w.content_mask().bounds);
                    if visible.size.height > px(0.) && visible.size.width > px(0.) {
                        marker.target.set(Some((marker_id, visible)));
                    }
                }, |_,_,_,_| {}).absolute().inset_0())
            })
            .when(nav, |r| {
                r.justify_start()
                    .h(rems(2.25))
                    .px(rems(0.64))
                    .py_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
            })
            .text_size(rems(0.82))
            .text_color(rgb(if active { self.accent() } else { self.fg() }))
            .when(active && !selected_source && !primary, |b| {
                b.when(!sliding, |b| {
                    b.border_1().border_color(rgb(self.selection_color()))
                })
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(self.fg()))
            })
            .when(selected_source, |b| {
                b.bg(gpui::rgba(0)).text_color(rgb(self.selection_color()))
            })
            .when(!active && !primary && !outline, |b| {
                b.hover(move |b| b.bg(rgb(hover)))
            })
            .when(outline, |b| b.hover(|b| b.border_color(rgb(self.fg()))))
            .when(primary, |r| {
                r.bg(rgb(if self.prefs.accent == 5 {
                    self.fg()
                } else {
                    self.accent()
                }))
                .text_color(rgb(self.selected_ink()))
                .px_3()
                .font_weight(FontWeight::MEDIUM)
                .hover(|r| r.opacity(0.85))
            })
            .when(disabled, |r| r.opacity(0.42).cursor_default())
            .child(Icon::new(icon).size(rems(if icon_only { 1.08 } else { 0.96 })))
            .when(text.is_empty() && !tip.is_empty(), |b| {
                b.tooltip(move |w, cx| {
                    gpui_component::tooltip::Tooltip::new(tip.clone()).build(w, cx)
                })
            })
            .when(!text.is_empty(), |b| {
                if nav {
                    b.child(
                        div()
                            .flex_shrink_0()
                            .opacity(((self.rail_width() - 4.) / 6.).clamp(0., 1.))
                            .child(text),
                    )
                } else {
                    b.child(text)
                }
            })
            .on_click(cx.listener(move |s, _, w, cx| {
                cx.stop_propagation();
                if !s.busy && !disabled {
                    f(s, w, cx);
                    cx.notify()
                }
            }))
            .into_any_element()
    }
    fn set(
        &self,
        id: &'static str,
        t: impl Into<String>,
        i: I,
        on: bool,
        cx: &Context<Self>,
        f: impl Fn(&mut Prefs) + 'static,
    ) -> AnyElement {
        self.btn(id, t, i, on, cx, move |s, w, cx| {
            f(&mut s.prefs);
            s.style(w, cx);
            s.persist()
        })
        .into_any_element()
    }
    fn save_comment(&mut self, cx: &mut Context<Self>) {
        let Some(host) = self.editing_comment.clone() else {
            return;
        };
        let text = self.comment.read(cx).value().trim().to_owned();
        if text.chars().count() > 160 || text.chars().any(char::is_control) {
            self.message = self
                .tr(
                    "Use one line, up to 160 characters",
                    "Введите одну строку до 160 символов",
                )
                .into();
            return;
        }
        let mut next = self.prefs.clone();
        if text.is_empty() {
            next.comments.remove(&host);
        } else {
            next.comments.insert(host, text);
        }
        if next.save().is_ok() {
            self.prefs = next;
            self.editing_comment = None
        } else {
            self.message = self
                .tr("Could not save note", "Не удалось сохранить комментарий")
                .into();
        }
    }
    fn check_updates(&mut self, manual: bool, cx: &mut Context<Self>) {
        use update::State;
        if matches!(self.updates, State::Checking) {
            return;
        }
        self.updates = State::Checking;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = worker(move || update::check(manual).map_err(|e| e.to_string())).await;
            let _ = this.update(cx, |s, cx| {
                s.updates = match result {
                    Ok(Some(file)) => State::Ready(file),
                    Ok(None) => State::Current,
                    Err(_) => State::Failed,
                };
                cx.notify();
            });
        }).detach();
    }
    fn persist(&mut self) {
        if let Err(e) = self.prefs.save() {
            self.message = e.to_string()
        }
    }
    fn reset_search(&mut self, w: &mut Window, cx: &mut Context<Self>, q: String) {
        self.query = q.to_lowercase();
        self.search.update(cx, |v, cx| v.set_value(q, w, cx));
        self.rebuild()
    }
    fn nav(&mut self, p: Page, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        if self.page == SetupPage {
            self.close_live()
        }
        if self.page == Files && p != Files && self.selected.is_some() {
            self.hide_preview(w, cx);
        }
        if self.active.is_some() && !matches!(p, Restore | Files) {
            self.job(cx, lock(self.vault.clone()), |_, _, _| {});
            self.active = None;
            self.files.clear();
            self.largest.clear();
            self.rows.clear();
            self.changed.clear();
            self.changes = false;
            self.folder.clear();
            self.document = None;
            self.picture = None;
            self.zoom = false;
            self.preview = Value::Null;
            self.selected = None;
            self.verified = false;
        }
        self.calendar = None;
        self.editing_path = false;
        self.recovery = None;
        self.editing_comment = None;
        if p == Home && self.page != p {
            self.motion.start();
        }
        if self.page != p && p != Home {
            self.motion.totals = Some(std::time::Instant::now());
            if matches!(p, History | Settings | Activity | Files | Restore | Keys) {
                self.motion.rows = self.motion.totals;
            }
        }
        self.page = p;
        let hint = if p == Files {
            self.tr("Search files…", "Поиск файлов…")
        } else {
            self.tr("Search…", "Поиск…")
        };
        self.search
            .update(cx, |v, cx| v.set_placeholder(hint, w, cx));
        self.message.clear();
        self.epoch += 1;
        self.reset_search(w, cx, String::new());
        self.confirm.update(cx, |v, cx| v.set_value("", w, cx));
        cx.notify()
    }
    fn push(&mut self, p: Page, w: &mut Window, cx: &mut Context<Self>) {
        if self.page == p || self.busy {
            return;
        }
        if self.active.is_some() && p != Restore {
            self.stack
                .retain(|(page, _, _, _)| !matches!(page, Files | Restore));
            self.nav(p, w, cx);
            return;
        }
        self.stack.push((
            self.page,
            self.filter.clone(),
            self.date.clone(),
            self.query.clone(),
        ));
        self.nav(p, w, cx)
    }
    fn travel(&mut self, forward: bool, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        if self.calendar.is_none() && !self.editing_path && self.recovery.is_none() {
            if self.page == SetupPage && self.setup.browsing() && self.travel_server(forward, w, cx)
            {
                return;
            }
            if self.page == Files
                && self.selected.is_none()
                && self.query.is_empty()
                && let Some((i, path)) = self.trail.next(forward)
            {
                let mut trail = std::mem::take(&mut self.trail);
                self.browse(path, w, cx);
                trail.commit(i);
                self.trail = trail;
                return;
            }
        }
        if !forward {
            self.back(w, cx)
        }
    }
    fn back(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.editing_comment.take().is_some() {
            cx.notify();
            return;
        }
        if self.calendar.take().is_some() {
            cx.notify();
            return;
        }
        if self.busy {
            return;
        }
        if self.recovery.is_some() {
            self.close_recovery();
            cx.notify();
            return;
        }
        if self.editing_path {
            w.blur(cx);
            self.editing_path = false;
            cx.notify();
            return;
        }
        if self.page == SetupPage && self.setup.file.is_some() {
            self.close_live();
            self.message.clear();
            cx.notify();
            return;
        }
        if self.page == SetupPage && self.setup.back_step() {
            cx.notify();
            return;
        }
        if self.page == Files {
            if self.selected.take().is_some() {
                self.document = None;
                self.picture = None;
                self.zoom = false;
                self.preview = Value::Null;
                self.epoch += 1;
                cx.notify();
                return;
            }
            if !self.query.is_empty() || !self.folder.is_empty() {
                self.up(w, cx);
                return;
            }
        }
        if !self.stack.is_empty() {
            self.return_page(w, cx)
        }
    }
    fn up(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.query.is_empty() {
            self.reset_search(w, cx, String::new());
            return;
        }
        if !self.folder.is_empty() {
            let parent = self
                .folder
                .trim_end_matches('/')
                .rsplit_once('/')
                .map(|(d, _)| format!("{d}/"))
                .unwrap_or_default();
            self.browse(parent, w, cx);
            return;
        }
    }
    fn return_page(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let (p, h, d, q) =
            self.stack
                .pop()
                .unwrap_or((Home, String::new(), String::new(), String::new()));
        self.nav(p, w, cx);
        if self.filter != h || self.date != d {
            self.motion.rows = Some(std::time::Instant::now());
        }
        self.filter = h;
        self.date = d;
        self.reset_search(w, cx, q)
    }
    fn history(&mut self, h: String, d: String, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        if self.page != History {
            self.stack.clear();
            self.nav(History, w, cx);
        }
        self.history_scroll = Default::default();
        cx.notify();
        if self.filter != h || self.date != d {
            self.motion.rows = Some(std::time::Instant::now());
        }
        self.filter = h;
        self.date = d
    }
    fn load(&mut self, c: CopyInfo, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let compare = self.active.as_ref().is_some_and(|a| a.host == c.host);
        self.find.update(cx, |v, cx| v.set_value("", w, cx));
        let previous_path = self
            .selected
            .and_then(|i| self.files.get(i))
            .map(|f| f.name.clone());
        if !compare {
            self.push(Files, w, cx)
        }
        self.selected = None;
        self.document = None;
        self.picture = None;
        self.zoom = false;
        self.preview = Value::Null;
        self.verified = false;
        self.changes = false;
        if !compare {
            self.reset_search(w, cx, String::new());
        }
        let vault = self.vault.clone();
        let source = c.clone();
        let open_error = self.tr(
            "Could not decrypt snapshot. Check the key and available memory.",
            "Не удалось расшифровать снимок. Проверьте ключ и свободную память.",
        );
        self.job(
            cx,
            async move {
                let data = worker({
                    let h = source.host.clone();
                    let d = source.date.clone();
                    move || {
                        Session::open(&h, &d).map_err(|e| {
                            if e.starts_with("Не удалось расшифровать") {
                                open_error.into()
                            } else {
                                e
                            }
                        })
                    }
                })
                .await?;
                vault
                    .run(move |s| {
                        let changed = if let Some(previous) = &s.session
                            && compare
                        {
                            data.changes_since(previous)
                                .map_err(|_| "Snapshot comparison failed")?
                        } else {
                            vec![]
                        };
                        let entries = data.files.clone();
                        s.session = Some(data);
                        s.verified = None;
                        Ok((entries, changed))
                    })
                    .await
            },
            move |s, (entries, changed), cx| {
                s.trail = Default::default();
                s.changed = changed;
                s.files = entries;
                s.active = Some(c);
                s.motion.rows = Some(std::time::Instant::now());
                if !compare || !s.files.iter().any(|f| f.name.starts_with(&s.folder)) {
                    s.folder.clear();
                }
                s.epoch += 1;
                s.rebuild();
                if let Some(name) = previous_path {
                    if let Some(i) = s.files.iter().position(|f| f.name == name) {
                        s.select_file(i, cx)
                    } else {
                        s.message = s
                            .tr("File missing in this snapshot", "В этом снимке файла нет")
                            .into()
                    }
                }
            },
        )
    }
    fn read(&mut self, index: usize, n: u32, save: bool, cx: &mut Context<Self>) {
        self.job(
            cx,
            file(
                self.vault.clone(),
                index,
                save,
                Some(n),
                Some(self.prefs.language.clone()),
                self.prefs.media_enabled,
            ),
            move |s, (v, picture), _| {
                if save {
                    s.message = v.as_str().unwrap_or_default().into()
                } else {
                    s.protected |= v["kind"] == "SQLite"
                        || v["sensitive"] == true
                        || (v["kind"] == "Текст"
                            && sensitive_text(v["text"].as_str().unwrap_or_default()));
                    if s.protected && !s.revealed {
                        s.preview = Value::Null;
                    } else {
                        s.document = document::Document::new(index, s.epoch + 1, &v);
                        s.picture = picture;
                        s.preview = v;
                    }
                    s.selected = Some(index);
                    s.num = n;
                    s.epoch += 1
                }
            },
        )
    }
    fn layout_rail(&self) -> f32 {
        if self.prefs.folded && self.rail_motion.is_none() {
            3.25
        } else {
            11.25
        }
    }
    fn rail_width(&self) -> f32 {
        let target = if self.prefs.folded { 3.25 } else { 11.25 };
        if let Some((started, from)) = self.rail_motion {
            let t = (started.elapsed().as_secs_f32() * self.prefs.speed() / 0.215).min(1.);
            return from + (target - from) * t * t * (3. - 2. * t);
        }
        target
    }
    fn toggle_rail(&mut self) {
        self.rail_motion = self
            .prefs
            .motion
            .then(|| (std::time::Instant::now(), self.rail_width()));
        self.prefs.folded ^= true;
    }
    fn sidebar(&self, cx: &Context<Self>) -> AnyElement {
        let folded = self.prefs.folded && self.rail_motion.is_none();
        let fade = ((self.rail_width() - 4.) / 6.).clamp(0., 1.);
        const LOGO:&[u8]=br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 128 128"><path d="M14 27H39L64 81L89 27H114L77 104H51Z"/></svg>"#;
        let marker=self.motion.rail.clone();
        let ink=rgb(self.selection_color());
        let speed=if self.prefs.motion{self.prefs.speed()}else{0.};
        let mut rail = col().relative()
            .w(rems(self.rail_width())).overflow_x_hidden()
            .flex_shrink_0()
            .h_full()
            .border_r_1()
            .border_color(rgb(self.line()))
            .px_2()
            .py_4()
            .gap_1()
            .child(
                row()
                    .id("brand").overflow_hidden()
                    .cursor_pointer()
                    .h(rems(2.))
                    .mb_4()
                    .pl(rems(0.06))
                    .child(
                        div().relative().size(rems(2.1)).flex_shrink_0()
                        .child(gpui::svg().data(LOGO).size_full().text_color(rgb(self.tone(0xffffff,0x000000))))
                        .child(gpui::svg().data(br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 128 128"><path d="M47 27H81L64 64Z"/></svg>"#).absolute().top_0().left_0().size_full().text_color(rgb(self.tone(0x999999,0x505050))))
                    )
                    .when(!folded, |b| {
                        b.child(div().opacity(fade).flex_shrink_0().font_weight(FontWeight::MEDIUM).child("Veyra"))
                            .child(div().flex_1())
                            .child(div().opacity(fade).child(Icon::new(I::PanelLeft)))
                    })
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.toggle_rail();
                        s.persist();
                        cx.notify()
                    })),
            );
        let mut menu = col().relative().flex_shrink_0().gap_1();
        for (id, p, i, l) in [
            (
                "overview",
                Home,
                I::LayoutDashboard,
                self.tr("Overview", "Обзор"),
            ),
            ("copies", History, I::Inbox, self.tr("Snapshots", "Снимки")),
            (
                "activity",
                Activity,
                I::Clock,
                self.tr("Activity", "Журнал"),
            ),
            ("keys", Keys, I::KeyRound, self.tr("Keys", "Ключи")),
        ] {
            if archive::HOSTS.is_empty() && p != Home {
                continue;
            }
            menu = menu.child(self.btn(
                id,
                if folded { "" } else { l },
                i,
                self.page == p && (p != History || self.filter.is_empty()),
                cx,
                move |s, w, cx| {
                    s.stack.clear();
                    s.filter.clear();
                    s.date.clear();
                    s.nav(p, w, cx)
                },
            ))
        }
        rail = rail.child(menu);
        if !archive::HOSTS.is_empty() {
            rail = rail.child(
                row()
                    .h(rems(2.4))
                    .flex_shrink_0()
                    .px_2()
                    .when(folded, |r| {
                        r.child(div().flex_1().h(px(1.)).bg(rgb(self.line())))
                    })
                    .when(!folded, |r| {
                        r.overflow_hidden().child(
                            self.muted(self.tr("Servers", "Серверы"))
                                .opacity(fade)
                                .whitespace_nowrap(),
                        )
                    }),
            );
        }
        let mut servers = col()
            .flex_1()
            .gap_1()
            .id("rail-servers")
            .overflow_y_scroll();
        for (i, &h) in archive::HOSTS.iter().enumerate() {
            servers = servers.child(self.btn(
                ("rail-node", i),
                if folded { "" } else { h },
                I::Server,
                self.page == History && self.filter == h,
                cx,
                move |s, w, cx| s.history(h.into(), String::new(), w, cx),
            ))
        }
        let online = self.data.status["vpn"] == true;
        let vpn = &self.data.status["tunnel"];
        let name = vpn["interface"].as_str().unwrap_or("");
        let kind = vpn["kind"].as_str().unwrap_or("VPN");
        let label = if name.is_empty() {
            kind.to_string()
        } else {
            format!("{kind} · {name}")
        };
        let aliases = vpn["peers"]
            .as_array()
            .map(|v| v.iter().filter_map(Value::as_str).collect::<Vec<_>>());
        let detail = if !self.data.status["vpn"].is_boolean() {
            self.tr("Checking…", "Проверка…").to_string()
        } else if !online {
            self.tr("Disconnected", "Нет подключения").to_string()
        } else if let Some(peers) = &aliases {
            format!(
                "{} · {}",
                self.tr("Active peers", "Активные узлы"),
                peers.len()
            )
        } else {
            self.tr("Interface up", "Интерфейс активен").to_string()
        };
        let mut tip = format!("{label} · {detail}");
        if let Some(peers) = aliases.filter(|p| !p.is_empty()) {
            tip.push_str(" — ");
            tip.push_str(&peers.join(", "));
        }
        rail.child(servers)
            .child(self.btn(
                "preferences",
                if folded {
                    ""
                } else {
                    self.tr("Settings", "Настройки")
                },
                I::Settings,
                self.page == Settings,
                cx,
                |s, w, cx| {
                    s.stack.clear();
                    s.nav(Settings, w, cx)
                },
            ))
            .child(
                row()
                    .id("vpn-status")
                    .flex_shrink_0()
                    .h(rems(2.65))
                    .px(rems(0.64))
                    .child(
                        Icon::new(if online { I::ShieldCheck } else { I::Lock })
                            .size(rems(0.96))
                            .text_color(rgb(if online { self.success() } else { self.dim() })),
                    )
                    .when(!folded, |r| {
                        r.child(
                            col()
                                .flex_1()
                                .gap_0()
                                .opacity(fade)
                                .child(div().truncate().text_size(rems(0.80)).child(label))
                                .child(self.muted(detail).truncate().text_size(rems(0.70))),
                        )
                    })
                    .tooltip(move |w, cx| {
                        gpui_component::tooltip::Tooltip::new(tip.clone()).build(w, cx)
                    }),
            )
            .child(gpui::canvas(|_,_,_| (),move |_,_,w,_| marker.paint(w,speed,ink)).absolute().inset_0())
            .id("rail")
            .overflow_y_scroll()
            .into_any_element()
    }
    fn selector_position(&self, group: usize) -> f32 {
        let target = if group == 0 {
            u8::from(self.prefs.show_totals) as f32
        } else {
            match self.prefs.period {
                14 => 1.,
                30 => 2.,
                _ => 0.,
            }
        };
        self.motion.chart_selector[group].map_or(target, |(start, from)| {
            let t = (start.elapsed().as_secs_f32() * self.prefs.speed() / 0.19).min(1.);
            from + (target - from) * t * t * (3. - 2. * t)
        })
    }
    fn chart(&self, cx: &Context<Self>) -> Div {
        let count = self.prefs.period.clamp(7, 30);
        let now = chrono::Local::now().date_naive();
        let days: Vec<_> = (0..count)
            .rev()
            .map(|n| (now - chrono::Days::new(n as u64)).to_string())
            .collect();
        let prior = (now - chrono::Days::new(count as u64)).to_string();
        let totals = self.prefs.show_totals;
        let changes: Vec<_> = days
            .iter()
            .enumerate()
            .map(|(i, d)| {
                size_change(
                    &self.data.copies,
                    if i == 0 { &prior } else { &days[i - 1] },
                    d,
                )
            })
            .collect();
        let samples: Vec<_> = days
            .iter()
            .enumerate()
            .map(|(i, d)| {
                if totals {
                    self.data
                        .copies
                        .iter()
                        .filter(|c| calendar_day(&c.date) == d)
                        .map(|c| c.bytes)
                        .reduce(|a, b| a + b)
                } else {
                    changes[i].map(|(a, b)| a + b)
                }
            })
            .collect();
        let (growth, shrink) = if self.dark {
            (0xffffffu32, 0x919191u32)
        } else {
            (0x181818, 0x737373)
        };
        let data: Vec<u64> = samples.iter().map(|v| v.unwrap_or_default()).collect();
        let max = data.iter().copied().max().unwrap_or_default();
        let selected = self
            .hover_day
            .filter(|&i| i < count)
            .or_else(|| samples.iter().rposition(Option::is_some))
            .unwrap_or(count - 1);
        let compressed = !totals && data.iter().any(|&v| v > 0 && v < max / 10);
        let mut header = row().gap_1().flex_wrap();
        let explanation = self.tr(
            "Sum of absolute size differences per server since the previous day",
            "Сумма изменений размера по модулю за сутки по каждому серверу",
        );
        let track = |group, width: f32| {
            row().gap_0().relative().flex_shrink_0().child(
                div()
                    .absolute()
                    .top_0()
                    .left(rems(width * self.selector_position(group)))
                    .w(rems(width))
                    .h_full()
                    .rounded_md()
                    .bg(rgb(self.hot())),
            )
        };
        let mut modes = track(0, 6.65);
        let mut periods = track(1, 2.4);
        for (id, label, on) in [
            ("changes-chart", self.tr("Size changes", "Изменения"), false),
            ("total-chart", self.tr("Total size", "Объём"), true),
        ] {
            modes = modes.child(
                div()
                    .w(rems(6.65))
                    .text_center()
                    .id(id)
                    .py_1()
                    .rounded_md()
                    .cursor_pointer()
                    .text_size(rems(0.78))
                    .text_color(rgb(if totals == on { self.fg() } else { self.dim() }))
                    .when(!on, |b| {
                        b.tooltip(move |w, cx| {
                            gpui_component::tooltip::Tooltip::new(explanation).build(w, cx)
                        })
                    })
                    .child(label)
                    .on_click(cx.listener(move |s, _, _, cx| {
                        if s.prefs.show_totals != on {
                            s.motion.chart_selector[0] = s
                                .prefs
                                .motion
                                .then(|| (std::time::Instant::now(), s.selector_position(0)));
                            s.motion.chart = Some(std::time::Instant::now())
                        }
                        s.prefs.show_totals = on;
                        s.persist();
                        s.hover_day = None;
                        cx.notify()
                    })),
            );
        }
        header = header.child(modes).child(div().flex_1());
        for (id, n) in [("week", 7), ("two", 14), ("month", 30)] {
            periods = periods.child(
                div()
                    .w(rems(2.4))
                    .text_center()
                    .id(id)
                    .py_1()
                    .rounded_md()
                    .cursor_pointer()
                    .text_size(rems(0.74))
                    .text_color(rgb(if count == n { self.fg() } else { self.dim() }))
                    .child(format!("{n}{}", self.tr("d", "д")))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        if s.prefs.period != n {
                            s.motion.chart_selector[1] = s
                                .prefs
                                .motion
                                .then(|| (std::time::Instant::now(), s.selector_position(1)));
                            s.motion.chart = Some(std::time::Instant::now())
                        }
                        s.prefs.period = n;
                        s.hover_day = None;
                        s.persist();
                        cx.notify()
                    })),
            );
        }
        header = header.child(periods);
        let caption = row()
            .flex_wrap()
            .child(
                div()
                    .text_size(rems(1.34))
                    .font_weight(FontWeight::MEDIUM)
                    .child(samples[selected].map(bytes).unwrap_or_else(|| "—".into())),
            )
            .child(self.muted(days[selected].clone()))
            .when(compressed, |r| {
                r.child(
                    self.muted(self.tr("√ scale", "√ шкала"))
                        .text_size(rems(0.68)),
                )
            })
            .child(div().flex_1())
            .when(!totals, |r| {
                r.when_some(changes[selected], |r, (up, down)| {
                    r.child(
                        self.muted(format!("+{}", self.animated_size(up)))
                            .text_color(rgb(growth)),
                    )
                    .child(
                        self.muted(format!("−{}", self.animated_size(down)))
                            .text_color(rgb(shrink)),
                    )
                })
            });
        let chart = self.card().flex_1().child(header).child(caption);
        if max == 0 {
            return chart.child(
                col()
                    .flex_1()
                    .justify_center()
                    .items_center()
                    .child(self.muted(if samples.iter().any(Option::is_some) {
                        self.tr(
                            "No change in snapshot sizes",
                            "Размеры снимков не изменились",
                        )
                    } else if totals {
                        self.tr("No snapshots", "Нет снимков")
                    } else {
                        self.tr(
                            "Two consecutive days needed",
                            "Нужны снимки за два дня подряд",
                        )
                    })),
            );
        }
        let mut labels = row().gap_0();
        let mut hits = row().absolute().top_0().left_0().size_full().gap_0();
        for (i, d) in days.into_iter().enumerate() {
            let stride = if count == 7 {
                1
            } else if count == 14 {
                2
            } else {
                5
            };
            labels = labels.child(
                div()
                    .flex_1()
                    .flex()
                    .justify_center()
                    .when((count - 1 - i) % stride == 0, |b| {
                        b.child(self.muted(format!("{}.{}", &d[8..], &d[5..7])))
                    }),
            );
            let present = samples[i].is_some();
            hits = hits.child(
                div()
                    .id(("day", i))
                    .on_hover(cx.listener(move |s, over: &bool, _, cx| {
                        if *over {
                            s.hover_day = Some(i)
                        } else if s.hover_day == Some(i) {
                            s.hover_day = None
                        }
                        cx.notify()
                    }))
                    .flex_1()
                    .h_full()
                    .when(present, |b| {
                        b.cursor_pointer().on_click(cx.listener(move |s, _, w, cx| {
                            s.history(String::new(), d.clone(), w, cx)
                        }))
                    }),
            );
        }
        let hovered = self.hover_day;
        let color = self.fg();
        let grid = self.line();
        let elapsed = self
            .motion
            .chart
            .map(|start| start.elapsed().as_secs_f32() * 1000. * self.prefs.speed());
        let graph = gpui::canvas(
            |_, _, _| (),
            move |bounds, _, w, _| {
                use gpui::{PathBuilder, fill, point};
                let x = |i: usize| {
                    bounds.left() + bounds.size.width * ((i as f32 + 0.5) / count as f32)
                };
                let y = |v: u64| {
                    let fraction = v as f32 / max as f32;
                    let fraction = if compressed {
                        fraction.sqrt()
                    } else {
                        fraction
                    };
                    bounds.bottom() - px(5.) - (bounds.size.height - px(12.)) * fraction
                };
                let rise = |i| elapsed.map_or(1., |ms| wave(ms, i, count, 110., 250.));
                let line_y = |i: usize| y(0) - (y(0) - y(data[i])) * rise(i);
                for i in 0..=2 {
                    let mut left = bounds.left();
                    while left < bounds.right() {
                        w.paint_quad(fill(
                            Bounds::new(
                                point(
                                    left,
                                    bounds.top()
                                        + px(7.)
                                        + (bounds.size.height - px(12.)) * (i as f32 / 2.),
                                ),
                                size(px(3.), px(1.)),
                            ),
                            rgb(grid),
                        ));
                        left += px(7.);
                    }
                }
                if !totals {
                    let width = (bounds.size.width / count as f32 * 0.56).min(px(32.));
                    for (i, &sample) in changes.iter().enumerate() {
                        let Some((up, down)) = sample else { continue };
                        let alpha = if hovered.is_some() && hovered != Some(i) {
                            135
                        } else {
                            235
                        };
                        for (base, amount, tint) in [(0, up, growth), (up, down, shrink)] {
                            if amount == 0 {
                                continue;
                            }
                            let height = (y(0) - y(up + down)) * rise(i);
                            if height <= px(0.) {
                                continue;
                            }
                            let bot = y(0) - height * (base as f32 / (up + down) as f32);
                            let top = bot - height * (amount as f32 / (up + down) as f32);
                            w.paint_quad(
                                fill(
                                    Bounds::new(
                                        point(x(i) - width / 2., top),
                                        size(width, bot - top),
                                    ),
                                    gpui::rgba((tint << 8) | alpha),
                                )
                                .corner_radii(px(1.5)),
                            );
                        }
                    }
                    return;
                }
                let mut start = 0;
                while start < count {
                    if data[start] == 0 {
                        start += 1;
                        continue;
                    }
                    let mut area = PathBuilder::fill();
                    area.move_to(point(x(start), bounds.bottom()));
                    let mut end = start;
                    while end < count && data[end] > 0 {
                        area.line_to(point(x(end), line_y(end)));
                        end += 1;
                    }
                    area.line_to(point(x(end - 1), bounds.bottom()));
                    area.close();
                    if end > start + 1
                        && let Ok(area) = area.build()
                    {
                        w.paint_path(
                            area,
                            gpui::linear_gradient(
                                180.,
                                gpui::linear_color_stop(gpui::rgba((color << 8) | 55), 0.),
                                gpui::linear_color_stop(gpui::rgba(color << 8), 1.),
                            ),
                        );
                    }
                    start = end;
                }
                for (i, &v) in data.iter().enumerate() {
                    if v == 0 {
                        continue;
                    }
                    let pt = point(x(i), line_y(i));
                    if hovered == Some(i) {
                        w.paint_quad(
                            fill(
                                Bounds::new(
                                    point(pt.x - px(6.), pt.y - px(6.)),
                                    size(px(12.), px(12.)),
                                ),
                                gpui::rgba((color << 8) | 66),
                            )
                            .corner_radii(px(6.)),
                        );
                    }
                    if i > 0 && data[i - 1] > 0 {
                        let mut path = PathBuilder::stroke(px(1.65));
                        path.move_to(point(x(i - 1), line_y(i - 1)));
                        path.line_to(pt);
                        if let Ok(line) = path.build() {
                            w.paint_path(line, rgb(color))
                        }
                    }
                    w.paint_quad(
                        fill(
                            Bounds::new(point(pt.x - px(3.), pt.y - px(3.)), size(px(6.), px(6.))),
                            rgb(color),
                        )
                        .corner_radii(px(3.)),
                    );
                }
            },
        )
        .size_full();
        chart.child(
            row()
                .flex_1()
                .items_start()
                .child(
                    col()
                        .h_full()
                        .justify_between()
                        .child(self.muted(bytes(max)))
                        .child(self.muted(if max < 2 {
                            String::new()
                        } else {
                            bytes(max / if compressed { 4 } else { 2 })
                        }))
                        .child(self.muted("0"))
                        .pb_5(),
                )
                .child(
                    col()
                        .h_full()
                        .flex_1()
                        .child(
                            div()
                                .relative()
                                .overflow_hidden()
                                .flex_1()
                                .child(graph)
                                .child(hits),
                        )
                        .child(labels),
                ),
        )
    }
    fn activity_grid(&self, weeks: usize, cx: &Context<Self>) -> Div {
        use chrono::{Datelike, Days};
        let now = chrono::Local::now().date_naive();
        let seen = &self.data.seen;
        let disk = &self.data.disk;
        let elapsed = self
            .motion
            .grid
            .map(|t| t.elapsed().as_secs_f32() * 1000. * self.prefs.speed());
        let (current_start, _) = explorer::period(now, weeks, 0);
        let oldest = seen
            .keys()
            .find_map(|k| chrono::NaiveDate::parse_from_str(k, "%Y-%m-%d").ok())
            .unwrap_or(now);
        let pages = ((current_start - oldest).num_days().max(0) as usize).div_ceil(weeks * 7);
        let page = self.activity_page.min(pages);
        let (start, end) = explorer::period(now, weeks, page);
        let colors = [
            self.tone(0x202020, 0xe9ebee),
            self.tone(0x123c27, 0xc0ebcd),
            self.tone(0x15603b, 0x74cf91),
            self.tone(0x219557, 0x32a45e),
            self.tone(0x4ac979, 0x19753f),
        ];
        let step = explorer::STEP;
        let cell_size = step - 0.125;
        let mut months = row().gap_0().pl(rems(2.3)).h(rems(1.2));
        let mut shown = None;
        for i in 0..weeks {
            let monday = start + Days::new((i * 7) as u64);
            let name = self
                .tr(
                    "Jan Feb Mar Apr May Jun Jul Aug Sep Oct Nov Dec",
                    "Янв Фев Мар Апр Май Июн Июл Авг Сен Окт Ноя Дек",
                )
                .split_whitespace()
                .nth(monday.month0() as usize)
                .unwrap();
            let show = monday.day() <= 7 && i + 2 < weeks && shown != Some(monday.month());
            if show {
                shown = Some(monday.month());
            }
            months = months.child(
                div()
                    .w(rems(step))
                    .flex_shrink_0()
                    .whitespace_nowrap()
                    .when(show, |b| b.child(self.muted(name).text_size(rems(0.69)))),
            );
        }
        let mut grid = col().gap(rems(0.125)).child(months);
        let mut count = 0;
        for day in 0..7 {
            let label = if day % 3 == 0 {
                self.tr("Mon Tue Wed Thu Fri Sat Sun", "Пн Вт Ср Чт Пт Сб Вс")
                    .split_whitespace()
                    .nth(day)
                    .unwrap()
            } else {
                ""
            };
            let mut line = row().gap(rems(0.125)).h(rems(cell_size)).child(
                self.muted(label)
                    .w(rems(2.175))
                    .text_size(rems(0.67))
                    .line_height(rems(cell_size)),
            );
            for week in 0..weeks {
                let date = start + Days::new((week * 7 + day) as u64);
                let key = date.to_string();
                let n = seen.get(&key).map_or(0, |h| h.len());
                if date <= now {
                    count += n;
                }
                let live = disk.get(&key).copied().unwrap_or(0);
                let label = format!(
                    "{} · {} {} · {} {}",
                    key,
                    n,
                    self.tr("recorded", "в журнале"),
                    live,
                    self.tr("on disk", "на диске")
                );
                let level = match n {
                    0 => 0,
                    1..=2 => 1,
                    3..=4 => 2,
                    5 => 3,
                    _ => 4,
                };
                let cell = div()
                    .id(("activity-cell", week * 7 + day))
                    .size(rems(cell_size))
                    .flex_shrink_0()
                    .rounded(px(2.));
                line = line.child(cell.when(date <= now, |b| {
                    let progress = elapsed.map_or(1., |ms| grid_fade(ms, week, day, weeks));
                    let pulse = 4. * progress * (1. - progress);
                    let color = mix(
                        colors[level],
                        self.fg(),
                        pulse * if level == 0 { 0.085 } else { 0.17 },
                    );
                    let cell = b.bg(rgb(color)).opacity(0.52 + 0.48 * ease(progress));
                    cell.when(date == now, |b| b.border_1().border_color(rgb(self.fg())))
                        .tooltip(move |w, cx| {
                            gpui_component::tooltip::Tooltip::new(label.clone()).build(w, cx)
                        })
                        .when(live > 0, |b| {
                            b.cursor_pointer()
                                .hover(|b| b.border_1().border_color(rgb(0x8dd79a)))
                                .on_click(cx.listener(move |s, _, w, cx| {
                                    s.history(String::new(), key.clone(), w, cx)
                                }))
                        })
                }));
            }
            grid = grid.child(line);
        }
        let mut legend = row().gap_1().child(self.muted(self.tr("Less", "Меньше")));
        for c in colors {
            legend = legend.child(div().size(rems(0.67)).rounded(px(2.)).bg(rgb(c)))
        }
        self.card()
            .bg(rgb(self.tone(0, 0xffffff)))
            .h_full()
            .justify_between()
            .gap_0()
            .flex_shrink_0()
            .child(
                row()
                    .w_full()
                    .child(self.tr("Backup activity", "Активность"))
                    .gap_1()
                    .when(page < pages, |r| {
                        r.child(self.btn(
                            "earlier-activity",
                            "",
                            I::ChevronLeft,
                            false,
                            cx,
                            move |s, _, _| {
                                s.motion.grid = Some(std::time::Instant::now());
                                s.activity_page = page + 1
                            },
                        ))
                    })
                    .when(page > 0, |r| {
                        r.child(self.btn(
                            "later-activity",
                            "",
                            I::ChevronRight,
                            false,
                            cx,
                            move |s, _, _| {
                                s.motion.grid = Some(std::time::Instant::now());
                                s.activity_page = page - 1
                            },
                        ))
                    })
                    .when(page > 0 && weeks >= 27, |r| {
                        r.child(self.btn(
                            "current-activity",
                            self.tr("Today", "Сегодня"),
                            I::Calendar,
                            false,
                            cx,
                            |s, _, _| {
                                s.motion.grid = Some(std::time::Instant::now());
                                s.activity_page = 0
                            },
                        ))
                    })
                    .child(div().flex_1())
                    .child(self.muted(if weeks < 23 {
                        count.to_string()
                    } else {
                        format!("{count} {}", self.tr("snapshots", "снимков"))
                    })),
            )
            .child(grid.overflow_hidden().flex_shrink_0())
            .child(
                row()
                    .w_full()
                    .child(self.muted(format!(
                        "{} – {}",
                        start.format("%d.%m.%y"),
                        end.format("%d.%m.%y")
                    )))
                    .child(div().flex_1())
                    .when(weeks >= 21, |r| {
                        r.child(legend.child(self.muted(self.tr("More", "Больше"))))
                    }),
            )
    }
    fn limit(&self, h: &str) -> usize {
        self.data.info["retention"][h]
            .as_u64()
            .map(|v| v as usize)
            .unwrap_or_else(|| archive::nodes::retention(h))
    }
    fn versions(&self, id: usize, copies: &[&CopyInfo], limit: usize, cx: &Context<Self>) -> Div {
        let shades = if self.dark {
            [0x494949, 0x737373, 0x999999, 0xcacaca, 0xffffff]
        } else {
            [0xc9c9c9, 0xa0a0a0, 0x747474, 0x474747, 0x141414]
        };
        let elapsed = self
            .motion
            .totals
            .map(|t| t.elapsed().as_secs_f32() * 1000. * self.prefs.speed());
        let mut strip = row().gap(px(3.)).flex_shrink_0();
        for pos in (0..5).rev() {
            if let Some(&c) = copies.get(pos) {
                let target = c.clone();
                let tip = format!("{} · {} · {}", c.host, c.date, bytes(c.bytes));
                let shade = shades[intensity(&self.data.distribution, c.bytes)];
                strip = strip.child(
                    div()
                        .id(("version", id * 5 + pos))
                        .size(rems(0.83))
                        .rounded(px(2.))
                        .bg(rgb(shade))
                        .opacity(
                            elapsed.map_or(1., |ms| 0.4 + 0.6 * wave(ms, 4 - pos, 5, 150., 180.)),
                        )
                        .cursor_pointer()
                        .hover(|r| r.border_1().border_color(rgb(self.fg())))
                        .tooltip(move |w, cx| {
                            gpui_component::tooltip::Tooltip::new(tip.clone()).build(w, cx)
                        })
                        .on_click(cx.listener(move |s, _, w, cx| s.load(target.clone(), w, cx))),
                );
            } else {
                strip = strip.child(
                    div()
                        .size(rems(0.83))
                        .rounded(px(2.))
                        .border_1()
                        .border_color(rgb(self.line())),
                )
            }
        }
        strip.child(self.muted(format!("{} / {}", copies.len(), limit)).ml_1())
    }
    fn home(&self, w: &Window, cx: &Context<Self>) -> AnyElement {
        let width =
            f32::from(w.viewport_size().width) / f32::from(w.rem_size()) - self.layout_rail() - 2.5;
        let narrow = width < 76.;
        let room = if narrow {
            width
        } else {
            (width * 0.78 - 30.).min(width * 0.47)
        };
        let weeks = explorer::weeks(room);
        let total = self.data.copies.iter().map(|c| c.bytes).sum::<u64>();
        let mut usage = self
            .card()
            .w(relative(0.249))
            .justify_between()
            .gap_0()
            .child(self.muted(format!(
                "{} · {} {}",
                self.tr("On disk", "На диске"),
                self.data.copies.len(),
                self.tr("snapshots", "снимков")
            )))
            .child(
                div()
                    .text_size(rems(1.45))
                    .font_weight(FontWeight::MEDIUM)
                    .child(self.animated_size(total)),
            );
        let mut sizes: Vec<_> = archive::HOSTS
            .iter()
            .copied()
            .map(|h| {
                (
                    h,
                    self.data
                        .copies
                        .iter()
                        .filter(|c| c.host == h)
                        .map(|c| c.bytes)
                        .sum::<u64>(),
                )
            })
            .collect();
        sizes.sort_by_key(|(_, sum)| std::cmp::Reverse(*sum));
        let elapsed = self
            .motion
            .totals
            .map(|t| t.elapsed().as_secs_f32() * 1000. * self.prefs.speed());
        for (i, (h, sum)) in sizes.into_iter().take(6).enumerate() {
            let progress = elapsed.map_or(1., |ms| wave(ms, i, 6, 95., 265.));
            usage = usage.child(
                row()
                    .text_size(rems(0.73))
                    .child(div().w(rems(4.5)).child(h))
                    .child(
                        div()
                            .flex_1()
                            .h(px(5.))
                            .rounded_full()
                            .bg(rgb(self.line()))
                            .child(
                                div()
                                    .h_full()
                                    .rounded_full()
                                    .bg(rgb(self.accent()))
                                    .w(relative(progress * sum as f32 / total.max(1) as f32)),
                            ),
                    )
                    .child(
                        div()
                            .w(rems(5.))
                            .text_right()
                            .child(self.animated_size(sum)),
                    ),
            );
        }
        let roomy =
            f32::from(w.viewport_size().width) / f32::from(w.rem_size()) - self.layout_rail() > 53.;
        let mut table = col().flex_shrink_0();
        let mut rows = Vec::new();
        let day = today();
        let mut hosts = archive::HOSTS.to_vec();
        hosts.sort_by_key(|h| !self.prefs.stars.iter().any(|v| v == h));
        for (i, h) in hosts.into_iter().enumerate() {
            let copies: Vec<_> = self.data.copies.iter().filter(|c| c.host == h).collect();

            let on = copies.first().is_some_and(|c| calendar_day(&c.date) == day);
            let star = self.prefs.stars.iter().any(|x| x == h);
            let role = self
                .prefs
                .comments
                .get(h)
                .map(String::as_str)
                .or_else(|| archive::nodes::node(h).map(|n| n.role.as_str()))
                .unwrap_or_default();
            if (self.late && on)
                || (self.starred && !star)
                || !(h.contains(&self.query) || role.to_lowercase().contains(&self.query))
            {
                continue;
            }
            let mut r = row()
                .border_b_1()
                .border_color(rgb(self.line()))
                .h(rems(if self.prefs.compact { 2.35 } else { 3.25 }))
                .child(self.btn(("pin", i), "", I::Star, star, cx, move |s, _, _| {
                    if star {
                        s.prefs.stars.retain(|v| v != h)
                    } else {
                        s.prefs.stars.push(h.into())
                    }
                    s.persist()
                }))
                .child(
                    col()
                        .id(("server", i))
                        .cursor_pointer()
                        .flex_1()
                        .min_w_0()
                        .child(div().truncate().font_weight(FontWeight::MEDIUM).child(h))
                        .when(!self.prefs.compact, |b| {
                            b.child(self.muted(role).truncate())
                        })
                        .on_click(cx.listener(move |s, _, w, cx| {
                            s.history(h.into(), String::new(), w, cx)
                        })),
                )
                .child(
                    div()
                        .text_color(rgb(if on { self.success() } else { self.dim() }))
                        .text_size(rems(0.75))
                        .w(relative(0.12))
                        .child(if on {
                            self.tr("●  On disk", "●  На диске")
                        } else {
                            self.tr("None today", "Сегодня нет")
                        }),
                )
                .when(roomy, |r| {
                    r.child(self.versions(i, &copies, self.limit(h), cx).w(rems(9.)))
                })
                .when(!roomy, |r| {
                    r.child(self.muted(copies.len().to_string()).w(rems(4.)))
                });
            if let Some(c) = copies.first() {
                let target = (*c).clone();
                r = r
                    .child(
                        self.muted(time(c.modified, "%d %b, %H:%M"))
                            .w(relative(0.17)),
                    )
                    .child(self.muted(self.animated_size(c.bytes)).w(relative(0.1)))
                    .child(self.btn(
                        ("open", i),
                        self.tr("Open", "Открыть"),
                        I::ChevronRight,
                        false,
                        cx,
                        move |s, w, cx| s.load(target.clone(), w, cx),
                    ))
            } else {
                r = r
                    .child(self.muted("—").w(relative(0.17)))
                    .child(self.muted("—").w(relative(0.1)))
                    .child(div().w(rems(4.5)));
            }
            rows.push(r);
        }
        let count = rows.len();
        table = table.children(
            rows.into_iter()
                .enumerate()
                .map(|(i, r)| r.opacity(self.row_opacity(i, count))),
        );
        col()
            .gap_3()
            .child(
                row()
                    .items_start()
                    .gap_3()
                    .h(rems(15.7))
                    .flex_shrink_0()
                    .child(self.chart(cx).h_full().bg(rgb(self.tone(0, 0xffffff))))
                    .when(!narrow, |r| r.child(self.activity_grid(weeks, cx)))
                    .child(
                        usage
                            .w(relative(if narrow { 0.36 } else { 0.215 }))
                            .h_full()
                            .bg(rgb(self.tone(0, 0xffffff))),
                    ),
            )
            .when(narrow, |b| {
                b.child(self.activity_grid(weeks, cx).h(rems(14.5)).items_center())
            })
            .child(
                row()
                    .mt_2()
                    .child(self.tr("Servers", "Серверы"))
                    .child(self.btn(
                        "late",
                        format!(
                                "{} / {} {}",
                                archive::HOSTS
                                    .iter()
                                    .filter(|&&h| self
                                        .data
                                        .copies
                                        .iter()
                                        .any(|c| c.host == h && calendar_day(&c.date) == day))
                                    .count(),
                                archive::HOSTS.len(),
                                self.tr("today", "сегодня")
                            ),
                        I::CircleCheck,
                        self.late,
                        cx,
                        |s, _, _| s.late ^= true,
                    ))
                    .child(
                        self.btn("favorites", "", I::Star, self.starred, cx, |s, _, _| {
                            s.starred ^= true
                        }),
                    )
                    .child(div().flex_1())
                    .child(
                        div().w(rems(12.)).child(
                            Input::new(&self.search)
                                .focus_bordered(false)
                                .cleanable(true),
                        ),
                    ),
            )
            .child(
                row()
                    .child(div().w(rems(2.)))
                    .child(self.muted(self.tr("Server", "Сервер")).flex_1())
                    .child(self.muted(self.tr("Today", "Сегодня")).w(relative(0.12)))
                    .child(self.muted(self.tr("Versions", "Версии")).w(rems(if roomy {
                        9.
                    } else {
                        4.
                    })))
                    .child(
                        self.muted(self.tr("Latest · local", "Последний · местн."))
                            .w(relative(0.17)),
                    )
                    .child(self.muted(self.tr("Size", "Размер")).w(relative(0.1)))
                    .child(div().w(rems(4.5))),
            )
            .child(table)
            .child(
                row()
                    .mt_3()
                    .child(Icon::new(I::Lock).size(rems(0.84)))
                    .child(self.muted(if self.data.info["key"].is_string() {
                        "age"
                    } else {
                        self.tr("Key unavailable", "Ключ недоступен")
                    }))
                    .child(self.muted(self.data.info["storage"].as_str().unwrap_or_default()))
                    .child(div().flex_1())
                    .child(self.muted(if self.data.status["failed"] == true {
                        self.tr("Last sync failed", "Сбой синхронизации")
                    } else if self.data.status["enabled"] == true
                        && self.data.status["running"] != true
                    {
                        self.tr("Sync service stopped", "Служба остановлена")
                    } else if self.data.status["enabled"] == true {
                        self.tr(
                            "Background sync · Scheduled",
                            "Фоновая загрузка · По расписанию",
                        )
                    } else {
                        self.tr("Background sync off", "Фоновая загрузка выключена")
                    })),
            )
            .id("home")
            .overflow_y_scroll()
            .into_any_element()
    }
    fn picker(
        &self,
        id: impl Into<gpui::ElementId>,
        selected: &str,
        items: Vec<(String, String)>,
        cx: &Context<Self>,
        pick: impl Fn(&mut Self, String, &mut Window, &mut Context<Self>) + Copy + 'static,
    ) -> AnyElement {
        use gpui_component::{
            button::Button,
            menu::{DropdownMenu, PopupMenuItem},
        };
        let label = items
            .iter()
            .find(|(k, _)| k == selected)
            .map(|(_, l)| l.clone())
            .unwrap_or_else(|| selected.to_owned());
        let current = selected.to_owned();
        let view = cx.weak_entity();
        Button::new(id)
            .label(label)
            .dropdown_caret(true)
            .dropdown_menu(move |mut menu, _, _| {
                menu = menu
                    .min_w(px(144.))
                    .max_h(px(320.))
                    .scrollable(items.len() > 8);
                for (key, label) in &items {
                    let target = view.clone();
                    let key = key.clone();
                    menu = menu.item(
                        PopupMenuItem::new(label.clone())
                            .checked(key == current)
                            .on_click(move |_, w, cx| {
                                let _ = target.update(cx, |s, cx| {
                                    if !s.busy {
                                        pick(s, key.clone(), w, cx);
                                        cx.notify()
                                    }
                                });
                            }),
                    );
                }
                menu
            })
            .into_any_element()
    }
    fn date_button(&self, cx: &Context<Self>) -> AnyElement {
        use gpui_component::{button::Button, popover::Popover};
        let label = self.tr("Choose snapshot date", "Выбрать дату снимка");
        let calendar = self.calendar.clone();
        let host = self
            .active
            .as_ref()
            .map(|a| &a.host)
            .unwrap_or(&self.filter);
        let dates = self
            .data
            .copies
            .iter()
            .filter(|c| host.is_empty() || &c.host == host)
            .map(|c| calendar_day(&c.date));
        let latest = dates.clone().max().map(str::to_owned);
        let first = dates.min().map(str::to_owned);
        let ru = self.prefs.language == "ru";
        let motion = self.prefs.motion;
        let duration = self.prefs.duration(130);
        let empty = self.tr("No snapshots available", "Нет доступных снимков");
        let caption = self.tr("Snapshot date", "Дата снимка");
        let view = cx.weak_entity();
        Popover::new("snapshot-calendar")
            .offset(px(5.))
            .trigger(
                Button::new("calendar-trigger")
                    .icon(Icon::new(I::Calendar))
                    .when_some(self.active.as_ref(), |b, c| {
                        b.label(display_date(&c.date, ru))
                    })
                    .when(self.active.is_none(), |b| b.label(caption))
                    .accessibility_label(label)
                    .tooltip(label),
            )
            .open(calendar.is_some())
            .on_open_change(cx.listener(|s, open: &bool, w, cx| {
                s.calendar = None;
                if *open && !s.busy {
                    let host = s.active.as_ref().map(|a| &a.host).unwrap_or(&s.filter);
                    let current = s.active.as_ref().map(|a| &a.date).unwrap_or(&s.date);
                    let available: std::collections::BTreeSet<jiff::civil::Date> = s
                        .data
                        .copies
                        .iter()
                        .filter(|c| host.is_empty() || &c.host == host)
                        .filter_map(|c| calendar_day(&c.date).parse().ok())
                        .collect();
                    let selected = calendar_day(current)
                        .parse()
                        .ok()
                        .filter(|d| available.contains(d))
                        .or_else(|| available.last().copied());
                    let state = cx.new(|cx| {
                        let mut state =
                            CalendarState::new(w, cx).time_zone(jiff::tz::TimeZone::system());
                        if let Some(d) = selected {
                            state.apply_date(Date::Single(Some(d)));
                        }
                        state.disabled_matcher(Matcher::Custom(Box::new(move |d| {
                            !available.contains(d)
                        })))
                    });
                    cx.subscribe_in(&state, w, |s, _, event: &CalendarEvent, w, cx| {
                        if let CalendarEvent::Selected(Date::Single(Some(d))) = event {
                            s.select_date(d.to_string(), w, cx);
                            cx.notify()
                        }
                    })
                    .detach();
                    s.calendar = Some(state);
                }
                cx.notify()
            }))
            .content(move |_, w, _| {
                let Some(state) = calendar.clone() else {
                    return div().into_any_element();
                };
                let Some(last) = latest.clone() else {
                    return div().p_3().child(empty).into_any_element();
                };
                let mut shortcuts = row().justify_between().pt_2();
                for (id, text, date) in [
                    (
                        "first",
                        if ru { "Первый" } else { "First" },
                        first.clone().unwrap(),
                    ),
                    ("latest", if ru { "Последний" } else { "Latest" }, last),
                ] {
                    let view = view.clone();
                    shortcuts = shortcuts.child(
                        Button::new(id)
                            .label(text)
                            .tooltip(display_date(&date, ru))
                            .on_click(move |_, w, cx| {
                                let _ = view.update(cx, |s, cx| s.select_date(date.clone(), w, cx));
                            }),
                    );
                }
                let body = col()
                    .id("date-scroll")
                    .max_h(w.viewport_size().height - px(110.))
                    .overflow_y_scroll()
                    .child(
                        Calendar::new(&state)
                            .w(rems(17.))
                            .first_day_of_week(jiff::civil::Weekday::Monday),
                    )
                    .child(shortcuts);
                if motion {
                    body.with_animation("date-open", Animation::new(duration), |el, t| {
                        el.opacity(0.55 + 0.45 * ease(t))
                    })
                    .into_any_element()
                } else {
                    body.into_any_element()
                }
            })
            .into_any_element()
    }
    fn select_date(&mut self, date: String, w: &mut Window, cx: &mut Context<Self>) {
        self.calendar = None;
        if self.busy {
            return;
        }
        if let Some(active) = &self.active {
            if calendar_day(&active.date) != date
                && let Some(target) = self
                    .data
                    .copies
                    .iter()
                    .find(|c| c.host == active.host && calendar_day(&c.date) == date)
                    .cloned()
            {
                self.load(target, w, cx)
            }
        } else {
            self.date = date;
            self.history_scroll = Default::default();
        }
        cx.notify();
    }
    fn event_color(&self, kind: &str) -> u32 {
        match (kind, self.dark) {
            ("missing", true) => 0xff9985,
            ("missing", false) => 0xb03622,
            ("changed", true) => 0xeabd76,
            ("changed", false) => 0x965811,
            (_, true) => 0x64cca1,
            (_, false) => 0x137654,
        }
    }
    fn activity(&self, cx: &Context<Self>) -> AnyElement {
        let mut counts = [0usize; 4];
        let mut indices = Vec::new();
        for (i, e) in self.data.events.iter().enumerate() {
            if !self.event_host.is_empty() && self.event_host != e.host {
                continue;
            }
            counts[0] += 1;
            counts[match e.kind.as_str() {
                "added" => 1,
                "missing" => 3,
                _ => 2,
            }] += 1;
            if self.event_kind.is_empty() || self.event_kind == e.kind {
                indices.push(i)
            }
        }
        let mut hosts = vec![(String::new(), self.tr("All servers", "Все серверы").into())];
        hosts.extend(self.data.event_hosts.iter().map(|h| (h.clone(), h.clone())));
        let mut kinds = row().gap_1().flex_wrap();
        for (i, (key, label)) in [
            ("", self.tr("All", "Все")),
            ("added", self.tr("Added", "Добавлены")),
            ("changed", self.tr("Changed", "Изменены")),
            ("missing", self.tr("Removed", "Удалены")),
        ]
        .into_iter()
        .enumerate()
        {
            let active = self.event_kind == key;
            kinds = kinds.child(
                row()
                    .id(("event-kind", i))
                    .px_2()
                    .h(rems(2.))
                    .rounded_md()
                    .cursor_pointer()
                    .text_size(rems(0.82))
                    .when(active, |r| {
                        r.bg(rgb(self.hot())).font_weight(FontWeight::MEDIUM)
                    })
                    .when(!active, |r| {
                        r.text_color(rgb(self.dim()))
                            .hover(|r| r.bg(rgb(self.panel())))
                    })
                    .when(i > 0, |r| {
                        r.child(
                            div()
                                .rounded_full()
                                .size(px(6.))
                                .bg(rgb(self.event_color(key))),
                        )
                    })
                    .child(label)
                    .child(self.muted(counts[i].to_string()))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.event_kind = key.into();
                        s.events_scroll = Default::default();
                        cx.notify()
                    })),
            );
        }
        col()
            .min_h_0()
            .gap_2()
            .child(
                row()
                    .flex_wrap()
                    .border_b_1()
                    .border_color(rgb(self.line()))
                    .pb_2()
                    .child(
                        self.picker("event-host", &self.event_host, hosts, cx, |s, k, _, _| {
                            s.event_host = k;
                            s.events_scroll = Default::default()
                        }),
                    )
                    .child(kinds),
            )
            .child(
                row()
                    .child(
                        self.muted(self.tr("Detected · local", "Обнаружено"))
                            .w(relative(0.25)),
                    )
                    .child(self.muted(self.tr("Server", "Сервер")).flex_1())
                    .child(
                        self.muted(self.tr("Snapshot date", "Дата снимка"))
                            .w(relative(0.25)),
                    )
                    .child(self.muted(self.tr("Event", "Событие")).w(rems(6.))),
            )
            .when(indices.is_empty(), |r| {
                r.child(
                    self.muted(self.tr(
                        "No events match these filters",
                        "Нет событий по этим фильтрам",
                    ))
                    .my_3(),
                )
            })
            .relative()
            .flex_1()
            .w_full()
            .child(
                uniform_list(
                    "events",
                    indices.len(),
                    cx.processor(move |s, range: std::ops::Range<usize>, _, _| {
                        let count = range.len();
                        range
                            .enumerate()
                            .map(|(position, i)| {
                                let e = &s.data.events[indices[i]];
                                let color = s.event_color(&e.kind);
                                row()
                                    .opacity(s.row_opacity(position, count))
                                    .w_full()
                                    .h(rems(if s.prefs.compact { 2. } else { 2.6 }))
                                    .text_size(rems(0.82))
                                    .hover(|r| r.bg(rgb(s.hot())))
                                    .border_b_1()
                                    .border_color(rgb(s.line()))
                                    .child(
                                        s.muted(s.data.stamps[indices[i]].clone())
                                            .w(relative(0.25)),
                                    )
                                    .child(div().flex_1().truncate().child(e.host.clone()))
                                    .child(s.muted(e.date.clone()).w(relative(0.25)))
                                    .child(
                                        row()
                                            .w(rems(6.))
                                            .child(div().rounded_full().size(px(6.)).bg(rgb(color)))
                                            .child(s.muted(match e.kind.as_str() {
                                                "added" => s.tr("Added", "Добавлен"),
                                                "missing" => s.tr("Removed", "Удалён"),
                                                _ => s.tr("Changed", "Изменён"),
                                            })),
                                    )
                            })
                            .collect()
                    }),
                )
                .w_full()
                .h_full()
                .track_scroll(&self.events_scroll),
            )
            .vertical_scrollbar(&self.events_scroll)
            .into_any_element()
    }
    fn history_page(&self, w: &Window, cx: &Context<Self>) -> AnyElement {
        let mut hosts = vec![(String::new(), self.tr("All servers", "Все серверы").into())];
        hosts.extend(archive::HOSTS.iter().copied().map(|h| (h.into(), h.into())));
        let points = self
            .data
            .safeguards
            .iter()
            .filter(|c| self.filter.is_empty() || self.filter == c.host)
            .map(|c| {
                (
                    format!("{}/{}", c.host, c.date),
                    format!(
                        "{} · {} · {}",
                        c.host,
                        time(c.modified, "%d.%m.%Y %H:%M:%S"),
                        bytes(c.bytes)
                    ),
                )
            })
            .collect::<Vec<_>>();
        let filters = row()
            .flex_wrap()
            .border_b_1()
            .border_color(rgb(self.line()))
            .pb_2()
            .flex_shrink_0()
            .child(self.picker("hosts", &self.filter, hosts, cx, |s, k, _, _| {
                s.filter = k;
                s.date.clear();
                s.history_scroll = Default::default()
            }))
            .child(self.date_button(cx))
            .when(!points.is_empty(), |r| {
                r.child(self.picker(
                    "safeguards",
                    self.tr("Before restore", "До восстановления"),
                    points,
                    cx,
                    |s, k, w, cx| {
                        if let Some(c) = s
                            .data
                            .safeguards
                            .iter()
                            .find(|c| format!("{}/{}", c.host, c.date) == k)
                            .cloned()
                        {
                            s.load(c, w, cx)
                        }
                    },
                ))
            })
            .when(!self.date.is_empty(), |r| {
                r.child(self.btn(
                    "clear-day",
                    display_date(&self.date, self.prefs.language == "ru"),
                    I::X,
                    true,
                    cx,
                    |s, _, _| {
                        s.date.clear();
                        s.history_scroll = Default::default()
                    },
                ))
            })
            .child(div().flex_1());
        let mut copies = Vec::new();
        let mut total = 0;
        let mut recent = BTreeMap::new();
        for (idx, c) in self.data.copies.iter().enumerate() {
            if !self.filter.is_empty() && self.filter != c.host {
                continue;
            }
            {
                let day = recent.entry(calendar_day(&c.date)).or_insert((0usize, 0u64));
                day.0 += 1;
                day.1 += c.bytes;
            }
            if self.date.is_empty() || self.date == calendar_day(&c.date) {
                copies.push(idx);
                total += c.bytes;
            }
        }
        let mut strip = row().gap_2().flex_shrink_0().mb_2();

        let width =
            f32::from(w.viewport_size().width) / f32::from(w.rem_size()) - self.layout_rail();
        let slots = if width < 43. {
            4
        } else if width < 56. {
            5
        } else {
            7
        };
        let dates: Vec<_> = recent.iter().collect();
        let start = day_window(
            dates.len(),
            slots,
            dates.iter().position(|(day, _)| **day == self.date),
        );
        for (i, (&date, &(count, size))) in dates.into_iter().skip(start).take(slots).enumerate() {
            let selected = self.date == date;
            let target = date.to_owned();
            let tip = format!(
                "{date} · {count} {} · {}",
                self.tr("snapshots", "снимков"),
                bytes(size)
            );
            strip = strip.child(
                col()
                    .id(("snapshot-day", i))
                    .flex_1()
                    .max_w(rems(13.))
                    .gap_1()
                    .p_2()
                    .rounded_md()
                    .cursor_pointer()
                    .border_1()
                    .border_color(rgb(if selected {
                        self.selection_color()
                    } else {
                        self.line()
                    }))
                    .hover(|r| r.border_color(rgb(self.dim())))
                    .child(
                        row()
                            .gap_1()
                            .child(
                                div()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_size(rems(0.82))
                                    .child(
                                        chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d")
                                            .map(|d| {
                                                d.format(if self.prefs.language == "ru" {
                                                    "%d.%m"
                                                } else {
                                                    "%m/%d"
                                                })
                                                .to_string()
                                            })
                                            .unwrap_or_else(|_| date.into()),
                                    ),
                            )
                            .when(selected, |r| {
                                r.child(
                                    Icon::new(I::Check)
                                        .size(rems(0.7))
                                        .text_color(rgb(self.accent())),
                                )
                            })
                            .child(div().flex_1())
                            .child(self.muted(format!("×{count}"))),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(rems(0.86))
                            .font_weight(FontWeight::MEDIUM)
                            .child(bytes(size)),
                    )
                    .tooltip(move |w, cx| {
                        gpui_component::tooltip::Tooltip::new(tip.clone()).build(w, cx)
                    })
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.date = if s.date == target {
                            String::new()
                        } else {
                            target.clone()
                        };
                        s.history_scroll = Default::default();
                        cx.notify()
                    })),
            );
        }
        col()
            .flex_1()
            .gap_2()
            .child(filters.child(self.muted(format!(
                "{} · {}   /   {}",
                self.tr("Snapshots", "Снимки"),
                copies.len(),
                bytes(total)
            ))))
            .when(recent.len() > 1, |b| b.child(strip))
            .when(copies.is_empty(), |r| {
                r.child(
                    self.muted(self.tr(
                        "No snapshots match these filters",
                        "Нет снимков по этим фильтрам",
                    ))
                    .my_3(),
                )
            })
            .child(
                row()
                    .child(self.muted(self.tr("Server", "Сервер")).w(relative(0.23)))
                    .child(self.muted(self.tr("Snapshot date", "Дата снимка")).flex_1())
                    .child(
                        self.muted(self.tr("Local time", "Местное время"))
                            .w(relative(0.2)),
                    )
                    .child(self.muted(self.tr("Size", "Размер")).w(relative(0.16)))
                    .when(width > 57., |r| {
                        r.child(self.muted(self.tr("Change", "Изменение")).w(rems(7.)))
                    })
                    .child(div().w(rems(7.5))),
            )
            .child(
                col()
                    .relative()
                    .flex_1()
                    .w_full()
                    .child(
                        uniform_list(
                            "snapshots",
                            copies.len(),
                            cx.processor(move |s, range: std::ops::Range<usize>, _, cx| {
                                let count = range.len();
                                range
                                    .enumerate()
                                    .map(|(position, i)| {
                                        let c = &s.data.copies[copies[i]];
                                        let target = c.clone();
                                        let check = target.clone();
                                        let item = row()
                                            .w_full()
                                            .id(("snapshot", i))
                                            .cursor_pointer()
                                            .on_click(cx.listener(move |s, _, w, cx| {
                                                if !s.busy {
                                                    s.load(target.clone(), w, cx)
                                                }
                                            }))
                                            .h(rems(if s.prefs.compact { 2.35 } else { 3. }))
                                            .border_1()
                                            .rounded_md()
                                            .border_color(gpui::rgba(0))
                                            .hover(|r| r.border_color(rgb(s.line())))
                                            .child(
                                                row()
                                                    .w(relative(0.23))
                                                    .justify_start()
                                                    .h_full()
                                                    .pl_1()
                                                    .child(
                                                        Icon::new(I::Folder)
                                                            .size(rems(0.92))
                                                            .text_color(rgb(s.dim())),
                                                    )
                                                    .child(
                                                        div()
                                                            .flex_1()
                                                            .truncate()
                                                            .text_size(rems(0.83))
                                                            .child(c.host.clone()),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .text_size(rems(0.82))
                                                    .child(c.date.clone()),
                                            )
                                            .child(
                                                s.muted(
                                                    s.data
                                                        .saved
                                                        .get(copies[i])
                                                        .cloned()
                                                        .unwrap_or_else(|| {
                                                            time(c.modified, "%d %b, %H:%M")
                                                        }),
                                                )
                                                .w(relative(0.2)),
                                            )
                                            .child(s.muted(bytes(c.bytes)).w(relative(0.16)))
                                            .when(width > 57., |r| {
                                                let delta =
                                                    s.data.deltas.get(copies[i]).copied().flatten();
                                                let label = match delta {
                                                    Some(0) => "=".to_string(),
                                                    None => "—".into(),
                                                    Some(v) => format!(
                                                        "{}{}",
                                                        if v > 0 { "+" } else { "−" },
                                                        bytes(v.unsigned_abs() as u64)
                                                    ),
                                                };
                                                r.child(
                                                    s.muted(label)
                                                        .w(rems(7.))
                                                        .when(delta.is_some_and(|v| v != 0), |d| {
                                                            d.text_color(rgb(s.fg()))
                                                        }),
                                                )
                                            })
                                            .child(div().w(rems(7.5)).child(s.btn(
                                                ("check", i),
                                                if s.checking.as_ref().is_some_and(
                                                    |(h, d, _, _)| *h == c.host && *d == c.date,
                                                ) {
                                                    s.tr("Checking…", "Проверка…")
                                                } else {
                                                    s.tr("Verify", "Проверить")
                                                },
                                                I::CircleCheck,
                                                false,
                                                cx,
                                                move |s, _, cx| {
                                                    s.check_copies(vec![check.clone()], cx)
                                                },
                                            )));
                                        item.opacity(s.row_opacity(position, count))
                                    })
                                    .collect()
                            }),
                        )
                        .w_full()
                        .h_full()
                        .track_scroll(&self.history_scroll),
                    )
                    .vertical_scrollbar(&self.history_scroll),
            )
            .into_any_element()
    }
    fn files_page(&self, w: &Window, cx: &Context<Self>) -> AnyElement {
        let available = f32::from(w.viewport_size().width) / f32::from(w.rem_size())
            - self.layout_rail()
            - 1.44;
        let narrow = available < 49.;
        let tiny = available < 33.;
        if self.active.is_none() {
            return col()
                .flex_1()
                .items_center()
                .justify_center()
                .gap_3()
                .child(
                    Icon::new(if self.busy { I::Lock } else { I::TriangleAlert })
                        .size(rems(1.6))
                        .text_color(rgb(self.dim())),
                )
                .child(if self.busy {
                    self.tr("Opening archive…", "Открытие архива…")
                } else {
                    self.tr("Could not open snapshot", "Не удалось открыть снимок")
                })
                .into_any_element();
        }

        let bar = || {
            row()
                .px_3()
                .h(rems(2.55))
                .flex_shrink_0()
                .border_b_1()
                .border_color(rgb(self.line()))
        };
        let location = row()
            .gap_2()
            .px_3()
            .py_2()
            .flex_shrink_0()
            .child(self.btn("root", "", I::FolderRoot, false, cx, |s, w, cx| {
                s.browse(String::new(), w, cx)
            }))
            .when(!self.folder.is_empty(), |r| {
                r.child(self.btn("up", "", I::ArrowUp, false, cx, |s, w, cx| {
                    let parent = s
                        .folder
                        .trim_end_matches('/')
                        .rsplit_once('/')
                        .map(|(p, _)| format!("{p}/"))
                        .unwrap_or_default();
                    s.browse(parent, w, cx)
                }))
            })
            .child(self.address_bar(cx))
            .child(
                div().w(relative(0.30)).max_w(rems(24.)).child(
                    Input::new(&self.search)
                        .focus_bordered(false)
                        .prefix(Icon::new(I::Search))
                        .cleanable(true),
                ),
            );
        let tools = row()
            .flex_wrap()
            .gap_2()
            .px_3()
            .pb_2()
            .flex_shrink_0()
            .child(self.places(&self.active.as_ref().unwrap().host, false, &self.folder, cx))
            .child(div().flex_1())
            .when(!self.folder.is_empty(), |r| {
                r.child(row().px_1().child(self.btn(
                    "scope",
                    if self.scoped_search {
                        self.tr("This folder", "Эта папка")
                    } else {
                        self.tr("All folders", "Все папки")
                    },
                    I::ListFilter,
                    self.scoped_search,
                    cx,
                    |s, _, _| {
                        s.scoped_search ^= true;
                        s.rebuild()
                    },
                )))
            })
            .when(!self.changed.is_empty(), |r| {
                r.child(self.btn(
                    "diff",
                    self.tr("Changes only", "Только изменения"),
                    I::ListFilter,
                    self.changes,
                    cx,
                    |s, _, _| {
                        s.changes ^= true;
                        s.rebuild()
                    },
                ))
            });
        let left = col()
            .w(relative(0.29))
            .min_w(rems(if tiny {
                12.
            } else if narrow {
                14.5
            } else {
                17.
            }))
            .max_w(rems(31.))
            .border_r_1()
            .border_color(rgb(self.line()))
            .child(
                bar()
                    .gap_1()
                    .child(self.tr("Files", "Файлы"))
                    .child(self.muted(self.rows.len().to_string()))
                    .child(div().flex_1())
                    .child(self.btn(
                        "sort",
                        if self.by_size {
                            self.tr("Size", "Размер")
                        } else {
                            self.tr("Name", "Имя")
                        },
                        I::ArrowDownUp,
                        false,
                        cx,
                        |s, _, _| {
                            s.by_size ^= true;
                            s.rebuild()
                        },
                    )),
            )
            .when(self.rows.is_empty(), |b| {
                b.child(
                    self.muted(self.tr("No matching files", "Нет подходящих файлов"))
                        .mt_3(),
                )
            })
            .child(
                col()
                    .relative()
                    .flex_1()
                    .w_full()
                    .px_1()
                    .child(
                        uniform_list(
                            "directory",
                            self.rows.len(),
                            cx.processor(|s, range: std::ops::Range<usize>, _, cx| {
                                let count = range.len();
                                range
                                    .enumerate()
                                    .map(|(position, i)| {
                                        let r = &s.rows[i];
                                        let hover = s.line();
                                        let current = !r.dir && s.selected == Some(r.index);
                                        row()
                                            .opacity(s.row_opacity(position, count))
                                            .id(("entry", i))
                                            .justify_start()
                                            .text_left()
                                            .w_full()
                                            .px_3()
                                            .gap_2()
                                            .h(rems(if !s.query.is_empty() {
                                                3.
                                            } else if s.prefs.compact {
                                                1.5
                                            } else {
                                                2.0
                                            }))
                                            .rounded_sm()
                                            .cursor_pointer()
                                            .border_1()
                                            .border_color(gpui::rgba(0))
                                            .when(!current, |b| {
                                                b.hover(move |b| b.border_color(rgb(hover)))
                                            })
                                            .when(current, |b| {
                                                b.border_color(rgb(s.selection_color()))
                                                    .font_weight(FontWeight::MEDIUM)
                                            })
                                            .child(
                                                Icon::new(if r.dir {
                                                    I::Folder
                                                } else if requires_reveal(&s.files[r.index].name) {
                                                    I::Lock
                                                } else {
                                                    I::File
                                                })
                                                .size(rems(0.85))
                                                .text_color(rgb(if current {
                                                    s.selection_color()
                                                } else if r.dir {
                                                    s.accent()
                                                } else {
                                                    s.dim()
                                                })),
                                            )
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .truncate()
                                                    .text_size(rems(0.82))
                                                    .child(if s.query.is_empty() {
                                                        r.label.clone()
                                                    } else {
                                                        r.label
                                                            .rsplit('/')
                                                            .next()
                                                            .unwrap_or(&r.label)
                                                            .to_owned()
                                                    })
                                                    .when(!s.query.is_empty(), |v| {
                                                        v.child(
                                                            s.muted(
                                                                r.label
                                                                    .rsplit_once('/')
                                                                    .map(|(p, _)| p)
                                                                    .unwrap_or("/"),
                                                            )
                                                            .truncate()
                                                            .when(current, |v| {
                                                                v.text_color(rgb(s.fg()))
                                                            }),
                                                        )
                                                    }),
                                            )
                                            .child(
                                                s.muted(bytes(r.bytes))
                                                    .when(current, |v| v.text_color(rgb(s.fg()))),
                                            )
                                            .on_click(cx.listener(move |s, _, w, cx| {
                                                if s.busy {
                                                    return;
                                                }
                                                let Some(r) = s.rows.get(i) else { return };
                                                if r.dir {
                                                    s.browse(
                                                        format!("{}{}/", s.folder, r.label),
                                                        w,
                                                        cx,
                                                    );
                                                } else {
                                                    s.show(r.index, w, cx)
                                                }
                                                cx.notify()
                                            }))
                                    })
                                    .collect()
                            }),
                        )
                        .w_full()
                        .h_full()
                        .track_scroll(&self.files_scroll),
                    )
                    .vertical_scrollbar(&self.files_scroll),
            );
        let mut right = col().flex_1();
        if let Some(index) = self.selected {
            let name = self.files[index].name.clone();
            let basename = name.rsplit('/').next().unwrap_or(&name).to_owned();
            right = right.child(
                bar()
                    .child(Icon::new(if self.protected {
                        I::Lock
                    } else {
                        I::FileText
                    }))
                    .child(
                        div()
                            .id("file-name")
                            .flex_1()
                            .truncate()
                            .child(basename)
                            .tooltip(move |w, cx| {
                                gpui_component::tooltip::Tooltip::new(name.clone()).build(w, cx)
                            }),
                    )
                    .child(self.muted(bytes(self.files[index].bytes)))
                    .child(self.btn("close-preview", "", I::X, false, cx, |s, w, cx| {
                        s.back(w, cx)
                    })),
            );
            if let Some(node) = self
                .active
                .as_ref()
                .and_then(|c| archive::nodes::node(&c.host))
            {
                let file = &self.files[index];
                let mut options = row().flex_wrap().px_2();
                let mut found = false;
                for (id, plan) in node.restore.iter().enumerate() {
                    if file.bytes > 0 && plan.only(&file.name).is_some() {
                        found = true;
                        options = options.child(self.btn(
                            ("one-file", id),
                            format!(
                                "{} · {}",
                                self.tr("Restore file", "Вернуть файл на сервер"),
                                plan.title
                            ),
                            I::Server,
                            false,
                            cx,
                            move |s, w, cx| {
                                s.service = format!("@file:{id}:{index}");
                                s.restore_result = None;
                                s.verified = false;
                                s.push(Restore, w, cx)
                            },
                        ));
                    }
                }
                if !found && file.bytes > 0 && node.data_plan(&file.name).is_some() {
                    found = true;
                    options = options.child(self.btn(
                        "return-data",
                        self.tr("Restore file to server", "Вернуть файл на сервер"),
                        I::Server,
                        false,
                        cx,
                        move |s, w, cx| {
                            s.service = format!("@file:{}:{index}", archive::nodes::DATA_FILE);
                            s.restore_result = None;
                            s.verified = false;
                            s.push(Restore, w, cx)
                        },
                    ));
                }
                right = if found {
                    right.child(options)
                } else {
                    right.child(div().px_2().child(self.muted(self.tr(
                        "No single-file restore profile for this file",
                        "Для этого файла нет профиля восстановления на сервер",
                    ))))
                };
            }
            if self.preview.is_null() {
                if !self.busy {
                    let message = if self.protected {
                        self.tr(
                            "Switching windows or snapshots hides the contents again.",
                            "При смене окна или снимка содержимое снова скроется.",
                        )
                    } else {
                        self.tr("The file could not be read.", "Не удалось прочитать файл.")
                    };
                    right = right.child(
                        col()
                            .flex_1()
                            .items_center()
                            .justify_center()
                            .gap_3()
                            .px_4()
                            .child(
                                Icon::new(if self.protected {
                                    I::ShieldCheck
                                } else {
                                    I::File
                                })
                                .size(rems(2.))
                                .text_color(rgb(self.dim())),
                            )
                            .child(if self.protected {
                                self.tr("Protected preview", "Защищённый просмотр")
                            } else {
                                self.tr("Preview unavailable", "Просмотр недоступен")
                            })
                            .child(self.muted(message).text_center())
                            .child(self.btn(
                                "reveal",
                                if self.protected {
                                    self.tr("Show contents", "Показать содержимое")
                                } else {
                                    self.tr("Retry", "Повторить")
                                },
                                I::Eye,
                                true,
                                cx,
                                move |s, _, cx| {
                                    s.revealed = s.protected;
                                    s.read(index, s.num, false, cx)
                                },
                            )),
                    );
                }
            } else {
                let pages = self.preview["pages"].as_u64().unwrap_or(1) as u32;
                if self.preview["kind"] == "Binary" {
                    right = right.child(
                        col()
                            .flex_1()
                            .gap_2()
                            .items_center()
                            .justify_center()
                            .child(Icon::new(I::File))
                            .child(self.tr("Binary file", "Двоичный файл"))
                            .child(self.muted(self.tr(
                                "No preview available for this format.",
                                "Просмотр этого формата не поддерживается.",
                            ))),
                    );
                } else if self.document.is_some() {
                    right = right
                        .child(
                            bar()
                                .child(self.btn(
                                    "zoom",
                                    if self.zoom {
                                        self.tr("Fit", "Вписать")
                                    } else {
                                        self.tr("Enlarge", "Увеличить")
                                    },
                                    I::Monitor,
                                    self.zoom,
                                    cx,
                                    |s, _, cx| {
                                        s.zoom = !s.zoom;
                                        if let Some(doc) = &s.document {
                                            doc.resize()
                                        }
                                        cx.notify()
                                    },
                                ))
                                .child(div().flex_1())
                                .child(self.btn(
                                    "mask",
                                    self.tr("Hide", "Скрыть"),
                                    I::EyeOff,
                                    false,
                                    cx,
                                    |s, w, cx| s.hide_preview(w, cx),
                                )),
                        )
                        .child(self.document_view(cx));
                } else if let Some(pic) = &self.picture {
                    right = right
                        .child(
                            bar()
                                .child(self.btn(
                                    "zoom",
                                    if self.zoom {
                                        self.tr("Fit", "Вписать")
                                    } else {
                                        self.tr("Enlarge", "Увеличить")
                                    },
                                    I::Monitor,
                                    self.zoom,
                                    cx,
                                    |s, _, cx| {
                                        s.zoom = !s.zoom;
                                        cx.notify()
                                    },
                                ))
                                .child(div().flex_1())
                                .child(self.btn(
                                    "mask",
                                    self.tr("Hide", "Скрыть"),
                                    I::EyeOff,
                                    false,
                                    cx,
                                    |s, w, cx| s.hide_preview(w, cx),
                                )),
                        )
                        .child(
                            div()
                                .id(("media-scroll", self.num as usize))
                                .flex_1()
                                .min_h_0()
                                .min_w_0()
                                .relative()
                                .when(self.zoom, |v| v.overflow_scroll())
                                .when(!self.zoom, |v| v.overflow_hidden())
                                .p_2()
                                .child(
                                    gpui::img(pic.clone())
                                        .when(!self.zoom, |v| {
                                            v.absolute()
                                                .top_0()
                                                .left_0()
                                                .size_full()
                                                .min_w_0()
                                                .min_h_0()
                                        })
                                        .when(self.zoom, |v| {
                                            v.flex_shrink_0()
                                                .w(px(
                                                    self.preview["width"].as_u64().unwrap_or(800)
                                                        as f32,
                                                ))
                                                .h(px(
                                                    self.preview["height"].as_u64().unwrap_or(800)
                                                        as f32,
                                                ))
                                        })
                                        .object_fit(gpui::ObjectFit::Contain),
                                ),
                        );
                } else {
                    right = right
                        .child(
                            bar()
                                .gap_1()
                                .child(div().min_w_0().flex_1().child(
                                    Input::new(&self.find).focus_bordered(false).cleanable(true),
                                ))
                                .when(self.protected, |b| {
                                    b.child(self.btn(
                                        "mask",
                                        if narrow {
                                            ""
                                        } else {
                                            self.tr("Hide", "Скрыть")
                                        },
                                        I::EyeOff,
                                        false,
                                        cx,
                                        |s, w, cx| s.hide_preview(w, cx),
                                    ))
                                })
                                .child(self.set(
                                    "wrap",
                                    if narrow {
                                        ""
                                    } else {
                                        self.tr("Wrap", "Перенос")
                                    },
                                    I::TextWrap,
                                    self.prefs.wrap,
                                    cx,
                                    |p| p.wrap ^= true,
                                ))
                                .when(!self.protected, |b| {
                                    b.child(self.btn(
                                        "copy",
                                        if narrow {
                                            ""
                                        } else {
                                            self.tr("Copy page", "Копировать")
                                        },
                                        I::Copy,
                                        false,
                                        cx,
                                        |s, _, cx| {
                                            cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                                s.preview["text"]
                                                    .as_str()
                                                    .unwrap_or_default()
                                                    .into(),
                                            ))
                                        },
                                    ))
                                }),
                        )
                        .child(
                            div().flex_1().min_h_0().p_2().child(
                                Textarea::new(&self.reader.as_ref().unwrap().3)
                                    .readonly(true)
                                    .font_family("Noto Sans Mono")
                                    .text_size(rems(0.83))
                                    .h_full()
                                    .appearance(false),
                            ),
                        );
                }
                right = right.child(
                    row()
                        .border_t_1()
                        .border_color(rgb(self.line()))
                        .px_2()
                        .py_1()
                        .flex_shrink_0()
                        .child(self.btn(
                            "export",
                            self.tr("Export file…", "Экспорт файла…"),
                            I::Download,
                            false,
                            cx,
                            move |s, _, cx| s.read(index, 0, true, cx),
                        ))
                        .child(self.muted(
                            match self.preview["kind"].as_str().unwrap_or_default() {
                                "Текст" => self.tr("Text", "Текст"),
                                kind => kind,
                            },
                        ))
                        .child(div().flex_1())
                        .when(pages > 1 && self.document.is_none(), |r| {
                            r.child(self.btn(
                                "prev",
                                "",
                                I::ChevronLeft,
                                false,
                                cx,
                                move |s, _, cx| {
                                    if s.num > 0 {
                                        s.read(index, s.num - 1, false, cx)
                                    }
                                },
                            ))
                            .child(format!("{} / {}", self.num + 1, pages))
                            .child(self.btn(
                                "next",
                                "",
                                I::ChevronRight,
                                false,
                                cx,
                                move |s, _, cx| {
                                    if s.num + 1 < pages {
                                        s.read(index, s.num + 1, false, cx)
                                    }
                                },
                            ))
                        }),
                );
            }
        } else {
            let ms = self.motion.summary_start.map_or(390., |start| {
                start.elapsed().as_secs_f32() * 1000. * self.prefs.speed()
            });
            let progress = ease(ms / 320.);
            let total: u64 = self.buckets.iter().map(|b| b.1).sum();
            right = right
                .child(
                    bar()
                        .child(Icon::new(I::Folder).size(rems(0.94)))
                        .child(div().flex_1().truncate().child(if !self.query.is_empty() {
                            self.tr("Search results", "Результаты поиска").to_owned()
                        } else if self.folder.is_empty() {
                            self.tr("Archive contents", "Содержимое архива").to_owned()
                        } else {
                            self.folder.trim_end_matches('/').to_owned()
                        }))
                        .child(self.muted(format!(
                            "{} {}   ·   {}",
                            self.buckets.iter().map(|b| b.0).sum::<usize>(),
                            self.tr("files", "файлов"),
                            sized(total, progress)
                        ))),
                )
                .child(
                    bar()
                        .child(self.muted(self.tr("Storage by type", "Объём по типам")))
                        .child(div().flex_1())
                        .child(
                            self.muted(
                                self.active
                                    .as_ref()
                                    .map(|c| format!("{} · {}", c.host, snapshot_label(c)))
                                    .unwrap_or_default(),
                            ),
                        ),
                );
            let mut list = col().p_3().gap_1();
            let buckets = self.buckets;
            let dark = [0xffffff, 0xbfbfbf, 0x939393, 0xdddddd, 0xababab, 0x828282, 0x666666];
            let light = [0x202020, 0x505050, 0x737373, 0x373737, 0x636363, 0x868686, 0x999999];
            let colors = std::array::from_fn::<_, 7, _>(|i| self.tone(dark[i], light[i]));
            let mut offset = 0.;
            let mut stripe = row().bg(rgb(self.line())).h(px(7.)).gap_0().overflow_hidden().rounded_sm();
            let mut legend = col().gap_1();
            for (i, (count, n)) in buckets.into_iter().enumerate().filter(|(_, b)| b.0 > 0) {
                let label = [
                    self.tr("Databases", "Базы"),
                    self.tr("Config", "Настройки"),
                    self.tr("Code", "Код"),
                    self.tr("Images", "Изображения"),
                    self.tr("Documents", "Документы"),
                    self.tr("Archives", "Архивы"),
                    self.tr("Other", "Прочее"),
                ][i];
                let share = n as f32 / total.max(1) as f32;
                let visible = revealed_share(offset, share, progress);
                offset += share;
                let reveal = wave(ms, i, 7, 95., 230.);
                stripe = stripe.child(
                    div()
                        .h_full()
                        .w(relative(visible))
                        .bg(rgb(colors[i])),
                );
                let part = 100. * n as f64 / total.max(1) as f64;
                legend = legend.child(
                    row()
                        .opacity(0.35 + 0.65 * reveal)
                        .py_1()
                        .child(div().size(px(8.)).rounded_sm().bg(rgb(colors[i])))
                        .child(div().flex_1().text_size(rems(0.82)).child(label))
                        .child(self.muted(count.to_string()).w(relative(0.18)).text_right())
                        .child(self.muted(sized(n, reveal)).w(rems(5.5)).text_right())
                        .when(!narrow, |r| {
                            r.child(self.muted(format!("{part:.1}%")).w(rems(4.5)).text_right())
                        }),
                );
            }
            list = list
                .child(
                    col()
                        .p_3()
                        .rounded_md()
                        .border_1()
                        .border_color(rgb(self.line()))
                        .gap_2()
                        .mb_3()
                        .child(stripe)
                        .child(
                            row()
                                .child(self.muted(self.tr("Type", "Тип")).flex_1())
                                .child(
                                    self.muted(self.tr("Files", "Файлы"))
                                        .w(relative(0.18))
                                        .text_right(),
                                )
                                .child(
                                    self.muted(self.tr("Size", "Размер"))
                                        .w(rems(5.5))
                                        .text_right(),
                                )
                                .when(!narrow, |r| {
                                    r.child(
                                        self.muted(self.tr("Share", "Доля"))
                                            .w(rems(4.5))
                                            .text_right(),
                                    )
                                }),
                        )
                        .child(legend),
                )
                .child(div().px_2().mb_2().child(if self.largest.is_empty() {
                    self.tr("No matching files", "Нет подходящих файлов")
                } else {
                    if narrow {
                        self.tr("Largest files", "Крупные файлы")
                    } else {
                        self.tr("Largest files · relative size", "Файлы по размеру")
                    }
                }));
            let peak = self
                .largest
                .first()
                .map_or(1, |&i| self.files[i].bytes.max(1));
            for (rank, &i) in self.largest.iter().enumerate() {
                let fill = wave(ms, rank, self.largest.len(), 115., 275.);
                let f = &self.files[i];
                let full = f.name.clone();
                list = list.child(
                    row()
                        .opacity(0.42 + 0.58 * fill)
                        .id(("large", i))
                        .tooltip(move |w, cx| {
                            gpui_component::tooltip::Tooltip::new(full.clone()).build(w, cx)
                        })
                        .px_2()
                        .h(rems(2.1))
                        .rounded_md()
                        .border_1()
                        .border_color(gpui::rgba(0))
                        .hover(|b| b.border_color(rgb(self.line())))
                        .cursor_pointer()
                        .child(
                            Icon::new(if requires_reveal(&f.name) {
                                I::Lock
                            } else {
                                I::File
                            })
                            .size(rems(0.81))
                            .text_color(rgb(self.dim())),
                        )
                        .child(div().flex_1().truncate().text_size(rems(0.81)).child(
                            if self.query.is_empty() {
                                f.name
                                    .strip_prefix(&self.folder)
                                    .unwrap_or(&f.name)
                                    .to_owned()
                            } else {
                                f.name.clone()
                            },
                        ))
                        .when(!narrow, |r| {
                            r.child(
                                div()
                                    .w(relative(0.22))
                                    .rounded_full()
                                    .bg(rgb(self.line()))
                                    .h(px(4.))
                                    .child(
                                        div()
                                            .rounded_full()
                                            .bg(rgb(self.accent()))
                                            .h_full()
                                            .w(relative(fill * f.bytes as f32 / peak as f32)),
                                    ),
                            )
                        })
                        .child(self.muted(sized(f.bytes, fill)).text_right().w(rems(5.5)))
                        .on_click(cx.listener(move |s, _, w, cx| {
                            if !s.busy {
                                s.show(i, w, cx);
                                cx.notify()
                            }
                        })),
                )
            }
            right = right.child(
                div()
                    .id("largest-files")
                    .flex_1()
                    .overflow_y_scroll()
                    .child(list),
            );
        }
        col()
            .flex_1()
            .rounded_lg()
            .border_1()
            .border_color(rgb(self.line()))
            .overflow_hidden()
            .child(location)
            .child(tools)
            .child(
                row()
                    .border_t_1()
                    .border_color(rgb(self.line()))
                    .gap_0()
                    .min_h_0()
                    .flex_1()
                    .when(!self.zoom, |r| r.child(left.h_full()))
                    .child(self.enter(
                        right.h_full(),
                        ("preview", self.selected.map_or(0, |i| i + 1)),
                    )),
            )
            .into_any_element()
    }
    fn browse(&mut self, path: String, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.editing_path = false;
        if let Some(c) = &self.active {
            self.remember(&c.host.clone(), false, self.folder.clone());
        }
        self.trail.visit(&self.folder);
        self.trail.visit(&path);
        if self.folder != path {
            self.motion.rows = Some(std::time::Instant::now());
        }
        self.folder = path;
        if self.folder.is_empty() {
            self.scoped_search = false;
        }
        self.selected = None;
        self.document = None;
        self.picture = None;
        self.zoom = false;
        self.preview = Value::Null;
        self.epoch += 1;
        self.reset_search(w, cx, String::new());
        cx.notify()
    }
    fn show(&mut self, i: usize, w: &mut Window, cx: &mut Context<Self>) {
        self.find.update(cx, |v, cx| v.set_value("", w, cx));
        self.select_file(i, cx)
    }
    fn hide_preview(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.protected = true;
        self.revealed = false;
        self.document = None;
        self.picture = None;
        self.zoom = false;
        self.preview = Value::Null;
        self.reader = None;
        self.needle.clear();
        self.find.update(cx, |v, cx| v.set_value("", w, cx));
        self.epoch += 1;
    }
    fn select_file(&mut self, i: usize, cx: &mut Context<Self>) {
        self.needle.clear();
        self.document = None;
        self.picture = None;
        self.zoom = false;
        self.preview = Value::Null;
        self.selected = Some(i);
        self.num = 0;
        self.protected = !self.prefs.auto_preview || requires_reveal(&self.files[i].name);
        self.revealed = false;
        if !self.protected {
            self.read(i, 0, false, cx)
        }
    }
    fn theme_sample(
        &self,
        i: usize,
        label: &'static str,
        icon: I,
        cx: &Context<Self>,
    ) -> AnyElement {
        let active = self.prefs.theme == i;
        let mut sample = row().gap_0().h(rems(4.6)).rounded_md().overflow_hidden();
        for dark in [false, true] {
            if i != 0 && dark != (i == 2) {
                continue;
            }
            let surface = if dark { 0x080808 } else { 0xffffff };
            let ink = if dark { 0x595959 } else { 0xc3c6cb };
            let mut side = col()
                .h_full()
                .w(relative(0.23))
                .p_2()
                .gap_1()
                .bg(rgb(if dark { 0x202020 } else { 0xe7e9ed }));
            for n in 0..4 {
                side = side.child(div().h(rems(0.28)).rounded_sm().bg(rgb(if n == 0 {
                    COLORS[self.prefs.accent.min(5)]
                } else {
                    ink
                })));
            }
            sample = sample.child(
                row()
                    .gap_0()
                    .flex_1()
                    .h_full()
                    .bg(rgb(surface))
                    .child(side)
                    .child(
                        col()
                            .flex_1()
                            .gap_2()
                            .p_2()
                            .child(
                                div()
                                    .w(relative(0.52))
                                    .h(rems(0.33))
                                    .rounded_sm()
                                    .bg(rgb(ink)),
                            )
                            .child(row().gap_1().children((0..2).map(|_| {
                                div()
                                    .flex_1()
                                    .h(rems(1.35))
                                    .border_1()
                                    .rounded_sm()
                                    .border_color(rgb(ink))
                            })))
                            .child(div().w(relative(0.8)).h(px(2.)).bg(rgb(ink))),
                    ),
            );
        }
        col()
            .id(("theme", i))
            .flex_1()
            .cursor_pointer()
            .gap_2()
            .p_2()
            .rounded_lg()
            .border_1()
            .border_color(rgb(if active { self.accent() } else { self.line() }))
            .child(sample)
            .child(
                row()
                    .px_1()
                    .child(Icon::new(icon).size(rems(0.9)))
                    .child(label)
                    .when(active, |b| {
                        b.child(div().flex_1())
                            .child(Icon::new(I::Check).text_color(rgb(self.accent())))
                    }),
            )
            .on_click(cx.listener(move |s, _, w, cx| {
                s.prefs.theme = i;
                s.style(w, cx);
                s.persist();
                cx.notify()
            }))
            .into_any_element()
    }
    fn settings(&self, w: &Window, cx: &Context<Self>) -> AnyElement {
        use gpui_component::{Disableable, switch::Switch};
        let p = &self.prefs;
        let option = |label: &'static str| {
            row()
                .min_h(rems(3.25))
                .flex_shrink_0()
                .border_t_1()
                .border_color(rgb(self.line()))
                .child(label)
                .child(div().flex_1())
        };
        let group = |label: &'static str| {
            div()
                .mt_4()
                .mb_2()
                .font_weight(FontWeight::MEDIUM)
                .text_size(rems(1.))
                .child(label)
        };
        let names = [
            self.tr("Iris", "Ирис"),
            self.tr("Ocean", "Океан"),
            self.tr("Jade", "Нефрит"),
            self.tr("Amber", "Янтарь"),
            self.tr("Rose", "Роза"),
            self.tr("Graphite", "Графит"),
        ];
        let mut accents = row().gap_2();
        for (i, &color) in COLORS.iter().enumerate() {
            let name = names[i];
            accents = accents.child(
                div()
                    .id(("accent", i))
                    .size(rems(1.44))
                    .p(px(3.))
                    .rounded_full()
                    .border_1()
                    .border_color(rgb(if p.accent == i { color } else { self.line() }))
                    .cursor_pointer()
                    .child(div().size_full().rounded_full().bg(rgb(color)))
                    .tooltip(move |w, cx| gpui_component::tooltip::Tooltip::new(name).build(w, cx))
                    .on_click(cx.listener(move |s, _, w, cx| {
                        if !s.busy {
                            s.prefs.accent = i;
                            s.style(w, cx);
                            s.persist();
                        }
                    })),
            );
        }
        let toggle = |id: &'static str, label: &'static str, on: bool, f: fn(&mut Prefs, bool)| {
            option(label).child(
                Switch::new(id)
                    .accessibility_label(label)
                    .checked(on)
                    .color(rgb(self.accent()))
                    .on_change(cx.listener(move |s, on, _, cx| {
                        f(&mut s.prefs, *on);
                        s.persist();
                        cx.notify()
                    })),
            )
        };
        let enabled = self.data.status["enabled"] == true;
        let languages = self.picker(
            "language",
            &p.language,
            vec![
                ("en".into(), "English".into()),
                ("ru".into(), "Русский".into()),
            ],
            cx,
            |s, k, w, cx| {
                s.prefs.language = k;
                s.style(w, cx);
                s.persist()
            },
        );
        let scales = self.picker(
            "scale",
            &p.scale.to_string(),
            (90..=160)
                .step_by(5)
                .map(|n| (n.to_string(), format!("{n}%")))
                .collect(),
            cx,
            |s, k, w, cx| {
                if let Ok(n) = k.parse() {
                    s.prefs.scale = n;
                    s.style(w, cx);
                    s.persist()
                }
            },
        );
        let appearance = col()
            .flex_shrink_0()
            .text_size(rems(0.91))
            .child(
                row()
                    .mb_2()
                    .child(group(self.tr("Appearance", "Внешний вид")))
                    .child(div().flex_1())
                    .child(self.btn(
                        "reset",
                        self.tr("Reset interface", "Сбросить интерфейс"),
                        I::RotateCcw,
                        false,
                        cx,
                        |s, w, cx| {
                            s.prefs = Prefs {
                                auto_updates: s.prefs.auto_updates,
                                auto_install: s.prefs.auto_install,
                                comments: std::mem::take(&mut s.prefs.comments),
                                stars: std::mem::take(&mut s.prefs.stars),
                                places: std::mem::take(&mut s.prefs.places),
                                ..Default::default()
                            };
                            s.style(w, cx);
                            s.persist();
                        },
                    )),
            )
            .child(
                row()
                    .gap_3()
                    .mb_4()
                    .flex_shrink_0()
                    .child(self.theme_sample(0, self.tr("System", "Системная"), I::Monitor, cx))
                    .child(self.theme_sample(1, self.tr("Light", "Светлая"), I::Sun, cx))
                    .child(self.theme_sample(2, self.tr("Dark", "Тёмная"), I::Moon, cx)),
            )
            .child(
                option(self.tr("Accent color", "Акцентный цвет"))
                    .child(self.muted(names[p.accent.min(5)]))
                    .child(accents),
            )
            .child(option(self.tr("Language", "Язык")).child(languages))
            .child(toggle(
                "compact",
                self.tr("Compact rows", "Компактные строки"),
                p.compact,
                |p, v| p.compact = v,
            ))
            .child(
                option(self.tr("Interface scale", "Масштаб интерфейса"))
                    .child(self.muted("Ctrl − / +"))
                    .child(scales),
            );
        let total: u64 = self.data.copies.iter().map(|c| c.bytes).sum();
        let mut usage = self.card().flex_shrink_0().gap_3().child(
            row()
                .child(
                    div()
                        .flex_1()
                        .font_weight(FontWeight::MEDIUM)
                        .child(format!(
                            "{} · {}",
                            self.tr("Local snapshots", "Локальные снимки"),
                            self.data.copies.len()
                        )),
                )
                .child(div().text_size(rems(1.25)).child(self.animated_size(total))),
        );
        for &h in archive::HOSTS.iter() {
            let copies = self.data.copies.iter().filter(|c| c.host == h);
            let sum = copies.clone().map(|c| c.bytes).sum::<u64>();
            usage = usage.child(
                row()
                    .gap_3()
                    .id(format!("storage-host-{h}"))
                    .cursor_pointer()
                    .hover(|r| r.bg(rgb(self.hot())))
                    .child(div().w(rems(10.)).truncate().child(h))
                    .child(
                        div()
                            .flex_1()
                            .rounded_full()
                            .h(px(6.))
                            .bg(rgb(self.line()))
                            .child(
                                div()
                                    .h_full()
                                    .rounded_full()
                                    .bg(rgb(self.accent()))
                                    .w(relative(sum as f32 / total.max(1) as f32)),
                            ),
                    )
                    .child(
                        self.muted(format!("{} / {}", copies.count(), self.limit(h)))
                            .w(rems(4.)),
                    )
                    .child(
                        div()
                            .w(rems(6.))
                            .text_right()
                            .child(self.animated_size(sum)),
                    )
                    .child(Icon::new(I::ChevronRight).size(rems(0.9)))
                    .on_click(
                        cx.listener(move |s, _, w, cx| s.history(h.into(), String::new(), w, cx)),
                    ),
            );
        }
        let workspace = col()
            .flex_shrink_0()
            .text_size(rems(0.91))
            .child(group(self.tr("Backup storage", "Хранение копий")))
            .child(
                option(self.tr("Backup folder", "Папка резервных копий"))
                    .child(
                        self.muted(self.data.info["storage"].as_str().unwrap_or("…"))
                            .truncate(),
                    )
                    .when(self.data.status["syncing"] != true, |r| {
                        r.child(self.btn(
                            "move",
                            self.tr("Move…", "Перенести…"),
                            I::Folder,
                            false,
                            cx,
                            |s, _, cx| s.job(cx, move_storage(), |s, _, cx| s.refresh(cx)),
                        ))
                    }),
            )
            .child(
                self.muted(self.tr(
                    "Choose an empty folder for existing and future snapshots.",
                    "Выберите пустую папку для текущих и будущих копий.",
                ))
                .mb_3(),
            );
        let workspace = workspace.child(usage);
        let appearance = appearance
            .child(toggle(
                "auto-preview",
                self.tr("Automatically preview files", "Автопросмотр обычных файлов"),
                p.auto_preview,
                |p, v| p.auto_preview = v,
            ))
            .child(
                self.muted(self.tr(
                    "Automatic preview may display secrets in unrecognized formats.",
                    "При автоматическом просмотре на экран могут попасть нераспознанные секреты.",
                ))
                .mb_2(),
            )
            .child(toggle(
                "media",
                self.tr(
                    "Preview images, PDF and archives",
                    "Просмотр изображений, PDF и архивов",
                ),
                p.media_enabled,
                |p, v| p.media_enabled = v,
            ))
            .child(
                self.muted(self.tr(
                    "Up to 32 MiB. PDF, SVG and archives need bubblewrap and viewer tools.",
                    "До 32 МиБ. Для PDF, SVG и архивов нужны bubblewrap и утилиты просмотра.",
                ))
                .mb_2(),
            )
            .child(toggle(
                "wrap",
                self.tr("Wrap long lines", "Перенос длинных строк"),
                p.wrap,
                |p, v| p.wrap = v,
            ))
            .map(|r| {
                let r = {
                    let label = self.tr("Start Veyra in the tray at sign-in", "Запускать Veyra в трее при входе в систему");
                    r.child(option(label).child(
                        Switch::new("launch-at-login")
                            .accessibility_label(label)
                            .checked(self.login_enabled)
                            .color(rgb(self.accent()))
                            .on_change(cx.listener(|s, on: &bool, _, cx| {
                                if let Err(e) = tray::set_login(*on) {
                                    s.message = e.to_string();
                                }
                                s.login_enabled = tray::login_enabled();
                                cx.notify();
                            })),
                    ))
                };
                r
            })
            .child(toggle(
                "tray-on-close",
                self.tr(
                    "Keep Veyra in the tray when closing",
                    "Сворачивать в трей при закрытии",
                ),
                p.close_to_tray,
                |p, v| p.close_to_tray = v,
            ))
            .child(toggle(
                "motion",
                self.tr("Interface animations", "Анимации интерфейса"),
                p.motion,
                |p, v| p.motion = v,
            ))
            .when(p.motion, |b| {
                b.child(
                    row()
                        .min_h(rems(2.6))
                        .justify_between()
                        .child(self.tr("Animation speed", "Скорость анимаций"))
                        .child(
                            self.picker(
                                "motion-speed",
                                &p.motion_speed.to_string(),
                                [50, 75, 100, 125, 150, 200]
                                    .into_iter()
                                    .map(|n| (n.to_string(), format!("{}×", n as f32 / 100.)))
                                    .collect(),
                                cx,
                                |s, v, _, cx| {
                                    s.prefs.motion_speed = v.parse().unwrap_or(100);
                                    s.persist();
                                    cx.notify()
                                },
                            ),
                        ),
                )
            });
        let packaged = update::packaged();
        let updates = match &self.updates {
            update::State::Idle if packaged => self.tr("Install updates with your system package manager.", "Обновления устанавливаются через пакетный менеджер системы."),
            update::State::Ready(_) if packaged => self.tr("Verified. Open the downloaded package to install.", "Подпись проверена. Откройте скачанный пакет для установки."),
            update::State::Idle if p.auto_updates && p.auto_install => self.tr("Updates install on the next launch.", "Обновления установятся при следующем запуске."),
            update::State::Ready(_) if p.auto_updates && p.auto_install => self.tr("Verified. Quit and reopen Veyra to install.", "Подпись проверена. Выйдите из Veyra и откройте её снова."),
            update::State::Idle => self.tr("Installation requires your confirmation.", "Установку вы запускаете сами."),
            update::State::Checking => self.tr("Checking GitHub and verifying the download…", "Проверка GitHub и подписи обновления…"),
            update::State::Current => self.tr("Up to date", "Установлена последняя версия"),
            update::State::Ready(_) => self.tr("Downloaded and verified", "Обновление скачано, подпись проверена"),
            update::State::Failed => self.tr("Update failed. Check your connection, curl and OpenSSH.", "Ошибка обновления. Проверьте сеть, curl и OpenSSH."),
        };
        let update_page = col()
            .flex_shrink_0()
            .text_size(rems(0.91))
            .child(group(self.tr("Updates", "Обновления")))
            .child(row().gap_3().flex_wrap().min_h(rems(3.25))
                .child(self.muted(format!("Veyra {} · {updates}", env!("CARGO_PKG_VERSION"))).flex_1())
                .when(matches!(self.updates, update::State::Ready(_)), |r| {
                    r.child(self.btn("show-update", self.tr("Show file", "Показать файл"), I::Folder, false, cx,
                        |s, _, cx| if let update::State::Ready(path) = &s.updates { cx.reveal_path(path); }))
                })
                .when(!matches!(self.updates, update::State::Checking), |r| {
                    r.child(self.btn("check-update", self.tr("Check now", "Проверить"), I::RefreshCw, false, cx,
                        |s, _, cx| s.check_updates(true, cx)))
                }))
            .child(option(self.tr("Download signed updates from GitHub", "Скачивать подписанные обновления с GitHub"))
                .child(Switch::new("auto-updates")
                    .accessibility_label(self.tr("Automatic downloads", "Автозагрузка обновлений"))
                    .checked(p.auto_updates)
                    .color(rgb(self.accent()))
                    .on_change(cx.listener(|s, on: &bool, _, cx| {
                        s.prefs.auto_updates = *on;
                        s.persist();
                        if *on { s.check_updates(false, cx); }
                        cx.notify();
                    }))))
            .when(p.auto_updates && !packaged, |r| r.child(self.enter(toggle(
                "install-updates",
                self.tr("Install automatically on next launch", "Устанавливать при следующем запуске"),
                p.auto_install, |p, v| p.auto_install = v,
            ), ("install-setting", 0))))
            .child(div().mt_4().text_size(rems(0.78)).text_color(rgb(self.dim())).child("by maltronic.dev"));
        let sync_switch = Switch::new("auto")
            .checked(enabled)
            .color(rgb(self.accent()))
            .disabled(self.busy || !self.data.status["enabled"].is_boolean())
            .on_change(cx.listener(|s, on: &bool, _, cx| {
                s.job(
                    cx,
                    background(if *on { "on" } else { "off" }.into()),
                    |s, v, _| s.data.status = v,
                )
            }));
        let weights = self
            .motion
            .weights(self.settings_section, self.prefs.speed());
        let indicator = std::rc::Rc::new(std::cell::Cell::new(None::<Bounds<gpui::Pixels>>));
        let paint = indicator.clone();
        let ink = rgb(self.fg());
        let tabs = row()
            .relative()
            .flex_shrink_0()
            .gap_4()
            .flex_wrap()
            .border_b_1()
            .border_color(rgb(self.line()))
            .children(
                [
                    (I::Server, self.tr("Servers", "Серверы")),
                    (I::Folder, self.tr("Storage", "Хранилище")),
                    (I::Monitor, self.tr("Appearance", "Интерфейс")),
                    (I::CloudDownload, self.tr("Updates", "Обновления")),
                ]
                .into_iter()
                .enumerate()
                .map(|(i, (icon, title))| {
                    let active = self.settings_section == i;
                    row()
                        .id(("settings-section", i))
                        .px_2()
                        .min_w_0()
                        .justify_center()
                        .border_b_2()
                        .border_color(gpui::rgba(0))
                        .py_2()
                        .cursor_pointer()
                        .text_color(rgb(if active { self.fg() } else { self.dim() }))
                        .when(active, |r| r.font_weight(FontWeight::MEDIUM))
                        .when(!active, |r| r.hover(|b| b.text_color(rgb(self.fg()))))
                        .child(Icon::new(icon).size(rems(1.)))
                        .child(div().truncate().child(title))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.editing_comment = None;
                            if s.settings_section == i {
                                return;
                            }
                            let from = s.motion.weights(s.settings_section, s.prefs.speed());
                            let now = std::time::Instant::now();
                            s.motion.tab = s.prefs.motion.then_some((now, from));
                            if i == 0 {
                                s.motion.rows = Some(now);
                            }
                            s.settings_section = i;
                            cx.notify()
                        }))
                }),
            )
            .on_children_prepainted(move |bounds, _, _| {
                if bounds.len() < weights.len() {
                    return;
                }
                let mut x = px(0.);
                let mut y = px(0.);
                let mut width = px(0.);
                for (b, k) in bounds.iter().zip(weights) {
                    x += b.left() * k;
                    y += b.bottom() * k;
                    width += b.size.width * k;
                }
                indicator.set(Some(Bounds::new(
                    gpui::point(x, y - px(2.)),
                    size(width, px(2.)),
                )));
            })
            .child(
                gpui::canvas(
                    |_, _, _| (),
                    move |_, _, w, _| {
                        if let Some(b) = paint.get() {
                            w.paint_quad(gpui::fill(b, ink));
                        }
                    },
                )
                .absolute()
                .inset_0(),
            );
        let service = col()
            .flex_shrink_0()
            .gap_4()
            .child(
                row()
                    .p_4()
                    .rounded_lg()
                    .border_1()
                    .border_color(rgb(self.line()))
                    .gap_3()
                    .child(Icon::new(I::Clock).size(rems(1.2)))
                    .child(
                        col()
                            .flex_1()
                            .gap_1()
                            .child(
                                div().font_weight(FontWeight::MEDIUM).child(
                                    self.tr("Scheduled backups", "Копирование по расписанию"),
                                ),
                            )
                            .child(self.muted(if self.data.status["running"] == true {
                                self.tr(
                                    "Running · Times are local to this computer",
                                    "Включено · Время указано по часам компьютера",
                                )
                            } else {
                                self.tr("Scheduler stopped", "Планировщик остановлен")
                            })),
                    )
                    .child(sync_switch),
            )
            .child(
                row()
                    .child(
                        div()
                            .flex_1()
                            .text_size(rems(1.))
                            .font_weight(FontWeight::MEDIUM)
                            .child(format!(
                                "{}  ·  {}",
                                self.tr("Servers", "Серверы"),
                                archive::HOSTS.len()
                            )),
                    )
                    .child(self.btn(
                        "add-node",
                        self.tr("Connect server", "Подключить сервер"),
                        I::Plus,
                        true,
                        cx,
                        Self::start_setup,
                    )),
            )
            .child(self.schedule_rows(
                f32::from(w.viewport_size().width) / f32::from(w.rem_size()) - self.layout_rail(),
                cx,
            ));
        let content = match self.settings_section {
            1 => workspace,
            2 => appearance,
            3 => update_page,
            _ => service,
        };
        let body = col()
            .w_full()
            .child(self.enter(content, ("settings-body", self.settings_section)));
        col()
            .flex_1()
            .gap_4()
            .text_size(rems(0.91))
            .child(tabs)
            .child(
                body.pb_5()
                    .id(("settings-scroll", self.settings_section))
                    .overflow_y_scroll(),
            )
            .into_any_element()
    }
    fn verify_latest(&mut self, cx: &mut Context<Self>) {
        let queue = archive::HOSTS
            .iter()
            .filter_map(|&host| self.data.copies.iter().find(|c| c.host == host).cloned())
            .collect();
        self.check_copies(queue, cx)
    }
    fn check_copies(&mut self, queue: Vec<CopyInfo>, cx: &mut Context<Self>) {
        if self.busy || queue.is_empty() {
            return;
        }
        self.busy = true;
        self.message.clear();
        let total = queue.len();
        for c in &queue {
            if self
                .verified_copies
                .get(&c.host)
                .is_some_and(|(date, _, _)| date == &c.date)
            {
                self.verified_copies.remove(&c.host);
            }
        }
        cx.spawn(async move |this, cx| {
            let mut failed = Vec::new();
            for (i, c) in queue.into_iter().enumerate() {
                if this
                    .update(cx, |s, cx| {
                        s.checking = Some((c.host.clone(), c.date.clone(), i + 1, total));
                        cx.notify()
                    })
                    .is_err()
                {
                    return;
                }
                let ok = inspect_copy(c.host.clone(), c.date.clone()).await.is_ok();
                if !ok {
                    failed.push(c.host.clone())
                }
                if this
                    .update(cx, |s, cx| {
                        if s.data.copies.iter().find(|v| v.host == c.host) == Some(&c) {
                            s.verified_copies.insert(c.host, (c.date, c.modified, ok));
                        }
                        cx.notify()
                    })
                    .is_err()
                {
                    return;
                }
            }
            let _ = this.update(cx, |s, cx| {
                s.busy = false;
                s.checking = None;
                s.message = if failed.is_empty() {
                    format!(
                        "{} · {total}",
                        s.tr("Verified snapshots", "Проверено снимков")
                    )
                } else {
                    format!(
                        "{} · {}",
                        s.tr("Could not verify", "Не прошли проверку"),
                        failed.join(", ")
                    )
                };
                cx.notify()
            });
        })
        .detach()
    }
    fn sensitive(&self, cx: &Context<Self>) -> AnyElement {
        let mut card = self.card().gap_3().p_4();
        if self.page == Restore {
            let Some(active) = &self.active else {
                return card.into_any_element();
            };
            let date = if active.date.starts_with("before-") {
                time(active.modified, "%d.%m.%Y %H:%M:%S")
            } else {
                active.date.clone()
            };
            card = card
                .p_5()
                .gap_4()
                .child(
                    row()
                        .flex_wrap()
                        .child(Icon::new(I::Monitor))
                        .child(self.tr("Local snapshot", "Снимок на компьютере"))
                        .child(self.muted(date))
                        .child(Icon::new(I::ChevronRight))
                        .child(Icon::new(I::Server))
                        .child(
                            div()
                                .font_weight(FontWeight::MEDIUM)
                                .child(active.host.clone()),
                        ),
                )
                .child(div().font_weight(FontWeight::MEDIUM).child(
                    if self.service.starts_with("@file:") {
                        self.tr("Restore one file", "Восстановить один файл")
                    } else {
                        self.tr("Choose a service", "Выберите сервис")
                    },
                ));
            if !self.service.starts_with("@file:") {
                let mut services = row().flex_wrap();
                for (i, label) in self.data.info["services"][&active.host]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .enumerate()
                {
                    let v = label.to_owned();
                    services = services.child(self.btn(
                        ("service", i),
                        v.clone(),
                        if self.service == v {
                            I::Check
                        } else {
                            I::Inbox
                        },
                        self.service == v,
                        cx,
                        move |s, w, cx| {
                            s.service = v.clone();
                            s.verified = false;
                            s.restore_result = None;
                            s.confirm.update(cx, |v, cx| v.set_value("", w, cx))
                        },
                    ))
                }
                card = card.child(services);
            }
            if let Some((_, plan)) = archive::nodes::node(&active.host)
                .and_then(|n| archive::nodes::restore_plan(n, &self.files, &self.service))
            {
                let base = format!("{}/", plan.base);
                let mut count = 0;
                let mut total = 0;
                for file in &self.files {
                    if file
                        .name
                        .strip_prefix(&base)
                        .is_some_and(|p| plan.tree || p == plan.file)
                    {
                        count += 1;
                        total += file.bytes;
                    }
                }
                card = card.child(
                    col()
                        .border_t_1()
                        .border_color(rgb(self.line()))
                        .pt_3()
                        .gap_2()
                        .child(
                            row()
                                .flex_wrap()
                                .child(self.muted(if plan.containers.is_empty() {
                                    self.tr("Single file", "Один файл")
                                } else {
                                    self.tr("Affected containers", "Затронутые контейнеры")
                                }))
                                .child(div().flex_1())
                                .child(self.muted(format!(
                                    "{} · {count}   /   {}",
                                    self.tr("Files", "Файлы"),
                                    bytes(total)
                                ))),
                        )
                        .child(
                            div()
                                .font_family("Noto Sans Mono")
                                .text_size(rems(0.82))
                                .child(plan.containers.join(", ")),
                        )
                        .child(self.muted(if plan.containers.is_empty() {
                            self.tr("Server destination", "Назначение на сервере")
                        } else {
                            self.tr("Container mount", "Путь в контейнере")
                        }))
                        .child(
                            div()
                                .font_family("Noto Sans Mono")
                                .text_size(rems(0.82))
                                .child(if plan.single || plan.tree {
                                    plan.mount.clone()
                                } else {
                                    format!("{}/{}", plan.mount.trim_end_matches('/'), plan.file)
                                }),
                        )
                        .child(self.muted(self.tr("Archive source", "Источник в архиве")))
                        .child(
                            div()
                                .font_family("Noto Sans Mono")
                                .text_size(rems(0.82))
                                .child(if plan.tree {
                                    format!("{}/", plan.base)
                                } else {
                                    format!("{}/{}", plan.base, plan.file)
                                }),
                        ),
                );
            }
            if !self.service.is_empty() {
                card=card.child(col().gap_2().pt_3().border_t_1().border_color(rgb(self.line()))
                    .child(div().font_weight(FontWeight::MEDIUM).child(self.tr("What will change","Что произойдёт")))
                    .child(self.muted(self.tr("First, download and verify an encrypted copy of the current server. Keep it for at least 7 days.","Сначала Veyra скачает и проверит зашифрованную копию текущего состояния. Она будет доступна в «Снимки → До восстановления» минимум 7 дней.")))
                    .child(self.muted(if self.service.starts_with(&format!("@file:{}:",archive::nodes::DATA_FILE)){self.tr("Replace only this existing file. Services will not restart.","Будет заменён только этот существующий файл. Службы не перезапускаются.")}else{self.tr("Stop the listed containers, save affected files on the server, replace them and restart. If startup fails, attempt rollback.","Указанные контейнеры временно остановятся. Veyra сохранит заменяемые файлы на сервере, обновит их и запустит контейнеры. При сбое запуска попытается вернуть прежние данные.")})));
                if let Some(result) = &self.restore_result {
                    card = card.child(
                        div()
                            .border_1()
                            .border_color(rgb(self.line()))
                            .rounded_md()
                            .p_3()
                            .child(result.clone()),
                    );
                } else if self.busy {
                    card = card.child(self.muted(if self.restore_running {
                        self.tr(
                            "Backing up and restoring. Keep the computer online.",
                            "Копирование и восстановление. Не отключайте компьютер от сети.",
                        )
                    } else {
                        self.tr("Checking without changes…", "Проверка без изменений…")
                    }));
                } else if !self.verified {
                    card = card.child(row().justify_end().child(self.btn(
                        "dry-run",
                        self.tr("Check without changes", "Проверить без изменений"),
                        I::CircleCheck,
                        true,
                        cx,
                        |s, w, cx| {
                            s.confirm.update(cx, |v, cx| v.set_value("", w, cx));
                            s.job(
                                cx,
                                restore(s.vault.clone(), s.service.clone(), false, String::new()),
                                |s, _, _| s.verified = true,
                            );
                        },
                    )));
                } else {
                    let ready = self.confirm.read(cx).value().as_ref() == active.host;
                    card = card.child(
                        col()
                            .gap_3()
                            .border_1()
                            .border_color(rgb(self.selection_color()))
                            .rounded_md()
                            .p_4()
                            .child(row().child(Icon::new(I::TriangleAlert)).child(
                                div().font_weight(FontWeight::MEDIUM).child(self.tr(
                                    "Replace live data?",
                                    "Заменить рабочие данные на сервере?",
                                )),
                            ))
                            .child(self.muted(format!(
                                "{} «{}»",
                                self.tr(
                                    "To confirm, type the server name",
                                    "Для подтверждения введите имя сервера"
                                ),
                                active.host
                            )))
                            .child(Input::new(&self.confirm).focus_bordered(false))
                            .child(
                                row()
                                    .flex_wrap()
                                    .justify_end()
                                    .child(self.btn(
                                        "cancel-restore",
                                        self.tr("Cancel", "Отмена"),
                                        I::X,
                                        false,
                                        cx,
                                        |s, w, cx| {
                                            s.verified = false;
                                            s.confirm.update(cx, |v, cx| v.set_value("", w, cx));
                                        },
                                    ))
                                    .child(self.btn(
                                        "apply",
                                        self.tr(
                                            "Back up and restore",
                                            "Создать копию и восстановить",
                                        ),
                                        I::Server,
                                        ready,
                                        cx,
                                        |s, w, cx| {
                                            let v = s.confirm.read(cx).value().to_string();
                                            if !s.verified
                                                || !s.active.as_ref().is_some_and(|c| c.host == v)
                                            {
                                                return;
                                            }
                                            s.verified = false;
                                            s.restore_running = true;
                                            s.confirm.update(cx, |v, cx| v.set_value("", w, cx));
                                            s.job(
                                                cx,
                                                restore(
                                                    s.vault.clone(),
                                                    s.service.clone(),
                                                    true,
                                                    v,
                                                ),
                                                |s, value, _| {
                                                    s.restore_result = Some(
                                                        value
                                                            .as_str()
                                                            .unwrap_or("Готово")
                                                            .to_string(),
                                                    )
                                                },
                                            );
                                        },
                                    )),
                            ),
                    );
                }
            }
        } else {
            card = card
                .child(
                    row()
                        .child(Icon::new(I::KeyRound).text_color(rgb(self.dim())))
                        .child(self.tr("Age key fingerprint", "Отпечаток ключа age"))
                        .child(div().flex_1())
                        .child(self.muted("age · X25519")),
                )
                .child(
                    div()
                        .font_family("Noto Sans Mono")
                        .text_size(rems(1.16))
                        .child(self.data.info["key"].as_str().unwrap_or("—").to_owned()),
                )
                .child(self.muted(self.tr(
                    "Private keys remain on this laptop. Keep an offline copy.",
                    "Закрытые ключи остаются на ноутбуке. Храните отдельную копию.",
                )));
            if self.page == Rotate {
                card = card
                    .child(self.tr(
                        "Type ROTATE to confirm key rotation.",
                        "Введите ROTATE для смены ключа.",
                    ))
                    .child(Input::new(&self.confirm).focus_bordered(false))
                    .child(self.btn(
                        "rotate",
                        self.tr("Confirm rotation", "Подтвердить ротацию"),
                        I::TriangleAlert,
                        true,
                        cx,
                        |s, _, cx| {
                            let v = s.confirm.read(cx).value().to_string();
                            s.job(cx, rotate(s.vault.clone(), v), |s, key, cx| {
                                s.data.info["key"] = key;
                                s.verified_copies.clear();
                                s.page = Keys;
                                s.stack.pop();
                                s.refresh(cx)
                            })
                        },
                    ))
            } else {
                card = card.child(
                    row()
                        .flex_wrap()
                        .child(self.btn(
                            "key-copy",
                            self.tr("Copy fingerprint", "Копировать отпечаток"),
                            I::Copy,
                            false,
                            cx,
                            |s, _, cx| {
                                if let Some(fp) = s.data.info["key"].as_str() {
                                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                        fp.to_owned(),
                                    ));
                                    s.message =
                                        s.tr("Fingerprint copied", "Отпечаток скопирован").into();
                                }
                            },
                        ))
                        .child(self.btn(
                            "key-compare",
                            self.tr("Check offline copy…", "Сверить копию ключа…"),
                            I::ShieldCheck,
                            false,
                            cx,
                            |s, _, cx| {
                                s.job(
                                    cx,
                                    worker(|| {
                                        rfd::FileDialog::new()
                                            .pick_file()
                                            .map(|p| compare_identity(&p))
                                            .transpose()
                                    }),
                                    |s, v, _| {
                                        if let Some(ok) = v {
                                            s.message = if ok {
                                                s.tr("Identity matches", "Копия ключа совпадает")
                                            } else {
                                                s.tr("Different identity", "Ключи не совпадают")
                                            }
                                            .into()
                                        }
                                    },
                                )
                            },
                        ))
                        .child(div().flex_1())
                        .child(self.btn(
                            "begin",
                            self.tr("Rotate key…", "Сменить ключ…"),
                            I::KeyRound,
                            false,
                            cx,
                            |s, w, cx| s.push(Rotate, w, cx),
                        )),
                )
            }
        }
        let mut page = col().gap_3().child(card.flex_shrink_0());
        if self.page == Keys {
            let checked = archive::HOSTS
                .iter()
                .filter(|&&h| {
                    self.data
                        .copies
                        .iter()
                        .find(|c| c.host == h)
                        .is_some_and(|c| {
                            self.verified_copies
                                .get(h)
                                .is_some_and(|(d, m, ok)| *ok && *d == c.date && *m == c.modified)
                        })
                })
                .count();
            let available = archive::HOSTS
                .iter()
                .filter(|&&h| self.data.copies.iter().any(|c| c.host == h))
                .count();
            let mut rows=self.card().gap_1().flex_shrink_0().child(row().child(self.tr("Recovery checks","Проверка восстановления")).child(div().flex_1()).child(self.muted(format!("{checked} / {available}"))).when(!self.data.copies.is_empty(),|r|r.child(self.btn("verify-all",self.tr("Verify latest","Проверить последние"),I::CircleCheck,false,cx,|s,_,cx|s.verify_latest(cx)))))
                .child(self.muted(self.tr("Decrypt and verify the latest local snapshot. Results last until you close Veyra.","Расшифровка и проверка последнего снимка. Результаты видны до закрытия Veyra.")));
            rows = rows.child(
                row()
                    .gap_1()
                    .my_2()
                    .children(archive::HOSTS.iter().filter_map(|&h| {
                        let c = self.data.copies.iter().find(|c| c.host == h)?;
                        let result = self
                            .verified_copies
                            .get(h)
                            .filter(|(d, m, _)| *d == c.date && *m == c.modified)
                            .map(|v| v.2);
                        let running = self
                            .checking
                            .as_ref()
                            .is_some_and(|(host, _, _, _)| host == h);
                        let color = match result {
                            Some(true) => self.success(),
                            Some(false) => self.event_color("missing"),
                            None if running => self.accent(),
                            None => self.line(),
                        };
                        let track = div().flex_1().h(px(4.)).rounded_sm().bg(rgb(self.line()));
                        let fill = div().h_full().rounded_sm().bg(rgb(color));
                        let fill = if self.prefs.motion && result.is_some() {
                            fill.with_animation(
                                (
                                    "check-fill",
                                    archive::HOSTS.iter().position(|v| *v == h).unwrap(),
                                ),
                                Animation::new(self.prefs.duration(245)),
                                |b, t| b.w(relative(ease(t))),
                            )
                            .into_any_element()
                        } else {
                            fill.w_full().into_any_element()
                        };
                        Some(track.child(fill))
                    })),
            );
            for (i, h) in archive::HOSTS.iter().enumerate() {
                let host = *h;
                let latest = self.data.copies.iter().find(|c| c.host == host);
                let mut line = row()
                    .border_t_1()
                    .border_color(rgb(self.line()))
                    .h(rems(3.1))
                    .text_size(rems(0.82))
                    .child(
                        Icon::new(I::Server)
                            .size(rems(0.9))
                            .text_color(rgb(self.dim())),
                    )
                    .child(div().w(relative(0.23)).truncate().child(host));
                if let Some(c) = latest {
                    let date = c.date.clone();
                    let copy = c.clone();
                    let stamp = c.modified;
                    let result = self
                        .verified_copies
                        .get(host)
                        .filter(|(d, m, _)| *d == date && *m == stamp)
                        .map(|v| v.2);
                    let verified = result == Some(true);
                    line = line
                        .child(self.muted(date.clone()))
                        .child(div().flex_1())
                        .child(self.muted(bytes(c.bytes)))
                        .child(div().flex_1())
                        .child(
                            self.muted(
                                if self.checking.as_ref().is_some_and(|(h, _, _, _)| h == host) {
                                    self.tr("Checking…", "Проверка…")
                                } else if verified {
                                    self.tr("Verified", "Проверен")
                                } else if result == Some(false) {
                                    self.tr("Failed", "Ошибка")
                                } else {
                                    self.tr("Unchecked", "Не проверен")
                                },
                            )
                            .when(result == Some(false), |r| {
                                r.text_color(rgb(self.event_color("missing")))
                            })
                            .when(verified, |r| {
                                r.text_color(rgb(self.tone(0x64cca1, 0x137654)))
                            }),
                        )
                        .child(self.btn(
                            ("check-key", i),
                            self.tr("Verify", "Проверить"),
                            I::CircleCheck,
                            false,
                            cx,
                            move |s, _, cx| s.check_copies(vec![copy.clone()], cx),
                        ));
                } else {
                    line = line.child(self.muted(self.tr("No local snapshot", "Нет снимка")));
                }
                rows = rows.child(line.opacity(self.row_opacity(i, archive::HOSTS.len())));
            }
            page = page.child(rows);
        }
        page.id("secure-scroll")
            .overflow_y_scroll()
            .into_any_element()
    }
}
impl Render for Desk {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.editing_path
            && let Some(path) = self.location()
            && self.address.read(cx).value().as_ref() != path
        {
            self.address.update(cx, |v, cx| v.set_value(path, w, cx));
        }
        if !self.message.is_empty() {
            self.toast_id += 1;
            let id = self.toast_id;
            self.toast = Some((std::mem::take(&mut self.message), id));
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_secs(6)).await;
                let _ = this.update(cx, |s, cx| {
                    if s.toast.as_ref().is_some_and(|t| t.1 == id) {
                        s.toast = None;
                        cx.notify()
                    }
                });
            })
            .detach();
        }
        // Keep the reveal continuous while the search text changes.
        let summary = (self.page == Files && self.selected.is_none() && !self.rows.is_empty())
            .then_some((self.epoch, self.query.is_empty(), self.scoped_search, self.changes));
        if summary != self.motion.summary || !self.prefs.motion {
            self.motion.summary = summary;
            self.motion.summary_start = (self.prefs.motion && summary.is_some())
                .then(std::time::Instant::now);
        }
        self.motion
            .tick(&self.prefs, self.page == Home, self.dark, w);
        if let Some((start, _)) = self.rail_motion {
            if self.prefs.motion && start.elapsed() < self.prefs.duration(215) {
                w.request_animation_frame()
            } else {
                self.rail_motion = None
            }
        }
        if self.page != Files
            || self.selected.is_none()
            || self.preview.is_null()
            || self.picture.is_some()
        {
            self.reader = None
        } else if !self.reader.as_ref().is_some_and(|(id, q, wrap, _)| {
            *id == self.epoch && q == &self.needle && *wrap == self.prefs.wrap
        }) {
            let raw = self.preview["text"].as_str().unwrap_or_default();
            let text = if self.needle.is_empty() {
                raw.to_owned()
            } else {
                raw.lines()
                    .filter(|l| l.to_lowercase().contains(&self.needle))
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            let reader = cx.new(|cx| {
                TextareaState::new(w, cx)
                    .soft_wrap(self.prefs.wrap)
                    .default_value(text)
            });
            self.reader = Some((self.epoch, self.needle.clone(), self.prefs.wrap, reader))
        }
        let title = match self.page {
            Home => self.tr("Backup overview", "Обзор копий"),
            History => self.tr("Snapshots", "Снимки"),
            Activity => self.tr("Activity", "Журнал"),
            SetupPage if self.setup.target.is_none() => {
                self.tr("Connect server", "Подключить сервер")
            }
            SetupPage if self.setup.file.is_some() => self.tr("Server file", "Файл на сервере"),
            SetupPage => self.tr("Backup sources", "Источники копии"),
            Settings => self.tr("Settings", "Настройки"),
            Files => self
                .active
                .as_ref()
                .map(|c| c.host.as_str())
                .unwrap_or("Archive"),
            Keys => self.tr("Keys", "Ключи"),
            Rotate => self.tr("Rotate key", "Смена ключа"),
            Restore => self.tr("Restore to server", "Восстановление на сервер"),
        }
        .to_owned();
        let mut bar = row()
            .flex_wrap()
            .when(
                matches!(self.page, Files | Rotate | Restore | SetupPage),
                |r| {
                    let tip = match self.page {
                        Files if self.recovery.is_some() => self.tr("Back", "Назад"),
                        Files => self.tr("Close snapshot", "Закрыть снимок"),
                        SetupPage => self.setup.back_hint(self),
                        _ => self.tr("Cancel", "Отмена"),
                    };
                    r.child(
                        row()
                            .id("page-back")
                            .size(rems(2.3))
                            .flex_shrink_0()
                            .rounded_md()
                            .border_1()
                            .border_color(rgb(self.line()))
                            .justify_center()
                            .cursor_pointer()
                            .hover(|r| r.border_color(rgb(self.dim())))
                            .child(Icon::new(I::ArrowLeft).size(rems(1.06)))
                            .tooltip(move |w, cx| {
                                gpui_component::tooltip::Tooltip::new(tip).build(w, cx)
                            })
                            .on_click(cx.listener(|s, _, w, cx| {
                                if !s.busy {
                                    if s.page == SetupPage || s.recovery.is_some() {
                                        s.back(w, cx)
                                    } else {
                                        s.return_page(w, cx)
                                    }
                                }
                            })),
                    )
                },
            )
            .child(
                div()
                    .text_size(rems(1.65))
                    .font_weight(FontWeight::MEDIUM)
                    .child(title),
            )
            .when(self.page == Files && self.recovery.is_none(), |bar| {
                bar.when_some(self.active.as_ref(), |bar, c| {
                    if c.date.starts_with("before-") {
                        bar.child(self.muted(format!(
                            "{} · {}",
                            self.tr("Before restore", "До восстановления"),
                            time(c.modified, "%d.%m.%Y %H:%M:%S")
                        )))
                    } else {
                        bar.child(self.date_button(cx))
                            .child(self.muted(bytes(c.bytes)))
                    }
                })
            })
            .child(div().flex_1());
        if self.page == Files && self.active.is_some() && self.recovery.is_none() && !self.busy {
            bar = bar.child(self.btn(
                "local-copy",
                self.tr("Export files", "Сохранить на ПК"),
                I::Folder,
                false,
                cx,
                Self::start_recovery,
            ));
        }
        if let Some((host, _, n, total)) = &self.checking {
            bar = bar
                .when(self.prefs.motion, |b| {
                    b.child(gpui_component::spinner::Spinner::new())
                })
                .child(self.muted(format!(
                    "{} · {host}   {n}/{total}",
                    self.tr("Checking", "Проверка")
                )))
        } else if self.busy {
            if self.page != SetupPage || (!self.setup.pending && self.setup.file.is_none()) {
                bar = bar.child(self.muted(self.tr("Working…", "Выполняется…")))
            }
        } else if self.page == Files
            && self.recovery.is_none()
            && self.active.as_ref().is_some_and(|c| {
                self.data.info["services"][&c.host]
                    .as_array()
                    .is_some_and(|a| !a.is_empty())
            })
        {
            bar = bar.child(self.btn(
                "restore",
                self.tr("Restore service", "Восстановить сервис"),
                I::Server,
                false,
                cx,
                |s, w, cx| {
                    s.service.clear();
                    s.restore_result = None;
                    s.verified = false;
                    s.push(Restore, w, cx)
                },
            ))
        } else if !archive::HOSTS.is_empty() && matches!(self.page, Home | History | Activity) {
            bar = bar
                .child(self.btn(
                    "refresh",
                    self.tr("Refresh", "Обновить"),
                    I::RefreshCw,
                    false,
                    cx,
                    |s, _, cx| s.refresh(cx),
                ))
                .child(
                    row()
                        .id("sync")
                        .cursor_pointer()
                        .rounded_md()
                        .px_3()
                        .h(rems(2.1))
                        .text_size(rems(0.82))
                        .font_weight(FontWeight::MEDIUM)
                        .bg(rgb(self.fg()))
                        .text_color(rgb(self.tone(0, 0xffffff)))
                        .hover(|b| b.opacity(0.85))
                        .child(Icon::new(I::CloudDownload))
                        .child(if self.data.status["syncing"] == true {
                            self.tr("Syncing…", "Загрузка…")
                        } else {
                            self.tr("Sync now", "Синхронизация")
                        })
                        .on_click(cx.listener(|s, _, _, cx| {
                            if s.data.status["syncing"] != true {
                                s.job(cx, background("now".into()), |s, v, _| {
                                    s.data.status = v;
                                    s.message =
                                        s.tr("Sync requested", "Синхронизация запрошена").into()
                                })
                            }
                        })),
                )
        }
        let body = match self.page {
            Home if archive::HOSTS.is_empty()=>self.card().max_w(rems(44.)).gap_3()
                .child(self.tr("Add your first server","Добавьте первый сервер"))
                .child(self.muted(self.tr("Connect over SSH and choose files to encrypt on this laptop.","Подключитесь по SSH и выберите файлы. Копии будут зашифрованы на этом ноутбуке.")))
                .child(self.btn("first-node",self.tr("Connect server","Подключить сервер"),I::Server,true,cx,Self::start_setup)).into_any_element(),
            SetupPage => self.setup_page(cx),
            Home => self.home(w, cx),
            Settings => self.settings(w,cx),
            History => self.history_page(w,cx),
            Files if self.recovery.is_some()=>self.recovery_page(cx),
            Files => self.files_page(w,cx),
            Keys | Restore | Rotate => self.sensitive(cx),
            Activity => self.activity(cx),
        };
        let content = col()
            .flex_1()
            .gap_2()
            .px(rems(if self.page == Files { 0.72 } else { 1.25 }))
            .py(rems(if self.page == Files { 0.55 } else { 1.0 }))
            .h_full()
            .min_w_0()
            .child(bar.flex_shrink_0())
            .child(body);
        let content = if self.prefs.motion {
            content
                .with_animation(
                    ("page", self.page as usize),
                    Animation::new(self.prefs.duration(150)),
                    |el, t| {
                        let offset = (1. - t).powi(3);
                        el.opacity(1. - 0.35 * offset)
                    },
                )
                .into_any_element()
        } else {
            content.into_any_element()
        };
        row()
            .gap_0()
            .size_full()
            .text_size(rems(0.9))
            .bg(rgb(self.tone(0, 0xffffff)))
            .text_color(rgb(self.fg()))
            .on_mouse_down(
                gpui::MouseButton::Navigate(gpui::NavigationDirection::Back),
                cx.listener(|s, _, w, cx| {
                    s.travel(false, w, cx);
                    cx.stop_propagation()
                }),
            )
            .on_mouse_down(
                gpui::MouseButton::Navigate(gpui::NavigationDirection::Forward),
                cx.listener(|s, _, w, cx| {
                    s.travel(true, w, cx);
                    cx.stop_propagation()
                }),
            )
            .on_scroll(cx.listener(|s, e: &gpui::ScrollEvent, w, cx| {
                // Keep horizontal scrolling available in a file with unwrapped lines.
                if !(s.page == Files || (s.page == SetupPage && s.setup.browsing()))
                    || s.busy
                    || s.calendar.is_some()
                    || (s.selected.is_some() && !s.prefs.wrap)
                {
                    return;
                }
                let gpui::ScrollDelta::Pixels(delta) = e.delta else {
                    return;
                };
                let now = std::time::Instant::now();
                let (x, y) = (f32::from(delta.x), f32::from(delta.y));
                if matches!(
                    e.touch_phase,
                    gpui::TouchPhase::Cancelled | gpui::TouchPhase::Ended
                ) {
                    s.swipe = None;
                    return;
                }
                let (_, mut distance, mut fired) = s
                    .swipe
                    .filter(|(t, _, _)| now.duration_since(*t) < Duration::from_millis(220))
                    .unwrap_or((now, 0., false));
                if x.abs() > y.abs() * 2. {
                    distance += x;
                } else if y.abs() > 0. {
                    distance = 0.;
                }
                if distance.abs() >= 110. && !fired {
                    fired = true;
                    s.travel(distance < 0., w, cx);
                }
                s.swipe = Some((now, distance, fired));
            }))
            .on_back_gesture(cx.listener(|s, e: &gpui::BackGestureEvent, w, cx| {
                if e.phase == gpui::BackGesturePhase::Committed {
                    s.travel(false, w, cx)
                }
                cx.stop_propagation()
            }))
            .child(self.sidebar(cx))
            .child(row().gap_0().h_full().min_w_0().flex_1().child(
                if matches!(self.page, Keys | Rotate | Restore)
                    || (self.page == SetupPage && self.setup.target.is_none())
                {
                    row()
                        .flex_1()
                        .h_full()
                        .min_w_0()
                        .justify_center()
                        .child(
                            col()
                                .h_full()
                                .w_full()
                                .max_w(rems(match self.page {
                                    SetupPage => 42.,
                                    _ => 72.,
                                }))
                                .child(content),
                        )
                        .into_any_element()
                } else {
                    content
                },
            ))
            .when_some(self.toast.as_ref(), |r, (text, _)| {
                r.child(
                    self.card()
                        .absolute()
                        .bottom_4()
                        .right_4()
                        .w(rems(23.))
                        .shadow_lg()
                        .p_2()
                        .child(
                            row()
                                .child(Icon::new(I::Inbox).size(rems(1.)))
                                .child(
                                    div()
                                        .min_w_0()
                                        .flex_1()
                                        .text_size(rems(0.82))
                                        .child(text.clone()),
                                )
                                .child(
                                    self.btn("clear", "", I::X, false, cx, |s, _, _| {
                                        s.toast = None
                                    }),
                                ),
                        ),
                )
            })
    }
}
// Normalize the Lucide outline at asset load, before GPUI caches the raster.
struct VaultAssets;
impl gpui::AssetSource for VaultAssets {
    fn load(&self, path: &str) -> gpui::Result<Option<std::borrow::Cow<'static, [u8]>>> {
        let asset = gpui_kit_assets::AllAssets.load(path)?;
        if path.starts_with("icons/")
            && path.ends_with(".svg")
            && let Some(data) = &asset
        {
            let svg =
                std::str::from_utf8(data)?.replace(r#"stroke-width="2""#, r#"stroke-width="1.55""#);
            return Ok(Some(svg.into_bytes().into()));
        }
        Ok(asset)
    }
    fn list(&self, path: &str) -> gpui::Result<Vec<gpui::SharedString>> {
        gpui_kit_assets::AllAssets.list(path)
    }
}
type Current = std::rc::Rc<std::cell::RefCell<Option<gpui::WeakEntity<Desk>>>>;
#[cfg(windows)]
pub fn run() {
    gpui_platform::application()
        .with_assets(VaultAssets)
        .run(|cx| {
            gpui_component::init(cx);
            open_desktop(cx, Current::default(), false);
        })
}
#[cfg(unix)]
pub fn run() {
    use crate::tray::{self, Action};
    gpui_platform::application()
        .with_quit_mode(gpui::QuitMode::Explicit)
        .with_assets(VaultAssets)
        .run(|cx| {
            gpui_component::init(cx);
            let current = Current::default();
            tray::RU.store(
                Prefs::load().language == "ru",
                std::sync::atomic::Ordering::Relaxed,
            );
            let mut messages = tray::start();
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty()
                    && (!tray::READY.load(std::sync::atomic::Ordering::Acquire)
                        || !Prefs::load().close_to_tray)
                {
                    cx.quit()
                }
            })
            .detach();
            if tray::login_launch() {
                if Prefs::load().auto_updates {
                    std::thread::spawn(|| { let _ = update::check(false); });
                }
                // The desktop panel may start later than the XDG autostart target.
                let pending = current.clone();
                cx.spawn(async move |cx| {
                    cx.background_executor().timer(Duration::from_secs(15)).await;
                    cx.update(|cx| {
                        if !tray::READY.load(std::sync::atomic::Ordering::Acquire)
                            && cx.windows().is_empty()
                        {
                            open_desktop(cx, pending, false);
                        }
                    });
                }).detach();
            } else {
                open_desktop(cx, current.clone(), false);
            }
            cx.spawn(async move |cx| {
                while let Some(action) = messages.recv().await {
                    let focus = cx.update(|cx| {
                        let window = cx.windows().first().copied();
                        let view = current.borrow().as_ref().and_then(|v| v.upgrade());
                        match action {
                            Action::Lost => {
                                if window.is_none() {
                                    cx.quit()
                                }
                                return false;
                            }
                            Action::Quit => {
                                if view.is_none_or(|v| !v.read(cx).busy) {
                                    cx.quit()
                                }
                                return false;
                            }
                            _ => {}
                        }
                        let settings = matches!(action, Action::Settings);
                        if let Some(window) = window {
                            let _ = window.update(cx, |_, w, cx| {
                                if settings && let Some(view) = view {
                                    view.update(cx, |s, cx| s.nav(Settings, w, cx));
                                }
                                w.activate_window();
                            });
                            cx.activate(true);
                        } else {
                            open_desktop(cx, current.clone(), settings)
                        }
                        true
                    });
                    if focus {
                        cx.background_executor()
                            .spawn(async {
                                crate::focus_niri(Some(std::process::id()));
                            })
                            .await;
                    }
                }
            })
            .detach();
        })
}
fn open_desktop(cx: &mut gpui::App, current: Current, settings: bool) {
    let bounds = Bounds::centered(None, size(px(1360.), px(880.)), cx);
    cx.open_window(
        WindowOptions {
            #[cfg(windows)]
            show: !tray::login_launch(),
            #[cfg(windows)]
            focus: !tray::login_launch(),
            app_id: Some("statusnik-vault".into()),
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(980.), px(640.))),
            titlebar: Some(gpui::TitlebarOptions {
                title: Some("Veyra".into()),
                ..Default::default()
            }),
            ..Default::default()
        },
        move |w, cx| {
            w.set_window_title("Veyra");
            w.on_next_frame(|_, _| update::ready());
            #[cfg(windows)]
            {
                let installed = tray::install(w);
                if tray::login_launch() && !installed {
                    w.activate_window();
                }
            }
            let view = cx.new(|cx| Desk::new(w, cx));
            if settings {
                view.update(cx, |s, cx| s.nav(Settings, w, cx));
            }
            *current.borrow_mut() = Some(view.downgrade());
            let guard = view.clone();
            let keys = view.clone();
            let subscription = cx.observe_keystrokes(move |e, w, cx| {
                let k = &e.keystroke;
                if k.modifiers.alt
                    && k.modifiers.shift
                    && matches!(k.key.as_str(), "left" | "right")
                {
                    keys.update(cx, |s, cx| {
                        if let Some(i) = s.selected
                            && s.page == Files
                            && !s.preview.is_null()
                        {
                            if let Some(doc) = &s.document {
                                doc.step(k.key == "right");
                                cx.notify();
                                return;
                            }
                            let n = if k.key == "left" {
                                s.num.saturating_sub(1)
                            } else {
                                s.num + 1
                            };
                            if n != s.num && u64::from(n) < s.preview["pages"].as_u64().unwrap_or(1)
                            {
                                s.read(i, n, false, cx)
                            }
                        } else if k.key == "left" {
                            s.back(w, cx)
                        }
                    });
                }
                if k.key == "escape" && keys.read(cx).calendar.is_some() {
                    keys.update(cx, |s, cx| {
                        s.calendar = None;
                        cx.notify()
                    });
                    return;
                }
                if k.modifiers.alt
                    && !k.modifiers.shift
                    && matches!(k.key.as_str(), "left" | "right")
                {
                    keys.update(cx, |s, cx| s.travel(k.key == "right", w, cx));
                    return;
                }
                if k.key == "escape" {
                    keys.update(cx, |s, cx| s.back(w, cx))
                }
                if k.modifiers.control {
                    keys.update(cx, |s, cx| {
                        match k.key.as_str() {
                            "b" => {
                                s.toggle_rail();
                            }
                            "l" => {
                                s.edit_address(w, cx);
                                return;
                            }
                            "f" => {
                                if s.page == SetupPage && s.setup.browsing() {
                                    s.editing_path = false;
                                    s.setup.focus_search(w, cx);
                                    cx.notify();
                                    return;
                                }
                                if s.selected.is_some() && !s.preview.is_null() {
                                    s.find.update(cx, |v, cx| v.focus(w, cx));
                                } else {
                                    s.search.update(cx, |v, cx| v.focus(w, cx));
                                }
                                return;
                            }
                            "-" | "=" | "+" | "0" => {
                                s.prefs.scale = match k.key.as_str() {
                                    "0" => 100,
                                    "-" => (s.prefs.scale - 5).max(90),
                                    _ => (s.prefs.scale + 5).min(160),
                                };
                                s.style(w, cx)
                            }
                            _ => return,
                        }
                        s.persist();
                        cx.notify()
                    })
                }
            });
            w.on_window_should_close(cx, move |_, cx| {
                let _ = &subscription;
                !guard.read(cx).busy
            });
            cx.new(|cx| Root::new(view, w, cx))
        },
    )
    .detach_and_log_err(cx);
    if !tray::login_launch() {
        cx.activate(true)
    }
}
