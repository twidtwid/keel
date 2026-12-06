use crate::protocol::{
    InputTracker, encode_gen1_mini_key_image, encode_gen2_key_image, encode_gen2_screen_image,
    gen1_mini_brightness_report, gen1_mini_reset_report, gen2_brightness_report,
    gen2_keep_alive_report, gen2_reset_report,
};
use crate::spec::find_spec;
use anyhow::{Context, Result, bail};
use keel_core::{DeckDevice, DeckEvent, DeckSpec, ImageEncoding};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

const fn hidiocsfeature(len: usize) -> libc::c_ulong {
    (((3u64) << 30) | ((len as u64) << 16) | ((b'H' as u64) << 8) | 0x06) as libc::c_ulong
}

pub struct HidrawDeckDevice {
    spec: &'static DeckSpec,
    path: PathBuf,
    serial: Option<String>,
    file: File,
    tracker: InputTracker,
}

/// Discover all connected Stream Deck–class devices (Corsair Galleon 100 SD,
/// Elgato Stream Deck+, Elgato Stream Deck Mini, etc.).
///
/// Pass `exclude_slugs` to skip specific device models (e.g. while testing alongside
/// another daemon).
pub fn discover(exclude_slugs: &[String]) -> Vec<HidrawDeckDevice> {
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
        let dev_path = PathBuf::from("/dev").join(&name);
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
            path,
            serial,
            file,
            tracker: InputTracker::new(spec),
        })
    }

    #[must_use]
    pub fn dev_path(&self) -> &Path {
        &self.path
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
        // SAFETY: HIDIOCSFEATURE reads `report.len()` bytes starting at `report.as_mut_ptr()`.
        let rc = unsafe { libc::ioctl(self.file.as_raw_fd(), req, report.as_mut_ptr()) };
        if rc < 0 {
            return Err(std::io::Error::last_os_error()).with_context(|| {
                format!(
                    "HIDIOCSFEATURE(id=0x{:02x}, len={}) failed on {}",
                    report[0],
                    report.len(),
                    self.spec.name
                )
            });
        }
        Ok(())
    }

    fn write_packets(&mut self, packets: &[[u8; 1024]]) -> Result<()> {
        let passes = if self.spec.double_flush { 2 } else { 1 };
        for _ in 0..passes {
            for pkt in packets {
                self.file
                    .write_all(pkt)
                    .with_context(|| format!("hidraw output write failed on {}", self.spec.name))?;
            }
        }
        Ok(())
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
