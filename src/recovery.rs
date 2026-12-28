use super::*;
use std::collections::BTreeSet;
#[cfg(unix)]
use std::os::unix::fs::DirBuilderExt;

#[derive(Default)]
pub(super) struct Recovery {
    chosen: BTreeSet<usize>,
    visible: Vec<usize>,
    review: bool,
    destination: Option<std::path::PathBuf>,
    acknowledged: bool,
    scroll: gpui::UniformListScrollHandle,
}

fn extract(session: &Session, selection: &BTreeSet<usize>, parent: &Path) -> Result<String> {
    use std::{fs::DirBuilder, path::Component};
    if selection.is_empty() {
        return Err("Нет выбранных файлов".into());
    }
    let mut builder = tempfile::Builder::new();
    #[cfg(unix)]
    builder.permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700));
    let dir = builder
        .prefix("Veyra-")
        .tempdir_in(parent)
        .map_err(|_| "Не удалось создать папку")?;
    for &i in selection {
        let entry = session.files.get(i).ok_or("Нет файла")?;
        let path = Path::new(&entry.name);
        if path.as_os_str().is_empty()
            || !path.components().all(|c| matches!(c, Component::Normal(_)))
        {
            return Err("Недопустимый путь".into());
        }
        let dest = dir.path().join(path);
        let mut dirs = DirBuilder::new();
        #[cfg(unix)]
        dirs.mode(0o700);
        dirs.recursive(true)
            .create(dest.parent().unwrap())
            .map_err(|_| "Не удалось создать каталог")?;
        session.export(entry, &dest)?;
    }
    Ok(dir
        .keep()
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned())
}

impl Desk {
    pub(super) fn start_recovery(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy || self.active.is_none() {
            return;
        }
        let visible = self
            .files
            .iter()
            .enumerate()
            .filter(|(i, f)| {
                (!self.changes || self.changed.get(*i).copied().unwrap_or(true))
                    && ((!self.query.is_empty() && !self.scoped_search)
                        || f.name.starts_with(&self.folder))
                    && explorer::matches(&f.name, &self.query)
            })
            .map(|(i, _)| i)
            .collect::<Vec<_>>();
        let chosen = self
            .selected
            .filter(|i| visible.contains(i))
            .into_iter()
            .collect();
        self.motion.rows = Some(std::time::Instant::now());
        self.recovery = Some(Recovery {
            chosen,
            visible,
            ..Default::default()
        });
        self.hide_preview(w, cx);
        self.editing_path = false;
        cx.notify();
    }
    pub(super) fn close_recovery(&mut self) {
        if let Some(r) = self.recovery.as_mut()
            && r.destination.take().is_some()
        {
            r.acknowledged = false;
            return;
        }
        if self.recovery.as_ref().is_some_and(|r| r.review) {
            self.recovery.as_mut().unwrap().review = false
        } else {
            self.recovery = None
        }
    }
    pub(super) fn recovery_page(&self, cx: &Context<Self>) -> AnyElement {
        let r = self.recovery.as_ref().unwrap();
        let size = r.chosen.iter().map(|&i| self.files[i].bytes).sum();
        let count = r.chosen.len();
        let review = r.review;
        let mut body=col().flex_1().gap_3()
            .child(row().flex_wrap().child(Icon::new(I::Folder).text_color(rgb(self.selection_color())))
            .child(div().flex_1().font_weight(FontWeight::MEDIUM).child(self.tr("Export files","Сохранение на компьютер")))
            .child(self.muted(snapshot_label(self.active.as_ref().unwrap()))).child(format!("{count} / {} · {}",r.visible.len(),bytes(size))))
            .child(self.muted(self.tr("A new private folder will contain unencrypted copies. Existing files and the server stay unchanged.","В новой личной папке будут незашифрованные копии. Существующие файлы и сервер останутся без изменений.")));
        if let Some(dest) = &r.destination {
            let info = self.active.as_ref().unwrap();
            let title = format!(
                "{} · {} · {}",
                self.tr("Export these files?", "Сохранить выбранные файлы?"),
                info.host,
                snapshot_label(info)
            );
            body=body.child(self.card().gap_3()
                .child(row().child(Icon::new(I::TriangleAlert)).child(div().font_weight(FontWeight::MEDIUM).child(title)))
                .child(div().text_size(rems(0.85)).child(format!("{}  {}",self.tr("Destination","Папка назначения"),dest.display())))
                .child(row().flex_wrap()
                    .child(self.btn("acknowledge",self.tr("I understand the files will be unencrypted","Понимаю, что файлы будут без шифрования"),if r.acknowledged{I::SquareCheck}else{I::Square},r.acknowledged,cx,|s,_,_|{let r=s.recovery.as_mut().unwrap();r.acknowledged^=true;}))
                    .child(div().flex_1())
                    .child(self.btn("cancel-export",self.tr("Cancel","Отмена"),I::X,false,cx,|s,_,_|s.close_recovery()))
                    .when(r.acknowledged,|row|row.child(self.btn("confirm-export",self.tr("Save files","Сохранить файлы"),I::Download,true,cx,|s,_,cx|{
                        let Some(r)=s.recovery.as_mut() else{return};
                        if !r.review || !r.acknowledged || r.chosen.is_empty(){return}
                        let Some(dest)=r.destination.take() else{return};
                        r.acknowledged=false;
                        let vault=s.vault.clone();
                        let chosen=r.chosen.clone();
                        let expected=s.active.clone().unwrap();
                        s.job(cx,async move{
                            vault.run(move|state|{
                                let session=state.session.as_ref().ok_or("Архив закрыт")?;
                                if session.info!=expected || !session.unchanged(){return Err("Снимок изменился. Откройте его заново.".into())}
                                extract(session,&chosen,&dest)
                            }).await
                        },|s,name,_|{
                            s.message=format!("{} · {name}",s.tr("Files restored","Файлы восстановлены"));
                            s.recovery=None;
                        })
                    })))));
        } else if review {
            body = body.child(row().child(self.btn(
                "save-recovery",
                self.tr("Choose destination…", "Выбрать папку…"),
                I::Folder,
                true,
                cx,
                |s, _, cx| {
                    s.job(
                        cx,
                        worker(|| Ok(rfd::FileDialog::new().pick_folder())),
                        |s, dest, _| {
                            if let Some(r) = s.recovery.as_mut() {
                                r.destination = dest;
                                r.acknowledged = false;
                            }
                        },
                    )
                },
            )));
        } else {
            body = body.child(
                row()
                    .flex_wrap()
                    .child(self.btn(
                        "all-recovery",
                        self.tr("Select all", "Выбрать все"),
                        I::SquareCheck,
                        false,
                        cx,
                        |s, _, _| {
                            let r = s.recovery.as_mut().unwrap();
                            r.chosen.extend(&r.visible)
                        },
                    ))
                    .child(self.btn(
                        "clear-recovery",
                        self.tr("Clear", "Снять выбор"),
                        I::X,
                        false,
                        cx,
                        |s, _, _| s.recovery.as_mut().unwrap().chosen.clear(),
                    ))
                    .child(div().flex_1())
                    .when(count > 0, |b| {
                        b.child(self.btn(
                            "review-recovery",
                            self.tr("Review", "Проверить выбор"),
                            I::ChevronRight,
                            true,
                            cx,
                            |s, _, _| {
                                let r = s.recovery.as_mut().unwrap();
                                r.review = true;
                                s.motion.rows = Some(std::time::Instant::now());
                                r.scroll = Default::default()
                            },
                        ))
                    }),
            );
        }
        body.child(
            uniform_list(
                "local-restore-list",
                if review { count } else { r.visible.len() },
                cx.processor(move |s, range: std::ops::Range<usize>, _, cx| {
                    let r = s.recovery.as_ref().unwrap();
                    let ids = if review {
                        r.chosen
                            .iter()
                            .skip(range.start)
                            .take(range.len())
                            .copied()
                            .collect::<Vec<_>>()
                    } else {
                        r.visible[range].to_vec()
                    };
                    let count = ids.len();
                    ids.into_iter()
                        .enumerate()
                        .map(|(position, i)| {
                            let checked = r.chosen.contains(&i);
                            let name = s.files[i].name.clone();
                            row()
                                .opacity(s.row_opacity(position, count))
                                .id(("recover", i))
                                .px_3()
                                .h(rems(2.35))
                                .rounded_md()
                                .w_full()
                                .border_1()
                                .border_color(gpui::rgba(0))
                                .when(checked && !review, |b| {
                                    b.border_color(rgb(s.selection_color()))
                                })
                                .child(
                                    Icon::new(if checked { I::SquareCheck } else { I::Square })
                                        .text_color(rgb(if checked {
                                            s.selection_color()
                                        } else {
                                            s.dim()
                                        })),
                                )
                                .child(div().flex_1().truncate().child(name.clone()))
                                .child(bytes(s.files[i].bytes))
                                .tooltip(move |w, cx| {
                                    gpui_component::tooltip::Tooltip::new(name.clone()).build(w, cx)
                                })
                                .when(!review, |b| {
                                    let hover = s.line();
                                    b.cursor_pointer()
                                        .when(!checked, |b| {
                                            b.hover(move |b| b.border_color(rgb(hover)))
                                        })
                                        .on_click(cx.listener(move |s, _, _, cx| {
                                            if let Some(r) = s.recovery.as_mut()
                                                && !r.chosen.remove(&i)
                                            {
                                                r.chosen.insert(i);
                                            }
                                            cx.notify()
                                        }))
                                })
                        })
                        .map(|item| div().py(px(1.)).child(item))
                        .collect()
                }),
            )
            .flex_1()
            .track_scroll(&r.scroll),
        )
        .into_any_element()
    }
}
