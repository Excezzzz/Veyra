#[path = "../schedule.rs"]
mod schedule;
use std::{
    thread,
    time::{Duration, Instant},
};
#[allow(dead_code)]
#[path = "../archive.rs"]
mod archive;
#[allow(dead_code)]
#[path = "../sync.rs"]
mod sync;

fn due_now(vpn: bool) -> bool {
    let (Ok((today, hour)), Ok(copies)) = (schedule::local_clock(), archive::scan()) else {
        return false;
    };
    archive::HOSTS.iter().any(|&h| {
        !archive::nodes::pending(h).try_exists().unwrap_or(true)
            && (vpn || sync::independent(h))
            && schedule::Schedule::read(h).is_ok_and(|schedule| {
                schedule.due(
                    &today,
                    hour,
                    copies.iter().find(|c| c.host == h).map(|c| c.date.as_str()),
                )
            })
    })
}

#[derive(Default)]
struct Monitor {
    last: Option<Instant>,
    offline: Option<Instant>,
    notified: bool,
    online_since: Option<Instant>,
}
#[derive(Debug, PartialEq)]
enum Action {
    Wait,
    Notify,
    Sync,
}
impl Monitor {
    fn tick(&mut self, net: bool, now: Instant) -> Action {
        if !net {
            self.online_since = None;
            self.last = None;
            if !self.notified
                && now
                    .duration_since(*self.offline.get_or_insert(now))
                    .as_secs()
                    >= 90
            {
                self.notified = true;
                return Action::Notify;
            }
        } else {
            self.offline = None;
            if now
                .duration_since(*self.online_since.get_or_insert(now))
                .as_secs()
                >= 180
            {
                self.notified = false
            }
            if self
                .last
                .is_none_or(|t| now.duration_since(t).as_secs() >= 120)
            {
                self.last = Some(now);
                return Action::Sync;
            }
        }
        Action::Wait
    }
}
fn main() {
    let mut monitor = Monitor::default();
    loop {
        let vpn = sync::online();
        let net = vpn || archive::HOSTS.iter().any(|h| sync::independent(h));
        let due = net && due_now(vpn);
        match monitor.tick(net, Instant::now()) {
            Action::Notify => eprintln!("Veyra: waiting for VPN"),
            Action::Sync => {
                if !due || !sync::system(&["start", "--no-block", "veyra-scheduled.service"]) {
                    monitor.last = None
                }
            }
            Action::Wait => {}
        }
        thread::sleep(Duration::from_secs(30));
    }
}
