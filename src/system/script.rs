//! The Slint platform of a headless run (`--headless --script "<steps>"`),
//! for tests and screenshots: no system, simulated time, the screen
//! written as PNGs. Under Matte the app runs on `crate::platform` instead.
//! Adapted from matte-jellyfin's (GPL-3.0-or-later, as this app).

use super::{deliver, script_step, Action, Event};
use crate::platform::STAGE;
use slint::platform::software_renderer::{MinimalSoftwareWindow, PremultipliedRgbaColor, RepaintBufferType};
use slint::platform::{Platform, WindowAdapter, WindowEvent};
use slint::PhysicalSize;
use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;

type Job = Box<dyn FnOnce() + Send>;

struct Proxy(Sender<Job>);

impl slint::platform::EventLoopProxy for Proxy {
    fn quit_event_loop(&self) -> Result<(), slint::EventLoopError> {
        Ok(())
    }

    fn invoke_from_event_loop(&self, f: Job) -> Result<(), slint::EventLoopError> {
        self.0.send(f).map_err(|_| slint::EventLoopError::EventLoopTerminated)
    }
}

struct ScriptPlatform {
    window: Rc<MinimalSoftwareWindow>,
    tx: Sender<Job>,
    rx: Receiver<Job>,
    steps: Vec<String>,
    now_ms: Cell<u64>,
}

impl Platform for ScriptPlatform {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        Ok(self.window.clone())
    }

    fn duration_since_start(&self) -> Duration {
        Duration::from_millis(self.now_ms.get())
    }

    fn new_event_loop_proxy(&self) -> Option<Box<dyn slint::platform::EventLoopProxy>> {
        Some(Box::new(Proxy(self.tx.clone())))
    }

    fn run_event_loop(&self) -> Result<(), slint::PlatformError> {
        self.run();
        Ok(())
    }
}

impl ScriptPlatform {
    /// Let `ms` of simulated time go by: jobs, timers and animations.
    fn settle(&self, ms: u64) {
        let mut left = ms;
        loop {
            while let Ok(job) = self.rx.try_recv() {
                job();
            }
            slint::platform::update_timers_and_animations();
            if left == 0 {
                break;
            }
            let step = left.min(16);
            self.now_ms.set(self.now_ms.get() + step);
            left -= step;
        }
    }

    /// Run the steps.
    fn run(&self) {
        let (w, h) = STAGE;
        let mut buf = vec![PremultipliedRgbaColor::default(); (w * h) as usize];
        if !self.steps.first().is_some_and(|s| s.starts_with("open:")) {
            deliver(Event::Open(None));
        }
        self.settle(0);
        for step in &self.steps {
            if let Some(ms) = step.strip_prefix("wait:") {
                self.settle(ms.parse().unwrap_or(0));
                continue;
            }
            if let Some(path) = step.strip_prefix("shot:") {
                // Animations end before a picture is taken.
                self.settle(1000);
                self.window.request_redraw();
                self.window.draw_if_needed(|r| {
                    r.render(&mut buf, w as usize);
                });
                let rgb: Vec<u8> = buf.iter().flat_map(|p| [p.red, p.green, p.blue]).collect();
                let saved = image::RgbImage::from_raw(w, h, rgb)
                    .ok_or_else(|| "a frame of the wrong size".to_string())
                    .and_then(|i| i.save(path).map_err(|e| e.to_string()));
                if let Err(e) = saved {
                    log::error!("{path}: {e}");
                    std::process::exit(1);
                }
                log::info!("wrote {path}");
                continue;
            }
            if let Some(uri) = step.strip_prefix("open:") {
                deliver(Event::Open(Some(uri.to_string())));
            } else if let Some(action) = Action::from_name(step) {
                deliver(Event::Action(action));
            } else if !script_step(step) {
                log::error!("unknown step `{step}`");
                std::process::exit(2);
            }
            // A key press, then the frames after it (focus moves).
            self.settle(200);
        }
        deliver(Event::Stop);
    }
}

/// `--headless --script "<steps>" [--data <dir>]`: the steps and the data
/// folder, if the app runs a script.
pub fn args() -> Option<(Vec<String>, PathBuf)> {
    let mut args = std::env::args().skip(1);
    let (mut headless, mut script, mut data) = (false, String::new(), None);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--headless" => headless = true,
            "--script" => script = args.next().unwrap_or_default(),
            "--data" => data = args.next(),
            _ => {}
        }
    }
    headless.then(|| {
        let data = data.map(PathBuf::from).unwrap_or_else(|| std::env::temp_dir().join("matte-stream"));
        (script.split_whitespace().map(String::from).collect(), data)
    })
}

/// Install the platform of a run of `steps`.
pub fn install(steps: Vec<String>) -> Result<(), slint::PlatformError> {
    let window = MinimalSoftwareWindow::new(RepaintBufferType::ReusedBuffer);
    let (tx, rx) = mpsc::channel();
    slint::platform::set_platform(Box::new(ScriptPlatform { window: window.clone(), tx, rx, steps, now_ms: Cell::new(0) }))
        .map_err(|e| slint::PlatformError::Other(e.to_string()))?;
    window.dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor: 1.0 });
    window.set_size(PhysicalSize::new(STAGE.0, STAGE.1));
    window.request_redraw();
    Ok(())
}
