use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::process::{Child, Command};
use std::time::{Duration, Instant};
use windows::core::PWSTR;
use windows::Win32::Foundation::{CloseHandle, BOOL, ERROR_ACCESS_DENIED, HWND, LPARAM, POINT, RECT, TRUE};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::Security::{
    GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY,
};
use windows::Win32::System::ProcessStatus::K32GetModuleBaseNameW;
use windows::Win32::System::Threading::{
    AttachThreadInput, GetCurrentThreadId, OpenProcess, OpenProcessToken,
    QueryFullProcessImageNameW, TerminateProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_INFORMATION,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE, PROCESS_VM_READ,
};
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, EnumWindows, GetClientRect, GetForegroundWindow, GetWindowTextLengthW,
    GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible, PostMessageW,
    SetForegroundWindow, ShowWindow, SW_RESTORE, SW_SHOW, WM_CLOSE,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WindowRect {
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
    pub hwnd: isize,
    pub title: String,
    pub pid: u32,
    pub is_elevated: bool,
}

impl WindowRect {
    pub fn norm_to_screen(&self, nx: f64, ny: f64) -> (i32, i32) {
        let cx = nx.clamp(0.0, 1.0);
        let cy = ny.clamp(0.0, 1.0);
        let px = self.left + (cx * (self.width.max(1) - 1) as f64).round() as i32;
        let py = self.top + (cy * (self.height.max(1) - 1) as f64).round() as i32;
        (px, py)
    }
}

fn get_process_name(pid: u32) -> Option<String> {
    if pid == 0 {
        return None;
    }
    unsafe {
        if let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
            let mut buf = vec![0u16; 1024];
            let mut len = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(
                handle,
                PROCESS_NAME_WIN32,
                PWSTR(buf.as_mut_ptr()),
                &mut len,
            )
            .is_ok();
            let _ = CloseHandle(handle);
            if ok && len > 0 {
                let full = String::from_utf16_lossy(&buf[..len as usize]);
                if let Some(name) = Path::new(&full).file_name().and_then(|n| n.to_str()) {
                    return Some(name.to_string());
                }
            }
        }

        let handle = OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_VM_READ, false, pid).ok()?;
        let mut buf = vec![0u16; 260];
        let len = K32GetModuleBaseNameW(handle, None, &mut buf);
        let _ = CloseHandle(handle);
        if len == 0 {
            return None;
        }
        Some(String::from_utf16_lossy(&buf[..len as usize]))
    }
}

fn is_pid_elevated(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    unsafe {
        let h_proc = match OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
            Ok(h) => h,
            Err(e) => return e.code() == ERROR_ACCESS_DENIED.to_hresult(),
        };
        let mut h_tok = windows::Win32::Foundation::HANDLE::default();
        if let Err(e) = OpenProcessToken(h_proc, TOKEN_QUERY, &mut h_tok) {
            let _ = CloseHandle(h_proc);
            return e.code() == ERROR_ACCESS_DENIED.to_hresult();
        }
        let mut elev = TOKEN_ELEVATION::default();
        let mut ret_len = 0u32;
        let ok = GetTokenInformation(
            h_tok,
            TokenElevation,
            Some(&mut elev as *mut _ as *mut _),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut ret_len,
        )
        .is_ok();
        let _ = CloseHandle(h_tok);
        let _ = CloseHandle(h_proc);
        ok && elev.TokenIsElevated != 0
    }
}

fn get_window_title(hwnd: HWND) -> String {
    unsafe {
        let len = GetWindowTextLengthW(hwnd);
        if len <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; (len + 1) as usize];
        let copied = GetWindowTextW(hwnd, &mut buf);
        String::from_utf16_lossy(&buf[..copied as usize])
    }
}

struct EnumSearchCtx {
    process_name: String,
    title_keywords: Vec<String>,
    results: Vec<WindowRect>,
}

unsafe extern "system" fn enum_windows_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let ctx = &mut *(lparam.0 as *mut EnumSearchCtx);
    if !IsWindowVisible(hwnd).as_bool() {
        return TRUE;
    }
    let mut pid = 0u32;
    GetWindowThreadProcessId(hwnd, Some(&mut pid));
    let title = get_window_title(hwnd);

    let proc_name = if !ctx.process_name.is_empty() {
        get_process_name(pid)
    } else {
        None
    };

    let title_lower = title.to_lowercase();
    let title_match = ctx
        .title_keywords
        .iter()
        .any(|kw| !kw.is_empty() && title_lower.contains(&kw.to_lowercase()));

    if !ctx.process_name.is_empty() {
        if let Some(name) = proc_name {
            if !name.eq_ignore_ascii_case(&ctx.process_name) {
                return TRUE;
            }
        } else if !title_match {
            return TRUE;
        }
    } else if !title_match {
        return TRUE;
    }

    let mut rc = RECT::default();
    if GetClientRect(hwnd, &mut rc).is_err() {
        return TRUE;
    }
    let width = rc.right - rc.left;
    let height = rc.bottom - rc.top;
    if width < 200 || height < 150 {
        return TRUE;
    }
    let mut pt = POINT { x: 0, y: 0 };
    if !ClientToScreen(hwnd, &mut pt).as_bool() {
        return TRUE;
    }
    ctx.results.push(WindowRect {
        left: pt.x,
        top: pt.y,
        width,
        height,
        hwnd: hwnd.0 as isize,
        title,
        pid,
        is_elevated: is_pid_elevated(pid),
    });
    TRUE
}

pub trait WindowBackend: Send + Sync {
    fn find_game_window(
        &self,
        process_name: &str,
        title_keywords: &[String],
    ) -> Option<WindowRect>;
    fn refresh_rect(&self, hwnd_val: isize) -> Option<WindowRect>;
    fn activate(&self, hwnd_val: isize) -> bool;
    fn launch_game(&self, exe_path: &str, args: &[String]) -> Result<Child>;
    fn close_game(&self, process_name: &str, timeout_secs: f64, force: bool) -> bool;
}

#[derive(Debug, Default, Clone)]
pub struct WindowController;

impl WindowBackend for WindowController {
    fn find_game_window(
        &self,
        process_name: &str,
        title_keywords: &[String],
    ) -> Option<WindowRect> {
        WindowController::find_game_window(self, process_name, title_keywords)
    }

    fn refresh_rect(&self, hwnd_val: isize) -> Option<WindowRect> {
        WindowController::refresh_rect(self, hwnd_val)
    }

    fn activate(&self, hwnd_val: isize) -> bool {
        WindowController::activate(self, hwnd_val)
    }

    fn launch_game(&self, exe_path: &str, args: &[String]) -> Result<Child> {
        WindowController::launch_game(self, exe_path, args)
    }

    fn close_game(&self, process_name: &str, timeout_secs: f64, force: bool) -> bool {
        WindowController::close_game(self, process_name, timeout_secs, force)
    }
}

impl WindowController {
    pub fn find_game_window(
        &self,
        process_name: &str,
        title_keywords: &[String],
    ) -> Option<WindowRect> {
        let mut ctx = EnumSearchCtx {
            process_name: process_name.trim().to_string(),
            title_keywords: title_keywords.to_vec(),
            results: Vec::new(),
        };
        unsafe {
            let _ = EnumWindows(
                Some(enum_windows_cb),
                LPARAM(&mut ctx as *mut EnumSearchCtx as isize),
            );
        }
        ctx.results
            .sort_by_key(|r| std::cmp::Reverse(r.width as i64 * r.height as i64));
        ctx.results.into_iter().next()
    }

    pub fn refresh_rect(&self, hwnd_val: isize) -> Option<WindowRect> {
        if hwnd_val == 0 {
            return None;
        }
        let hwnd = HWND(hwnd_val as *mut _);
        unsafe {
            if !IsWindow(hwnd).as_bool() {
                return None;
            }
            let mut rc = RECT::default();
            if GetClientRect(hwnd, &mut rc).is_err() {
                return None;
            }
            let width = rc.right - rc.left;
            let height = rc.bottom - rc.top;
            if width <= 0 || height <= 0 {
                return None;
            }
            let mut pt = POINT { x: 0, y: 0 };
            if !ClientToScreen(hwnd, &mut pt).as_bool() {
                return None;
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            Some(WindowRect {
                left: pt.x,
                top: pt.y,
                width,
                height,
                hwnd: hwnd_val,
                title: get_window_title(hwnd),
                pid,
                is_elevated: is_pid_elevated(pid),
            })
        }
    }

    pub fn activate(&self, hwnd_val: isize) -> bool {
        if hwnd_val == 0 {
            return false;
        }
        let hwnd = HWND(hwnd_val as *mut _);
        unsafe {
            if IsIconic(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_RESTORE);
            } else {
                let _ = ShowWindow(hwnd, SW_SHOW);
            }
            let fg = GetForegroundWindow();
            if fg == hwnd {
                return true;
            }
            let cur_tid = GetCurrentThreadId();
            let fg_tid = if !fg.is_invalid() {
                GetWindowThreadProcessId(fg, None)
            } else {
                0
            };
            let attached = if fg_tid != 0 && fg_tid != cur_tid {
                AttachThreadInput(cur_tid, fg_tid, true).as_bool()
            } else {
                false
            };
            let _ = BringWindowToTop(hwnd);
            let ok = SetForegroundWindow(hwnd).as_bool();
            if attached {
                let _ = AttachThreadInput(cur_tid, fg_tid, false);
            }
            ok || GetForegroundWindow() == hwnd
        }
    }

    pub fn launch_game(&self, exe_path: &str, args: &[String]) -> Result<Child> {
        let p = Path::new(exe_path);
        if !p.is_file() {
            return Err(anyhow!("找不到游戏可执行文件: {}", exe_path));
        }
        let parent = p.parent().unwrap_or_else(|| Path::new("."));
        let child = Command::new(p).args(args).current_dir(parent).spawn()?;
        Ok(child)
    }

    pub fn is_process_running(&self, process_name: &str) -> bool {
        !self.find_pids_by_name(process_name).is_empty()
    }

    fn find_pids_by_name(&self, process_name: &str) -> Vec<u32> {
        let mut ctx = EnumSearchCtx {
            process_name: process_name.trim().to_string(),
            title_keywords: vec![],
            results: Vec::new(),
        };
        unsafe {
            let _ = EnumWindows(
                Some(enum_windows_cb),
                LPARAM(&mut ctx as *mut EnumSearchCtx as isize),
            );
        }
        let mut pids: Vec<u32> = ctx.results.into_iter().map(|r| r.pid).collect();
        pids.sort_unstable();
        pids.dedup();
        pids
    }

    pub fn close_game(&self, process_name: &str, timeout_secs: f64, force: bool) -> bool {
        let mut ctx = EnumSearchCtx {
            process_name: process_name.trim().to_string(),
            title_keywords: vec![],
            results: Vec::new(),
        };
        unsafe {
            let _ = EnumWindows(
                Some(enum_windows_cb),
                LPARAM(&mut ctx as *mut EnumSearchCtx as isize),
            );
            for rect in &ctx.results {
                let _ = PostMessageW(HWND(rect.hwnd as *mut _), WM_CLOSE, None, None);
            }
        }

        let deadline = Instant::now() + Duration::from_secs_f64(timeout_secs.max(0.5));
        while Instant::now() < deadline {
            if !self.is_process_running(process_name) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(350));
        }

        if !force {
            return !self.is_process_running(process_name);
        }

        for pid in self.find_pids_by_name(process_name) {
            unsafe {
                if let Ok(handle) = OpenProcess(PROCESS_TERMINATE, false, pid) {
                    let _ = TerminateProcess(handle, 0);
                    let _ = CloseHandle(handle);
                }
            }
        }
        std::thread::sleep(Duration::from_millis(400));
        !self.is_process_running(process_name)
    }
}
