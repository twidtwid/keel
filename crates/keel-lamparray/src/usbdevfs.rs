use crate::descriptor::LampArrayReportIds;
use crate::protocol::{
    LampArrayAttributes, MAX_LAMPS_PER_MULTI_UPDATE, MULTI_UPDATE_REPORT_SIZE,
    build_control_report, fill_multi_update_report,
};
use anyhow::{Context, Result, bail};
use keel_core::{DeviceId, HostControlState, Rgb, RgbDevice, RgbKind, RgbSpec};
use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::os::fd::AsRawFd;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

#[repr(C)]
struct UsbdevfsCtrlTransfer {
    b_request_type: u8,
    b_request: u8,
    w_value: u16,
    w_index: u16,
    w_length: u16,
    timeout: u32,
    data: *mut libc::c_void,
}

// Linux <linux/usbdevice_fs.h> ioctl constants (portable across glibc/musl, x86_64/aarch64).
const fn ioc(dir: u32, ty: u8, nr: u8, size: usize) -> libc::Ioctl {
    (((dir as u64) << 30) | ((size as u64) << 16) | ((ty as u64) << 8) | (nr as u64)) as libc::Ioctl
}

const USBDEVFS_CONTROL: libc::Ioctl = ioc(3, b'U', 0, std::mem::size_of::<UsbdevfsCtrlTransfer>());
const USBDEVFS_CLAIMINTERFACE: libc::Ioctl = ioc(2, b'U', 15, std::mem::size_of::<u32>());
const USBDEVFS_RELEASEINTERFACE: libc::Ioctl = ioc(2, b'U', 16, std::mem::size_of::<u32>());

const HID_REQ_GET_REPORT: u8 = 0x01;
const HID_REQ_SET_REPORT: u8 = 0x09;
const USB_REQ_GET_DESCRIPTOR: u8 = 0x06;
const HID_DT_REPORT: u16 = 0x2200;
const HID_REPORT_TYPE_FEATURE: u16 = 0x0300;
const CTRL_TIMEOUT_MS: u32 = 1000;

#[derive(Debug, Clone, Copy)]
pub struct LampArrayTarget {
    pub slug: &'static str,
    pub name: &'static str,
    pub vid: u16,
    pub pid: u16,
    pub interface: u8,
    pub kind: RgbKind,
}

pub const KNOWN_TARGETS: &[LampArrayTarget] = &[LampArrayTarget {
    slug: "galleon-100-sd-dials",
    name: "Corsair Galleon 100 SD Dial Rings",
    vid: 0x1b1c,
    pid: 0x2b18,
    interface: 3,
    kind: RgbKind::DialRings,
}];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LampArrayState {
    /// Interface not claimed; hardware runs autonomous lighting (other hosts can claim freely).
    Unclaimed,
    /// Interface claimed and `LampArrayControlReport(autonomous=false)` active.
    HostControlled,
    /// Device unplugged (`ENODEV`/`ESHUTDOWN`); ready for daemon detachment.
    Disconnected,
}

/// RAII probe guard that claims a USB interface during `open()` and releases it automatically
/// on scope exit so `UsbLampArrayDevice` starts politely `Unclaimed`.
struct ClaimedInterfaceGuard {
    fd: i32,
    interface: u32,
}

impl ClaimedInterfaceGuard {
    fn claim(fd: i32, interface: u32) -> Result<Self> {
        claim_interface(fd, interface)?;
        Ok(Self { fd, interface })
    }
}

impl Drop for ClaimedInterfaceGuard {
    fn drop(&mut self) {
        let _ = release_interface(self.fd, self.interface);
    }
}

fn is_usb_disconnect_err(err: &anyhow::Error) -> bool {
    err.chain().any(|cause| {
        cause.downcast_ref::<std::io::Error>().is_some_and(|io| {
            matches!(
                io.raw_os_error(),
                Some(libc::ENODEV | libc::ESHUTDOWN | libc::ENXIO)
            )
        })
    })
}

/// Linux `usbdevfs` HID LampArray driver — bypasses `usbhid` (which ignores feature-only
/// LampArray interfaces) with zero external C library dependencies.
pub struct UsbLampArrayDevice {
    spec: RgbSpec,
    interface: u32,
    path: PathBuf,
    file: File,
    ids: LampArrayReportIds,
    state: LampArrayState,
}

pub fn discover() -> Vec<UsbLampArrayDevice> {
    discover_excluding(&HashSet::new())
}

/// Discover connected HID LampArray devices, skipping any `/dev/bus/usb/...` path
/// already present in `skip_paths` before opening it.
pub fn discover_excluding(skip_paths: &HashSet<PathBuf>) -> Vec<UsbLampArrayDevice> {
    let mut found = Vec::new();
    let Ok(entries) = fs::read_dir("/sys/bus/usb/devices") else {
        return found;
    };

    for entry in entries.filter_map(|e| e.ok()) {
        let dir = entry.path();
        let (Ok(vid_s), Ok(pid_s), Ok(bus_s), Ok(dev_s)) = (
            fs::read_to_string(dir.join("idVendor")),
            fs::read_to_string(dir.join("idProduct")),
            fs::read_to_string(dir.join("busnum")),
            fs::read_to_string(dir.join("devnum")),
        ) else {
            continue;
        };

        let Ok(vid) = u16::from_str_radix(vid_s.trim(), 16) else {
            continue;
        };
        let Ok(pid) = u16::from_str_radix(pid_s.trim(), 16) else {
            continue;
        };
        let (Ok(bus), Ok(devnum)) = (bus_s.trim().parse::<u32>(), dev_s.trim().parse::<u32>())
        else {
            continue;
        };

        for target in KNOWN_TARGETS
            .iter()
            .filter(|t| t.vid == vid && t.pid == pid)
        {
            let usb_path = PathBuf::from(format!("/dev/bus/usb/{bus:03}/{devnum:03}"));
            if skip_paths.contains(&usb_path) {
                continue;
            }
            match UsbLampArrayDevice::open(target, &usb_path) {
                Ok(dev) => found.push(dev),
                Err(err) => {
                    eprintln!(
                        "keel-lamparray: skipping {} ({}): {err}",
                        target.name,
                        usb_path.display()
                    );
                }
            }
        }
    }

    found
}

impl UsbLampArrayDevice {
    pub fn open(target: &LampArrayTarget, usb_path: &Path) -> Result<Self> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(usb_path)
            .with_context(|| {
                format!(
                    "failed to open {} (check udev uaccess rules)",
                    usb_path.display()
                )
            })?;

        let iface = u32::from(target.interface);
        let (ids, attrs) = {
            let _guard = ClaimedInterfaceGuard::claim(file.as_raw_fd(), iface)?;

            let mut desc_buf = vec![0u8; 4096];
            let n = ctrl_transfer(
                file.as_raw_fd(),
                0x81,
                USB_REQ_GET_DESCRIPTOR,
                HID_DT_REPORT,
                u16::from(target.interface),
                &mut desc_buf,
            )
            .context("GET_DESCRIPTOR(HID Report) failed")?;
            let ids = LampArrayReportIds::parse_hid_descriptor(&desc_buf[..n])?;

            let mut attr_buf = [0u8; 64];
            let n = ctrl_transfer(
                file.as_raw_fd(),
                0xa1,
                HID_REQ_GET_REPORT,
                HID_REPORT_TYPE_FEATURE | u16::from(ids.attributes),
                u16::from(target.interface),
                &mut attr_buf,
            )
            .context("GET_REPORT(LampArrayAttributes) failed")?;
            let attrs = LampArrayAttributes::parse(&attr_buf[..n])?;
            (ids, attrs)
        };

        Ok(Self {
            spec: RgbSpec {
                id: DeviceId(format!("lamparray:{}", target.slug)),
                name: target.name.to_string(),
                vid: target.vid,
                pid: target.pid,
                kind: target.kind,
                led_count: usize::from(attrs.lamp_count),
                firmware: None,
                volatile_only: true,
            },
            interface: iface,
            path: usb_path.to_path_buf(),
            file,
            ids,
            state: LampArrayState::Unclaimed,
        })
    }

    fn set_feature_report(&mut self, report_id: u8, payload: &mut [u8]) -> Result<()> {
        let written = match ctrl_transfer(
            self.file.as_raw_fd(),
            0x21,
            HID_REQ_SET_REPORT,
            HID_REPORT_TYPE_FEATURE | u16::from(report_id),
            self.interface as u16,
            payload,
        ) {
            Ok(n) => n,
            Err(err) => {
                if is_usb_disconnect_err(&err) {
                    if self.state == LampArrayState::HostControlled {
                        let _ = release_interface(self.file.as_raw_fd(), self.interface);
                    }
                    self.state = LampArrayState::Disconnected;
                }
                return Err(err);
            }
        };
        if written != payload.len() {
            bail!(
                "short SET_REPORT(id=0x{report_id:02x}): sent {written}/{} bytes",
                payload.len()
            );
        }
        Ok(())
    }
}

impl RgbDevice for UsbLampArrayDevice {
    fn spec(&self) -> &RgbSpec {
        &self.spec
    }

    fn host_state(&self) -> HostControlState {
        match self.state {
            LampArrayState::Unclaimed => HostControlState::Onboard,
            LampArrayState::HostControlled => HostControlState::Live,
            LampArrayState::Disconnected => HostControlState::Disconnected,
        }
    }

    fn acquire(&mut self) -> Result<()> {
        match self.state {
            LampArrayState::HostControlled => return Ok(()),
            LampArrayState::Disconnected => bail!("{} disconnected", self.spec.name),
            LampArrayState::Unclaimed => {}
        }

        if let Err(err) = claim_interface(self.file.as_raw_fd(), self.interface) {
            if is_usb_disconnect_err(&err) {
                self.state = LampArrayState::Disconnected;
            }
            return Err(err);
        }

        let mut report = build_control_report(self.ids.control, false);
        if let Err(err) = self
            .set_feature_report(self.ids.control, &mut report)
            .context("failed to enter LampArray host mode")
        {
            let _ = release_interface(self.file.as_raw_fd(), self.interface);
            return Err(err);
        }
        self.state = LampArrayState::HostControlled;
        Ok(())
    }

    fn write_frame(&mut self, leds: &[Rgb]) -> Result<()> {
        if leds.len() != self.spec.led_count {
            bail!(
                "expected {} lamps for {}, got {}",
                self.spec.led_count,
                self.spec.name,
                leds.len()
            );
        }
        match self.state {
            LampArrayState::Disconnected => bail!("{} disconnected", self.spec.name),
            LampArrayState::Unclaimed => self.acquire()?,
            LampArrayState::HostControlled => {}
        }
        let total_chunks = leds.len().div_ceil(MAX_LAMPS_PER_MULTI_UPDATE);
        let mut report = [0u8; MULTI_UPDATE_REPORT_SIZE];
        for (chunk_idx, chunk) in leds.chunks(MAX_LAMPS_PER_MULTI_UPDATE).enumerate() {
            fill_multi_update_report(
                &mut report,
                self.ids.multi_update,
                chunk_idx * MAX_LAMPS_PER_MULTI_UPDATE,
                chunk,
                chunk_idx + 1 == total_chunks,
            );
            self.set_feature_report(self.ids.multi_update, &mut report)
                .context("LampMultiUpdateReport failed")?;
        }
        Ok(())
    }

    fn release(&mut self) -> Result<()> {
        if self.state != LampArrayState::HostControlled {
            return Ok(());
        }
        let mut report = build_control_report(self.ids.control, true);
        let res = self.set_feature_report(self.ids.control, &mut report);
        let _ = release_interface(self.file.as_raw_fd(), self.interface);
        if self.state != LampArrayState::Disconnected {
            self.state = LampArrayState::Unclaimed;
        }
        res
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
}

impl Drop for UsbLampArrayDevice {
    fn drop(&mut self) {
        let _ = self.release();
    }
}

fn claim_interface(fd: i32, iface: u32) -> Result<()> {
    let mut n = iface;
    loop {
        // SAFETY: USBDEVFS_CLAIMINTERFACE takes a pointer to an unsigned int interface number.
        let rc = unsafe { libc::ioctl(fd, USBDEVFS_CLAIMINTERFACE, &mut n as *mut u32) };
        if rc >= 0 {
            return Ok(());
        }
        let err = std::io::Error::last_os_error();
        if err.kind() == std::io::ErrorKind::Interrupted {
            continue;
        }
        return Err(err).with_context(|| format!("USBDEVFS_CLAIMINTERFACE({iface}) failed"));
    }
}

fn release_interface(fd: i32, iface: u32) -> Result<()> {
    let mut n = iface;
    loop {
        // SAFETY: USBDEVFS_RELEASEINTERFACE takes a pointer to an unsigned int interface number.
        let rc = unsafe { libc::ioctl(fd, USBDEVFS_RELEASEINTERFACE, &mut n as *mut u32) };
        if rc >= 0 {
            return Ok(());
        }
        let err = std::io::Error::last_os_error();
        if err.kind() == std::io::ErrorKind::Interrupted {
            continue;
        }
        return Err(err).with_context(|| format!("USBDEVFS_RELEASEINTERFACE({iface}) failed"));
    }
}

fn ctrl_transfer(
    fd: i32,
    b_request_type: u8,
    b_request: u8,
    w_value: u16,
    w_index: u16,
    buf: &mut [u8],
) -> Result<usize> {
    let mut ctrl = UsbdevfsCtrlTransfer {
        b_request_type,
        b_request,
        w_value,
        w_index,
        w_length: u16::try_from(buf.len()).context("control transfer buffer > u16::MAX")?,
        timeout: CTRL_TIMEOUT_MS,
        data: buf.as_mut_ptr().cast::<libc::c_void>(),
    };
    loop {
        // SAFETY: `ctrl` points to valid mutable buffer `buf` for the duration of the ioctl.
        let rc =
            unsafe { libc::ioctl(fd, USBDEVFS_CONTROL, &mut ctrl as *mut UsbdevfsCtrlTransfer) };
        if rc >= 0 {
            return Ok(rc as usize);
        }
        let err = std::io::Error::last_os_error();
        if err.kind() == std::io::ErrorKind::Interrupted {
            continue;
        }
        return Err(err).with_context(|| {
            format!(
                "USBDEVFS_CONTROL(req=0x{b_request:02x}, wValue=0x{w_value:04x}, iface={w_index}) failed"
            )
        });
    }
}
