use anyhow::{Context, Result};
use nix::sys::inotify::{AddWatchFlags, InitFlags, Inotify};
use std::os::fd::{AsFd, BorrowedFd};
use std::path::{Path, PathBuf};

/// Event-driven Linux `inotify` watcher that handles Omarchy's symlink/atomic-swap
/// theme switches and config hot-reloads with zero polling.
pub struct FileWatcher {
    inotify: Inotify,
    watched_paths: Vec<PathBuf>,
}

impl FileWatcher {
    pub fn new(targets: &[PathBuf]) -> Result<Self> {
        let inotify = Inotify::init(InitFlags::IN_NONBLOCK | InitFlags::IN_CLOEXEC)
            .context("failed to initialize inotify")?;
        let mut watcher = Self {
            inotify,
            watched_paths: targets.to_vec(),
        };
        watcher.arm_all();
        Ok(watcher)
    }

    pub fn as_fd(&self) -> BorrowedFd<'_> {
        self.inotify.as_fd()
    }

    /// Re-arm watches on all target paths (and their nearest existing ancestors so
    /// symlink swaps like `~/.local/state/omarchy/current/theme` always fire).
    pub fn arm_all(&mut self) {
        let flags = AddWatchFlags::IN_CLOSE_WRITE
            | AddWatchFlags::IN_MOVED_TO
            | AddWatchFlags::IN_CREATE
            | AddWatchFlags::IN_DELETE
            | AddWatchFlags::IN_ATTRIB;

        let mut dirs_to_watch = Vec::new();
        for target in &self.watched_paths {
            // Watch the target's parent directory (and grandparent for symlinked `current/theme`).
            if let Some(parent) = target.parent() {
                dirs_to_watch.push(nearest_existing_dir(parent));
                if let Some(grandparent) = parent.parent() {
                    dirs_to_watch.push(nearest_existing_dir(grandparent));
                }
            }
            if target.exists() {
                dirs_to_watch.push(target.clone());
            }
        }

        dirs_to_watch.sort();
        dirs_to_watch.dedup();
        for path in dirs_to_watch {
            let _ = self.inotify.add_watch(&path, flags);
        }
    }

    /// Drain pending inotify events. Returns `true` if any change occurred, and re-arms watches.
    pub fn drain_events(&mut self) -> bool {
        let mut saw_any = false;
        while let Ok(events) = self.inotify.read_events() {
            if events.is_empty() {
                break;
            }
            saw_any = true;
        }
        if saw_any {
            self.arm_all();
        }
        saw_any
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
