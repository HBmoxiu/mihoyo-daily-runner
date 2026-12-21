use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;
use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;

const VK_F12: i32 = 0x7B;

pub struct GlobalStopMonitor {
    stop_event: Arc<AtomicBool>,
    monitor_exit: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl GlobalStopMonitor {
    pub fn start(
        stop_event: Arc<AtomicBool>,
        on_triggered: Option<Arc<dyn Fn() + Send + Sync>>,
    ) -> Self {
        let monitor_exit = Arc::new(AtomicBool::new(false));
        let exit_flag = Arc::clone(&monitor_exit);
        let stop_flag = Arc::clone(&stop_event);

        let handle = thread::Builder::new()
            .name("global-f12-monitor".to_string())
            .spawn(move || {
                let mut was_down = false;
                while !exit_flag.load(Ordering::Relaxed) {
                    let state = unsafe { GetAsyncKeyState(VK_F12) };
                    let is_down = (state as u16 & 0x8000) != 0;
                    if is_down && !was_down {
                        stop_flag.store(true, Ordering::SeqCst);
                        if let Some(cb) = &on_triggered {
                            cb();
                        }
                    }
                    was_down = is_down;
                    thread::sleep(Duration::from_millis(50));
                }
            })
            .ok();

        Self {
            stop_event,
            monitor_exit,
            handle,
        }
    }

    pub fn stop(&mut self) {
        self.monitor_exit.store(true, Ordering::SeqCst);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }

    pub fn is_triggered(&self) -> bool {
        self.stop_event.load(Ordering::SeqCst)
    }
}

impl Drop for GlobalStopMonitor {
    fn drop(&mut self) {
        self.stop();
    }
}
