#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use curvepaw::{app::{App, QUIT}, doctor, engine, install, ui, windows};
use eframe::egui;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

fn data_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("CURVEPAW_DATA") {
        return d.into();
    }
    #[cfg(windows)]
    let base = std::env::var_os("APPDATA").map(PathBuf::from);
    #[cfg(not(windows))]
    let base = std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Application Support"));
    base.unwrap_or_else(std::env::temp_dir).join("CurvePaw")
}

fn main() -> eframe::Result {
    let dir = data_dir();
    if let Some(code) = install::begin(&dir) {
        std::process::exit(code);
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|a| a == "--doctor") {
        std::process::exit(doctor::run(&dir, &args));
    }
    if !windows::only_copy() {
        return Ok(());
    }
    std::fs::create_dir_all(&dir).ok();
    keep_crash_notes(dir.join("crash.log"));
    windows::repair_startup();
    let profile = engine::load_or_new(&dir);
    let minimized = std::env::args().any(|a| a == "--minimized") && profile.setup_done && !profile.greet;
    let shared = Arc::new(Mutex::new(engine::Engine::new(profile, dir)));
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png")).unwrap_or_default();
    // Test pictures must not get in anyone's way: off the screen, never in
    // front, and with nothing listening to the mouse.
    let picture = cfg!(debug_assertions) && std::env::var_os("CURVEPAW_SHOT").is_some();
    let mut options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("CurvePaw")
            .with_icon(icon)
            .with_inner_size([648.0, 563.0])
            .with_min_inner_size([600.0, 520.0])
            .with_active(!minimized),
        ..Default::default()
    };
    if picture {
        options.viewport = options.viewport.with_active(false).with_taskbar(false).with_position([-8000.0, -8000.0]);
    }
    let result = eframe::run_native(
        "CurvePaw",
        options,
        Box::new(move |cc| {
            ui::install(&cc.egui_ctx);
            // Only now that the window library has set itself up.
            if !picture {
                engine::start(&shared);
            }
            let (ctx, s) = (cc.egui_ctx.clone(), shared.clone());
            windows::when_asked_to_quit(move || {
                QUIT.store(true, std::sync::atomic::Ordering::Relaxed);
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                ctx.request_repaint();
                // In case the window is stuck.
                std::thread::sleep(std::time::Duration::from_secs(4));
                engine::lock(&s).save().ok();
                std::process::exit(0);
            });
            if minimized {
                cc.egui_ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
            }
            #[allow(unused_mut)]
            let mut app = App::new(shared);
            #[cfg(debug_assertions)]
            if let Ok(page) = std::env::var("CURVEPAW_SHOT") {
                return Ok(Box::new(shot::Shot::new(app, page)));
            }
            Ok(Box::new(app))
        }),
    );
    if let Err(e) = &result {
        if windows::ask(&format!("CurvePaw couldn't open its window. Updating your graphics driver usually fixes this.\n\n{e}\n\nRun the doctor now?")) {
            doctor::run(&data_dir(), &[]);
        }
    }
    result
}

/// Writes down what went wrong, on this PC only, so it can be looked into.
fn keep_crash_notes(path: PathBuf) {
    let usual = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        use std::io::Write;
        // Enough for many notes, never enough to fill a disk.
        if std::fs::metadata(&path).map_or(0, |m| m.len()) < 200_000
            && let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path)
        {
            writeln!(f, "{} v{}: {info}", curvepaw::tuner::unix_now(), env!("CARGO_PKG_VERSION")).ok();
        }
        usual(info);
    }));
}

/// Saves a picture of one page and exits. Only in test builds.
#[cfg(debug_assertions)]
mod shot {
    use super::*;

    pub struct Shot {
        app: App,
        page: String,
        frames: u32,
    }
    impl Shot {
        pub fn new(mut app: App, page: String) -> Self {
            curvepaw::app::demo(&mut app, page.split(':').next().unwrap_or(""));
            Self { app, page, frames: 0 }
        }
    }
    impl eframe::App for Shot {
        fn logic(&mut self, ctx: &egui::Context, f: &mut eframe::Frame) {
            self.app.logic(ctx, f);
        }
        fn ui(&mut self, ui: &mut egui::Ui, f: &mut eframe::Frame) {
            if self.page.starts_with("practice") {
                curvepaw::app::demo_practice(&self.app, ui, self.page.split(':').next().unwrap_or(""));
            } else {
                self.app.ui(ui, f);
            }
            self.frames += 1;
            let ctx = ui.ctx().clone();
            ctx.request_repaint();
            if self.frames == 12 {
                let path = self.page.split_once(':').map_or("shot.ppm", |p| p.1).to_owned();
                ctx.request_screenshot(move |img| {
                    let mut out = format!("P6 {} {} 255\n", img.resolution()[0], img.resolution()[1]).into_bytes();
                    img.pixels().iter().for_each(|p| out.extend([p.r(), p.g(), p.b()]));
                    std::fs::write(path, out).unwrap();
                    std::process::exit(0);
                });
            }
        }
    }
}
