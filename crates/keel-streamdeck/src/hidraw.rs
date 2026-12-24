use crate::protocol::{
    InputTracker, encode_gen1_mini_key_image, encode_gen2_key_image, encode_gen2_screen_image,
    gen1_mini_brightness_report, gen1_mini_reset_report, gen2_brightness_report,
    gen2_keep_alive_report, gen2_reset_report,
};
use crate::spec::find_spec;
use anyhow::{Context, Result, bail};
use keel_core::{DeckDevice, DeckEvent, DeckSpec, ImageEncoding};
use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

const fn hidiocsfeature(len: usize) -> libc::Ioctl {
    (((3u64) << 30) | ((len as u64) << 16) | ((b'H' as u64) << 8) | 0x06) as libc::Ioctl
}

pub struct HidrawDeckDevice {
    spec: &'static DeckSpec,
    serial: Option<String>,
    path: PathBuf,
    file: File,
    tracker: InputTracker,
}

/// Discover all connected Stream Deck–class devices (Corsair Galleon 100 SD,
/// Elgato Stream Deck+, Elgato Stream Deck Mini, etc.).
///
/// Pass `exclude_slugs` to skip specific device models (e.g. while testing alongside
/// another daemon).
pub fn discover(exclude_slugs: &[String]) -> Vec<HidrawDeckDevice> {
    discover_excluding(exclude_slugs, &HashSet::new())
}

/// Discover connected Stream Deck–class devices, skipping any device node path
/// already present in `skip_paths` before opening it.
pub fn discover_excluding(
    exclude_slugs: &[String],
    skip_paths: &HashSet<PathBuf>,
) -> Vec<HidrawDeckDevice> {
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
        let Some((vid, pid)) = parse_hid_id(&uevent) else {
            continue;
        };
        let Some(spec) = find_spec(vid, pid) else {
            continue;
        };
        if exclude_slugs.iter().any(|s| s == spec.slug) {
            continue;
        }
        // Match only the primary control interface (e.g. `/input0`).
        let expected_input = format!("/input{}", spec.control_interface);
        let phys = uevent_field(&uevent, "HID_PHYS").unwrap_or_default();
        if !phys.ends_with(&expected_input) {
            continue;
        }

        let serial = uevent_field(&uevent, "HID_UNIQ").filter(|s| !s.is_empty());
        match HidrawDeckDevice::open(spec, dev_path, serial) {
            Ok(dev) => found.push(dev),
            Err(err) => {
                eprintln!(
                    "keel-streamdeck: skipping /dev/{name} ({}): {err}",
                    spec.name
                );
            }
        }
    }

    found
}

impl HidrawDeckDevice {
    pub fn open(spec: &'static DeckSpec, path: PathBuf, serial: Option<String>) -> Result<Self> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(&path)
            .with_context(|| {
                format!(
                    "failed to open {} for {} (check udev uaccess rules)",
                    path.display(),
                    spec.name
                )
            })?;

        Ok(Self {
            spec,
            serial,
            path,
            file,
            tracker: InputTracker::new(spec),
        })
    }

    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Returns `true` if the backing `/dev/hidraw*` node was removed or replaced by a new inode.
    #[must_use]
    pub fn is_node_stale(&self) -> bool {
        let Ok(open_meta) = self.file.metadata() else {
            return true;
        };
        let Ok(path_meta) = fs::metadata(&self.path) else {
            return true;
        };
        open_meta.dev() != path_meta.dev() || open_meta.ino() != path_meta.ino()
    }

    /// Reset the deck back to its standby logo (useful on clean shutdown).
    pub fn reset(&mut self) -> Result<()> {
        match self.spec.encoding {
            ImageEncoding::Jpeg => {
                let mut r = gen2_reset_report();
                self.send_feature(&mut r)
            }
            ImageEncoding::BmpRotated90 => {
                let mut r = gen1_mini_reset_report();
                self.send_feature(&mut r)
            }
        }
    }

    fn send_feature(&self, report: &mut [u8]) -> Result<()> {
        let req = hidiocsfeature(report.len());
        loop {
            // SAFETY: HIDIOCSFEATURE reads `report.len()` bytes starting at `report.as_mut_ptr()`.
            let rc = unsafe { libc::ioctl(self.file.as_raw_fd(), req, report.as_mut_ptr()) };
            if rc >= 0 {
                return Ok(());
            }
            let err = std::io::Error::last_os_error();
            if err.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return Err(err).with_context(|| {
                format!(
                    "HIDIOCSFEATURE(id=0x{:02x}, len={}) failed on {}",
                    report.first().copied().unwrap_or(0),
                    report.len(),
                    self.spec.name
                )
            });
        }
    }

    fn write_packets(&mut self, packets: &[[u8; 1024]]) -> Result<()> {
        let passes = if self.spec.double_flush { 2 } else { 1 };
        for _ in 0..passes {
            for pkt in packets {
                self.write_hid_report(pkt)?;
            }
        }
        Ok(())
    }

    fn write_hid_report(&mut self, pkt: &[u8]) -> Result<()> {
        for _ in 0..20 {
            match self.file.write(pkt) {
                Ok(n) if n == pkt.len() => return Ok(()),
                Ok(n) => bail!(
                    "short hidraw output write ({n}/{} bytes) on {}",
                    pkt.len(),
                    self.spec.name
                ),
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    let mut pfd = libc::pollfd {
                        fd: self.file.as_raw_fd(),
                        events: libc::POLLOUT,
                        revents: 0,
                    };
                    // SAFETY: `pfd` is a valid stack `pollfd` struct.
                    let rc = unsafe { libc::poll(&mut pfd, 1, 50) };
                    if rc < 0 {
                        let err = std::io::Error::last_os_error();
                        if err.kind() == std::io::ErrorKind::Interrupted {
                            continue;
                        }
                        return Err(err).context("poll(POLLOUT) on hidraw failed");
                    }
                    if rc == 0 {
                        bail!("hidraw output write timed out on {}", self.spec.name);
                    }
                }
                Err(e) => {
                    return Err(e).with_context(|| {
                        format!("hidraw output write failed on {}", self.spec.name)
                    });
                }
            }
        }
        bail!("hidraw output write exceeded retries on {}", self.spec.name)
    }
}

impl DeckDevice for HidrawDeckDevice {
    fn spec(&self) -> &'static DeckSpec {
        self.spec
    }

    fn serial(&self) -> Option<&str> {
        self.serial.as_deref()
    }

    fn fd(&self) -> RawFd {
        self.file.as_raw_fd()
    }

    fn read_events(&mut self) -> Result<Vec<DeckEvent>> {
        let mut all = Vec::new();
        let mut buf = [0u8; 512];
        for _ in 0..64 {
            match self.file.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    let evs = match self.spec.encoding {
                        ImageEncoding::Jpeg => self.tracker.decode_gen2(&buf[..n]),
                        ImageEncoding::BmpRotated90 => self.tracker.decode_gen1_mini(&buf[..n]),
                    };
                    all.extend(evs);
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(e) => return Err(e).context("hidraw read failed"),
            }
        }
        Ok(all)
    }

    fn set_key_image(&mut self, key: u8, encoded_image: &[u8]) -> Result<()> {
        if usize::from(key) >= self.spec.key_count() {
            bail!(
                "key {key} out of range for {} (0..{})",
                self.spec.name,
                self.spec.key_count()
            );
        }
        let packets = match self.spec.encoding {
            ImageEncoding::Jpeg => encode_gen2_key_image(key, encoded_image),
            ImageEncoding::BmpRotated90 => encode_gen1_mini_key_image(key, encoded_image),
        };
        self.write_packets(&packets)
    }

    fn set_screen_image(&mut self, encoded_image: &[u8]) -> Result<()> {
        let Some((w, h)) = self.spec.screen_size else {
            return Ok(());
        };
        let packets = encode_gen2_screen_image(0, 0, w, h, encoded_image);
        self.write_packets(&packets)
    }

    fn set_brightness(&mut self, percent: u8) -> Result<()> {
        match self.spec.encoding {
            ImageEncoding::Jpeg => {
                let mut r = gen2_brightness_report(percent);
                self.send_feature(&mut r)
            }
            ImageEncoding::BmpRotated90 => {
                let mut r = gen1_mini_brightness_report(percent);
                self.send_feature(&mut r)
            }
        }
    }

    fn keep_alive(&mut self) -> Result<()> {
        if self.spec.keep_alive_ms.is_some() {
            let mut r = gen2_keep_alive_report();
            self.send_feature(&mut r)?;
        }
        Ok(())
    }
}

fn parse_hid_id(uevent: &str) -> Option<(u16, u16)> {
    let val = uevent_field(uevent, "HID_ID")?;
    let mut parts = val.split(':');
    let _bus = parts.next()?;
    let vid = u16::from_str_radix(parts.next()?, 16).ok()?;
    let pid = u16::from_str_radix(parts.next()?, 16).ok()?;
    Some((vid, pid))
}

fn uevent_field(uevent: &str, key: &str) -> Option<String> {
    let prefix = format!("{key}=");
    uevent
        .lines()
        .find_map(|line| line.strip_prefix(&prefix).map(ToString::to_string))
}
