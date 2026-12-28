// Session bus actions only affect the desktop window.
use tokio::sync::mpsc;
const WATCHER: &str = "org.kde.StatusNotifierWatcher";
const ITEM: &str = "/StatusNotifierItem";
struct Tray(mpsc::Sender<Action>);

#[zbus::interface(name = "org.kde.StatusNotifierItem")]
impl Tray {
    #[zbus(property)]
    fn category(&self) -> &str {
        "ApplicationStatus"
    }
    #[zbus(property)]
    fn id(&self) -> &str {
        "veyra"
    }
    #[zbus(property)]
    fn title(&self) -> &str {
        "Veyra"
    }
    #[zbus(property)]
    fn status(&self) -> &str {
        "Active"
    }
    #[zbus(property)]
    fn icon_name(&self) -> &str {
        ""
    }
    #[zbus(property)]
    fn item_is_menu(&self) -> bool {
        false
    }
    #[zbus(property)]
    fn menu(&self) -> zbus::zvariant::ObjectPath<'static> {
        zbus::zvariant::ObjectPath::try_from("/Menu").unwrap()
    }
    #[zbus(property)]
    fn icon_pixmap(&self) -> Vec<(i32, i32, Vec<u8>)> {
        // Rasterize the symmetric V in ui/mark.svg as network-order ARGB.
        [22, 32, 48, 64]
            .into_iter()
            .map(|size| {
                let mut pixels = Vec::new();
                for y in 0..size {
                    for x in 0..size {
                        let dx = (((x as f32 + 0.5) * 128. / size as f32) - 64.).abs();
                        let y = (y as f32 + 0.5) * 128. / size as f32;
                        let dark = DARK.load(Ordering::Relaxed);
                        let ink = if y >= 27.
                            && y < 104.
                            && dx < 50. - (y - 27.) * 37. / 77.
                            && dx > 25. - (y - 27.) * 25. / 54.
                        {
                            Some(if dark { 255 } else { 0 })
                        } else if y >= 27. && dx < 17. - (y - 27.) * 17. / 37. {
                            Some(if dark { 153 } else { 80 })
                        } else {
                            None
                        };
                        pixels.extend(ink.map_or([0; 4], |v| [255, v, v, v]));
                    }
                }
                (size, size, pixels)
            })
            .collect()
    }
    fn activate(&self, _x: i32, _y: i32) {
        let _ = self.0.try_send(Action::Show);
    }
}

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use zbus::zvariant::Value;
const SERVICE: &str = "org.veyra.Desktop";
static DARK: AtomicBool = AtomicBool::new(true);
static BUS: std::sync::OnceLock<zbus::blocking::Connection> = std::sync::OnceLock::new();
pub fn theme(dark: bool) {
    if DARK.swap(dark, Ordering::Relaxed) != dark
        && let Some(bus) = BUS.get()
    {
        let _ = bus.emit_signal(
            None::<&str>,
            ITEM,
            "org.kde.StatusNotifierItem",
            "NewIcon",
            &(),
        );
    }
}
pub static READY: AtomicBool = AtomicBool::new(false);
pub static RU: AtomicBool = AtomicBool::new(false);
pub enum Action {
    Show,
    Settings,
    Quit,
    Lost,
}
struct Menu(mpsc::Sender<Action>);
type Props = HashMap<String, Value<'static>>;
type Layout = (i32, Props, Vec<Value<'static>>);
fn props(id: i32) -> Props {
    let mut p = Props::new();
    if id == 0 {
        p.insert("children-display".into(), Value::from("submenu"));
        return p;
    }
    let labels = if RU.load(Ordering::Relaxed) {
        ["Открыть Veyra", "Настройки", "Выйти из Veyra"]
    } else {
        ["Open Veyra", "Settings", "Quit Veyra"]
    };
    if (1..=3).contains(&id) {
        p.insert("label".into(), Value::from(labels[(id - 1) as usize]));
        p.insert("enabled".into(), Value::from(true));
        p.insert("visible".into(), Value::from(true));
    }
    p
}
#[zbus::interface(name = "com.canonical.dbusmenu")]
impl Menu {
    #[zbus(property)]
    fn version(&self) -> u32 {
        3
    }
    #[zbus(property)]
    fn status(&self) -> &str {
        "normal"
    }
    #[zbus(property)]
    fn text_direction(&self) -> &str {
        "ltr"
    }
    fn get_layout(&self, parent: i32, depth: i32, _names: Vec<String>) -> (u32, Layout) {
        let mut children = vec![];
        if parent == 0 && depth != 0 {
            for id in 1..=3 {
                children.push(Value::new((id, props(id), Vec::<Value>::new())));
            }
        }
        (1, (parent, props(parent), children))
    }
    fn get_group_properties(&self, ids: Vec<i32>, _names: Vec<String>) -> Vec<(i32, Props)> {
        (0..=3)
            .filter(|i| ids.is_empty() || ids.contains(i))
            .map(|i| (i, props(i)))
            .collect()
    }
    fn get_property(&self, id: i32, name: &str) -> zbus::fdo::Result<Value<'static>> {
        props(id)
            .remove(name)
            .ok_or_else(|| zbus::fdo::Error::InvalidArgs("Unknown property".into()))
    }
    fn about_to_show(&self, _id: i32) -> bool {
        false
    }
    fn about_to_show_group(&self, _ids: Vec<i32>) -> (Vec<i32>, Vec<i32>) {
        (vec![], vec![])
    }
    fn event(&self, id: i32, event: &str, _data: Value<'_>, _time: u32) {
        if event == "clicked" {
            let _ = self.0.try_send(match id {
                1 => Action::Show,
                2 => Action::Settings,
                3 => Action::Quit,
                _ => return,
            });
        }
    }
    fn event_group(&self, events: Vec<(i32, String, Value<'_>, u32)>) -> Vec<i32> {
        for (id, event, data, time) in events {
            self.event(id, &event, data, time)
        }
        vec![]
    }
}
fn serve(tx: mpsc::Sender<Action>) -> zbus::Result<()> {
    let bus = zbus::blocking::connection::Builder::session()?
        .name(SERVICE)?
        .serve_at(ITEM, Tray(tx.clone()))?
        .serve_at("/Menu", Menu(tx.clone()))?
        .build()?;
    let _ = BUS.set(bus.clone());
    let dbus = zbus::blocking::fdo::DBusProxy::new(&bus)?;
    let changes = dbus.receive_name_owner_changed_with_args(&[(0, WATCHER)])?;
    let register = || {
        let ok = bus
            .call_method(
                Some(WATCHER),
                "/StatusNotifierWatcher",
                Some(WATCHER),
                "RegisterStatusNotifierItem",
                &(ITEM,),
            )
            .is_ok();
        READY.store(ok, Ordering::Release);
    };
    register();
    for change in changes {
        if change.args()?.new_owner().is_some() {
            register()
        } else {
            READY.store(false, Ordering::Release);
            let _ = tx.try_send(Action::Lost);
        }
    }
    Ok(())
}
pub fn activate() -> bool {
    zbus::blocking::Connection::session()
        .and_then(|b| {
            b.call_method(
                Some(SERVICE),
                ITEM,
                Some("org.kde.StatusNotifierItem"),
                "Activate",
                &(0i32, 0i32),
            )
        })
        .is_ok()
}
pub fn start() -> mpsc::Receiver<Action> {
    let (tx, rx) = mpsc::channel(8);
    std::thread::spawn(move || {
        let _ = serve(tx.clone());
        READY.store(false, Ordering::Release);
        let _ = tx.try_send(Action::Lost);
    });
    rx
}
