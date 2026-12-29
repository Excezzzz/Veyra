use super::archive::home;
use serde::{Deserialize, Serialize};
use std::{fs, io};
#[derive(Clone, Copy, Serialize, Deserialize, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Schedule {
    pub days: u16,
    pub hour: u8,
}

impl Default for Schedule {
    fn default() -> Self {
        Self { days: 1, hour: 0 }
    }
}

impl Schedule {
    pub fn path(host: &str) -> std::path::PathBuf {
        home()
            .join(".config/statusnik-backup/schedules")
            .join(format!("{host}.json"))
    }

    pub fn read(host: &str) -> io::Result<Self> {
        match fs::read(Self::path(host)) {
            Ok(bytes) => serde_json::from_slice::<Self>(&bytes)?.validate(),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e),
        }
    }

    pub fn validate(self) -> io::Result<Self> {
        if self.hour > 23 || !(1..=365).contains(&self.days) {
            return Err(io::Error::other(
                "expected interval 1–365 days and local hour 0–23",
            ));
        }
        Ok(self)
    }

    pub fn due(self, today: &str, hour: u8, latest: Option<&str>) -> bool {
        let Some(last) = latest else { return hour >= self.hour };
        match (ordinal(today), ordinal(last)) {
            (Some(now), Some(prev)) => {
                let elapsed = now - prev;
                let days = i32::from(self.days);
                elapsed > days || (elapsed == days && hour >= self.hour)
            }
            _ => false,
        }
    }
}

// Calendar days, independent of DST and changes to file modification times.
fn ordinal(date: &str) -> Option<i32> {
    let mut parts = date.split('-');
    let year = parts.next()?.parse::<u16>().ok()? as i32;
    let month = parts.next()?.parse::<usize>().ok()?;
    let day = parts.next()?.parse::<u8>().ok()? as i32;
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let lengths = [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    if !(1..=12).contains(&month)
        || !(1..=lengths[month - 1]).contains(&day)
        || parts.next().is_some()
    {
        return None;
    }
    let y = year - 1;
    Some(y * 365 + y / 4 - y / 100 + y / 400 + lengths[..month - 1].iter().sum::<i32>() + day)
}

pub fn local_clock() -> io::Result<(String, u8)> {
    let output = std::process::Command::new("/usr/bin/date")
        .arg("+%F %H")
        .output()?;
    if output.status.success()
        && let Ok(s) = std::str::from_utf8(&output.stdout)
        && let Some((date, hour)) = s.trim().split_once(' ')
        && ordinal(date).is_some()
        && let Ok(hour) = hour.parse()
    {
        return Ok((date.into(), hour));
    }
    Err(io::Error::other("local clock unavailable"))
}
