//! Shared file-browser rules. No shell expansion or filesystem access.
pub fn matches(name: &str, query: &str) -> bool {
    if query.is_empty() {
        return true;
    }
    let lower = name.to_lowercase();
    if let Some(path) = query.strip_prefix('/') {
        let path = path.trim_end_matches('/');
        return path.is_empty()
            || lower == path
            || lower
                .strip_prefix(path)
                .is_some_and(|tail| tail.starts_with('/'));
    }
    query.split_whitespace().all(|word| {
        if let Some(ext) = word.strip_prefix("*.") {
            return lower.strip_suffix(ext).is_some_and(|p| p.ends_with('.'));
        }
        let mut tail = lower.as_str();
        word.split('*').all(|part| {
            if let Some((_, rest)) = tail.split_once(part) {
                tail = rest;
                true
            } else {
                false
            }
        })
    })
}

pub fn resolve(current: &str, input: &str, remote: bool) -> Option<String> {
    if input.is_empty() || input.len() > 4096 || input.chars().any(char::is_control) {
        return None;
    }
    let absolute = input.starts_with('/');
    let home = remote && (input == "~" || input.starts_with("~/"));
    let root = remote && (absolute || (!home && current.starts_with('/')));
    let base = if absolute || home { "" } else { current };
    let mut parts: Vec<_> = base.split('/').filter(|p| !p.is_empty()).collect();
    for part in (if home { &input[1..] } else { input }).split('/') {
        match part {
            "" | "." => (),
            ".." => {
                parts.pop()?;
            }
            _ => parts.push(part),
        }
    }
    Some(format!(
        "{}{}",
        if root { "/" } else { "" },
        parts.join("/")
    ))
}

pub const STEP: f32 = 0.97;
pub fn weeks(room: f32) -> usize {
    // Two rem of card padding, weekday labels, borders and rounding allowance.
    (((room - 4.75) / STEP).floor() as usize).clamp(1, 53)
}

pub fn period(
    today: chrono::NaiveDate,
    weeks: usize,
    page: usize,
) -> (chrono::NaiveDate, chrono::NaiveDate) {
    use chrono::{Datelike, Days};
    let monday = today - Days::new(today.weekday().num_days_from_monday() as u64);
    let next = monday + Days::new(7) - Days::new((page * weeks * 7) as u64);
    (
        next - Days::new((weeks * 7) as u64),
        today.min(next - Days::new(1)),
    )
}
