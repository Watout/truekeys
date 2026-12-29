//! The Install tab: pick the game folder, install, update or uninstall truekeys.

use crate::i18n::tr;
use std::path::PathBuf;
use std::sync::mpsc;

use eframe::egui::{self, RichText};

use super::{theme, Shared};
use crate::core::{self, Loader, Status};
use crate::pengvin;

/// A status in words, and whether it is good news.
pub fn describe(s: &Status) -> (String, bool) {
    let Some(game) = &s.game else {
        return (tr("No supported game exe in this folder. Pick the folder that has the game's .exe.").into(), false);
    };
    let game = core::file_name(game);
    if let Some(asi) = &s.asi {
        let vodka = if s.vodka { tr(" It is set up for VODKA too.") } else { "" };
        return match asi {
            Loader::Truekeys { .. } if s.up_to_date() => (
                tr_format!("truekeys.asi is installed and up to date ({game}).{vodka}", game = game, vodka = vodka),
                true,
            ),
            Loader::Truekeys { current: true } if s.standin_installed() || s.original_kept => (
                tr_format!("Update truekeys to restore the game's {} for native hosts ({game}).{vodka}", core::LOADER, game = game, vodka = vodka),
                true,
            ),
            Loader::Truekeys { current: true } if !s.icons_current => (
                tr_format!("Update truekeys to restore the matching key icons ({game}).{pengvin}", game = game, pengvin = vodka),
                true,
            ),
            Loader::Truekeys { .. } => (
                tr_format!("An older truekeys.asi is installed ({game}). Update to this version.{vodka}", game = game, vodka = vodka),
                true,
            ),
            Loader::Missing if s.standin_installed() && !s.original_kept => (
                tr_format!("The game's {} is missing (not found as {}): restore the game's files first.", core::LOADER, core::LOADER_ORIGINAL),
                false,
            ),
            Loader::Missing if s.standin_installed() || s.original_kept => (
                tr_format!("Supported game found ({game}). Ready to switch to truekeys.asi (will restore {}).", core::LOADER, game = game),
                true,
            ),
            Loader::Missing => (
                tr_format!("Supported game found ({game}). Ready to install truekeys.asi.", game = game),
                true,
            ),
            Loader::Unknown | Loader::Original => (
                tr_format!("{} in the mods folder isn't truekeys (another mod?). Remove or rename it first.", core::ASI),
                false,
            ),
        };
    }
    let pengvin = match (s.pengvin(), s.vodka) {
        (true, true) => tr(" It is set up for PengVIn and VODKA too."),
        (true, false) => tr(" It is set up for PengVIn too."),
        (false, true) => tr(" It is set up for VODKA too."),
        (false, false) => "",
    };
    match s.loader {
        Loader::Truekeys { .. } if s.up_to_date() => (tr_format!("truekeys is installed and up to date ({game}).{pengvin}", game = game, pengvin = pengvin), true),
        Loader::Truekeys { current: true } if !s.icons_current => (tr_format!("Update truekeys to restore the matching key icons ({game}).{pengvin}", game = game, pengvin = pengvin), true),
        Loader::Truekeys { .. } => (tr_format!("An older truekeys is installed ({game}). Update to this version.{pengvin}", game = game, pengvin = pengvin), true),
        Loader::Original => (tr_format!("Supported game found ({game}). Ready to install.", game = game), true),
        Loader::Missing if s.original_kept => (tr_format!("Supported game found ({game}). Ready to install.", game = game), true),
        Loader::Missing => (tr_format!("The game's {} is missing: restore the game's files first.", core::LOADER), false),
        Loader::Unknown => (tr_format!("{} here isn't the game's own (another mod?). Put the game's file back first.", core::LOADER), false),
    }
}

enum Job {
    Inspect,
    Install,
    Uninstall,
}

/// A finished job: the folder's status after it, and its log.
struct Done {
    status: Result<Status, String>,
    log: Vec<String>,
    error: Option<String>,
}

pub struct InstallTab {
    folder: String,
    /// Set up for PengVIn too, once the user has picked (shown on Linux). Until then: as the folder
    /// has it.
    pengvin: Option<bool>,
    /// The same for VODKA (shown everywhere).
    vodka: Option<bool>,
    /// Install `truekeys.asi` into a native host's `mods` folder instead of the stand-in DLL.
    asi_enabled: bool,
    asi_mods: String,
    status: Option<Result<Status, String>>,
    log: Vec<String>,
    busy: Option<mpsc::Receiver<Done>>,
    started: bool,
}

impl InstallTab {
    pub fn new() -> Self {
        InstallTab {
            folder: String::new(),
            pengvin: None,
            vodka: None,
            asi_enabled: false,
            asi_mods: String::new(),
            status: None,
            log: Vec::new(),
            busy: None,
            started: false,
        }
    }

    fn run(&mut self, job: Job, ctx: &egui::Context) {
        let dir = PathBuf::from(self.folder.trim());
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        let on_pengvin = self.pengvin;
        let on_vodka = self.vodka;
        let asi_mods = self.asi_enabled
            .then(|| self.asi_mods.trim())
            .filter(|p| !p.is_empty())
            .map(PathBuf::from);
        let language = crate::i18n::current();
        std::thread::spawn(move || {
            crate::i18n::set(language);
            let mut log = Vec::new();
            let options = core::Options {
                pengvin: on_pengvin,
                vodka: on_vodka,
                pengvin_config: pengvin::config(),
                asi_mods,
            };
            let error = match job {
                Job::Inspect => None,
                Job::Install => core::install_with_options(&dir, &options, &mut log).err(),
                Job::Uninstall => core::uninstall_with_options(&dir, &options, &mut log).err(),
            };
            let status = core::inspect_with_options(&dir, &options)
                .map_err(|e| tr_format!("Can't read {}: {e}", dir.display(), e = e));
            let _ = tx.send(Done { status, log, error });
            ctx.request_repaint();
        });
        self.busy = Some(rx);
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, shared: &mut Shared, dirty: bool) {
        let ctx = ui.ctx().clone();
        if !self.started {
            self.started = true;
            self.folder = shared.settings.game_folder.clone();
            self.asi_enabled = shared.settings.asi_mode;
            self.asi_mods = shared.settings.asi_mods.clone();
            if !self.folder.trim().is_empty() {
                self.run(Job::Inspect, &ctx);
            }
        }
        if let Some(rx) = &self.busy {
            if let Ok(done) = rx.try_recv() {
                self.busy = None;
                // A folder with the game in it becomes the app's game folder (the Bindings tab's too).
                if done.status.as_ref().is_ok_and(|s| s.game.is_some()) && shared.settings.game_folder != self.folder.trim() {
                    // Keep the editor and its history on a rescan through a path alias.
                    let current = PathBuf::from(&shared.settings.game_folder);
                    let next = PathBuf::from(self.folder.trim());
                    if matches!((current.canonicalize(), next.canonicalize()), (Ok(a), Ok(b)) if a == b) {
                        self.folder = shared.settings.game_folder.clone();
                    } else if dirty || shared.busy() {
                        // The inspection may have started before the last edit or Save.
                        self.started = false;
                        self.status = None;
                        shared.toast(tr("Finish saving or undo your changes in Bindings before switching folders."), false);
                        ui.ctx().request_repaint();
                        return;
                    } else {
                        // Save updates the active preset. The new folder hasn't selected one.
                        shared.set_selection(self.folder.trim().to_string(), String::new());
                        self.pengvin = None;
                        self.vodka = None;
                    }
                }
                self.status = Some(done.status);
                if !done.log.is_empty() || done.error.is_some() {
                    self.log = done.log;
                    if let Some(e) = done.error {
                        shared.toast(tr_format!("Stopped: {e}", e = e), false);
                        self.log.push(tr_format!("Stopped: {e}", e = e));
                    }
                }
            }
        }
        let busy = self.busy.is_some();

        super::page(ui, 720.0, |ui| {
            super::logo::show(ui, super::logo::Kind::Install);
            ui.label(RichText::new(tr("Install truekeys")).size(22.0).strong());
            ui.label(theme::muted(tr("Native keyboard and mouse controls. Pick the game folder (the one with the game's .exe), then install. Start the game the way you always do.")));
            ui.add_space(12.0);

            theme::card().show(ui, |ui| {
                ui.set_width(ui.available_width());
                theme::title(ui, tr("Game folder"), None);
                ui.horizontal(|ui| {
                    let w = ui.available_width() - 100.0;
                    let edit = ui.add_enabled(!busy, egui::TextEdit::singleline(&mut self.folder).hint_text(tr("The folder with the game's .exe")).desired_width(w).margin(egui::vec2(8.0, 6.0)));
                    if edit.lost_focus() && !self.folder.trim().is_empty() {
                        self.run(Job::Inspect, &ctx);
                    }
                    if ui.add_enabled(!busy, egui::Button::new(tr("Browse…")).min_size(egui::vec2(92.0, 30.0))).clicked() {
                        if let Some(p) = rfd::FileDialog::new().set_title(tr("The game folder")).pick_folder() {
                            self.folder = p.display().to_string();
                            self.log.clear();
                            self.run(Job::Inspect, &ctx);
                        }
                    }
                });
                ui.add_space(6.0);
                let status = self.status.as_ref();
                if busy {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(theme::muted(tr("Working…")));
                    });
                } else if let Some(s) = status {
                    match s {
                        Ok(s) => {
                            let (text, good) = describe(s);
                            status_line(ui, &text, if good { theme::GOOD } else { theme::WARN });
                            if !s.patched_copies.is_empty() {
                                status_line(ui, tr("An older truekeys (a patched copy of the game) is here; it isn't needed any more. Uninstall removes it."), theme::WARN);
                            }
                        }
                        Err(e) => status_line(ui, e, theme::BAD),
                    }
                }
            });
            ui.add_space(12.0);

            let st = self.status.as_ref().and_then(|s| s.as_ref().ok());
            let asi_ready = !self.asi_enabled || !self.asi_mods.trim().is_empty();
            let can_install = asi_ready && st.is_some_and(|s| s.game.is_some() && describe(s).1);
            let installed = st.is_some_and(Status::anything);
            #[cfg(not(windows))]
            let st_pengvin = st.is_some_and(Status::pengvin);
            let st_vodka = st.is_some_and(|s| s.vodka);
            let label = match st {
                Some(s) if s.up_to_date() => tr("Reinstall"),
                Some(s) if s.installed() => tr("Update"),
                _ => tr("Install"),
            };

            let mut reinspect = false;
            theme::card().show(ui, |ui| {
                ui.set_width(ui.available_width());
                theme::title(ui, tr("Your host"), Some(tr("Only if it applies to you: other hosts need nothing.")));
                #[cfg(not(windows))]
                {
                    let mut on = self.pengvin.unwrap_or(st_pengvin);
                    theme::row(ui, tr("I use PengVIn (native Linux)"), Some(tr("Adds a second file and switches PengVIn's own keyboard and mouse mode off in its config.toml.")), |ui| {
                        ui.add_enabled_ui(!busy, |ui| {
                            if theme::toggle(ui, &mut on).changed() {
                                self.pengvin = Some(on);
                            }
                        });
                    });
                    theme::divider(ui);
                }
                let mut on = self.vodka.unwrap_or(st_vodka);
                theme::row(ui, tr("I use VODKA"), Some(tr("Switches VODKA's own keyboard and mouse mode off, so truekeys' keys are the only ones.")), |ui| {
                    ui.add_enabled_ui(!busy, |ui| {
                        if theme::toggle(ui, &mut on).changed() {
                            self.vodka = Some(on);
                        }
                    });
                });
                theme::divider(ui);
                let mut asi_on = self.asi_enabled;
                theme::row(
                    ui,
                    tr("Native host (truekeys.asi)"),
                    Some(tr("Installs truekeys.asi into your host's mods folder and keeps the game's FidelityFX loader untouched.")),
                    |ui| {
                        ui.add_enabled_ui(!busy, |ui| {
                            if theme::toggle(ui, &mut asi_on).changed() {
                                self.asi_enabled = asi_on;
                                shared.settings.asi_mode = asi_on;
                                shared.save_settings();
                                reinspect = true;
                            }
                        });
                    },
                );
                if self.asi_enabled {
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        let w = ui.available_width() - 100.0;
                        let edit = ui.add_enabled(
                            !busy,
                            egui::TextEdit::singleline(&mut self.asi_mods)
                                .hint_text(tr("Host mods folder (e.g. <host>\\mods)"))
                                .desired_width(w)
                                .margin(egui::vec2(8.0, 6.0)),
                        );
                        if edit.lost_focus() {
                            let trimmed = self.asi_mods.trim().to_string();
                            if shared.settings.asi_mods != trimmed {
                                shared.settings.asi_mods = trimmed;
                                shared.save_settings();
                            }
                            reinspect = true;
                        }
                        if ui.add_enabled(!busy, egui::Button::new(tr("Browse…")).min_size(egui::vec2(92.0, 30.0))).clicked() {
                            if let Some(p) = rfd::FileDialog::new().set_title(tr("The host's mods folder")).pick_folder() {
                                self.asi_mods = p.display().to_string();
                                shared.settings.asi_mods = self.asi_mods.clone();
                                shared.save_settings();
                                self.log.clear();
                                reinspect = true;
                            }
                        }
                    });
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(tr("LMB v0.9.x: <lmb>\\mods  •  VODKA Continued 1.1.4+: <vodka>\\mods  •  Suspect Native: %LOCALAPPDATA%\\Suspect\\mods"))
                            .color(theme::FAINT)
                            .size(12.0),
                    );
                    if self.asi_mods.trim().is_empty() {
                        ui.add_space(4.0);
                        status_line(ui, tr("Choose the host's mods folder to install truekeys.asi."), theme::WARN);
                    }
                }
            });
            if reinspect && !self.folder.trim().is_empty() {
                self.run(Job::Inspect, &ctx);
            }
            ui.add_space(16.0);

            ui.horizontal(|ui| {
                if ui.add_enabled(!busy && can_install, theme::primary(label).min_size(egui::vec2(140.0, 36.0))).clicked() {
                    self.run(Job::Install, &ctx);
                }
                if ui.add_enabled(!busy && installed, egui::Button::new(tr("Uninstall")).min_size(egui::vec2(110.0, 36.0))).clicked() {
                    self.run(Job::Uninstall, &ctx);
                }
            });

            if !self.log.is_empty() {
                ui.add_space(16.0);
                egui::CollapsingHeader::new(theme::muted(tr("What it did"))).default_open(true).show(ui, |ui| {
                    egui::Frame::new().fill(theme::CAP_OFF).corner_radius(8).inner_margin(12).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        egui::ScrollArea::vertical().max_height(200.0).stick_to_bottom(true).show(ui, |ui| {
                            for line in &self.log {
                                ui.label(RichText::new(line).monospace().color(theme::MUTED));
                            }
                        });
                    });
                });
            }
        });
    }
}

/// A coloured dot and a line of text.
fn status_line(ui: &mut egui::Ui, text: &str, color: egui::Color32) {
    ui.horizontal_top(|ui| {
        let (r, p) = ui.allocate_painter(egui::vec2(10.0, 18.0), egui::Sense::hover());
        p.circle_filled(egui::pos2(r.rect.center().x, r.rect.top() + 9.0), 4.0, color);
        ui.add(egui::Label::new(RichText::new(text).color(theme::TEXT)).wrap());
    });
}

#[cfg(test)]
#[test]
fn selecting_a_different_game_does_not_edit_the_previous_games_preset() {
    use crate::app::{data, profiles::Profiles};
    use std::{fs, time::{Duration, Instant}};
    let root = std::env::temp_dir().join(format!("truekeys-profile-folder-{}", std::process::id()));
    let (a, b) = (root.join("a"), root.join("b"));
    fs::create_dir_all(&a).unwrap();
    fs::create_dir(&b).unwrap();
    let mine = "[foot]\nW = MOVE_UD*-1\n";
    let other = "[foot]\nZ = MOVE_UD*-1\n";
    fs::write(a.join(core::INI), mine).unwrap();
    fs::write(b.join(core::INI), other).unwrap();
    let ctx = egui::Context::default();
    let mut profiles = Profiles::load(&root);
    let id = profiles.create("For A", mine).unwrap().id;
    let settings = data::Settings { game_folder: a.display().to_string(), active_profile: id.clone(), ..Default::default() };
    let mut s = Shared { data_dir: root.clone(), settings, profiles, running: false, last_poll: None, toasts: vec![],
        hotkeys: None, job: None, last_outcome: None, ini_generation: 0, was_running: None, ctx: ctx.clone(), show_install: false };
    let mut bindings = super::bindings::BindingsTab::new();
    bindings.sync(&mut s);
    let mut install = InstallTab::new();
    install.started = true;
    for (dir, supported, dirty) in [
        (&a, true, false), (&a.join("."), true, false), (&b, false, false), (&b, true, true), (&b, true, false),
    ] {
        if dirty { bindings.open_text(other.into()); }
        let mut status = core::inspect(dir).unwrap();
        if supported { status.game = Some(dir.join("game.exe")); }
        let (tx, rx) = mpsc::channel();
        tx.send(Done { status: Ok(status), log: vec![], error: None }).unwrap();
        install.folder = dir.display().to_string();
        install.busy = Some(rx);
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| install.ui(ui, &mut s, bindings.dirty()));
        });
        if !supported || dirty || dir != &b {
            bindings.sync(&mut s);
            assert_eq!(s.settings.active_profile, id);
            assert_eq!(s.settings.game_folder, a.display().to_string());
            assert_eq!(bindings.dirty(), dirty);
            if dirty {
                bindings.open_text(mine.into());
                install.started = true;
            }
        }
    }
    bindings.sync(&mut s);
    let edit = format!("{other}Q = MOVE_LR*-1\n");
    bindings.open_text(edit.clone());
    bindings.save(&mut s);
    let start = Instant::now();
    while s.busy() {
        s.finish_job();
        assert!(start.elapsed() < Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(fs::read_to_string(b.join(core::INI)).unwrap(), edit);
    assert_eq!(s.profiles.text(&id).as_deref(), Some(mine));
    assert!(data::Settings::load(&root).active_profile.is_empty());
    fs::remove_dir_all(root).unwrap();
}
