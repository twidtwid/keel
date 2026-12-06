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
}
