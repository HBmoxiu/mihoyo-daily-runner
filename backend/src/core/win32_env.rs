use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HANDLE, MAX_PATH};
use windows::Win32::Security::{
    GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY,
};
use windows::Win32::System::Registry::{
    RegCloseKey, RegEnumKeyExW, RegEnumValueW, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER,
    HKEY_LOCAL_MACHINE, KEY_READ, REG_EXPAND_SZ, REG_SZ,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::Win32::UI::HiDpi::{
    GetDpiForSystem, SetProcessDpiAwareness, SetProcessDpiAwarenessContext,
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, PROCESS_PER_MONITOR_DPI_AWARE,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, SetProcessDPIAware, SM_CXSCREEN, SM_CYSCREEN, SW_SHOWNORMAL,
};

use crate::games::GameSpec;
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DpiInfo {
    pub width: i32,
    pub height: i32,
    pub dpi: u32,
    pub scale_percent: u32,
    pub awareness_mode: String,
}

static DPI_AWARENESS_MODE: OnceLock<String> = OnceLock::new();

/// Enables process DPI awareness and caches the resulting awareness mode.
pub fn enable_dpi_awareness() -> String {
    let mode = unsafe {
        if SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2).is_ok() {
            "per_monitor_v2".to_string()
        } else if SetProcessDpiAwareness(PROCESS_PER_MONITOR_DPI_AWARE).is_ok() {
            "per_monitor_v1".to_string()
        } else if SetProcessDPIAware().as_bool() {
            "system_aware".to_string()
        } else {
            "unaware".to_string()
        }
    };
    let _ = DPI_AWARENESS_MODE.set(mode.clone());
    mode
}

/// Returns the cached process DPI awareness mode, or `"unknown"` before initialization.
pub fn current_dpi_awareness_mode() -> String {
    DPI_AWARENESS_MODE
        .get()
        .cloned()
        .unwrap_or_else(|| "unknown".to_string())
}

pub fn get_dpi_info(awareness_mode: impl Into<String>) -> DpiInfo {
    unsafe {
        let width = GetSystemMetrics(SM_CXSCREEN);
        let height = GetSystemMetrics(SM_CYSCREEN);
        let dpi = match GetDpiForSystem() {
            0 => 96,
            v => v,
        };
        let scale_percent = ((dpi as f64 / 96.0) * 100.0).round() as u32;
        DpiInfo {
            width,
            height,
            dpi,
            scale_percent,
            awareness_mode: awareness_mode.into(),
        }
    }
}

pub fn is_admin() -> bool {
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let mut elevation = TOKEN_ELEVATION::default();
        let mut ret_len = 0u32;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            Some(&mut elevation as *mut _ as *mut _),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut ret_len,
        )
        .is_ok();
        let _ = CloseHandle(token);
        ok && elevation.TokenIsElevated != 0
    }
}

pub fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn relaunch_as_admin(exe_override: Option<&str>, args: &[String]) -> Result<()> {
    let exe_path = match exe_override {
        Some(p) if !p.trim().is_empty() => PathBuf::from(p),
        _ => std::env::current_exe()?,
    };
    let cwd = exe_path
        .parent()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_else(|| ".".to_string());

    let quoted_args: Vec<String> = args
        .iter()
        .map(|a| {
            if a.contains(' ') || a.contains('"') {
                format!("\"{}\"", a.replace('"', "\\\""))
            } else {
                a.clone()
            }
        })
        .collect();
    let params_str = quoted_args.join(" ");

    let verb = to_wide_null("runas");
    let file = to_wide_null(&exe_path.to_string_lossy());
    let params = to_wide_null(&params_str);
    let dir = to_wide_null(&cwd);

    unsafe {
        let hinst = ShellExecuteW(
            None,
            PCWSTR(verb.as_ptr()),
            PCWSTR(file.as_ptr()),
            if params_str.is_empty() {
                PCWSTR::null()
            } else {
                PCWSTR(params.as_ptr())
            },
            PCWSTR(dir.as_ptr()),
            SW_SHOWNORMAL,
        );
        if (hinst.0 as isize) <= 32 {
            return Err(anyhow!(
                "UAC 提权请求被拒绝或失败 (ShellExecuteW 返回 {:?})",
                hinst.0
            ));
        }
    }
    Ok(())
}

fn match_exe_from_text(text: &str, exe_name: &str, dir_hints: &[String]) -> Option<String> {
    let mut cleaned = text.trim().trim_matches('"').trim_matches('\'').to_string();
    if cleaned.is_empty() {
        return None;
    }
    if cleaned.contains(',') && !cleaned.to_ascii_lowercase().ends_with(".exe") {
        if let Some((head, _)) = cleaned.split_once(',') {
            cleaned = head.trim().trim_matches('"').to_string();
        }
    }
    let p = Path::new(&cleaned);
    if p.is_file() {
        if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
            if name.eq_ignore_ascii_case(exe_name) {
                return Some(p.to_string_lossy().to_string());
            }
        }
    }
    if p.is_dir() {
        let direct = p.join(exe_name);
        if direct.is_file() {
            return Some(direct.to_string_lossy().to_string());
        }
        for hint in dir_hints {
            let cand = p.join(hint).join(exe_name);
            if cand.is_file() {
                return Some(cand.to_string_lossy().to_string());
            }
        }
    }
    None
}

fn inspect_reg_key(
    root: HKEY,
    subkey: &str,
    depth: usize,
    specs: &[GameSpec],
    found: &mut HashMap<String, String>,
) {
    if found.len() >= specs.len() || depth > 3 {
        return;
    }
    let wide_sub = to_wide_null(subkey);
    let mut hkey = HKEY::default();
    unsafe {
        if RegOpenKeyExW(root, PCWSTR(wide_sub.as_ptr()), 0, KEY_READ, &mut hkey).is_err() {
            return;
        }
        // Enumerate values
        let mut idx = 0u32;
        loop {
            let mut name_buf = vec![0u16; MAX_PATH as usize];
            let mut name_len = name_buf.len() as u32;
            let mut val_type = 0u32;
            let mut data_buf = vec![0u8; 2048];
            let mut data_len = data_buf.len() as u32;
            let res = RegEnumValueW(
                hkey,
                idx,
                PWSTR(name_buf.as_mut_ptr()),
                &mut name_len,
                None,
                Some(&mut val_type),
                Some(data_buf.as_mut_ptr()),
                Some(&mut data_len),
            );
            if res.is_err() {
                break;
            }
            if val_type == REG_SZ.0 || val_type == REG_EXPAND_SZ.0 {
                let u16_len = (data_len as usize) / 2;
                let u16_slice: Vec<u16> = data_buf[..u16_len * 2]
                    .chunks_exact(2)
                    .map(|c| u16::from_le_bytes([c[0], c[1]]))
                    .take_while(|&w| w != 0)
                    .collect();
                let val_str = String::from_utf16_lossy(&u16_slice);
                for spec in specs {
                    if !found.contains_key(&spec.game_id) {
                        if let Some(hit) =
                            match_exe_from_text(&val_str, &spec.process_name, &spec.registry_dir_hints)
                        {
                            found.insert(spec.game_id.clone(), hit);
                        }
                    }
                }
            }
            idx += 1;
        }

        // Enumerate subkeys
        let mut k_idx = 0u32;
        loop {
            let mut kname_buf = vec![0u16; MAX_PATH as usize];
            let mut kname_len = kname_buf.len() as u32;
            let res = RegEnumKeyExW(
                hkey,
                k_idx,
                PWSTR(kname_buf.as_mut_ptr()),
                &mut kname_len,
                None,
                PWSTR::null(),
                None,
                None,
            );
            if res.is_err() {
                break;
            }
            let child = String::from_utf16_lossy(&kname_buf[..kname_len as usize]);
            let next_path = if subkey.is_empty() {
                child
            } else {
                format!("{}\\{}", subkey, child)
            };
            inspect_reg_key(root, &next_path, depth + 1, specs, found);
            k_idx += 1;
        }

        let _ = RegCloseKey(hkey);
    }
}

pub fn discover_game_paths(specs: &[GameSpec]) -> HashMap<String, String> {
    let mut found = HashMap::new();
    if specs.is_empty() {
        return found;
    }

    let subkeys = [
        r"Software\miHoYo\HYP",
        r"Software\miHoYo\HYP\1_1",
        r"Software\Microsoft\Windows\CurrentVersion\Uninstall",
        r"Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall",
    ];
    for root in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        for sub in subkeys {
            inspect_reg_key(root, sub, 0, specs, &mut found);
        }
    }

    for spec in specs {
        if found.contains_key(&spec.game_id) {
            continue;
        }
        for drive in ['C', 'D', 'E', 'F'] {
            let root = format!("{drive}:\\");
            if !Path::new(&root).exists() {
                continue;
            }
            for rel in &spec.discovery_subdirs {
                let cand = Path::new(&root).join(rel);
                if cand.is_file() {
                    found.insert(spec.game_id.clone(), cand.to_string_lossy().to_string());
                    break;
                }
            }
            if found.contains_key(&spec.game_id) {
                break;
            }
        }
    }

    found
}
