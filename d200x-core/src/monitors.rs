//! Enable / disable (attach / detach) individual monitors, like Win+P but per monitor.
//! Windows only, through the CCD display-config API (QueryDisplayConfig / SetDisplayConfig).
//!
//! A monitor is named by a short id taken from its device path, e.g. `DEL40F7-UID4352`
//! (EDID product id + connector instance), which stays the same across reboots and
//! does not depend on the order Windows lists the displays in.

use anyhow::{anyhow, Result};

#[derive(Debug, Clone, PartialEq)]
pub struct Monitor {
    /// Stable short id, e.g. `DEL40F7-UID4352`.
    pub id: String,
    /// Friendly name from the EDID, e.g. `DELL U2720Q` (may be empty for some panels).
    pub name: String,
    /// Part of the desktop right now.
    pub active: bool,
    /// Desktop origin (0,0) sits on this monitor.
    pub primary: bool,
}

impl Monitor {
    /// Name for buttons and labels.
    pub fn title(&self) -> String {
        if self.name.is_empty() {
            self.id.clone()
        } else {
            self.name.clone()
        }
    }
}

/// Short id from a monitor device path like
/// `\\?\DISPLAY#DEL40F7#5&1a2b3c4d&0&UID4352#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}`.
pub fn short_id(device_path: &str) -> Option<String> {
    let mut parts = device_path.split('#');
    let _ = parts.next()?;
    let hw = parts.next()?;
    let inst = parts.next()?;
    let uid = inst.rsplit('&').next().unwrap_or(inst);
    let id: String = format!("{hw}-{uid}").chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').collect();
    (!hw.is_empty()).then_some(id)
}

/// The connected monitors, enabled or not.
pub fn list() -> Result<Vec<Monitor>> {
    imp::list()
}

/// Turn a monitor on (`Some(true)`), off (`Some(false)`) or toggle it (`None`).
/// `which` is an id from `list`, a friendly name, or a 1-based number in list order.
/// Returns the new state. Refuses to turn off the last enabled monitor.
pub fn set(which: &str, on: Option<bool>) -> Result<bool> {
    imp::set(which, on)
}

fn find<'a>(mons: &'a [Monitor], which: &str) -> Result<&'a Monitor> {
    let w = which.trim();
    if let Some(m) = mons.iter().find(|m| m.id.eq_ignore_ascii_case(w)) {
        return Ok(m);
    }
    if let Some(m) = mons.iter().find(|m| !m.name.is_empty() && m.name.eq_ignore_ascii_case(w)) {
        return Ok(m);
    }
    if let Ok(n) = w.parse::<usize>() {
        if let Some(m) = n.checked_sub(1).and_then(|i| mons.get(i)) {
            return Ok(m);
        }
    }
    Err(anyhow!("monitor \"{w}\" not connected (have: {})", mons.iter().map(|m| m.id.as_str()).collect::<Vec<_>>().join(", ")))
}

#[cfg(windows)]
mod imp {
    use super::{find, short_id, Monitor};
    use anyhow::{anyhow, Result};
    use windows_sys::Win32::Devices::Display::*;
    use windows_sys::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS, LUID};

    const PATH_ACTIVE: u32 = 0x1;
    const IDX_INVALID: u32 = 0xffff_ffff;

    struct Config {
        paths: Vec<DISPLAYCONFIG_PATH_INFO>,
        modes: Vec<DISPLAYCONFIG_MODE_INFO>,
    }

    fn query(flags: u32) -> Result<Config> {
        unsafe {
            loop {
                let (mut np, mut nm) = (0u32, 0u32);
                let r = GetDisplayConfigBufferSizes(flags, &mut np, &mut nm);
                if r != ERROR_SUCCESS {
                    return Err(anyhow!("GetDisplayConfigBufferSizes failed ({r})"));
                }
                let mut paths: Vec<DISPLAYCONFIG_PATH_INFO> = vec![std::mem::zeroed(); np as usize];
                let mut modes: Vec<DISPLAYCONFIG_MODE_INFO> = vec![std::mem::zeroed(); nm as usize];
                let r = QueryDisplayConfig(flags, &mut np, paths.as_mut_ptr(), &mut nm, modes.as_mut_ptr(), std::ptr::null_mut());
                if r == ERROR_INSUFFICIENT_BUFFER {
                    continue; // a display came or went in between
                }
                if r != ERROR_SUCCESS {
                    return Err(anyhow!("QueryDisplayConfig failed ({r})"));
                }
                paths.truncate(np as usize);
                modes.truncate(nm as usize);
                return Ok(Config { paths, modes });
            }
        }
    }

    fn same(a: LUID, b: LUID) -> bool {
        a.LowPart == b.LowPart && a.HighPart == b.HighPart
    }

    type Target = (LUID, u32);

    fn target(p: &DISPLAYCONFIG_PATH_INFO) -> Target {
        (p.targetInfo.adapterId, p.targetInfo.id)
    }

    fn same_target(a: Target, b: Target) -> bool {
        same(a.0, b.0) && a.1 == b.1
    }

    fn wide(s: &[u16]) -> String {
        let n = s.iter().position(|&c| c == 0).unwrap_or(s.len());
        String::from_utf16_lossy(&s[..n])
    }

    /// (short id, friendly name) of a target.
    fn target_name(t: Target) -> (String, String) {
        unsafe {
            let mut n: DISPLAYCONFIG_TARGET_DEVICE_NAME = std::mem::zeroed();
            n.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME;
            n.header.size = std::mem::size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32;
            n.header.adapterId = t.0;
            n.header.id = t.1;
            if DisplayConfigGetDeviceInfo(&mut n.header) != 0 {
                return (format!("T{}", t.1), String::new());
            }
            let path = wide(&n.monitorDevicePath);
            (short_id(&path).unwrap_or_else(|| format!("T{}", t.1)), wide(&n.monitorFriendlyDeviceName))
        }
    }

    fn source_origin(cfg: &Config, p: &DISPLAYCONFIG_PATH_INFO) -> Option<(i32, i32)> {
        unsafe {
            let idx = p.sourceInfo.Anonymous.modeInfoIdx;
            let m = cfg.modes.get(idx as usize)?;
            (m.infoType == DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE).then(|| (m.Anonymous.sourceMode.position.x, m.Anonymous.sourceMode.position.y))
        }
    }

    /// Connected targets with their ids, in the order Windows reports them.
    fn targets(all: &Config, active: &Config) -> Vec<(Target, Monitor)> {
        let mut out: Vec<(Target, Monitor)> = Vec::new();
        for p in &all.paths {
            let t = target(p);
            if p.targetInfo.targetAvailable == 0 || out.iter().any(|(o, _)| same_target(*o, t)) {
                continue;
            }
            let (id, name) = target_name(t);
            let act = active.paths.iter().find(|a| same_target(target(a), t));
            let primary = act.and_then(|a| source_origin(active, a)) == Some((0, 0));
            out.push((t, Monitor { id, name, active: act.is_some(), primary }));
        }
        out
    }

    pub fn list() -> Result<Vec<Monitor>> {
        let all = query(QDC_ALL_PATHS)?;
        let active = query(QDC_ONLY_ACTIVE_PATHS)?;
        Ok(targets(&all, &active).into_iter().map(|(_, m)| m).collect())
    }

    /// Apply a set of active paths. First as a topology, so Windows restores the layout and
    /// resolution it remembers for that set of monitors (what Win+P does); if it has none,
    /// with the supplied modes and Windows filling in whatever is missing.
    fn apply(paths: &[DISPLAYCONFIG_PATH_INFO], modes: &[DISPLAYCONFIG_MODE_INFO]) -> Result<()> {
        let mut topo = paths.to_vec();
        for p in &mut topo {
            p.flags |= PATH_ACTIVE;
            p.sourceInfo.Anonymous.modeInfoIdx = IDX_INVALID;
            p.targetInfo.Anonymous.modeInfoIdx = IDX_INVALID;
        }
        unsafe {
            let r = SetDisplayConfig(topo.len() as u32, topo.as_ptr(), 0, std::ptr::null(), SDC_APPLY | SDC_TOPOLOGY_SUPPLIED | SDC_ALLOW_PATH_ORDER_CHANGES);
            if r == 0 {
                return Ok(());
            }
            let r2 = SetDisplayConfig(paths.len() as u32, paths.as_ptr(), modes.len() as u32, modes.as_ptr(), SDC_APPLY | SDC_USE_SUPPLIED_DISPLAY_CONFIG | SDC_ALLOW_CHANGES | SDC_SAVE_TO_DATABASE);
            if r2 == 0 {
                return Ok(());
            }
            Err(anyhow!("SetDisplayConfig failed ({r} / {r2})"))
        }
    }

    pub fn set(which: &str, on: Option<bool>) -> Result<bool> {
        let all = query(QDC_ALL_PATHS)?;
        let active = query(QDC_ONLY_ACTIVE_PATHS)?;
        let tg = targets(&all, &active);
        let mons: Vec<Monitor> = tg.iter().map(|(_, m)| m.clone()).collect();
        let m = find(&mons, which)?;
        let t = tg.iter().find(|(_, x)| x.id == m.id).map(|(t, _)| *t).unwrap();
        let want = on.unwrap_or(!m.active);
        if want == m.active {
            return Ok(want);
        }
        if !want {
            if mons.iter().filter(|x| x.active).count() <= 1 {
                return Err(anyhow!("{} is the only enabled monitor", m.title()));
            }
            let keep: Vec<DISPLAYCONFIG_PATH_INFO> = active.paths.iter().filter(|p| !same_target(target(p), t)).copied().collect();
            let mut modes = active.modes.clone();
            // the desktop origin must stay on a monitor: shift the rest when the primary goes
            if m.primary {
                if let Some((dx, dy)) = keep.first().and_then(|p| source_origin(&active, p)) {
                    for md in modes.iter_mut().filter(|md| md.infoType == DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE) {
                        unsafe {
                            md.Anonymous.sourceMode.position.x -= dx;
                            md.Anonymous.sourceMode.position.y -= dy;
                        }
                    }
                }
            }
            apply(&keep, &modes)?;
        } else {
            // an inactive path to this monitor from a source (output) nobody else uses
            let used = |p: &DISPLAYCONFIG_PATH_INFO| active.paths.iter().any(|a| same(a.sourceInfo.adapterId, p.sourceInfo.adapterId) && a.sourceInfo.id == p.sourceInfo.id);
            let mut new = *all
                .paths
                .iter()
                .find(|p| same_target(target(p), t) && !used(p))
                .ok_or_else(|| anyhow!("no free graphics output for {}", m.title()))?;
            new.flags |= PATH_ACTIVE;
            new.sourceInfo.Anonymous.modeInfoIdx = IDX_INVALID;
            new.targetInfo.Anonymous.modeInfoIdx = IDX_INVALID;
            let mut paths = active.paths.clone();
            paths.push(new);
            apply(&paths, &active.modes)?;
        }
        Ok(want)
    }
}

#[cfg(not(windows))]
mod imp {
    use super::Monitor;
    use anyhow::{anyhow, Result};
    pub fn list() -> Result<Vec<Monitor>> {
        Err(anyhow!("monitor control is only implemented on Windows"))
    }
    pub fn set(_which: &str, _on: Option<bool>) -> Result<bool> {
        Err(anyhow!("monitor control is only implemented on Windows"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_id_from_device_path() {
        assert_eq!(short_id(r"\\?\DISPLAY#DEL40F7#5&1a2b3c4d&0&UID4352#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}").as_deref(), Some("DEL40F7-UID4352"));
        assert_eq!(short_id(""), None);
    }

    #[test]
    fn find_by_id_name_or_number() {
        let m = |id: &str, name: &str| Monitor { id: id.into(), name: name.into(), active: true, primary: false };
        let v = vec![m("AAA-UID1", "Left"), m("BBB-UID2", "")];
        assert_eq!(find(&v, "bbb-uid2").unwrap().id, "BBB-UID2");
        assert_eq!(find(&v, "left").unwrap().id, "AAA-UID1");
        assert_eq!(find(&v, "2").unwrap().id, "BBB-UID2");
        assert!(find(&v, "3").is_err());
    }
}
