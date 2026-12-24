use anyhow::{Context, Result};
use nix::sys::inotify::{AddWatchFlags, InitFlags, Inotify, WatchDescriptor};
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::os::fd::{AsFd, BorrowedFd};
use std::path::{Path, PathBuf};

/// Event-driven Linux `inotify` watcher that handles Omarchy's atomic directory/symlink
/// theme switches (`rm -rf current/theme && mv next-theme current/theme`) and config
/// hot-reloads with zero polling, filename filtering, and zero leaked watch descriptors.
pub struct FileWatcher {
    inotify: Inotify,
    watched_paths: Vec<PathBuf>,
    active_wds: Vec<WatchDescriptor>,
    allowed_names: BTreeSet<OsString>,
}

impl FileWatcher {
    pub fn new(targets: &[PathBuf]) -> Result<Self> {
        let inotify = Inotify::init(InitFlags::IN_NONBLOCK | InitFlags::IN_CLOEXEC)
            .context("failed to initialize inotify")?;
        let mut watcher = Self {
            inotify,
            watched_paths: targets.to_vec(),
            active_wds: Vec::new(),
            allowed_names: BTreeSet::new(),
        };
        watcher.arm_all();
        Ok(watcher)
    }

    pub fn set_targets(&mut self, targets: &[PathBuf]) {
        if self.watched_paths != targets {
            self.watched_paths = targets.to_vec();
            self.arm_all();
        }
    }

    pub fn as_fd(&self) -> BorrowedFd<'_> {
        self.inotify.as_fd()
    }

    /// Re-arm watches on all target paths and their relevant parent directories,
    /// cleaning up previous watch descriptors so symlink/directory swaps never leak WDs.
    pub fn arm_all(&mut self) {
        for wd in self.active_wds.drain(..) {
            let _ = self.inotify.rm_watch(wd);
        }
        self.allowed_names.clear();

        let flags = AddWatchFlags::IN_CLOSE_WRITE
            | AddWatchFlags::IN_MOVED_TO
            | AddWatchFlags::IN_CREATE
            | AddWatchFlags::IN_DELETE
            | AddWatchFlags::IN_ATTRIB;

        let mut dirs_to_watch = Vec::new();
        for target in &self.watched_paths {
            if let Some(name) = target.file_name() {
                self.allowed_names.insert(name.to_os_string());
            }
            if let Some(parent) = target.parent() {
                if let Some(parent_name) = parent.file_name() {
                    self.allowed_names.insert(parent_name.to_os_string());
                }
                if parent.exists() {
                    dirs_to_watch.push(parent.to_path_buf());
                    // For Omarchy's `.../current/theme/colors.toml`, watch `.../current` so
                    // atomic `rm -rf theme && mv next-theme theme` swaps always fire.
                    // Avoid watching generic `~/.config` when `~/.config/keel` already exists.
                    if parent.file_name().is_some_and(|n| n == "theme")
                        && let Some(grandparent) = parent.parent()
                        && grandparent.exists()
                    {
                        dirs_to_watch.push(grandparent.to_path_buf());
                        self.allowed_names
                            .insert(OsString::from("theme.generation"));
                        self.allowed_names.insert(OsString::from("theme.name"));
                    }
                } else {
                    dirs_to_watch.push(nearest_existing_dir(parent));
                }
            }
            if target.exists() {
                dirs_to_watch.push(target.clone());
            }
        }

        dirs_to_watch.sort();
        dirs_to_watch.dedup();
        for path in dirs_to_watch {
            if let Ok(wd) = self.inotify.add_watch(&path, flags) {
                self.active_wds.push(wd);
            }
        }
    }

    /// Drain pending inotify events. Returns `true` only if a relevant target/theme
    /// file changed (ignoring unrelated writes in shared parent directories).
    pub fn drain_events(&mut self) -> bool {
        let mut saw_relevant = false;
        while let Ok(events) = self.inotify.read_events() {
            if events.is_empty() {
                break;
            }
            for ev in events {
                match &ev.name {
                    None => saw_relevant = true,
                    Some(name) if self.allowed_names.contains(name) => saw_relevant = true,
                    Some(_) => {}
                }
            }
        }
        if saw_relevant {
            self.arm_all();
        }
        saw_relevant
    }
}

fn nearest_existing_dir(path: &Path) -> PathBuf {
    let mut cur = path.to_path_buf();
    while !cur.exists() {
        let Some(parent) = cur.parent() else {
            break;
        };
        cur = parent.to_path_buf();
    }
    cur
}

/// Event-driven `inotify` watcher for Omarchy's agent usage JSON directory, live statusline
/// JSON directories, and Claude/Codex fast-mode config files (zero busy polling).
pub struct AgentWatcher {
    inotify: Inotify,
    targets: Vec<PathBuf>,
    active_wds: Vec<WatchDescriptor>,
}

impl AgentWatcher {
    pub fn new(targets: &[PathBuf]) -> Result<Self> {
        let inotify = Inotify::init(InitFlags::IN_NONBLOCK | InitFlags::IN_CLOEXEC)
            .context("failed to initialize agent inotify")?;
        let mut w = Self {
            inotify,
            targets: targets.to_vec(),
            active_wds: Vec::new(),
        };
        w.arm_all();
        Ok(w)
    }

    pub fn set_targets(&mut self, targets: &[PathBuf]) {
        if self.targets != targets {
            self.targets = targets.to_vec();
            self.arm_all();
        }
    }

    pub fn as_fd(&self) -> BorrowedFd<'_> {
        self.inotify.as_fd()
    }

    pub fn arm_all(&mut self) {
        for wd in self.active_wds.drain(..) {
            let _ = self.inotify.rm_watch(wd);
        }
        let flags = AddWatchFlags::IN_CLOSE_WRITE
            | AddWatchFlags::IN_MOVED_TO
            | AddWatchFlags::IN_CREATE
            | AddWatchFlags::IN_DELETE;

        let mut dirs = Vec::new();
        for target in &self.targets {
            if target.is_dir() {
                dirs.push(target.clone());
            } else if let Some(parent) = target.parent() {
                dirs.push(nearest_existing_dir(parent));
            }
        }
        dirs.sort();
        dirs.dedup();
        for dir in dirs {
            if let Ok(wd) = self.inotify.add_watch(&dir, flags) {
                self.active_wds.push(wd);
            }
        }
    }

    /// Drain pending inotify events. Returns `true` if any `.json` / `.toml` file or watched
    /// directory changed (ignoring temp `.tmp`/`.lock` files).
    pub fn drain_events(&mut self) -> bool {
        let mut relevant = false;
        let mut saw_dir_create = false;
        while let Ok(events) = self.inotify.read_events() {
            if events.is_empty() {
                break;
            }
            for ev in events {
                match ev.name.as_ref().and_then(|n| n.to_str()) {
                    None => relevant = true,
                    Some(name) if name.starts_with('.') || name.ends_with(".lock") => {}
                    Some(name)
                        if name.ends_with(".json")
                            || name.ends_with(".toml")
                            || name == "usage"
                            || name == "agents"
                            || name == "claude-touchbar" =>
                    {
                        relevant = true;
                        if !name.contains('.') {
                            saw_dir_create = true;
                        }
                    }
                    Some(_) => {}
                }
            }
        }
        if saw_dir_create {
            self.arm_all();
        }
        relevant
    }
}

/// Event-driven Linux `inotify` watcher for USB/HID device hotplug (`/dev/hidraw*` and
/// `/dev/bus/usb/*/*`), including `IN_ATTRIB` so devices are re-checked once `systemd-udevd`
/// finishes applying `TAG+="uaccess"` ACLs (zero busy polling).
pub struct DeviceWatcher {
    inotify: Inotify,
    dev_root: PathBuf,
    usb_root: PathBuf,
    dev_wd: Option<WatchDescriptor>,
    usb_root_wd: Option<WatchDescriptor>,
    usb_bus_wds: Vec<WatchDescriptor>,
}

impl DeviceWatcher {
    pub fn new() -> Result<Self> {
        Self::with_roots(PathBuf::from("/dev"), PathBuf::from("/dev/bus/usb"))
    }

    pub fn with_roots(dev_root: PathBuf, usb_root: PathBuf) -> Result<Self> {
        let inotify = Inotify::init(InitFlags::IN_NONBLOCK | InitFlags::IN_CLOEXEC)
            .context("failed to initialize device hotplug inotify")?;
        let mut w = Self {
            inotify,
            dev_root,
            usb_root,
            dev_wd: None,
            usb_root_wd: None,
            usb_bus_wds: Vec::new(),
        };
        w.arm_all();
        Ok(w)
    }

    pub fn as_fd(&self) -> BorrowedFd<'_> {
        self.inotify.as_fd()
    }

    pub fn arm_all(&mut self) {
        if let Some(wd) = self.dev_wd.take() {
            let _ = self.inotify.rm_watch(wd);
        }
        if let Some(wd) = self.usb_root_wd.take() {
            let _ = self.inotify.rm_watch(wd);
        }
        for wd in self.usb_bus_wds.drain(..) {
            let _ = self.inotify.rm_watch(wd);
        }

        let flags = AddWatchFlags::IN_CREATE | AddWatchFlags::IN_ATTRIB | AddWatchFlags::IN_DELETE;

        if self.dev_root.is_dir()
            && let Ok(wd) = self.inotify.add_watch(&self.dev_root, flags)
        {
            self.dev_wd = Some(wd);
        }

        if self.usb_root.is_dir() {
            if let Ok(wd) = self.inotify.add_watch(&self.usb_root, flags) {
                self.usb_root_wd = Some(wd);
            }
            if let Ok(entries) = std::fs::read_dir(&self.usb_root) {
                let mut buses: Vec<PathBuf> = entries
                    .filter_map(|e| e.ok())
                    .map(|e| e.path())
                    .filter(|p| {
                        p.is_dir()
                            && p.file_name()
                                .and_then(|n| n.to_str())
                                .is_some_and(is_ascii_digits)
                    })
                    .collect();
                buses.sort();
                for bus_dir in buses {
                    if let Ok(wd) = self.inotify.add_watch(&bus_dir, flags) {
                        self.usb_bus_wds.push(wd);
                    }
                }
            }
        }
    }

    /// Drain pending hotplug inotify events. Returns `true` only when a `hidraw*` node
    /// or USB bus/device node was created, deleted, or had its attributes/ACLs updated.
    pub fn drain_events(&mut self) -> bool {
        let mut relevant = false;
        let mut saw_bus_change = false;

        while let Ok(events) = self.inotify.read_events() {
            if events.is_empty() {
                break;
            }
            for ev in events {
                let Some(name) = ev.name.as_ref().and_then(|n| n.to_str()) else {
                    continue;
                };
                if self.dev_wd == Some(ev.wd) {
                    if name.starts_with("hidraw") {
                        relevant = true;
                    }
                } else if self.usb_root_wd == Some(ev.wd) {
                    if is_ascii_digits(name) {
                        relevant = true;
                        saw_bus_change = true;
                    }
                } else if self.usb_bus_wds.contains(&ev.wd) && is_ascii_digits(name) {
                    relevant = true;
                }
            }
        }

        if saw_bus_change {
            self.arm_all();
        }
        relevant
    }
}

fn is_ascii_digits(name: &str) -> bool {
    !name.is_empty() && name.bytes().all(|b| b.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    #[test]
    fn filters_unrelated_files_and_catches_atomic_theme_swap() {
        let tmp = TempDir::new().unwrap();
        let current = tmp.path().join("current");
        let theme_dir = current.join("theme");
        let next_dir = current.join("next-theme");
        fs::create_dir_all(&theme_dir).unwrap();
        let colors = theme_dir.join("colors.toml");
        fs::write(&colors, "accent = \"#7aa2f7\"\n").unwrap();

        let mut watcher = FileWatcher::new(std::slice::from_ref(&colors)).unwrap();

        // Unrelated file in `current/` must NOT trigger a reload
        fs::write(current.join("unrelated.txt"), "ignore").unwrap();
        assert!(!watcher.drain_events());

        // Atomic Omarchy-style directory swap (`rm -rf theme && mv next-theme theme`) MUST fire
        fs::create_dir_all(&next_dir).unwrap();
        fs::write(next_dir.join("colors.toml"), "accent = \"#bb9af7\"\n").unwrap();
        fs::remove_dir_all(&theme_dir).unwrap();
        fs::rename(&next_dir, &theme_dir).unwrap();
        assert!(watcher.drain_events());

        // Subsequent in-place write on the new `colors.toml` still fires after re-arm
        fs::write(&colors, "accent = \"#0db9d7\"\n").unwrap();
        assert!(watcher.drain_events());
    }

    #[test]
    fn device_watcher_filters_unrelated_nodes_and_tracks_hidraw_and_usb_hotplug() {
        let tmp = TempDir::new().unwrap();
        let dev_dir = tmp.path().join("dev");
        let usb_dir = dev_dir.join("bus").join("usb");
        fs::create_dir_all(&usb_dir).unwrap();

        let mut watcher = DeviceWatcher::with_roots(dev_dir.clone(), usb_dir.clone()).unwrap();

        // Unrelated /dev nodes must not trigger device rescans
        fs::write(dev_dir.join("tty0"), "").unwrap();
        fs::write(dev_dir.join("null"), "").unwrap();
        assert!(!watcher.drain_events());

        // hidraw creation and chmod/ACL (IN_ATTRIB) must fire
        let hidraw = dev_dir.join("hidraw10");
        fs::write(&hidraw, "").unwrap();
        assert!(watcher.drain_events());

        let mut perms = fs::metadata(&hidraw).unwrap().permissions();
        std::os::unix::fs::PermissionsExt::set_mode(&mut perms, 0o660);
        fs::set_permissions(&hidraw, perms).unwrap();
        assert!(watcher.drain_events());

        // New USB bus directory (e.g. Thunderbolt xHCI appearing after boot) must fire & auto-arm
        let bus1 = usb_dir.join("001");
        fs::create_dir(&bus1).unwrap();
        assert!(watcher.drain_events());

        // Subsequent USB device node inside the newly armed bus directory must fire
        let usb_dev = bus1.join("013");
        fs::write(&usb_dev, "").unwrap();
        assert!(watcher.drain_events());

        // Deletion must fire so stale onboard devices can be detached cleanly
        fs::remove_file(&hidraw).unwrap();
        assert!(watcher.drain_events());
    }
}
