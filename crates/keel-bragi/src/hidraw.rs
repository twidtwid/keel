use crate::profile::{BragiProfile, PROFILES};
use crate::protocol::{
    CMD_CLOSE_BUFFER, CMD_OPEN_FILE, CMD_READ_PROPERTY, CMD_SESSION, CMD_WRITE_BEGIN,
    CMD_WRITE_CONTINUE, CMD_WRITE_PROPERTY, MODE_HOST_CONTROLLED, MODE_ONBOARD,
    PROP_FIRMWARE_VERSION, ReplyMatch, STATUS_SESSION_EXPIRED, classify_reply, close_buffer_report,
    encode_frame_reports, open_live_file_report, parse_firmware_version, parse_session_id,
    read_property_report, set_operating_mode_report, start_session_report, stop_session_report,
};
use anyhow::{Context, Result, bail};
use keel_core::{DeviceId, Rgb, RgbDevice, RgbKind, RgbSpec};
use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::fd::{AsFd, AsRawFd, RawFd};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const REPLY_TIMEOUT: Duration = Duration::from_millis(500);
const WEB_HUB_YIELD_BACKOFF: Duration = Duration::from_secs(60);

pub struct HidrawBragiDevice {
    profile: &'static BragiProfile,
    spec: RgbSpec,
    path: PathBuf,
    file: File,
    sid: Option<u8>,
    in_host_mode: bool,
    buffer_open: bool,
    yield_until: Option<Instant>,
}

/// Discover all connected Corsair Bragi keyboards matching `PROFILES`.
pub fn discover() -> Vec<HidrawBragiDevice> {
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
        let dev_path = PathBuf::from("/dev").join(&name);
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
            sid: None,
            in_host_mode: false,
            buffer_open: false,
            yield_until: None,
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
    pub fn dev_path(&self) -> &Path {
        &self.path
    }

    #[must_use]
    pub fn is_yielded(&self) -> bool {
        self.yield_until.is_some_and(|until| Instant::now() < until)
    }

    fn drain(&mut self) {
        let mut buf = [0u8; 256];
        loop {
            let mut fds = [PollFd::new(self.file.as_fd(), PollFlags::POLLIN)];
            match poll(&mut fds, PollTimeout::ZERO) {
                Ok(n) if n > 0 => {
                    if self.file.read(&mut buf).unwrap_or(0) == 0 {
                        break;
                    }
                }
                _ => break,
            }
        }
    }

    fn xfer(&mut self, report: &[u8], expected_cmd: u8) -> Result<Vec<u8>> {
        self.file
            .write_all(report)
            .with_context(|| format!("hidraw write failed on {}", self.path.display()))?;

        let deadline = Instant::now() + REPLY_TIMEOUT;
        let mut buf = [0u8; 256];
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                bail!("timeout waiting for Bragi reply to cmd 0x{expected_cmd:02x}");
            }
            let timeout_ms = remaining.as_millis().min(u16::MAX as u128) as u16;
            let mut fds = [PollFd::new(self.file.as_fd(), PollFlags::POLLIN)];
            let ready =
                poll(&mut fds, PollTimeout::from(timeout_ms)).context("poll on hidraw failed")?;
            if ready == 0 {
                bail!("timeout waiting for Bragi reply to cmd 0x{expected_cmd:02x}");
            }
            let n = self.file.read(&mut buf).context("hidraw read failed")?;
            if n == 0 {
                continue;
            }
            let reply = &buf[..n];
            match classify_reply(reply, expected_cmd) {
                ReplyMatch::Ok => return Ok(reply.to_vec()),
                ReplyMatch::Error(status) => {
                    bail!("Bragi cmd 0x{expected_cmd:02x} returned error status 0x{status:02x}");
                }
                ReplyMatch::Unsolicited(other_cmd) => {
                    bail!(
                        "unsolicited Bragi traffic (cmd 0x{other_cmd:02x} while expecting 0x{expected_cmd:02x}) — yielding to other host"
                    );
                }
            }
        }
    }

    fn write_frame_once(&mut self, leds: &[Rgb]) -> Result<WriteOutcome> {
        let sid = self.sid.expect("sid set after acquire");
        let reports = encode_frame_reports(self.profile, sid, leds)?;
        for (idx, report) in reports.iter().enumerate() {
            let cmd = if idx == 0 {
                CMD_WRITE_BEGIN
            } else {
                CMD_WRITE_CONTINUE
            };
            match self.xfer_raw(report, cmd)? {
                ReplyMatch::Ok => {}
                ReplyMatch::Error(STATUS_SESSION_EXPIRED) => {
                    return Ok(WriteOutcome::SessionExpired);
                }
                ReplyMatch::Error(status) => {
                    bail!("Bragi cmd 0x{cmd:02x} returned error status 0x{status:02x}");
                }
                ReplyMatch::Unsolicited(_) => {
                    self.trigger_yield();
                    return Ok(WriteOutcome::Yielded);
                }
            }
        }
        Ok(WriteOutcome::Ok)
    }

    fn xfer_raw(&mut self, report: &[u8], expected_cmd: u8) -> Result<ReplyMatch> {
        self.file
            .write_all(report)
            .with_context(|| format!("hidraw write failed on {}", self.path.display()))?;

        let deadline = Instant::now() + REPLY_TIMEOUT;
        let mut buf = [0u8; 256];
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                bail!("timeout waiting for Bragi reply to cmd 0x{expected_cmd:02x}");
            }
            let timeout_ms = remaining.as_millis().min(u16::MAX as u128) as u16;
            let mut fds = [PollFd::new(self.file.as_fd(), PollFlags::POLLIN)];
            let ready =
                poll(&mut fds, PollTimeout::from(timeout_ms)).context("poll on hidraw failed")?;
            if ready == 0 {
                bail!("timeout waiting for Bragi reply to cmd 0x{expected_cmd:02x}");
            }
            let n = self.file.read(&mut buf).context("hidraw read failed")?;
            if n == 0 {
                continue;
            }
            return Ok(classify_reply(&buf[..n], expected_cmd));
        }
    }

    fn trigger_yield(&mut self) {
        let _ = self.release();
        self.yield_until = Some(Instant::now() + WEB_HUB_YIELD_BACKOFF);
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

    fn is_acquired(&self) -> bool {
        self.sid.is_some() && self.in_host_mode && self.buffer_open
    }

    fn acquire(&mut self) -> Result<()> {
        if self.is_acquired() {
            return Ok(());
        }
        if self.is_yielded() {
            bail!(
                "{} is yielded to another host (e.g. Corsair Web Hub)",
                self.spec.name
            );
        }

        self.drain();

        let mut rand4 = [0u8; 4];
        getrandom::fill(&mut rand4).map_err(|e| anyhow::anyhow!("random failed: {e}"))?;
        let start = start_session_report(self.profile.packet_size, rand4);
        let reply = self.xfer(&start, CMD_SESSION)?;
        let sid = parse_session_id(&reply)
            .ok_or_else(|| anyhow::anyhow!("Bragi session start returned no session ID"))?;
        self.sid = Some(sid);

        let mode = set_operating_mode_report(self.profile.packet_size, sid, MODE_HOST_CONTROLLED);
        if let Err(err) = self.xfer(&mode, CMD_WRITE_PROPERTY) {
            let _ = self.release();
            return Err(err);
        }
        self.in_host_mode = true;

        let open = open_live_file_report(self.profile.packet_size, sid, self.profile.live_file_id);
        if let Err(err) = self.xfer(&open, CMD_OPEN_FILE) {
            let _ = self.release();
            return Err(err);
        }
        self.buffer_open = true;
        Ok(())
    }

    fn write_frame(&mut self, leds: &[Rgb]) -> Result<()> {
        if self.is_yielded() {
            return Ok(());
        }
        if !self.is_acquired() {
            self.acquire()?;
        }
        match self.write_frame_once(leds)? {
            WriteOutcome::Ok | WriteOutcome::Yielded => Ok(()),
            WriteOutcome::SessionExpired => {
                // Bragi v1.5 expires idle sessions after ~60 s; transparently re-acquire
                // a fresh session and retry the frame once.
                self.sid = None;
                self.in_host_mode = false;
                self.buffer_open = false;
                self.acquire()?;
                match self.write_frame_once(leds)? {
                    WriteOutcome::Ok | WriteOutcome::Yielded => Ok(()),
                    WriteOutcome::SessionExpired => {
                        bail!("Bragi session expired immediately after re-acquire");
                    }
                }
            }
        }
    }

    fn release(&mut self) -> Result<()> {
        let Some(mut sid) = self.sid.take() else {
            self.in_host_mode = false;
            self.buffer_open = false;
            return Ok(());
        };

        // If our idle session already expired, open a fresh session so we can cleanly
        // unbind buffer 0 and restore onboard hardware mode (mode 1).
        if self.buffer_open {
            let close = close_buffer_report(self.profile.packet_size, sid);
            if matches!(
                self.xfer_raw(&close, CMD_CLOSE_BUFFER),
                Ok(ReplyMatch::Error(STATUS_SESSION_EXPIRED))
            ) {
                let mut rand4 = [0u8; 4];
                if getrandom::fill(&mut rand4).is_ok() {
                    let start = start_session_report(self.profile.packet_size, rand4);
                    if let Ok(reply) = self.xfer(&start, CMD_SESSION)
                        && let Some(new_sid) = parse_session_id(&reply)
                    {
                        sid = new_sid;
                        let close2 = close_buffer_report(self.profile.packet_size, sid);
                        let _ = self.xfer_raw(&close2, CMD_CLOSE_BUFFER);
                    }
                }
            }
            self.buffer_open = false;
        }

        let mut first_err: Option<anyhow::Error> = None;
        if self.in_host_mode {
            let mode = set_operating_mode_report(self.profile.packet_size, sid, MODE_ONBOARD);
            if let Err(err) = self.xfer(&mode, CMD_WRITE_PROPERTY) {
                first_err.get_or_insert(err);
            }
            self.in_host_mode = false;
        }

        let stop = stop_session_report(self.profile.packet_size, sid);
        if let Err(err) = self.xfer(&stop, CMD_SESSION) {
            first_err.get_or_insert(err);
        }

        match first_err {
            Some(err) => Err(err),
            None => Ok(()),
        }
    }

    fn monitor_fd(&self) -> Option<RawFd> {
        if self.is_acquired() {
            Some(self.file.as_raw_fd())
        } else {
            None
        }
    }

    fn check_yield(&mut self) -> Result<bool> {
        if !self.is_acquired() {
            return Ok(false);
        }
        let mut fds = [PollFd::new(self.file.as_fd(), PollFlags::POLLIN)];
        if poll(&mut fds, PollTimeout::ZERO).unwrap_or(0) > 0 {
            self.drain();
            self.trigger_yield();
            return Ok(true);
        }
        Ok(false)
    }
}

impl Drop for HidrawBragiDevice {
    fn drop(&mut self) {
        let _ = self.release();
    }
}
