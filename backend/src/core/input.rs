use anyhow::{anyhow, Result};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    MapVirtualKeyW, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT,
    KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, KEYEVENTF_SCANCODE, MAPVK_VK_TO_VSC, MOUSEINPUT,
    MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN,
    MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MOVE, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP,
    MOUSEEVENTF_VIRTUALDESK, MOUSEEVENTF_WHEEL,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
};

use crate::core::window::WindowRect;

pub trait InputDriver: Send + Sync {
    fn move_to(&self, x: i32, y: i32) -> Result<()>;
    fn click(&self, x: i32, y: i32, button: &str, clicks: u32) -> Result<()>;
    fn click_normalized(
        &self,
        rect: &WindowRect,
        nx: f64,
        ny: f64,
        button: &str,
        clicks: u32,
    ) -> Result<(i32, i32)>;
    fn press_key(&self, key: &str, hold_ms: u64) -> Result<()>;
    fn key_combo(&self, keys: &[String], hold_ms: u64) -> Result<()>;
    fn scroll(&self, x: i32, y: i32, delta: i32) -> Result<()>;
}

pub fn resolve_vk(key: &str) -> Result<(u16, bool)> {
    let k = key.trim().to_ascii_lowercase();
    let vk: u16 = match k.as_str() {
        "esc" | "escape" => 0x1B,
        "enter" | "return" => 0x0D,
        "space" => 0x20,
        "tab" => 0x09,
        "backspace" => 0x08,
        "shift" => 0x10,
        "ctrl" | "control" => 0x11,
        "alt" => 0x12,
        "up" => 0x26,
        "down" => 0x28,
        "left" => 0x25,
        "right" => 0x27,
        "insert" => 0x2D,
        "delete" => 0x2E,
        "home" => 0x24,
        "end" => 0x23,
        "pgup" => 0x21,
        "pgdn" => 0x22,
        "f1" => 0x70,
        "f2" => 0x71,
        "f3" => 0x72,
        "f4" => 0x73,
        "f5" => 0x74,
        "f6" => 0x75,
        "f7" => 0x76,
        "f8" => 0x77,
        "f9" => 0x78,
        "f10" => 0x79,
        "f11" => 0x7A,
        "f12" => 0x7B,
        s if s.len() == 1 => {
            let b = s.as_bytes()[0];
            if b.is_ascii_lowercase() {
                (b.to_ascii_uppercase()) as u16
            } else if b.is_ascii_digit() {
                b as u16
            } else {
                return Err(anyhow!("不支持的按键: {}", key));
            }
        }
        _ => return Err(anyhow!("不支持的按键: {}", key)),
    };
    let extended = matches!(
        vk,
        0x21 | 0x22 | 0x23 | 0x24 | 0x25 | 0x26 | 0x27 | 0x28 | 0x2D | 0x2E
    );
    Ok((vk, extended))
}

fn screen_to_absolute(x: i32, y: i32) -> (i32, i32) {
    unsafe {
        let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN).max(1);
        let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN).max(1);
        let ax = (((x - vx) as f64) * 65535.0 / (vw - 1).max(1) as f64).round() as i32;
        let ay = (((y - vy) as f64) * 65535.0 / (vh - 1).max(1) as f64).round() as i32;
        (ax.clamp(0, 65535), ay.clamp(0, 65535))
    }
}

fn send_raw_inputs(inputs: &[INPUT]) {
    if inputs.is_empty() {
        return;
    }
    unsafe {
        SendInput(inputs, std::mem::size_of::<INPUT>() as i32);
    }
}

#[derive(Debug, Clone)]
pub struct Win32InputDriver {
    pub click_hold_ms: u64,
}

impl Default for Win32InputDriver {
    fn default() -> Self {
        Self { click_hold_ms: 45 }
    }
}

impl Win32InputDriver {
    fn mouse_input(dx: i32, dy: i32, flags: windows::Win32::UI::Input::KeyboardAndMouse::MOUSE_EVENT_FLAGS, mouse_data: u32) -> INPUT {
        INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx,
                    dy,
                    mouseData: mouse_data,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        }
    }

    fn key_input(vk: u16, extended: bool, key_up: bool) -> INPUT {
        let scan = unsafe { MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC) } as u16;
        let mut flags = KEYEVENTF_SCANCODE;
        if extended {
            flags |= KEYEVENTF_EXTENDEDKEY;
        }
        if key_up {
            flags |= KEYEVENTF_KEYUP;
        }
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: if scan == 0 {
                        windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY(vk)
                    } else {
                        windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY(0)
                    },
                    wScan: scan,
                    dwFlags: if scan == 0 {
                        if key_up {
                            KEYEVENTF_KEYUP
                        } else {
                            Default::default()
                        }
                    } else {
                        flags
                    },
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        }
    }
}

impl InputDriver for Win32InputDriver {
    fn move_to(&self, x: i32, y: i32) -> Result<()> {
        let (ax, ay) = screen_to_absolute(x, y);
        let inp = Self::mouse_input(
            ax,
            ay,
            MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
            0,
        );
        send_raw_inputs(&[inp]);
        Ok(())
    }

    fn click(&self, x: i32, y: i32, button: &str, clicks: u32) -> Result<()> {
        let (down_flag, up_flag) = match button.to_ascii_lowercase().as_str() {
            "right" => (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP),
            "middle" => (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP),
            _ => (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP),
        };
        self.move_to(x, y)?;
        std::thread::sleep(Duration::from_millis(25));
        let (ax, ay) = screen_to_absolute(x, y);
        let count = clicks.max(1);
        for i in 0..count {
            send_raw_inputs(&[Self::mouse_input(
                ax,
                ay,
                down_flag | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
                0,
            )]);
            std::thread::sleep(Duration::from_millis(self.click_hold_ms.max(15)));
            send_raw_inputs(&[Self::mouse_input(
                ax,
                ay,
                up_flag | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
                0,
            )]);
            if i + 1 < count {
                std::thread::sleep(Duration::from_millis(60));
            }
        }
        Ok(())
    }

    fn click_normalized(
        &self,
        rect: &WindowRect,
        nx: f64,
        ny: f64,
        button: &str,
        clicks: u32,
    ) -> Result<(i32, i32)> {
        let (px, py) = rect.norm_to_screen(nx, ny);
        self.click(px, py, button, clicks)?;
        Ok((px, py))
    }

    fn press_key(&self, key: &str, hold_ms: u64) -> Result<()> {
        let (vk, extended) = resolve_vk(key)?;
        send_raw_inputs(&[Self::key_input(vk, extended, false)]);
        std::thread::sleep(Duration::from_millis(hold_ms.max(15)));
        send_raw_inputs(&[Self::key_input(vk, extended, true)]);
        Ok(())
    }

    fn key_combo(&self, keys: &[String], hold_ms: u64) -> Result<()> {
        if keys.is_empty() {
            return Ok(());
        }
        let mut resolved = Vec::with_capacity(keys.len());
        for k in keys {
            resolved.push(resolve_vk(k)?);
        }
        for &(vk, extended) in &resolved {
            send_raw_inputs(&[Self::key_input(vk, extended, false)]);
            std::thread::sleep(Duration::from_millis(15));
        }
        std::thread::sleep(Duration::from_millis(hold_ms.max(20)));
        for &(vk, extended) in resolved.iter().rev() {
            send_raw_inputs(&[Self::key_input(vk, extended, true)]);
            std::thread::sleep(Duration::from_millis(15));
        }
        Ok(())
    }

    fn scroll(&self, x: i32, y: i32, delta: i32) -> Result<()> {
        self.move_to(x, y)?;
        let (ax, ay) = screen_to_absolute(x, y);
        let wheel_delta = (delta * 120) as u32;
        send_raw_inputs(&[Self::mouse_input(
            ax,
            ay,
            MOUSEEVENTF_WHEEL | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
            wheel_delta,
        )]);
        Ok(())
    }
}

#[derive(Clone, Default)]
pub struct DryRunInputDriver {
    pub recorded: Arc<Mutex<Vec<String>>>,
    pub log_fn: Option<Arc<dyn Fn(&str) + Send + Sync>>,
}

impl DryRunInputDriver {
    pub fn new(log_fn: Option<Arc<dyn Fn(&str) + Send + Sync>>) -> Self {
        Self {
            recorded: Arc::new(Mutex::new(Vec::new())),
            log_fn,
        }
    }

    fn record(&self, msg: String) {
        if let Some(cb) = &self.log_fn {
            cb(&format!("[演练 Dry-Run] {}", msg));
        }
        if let Ok(mut guard) = self.recorded.lock() {
            guard.push(msg);
        }
    }
}

impl InputDriver for DryRunInputDriver {
    fn move_to(&self, x: i32, y: i32) -> Result<()> {
        self.record(format!("移动鼠标 -> ({}, {})", x, y));
        Ok(())
    }

    fn click(&self, x: i32, y: i32, button: &str, clicks: u32) -> Result<()> {
        self.record(format!(
            "鼠标点击 button={} clicks={} -> ({}, {})",
            button, clicks, x, y
        ));
        Ok(())
    }

    fn click_normalized(
        &self,
        rect: &WindowRect,
        nx: f64,
        ny: f64,
        button: &str,
        clicks: u32,
    ) -> Result<(i32, i32)> {
        let (px, py) = rect.norm_to_screen(nx, ny);
        self.record(format!(
            "归一化点击 ({:.4}, {:.4}) -> 屏幕({}, {}) button={} clicks={}",
            nx, ny, px, py, button, clicks
        ));
        Ok((px, py))
    }

    fn press_key(&self, key: &str, hold_ms: u64) -> Result<()> {
        let _ = resolve_vk(key)?;
        self.record(format!("按键 '{}' (hold={}ms)", key, hold_ms));
        Ok(())
    }

    fn key_combo(&self, keys: &[String], hold_ms: u64) -> Result<()> {
        for k in keys {
            let _ = resolve_vk(k)?;
        }
        self.record(format!("组合键 {} (hold={}ms)", keys.join(" + "), hold_ms));
        Ok(())
    }

    fn scroll(&self, x: i32, y: i32, delta: i32) -> Result<()> {
        self.record(format!("滚轮 delta={} -> ({}, {})", delta, x, y));
        Ok(())
    }
}
