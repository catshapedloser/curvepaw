//! The main window: menu bar, curve, and the pages behind the menus.

use crate::curve::{Curve, Kind, Preset};
use crate::doctor::{self, Finding, Fix, Health};
use crate::driver::{self, Problem};
use crate::engine::{self, DriverState, Shared, lock};
use crate::install::{self, Driver, Pin, PinJob};
use crate::learn::Zone;
use crate::potential::{ENOUGH, PARTS, Potential};
use crate::practice::Practice;
use crate::skills::{LEVELS, SKILLS};
use crate::tuner::{Advice, Focus, Freedom, Game, Habits, Mode, Origin, Prefs};
use crate::ui::*;
use crate::video::{self, Found};
use crate::windows;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use eframe::egui::{self, Align2, Color32, CursorIcon, FontId, Key, MenuBar, Pos2, Rect, RichText, Sense, Shape, Stroke, Ui, ViewportCommand, pos2, vec2};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Page {
    Curve,
    /// The whole setup on one page, for the first time.
    Quick,
    Setup(usize),
    Aim,
    History,
    Clips,
    Doctor,
    Help,
}

/// An update or the uninstaller needs the app to close for real.
pub static QUIT: AtomicBool = AtomicBool::new(false);

/// A clip being read on its own thread.
struct ClipJob {
    name: String,
    progress: Arc<AtomicU32>,
    stop: Arc<AtomicBool>,
    done: mpsc::Receiver<Result<Found, String>>,
}

impl Drop for ClipJob {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
    }
}

/// One repair, running on its own thread.
struct Repair {
    fix: Fix,
    step: Arc<Mutex<String>>,
    done: mpsc::Receiver<Result<&'static str, String>>,
}

#[derive(Clone, Copy, PartialEq)]
enum ClipCurve {
    /// Whichever was on when the file was made.
    ByDate,
    Asked,
    InUse,
    None,
}

pub struct App {
    shared: Shared,
    pub page: Page,
    /// The curve as drawn, which may have changes not applied yet.
    draft: Curve,
    /// The active curve `draft` was taken from.
    base: Curve,
    undo: Vec<Curve>,
    redo: Vec<Curve>,
    drag: Option<usize>,
    /// How far along the line the moving lights are.
    flow: f32,
    menu_at: Option<usize>,
    answers: Prefs,
    with_windows: bool,
    want_pin: bool,
    want_driver: bool,
    /// When the page after setup came up.
    ready_at: Option<Instant>,
    pin_job: Option<PinJob>,
    pin_asked: Instant,
    pin: Option<Pin>,
    /// What the mouse driver needs, and when that was checked.
    driver_needs: Option<(Instant, Driver)>,
    /// The doctor's look at everything, while it's running.
    exam: Option<mpsc::Receiver<Vec<Finding>>>,
    findings: Vec<Finding>,
    repair: Option<Repair>,
    repaired: Option<(Fix, Result<&'static str, String>)>,
    /// Go on to the next problem when this one is fixed.
    fix_all: bool,
    practice: Option<Practice>,
    message: Option<(String, Instant)>,
    show_wanted: bool,
    quitting: bool,
    ask_forget: bool,
    /// Version count when the last change was shown.
    told: usize,
    /// The current piece of advice, and when it was worked out.
    tip: Option<(Instant, Option<(Advice, String, String, Option<&'static str>)>)>,
    /// A copy for the aim page, so drawing it never holds up the mouse.
    page_copy: Option<(Instant, Arc<crate::tuner::Profile>)>,
    clip_job: Option<ClipJob>,
    clip_curve: ClipCurve,
    clip_note: Option<(String, Color32)>,
}

impl App {
    pub fn new(shared: Shared) -> Self {
        let (curve, done, mut prefs, told, greet) = {
            let mut e = lock(&shared);
            let greet = e.profile.greet;
            // Opened again before the restart: the good news is still to come.
            if greet && install::driver_state() != Driver::Restart {
                e.profile.greet = false;
                e.touch();
            }
            (e.profile.active.clone(), e.profile.setup_done, e.profile.prefs.clone(), e.profile.versions.last().map_or(0, |v| v.unix as usize), greet)
        };
        if !done {
            easy_start(&mut prefs);
            let found = crate::games::Places::here().look();
            if let Some(f) = found.first() {
                prefs.play(f.game);
                prefs.set_sens(f.sens);
            }
            lock(&shared).sens_found = found;
        }
        Self {
            shared,
            page: if greet { Page::Setup(STEPS) } else if done { Page::Curve } else { Page::Quick },
            draft: curve.clone(),
            base: curve,
            undo: vec![],
            redo: vec![],
            drag: None,
            flow: 0.0,
            menu_at: None,
            answers: prefs,
            with_windows: !done || windows::starts_with_windows(),
            want_pin: true,
            want_driver: !done,
            ready_at: None,
            pin_job: None,
            pin_asked: Instant::now(),
            pin: None,
            driver_needs: None,
            exam: None,
            findings: vec![],
            repair: None,
            repaired: None,
            fix_all: false,
            practice: None,
            message: None,
            show_wanted: true,
            quitting: false,
            ask_forget: false,
            told,
            tip: None,
            page_copy: None,
            clip_job: None,
            clip_curve: ClipCurve::ByDate,
            clip_note: None,
        }
    }

    fn say(&mut self, s: impl Into<String>) {
        self.message = Some((s.into(), Instant::now()));
    }

    fn edit(&mut self, next: Curve) {
        if next != self.draft {
            self.undo.push(std::mem::replace(&mut self.draft, next));
            self.redo.clear();
            if self.undo.len() > 100 {
                self.undo.remove(0);
            }
        }
    }

    fn changed(&self) -> bool {
        self.draft != self.base
    }

    fn apply(&mut self) {
        let next = self.changed().then(|| self.draft.clone());
        // Asking the driver can take a moment, so the window doesn't wait.
        let shared = self.shared.clone();
        std::thread::spawn(move || engine::apply(&shared, next));
        self.base = self.draft.clone();
        self.undo.clear();
        self.redo.clear();
        let off = matches!(lock(&self.shared).driver, DriverState::Off(Problem::Missing | Problem::Version(..)));
        self.say(if off { "Saved. It works in Practice now, and in games once the mouse driver is in." } else { "Applied. I'll keep learning from here." });
    }

    /// Follows changes the tuner made, unless there are edits in progress.
    fn follow(&mut self) {
        let (active, sending, news) = {
            let e = lock(&self.shared);
            let last = e.profile.versions.last();
            let news = last.filter(|v| v.unix as usize > self.told).map(|v| (v.unix as usize, v.origin, v.why.clone()));
            (e.profile.active.clone(), e.driver == DriverState::Sending, news)
        };
        if let Some((when, origin, why)) = news {
            self.told = when;
            if origin != Origin::ByHand {
                self.say(why);
            }
        }
        // Right after Apply the engine may not have the new curve yet.
        if active != self.base && !(sending && self.draft == self.base) {
            if !self.changed() && self.drag.is_none() {
                self.draft = active.clone();
            }
            self.base = active;
        }
    }

    fn menus(&mut self, ui: &mut Ui) {
        MenuBar::new().ui(ui, |ui| {
            ui.spacing_mut().button_padding = vec2(10.0, 4.0);
            ui.style_mut().visuals.widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
            ui.menu_button("File", |ui| {
                if ui.button("Open profile...").clicked() {
                    ui.close();
                    self.open_file();
                }
                if ui.button("Save profile as...").clicked() {
                    ui.close();
                    self.save_file();
                }
                if ui.button("Learn from gameplay clips").clicked() {
                    self.page = Page::Clips;
                    ui.close();
                }
                ui.separator();
                if ui.button("Exit").clicked() {
                    self.quitting = true;
                    ui.ctx().send_viewport_cmd(ViewportCommand::Close);
                }
            });
            ui.menu_button("Edit", |ui| {
                if ui.add_enabled(!self.undo.is_empty(), egui::Button::new("Undo").shortcut_text("Ctrl+Z")).clicked() {
                    self.step_back();
                    ui.close();
                }
                if ui.add_enabled(!self.redo.is_empty(), egui::Button::new("Redo").shortcut_text("Ctrl+Y")).clicked() {
                    self.step_forward();
                    ui.close();
                }
                ui.separator();
                if ui.button("Back to the curve I asked for").clicked() {
                    let c = lock(&self.shared).profile.wanted.clone();
                    self.edit(c);
                    ui.close();
                }
            });
            ui.menu_button("Options", |ui| {
                ui.set_min_width(230.0);
                self.options(ui);
            });
            ui.menu_button("Presets", |ui| {
                for p in Preset::ALL {
                    if ui.button(p.name()).on_hover_text(p.about()).clicked() {
                        self.edit(p.curve());
                        self.page = Page::Curve;
                        ui.close();
                    }
                }
            });
            ui.menu_button("Help", |ui| {
                if ui.button("How it works").clicked() {
                    self.page = Page::Help;
                    ui.close();
                }
                if ui.button("Doctor").clicked() {
                    self.see_doctor();
                    ui.close();
                }
                if ui.button("Get the Raw Accel driver").clicked() {
                    windows::open_page(driver::DOWNLOAD_PAGE);
                    ui.close();
                }
            });
        });
    }

    fn options(&mut self, ui: &mut Ui) {
        let mut prefs = lock(&self.shared).profile.prefs.clone();
        let before = prefs.clone();
        ui.menu_button("Tuning", |ui| {
            ui.radio_value(&mut prefs.mode, Mode::Auto, "Always on");
            ui.radio_value(&mut prefs.mode, Mode::Ask, "Ask me before each change");
            ui.radio_value(&mut prefs.mode, Mode::Off, "Off");
        });
        ui.menu_button("How far it can go", |ui| {
            for f in Freedom::ALL {
                let (name, about) = engine::describe(f);
                ui.radio_value(&mut prefs.freedom, f, name).on_hover_text(about);
            }
        });
        ui.menu_button("What to work on", |ui| {
            for (f, name) in FOCUSES {
                ui.radio_value(&mut prefs.focus, f, name);
            }
        });
        ui.menu_button("Mouse and game", |ui| {
            ui.set_min_width(250.0);
            mouse_and_game(ui, &mut prefs, &self.shared);
        });
        ui.separator();
        ui.checkbox(&mut prefs.learn_in_games, "Learn while I play");
        ui.add_enabled(prefs.learn_in_games, egui::Checkbox::new(&mut prefs.watch, "Watch my game to see hits and misses"))
            .on_hover_text("Reads the game's picture up to 60 times a second, on this PC only. Nothing is saved or sent.");
        ui.add_enabled(prefs.learn_in_games && prefs.watch, egui::Checkbox::new(&mut prefs.watch_strict, "Watch Call of Duty too"))
            .on_hover_text(COD_NOTE);
        ui.checkbox(&mut prefs.experiments, "Test small variations in Practice");
        ui.separator();
        ui.checkbox(&mut self.show_wanted, "Show the curve I asked for");
        ui.checkbox(&mut prefs.keep_running, "Keep learning when I close the window");
        ui.checkbox(&mut prefs.auto_update, "Update CurvePaw by itself")
            .on_hover_text("Looks at CurvePaw's GitHub page for a new version. Never during a game.");
        let mut on = windows::starts_with_windows();
        if ui.checkbox(&mut on, "Start with Windows").changed()
            && let Err(e) = windows::set_start_with_windows(on)
        {
            self.say(format!("Windows wouldn't change that: {e}"));
        }
        if ui.button("Pin to taskbar").clicked() {
            self.pin_to_taskbar();
            if self.pin == Some(Pin::ByHand) {
                self.say("Right-click CurvePaw on the taskbar and choose Pin to taskbar.");
            }
            ui.close();
        }
        ui.separator();
        if ui.button("Answer the questions again").clicked() {
            self.answers = prefs.clone();
            self.with_windows = windows::starts_with_windows();
            self.page = Page::Setup(0);
            ui.close();
        }
        if ui.button("Forget what you learned...").clicked() {
            self.ask_forget = true;
            ui.close();
        }
        if ui.button("Turn off and restore Raw Accel").clicked() {
            engine::give_back(&self.shared);
            ui.close();
        }
        if prefs != before {
            let mut e = lock(&self.shared);
            if prefs.mode != before.mode {
                e.suggestion = None;
            }
            if !prefs.experiments {
                e.profile.test = None;
            }
            e.set_prefs(prefs);
        }
    }

    fn step_back(&mut self) {
        if let Some(c) = self.undo.pop() {
            self.redo.push(std::mem::replace(&mut self.draft, c));
        }
    }
    fn step_forward(&mut self) {
        if let Some(c) = self.redo.pop() {
            self.undo.push(std::mem::replace(&mut self.draft, c));
        }
    }

    fn open_file(&mut self) {
        let Some(path) = rfd::FileDialog::new().add_filter("CurvePaw profile", &["json"]).pick_file() else { return };
        match engine::load_profile(&path) {
            Ok(p) => {
                {
                    let mut e = lock(&self.shared);
                    e.profile = p;
                    e.suggestion = None;
                }
                engine::send(&self.shared);
                self.follow();
                self.draft = self.base.clone();
                self.undo.clear();
                self.say("Profile opened.");
            }
            Err(e) => self.say(format!("That file isn't a CurvePaw profile ({e}).")),
        }
    }

    fn save_file(&mut self) {
        let Some(path) = rfd::FileDialog::new().add_filter("CurvePaw profile", &["json"]).set_file_name("my-aim.json").save_file() else { return };
        let copy = lock(&self.shared).profile.clone();
        let result = engine::save_profile(&copy, &path);
        match result {
            Ok(()) => self.say("Profile saved."),
            Err(e) => self.say(format!("Couldn't save it: {e}")),
        }
    }

    // The curve page.

    fn curve_page(&mut self, ui: &mut Ui) {
        let all = ui.max_rect();
        let plot = Rect::from_min_max(pos2(all.left() + 108.0, all.top() + 42.0), pos2(all.right() - 40.0, all.bottom() - 124.0));
        self.chart(ui, plot);

        self.tip_bar(ui, Rect::from_min_max(pos2(all.left() + 60.0, all.top() + 6.0), pos2(all.right() - 20.0, all.top() + 36.0)));

        let row = Rect::from_min_size(pos2(all.left() + 24.0, all.bottom() - 52.0), vec2(all.width() - 44.0, 36.0));
        let mut bar = ui.new_child(egui::UiBuilder::new().max_rect(row).layout(egui::Layout::left_to_right(egui::Align::Center)));
        let suggestion = lock(&self.shared).suggestion.clone();
        let fresh = self.changed();
        if (if fresh { main_button(&mut bar, "Apply") } else { button(&mut bar, "Apply", true) }).clicked() {
            self.apply();
        }
        if let Some(c) = suggestion.filter(|_| !self.changed()) {
            if main_button(&mut bar, "Use it").clicked() {
                engine::accept(&self.shared, c);
            }
            if button(&mut bar, "Skip", true).clicked() {
                let mut e = lock(&self.shared);
                e.suggestion = None;
                e.profile.skip();
            }
        } else {
            if (if fresh { button(&mut bar, "Practice", true) } else { main_button(&mut bar, "Practice") }).clicked() {
                self.practice = Some(Practice::new(self.shared.clone(), bar.ctx()));
            }
            if button(&mut bar, "My aim", true).clicked() {
                self.page = Page::Aim;
            }
        }
        if self.message.as_ref().is_some_and(|m| m.1.elapsed() > Duration::from_secs(6)) {
            self.message = None;
        }
        let offer = lock(&self.shared).suggestion.is_some() && !self.changed();
        let (text, color) = if let Some((m, _)) = self.message.as_ref().filter(|_| !offer) {
            (m.clone(), TEXT)
        } else if self.changed() {
            ("Press Apply to use your changes.".into(), YELLOW)
        } else {
            (lock(&self.shared).status(), DIM)
        };
        bar.add_space(2.0);
        let (awake, off) = {
            let e = lock(&self.shared);
            (e.learning(), matches!(e.driver, DriverState::Off(_)))
        };
        paw(&mut bar, if off { FAST } else { SLOW }, awake || !off);
        bar.add(egui::Label::new(RichText::new(text).color(color).size(12.5)).wrap());
    }

    /// What the mouse driver needs, if anything.
    fn driver_needs(&mut self) -> Driver {
        if !matches!(lock(&self.shared).driver, DriverState::Off(Problem::Missing | Problem::Version(..))) {
            return Driver::Ready;
        }
        match self.driver_needs {
            Some((t, d)) if t.elapsed() < Duration::from_secs(3) => d,
            _ => {
                let d = install::driver_state();
                self.driver_needs = Some((Instant::now(), d));
                d
            }
        }
    }

    fn start_repair(&mut self, fix: Fix) {
        if self.repair.is_some() {
            return;
        }
        if fix == Fix::Restart {
            // Windows may not leave time for the usual save.
            let saved = lock(&self.shared).save();
            if let Err(e) = saved {
                self.say(format!("Couldn't save first: {e}"));
                return;
            }
        }
        let (tx, done) = mpsc::channel();
        let step = Arc::new(Mutex::new(String::from("Working...")));
        let told = step.clone();
        std::thread::spawn(move || {
            let say = |s: &str| s.clone_into(&mut told.lock().unwrap_or_else(PoisonError::into_inner));
            tx.send(doctor::repair(fix, say)).ok();
        });
        self.repaired = None;
        self.repair = Some(Repair { fix, step, done });
    }

    /// Windows' question can be hidden or ignored, so it only holds things up
    /// for a short while.
    fn pin_first(&self) -> bool {
        self.pin == Some(Pin::Asking) && self.pin_asked.elapsed() < Duration::from_secs(20)
    }

    fn pin_to_taskbar(&mut self) {
        self.pin_job = install::ask_for_pin();
        self.pin_asked = Instant::now();
        self.pin = Some(if self.pin_job.is_some() { Pin::Asking } else { Pin::ByHand });
    }

    fn repair_step(&self) -> Option<String> {
        self.repair.as_ref().map(|r| r.step.lock().unwrap_or_else(PoisonError::into_inner).clone())
    }

    /// Collects what finished in the background.
    fn look_in(&mut self) {
        let result = self.repair.as_ref().and_then(|r| match r.done.try_recv() {
            Ok(x) => Some(x),
            Err(mpsc::TryRecvError::Disconnected) => Some(Err("That stopped unexpectedly. Try again.".into())),
            Err(mpsc::TryRecvError::Empty) => None,
        });
        if let (Some(result), Some(r)) = (result, &self.repair) {
            let fix = r.fix;
            self.repair = None;
            self.driver_needs = None;
            self.say(match &result {
                Ok(s) => (*s).to_owned(),
                Err(e) => e.clone(),
            });
            self.repaired = Some((fix, result));
            if self.page == Page::Doctor {
                self.see_doctor();
            }
        }
        if let Some(Ok(found)) = self.exam.as_ref().map(|e| e.try_recv()) {
            self.findings = found;
            self.exam = None;
            let next = self.findings.iter().filter(|f| f.health == Health::Bad).filter_map(|f| f.fix).find(|f| *f != Fix::Restart);
            if std::mem::take(&mut self.fix_all)
                && self.repaired.as_ref().is_some_and(|r| r.1.is_ok())
                && let Some(fix) = next.filter(|f| self.repaired.as_ref().is_none_or(|r| r.0 != *f))
            {
                self.start_repair(fix);
                self.fix_all = true;
            }
        }
        if let Some(job) = &self.pin_job {
            self.pin = Some(job.state());
            if self.pin != Some(Pin::Asking) {
                self.pin_job = None;
            }
        }
    }

    fn see_doctor(&mut self) {
        self.page = Page::Doctor;
        let dir = lock(&self.shared).dir().to_owned();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || tx.send(doctor::examine(&dir)).ok());
        self.exam = Some(rx);
    }

    /// The line above the chart while games can't feel the curve yet.
    fn driver_bar(&mut self, ui: &mut Ui, at: Rect) -> bool {
        let needs = self.driver_needs();
        let (text, label) = match needs {
            Driver::Ready => return false,
            Driver::Missing | Driver::Other if !install::is_x64() => return false,
            Driver::Missing | Driver::Other => ("Games can't feel your curve until the mouse driver is in.", "Set it up"),
            Driver::Restart => ("Restart your PC once, and games will feel your curve.", "Restart now"),
            Driver::Stuck => ("Windows isn't loading the mouse driver.", "Doctor"),
        };
        let mut bar = ui.new_child(egui::UiBuilder::new().max_rect(at).layout(egui::Layout::right_to_left(egui::Align::Center)));
        let step = self.repair_step();
        if step.is_none() && bar.button(label).clicked() {
            match needs {
                Driver::Restart => self.start_repair(Fix::Restart),
                Driver::Stuck => self.see_doctor(),
                _ => self.start_repair(Fix::Driver),
            }
        }
        bar.add(egui::Label::new(RichText::new(step.as_deref().unwrap_or(text)).color(YELLOW).size(13.5)).truncate());
        true
    }

    /// One line above the chart when a setup answer looks wrong for this person.
    fn tip_bar(&mut self, ui: &mut Ui, at: Rect) {
        if self.driver_bar(ui, at) {
            return;
        }
        if self.tip.as_ref().is_none_or(|t| t.0.elapsed() > Duration::from_secs(20)) {
            // Replaying every shot takes a moment, so not on every frame.
            let copy = lock(&self.shared).profile.clone();
            self.tip = Some((Instant::now(), copy.tip().map(|t| (t.about, t.title, t.why, t.fix))));
        }
        let Some((about, title, why, fix)) = self.tip.as_ref().and_then(|t| t.1.clone()) else { return };
        let mut bar = ui.new_child(egui::UiBuilder::new().max_rect(at).layout(egui::Layout::right_to_left(egui::Align::Center)));
        let no = bar.button("No thanks").clicked();
        let yes = fix.is_some_and(|f| bar.button(f).clicked());
        bar.add(egui::Label::new(RichText::new(title).color(YELLOW).size(13.5)).truncate()).on_hover_text(why);
        if yes || no {
            let mut e = lock(&self.shared);
            if yes {
                e.profile.take(about);
                if about == Advice::OwnCurve {
                    self.show_wanted = true;
                }
            } else {
                e.profile.decline(about);
            }
            e.touch();
            self.tip = None;
        }
    }

    fn chart(&mut self, ui: &mut Ui, plot: Rect) {
        let (speed, wanted, offered) = {
            let e = lock(&self.shared);
            (e.shown_speed, e.profile.wanted.clone(), e.suggestion.as_ref().map(|c| c.curve.clone()))
        };
        let pts = self.draft.points().to_vec();
        let top_y = pts.iter().map(|p| p.y).fold(0.0, f64::max);
        let (step_y, max_y) = if top_y <= 1.95 { (0.25, 2.0) } else if top_y <= 3.9 { (0.5, 4.0) } else { (1.0, 8.0) };
        let end = pts[pts.len() - 1].x;
        let (step_x, max_x) = if end <= 74.0 { (10.0, 76.3) } else if end <= 148.0 { (20.0, 152.0) } else { (50.0, 410.0) };
        let sx = plot.width() as f64 / max_x;
        let sy = plot.height() as f64 / max_y;
        let at = |x: f64, y: f64| pos2(plot.left() + (x * sx) as f32, plot.bottom() - (y * sy) as f32);

        let bg = ui.interact(plot.expand(12.0), ui.scope_id().with("chart"), Sense::click_and_drag());
        let p = ui.painter().clone();
        let grid = Stroke::new(1.0, GRID);

        // Speed as color: 0 at a standstill, 1 at a hard flick (80 cm/s).
        let hard = 80.0 * lock(&self.shared).profile.prefs.dpi / 2540.0;
        let shade = move |x: f64| heat((x / hard).powf(0.75) as f32);
        let line = |c: &Curve, to: f64| -> Vec<Pos2> { (0..=400).map(|i| to * f64::from(i) / 400.0).map(|x| at(x, c.eval(x))).collect() };

        let n = (max_y / step_y).round() as i32;
        for i in 0..=n {
            let y = f64::from(i) * step_y;
            let a = at(0.0, y);
            p.line_segment([pos2(plot.left() - 10.0, a.y), pos2(plot.right(), a.y)], if i == 0 { Stroke::new(1.5, AXIS) } else { grid });
            p.text(pos2(plot.left() - 18.0, a.y), Align2::RIGHT_CENTER, format!("{y:.2}"), chart(14.0), DIM);
        }
        let mut x = 0.0;
        while x < max_x {
            let a = at(x, 0.0);
            p.line_segment([pos2(a.x, plot.top()), pos2(a.x, plot.bottom() + 8.0)], if x == 0.0 { Stroke::new(1.5, AXIS) } else { grid });
            p.text(pos2(a.x, plot.bottom() + 20.0), Align2::CENTER_CENTER, format!("{x:.0}"), chart(14.0), DIM);
            x += step_x;
        }
        p.text(pos2(plot.center().x, plot.bottom() + 42.0), Align2::CENTER_CENTER, "Dots per millisecond", chart(14.0), TEXT);
        let g = p.layout_no_wrap("Sensitivity".into(), chart(14.0), TEXT);
        let spot = pos2(plot.left() - 84.0, plot.center().y + g.size().x / 2.0);
        p.add(egui::epaint::TextShape::new(spot, g, TEXT).with_angle(-std::f32::consts::FRAC_PI_2));

        let lit = |to: f64| -> Vec<(Pos2, Color32)> { (0..=120).map(|i| to * f64::from(i) / 120.0).map(|x| (at(x, self.draft.eval(x)), shade(x))).collect() };
        glow_under(&p, &lit(end), plot.bottom(), 0.10);
        let now = speed.min(end);
        if now > 0.05 {
            glow_under(&p, &lit(now), plot.bottom(), 0.55);
        }
        let moved = (0..40).any(|i| {
            let x = end * f64::from(i) / 40.0;
            (wanted.eval(x) / self.draft.eval(x) - 1.0).abs() > 0.01
        });
        if self.show_wanted && moved {
            p.extend(Shape::dotted_line(&line(&wanted, end), DIM, 6.0, 1.1));
            p.text(pos2(plot.right(), plot.bottom() + 42.0), Align2::RIGHT_CENTER, "Dotted: the curve you asked for", FontId::proportional(12.0), DIM);
        }
        if let Some(c) = offered.filter(|_| !self.changed()) {
            p.extend(Shape::dotted_line(&line(&c, end), GREEN, 8.0, 1.8));
            p.text(pos2(plot.right(), plot.bottom() + 58.0), Align2::RIGHT_CENTER, "Green: what I suggest", FontId::proportional(12.0), GREEN);
        }
        let posts: Vec<Pos2> = pts.iter().map(|q| at(q.x, q.y)).collect();
        p.extend(Shape::dashed_line(&posts, Stroke::new(1.0, fade(DIM, 0.6)), 5.0, 4.0));
        beam(&p, &line(&self.draft, end), 2.6, move |u| shade(f64::from(u) * end));

        // Sparks of light run along the line, quicker while the hand is moving.
        if lively() {
            let dt = ui.input(|i| i.stable_dt).min(0.1);
            self.flow = (self.flow + dt * (0.05 + (speed / hard).min(1.5) as f32 * 0.5)).fract();
            for k in 0..7 {
                let u = (self.flow + k as f32 / 7.0).fract();
                let x = end * f64::from(u);
                let edge = (u.min(1.0 - u) * 12.0).min(1.0);
                p.circle_filled(at(x, self.draft.eval(x)), 2.2, fade(Color32::WHITE, 0.8 * edge));
            }
        }
        let mouse = bg.hover_pos();
        let near = mouse.and_then(|m| {
            (0..posts.len()).filter(|i| posts[*i].distance(m) < 11.0).min_by(|a, b| posts[*a].distance(m).total_cmp(&posts[*b].distance(m)))
        });
        for (i, q) in posts.iter().enumerate() {
            let hot = self.drag == Some(i) || (self.drag.is_none() && near == Some(i));
            let ink = shade(pts[i].x);
            let r = if hot { 6.5 } else { 5.0 };
            if hot {
                orb(&p, *q, r, ink);
            }
            let edge = Stroke::new(2.0, if hot { Color32::WHITE } else { ink });
            if i == 0 || i == posts.len() - 1 || pts[i].kind == Kind::Bend {
                p.circle(*q, r, BG, edge);
            } else {
                let r = r + 1.2;
                p.add(Shape::convex_polygon(vec![*q + vec2(0.0, -r), *q + vec2(r, 0.0), *q + vec2(0.0, r), *q + vec2(-r, 0.0)], BG, edge));
            }
        }
        // Where the hand is on the curve right now.
        if now > 0.05 {
            orb(&p, at(now, self.draft.eval(now)), 5.5, shade(now));
        }
        // A dial in the corner, clear of the line and its points.
        if self.drag.is_none() {
            let corner = plot.right_bottom() - vec2(14.0, 12.0);
            let ink = if now > 0.05 { shade(now) } else { fade(DIM, 0.7) };
            p.text(corner, Align2::RIGHT_BOTTOM, format!("{:.2}x", self.draft.eval(now)), chart(38.0), ink);
            p.text(corner - vec2(0.0, 44.0), Align2::RIGHT_BOTTOM, "Right now", FontId::proportional(12.5), DIM);
        }

        // Dragging.
        if bg.drag_started()
            && let Some(m) = ui.input(|i| i.pointer.press_origin())
        {
            self.drag = (0..posts.len()).filter(|i| posts[*i].distance(m) < 13.0).min_by(|a, b| posts[*a].distance(m).total_cmp(&posts[*b].distance(m)));
            if self.drag.is_some() {
                self.undo.push(self.draft.clone());
                self.redo.clear();
            }
        }
        if let (Some(i), Some(m)) = (self.drag, ui.input(|i| i.pointer.latest_pos())) {
            let (x, y) = ((m.x - plot.left()) as f64 / sx, (plot.bottom() - m.y) as f64 / sy);
            self.draft.move_point(i, x, y.min(max_y));
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
        } else if near.is_some() {
            ui.ctx().set_cursor_icon(CursorIcon::Grab);
        }
        if !ui.input(|i| i.pointer.primary_down()) && self.drag.take().is_some() && self.undo.last() == Some(&self.draft) {
            self.undo.pop();
        }
        if bg.double_clicked() && near.is_none()
            && let Some(m) = mouse
        {
            let mut c = self.draft.clone();
            c.add_point((m.x - plot.left()) as f64 / sx, (plot.bottom() - m.y) as f64 / sy);
            self.edit(c);
        }
        if bg.secondary_clicked() {
            self.menu_at = near;
        }
        bg.context_menu(|ui| {
            let c = self.draft.clone();
            let Some(i) = self.menu_at.filter(|i| c.can_remove(*i)) else {
                ui.label("Double-click to add a point.");
                return;
            };
            let bend = c.points()[i].kind == Kind::Bend;
            if ui.button(if bend { "Make the line pass through it" } else { "Make the line bend toward it" }).clicked() {
                let mut c = c.clone();
                c.toggle_kind(i);
                self.edit(c);
                ui.close();
            }
            if ui.button("Remove point").clicked() {
                let mut c = c.clone();
                c.remove_point(i);
                self.edit(c);
                ui.close();
            }
        });
        if let Some(i) = self.drag.or(near) {
            let q = self.draft.points()[i];
            let s = format!("{:.1} dots/ms, {:.3}x", q.x, q.y);
            let a = at(q.x, q.y);
            let side = if a.x > plot.center().x { Align2::RIGHT_BOTTOM } else { Align2::LEFT_BOTTOM };
            p.text(a + vec2(0.0, -11.0), side, s, FontId::proportional(12.5), TEXT);
        }
    }

    // Setup questions.

    /// All most people ever see of setup: three things to check, one button.
    fn quick(&mut self, ui: &mut Ui) {
        let driver = matches!(self.driver_needs(), Driver::Missing | Driver::Other) && install::is_x64();
        let told = lock(&self.shared).mouse.is_some();
        title(ui, "Let's set up your aim");
        note(ui, "I filled in what I could find. Fix anything that's wrong.");
        ui.add_space(12.0);
        mouse_and_game(ui, &mut self.answers, &self.shared);
        ui.add_space(4.0);
        if !told {
            note(ui, "Don't know your DPI? Leave it. You can change it later under Options, Mouse and game.");
        }
        ui.add_space(12.0);
        ui.checkbox(&mut self.answers.watch, "Watch my games to see which shots hit");
        note(ui, "Optional. It helps a little, but some anti-cheats look for programs that read the screen. Without it, I learn from your mouse.");
        ui.add_space(14.0);
        section(ui, "What happens next");
        ui.label("Your mouse starts out close to how it feels now. Then it changes in tiny steps, as I learn how you aim.");
        ui.label(if driver {
            "Windows asks for permission once, for the free mouse driver from Raw Accel. Choose Yes. Then your PC needs one restart."
        } else {
            "It starts with Windows and runs by itself."
        });

        let all = ui.max_rect();
        let row = Rect::from_min_size(pos2(all.left(), all.bottom() - 38.0), vec2(all.width(), 38.0));
        let mut bar = ui.new_child(egui::UiBuilder::new().max_rect(row).layout(egui::Layout::left_to_right(egui::Align::Center)));
        if main_button(&mut bar, "Set it up").clicked() {
            // One thing less to answer. The desktop and Start menu have it already.
            self.want_pin = false;
            self.finish_setup();
            self.page = Page::Setup(STEPS);
        }
        if button(&mut bar, "Choose everything myself", true).clicked() {
            self.page = Page::Setup(0);
        }
    }

    fn setup(&mut self, ui: &mut Ui, step: usize) {
        if step >= STEPS {
            return self.ready(ui);
        }
        let again = lock(&self.shared).profile.setup_done;
        let no_driver = matches!(self.driver_needs(), Driver::Missing | Driver::Other) && install::is_x64();
        let a = &mut self.answers;
        ui.label(RichText::new(format!("Question {} of {STEPS}", step + 1)).color(DIM));
        match step {
            0 => {
                title(ui, "What do you play, and at what settings?");
                note(ui, "Practice uses this to turn at the same speed as your game.");
                ui.add_space(8.0);
                mouse_and_game(ui, a, &self.shared);
                if a.game == Game::Other {
                    note(ui, "For other games, change the number until a turn in Practice feels like your game.");
                }
            }
            1 => {
                title(ui, "What do you want to get better at?");
                note(ui, "Practice leans toward this. You can change it any time.");
                ui.add_space(8.0);
                for ((f, t), s) in FOCUSES.into_iter().zip([
                    "Tiny corrections, holding angles, headshots.",
                    "Staying on someone who is strafing.",
                    "Snapping to targets that are far apart.",
                    "An even mix, leaning toward your weakest skill.",
                ]) {
                    if choice(ui, a.focus == f, t, s) {
                        a.focus = f;
                    }
                }
            }
            2 => {
                title(ui, "What should your curve look like?");
                note(ui, "Pick the closest. You can drag every point later.");
                ui.add_space(8.0);
                for s in Preset::ALL {
                    if shape_card(ui, a.shape == s, s) {
                        a.shape = s;
                        let c = s.curve();
                        (a.slow, a.fast) = (c.eval(0.0), c.eval(1e3));
                    }
                }
            }
            3 => {
                title(ui, "How fast should it be?");
                note(ui, "1.00 is your normal speed. 0.50 is half of it.");
                ui.add_space(8.0);
                egui::Grid::new("speed").num_columns(2).spacing(vec2(18.0, 12.0)).show(ui, |ui| {
                    ui.spacing_mut().slider_width = 300.0;
                    ui.label("Small, slow moves");
                    ui.add(egui::Slider::new(&mut a.slow, 0.2..=3.0).fixed_decimals(2));
                    ui.end_row();
                    ui.label("Fast turns");
                    ui.add(egui::Slider::new(&mut a.fast, 0.2..=3.0).fixed_decimals(2));
                    ui.end_row();
                });
                ui.add_space(10.0);
                let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 200.0), Sense::hover());
                frame(ui, rect, false, 0.0);
                sketch(ui, rect.shrink2(vec2(24.0, 18.0)), &a.shape.shaped(a.slow, a.fast), a.slow.max(a.fast).max(1.0) * 1.1);
            }
            4 => {
                title(ui, "Can I watch your games?");
                note(ui, "That's how I know whether you hit or missed, and by how much.");
                ui.add_space(8.0);
                if choice(ui, a.watch, "Yes, watch while I play", "I follow how your view turns, and after each shot I look around your crosshair.") {
                    (a.watch, a.learn_in_games) = (true, true);
                }
                if choice(ui, !a.watch, "No, only the mouse", "I still learn in games, but I have to guess which shots hit.") {
                    a.watch = false;
                }
                ui.add_space(8.0);
                for s in [
                    "Only while a game fills the screen and has your mouse, up to 60 pictures a second.",
                    "Each picture is measured on this PC and thrown away in under a second. None are saved or sent.",
                    "It never touches the game, draws over it, points at anyone, moves your mouse or shoots.",
                    "In Call of Duty I only use the mouse, because its anti-cheat looks for programs that read the screen. Options can change that.",
                ] {
                    note(ui, s);
                }
            }
            _ => {
                title(ui, "How much can it change on its own?");
                note(ui, "It learns from your shots and changes the curve in small steps, between fights.");
                ui.add_space(6.0);
                for f in Freedom::ALL {
                    let (t, s) = engine::describe(f);
                    if choice(ui, a.freedom == f, t, s) {
                        a.freedom = f;
                    }
                }
                ui.add_space(4.0);
                let mut ask = a.mode == Mode::Ask;
                if ui.checkbox(&mut ask, "Ask me before each change").changed() {
                    a.mode = if ask { Mode::Ask } else { Mode::Auto };
                }
                ui.checkbox(&mut self.with_windows, "Start with Windows, so the curve is always on");
                if !again {
                    ui.checkbox(&mut self.want_pin, "Pin it to my taskbar");
                }
                if no_driver {
                    ui.checkbox(&mut self.want_driver, "Install the Raw Accel mouse driver, so games feel the curve")
                        .on_hover_text("Free and signed. It comes from Raw Accel's own page. Windows asks for permission, then your PC needs one restart.");
                }
            }
        }
        let all = ui.max_rect();
        let row = Rect::from_min_size(pos2(all.left(), all.bottom() - 38.0), vec2(all.width(), 38.0));
        let mut bar = ui.new_child(egui::UiBuilder::new().max_rect(row).layout(egui::Layout::left_to_right(egui::Align::Center)));
        if (step > 0 || !again) && button(&mut bar, "Back", true).clicked() {
            self.page = if step > 0 { Page::Setup(step - 1) } else { Page::Quick };
        }
        if again && button(&mut bar, "Cancel", true).clicked() {
            self.page = Page::Curve;
            return;
        }
        if step + 1 < STEPS {
            if main_button(&mut bar, "Next").clicked() {
                self.page = Page::Setup(step + 1);
            }
        } else if !again {
            if main_button(&mut bar, "Finish").clicked() {
                self.finish_setup();
                self.page = Page::Setup(STEPS);
                if self.want_pin {
                    self.pin_to_taskbar();
                }
            }
        } else if main_button(&mut bar, "Start practice").clicked() {
            self.finish_setup();
            self.practice = Some(Practice::new(self.shared.clone(), bar.ctx()));
        } else if button(&mut bar, "Skip practice", true).clicked() {
            self.finish_setup();
        }
    }

    /// Shown once, after the questions: the last things that need Windows.
    fn ready(&mut self, ui: &mut Ui) {
        // One question from Windows at a time.
        if self.want_driver && !self.pin_first() && self.repair.is_none() {
            self.want_driver = false;
            if matches!(self.driver_needs(), Driver::Missing | Driver::Other) && install::is_x64() {
                self.start_repair(Fix::Driver);
            }
        }
        // The second half of a double click on the last page isn't meant for
        // the button that is now in the same place.
        let settled = self.ready_at.get_or_insert_with(Instant::now).elapsed() > Duration::from_millis(800);
        let needs = self.driver_needs();
        title(ui, match needs {
            _ if self.repair.is_some() || self.pin_first() => "Getting ready...",
            Driver::Ready => "You're set",
            _ => "Almost there",
        });
        ui.add_space(8.0);
        let line = |ui: &mut Ui, done: bool, what: &str, more: &str| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(if done { "Done" } else { "Next" }).font(bold(12.5)).color(if done { GREEN } else { YELLOW }));
                ui.label(RichText::new(what).strong());
            });
            if !more.is_empty() {
                ui.indent("more", |ui| note(ui, more));
            }
            ui.add_space(8.0);
        };
        line(ui, true, "Your curve is made", "Practice uses it already.");
        match self.pin {
            Some(Pin::Asking) => line(ui, false, "Pin to taskbar", "Windows is asking. Choose Yes. If you don't see it, right-click CurvePaw on the taskbar and choose Pin to taskbar."),
            Some(Pin::Done) => line(ui, true, "Pinned to your taskbar", ""),
            Some(Pin::Declined) => line(ui, false, "Not pinned", "To pin it later, right-click CurvePaw on the taskbar and choose Pin to taskbar."),
            Some(Pin::ByHand) => line(ui, false, "Pin to taskbar", "Windows only lets you do this one: right-click CurvePaw on the taskbar and choose Pin to taskbar."),
            None => {}
        }
        if let Some(step) = self.repair_step() {
            line(ui, false, "Mouse driver", &step);
        } else {
            match (needs, &self.repaired) {
                (Driver::Ready, _) => line(ui, true, "Games can feel your curve", if self.with_windows { "From now on it runs by itself and starts with Windows. You can close this window and play." } else { "You can close this window and play. It keeps running until you restart your PC." }),
                (Driver::Restart, _) => line(ui, false, "Restart your PC once", "The mouse driver is in. After the restart, games feel your curve and CurvePaw starts by itself. Save your work first."),
                (_, Some((Fix::Driver, Err(why)))) => line(ui, false, "The mouse driver isn't in yet", why),
                (Driver::Stuck, _) => line(ui, false, "Windows isn't loading the mouse driver", "Restart once more with Restart, not Shut down. If you see this again, press Install the driver. A security program may be blocking it."),
                _ if !install::is_x64() => line(ui, false, "Games can't feel the curve on this PC", "It has an ARM processor, and Raw Accel's driver download doesn't support that. Practice works."),
                _ => line(ui, false, "The mouse driver isn't in yet", "Until it is, the curve only works in Practice."),
            }
        }
        let all = ui.max_rect();
        let row = Rect::from_min_size(pos2(all.left(), all.bottom() - 38.0), vec2(all.width(), 38.0));
        let mut bar = ui.new_child(egui::UiBuilder::new().max_rect(row).layout(egui::Layout::left_to_right(egui::Align::Center)));
        let busy = self.repair.is_some();
        let practice = if needs == Driver::Ready { "Start practice" } else { "Try practice" };
        if matches!(needs, Driver::Restart | Driver::Stuck) && !busy && main_button(&mut bar, "Restart now").clicked() && settled {
            self.start_repair(Fix::Restart);
        }
        if !busy && install::is_x64() {
            let asked = match needs {
                Driver::Missing | Driver::Other => main_button(&mut bar, "Install the driver").clicked(),
                Driver::Stuck => button(&mut bar, "Install the driver", true).clicked(),
                _ => false,
            };
            if asked && settled {
                self.start_repair(Fix::Driver);
            }
        }
        if (if needs == Driver::Ready { main_button(&mut bar, practice) } else { button(&mut bar, practice, !busy) }).clicked() && settled {
            self.page = Page::Curve;
            self.practice = Some(Practice::new(self.shared.clone(), bar.ctx()));
        }
        if button(&mut bar, "See my curve", true).clicked() {
            self.page = Page::Curve;
        }
    }

    fn finish_setup(&mut self) {
        let a = self.answers.clone();
        let later = self.driver_needs() != Driver::Ready && install::is_x64();
        let curve = a.shape.shaped(a.slow, a.fast);
        let same = {
            let mut e = lock(&self.shared);
            let was = &e.profile.prefs;
            let same = e.profile.setup_done && (was.shape, was.slow, was.fast) == (a.shape, a.slow, a.fast);
            e.set_prefs(a);
            e.profile.greet = later && !e.profile.setup_done;
            e.profile.setup_done = true;
            same
        };
        if let Err(e) = windows::set_start_with_windows(self.with_windows) {
            self.say(format!("Couldn't set it to start with Windows: {e}"));
        }
        // Going through the questions again without touching the curve ones keeps
        // everything that was tuned.
        if same {
            engine::send(&self.shared);
        } else {
            engine::set_curve(&self.shared, curve, "The curve you asked for.");
        }
        self.follow();
        self.draft = self.base.clone();
        self.undo.clear();
        self.page = Page::Curve;
    }

    // Other pages.

    fn aim(&mut self, ui: &mut Ui) {
        let copy = match &self.page_copy {
            Some((t, p)) if t.elapsed() < Duration::from_secs(1) => p.clone(),
            _ => {
                let p = Arc::new(lock(&self.shared).profile.clone());
                self.page_copy = Some((Instant::now(), p.clone()));
                p
            }
        };
        let p = &*copy;
        match p.style() {
            Some((name, notes)) => {
                title(ui, &name);
                note(ui, notes);
            }
            None => {
                title(ui, "Getting to know your aim");
                note(ui, format!("{} of 60 moves so far. One round of Practice is enough to start.", p.habits.strokes));
            }
        }
        if let Some(t) = p.tip() {
            section(ui, &t.title);
            ui.label(t.why);
        }
        section(ui, "Aim you already have");
        hidden_rows(ui, &p.potential);
        section(ui, "Aim check");
        if self.check_rows(ui, &p.potential) {
            self.practice = Some(Practice::check(self.shared.clone(), ui.ctx()));
        }
        let r = &p.rewards;
        if r.rounds > 0 {
            section(ui, "Your bests");
            let mut v = vec![format!("{} points in all", r.points), format!("best round {}", r.best_round), format!("{} hits in a row", r.best_streak)];
            if r.best_hold > 0.0 {
                v.push(format!("{:.1} s on a moving target", r.best_hold));
            }
            if r.best_pace > 0.0 {
                v.push(format!("{:.2} s a target", r.best_pace));
            }
            ui.label(v.join(", "));
            ui.label(format!("{} shots landed in one move. {} in a row practicing.", r.clean, if r.days == 1 { "1 day".into() } else { format!("{} days", r.days) }));
        }
        if r.game_hits + r.game_misses > 0 {
            section(ui, "In your games");
            let all = r.game_hits + r.game_misses;
            ui.label(format!("I could tell how {all} shots went: {:.0}% hit.", f64::from(r.game_hits) / f64::from(all) * 100.0));
            if let Some(rate) = p.versions.last().and_then(|v| v.hit_rate()) {
                ui.label(format!("On the curve you use now: {:.0}%.", rate * 100.0));
            }
        }
        section(ui, "Skills");
        for ((name, s), color) in SKILLS.iter().zip(&p.skills.list).zip([SLOW, YELLOW, FAST, GREEN]) {
            skill_row(ui, name, s, color);
        }
        note(ui, "Aiming skills count landings within 10% of the distance. Tracking counts time on target. Both use your last 50 tries in Practice.");

        section(ui, "Your best shots");
        match p.skills.best_shots() {
            Some(b) => {
                ui.label(format!("Your quickest {} of {} shots:", b.count, b.of));
                for n in b.notes {
                    ui.label(n);
                }
            }
            None => note(ui, "Shows up after 60 shots."),
        }

        section(ui, "Where your strokes land");
        for z in Zone::ALL {
            if let Some((long, short, n)) = p.long_short(z) {
                ui.label(format!("{}: {:.0}% on the mark, {:.0}% short, {:.0}% past ({n} strokes)", z.name(), (1.0 - long - short) * 100.0, short * 100.0, long * 100.0));
            }
        }
        if p.memory.is_empty() {
            note(ui, "Nothing measured yet.");
        }

        section(ui, "How fast you move");
        speed_bars(ui, &p.habits);
        let h = &p.habits;
        if h.flick_cm > 0.0 {
            ui.label(format!("A usual flick is {:.1} cm of mouse movement, peaking at {:.0} cm/s.", h.flick_cm, h.flick_peak));
        }
        if h.strokes_per_click > 0.0 {
            ui.label(format!("You use {:.1} strokes per shot.", h.strokes_per_click));
        }
        if h.wobble > 0.0 {
            ui.label(format!("Your slow moves travel {:.0}% further than a straight line.", h.wobble * 100.0));
        }
        if p.trials_run > 0 {
            section(ui, "Experiments");
            ui.label(format!("Tested {} variations of your curve and kept {}.", p.trials_run, p.trials_kept));
            if !p.last_test.is_empty() {
                ui.label(&p.last_test);
            }
        }
    }

    /// True when a check was asked for.
    fn check_rows(&self, ui: &mut Ui, p: &Potential) -> bool {
        note(ui, "A minute of targets that never change, so you can tell real improvement from luck. Once or twice a week is plenty.");
        ui.add_space(4.0);
        let start = button(ui, "Start aim check", true).clicked();
        ui.add_space(4.0);
        for c in p.checks.iter().rev().take(5) {
            let [a, b, w] = c.seconds;
            let when = ago(crate::tuner::unix_now().saturating_sub(c.unix));
            ui.label(format!("{when}: small {a:.2} s, medium {b:.2} s, wide {w:.2} s, {:.0}% first click, {:.0}% tracking", c.first * 100.0, c.track * 100.0));
        }
        if let Some(g) = p.progress() {
            ui.label(RichText::new(g.words()).color(if g.real() && g.quicker > 0.0 { GREEN } else { TEXT }));
        }
        start
    }

    fn history(&mut self, ui: &mut Ui) {
        title(ui, "Changes");
        note(ui, "Newest first. Going back keeps everything it learned.");
        ui.add_space(6.0);
        let list: Vec<_> = {
            let e = lock(&self.shared);
            e.profile.versions.iter().rev().map(|v| (v.curve.clone(), v.why.clone(), v.unix, v.strokes())).collect()
        };
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        for (i, (curve, why, unix, strokes)) in list.into_iter().enumerate() {
            let width = ui.available_width();
            let (rect, _) = ui.allocate_exact_size(vec2(width, 62.0), Sense::hover());
            frame(ui, rect, i == 0, 0.0);
            let thumb = Rect::from_min_size(rect.min + vec2(10.0, 9.0), vec2(80.0, 44.0));
            sketch(ui, thumb, &curve, 2.0);
            let words = Rect::from_min_max(pos2(thumb.right() + 14.0, rect.top() + 8.0), pos2(rect.right() - 112.0, rect.bottom() - 4.0));
            let mut col = ui.new_child(egui::UiBuilder::new().max_rect(words));
            col.spacing_mut().item_spacing.y = 2.0;
            col.label(why);
            col.label(RichText::new(format!("{}, {strokes:.0} shots measured", ago(now.saturating_sub(unix)))).color(DIM).size(12.0));
            let spot = Rect::from_min_max(pos2(rect.right() - 104.0, rect.top() + 13.0), pos2(rect.right() - 8.0, rect.bottom()));
            let mut side = ui.new_child(egui::UiBuilder::new().max_rect(spot).id_salt(i));
            if i == 0 {
                side.label(RichText::new("In use").color(YELLOW));
            } else if button(&mut side, "Go back", true).clicked() {
                engine::go_back(&self.shared, curve);
                self.follow();
                self.draft = self.base.clone();
                self.page = Page::Curve;
            }
        }
    }

    fn clips(&mut self, ui: &mut Ui) {
        title(ui, "Learn from gameplay clips");
        note(ui, "I follow how the view turns, frame by frame, and pull out every flick and correction. Use H.264 MP4 clips at 60 fps or more, up to 10 minutes each.");
        section(ui, "Your clips");
        ui.label("Which curve was on when you recorded it?");
        ui.horizontal(|ui| {
            ui.radio_value(&mut self.clip_curve, ClipCurve::ByDate, "Work it out")
                .on_hover_text("Uses the file's date to find the curve you had then. None if it's from before CurvePaw.");
            ui.radio_value(&mut self.clip_curve, ClipCurve::Asked, "The one I asked for");
            ui.radio_value(&mut self.clip_curve, ClipCurve::InUse, "The one in use now");
            ui.radio_value(&mut self.clip_curve, ClipCurve::None, "None");
        });
        let free = self.clip_job.is_none();
        if button(ui, "Add my clip", free).clicked() && free {
            self.read_clip(true);
        }
        section(ui, "Someone to learn from");
        note(ui, "Add a clip of a player you like. It never changes your curve. It shows what they do that you don't.");
        if button(ui, "Add their clip", free).clicked() && free {
            self.read_clip(false);
        }
        ui.add_space(8.0);
        let mut stop = false;
        if let Some(job) = &self.clip_job {
            ui.horizontal(|ui| {
                ui.add(egui::ProgressBar::new(job.progress.load(Relaxed) as f32 / 1000.0).desired_width(220.0).fill(SLOW));
                ui.label(format!("Reading {}", job.name));
                stop = ui.button("Stop").clicked();
            });
        } else if let Some((s, c)) = &self.clip_note {
            ui.label(RichText::new(s).color(*c));
        }
        if stop {
            self.clip_job = None;
        }
        let clips = lock(&self.shared).profile.clips.clone();
        if clips.is_empty() {
            return;
        }
        if let Some(tips) = video::compare(&clips) {
            section(ui, "You and them");
            tips.iter().for_each(|t| drop(ui.label(t)));
        }
        section(ui, "Clips so far");
        for c in clips.iter().rev() {
            let who = if c.mine { "You" } else { "Them" };
            ui.horizontal(|ui| {
                ui.label(format!("{who}: {} ({} flicks)", c.name, c.flicks));
                if ui.small_button("Remove").on_hover_text("Also forgets what this clip taught me.").clicked() {
                    let mut e = lock(&self.shared);
                    e.profile.remove_clip(&c.name);
                    e.touch();
                }
            });
            if c.flicks > 0 {
                note(ui, format!("{:.0} ms to settle, {:.1} strokes a flick, first move covers {:.0}%, peak turn {:.0} degrees a second", c.ms, c.strokes, c.first * 100.0, c.peak));
            }
        }
    }

    fn read_clip(&mut self, mine: bool) {
        let Some(path) = rfd::FileDialog::new().add_filter("MP4 video", &["mp4", "m4v", "mov"]).pick_file() else { return };
        let name = path.file_name().map_or("clip".into(), |n| n.to_string_lossy().into_owned());
        let setup = {
            let p = &lock(&self.shared).profile;
            let curve = match self.clip_curve {
                _ if !mine => Curve::flat(1.0),
                ClipCurve::ByDate => {
                    let made = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
                    let made = made.and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
                    p.versions.iter().rev().find(|v| v.unix <= made).map_or_else(|| Curve::flat(1.0), |v| v.curve.clone())
                }
                ClipCurve::Asked => p.wanted.clone(),
                ClipCurve::InUse => p.active.clone(),
                ClipCurve::None => Curve::flat(1.0),
            };
            video::Setup { curve, degrees_per_count: p.prefs.degrees_per_count(), fov: p.prefs.game.fov(), dpi: p.prefs.dpi, mine }
        };
        let (progress, stop) = (Arc::new(AtomicU32::new(0)), Arc::new(AtomicBool::new(false)));
        let (tell, done) = mpsc::channel();
        let (p, s, n) = (progress.clone(), stop.clone(), name.clone());
        std::thread::spawn(move || {
            let found = video::turns(&path, setup.fov, &p, &s).map(|t| video::read_aim(&t, &setup, n));
            tell.send(found).ok();
        });
        self.clip_note = None;
        self.clip_job = Some(ClipJob { name, progress, stop, done });
    }

    fn clip_finished(&mut self) {
        let Some(job) = &self.clip_job else { return };
        let result = match job.done.try_recv() {
            Ok(r) => r,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => Err("Something went wrong reading that clip.".into()),
        };
        self.clip_job = None;
        self.clip_note = Some(match result {
            Ok(f) if f.clip.flicks == 0 => ("I didn't find any flicks in that clip.".into(), DIM),
            Ok(f) => {
                let s = if f.clip.mine {
                    format!("Found {} flicks and learned from {} strokes.", f.clip.flicks, f.evidence.len())
                } else {
                    format!("Found {} flicks to compare with.", f.clip.flicks)
                };
                let mut e = lock(&self.shared);
                e.profile.learn_from_clip(f);
                e.touch();
                (s, GREEN)
            }
            Err(e) => (e, YELLOW),
        });
    }

    fn doctor(&mut self, ui: &mut Ui) {
        title(ui, "Doctor");
        ui.add_space(6.0);
        if self.exam.is_some() && self.findings.is_empty() {
            note(ui, "Looking at everything...");
        }
        let step = self.repair_step();
        if let Some(s) = &step {
            ui.label(RichText::new(s).color(YELLOW));
        } else if let Some((_, Err(why))) = &self.repaired {
            ui.label(RichText::new(why).color(YELLOW));
        }
        let mut wanted = None;
        let mut found = std::mem::take(&mut self.findings);
        // What needs doing comes first.
        found.sort_by_key(|f| match f.health {
            Health::Bad => 0,
            Health::Note => 1,
            Health::Good => 2,
        });
        for f in &found {
            let (mark, color) = match f.health {
                Health::Good => ("OK", GREEN),
                Health::Note => ("Note", DIM),
                Health::Bad => ("Fix", YELLOW),
            };
            ui.horizontal(|ui| {
                ui.label(RichText::new(mark).font(bold(12.5)).color(color));
                ui.label(RichText::new(&f.what).strong());
                if let Some(fix) = f.fix
                    && ui.add_enabled(step.is_none(), egui::Button::new(fix.name())).clicked()
                {
                    wanted = Some(fix);
                }
            });
            if !f.detail.is_empty() {
                ui.indent("fix", |ui| note(ui, &f.detail));
            }
            ui.add_space(4.0);
        }
        self.findings = found;
        if let Some(fix) = wanted {
            self.start_repair(fix);
        }
        let (state, in_game) = {
            let e = lock(&self.shared);
            (e.driver.clone(), e.in_game)
        };
        let mut row = |ok: bool, what: &str, fix: &str| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(if ok { "OK" } else { "Fix" }).font(bold(12.5)).color(if ok { GREEN } else { YELLOW }));
                ui.label(RichText::new(what).strong());
            });
            if !ok {
                ui.indent("fix", |ui| note(ui, fix));
            }
            ui.add_space(4.0);
        };
        if let DriverState::Off(why @ (Problem::TurnedOff | Problem::Taken | Problem::Failed(_))) = &state {
            row(false, "Your curve isn't on", &why.to_string());
        }
        let (playing, mouse, dpi) = {
            let e = lock(&self.shared);
            (e.playing, e.mouse.clone(), e.profile.prefs.dpi)
        };
        let strict = playing.is_some_and(Game::is_strict) && !lock(&self.shared).profile.prefs.watch_strict;
        let (watch, learn, watch_note, shots, view, save_error) = {
            let e = lock(&self.shared);
            let p = &e.profile;
            (p.prefs.watch, p.prefs.learn_in_games, e.watch_note.clone(), p.rewards.game_hits + p.rewards.game_misses, e.view, e.save_error.clone())
        };
        if let Some(why) = save_error {
            row(false, "Your profile isn't saving", &format!("Windows said: {why}. Check that your disk isn't full."));
        }
        section(ui, "Games");
        ui.label(match mouse {
            Some(m) => format!("Your {} mouse says it's at {:.0} DPI. I check again every 20 seconds outside games.", m.brand, m.dpi),
            None => format!("Your mouse doesn't tell me its DPI, so I use {dpi:.0}. Options, Mouse and game can measure it."),
        });
        if let Some(g) = playing {
            ui.label(format!("{} is in front.", g.name()));
        }
        ui.label(if in_game { "A game has the mouse right now, so I'm learning from it." } else { "I learn when a game fills the screen and hides the pointer. In menus and on the desktop I don't." });
        ui.label(match (watch && learn, watch_note) {
            (true, _) if strict => COD_NOTE.into(),
            (false, _) => "Watching your game is off. You can turn it on in Options.".into(),
            (true, Some(why)) => why,
            (true, None) if view.following == Some(true) => format!("I can see your view turn with the mouse. So far I could tell how {shots} shots went."),
            (true, None) => format!("Watching is on, only while a game fills the screen. So far I could tell how {shots} shots went."),
        });
        note(ui, "CurvePaw reads the mouse, the game's picture if you allow it, and clips you pick. It never opens or changes a game, draws over it, or aims for you, and it never shows you where anyone is. I can't promise how every anti-cheat sees that, so check your game's rules and turn watching off if you're unsure.");
    }

    fn help(&mut self, ui: &mut Ui) {
        title(ui, "How it works");
        for (h, s) in [
            ("The curve", "Left to right is how fast your hand moves. Up is how much the mouse speeds up. Drag a point to move it. Double-click to add one. Right-click to bend or remove it. Then press Apply."),
            ("Learning", "Your mouse movement is cut into single moves, and a small model on this PC learns from them. For each shot I compare how far your first move went with how far it had to go. Going past means that speed is too quick, and stopping short means it's too slow. When enough shots agree, the curve moves a little at that speed, up to 1% at a time, while you play."),
            ("Your own habits", "Most people stop a little short on purpose. I learn how much you do, and only fix what differs from that."),
            ("Watching your game", "If you allow it, I read the game's picture up to 60 times a second to see how your view turns. After you shoot, I look for a hit marker or a kill badge. If you had to move sideways before the shot that got the kill, that move is how far off the one before it was. Shots I can't read stay unknown. I also spot your real sensitivity, scopes, and when you're watching someone else, and skip what isn't your normal aim."),
            ("Would it have hit?", "In Practice, each miss is replayed at other speeds. I'll tell you if a slower or faster curve would have hit, or if it wasn't the curve."),
            ("Keeping score", "Each change is compared with the curve before it, and undone if you aim worse. When nothing needs fixing, Practice tests a small variation against your curve, target by target, and keeps it only if it's clearly better."),
            ("Getting used to it", "The curve follows your aim in steps of up to 1%, as often as every 45 seconds, in the moments when you aren't moving or shooting. If you want it to hold still before a big match, use Options, Tuning, Off."),
            ("Practice", "Points come from clean, quick hits and staying on the moving target. After a warm-up, each round trains what your best shots already do. About 50 minutes a day is where most of the gain is."),
            ("If something feels off", "Open My aim, then Changes, and press Go back beside any earlier curve. Help, Doctor finds what's wrong and fixes what it can. It's in the Start menu too, for when this window won't open."),
            ("Your data", "Everything stays on this PC. CurvePaw goes online only when you tell it to install the mouse driver, to get it from Raw Accel's own page. It never saves pictures of your game."),
        ] {
            section(ui, h);
            ui.label(s);
        }
    }

    fn scrolled(&mut self, ui: &mut Ui, page: Page) {
        let all = ui.max_rect().shrink2(vec2(30.0, 18.0));
        let body = Rect::from_min_max(all.min, pos2(all.right(), all.bottom() - 50.0));
        let mut b = ui.new_child(egui::UiBuilder::new().max_rect(body));
        egui::ScrollArea::vertical().id_salt(format!("{page:?}")).auto_shrink(false).show(&mut b, |ui| {
            ui.set_max_width(body.width() - 14.0);
            match page {
                Page::Aim => self.aim(ui),
                Page::History => self.history(ui),
                Page::Clips => self.clips(ui),
                Page::Doctor => self.doctor(ui),
                _ => self.help(ui),
            }
        });
        let row = Rect::from_min_size(pos2(all.left(), all.bottom() - 38.0), vec2(all.width(), 38.0));
        let mut bar = ui.new_child(egui::UiBuilder::new().max_rect(row).layout(egui::Layout::left_to_right(egui::Align::Center)));
        if button(&mut bar, "Back", true).clicked() || ui.input(|i| i.key_pressed(Key::Escape)) {
            self.page = Page::Curve;
        }
        if page == Page::Doctor {
            let fixes: Vec<Fix> = self.findings.iter().filter(|f| f.health == Health::Bad).filter_map(|f| f.fix).collect();
            // One at a time, with a restart always last.
            let next = fixes.iter().find(|f| **f != Fix::Restart).or(fixes.first()).copied();
            if let Some(fix) = next.filter(|_| self.repair.is_none())
                && main_button(&mut bar, if fix == Fix::Restart { "Restart now" } else { "Fix it" }).clicked()
            {
                self.fix_all = fix != Fix::Restart;
                self.start_repair(fix);
            }
            if button(&mut bar, "Check again", self.exam.is_none()).clicked() {
                self.see_doctor();
            }
            if button(&mut bar, "Copy report", !self.findings.is_empty()).clicked() {
                bar.ctx().copy_text(doctor::report(&self.findings));
                self.say("Copied.");
            }
        }
        if page == Page::Aim {
            if main_button(&mut bar, "Practice").clicked() {
                self.practice = Some(Practice::new(self.shared.clone(), bar.ctx()));
            }
            if button(&mut bar, "Clips", true).clicked() {
                self.page = Page::Clips;
            }
            if button(&mut bar, "Changes", true).clicked() {
                self.page = Page::History;
            }
        }
    }

    fn forget_box(&mut self, ctx: &egui::Context) {
        if !self.ask_forget {
            return;
        }
        let r = egui::Modal::new(egui::Id::unique("forget")).show(ctx, |ui| {
            ui.set_width(330.0);
            title(ui, "Forget everything it learned?");
            note(ui, "This clears your strokes, skill levels and history. Your current curve and answers stay. A copy is kept as before-forgetting.json in the CurvePaw data folder.");
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if button(ui, "Forget it all", true).clicked() {
                    match engine::forget(&self.shared) {
                        Ok(()) => self.say("Done. I'm starting over from your current curve."),
                        Err(e) => self.say(format!("I couldn't save a copy first, so I kept everything: {e}")),
                    }
                    self.ask_forget = false;
                }
                if button(ui, "Cancel", true).clicked() {
                    self.ask_forget = false;
                }
            });
        });
        if r.should_close() {
            self.ask_forget = false;
        }
    }
}

impl eframe::App for App {
    /// Runs even while the window is minimized, when nothing is drawn.
    fn logic(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        if let Some(p) = &mut self.practice {
            p.look_out(ctx);
        }
        self.quitting |= QUIT.load(Relaxed);
        if ctx.input(|i| i.viewport().close_requested()) && !self.quitting {
            let stay = {
                let p = &lock(&self.shared).profile;
                p.prefs.keep_running && p.setup_done
            };
            if stay {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
            }
        }
    }

    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if let Some(p) = &mut self.practice {
            if !p.finished {
                p.show(ui);
            }
            if p.finished {
                self.page = if p.is_check() { Page::Aim } else { Page::Curve };
                self.practice = None;
                self.page_copy = None;
            }
            return;
        }
        self.follow();
        self.look_in();
        self.clip_finished();
        // Enough to keep the speed bar and status fresh without using the CPU.
        // Full speed only while the hand moves. Clicks and hovering wake it anyway.
        let (in_game, moving) = {
            let e = lock(&self.shared);
            (e.in_game, e.shown_speed > 0.05)
        };
        let wait = if in_game {
            2000
        } else if !ctx.input(|i| i.focused) {
            250
        } else if !lively() {
            50
        } else if moving {
            16
        } else {
            33
        };
        ctx.request_repaint_after(Duration::from_millis(wait));

        if !matches!(self.page, Page::Setup(_) | Page::Quick) {
            egui::Panel::top("menu")
                .exact_size(28.0)
                .show_separator_line(false)
                .frame(egui::Frame::new().fill(PANEL).inner_margin(egui::Margin::symmetric(10, 2)))
                .show(ui, |ui| self.menus(ui));
            if self.page == Page::Curve {
                let (undo, redo) = ctx.input(|i| (i.modifiers.command && i.key_pressed(Key::Z), i.modifiers.command && i.key_pressed(Key::Y)));
                if undo {
                    self.step_back();
                }
                if redo {
                    self.step_forward();
                }
            }
        }
        egui::CentralPanel::no_frame().show(ui, |ui| {
            backdrop(ui, ui.max_rect());
            match self.page {
            Page::Curve => self.curve_page(ui),
            Page::Quick => {
                let inner = ui.max_rect().shrink2(vec2(40.0, 26.0));
                let mut b = ui.new_child(egui::UiBuilder::new().max_rect(inner));
                self.quick(&mut b);
            }
            Page::Setup(step) => {
                let inner = ui.max_rect().shrink2(vec2(40.0, 26.0));
                let mut b = ui.new_child(egui::UiBuilder::new().max_rect(inner));
                self.setup(&mut b, step);
            }
            page => self.scrolled(ui, page),
            }
        });
        self.forget_box(&ctx);
    }

    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        if let Err(e) = lock(&self.shared).save() {
            eprintln!("couldn't save: {e}");
        }
    }
}

/// Questions in the long setup. The page after the last one shows how it went.
const STEPS: usize = 6;

/// Answers that suit someone who has never used a curve: close to how the
/// mouse already feels, and nothing reading the screen until they say so.
fn easy_start(a: &mut Prefs) {
    (a.shape, a.slow, a.fast) = (Preset::GentleRamp, 0.90, 1.15);
    a.watch = false;
}

const FOCUSES: [(Focus, &str); 4] = [
    (Focus::Small, "Small, exact aim"),
    (Focus::Tracking, "Following moving targets"),
    (Focus::Turns, "Fast flicks and turns"),
    (Focus::Everything, "All of it"),
];

const COD_NOTE: &str = "In Call of Duty I learn from the mouse and don't look at the screen. Its anti-cheat looks for programs that read the screen, and a ban can be permanent.";

const FIRE: [&str; 5] = ["Left button", "Right button", "Middle button", "Back side button", "Front side button"];

fn mouse_and_game(ui: &mut Ui, a: &mut Prefs, shared: &Shared) {
    let (mouse, measuring, measured, sens_found) = {
        let mut e = lock(shared);
        (e.mouse.clone(), e.measuring.is_some(), e.measured.take(), e.sens_of(a.game))
    };
    if let Some(dpi) = mouse.as_ref().map(|m| m.dpi).or(measured) {
        a.dpi = dpi;
    }
    if let Some(s) = sens_found {
        a.set_sens(s);
    }
    egui::Grid::new("game").num_columns(2).spacing(vec2(18.0, 14.0)).show(ui, |ui| {
        ui.label("Game");
        let mut game = a.game;
        egui::ComboBox::from_id_salt("game").width(210.0).selected_text(game.name()).show_ui(ui, |ui| {
            for g in Game::ALL {
                ui.selectable_value(&mut game, g, g.name());
            }
        });
        if game != a.game {
            a.play(game);
            if let Some(s) = lock(shared).sens_of(game) {
                a.set_sens(s);
            }
        }
        ui.end_row();
        ui.label("In-game sensitivity");
        if sens_found.is_some() {
            ui.label(format!("{:.2}, read from your game's settings", a.game_sens));
        } else {
            ui.add(egui::DragValue::new(&mut a.game_sens).speed(0.005).range(0.001..=200.0).max_decimals(4));
        }
        ui.end_row();
        ui.label("Mouse DPI");
        match &mouse {
            Some(m) => {
                ui.label(format!("{:.0}, read from your {} mouse", m.dpi, m.brand));
            }
            None => {
                ui.horizontal(|ui| {
                    ui.add(egui::DragValue::new(&mut a.dpi).speed(10.0).range(100.0..=50000.0).max_decimals(0));
                    let text = if measuring { "Cancel" } else { "Measure it" };
                    if ui.button(text).on_hover_text("For mice that don't tell me. You slide the mouse along a bank card.").clicked() {
                        lock(shared).measure(!measuring);
                    }
                });
            }
        }
        ui.end_row();
        ui.label("You shoot with");
        egui::ComboBox::from_id_salt("fire").width(210.0).selected_text(FIRE[usize::from(a.fire).min(4)]).show_ui(ui, |ui| {
            for (i, name) in FIRE.iter().enumerate() {
                ui.selectable_value(&mut a.fire, i as u8, *name);
            }
        });
        ui.end_row();
    });
    if measuring && mouse.is_none() {
        card_steps(ui, a);
    }
}

/// The steps for measuring, while it waits.
fn card_steps(ui: &mut Ui, a: &Prefs) {
    let button = FIRE[usize::from(a.fire).min(4)].to_lowercase();
    note(ui, format!("Lay a bank card flat beside the mouse. Hold the {button}, slide the mouse sideways by exactly the card's long side, and let go."));
}

fn ago(s: u64) -> String {
    match s {
        0..60 => "Just now".into(),
        60..3600 => format!("{} min ago", s / 60),
        3600..86400 => format!("{} h ago", s / 3600),
        86400..172_800 => "Yesterday".into(),
        _ => format!("{} days ago", s / 86400),
    }
}

/// A small drawing of a curve.
fn sketch(ui: &Ui, rect: Rect, c: &Curve, max_y: f64) {
    let p = ui.painter();
    p.line_segment([rect.left_bottom(), rect.right_bottom()], Stroke::new(1.0, AXIS));
    p.line_segment([rect.left_bottom(), rect.left_top()], Stroke::new(1.0, AXIS));
    let pts = (0..=160)
        .map(|i| {
            let u = f64::from(i) / 160.0;
            let y = (c.eval(u * 62.7) / max_y).min(1.0);
            pos2(rect.left() + rect.width() * u as f32, rect.bottom() - rect.height() * y as f32)
        })
        .collect();
    let pts: Vec<Pos2> = pts;
    beam(p, &pts, 2.0, |u| heat(u * 1.3));
}

fn shape_card(ui: &mut Ui, picked: bool, s: Preset) -> bool {
    let width = ui.available_width();
    let (rect, r) = ui.allocate_exact_size(vec2(width, 62.0), Sense::click());
    r.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, picked, s.name()));
    frame(ui, rect, picked, f32::from(u8::from(r.hovered() || r.has_focus())));
    sketch(ui, Rect::from_min_size(rect.min + vec2(14.0, 10.0), vec2(96.0, 42.0)), &s.curve(), 1.7);
    let p = ui.painter();
    p.text(rect.min + vec2(128.0, 13.0), Align2::LEFT_TOP, s.name(), bold(12.5), if picked { YELLOW } else { TEXT });
    p.text(rect.min + vec2(128.0, 33.0), Align2::LEFT_TOP, s.about(), FontId::proportional(12.5), DIM);
    r.clicked()
}

/// Where this person's quick hits save time over their others.
fn hidden_rows(ui: &mut Ui, p: &Potential) {
    let Some(h) = p.hidden() else {
        note(ui, format!("Your best shots show what you can already do. {} of {ENOUGH} practice hits so far.", p.hits().min(ENOUGH)));
        return;
    };
    ui.label(format!("A quick hit takes you {:.0} ms and the others {:.0} ms. This is where the difference comes from:", h.quick, h.others));
    let most = h.saved.iter().fold(1.0f32, |a, b| a.max(*b));
    for (i, (name, saved)) in PARTS.iter().zip(h.saved).enumerate() {
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::hover());
        let (paint, y) = (ui.painter(), rect.center().y);
        let best = i == h.most();
        paint.text(pos2(rect.left(), y), Align2::LEFT_CENTER, name, bold(14.0), if best { TEXT } else { DIM });
        let bar = Rect::from_min_max(pos2(rect.left() + 130.0, y - 5.0), pos2(rect.right() - 150.0, y + 5.0));
        cells(paint, bar, (saved / most).clamp(0.0, 1.0), None, if best { YELLOW } else { SLOW });
        let text = if saved >= 1.0 { format!("{saved:.0} ms to gain") } else { "nothing to gain".into() };
        paint.text(pos2(bar.right() + 12.0, y), Align2::LEFT_CENTER, text, FontId::proportional(12.5), if best { TEXT } else { DIM });
    }
    if let Some(s) = p.coach() {
        ui.label(s);
    }
}

fn skill_row(ui: &mut Ui, name: &str, s: &crate::skills::Skill, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
    let p = ui.painter();
    let y = rect.center().y;
    p.text(pos2(rect.left(), y), Align2::LEFT_CENTER, name, bold(15.0), TEXT);
    let bar = Rect::from_min_max(pos2(rect.left() + 118.0, y - 5.0), pos2(rect.right() - 205.0, y + 5.0));
    let Some(now) = s.now() else {
        cells(p, bar, 0.0, None, color);
        p.text(pos2(bar.right() + 12.0, y), Align2::LEFT_CENTER, format!("{} of 20 tries", s.tries), FontId::proportional(12.5), DIM);
        return;
    };
    cells(p, bar, now, LEVELS.get(s.level + 1).copied(), color);
    let goal = LEVELS.get(s.level + 1).map_or("top level".into(), |n| format!("next at {:.0}%", n * 100.0));
    p.text(pos2(bar.right() + 12.0, y), Align2::LEFT_CENTER, format!("{:.0}%, level {}, {goal}", now * 100.0, s.level), FontId::proportional(12.5), TEXT);
}

fn speed_bars(ui: &mut Ui, h: &Habits) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 86.0), Sense::hover());
    let p = ui.painter();
    let plot = Rect::from_min_max(rect.min, pos2(rect.right(), rect.bottom() - 18.0));
    let most = h.speed.iter().fold(1e-9f64, |a, b| a.max(*b));
    let w = plot.width() / h.speed.len() as f32;
    for (i, v) in h.speed.iter().enumerate() {
        let x = plot.left() + w * i as f32;
        let top = plot.bottom() - plot.height() * (*v / most) as f32;
        p.rect_filled(Rect::from_min_max(pos2(x + 1.0, top), pos2(x + w - 1.0, plot.bottom())), 0.0, heat(((Habits::bar_speed(i) / 80.0).powf(0.75)) as f32));
        if i % 6 == 0 {
            let v = Habits::bar_speed(i);
            let s = if v < 10.0 { format!("{v:.1}") } else { format!("{v:.0}") };
            let s = if i == 0 { format!("{s} cm/s") } else { s };
            p.text(pos2(x, plot.bottom() + 3.0), Align2::LEFT_TOP, s, FontId::proportional(11.5), DIM);
        }
    }
    p.line_segment([plot.left_bottom(), plot.right_bottom()], Stroke::new(1.0, AXIS));
}

/// Fills in a believable profile and opens a page, to check how things look.
/// Only in test builds.
#[cfg(debug_assertions)]
pub fn demo_practice(app: &App, ui: &mut Ui, page: &str) {
    crate::practice::demo(app.shared.clone(), ui, page);
}

#[cfg(debug_assertions)]
pub fn demo(app: &mut App, page: &str) {
    use crate::tuner::{Change, ChangeKind};
    {
        let mut e = lock(&app.shared);
        // The first-time pages look different once setup is done.
        e.profile.setup_done = !(page == "quick" || page.starts_with("setup"));
        e.shown_speed = 6.4;
        let c = e.profile.active.scaled(|x| if x < 10.0 { 0.9 } else { 1.06 });
        if page != "curve" {
            e.profile.accept(Change { curve: c, why: "Fast flicks: 4.2% faster. 46% of them stopped short.".into(), kind: ChangeKind::Tune });
        }
        for i in 0..50u32 {
            for k in 0..3 {
                e.profile.skill(k, f32::from(i % 10 < [7, 5, 4][k]), 20);
            }
        }
        for i in 0..e.profile.habits.speed.len() {
            e.profile.habits.speed[i] = 40.0 * (-((i as f64 - 12.0) / 5.0).powi(2)).exp() + 22.0 * (-((i as f64 - 21.0) / 2.5).powi(2)).exp();
        }
        e.profile.habits.strokes = 900;
        e.profile.habits.flick_cm = 5.2;
        e.profile.habits.flick_peak = 96.0;
        e.profile.habits.strokes_per_click = 2.1;
        e.profile.habits.wobble = 0.11;
        for i in 0..120u16 {
            let (kind, k) = ((i % 3) as u8, f32::from(i * 37 % 41) / 41.0);
            let far = [1.0, 1.4, 1.9][usize::from(kind)];
            let hit = i % 5 != 0;
            e.profile.potential.add(crate::potential::Try { kind, parts: [190.0 + 30.0 * k, 90.0 * far, 60.0 * k, 50.0 + 170.0 * k], usual: 300.0 * far, hit, extra: if hit { 0.0 } else { 380.0 } });
        }
        for (days, s) in [(16u64, 1.1), (12, 1.0), (5, 0.93), (1, 0.84)] {
            let times = std::array::from_fn(|k| (0..12).map(|i| [0.62, 0.74, 0.95][k] * s * (0.9 + 0.02 * f64::from(i))).collect());
            e.profile.potential.checked(crate::potential::Check::new(crate::tuner::unix_now() - days * 86400, &times, 0.78, 0.58));
        }
        let r = &mut e.profile.rewards;
        (r.points, r.rounds, r.best_round, r.best_streak, r.best_hold, r.best_pace, r.clean, r.days) = (18240, 31, 731, 19, 5.2, 0.46, 412, 6);
        (r.game_hits, r.game_misses) = (214, 141);
        if page == "ask" {
            let c = e.profile.active.scaled(|x| if x < 10.0 { 1.0 } else { 1.12 });
            e.suggestion = Some(Change { curve: c, why: "Fast flicks: 2.8% faster. 46% of them stopped short.".into(), kind: ChangeKind::Tune });
        }
        if page == "tip" {
            e.profile.prefs.game_sens = 2.5;
        }
        if page == "clips" {
            for (mine, name, ms, first) in [(true, "ranked-night.mp4", 341.0, 0.84), (false, "pro-vod.mp4", 252.0, 0.96)] {
                e.profile.clips.push(video::Clip { name: name.into(), mine, seconds: 300.0, flicks: 64, ms, strokes: if mine { 2.3 } else { 1.6 }, first, peak: 410.0, degrees: 22.0 });
            }
        }
    }
    app.page = match page {
        "aim" => Page::Aim,
        "history" => Page::History,
        "doctor" | "check" => {
            app.see_doctor();
            Page::Doctor
        }
        "clips" => Page::Clips,
        "help" => Page::Help,
        "quick" => Page::Quick,
        // The page after setup, for each way the driver can be. Nothing is installed.
        "missing" | "restart" | "stuck" => {
            app.want_driver = false;
            lock(&app.shared).driver = DriverState::Off(Problem::Missing);
            app.driver_needs = Some((Instant::now(), match page { "missing" => Driver::Missing, "stuck" => Driver::Stuck, _ => Driver::Restart }));
            Page::Setup(STEPS)
        }
        p if p.starts_with("setup") => Page::Setup(p[5..].parse().unwrap_or(0)),
        _ => Page::Curve,
    };
}
