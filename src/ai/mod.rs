pub mod annotations;
pub mod mcp;
pub mod opencode;
pub mod voice;
pub mod voice_engine;

use annotations::AiHudState;
use opencode::{
    clear_session_id, encode_jpeg_scaled, load_session_id, run_opencode_prompt, save_session_id,
};
use rustix::event::{eventfd, EventfdFlags};
use std::os::unix::io::{AsRawFd, OwnedFd, RawFd};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread;
use std::time::Duration;
use tiny_skia::Pixmap;
use voice::{run_voice_loop, VoiceEvent};

pub enum AiToMain {
    NeedScreenshot,
    SessionStarted(String),
    Status(String),
    Message(String),
    Finished(String),
    Error(String),
    VoiceWake,
    VoiceCommand(String),
    VoiceStatus(String),
}

pub enum MainToAi {
    Screenshot { pixmap: Pixmap },
}

pub struct AiRuntime {
    pub hud: AiHudState,
    to_main_tx: Sender<AiToMain>,
    pub to_main_rx: Receiver<AiToMain>,
    pub to_ai_tx: Option<Sender<MainToAi>>,
    wakeup_fd: OwnedFd,
    cancel_flag: Arc<AtomicBool>,
    active_pid: Arc<AtomicU32>,
    voice_stop: Arc<AtomicBool>,
}

impl AiRuntime {
    pub fn new() -> Self {
        let (tx, rx) = mpsc::channel();
        let wakeup_fd =
            eventfd(0, EventfdFlags::CLOEXEC | EventfdFlags::NONBLOCK).expect("eventfd");
        let hud = AiHudState {
            session_id: load_session_id(),
            ..AiHudState::default()
        };
        Self {
            hud,
            to_main_tx: tx,
            to_main_rx: rx,
            to_ai_tx: None,
            wakeup_fd,
            cancel_flag: Arc::new(AtomicBool::new(false)),
            active_pid: Arc::new(AtomicU32::new(0)),
            voice_stop: Arc::new(AtomicBool::new(true)),
        }
    }

    pub fn set_session_id(&mut self, sid: String) {
        let trimmed = sid.trim().to_string();
        if !trimmed.is_empty() {
            save_session_id(&trimmed);
            self.hud.session_id = Some(trimmed);
        }
    }

    pub fn clear_history(&mut self) {
        self.hud.session_id = None;
        clear_session_id();
        self.hud.clear_visuals();
    }

    pub fn wakeup_raw_fd(&self) -> RawFd {
        self.wakeup_fd.as_raw_fd()
    }

    pub fn drain_wakeup(&self) {
        let mut buf = [0u8; 8];
        let _ = rustix::io::read(&self.wakeup_fd, &mut buf);
    }

    fn signal_fd(fd: RawFd) {
        let one = 1u64.to_ne_bytes();
        unsafe {
            let borrowed = std::os::unix::io::BorrowedFd::borrow_raw(fd);
            let _ = rustix::io::write(borrowed, &one);
        }
    }

    pub fn is_voice_running(&self) -> bool {
        !self.voice_stop.load(Ordering::Relaxed)
    }

    pub fn stop_agent(&mut self) {
        self.cancel_flag.store(true, Ordering::Relaxed);
        let pid = self.active_pid.swap(0, Ordering::Relaxed);
        if pid > 0 {
            if let Some(p) = rustix::process::Pid::from_raw(pid as i32) {
                let _ = rustix::process::kill_process(p, rustix::process::Signal::TERM);
            }
        }
        self.hud.busy = false;
        self.hud.ai_cursor.visible = false;
        self.hud.ai_cursor.clicking = false;
        self.to_ai_tx = None;
    }

    pub fn start_voice(&mut self, cfg: crate::config::AiConfig) {
        if self.is_voice_running() {
            return;
        }
        self.voice_stop.store(false, Ordering::Relaxed);
        self.hud.listening = true;
        let stop = self.voice_stop.clone();
        let tx = self.to_main_tx.clone();
        let wfd = self.wakeup_fd.as_raw_fd();
        thread::spawn(move || {
            let _ = run_voice_loop(cfg, stop.clone(), move |ev| {
                let msg = match ev {
                    VoiceEvent::WakeDetected => AiToMain::VoiceWake,
                    VoiceEvent::Command(c) => AiToMain::VoiceCommand(c),
                    VoiceEvent::Status(s) => AiToMain::VoiceStatus(s),
                };
                let _ = tx.send(msg);
                Self::signal_fd(wfd);
            });
            stop.store(true, Ordering::Relaxed);
        });
    }

    pub fn stop_voice(&mut self) {
        self.voice_stop.store(true, Ordering::Relaxed);
        self.hud.listening = false;
        self.hud.wake_active = false;
    }

    pub fn start_task(&mut self, cfg: crate::config::AiConfig, prompt: String) {
        self.stop_agent();
        let trimmed = prompt.trim().to_string();
        if trimmed.is_empty() {
            return;
        }
        self.hud.prompt_open = true;
        self.hud.prompt_keyboard_focused = false;
        self.hud.latest_reply.clear();
        self.hud.latest_reply_is_error = false;
        self.hud.reply_scroll_y = 0.0;
        self.hud.max_reply_scroll_y = 0.0;

        self.cancel_flag = Arc::new(AtomicBool::new(false));
        self.active_pid = Arc::new(AtomicU32::new(0));
        let (to_ai_tx, to_ai_rx) = mpsc::channel::<MainToAi>();
        self.to_ai_tx = Some(to_ai_tx);
        self.hud.busy = true;
        self.hud.status_line = crate::i18n::tr("Думаю…", "Thinking…").to_string();

        let existing_session = self.hud.session_id.clone();
        let tx = self.to_main_tx.clone();
        let wfd = self.wakeup_fd.as_raw_fd();
        let cancel = self.cancel_flag.clone();
        let active_pid = self.active_pid.clone();

        thread::spawn(move || {
            let send = |ev: AiToMain| {
                let _ = tx.send(ev);
                Self::signal_fd(wfd);
            };

            let screenshot_jpg = if cfg.attach_screenshot {
                send(AiToMain::NeedScreenshot);
                if cancel.load(Ordering::Relaxed) {
                    send(AiToMain::Finished(
                        crate::i18n::tr("Остановлено", "Stopped").to_string(),
                    ));
                    return;
                }
                match to_ai_rx.recv_timeout(Duration::from_secs(5)) {
                    Ok(MainToAi::Screenshot { pixmap }) => {
                        encode_jpeg_scaled(&pixmap, cfg.screenshot_max_width.max(640), 76).ok()
                    }
                    _ => None,
                }
            } else {
                None
            };

            match run_opencode_prompt(
                &cfg,
                &trimmed,
                existing_session.as_deref(),
                screenshot_jpg.as_deref(),
                &cancel,
                &active_pid,
                |sid| send(AiToMain::SessionStarted(sid)),
                |st| send(AiToMain::Status(st)),
                |msg| send(AiToMain::Message(msg)),
            ) {
                Ok(final_text) => send(AiToMain::Finished(final_text)),
                Err(e) => {
                    if cancel.load(Ordering::Relaxed) || e == "cancelled" {
                        send(AiToMain::Finished(
                            crate::i18n::tr("Остановлено", "Stopped").to_string(),
                        ));
                    } else {
                        send(AiToMain::Error(e));
                    }
                }
            }
        });
    }
}
