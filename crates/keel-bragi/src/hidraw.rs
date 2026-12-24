use crate::profile::{BragiProfile, PROFILES};
use crate::protocol::{
    CMD_CLOSE_BUFFER, CMD_OPEN_FILE, CMD_READ_PROPERTY, CMD_SESSION, CMD_WRITE_BEGIN,
    CMD_WRITE_CONTINUE, CMD_WRITE_PROPERTY, OperatingMode, PROP_FIRMWARE_VERSION, ReplyMatch,
    STATUS_SESSION_EXPIRED, classify_reply, close_buffer_report, encode_frame_reports,
    open_live_file_report, parse_firmware_version, parse_session_id, read_property_report,
    set_operating_mode_report, start_session_report, stop_session_report,
};
use anyhow::{Context, Result, bail};
use keel_core::{DeviceId, HostControlState, Rgb, RgbDevice, RgbKind, RgbSpec};
use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::fd::{AsFd, AsRawFd, RawFd};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const REPLY_TIMEOUT: Duration = Duration::from_millis(500);
const WEB_HUB_YIELD_BACKOFF: Duration = Duration::from_secs(60);

/// Explicit lifecycle state for a Corsair Bragi RGB device.
///
/// Half-acquired steps (`AcquireStep`) live strictly inside `acquire()` so invalid
/// combinations (such as `buffer_open` without a session ID, or `Live` while `Yielded`)
/// are unrepresentable at rest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BragiState {
    Onboard,
    Live { sid: u8 },
    Yielded { until: Instant },
    Disconnected,
}

/// Local rollback progress during `HidrawBragiDevice::acquire()`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AcquireStep {
    SessionOpen { sid: u8 },
    HostMode { sid: u8 },
}

pub struct HidrawBragiDevice {
    profile: &'static BragiProfile,
    spec: RgbSpec,
    path: PathBuf,
    file: File,
    state: BragiState,
}

/// Discover all connected Corsair Bragi keyboards matching `PROFILES`.
pub fn discover() -> Vec<HidrawBragiDevice> {
    discover_excluding(&HashSet::new())
}

/// Discover connected Corsair Bragi keyboards matching `PROFILES`, skipping any
/// device node path already in `skip_paths` before opening it.
pub fn discover_excluding(skip_paths: &HashSet<PathBuf>) -> Vec<HidrawBragiDevice> {
    let mut found = Vec::new();
    let Ok(entries) = fs::read_dir("/sys/class/hidraw") else {
        return found;
    };

    let mut names: Vec<String> = entries
        .filter_map(|e| e.ok())
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    names.sort();

    for name in names {
        let dev_path = PathBuf::from("/dev").join(&name);
        if skip_paths.contains(&dev_path) {
            continue;
        }
        let sys = Path::new("/sys/class/hidraw").join(&name).join("device");
        let Ok(uevent) = fs::read_to_string(sys.join("uevent")) else {
            continue;
        };
        let Some(profile) = PROFILES
            .iter()
            .find(|p| matches_uevent(&uevent, p.vid, p.pid))
        else {
            continue;
        };
        let Ok(desc) = fs::read(sys.join("report_descriptor")) else {
            continue;
        };
        if !desc.starts_with(profile.vendor_desc_prefix) {
            continue;
        }
        match HidrawBragiDevice::open(profile, dev_path) {
            Ok(dev) => found.push(dev),
            Err(err) => {
                eprintln!("keel-bragi: skipping /dev/{name} ({}): {err}", profile.name);
            }
        }
    }
    found
}

fn matches_uevent(uevent: &str, vid: u16, pid: u16) -> bool {
    let needle = format!("HID_ID=0003:{vid:08X}:{pid:08X}");
    uevent
        .lines()
        .any(|line| line.eq_ignore_ascii_case(&needle))
}

impl HidrawBragiDevice {
    pub fn open(profile: &'static BragiProfile, path: PathBuf) -> Result<Self> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&path)
            .with_context(|| {
                format!(
                    "failed to open {} (check udev uaccess rules)",
                    path.display()
                )
            })?;

        let mut dev = Self {
            profile,
            spec: RgbSpec {
                id: DeviceId(format!("bragi:{}", profile.slug)),
                name: profile.name.to_string(),
                vid: profile.vid,
                pid: profile.pid,
                kind: RgbKind::Keyboard,
                led_count: profile.led_count,
                firmware: None,
                volatile_only: true,
            },
            path,
            file,
            state: BragiState::Onboard,
        };

        // Read-only firmware query to confirm protocol health before ever touching host mode.
        dev.drain();
        let req = read_property_report(profile.packet_size, 0x00, PROP_FIRMWARE_VERSION);
        if let Ok(reply) = dev.xfer(&req, CMD_READ_PROPERTY) {
            dev.spec.firmware = parse_firmware_version(&reply);
        }

        Ok(dev)
    }

    #[must_use]
    pub fn is_yielded(&self) -> bool {
        matches!(self.state, BragiState::Yielded { until } if Instant::now() < until)
    }

    fn drain(&mut self) {
        let mut buf = vec![0u8; self.profile.packet_size.max(256)];
        for _ in 0..64 {
            let mut fds = [PollFd::new(self.file.as_fd(), PollFlags::POLLIN)];
            match poll(&mut fds, PollTimeout::ZERO) {
                Ok(n) if n > 0 => {
                    let revents = fds[0].revents().unwrap_or(PollFlags::empty());
                    if !revents.contains(PollFlags::POLLIN) {
                        break;
                    }
                    if self.file.read(&mut buf).unwrap_or(0) == 0 {
                        break;
                    }
                }
                _ => break,
            }
        }
    }

    fn xfer_reply(&mut self, report: &[u8], expected_cmd: u8) -> Result<(ReplyMatch, Vec<u8>)> {
        self.file
            .write_all(report)
            .with_context(|| format!("hidraw write failed on {}", self.path.display()))?;

        let deadline = Instant::now() + REPLY_TIMEOUT;
        let mut buf = vec![0u8; self.profile.packet_size.max(256)];
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                bail!("timeout waiting for Bragi reply to cmd 0x{expected_cmd:02x}");
            }
            let timeout_ms = remaining.as_millis().clamp(1, u16::MAX as u128) as u16;
            let mut fds = [PollFd::new(self.file.as_fd(), PollFlags::POLLIN)];
            let ready = match poll(&mut fds, PollTimeout::from(timeout_ms)) {
                Ok(n) => n,
                Err(nix::errno::Errno::EINTR) => continue,
                Err(err) => return Err(err).context("poll on hidraw failed"),
            };
            if ready == 0 {
                bail!("timeout waiting for Bragi reply to cmd 0x{expected_cmd:02x}");
            }
            let revents = fds[0].revents().unwrap_or(PollFlags::empty());
            if revents.intersects(PollFlags::POLLHUP | PollFlags::POLLERR | PollFlags::POLLNVAL)
                && !revents.contains(PollFlags::POLLIN)
            {
                bail!("hidraw disconnected on {}", self.path.display());
            }
            let n = match self.file.read(&mut buf) {
                Ok(0) => bail!("hidraw EOF on {}", self.path.display()),
                Ok(n) => n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e).context("hidraw read failed"),
            };
            let reply = buf[..n].to_vec();
            let class = classify_reply(&reply, expected_cmd);
            return Ok((class, reply));
        }
    }

    fn xfer(&mut self, report: &[u8], expected_cmd: u8) -> Result<Vec<u8>> {
        let (class, reply) = self.xfer_reply(report, expected_cmd)?;
        match class {
            ReplyMatch::Ok => Ok(reply),
            ReplyMatch::Error(status) => {
                bail!("Bragi cmd 0x{expected_cmd:02x} returned error status 0x{status:02x}");
            }
            ReplyMatch::Unsolicited(other_cmd) => {
                // Another host (e.g. Corsair Web Hub) is actively talking on the bus.
                // Back off silently without writing teardown packets over its session.
                self.set_yield_backoff();
                bail!(
                    "unsolicited Bragi traffic (cmd 0x{other_cmd:02x} while expecting 0x{expected_cmd:02x}) — yielding to other host"
                );
            }
        }
    }

    fn write_frame_once(&mut self, sid: u8, leds: &[Rgb]) -> Result<WriteOutcome> {
        let reports = encode_frame_reports(self.profile, sid, leds)?;
        for (idx, report) in reports.iter().enumerate() {
            let cmd = if idx == 0 {
                CMD_WRITE_BEGIN
            } else {
                CMD_WRITE_CONTINUE
            };
            let (class, _) = self.xfer_reply(report, cmd)?;
            match class {
                ReplyMatch::Ok => {}
                ReplyMatch::Error(STATUS_SESSION_EXPIRED) => {
                    return Ok(WriteOutcome::SessionExpired);
                }
                ReplyMatch::Error(status) => {
                    bail!("Bragi cmd 0x{cmd:02x} returned error status 0x{status:02x}");
                }
                ReplyMatch::Unsolicited(_) => {
                    self.set_yield_backoff();
                    return Ok(WriteOutcome::Yielded);
                }
            }
        }
        Ok(WriteOutcome::Ok)
    }

    /// Politely yield local host state to another controller (e.g. Corsair Web Hub)
    /// without transmitting disruptive teardown packets over its active session.
    fn set_yield_backoff(&mut self) {
        self.state = BragiState::Yielded {
            until: Instant::now() + WEB_HUB_YIELD_BACKOFF,
        };
    }

    /// Roll back a partially completed `acquire()` sequence unless we yielded to another host.
    fn rollback_acquire(&mut self, step: AcquireStep) {
        if matches!(self.state, BragiState::Yielded { .. }) {
            return;
        }
        match step {
            AcquireStep::SessionOpen { sid } => {
                let stop = stop_session_report(self.profile.packet_size, sid);
                let _ = self.xfer_reply(&stop, CMD_SESSION);
            }
            AcquireStep::HostMode { sid } => {
                let mode = set_operating_mode_report(
                    self.profile.packet_size,
                    sid,
                    OperatingMode::Onboard,
                );
                if matches!(
                    self.xfer_reply(&mode, CMD_WRITE_PROPERTY),
                    Ok((ReplyMatch::Unsolicited(_), _))
                ) {
                    self.set_yield_backoff();
                    return;
                }
                let stop = stop_session_report(self.profile.packet_size, sid);
                let _ = self.xfer_reply(&stop, CMD_SESSION);
            }
        }
        self.state = BragiState::Onboard;
    }
}

enum WriteOutcome {
    Ok,
    SessionExpired,
    Yielded,
}

impl RgbDevice for HidrawBragiDevice {
    fn spec(&self) -> &RgbSpec {
        &self.spec
    }

    fn host_state(&self) -> HostControlState {
        match self.state {
            BragiState::Onboard => HostControlState::Onboard,
            BragiState::Live { .. } => HostControlState::Live,
            BragiState::Yielded { until } => HostControlState::Yielded { until },
            BragiState::Disconnected => HostControlState::Disconnected,
        }
    }

    fn poll_yield_expired(&mut self, now: Instant) -> bool {
        if let BragiState::Yielded { until } = self.state
            && now >= until
        {
            self.state = BragiState::Onboard;
            return true;
        }
        false
    }

    fn device_path(&self) -> Option<&Path> {
        Some(&self.path)
    }

    fn is_node_stale(&self) -> bool {
        let Ok(open_meta) = self.file.metadata() else {
            return true;
        };
        let Ok(path_meta) = fs::metadata(&self.path) else {
            return true;
        };
        open_meta.dev() != path_meta.dev() || open_meta.ino() != path_meta.ino()
    }

    fn acquire(&mut self) -> Result<()> {
        match self.state {
            BragiState::Live { .. } => return Ok(()),
            BragiState::Disconnected => bail!("{} disconnected", self.spec.name),
            BragiState::Yielded { until } if Instant::now() < until => {
                bail!(
                    "{} is yielded to another host (e.g. Corsair Web Hub)",
                    self.spec.name
                );
            }
            BragiState::Yielded { .. } | BragiState::Onboard => {
                self.state = BragiState::Onboard;
            }
        }

        self.drain();

        let mut rand4 = [0u8; 4];
        getrandom::fill(&mut rand4).map_err(|e| anyhow::anyhow!("random failed: {e}"))?;
        let start = start_session_report(self.profile.packet_size, rand4);
        let reply = self.xfer(&start, CMD_SESSION)?;
        let sid = parse_session_id(&reply)
            .ok_or_else(|| anyhow::anyhow!("Bragi session start returned no session ID"))?;
        let step = AcquireStep::SessionOpen { sid };

        let mode =
            set_operating_mode_report(self.profile.packet_size, sid, OperatingMode::HostControlled);
        if let Err(err) = self.xfer(&mode, CMD_WRITE_PROPERTY) {
            self.rollback_acquire(step);
            return Err(err);
        }
        let step = AcquireStep::HostMode { sid };

        let open = open_live_file_report(self.profile.packet_size, sid, self.profile.live_file_id);
        if let Err(err) = self.xfer(&open, CMD_OPEN_FILE) {
            self.rollback_acquire(step);
            return Err(err);
        }

        self.state = BragiState::Live { sid };
        Ok(())
    }

    fn write_frame(&mut self, leds: &[Rgb]) -> Result<()> {
        let sid = match self.state {
            BragiState::Disconnected => bail!("{} disconnected", self.spec.name),
            BragiState::Yielded { until } if Instant::now() < until => return Ok(()),
            BragiState::Yielded { .. } | BragiState::Onboard => {
                self.acquire()?;
                let BragiState::Live { sid } = self.state else {
                    return Ok(());
                };
                sid
            }
            BragiState::Live { sid } => sid,
        };

        match self.write_frame_once(sid, leds)? {
            WriteOutcome::Ok | WriteOutcome::Yielded => Ok(()),
            WriteOutcome::SessionExpired => {
                // Bragi v1.5 expires idle sessions after ~60 s; transparently re-acquire
                // a fresh session and retry the frame once.
                self.state = BragiState::Onboard;
                self.acquire()?;
                let BragiState::Live { sid } = self.state else {
                    return Ok(());
                };
                match self.write_frame_once(sid, leds)? {
                    WriteOutcome::Ok | WriteOutcome::Yielded => Ok(()),
                    WriteOutcome::SessionExpired => {
                        bail!("Bragi session expired immediately after re-acquire");
                    }
                }
            }
        }
    }

    fn release(&mut self) -> Result<()> {
        let BragiState::Live { mut sid } = self.state else {
            return Ok(());
        };

        // 1. Unbind live LED buffer 0; short-circuit politely if Corsair Web Hub took over.
        let close = close_buffer_report(self.profile.packet_size, sid);
        match self.xfer_reply(&close, CMD_CLOSE_BUFFER) {
            Ok((ReplyMatch::Unsolicited(_), _)) => {
                self.set_yield_backoff();
                return Ok(());
            }
            Ok((ReplyMatch::Error(STATUS_SESSION_EXPIRED), _)) => {
                let mut rand4 = [0u8; 4];
                if getrandom::fill(&mut rand4).is_ok() {
                    let start = start_session_report(self.profile.packet_size, rand4);
                    match self.xfer_reply(&start, CMD_SESSION) {
                        Ok((ReplyMatch::Unsolicited(_), _)) => {
                            self.set_yield_backoff();
                            return Ok(());
                        }
                        Ok((ReplyMatch::Ok, reply)) => {
                            if let Some(new_sid) = parse_session_id(&reply) {
                                sid = new_sid;
                                let close2 = close_buffer_report(self.profile.packet_size, sid);
                                if matches!(
                                    self.xfer_reply(&close2, CMD_CLOSE_BUFFER),
                                    Ok((ReplyMatch::Unsolicited(_), _))
                                ) {
                                    self.set_yield_backoff();
                                    return Ok(());
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }

        // 2. Restore onboard hardware lighting (mode 1); never send STOP_SESSION if Web Hub replied.
        let mut first_err: Option<anyhow::Error> = None;
        let mode = set_operating_mode_report(self.profile.packet_size, sid, OperatingMode::Onboard);
        match self.xfer_reply(&mode, CMD_WRITE_PROPERTY) {
            Ok((ReplyMatch::Ok, _)) => {}
            Ok((ReplyMatch::Unsolicited(_), _)) => {
                self.set_yield_backoff();
                return Ok(());
            }
            Ok((ReplyMatch::Error(status), _)) => {
                first_err.get_or_insert_with(|| {
                    anyhow::anyhow!("Bragi restore onboard mode failed (status 0x{status:02x})")
                });
            }
            Err(err) => {
                first_err.get_or_insert(err);
            }
        }

        // 3. Close our Bragi session cleanly.
        let stop = stop_session_report(self.profile.packet_size, sid);
        match self.xfer_reply(&stop, CMD_SESSION) {
            Ok((ReplyMatch::Ok, _)) => {}
            Ok((ReplyMatch::Unsolicited(_), _)) => {
                self.set_yield_backoff();
                return Ok(());
            }
            Ok((ReplyMatch::Error(status), _)) => {
                first_err.get_or_insert_with(|| {
                    anyhow::anyhow!("Bragi stop session failed (status 0x{status:02x})")
                });
            }
            Err(err) => {
                first_err.get_or_insert(err);
            }
        }

        self.state = BragiState::Onboard;
        match first_err {
            Some(err) => Err(err),
            None => Ok(()),
        }
    }

    fn monitor_fd(&self) -> Option<RawFd> {
        match self.state {
            BragiState::Live { .. } => Some(self.file.as_raw_fd()),
            BragiState::Onboard | BragiState::Yielded { .. } | BragiState::Disconnected => None,
        }
    }

    fn check_yield(&mut self) -> Result<bool> {
        if !matches!(self.state, BragiState::Live { .. }) {
            return Ok(false);
        }
        let mut fds = [PollFd::new(self.file.as_fd(), PollFlags::POLLIN)];
        if poll(&mut fds, PollTimeout::ZERO).unwrap_or(0) > 0 {
            let revents = fds[0].revents().unwrap_or(PollFlags::empty());
            if revents.intersects(PollFlags::POLLHUP | PollFlags::POLLERR | PollFlags::POLLNVAL)
                && !revents.contains(PollFlags::POLLIN)
            {
                self.state = BragiState::Disconnected;
                bail!("{} disconnected", self.spec.name);
            }
            if revents.contains(PollFlags::POLLIN) {
                self.drain();
                self.set_yield_backoff();
                return Ok(true);
            }
        }
        Ok(false)
    }
}

impl Drop for HidrawBragiDevice {
    fn drop(&mut self) {
        let _ = self.release();
    }
}
