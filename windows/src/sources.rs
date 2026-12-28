use crate::{backup, browse, connect, plans::Job, store};
use anyhow::{Context, Result, ensure};
use eframe::egui::{self, Ui};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
    path::Path,
    process::Stdio,
    sync::mpsc,
};
use tempfile::NamedTempFile;

#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct Rules {
    paths: Vec<String>,
    masks: Vec<String>,
}

impl Rules {
    fn validate(&self, required: bool) -> Result<()> {
        ensure!(self.paths.len() <= 128, "Select up to 128 paths");
        if self.paths.is_empty() {
            ensure!(!required, "Select at least one source");
            ensure!(
                self.masks.is_empty(),
                "Clear exclusions when removing all extra sources"
            );
        }
        for (i, p) in self.paths.iter().enumerate() {
            check_path(p)?;
            ensure!(
                p != "/" && !matches!(p.trim_start_matches('/'), ".local" | ".config"),
                "Choose a more specific directory"
            );
            ensure!(
                !self.paths[..i].iter().any(|q| below(p, q) || below(q, p)),
                "Remove duplicate or nested sources"
            );
        }
        ensure!(
            self.masks.len() <= 64
                && self.masks.iter().all(|m| m.len() <= 128
                    && !m.contains('/')
                    && !m.chars().any(char::is_control)
                    && !m.chars().all(|c| c == '*')),
            "Use up to 64 names or masks of 1–128 bytes. No slash or wildcard-only masks."
        );
        Ok(())
    }
}

fn below(path: &str, root: &str) -> bool {
    path == root || path.strip_prefix(root).is_some_and(|s| s.starts_with('/'))
}

fn check_path(path: &str) -> Result<()> {
    // Match the worker's Linux components even on case-insensitive Windows.
    ensure!(
        !path.is_empty() && !path.contains(','),
        "Enter a Linux path without commas"
    );
    if path.starts_with('/') {
        browse::validate(path)?;
        ensure!(
            ![
                "/proc",
                "/sys",
                "/dev",
                "/run",
                "/var/run",
                "/var/lib/docker",
                "/var/lib/containerd",
                "/etc/ssh",
                "/etc/ssl/private",
                "/etc/shadow",
                "/etc/shadow-",
                "/etc/gshadow",
                "/etc/gshadow-",
                "/etc/security/opasswd",
                "/etc/letsencrypt",
                "/etc/wireguard",
                "/etc/netbird",
                "/var/lib/netbird"
            ]
            .iter()
            .any(|s| below(path, s)),
            "Restricted system path"
        );
    } else {
        browse::validate(&format!("/{path}"))?;
    }
    ensure!(
        !path.split('/').any(|s| matches!(
            s,
            ".git"
                | "backups"
                | ".supervisor"
                | "textfile"
                | "logs"
                | "__pycache__"
                | "telegram-backup"
                | "statusnik-vault"
        )),
        "Directory excluded by the worker"
    );
    Ok(())
}

fn encode(bytes: &[u8], rules: &Rules, required: bool) -> Result<Vec<u8>> {
    let mut profile: serde_json::Value = serde_json::from_slice(bytes)?;
    profile[if required { "sources" } else { "extra_sources" }] =
        serde_json::to_value(&rules.paths)?;
    profile["excludes"] = serde_json::to_value(&rules.masks)?;
    Ok(serde_json::to_vec_pretty(&profile)?)
}

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn read_profile(path: &Path) -> Result<Vec<u8>> {
    let meta = path.symlink_metadata()?;
    ensure!(
        meta.is_file() && meta.len() < 1 << 20,
        "Choose a regular profile under 1 MiB"
    );
    Ok(fs::read(path)?)
}

#[derive(Clone)]
struct Editor {
    job: Job,
    hash: String,
    original: Rules,
    draft: Rules,
    required: bool,
    pending: bool,
}

fn stage(path: &Path, bytes: &[u8]) -> Result<NamedTempFile> {
    let mut tmp = NamedTempFile::new_in(path.parent().context("Missing profile folder")?)?;
    tmp.write_all(bytes)?;
    tmp.as_file().sync_all()?;
    Ok(tmp)
}

impl Editor {
    fn load(job: &Job) -> Result<Self> {
        let hash = digest(&read_profile(&job.profile)?);
        let (_, node, _, _) = job.endpoint(Some(&hash))?;
        let required = node.onboarded;
        let original = Rules {
            paths: if required {
                node.sources
            } else {
                node.extra_sources
            },
            masks: node.excludes,
        };
        let marker = job.profile.with_extension("sources-pending");
        let pending = marker.try_exists()?;
        let draft = if pending {
            let (before, after, rules): (String, String, Rules) =
                serde_json::from_slice(&read_profile(&marker)?)?;
            ensure!(
                before == hash || after == hash,
                "Profile changed during an update. Check the sources-pending file before continuing."
            );
            rules
        } else {
            original.clone()
        };
        Ok(Self {
            job: job.clone(),
            hash,
            original,
            draft,
            required,
            pending,
        })
    }

    fn list(&self, path: String) -> Result<(String, browse::Rows)> {
        check_path(&path)?;
        let (_, _, addr, port) = self.job.endpoint(Some(&self.hash))?;
        // Pin the destination to the profile reviewed in this editor.
        let target = connect::Setup {
            address: format!("{addr}:{port}"),
            ..Default::default()
        };
        let browse::View::Directory(dir, mut rows) = self.job.browse(path, Some(target))? else {
            anyhow::bail!("Expected a directory")
        };
        rows.retain(|(name, _, _)| {
            check_path(&format!("{}/{name}", dir.trim_end_matches('/'))).is_ok()
        });
        Ok((dir, rows))
    }

    fn save(&self, action: Action) -> Result<()> {
        let rules = if matches!(action, Action::Restore | Action::CheckSaved) {
            &self.original
        } else {
            &self.draft
        };
        rules.validate(self.required)?;
        let job = &self.job;
        let marker = job.profile.with_extension("sources-pending");
        let bytes = read_profile(&job.profile)?;
        ensure!(
            digest(&bytes) == self.hash,
            "Profile changed. Reload first."
        );
        let (alias, _, addr, port) = job.endpoint(Some(&self.hash))?;
        let recipient = store::identity(&job.key)?.to_public().to_string();
        let candidate = if rules == &self.original {
            bytes
        } else {
            encode(&bytes, rules, self.required)?
        };
        ensure!(candidate.len() < 1 << 20, "Profile too large");
        let hash = digest(&candidate);
        let staged = stage(&job.profile, &candidate)?;
        let temp = tempfile::tempdir_in(&job.folder)?;
        // Keep private profile data out of the archive destination.
        let config = tempfile::tempdir_in(job.profile.parent().context("Missing profile folder")?)?;
        let trial = Job {
            folder: temp.path().into(),
            profile: config.path().join(format!("{alias}.json")),
            ..job.clone()
        };
        fs::write(&trial.profile, &candidate)?;
        let record = if self.pending {
            let record = read_profile(&marker)?;
            let (before, after, draft): (String, String, Rules) = serde_json::from_slice(&record)?;
            ensure!(
                (before == self.hash || after == self.hash) && draft == self.draft,
                "Pending update changed. Reload first."
            );
            record
        } else {
            serde_json::to_vec(&(&self.hash, &hash, rules))?
        };
        let command = if matches!(action, Action::Restore | Action::Save) {
            let remote = format!(
                r#"set -eu; f="$HOME/.local/bin/statusnik-backup"; test -f "$f"; test ! -L "$f"; echo '{}  '"$f" | sha256sum -c - >/dev/null; exec "$f" node receive-sources {alias}"#,
                connect::HASH
            );
            Some(job.ssh(addr, port, &remote)?)
        } else {
            None
        };
        if !self.pending {
            stage(&marker, &record)?
                .persist_noclobber(&marker)
                .context("Another update is pending. Reload first.")?;
        }
        // Serialize recovery with the initial update even across GUI processes.
        let mut guard = fs::File::open(&marker)?;
        guard.try_lock().context("Source update already running")?;
        let mut current = Vec::new();
        (&mut guard).take(1 << 20).read_to_end(&mut current)?;
        ensure!(
            current == record && digest(&read_profile(&job.profile)?) == self.hash,
            "Update changed. Reload first."
        );
        if let Some((mut cmd, source)) = command {
            let payload = serde_json::to_vec(&(&rules.paths, &rules.masks))?;
            let mut child = cmd
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .spawn()
                .context("Cannot start OpenSSH")?;
            let sent = child.stdin.take().unwrap().write_all(&payload);
            let status = child.wait()?;
            ensure!(
                sent.is_ok() && status.success(),
                "Update unconfirmed. Check SSH, worker version and paths."
            );
            ensure!(
                backup::route(addr, &job.adapter)? == source,
                "VPN route changed"
            );
        }
        // collect checks the worker's selection digest and scans the encrypted archive.
        trial
            .collect(Some((&hash, &recipient)))
            .context("Trial failed. Check the selection, key and VPN.")?;
        temp.close()?;
        config.close()?;
        ensure!(
            digest(&read_profile(&job.profile)?) == self.hash,
            "Profile changed during trial. Review both copies."
        );
        if hash != self.hash {
            staged
                .persist(&job.profile)
                .context("Trial passed but the profile could not be replaced")?;
        }
        fs::remove_file(marker)
            .context("Verified. Reload to finish clearing the pending update")?;
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Action {
    Save,
    Retry,
    CheckSaved,
    Restore,
}
enum Done {
    Listed(String, browse::Rows),
    Saved,
}
#[derive(Default)]
pub struct Panel {
    editor: Option<Editor>,
    task: Option<mpsc::Receiver<Result<Done>>>,
    directory: String,
    rows: browse::Rows,
    filter: String,
    notice: String,
    confirm: bool,
}

fn edit_list(ui: &mut Ui, title: &str, items: &mut Vec<String>, limit: usize) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.strong(format!("{title} ({})", items.len()));
        if ui
            .add_enabled(items.len() < limit, egui::Button::new("+ Add"))
            .clicked()
        {
            items.push(String::new());
            changed = true;
        }
    });
    let mut remove = None;
    egui::ScrollArea::vertical()
        .id_salt(title)
        .max_height(155.)
        .show(ui, |ui| {
            for (i, item) in items.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    if ui.button("Remove").clicked() {
                        remove = Some(i);
                    }
                    changed |= ui
                        .add(egui::TextEdit::singleline(item).desired_width(ui.available_width()))
                        .changed();
                });
            }
        });
    if let Some(i) = remove {
        items.remove(i);
        changed = true;
    }
    changed
}

impl Panel {
    pub fn busy(&self) -> bool {
        self.task.is_some()
    }
    fn reload(&mut self, job: &Job) {
        *self = Self::default();
        match Editor::load(job) {
            Ok(editor) => self.editor = Some(editor),
            Err(e) => self.notice = e.to_string(),
        }
    }

    fn poll(&mut self, ui: &mut Ui) {
        let Some(rx) = &self.task else { return };
        let result = match rx.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => {
                ui.spinner();
                ui.label(&self.notice);
                return;
            }
            Err(_) => Err(anyhow::anyhow!("Interrupted. Check the pending update.")),
        };
        self.task = None;
        self.notice.clear();
        let Some(editor) = &mut self.editor else {
            return;
        };
        match result {
            Ok(Done::Listed(dir, rows)) => {
                self.directory = dir;
                self.rows = rows;
                self.filter.clear();
            }
            Ok(Done::Saved) => {
                let job = editor.job.clone();
                self.reload(&job);
                if self.editor.is_some() {
                    self.notice="Trial verified. Profile saved. Review and update any existing plan under Server.".into();
                }
            }
            Err(e) => {
                self.notice = e.to_string();
                if editor
                    .job
                    .profile
                    .with_extension("sources-pending")
                    .exists()
                {
                    let job = editor.job.clone();
                    self.reload(&job);
                    self.notice = format!("{e} {}", self.notice);
                }
            }
        }
    }

    pub fn show(&mut self, ui: &mut Ui, job: &Job) {
        self.poll(ui);
        if self.task.is_some() {
            return;
        }
        if job.profile.as_os_str().is_empty() {
            ui.label("Choose an existing node profile under Server first.");
            return;
        }
        if self.editor.as_ref().is_some_and(|e| e.job != *job) {
            *self = Self::default();
        }
        ui.horizontal_wrapped(|ui| {
            if ui
                .button(if self.editor.is_some() {
                    "Reload profile"
                } else {
                    "Load profile"
                })
                .clicked()
            {
                self.reload(job);
            }
            ui.label(job.profile.display().to_string());
        });
        if !self.notice.is_empty() {
            ui.label(&self.notice);
        }
        if self.editor.is_none() {
            return;
        }
        let mut open = None;
        let mut action = None;
        egui::ScrollArea::vertical()
            .id_salt("source editor")
            .show(ui, |ui| self.controls(ui, &mut open, &mut action));
        if open.is_none() && action.is_none() {
            return;
        }
        self.confirm = false;
        self.notice = if action.is_some() {
            "Verifying sources over VPN. Keep Veyra open…"
        } else {
            "Reading directory over VPN…"
        }
        .into();
        let editor = self.editor.clone().unwrap();
        let (tx, rx) = mpsc::channel();
        self.task = Some(rx);
        let ctx = ui.ctx().clone();
        std::thread::spawn(move || {
            let result = if let Some(action) = action {
                editor.save(action).map(|_| Done::Saved)
            } else {
                editor
                    .list(open.unwrap())
                    .map(|(dir, rows)| Done::Listed(dir, rows))
            };
            let _ = tx.send(result);
            ctx.request_repaint();
        });
        ui.ctx().request_repaint();
    }
    fn controls(&mut self, ui: &mut Ui, open: &mut Option<String>, action: &mut Option<Action>) {
        let editor = self.editor.as_mut().unwrap();

        if editor.pending {
            ui.colored_label(ui.visuals().warn_fg_color,"An update is pending. The node may differ from the saved profile. Retry the trial or send the saved selection back to the node.");
        }
        ui.label(if editor.required {
            "Use absolute paths or paths relative to the SSH home directory."
        } else {
            "Only additional paths are editable. Built-in sources stay in the profile."
        });
        ui.columns(2, |cols| {
            cols[0].add_enabled_ui(!editor.pending, |ui| {
                if edit_list(
                    ui,
                    if editor.required {
                        "Sources"
                    } else {
                        "Extra sources"
                    },
                    &mut editor.draft.paths,
                    128,
                ) {
                    self.confirm = false;
                }
                ui.separator();
                if edit_list(ui, "Exclusions", &mut editor.draft.masks, 64) {
                    self.confirm = false;
                }
                ui.weak("Case-sensitive names inside sources. Use * as a wildcard, e.g. *.tmp.");
            });
            let ui = &mut cols[1];
            if editor.pending {
                ui.strong("Saved selection");
                for p in &editor.original.paths {
                    ui.monospace(p);
                }
                for m in &editor.original.masks {
                    ui.label(format!("Exclude {m}"));
                }
                return;
            }
            ui.horizontal(|ui| {
                if ui.button("Browse /").clicked() {
                    *open = Some("/".into());
                }
                if !self.directory.is_empty() && self.directory != "/" && ui.button("Up").clicked()
                {
                    let (parent, _) = self.directory.rsplit_once('/').unwrap();
                    *open = Some(if parent.is_empty() {
                        "/".into()
                    } else {
                        parent.to_owned()
                    });
                }
            });
            if self.directory.is_empty() {
                ui.weak("Browse over VPN to add files and directories.");
                return;
            }
            ui.label(&self.directory);
            ui.add(egui::TextEdit::singleline(&mut self.filter).hint_text("Filter names"));
            let query = self.filter.to_lowercase();
            let rows: Vec<_> = self
                .rows
                .iter()
                .filter(|(name, _, _)| query.is_empty() || name.to_lowercase().contains(&query))
                .collect();
            egui::ScrollArea::vertical()
                .id_salt(("source files", &self.directory))
                .max_height(245.)
                .show_rows(ui, 30., rows.len(), |ui, range| {
                    for i in range {
                        let (name, dir, _) = rows[i];
                        let path = format!("{}/{name}", self.directory.trim_end_matches('/'));
                        ui.horizontal(|ui| {
                            let paths = &mut editor.draft.paths;
                            if ui
                                .add_enabled(
                                    paths.len() < 128 && !paths.contains(&path),
                                    egui::Button::new("Add"),
                                )
                                .clicked()
                            {
                                paths.push(path.clone());
                                self.confirm = false;
                            }
                            if *dir {
                                if ui
                                    .add(egui::Button::new(format!("{name}/")).truncate())
                                    .on_hover_text(&path)
                                    .clicked()
                                {
                                    *open = Some(path);
                                }
                            } else {
                                ui.add(egui::Label::new(name).truncate())
                                    .on_hover_text(&path);
                            }
                        });
                    }
                });
        });
        ui.separator();
        if editor.pending {
            ui.horizontal_wrapped(|ui| {
                if ui.button("Retry trial and save").clicked() {
                    *action = Some(Action::Retry);
                }
                if ui
                    .button("Verify saved selection and discard draft")
                    .clicked()
                {
                    *action = Some(Action::CheckSaved);
                }
            });
            ui.checkbox(
                &mut self.confirm,
                "Replace the node selection with the saved profile",
            );
            if ui
                .add_enabled(
                    self.confirm,
                    egui::Button::new("Restore saved sources and test"),
                )
                .clicked()
            {
                *action = Some(Action::Restore);
            }
        } else if let Err(e) = editor.draft.validate(editor.required) {
            ui.colored_label(ui.visuals().warn_fg_color, e.to_string());
        } else if editor.draft != editor.original {
            ui.checkbox(
                &mut self.confirm,
                "Update the node now. Save locally only after a successful trial.",
            );
            if ui
                .add_enabled(self.confirm, egui::Button::new("Update sources and test"))
                .clicked()
            {
                *action = Some(Action::Save);
            }
        }
    }
}
