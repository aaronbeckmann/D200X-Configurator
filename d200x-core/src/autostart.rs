//! Start the PC agent at Windows sign-in: the `D200X Agent` value under
//! `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, pointing straight at `d200x-agent.exe`
//! (only the agent starts, not the configurator). Shared by the agent CLI and the configurator.
//!
//! Older configurators registered `d200x-configurator.exe --start-agent` under the same name;
//! `is_legacy` spots those so they can be rewritten.

use anyhow::{anyhow, Result};
use std::path::Path;

/// Value name in the Run key (the uninstaller removes it by this name too).
pub const RUN_VALUE: &str = "D200X Agent";

/// The registered command line, if autostart is on.
pub fn command() -> Option<String> {
    imp::get()
}

pub fn enabled() -> bool {
    command().is_some()
}

/// The entry starts the agent through the configurator (old style).
pub fn is_legacy(cmd: &str) -> bool {
    cmd.contains("--start-agent")
}

/// Register `agent` (path to d200x-agent.exe) to start at sign-in.
pub fn enable(agent: &Path) -> Result<()> {
    let agent = std::fs::canonicalize(agent).map_err(|e| anyhow!("{}: {e}", agent.display()))?;
    // canonicalize gives \\?\C:\...; Explorer's Run handling wants a plain path
    let s = agent.to_string_lossy();
    let plain = s.strip_prefix(r"\\?\").unwrap_or(&s);
    imp::set(&format!("\"{plain}\""))
}

pub fn disable() -> Result<()> {
    imp::delete()
}

#[cfg(windows)]
mod imp {
    use anyhow::{anyhow, Result};
    use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
    use windows_sys::Win32::System::Registry::{RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ};

    const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

    fn w(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub fn get() -> Option<String> {
        let (key, name) = (w(RUN_KEY), w(super::RUN_VALUE));
        let mut buf = vec![0u16; 1024];
        let mut len = (buf.len() * 2) as u32;
        let r = unsafe { RegGetValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buf.as_mut_ptr().cast(), &mut len) };
        if r != ERROR_SUCCESS {
            return None;
        }
        let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..n]))
    }

    pub fn set(cmd: &str) -> Result<()> {
        let (key, name, val) = (w(RUN_KEY), w(super::RUN_VALUE), w(cmd));
        let r = unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr(), REG_SZ, val.as_ptr().cast(), (val.len() * 2) as u32) };
        if r == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(anyhow!("writing the sign-in entry failed ({r})"))
        }
    }

    pub fn delete() -> Result<()> {
        let (key, name) = (w(RUN_KEY), w(super::RUN_VALUE));
        let r = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr()) };
        if r == ERROR_SUCCESS || r == ERROR_FILE_NOT_FOUND {
            Ok(())
        } else {
            Err(anyhow!("removing the sign-in entry failed ({r})"))
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use anyhow::{anyhow, Result};
    pub fn get() -> Option<String> {
        None
    }
    pub fn set(_cmd: &str) -> Result<()> {
        Err(anyhow!("autostart is only implemented on Windows"))
    }
    pub fn delete() -> Result<()> {
        Ok(())
    }
}
