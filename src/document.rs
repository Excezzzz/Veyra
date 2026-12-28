use super::*;

/// A session-local, bounded cache. GPUI asks for rows as they enter the viewport.
pub(super) struct Document {
    state: gpui::ListState,
    cache: BTreeMap<usize, Result<media::View>>,
    loading: bool,
    index: usize,
    epoch: usize,
    pdf: bool,
}
impl Document {
    pub(super) fn resize(&self) {
        self.state.remeasure()
    }
    pub(super) fn new(index: usize, epoch: usize, meta: &Value) -> Option<Self> {
        let pages = meta["pages"].as_u64()?;
        let pdf = meta["kind"] == "PDF";
        if pages < 2 || pages > 100000 || (!pdf && meta["kind"] != "Текст") {
            return None;
        }
        Some(Self {
            state: gpui::ListState::new(pages as usize, gpui::ListAlignment::Top, px(64.)),
            cache: BTreeMap::new(),
            loading: false,
            index,
            epoch,
            pdf,
        })
    }
    pub(super) fn step(&self, next: bool) {
        let n = self.state.logical_scroll_top().item_ix;
        self.state.scroll_to_reveal_item(if next {
            (n + 1).min(self.state.item_count() - 1)
        } else {
            n.saturating_sub(1)
        });
    }
}
impl Desk {
    pub(super) fn document_view(&self, cx: &Context<Self>) -> AnyElement {
        let doc = self.document.as_ref().unwrap();
        gpui::list(
            doc.state.clone(),
            cx.processor(|s, n: usize, w, cx| {
                let Some(d) = s.document.as_mut() else {
                    return div().into_any_element();
                };
                let pdf = d.pdf;
                if n > 0 && !d.loading && !d.cache.contains_key(&n) {
                    d.loading = true;
                    let (epoch, index) = (d.epoch, d.index);
                    let vault = s.vault.clone();
                    let live = s.setup.live.clone();
                    cx.spawn(async move |this, cx| {
                        let page = if let Some(session) = live {
                            worker(move || {
                                media::preview(&session, &session.files[0], n as u32, true)
                            })
                            .await
                        } else {
                            file(vault, index, false, Some(n as u32), None, true).await
                        };
                        let _ = this.update(cx, |s, cx| {
                            let Some(doc) = s
                                .document
                                .as_mut()
                                .filter(|d| d.epoch == epoch && d.index == index)
                            else {
                                return;
                            };
                            if !s.revealed
                                && page.as_ref().is_ok_and(|(v, _)| {
                                    v["sensitive"] == true || v["kind"] == "SQLite"
                                })
                            {
                                s.document = None;
                                s.preview = Value::Null;
                                s.protected = true;
                                s.zoom = false;
                                s.reader = None;
                                cx.notify();
                                return;
                            }
                            doc.loading = false;
                            doc.cache.retain(|i, _| i.abs_diff(n) <= 2);
                            doc.cache.insert(n, page);
                            doc.state.remeasure_items(n..n + 1);
                            cx.notify()
                        });
                    })
                    .detach();
                }
                let content = if n == 0 {
                    Some((&s.preview, s.picture.as_ref()))
                } else {
                    d.cache
                        .get(&n)
                        .and_then(|r| r.as_ref().ok())
                        .map(|(v, p)| (v, p.as_ref()))
                };
                let mut row = col().w_full().px_2().py_1();
                if pdf {
                    row = row.child(div().child(format!("{} / {}", n + 1, s.preview["pages"])));
                }
                let h = w.viewport_size().height * if s.zoom { 1.5 } else { 0.78 };
                match content {
                    Some((_, Some(pic))) => row.child(
                        gpui::img(pic.clone())
                            .w_full()
                            .h(h)
                            .object_fit(gpui::ObjectFit::Contain),
                    ),
                    Some((v, None)) => row.child(
                        div()
                            .font_family("Noto Sans Mono")
                            .text_size(rems(0.83))
                            .whitespace_normal()
                            .child(v["text"].as_str().unwrap_or_default().to_owned()),
                    ),
                    None => {
                        row.h(h)
                            .child(if s.document.as_ref().unwrap().cache.contains_key(&n) {
                                s.tr("Unable to load page", "Не удалось загрузить страницу")
                            } else {
                                s.tr("Loading…", "Загрузка…")
                            })
                    }
                }
                .into_any_element()
            }),
        )
        .flex_1()
        .min_h_0()
        .w_full()
        .into_any_element()
    }
}
