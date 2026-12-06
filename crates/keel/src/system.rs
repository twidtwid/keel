use crate::actions::reset_child_signals;
use anyhow::{Context, Result};
use keel_render::SystemHudModel;
use nix::fcntl::{FcntlArg, OFlag, fcntl};
use nix::unistd::{pipe, read, write};
use std::fs;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::process::{Command, Stdio};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

const SYSTEM_POLL_INTERVAL: Duration = Duration::from_millis(1500);

#[derive(Debug, Clone, Default)]
pub struct SystemTelemetry {
    pub active_workspace: Option<i32>,
    pub occupied_workspaces: Vec<i32>,
    pub cpu_percent: u8,
    pub temp_c: Option<u8>,
    pub mem_used_gib: f32,
    pub mem_total_gib: f32,
    pub nightlight_on: bool,
}

#[derive(Debug, Default)]
struct SharedSystem {
    active: bool,
    shutdown: bool,
    kick_seq: u64,
    snapshot: SystemTelemetry,
}

/// Non-blocking background collector for `ScreenLayout::System`.
/// Sleeps at 0% CPU whenever no connected screen is showing the System HUD.
pub struct SystemService {
    shared: Arc<(Mutex<SharedSystem>, Condvar)>,
    wake_read: OwnedFd,
    thread: Option<JoinHandle<()>>,
}

impl SystemService {
    pub fn new() -> Result<Self> {
        let (wake_read, wake_write) = pipe().context("failed to create system wakeup pipe")?;
        set_nonblock_cloexec(&wake_read)?;
        set_nonblock_cloexec(&wake_write)?;

        let shared = Arc::new((Mutex::new(SharedSystem::default()), Condvar::new()));
        let wake_tx = Arc::new(wake_write);
        let worker_shared = Arc::clone(&shared);
        let thread = thread::Builder::new()
            .name("keel-sys".to_string())
            .spawn(move || system_worker_loop(worker_shared, wake_tx))
            .context("failed to spawn keel-sys thread")?;

        Ok(Self {
            shared,
            wake_read,
            thread: Some(thread),
        })
    }

    pub fn wakeup_fd(&self) -> BorrowedFd<'_> {
        self.wake_read.as_fd()
    }

    pub fn drain_wakeup(&self) -> bool {
        let mut buf = [0u8; 64];
        let mut got = false;
        while let Ok(n) = read(&self.wake_read, &mut buf) {
            if n == 0 {
                break;
            }
            got = true;
        }
        got
    }

    pub fn set_active(&self, active: bool) {
        let (lock, cvar) = &*self.shared;
        let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
        if st.active == active {
            return;
        }
        st.active = active;
        if active {
            st.kick_seq = st.kick_seq.wrapping_add(1);
        }
        drop(st);
        cvar.notify_all();
    }

    pub fn kick(&self) {
        let (lock, cvar) = &*self.shared;
        let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
        if !st.active {
            return;
        }
        st.kick_seq = st.kick_seq.wrapping_add(1);
        drop(st);
        cvar.notify_all();
    }

    #[must_use]
    pub fn snapshot(&self) -> SystemTelemetry {
        let (lock, _) = &*self.shared;
        lock.lock()
            .unwrap_or_else(|e| e.into_inner())
            .snapshot
            .clone()
    }
}

impl Drop for SystemService {
    fn drop(&mut self) {
        let (lock, cvar) = &*self.shared;
        if let Ok(mut st) = lock.lock() {
            st.shutdown = true;
            st.active = false;
        }
        cvar.notify_all();
        if let Some(h) = self.thread.take() {
            let _ = h.join();
        }
    }
}

/// Synchronously gather a live System HUD snapshot for `keel preview --page System`.
#[must_use]
pub fn fetch_live_preview_system(
    dnd_on: bool,
    rgb_style: String,
    focus_running: bool,
    focus_remaining_secs: u32,
    focus_total_secs: u32,
) -> SystemHudModel {
    let (mem_used_gib, mem_total_gib) = read_meminfo().unwrap_or((0.0, 0.0));
    let (active_workspace, occupied_workspaces) = query_hyprland_workspaces();
    let temp_c = read_soc_temp_c();
    let nightlight_on = query_nightlight_enabled().unwrap_or(false);
    SystemHudModel {
        active_workspace: active_workspace.or(Some(1)),
        occupied_workspaces: if occupied_workspaces.is_empty() {
            vec![1, 2, 3]
        } else {
            occupied_workspaces
        },
        cpu_percent: 18,
        temp_c,
        mem_used_gib,
        mem_total_gib,
        focus_running,
        focus_remaining_secs,
        focus_total_secs,
        nightlight_on,
        dnd_on,
        rgb_style,
    }
}

fn system_worker_loop(shared: Arc<(Mutex<SharedSystem>, Condvar)>, wake_tx: Arc<OwnedFd>) {
    let (lock, cvar) = &*shared;
    let mut prev_cpu: Option<(u64, u64)> = read_proc_stat();
    let mut seen_kick: u64 = 0;

    loop {
        let (active, shutdown, last_kick, kicked) = {
            let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
            while !st.active && !st.shutdown {
                st = cvar.wait(st).unwrap_or_else(|e| e.into_inner());
            }
            if st.shutdown {
                return;
            }
            let kicked = st.kick_seq != seen_kick;
            seen_kick = st.kick_seq;
            (st.active, st.shutdown, st.kick_seq, kicked)
        };
        if shutdown || !active {
            continue;
        }
        if kicked {
            // Brief settle so detached `hyprctl dispatch` completes before we query active workspace
            thread::sleep(Duration::from_millis(75));
        }

        let cur_cpu = read_proc_stat();
        let cpu_percent = match (prev_cpu, cur_cpu) {
            (Some(a), Some(b)) => compute_cpu_percent(a, b),
            _ => 0,
        };
        prev_cpu = cur_cpu;

        let (mem_used_gib, mem_total_gib) = read_meminfo().unwrap_or((0.0, 0.0));
        let temp_c = read_soc_temp_c();
        let (active_workspace, occupied_workspaces) = query_hyprland_workspaces();
        let nightlight_on = query_nightlight_enabled().unwrap_or(false);

        let next = SystemTelemetry {
            active_workspace,
            occupied_workspaces,
            cpu_percent,
            temp_c,
            mem_used_gib,
            mem_total_gib,
            nightlight_on,
        };

        {
            let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
            if st.shutdown {
                return;
            }
            st.snapshot = next;
        }
        let _ = write(&wake_tx, &[1u8]);

        let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
        if !st.shutdown && st.active && st.kick_seq == last_kick {
            let (guard, _) = cvar
                .wait_timeout(st, SYSTEM_POLL_INTERVAL)
                .unwrap_or_else(|e| e.into_inner());
            st = guard;
        }
        if st.shutdown {
            return;
        }
    }
}

fn set_nonblock_cloexec(fd: &OwnedFd) -> Result<()> {
    let flags = OFlag::from_bits_truncate(fcntl(fd, FcntlArg::F_GETFL)?);
    fcntl(fd, FcntlArg::F_SETFL(flags | OFlag::O_NONBLOCK))?;
    fcntl(fd, FcntlArg::F_SETFD(nix::fcntl::FdFlag::FD_CLOEXEC))?;
    Ok(())
}

fn read_proc_stat() -> Option<(u64, u64)> {
    let raw = fs::read_to_string("/proc/stat").ok()?;
    parse_proc_stat_line(raw.lines().next()?)
}

fn parse_proc_stat_line(line: &str) -> Option<(u64, u64)> {
    let mut parts = line.split_whitespace();
    if parts.next()? != "cpu" {
        return None;
    }
    let vals: Vec<u64> = parts.filter_map(|p| p.parse::<u64>().ok()).collect();
    if vals.len() < 4 {
        return None;
    }
    let idle = vals[3].saturating_add(vals.get(4).copied().unwrap_or(0));
    let total: u64 = vals.iter().copied().sum();
    Some((idle, total))
}

fn compute_cpu_percent(prev: (u64, u64), cur: (u64, u64)) -> u8 {
    let d_total = cur.1.saturating_sub(prev.1);
    let d_idle = cur.0.saturating_sub(prev.0);
    if d_total == 0 {
        return 0;
    }
    let busy = d_total.saturating_sub(d_idle);
    ((busy as f64 / d_total as f64) * 100.0)
        .round()
        .clamp(0.0, 100.0) as u8
}

fn read_meminfo() -> Option<(f32, f32)> {
    let raw = fs::read_to_string("/proc/meminfo").ok()?;
    parse_meminfo(&raw)
}

fn parse_meminfo(raw: &str) -> Option<(f32, f32)> {
    let mut total_kb = None;
    let mut avail_kb = None;
    for line in raw.lines() {
        if let Some(rest) = line.strip_prefix("MemTotal:") {
            total_kb = rest
                .split_whitespace()
                .next()
                .and_then(|v| v.parse::<u64>().ok());
        } else if let Some(rest) = line.strip_prefix("MemAvailable:") {
            avail_kb = rest
                .split_whitespace()
                .next()
                .and_then(|v| v.parse::<u64>().ok());
        }
    }
    let total = total_kb?;
    let avail = avail_kb.unwrap_or(0).min(total);
    let used = total - avail;
    let gib = 1024.0 * 1024.0;
    Some((used as f32 / gib, total as f32 / gib))
}

fn read_soc_temp_c() -> Option<u8> {
    let entries = fs::read_dir("/sys/class/thermal").ok()?;
    let mut best: Option<i32> = None;
    for entry in entries.flatten() {
        let p = entry.path();
        let name = entry.file_name();
        if !name.to_string_lossy().starts_with("thermal_zone") {
            continue;
        }
        let Ok(raw) = fs::read_to_string(p.join("temp")) else {
            continue;
        };
        let Ok(millic) = raw.trim().parse::<i32>() else {
            continue;
        };
        let c = millic / 1000;
        if (15..=115).contains(&c) {
            best = Some(best.map_or(c, |b| b.max(c)));
        }
    }
    best.map(|c| c as u8)
}

fn query_hyprland_workspaces() -> (Option<i32>, Vec<i32>) {
    let mut active_cmd = Command::new("hyprctl");
    active_cmd
        .args(["activeworkspace", "-j"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    reset_child_signals(&mut active_cmd);
    let active_json = active_cmd
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| serde_json::from_slice::<serde_json::Value>(&o.stdout).ok());
    let active_id = active_json
        .as_ref()
        .and_then(|v| v.get("id").and_then(serde_json::Value::as_i64))
        .map(|id| id as i32);
    let active_monitor = active_json
        .as_ref()
        .and_then(|v| v.get("monitor").and_then(serde_json::Value::as_str))
        .map(str::to_string);

    let mut all_cmd = Command::new("hyprctl");
    all_cmd
        .args(["workspaces", "-j"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    reset_child_signals(&mut all_cmd);
    let raw_workspaces: Vec<(i32, Option<String>, i64)> = all_cmd
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| serde_json::from_slice::<serde_json::Value>(&o.stdout).ok())
        .and_then(|v| v.as_array().cloned())
        .map(|arr| {
            arr.iter()
                .filter_map(|w| {
                    let id = w.get("id")?.as_i64()? as i32;
                    let mon = w
                        .get("monitor")
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_string);
                    let wins = w
                        .get("windows")
                        .and_then(serde_json::Value::as_i64)
                        .unwrap_or(1);
                    Some((id, mon, wins))
                })
                .collect()
        })
        .unwrap_or_default();

    normalize_monitor_workspaces(active_id, active_monitor.as_deref(), &raw_workspaces)
}

/// Convert Hyprland's global workspace IDs into Omarchy's per-monitor 1..=10 slot numbers
/// (each monitor owns a 10-workspace block: 1..10, 11..20, 21..30, etc.), scoped to the
/// focused monitor so the Stream Deck matches the Omarchy bar 1:1.
fn normalize_monitor_workspaces(
    active_id: Option<i32>,
    active_monitor: Option<&str>,
    workspaces: &[(i32, Option<String>, i64)],
) -> (Option<i32>, Vec<i32>) {
    let to_slot = |id: i32| ((id - 1).rem_euclid(10)) + 1;
    let active_block = active_id.filter(|&id| id > 0).map(|id| (id - 1) / 10);
    let active_slot = active_id.filter(|&id| id > 0).map(to_slot);

    let mut occupied: Vec<i32> = workspaces
        .iter()
        .filter_map(|(id, mon, wins)| {
            if *id <= 0 || *wins <= 0 {
                return None;
            }
            if let Some(target_mon) = active_monitor {
                if mon.as_deref() != Some(target_mon) {
                    return None;
                }
            } else if let Some(blk) = active_block
                && (*id - 1) / 10 != blk
            {
                return None;
            }
            Some(to_slot(*id))
        })
        .collect();
    occupied.sort_unstable();
    occupied.dedup();
    (active_slot, occupied)
}

fn query_nightlight_enabled() -> Option<bool> {
    let mut cmd = Command::new("omarchy-toggle-nightlight");
    cmd.arg("--status")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    reset_child_signals(&mut cmd);
    let out = cmd.output().ok()?;
    if !out.status.success() {
        return None;
    }
    let val: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
    val.get("enabled").and_then(serde_json::Value::as_bool)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_proc_stat_and_computes_cpu_percentage() {
        let a = parse_proc_stat_line("cpu  100 0 100 800 0 0 0 0 0 0").unwrap();
        let b = parse_proc_stat_line("cpu  150 0 150 900 0 0 0 0 0 0").unwrap();
        // Delta total = 200, delta idle = 100 -> 50%
        assert_eq!(compute_cpu_percent(a, b), 50);
    }

    #[test]
    fn parses_meminfo_gib() {
        let raw = "MemTotal:       33554432 kB\nMemFree:         4194304 kB\nMemAvailable:   16777216 kB\n";
        let (used, total) = parse_meminfo(raw).unwrap();
        assert!((total - 32.0).abs() < 0.01);
        assert!((used - 16.0).abs() < 0.01);
    }

    #[test]
    fn normalizes_omarchy_per_monitor_workspace_blocks() {
        let workspaces = vec![
            (1, Some("eDP-1".to_string()), 2),
            (2, Some("eDP-1".to_string()), 1),
            (11, Some("DP-1".to_string()), 3),
            (12, Some("DP-1".to_string()), 2),
            (15, Some("DP-1".to_string()), 2),
            (-98, Some("DP-1".to_string()), 1),
        ];
        let (active, occ) = normalize_monitor_workspaces(Some(11), Some("DP-1"), &workspaces);
        assert_eq!(active, Some(1));
        assert_eq!(occ, vec![1, 2, 5]);
    }
}
