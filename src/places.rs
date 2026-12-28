use super::*;

impl Desk {
    pub(super) fn remember(&mut self, host: &str, remote: bool, path: String) {
        let recent = self.recent.entry(format!("{remote}:{host}")).or_default();
        recent.retain(|p| p != &path);
        recent.insert(0, path);
        recent.truncate(20);
    }
    pub(super) fn places(&self, host: &str, remote: bool, path: &str, cx: &Context<Self>) -> Div {
        let key = format!("{remote}:{host}");
        let path = path.to_string();
        let saved = self.prefs.places.get(&key);
        let pinned = saved.is_some_and(|v| v.contains(&path));
        let menu = |paths: Option<&Vec<String>>| {
            paths
                .into_iter()
                .flatten()
                .filter(|p| **p != path)
                .map(|p| {
                    let label = if remote {
                        setup::display_path(p)
                    } else {
                        format!("/{p}")
                    };
                    (p.clone(), label)
                })
                .collect::<Vec<_>>()
        };
        let favorites = menu(saved);
        let history = menu(self.recent.get(&key));
        let jump = move |s: &mut Desk, p: String, w: &mut Window, cx: &mut Context<Desk>| {
            if remote {
                s.visit_server(p, w, cx);
            } else if p.is_empty() || s.files.iter().any(|f| f.name.starts_with(&p)) {
                s.browse(p, w, cx)
            } else {
                s.message = s
                    .tr(
                        "Folder absent from this snapshot",
                        "В этом снимке папки нет",
                    )
                    .into()
            }
        };
        row()
            .gap_1()
            .flex_wrap()
            .child(
                self.btn("pin-place", "", I::Star, pinned, cx, move |s, _, _| {
                    let list = s.prefs.places.entry(key.clone()).or_default();
                    if pinned {
                        list.retain(|p| p != &path)
                    } else {
                        list.push(path.clone())
                    }
                    s.persist()
                }),
            )
            .when(!favorites.is_empty(), |r| {
                r.child(self.picker(
                    "saved-paths",
                    self.tr("Favorites", "Избранное"),
                    favorites,
                    cx,
                    jump,
                ))
            })
            .when(!history.is_empty(), |r| {
                r.child(self.picker(
                    "recent-paths",
                    self.tr("Recent", "Недавние"),
                    history,
                    cx,
                    jump,
                ))
            })
    }
}

#[derive(Default)]
pub(super) struct Trail {
    paths: Vec<String>,
    index: usize,
}
impl Trail {
    pub(super) fn visit(&mut self, path: &str) {
        if self.paths.get(self.index).is_some_and(|p| p == path) {
            return;
        }
        self.paths.truncate(self.index + 1);
        if self.paths.len() == 64 {
            self.paths.remove(0);
        }
        self.index = self.paths.len();
        self.paths.push(path.into());
    }
    pub(super) fn next(&self, forward: bool) -> Option<(usize, String)> {
        let i = if forward {
            self.index + 1
        } else {
            self.index.checked_sub(1)?
        };
        Some((i, self.paths.get(i)?.clone()))
    }
    pub(super) fn commit(&mut self, index: usize) {
        self.index = index
    }
}
