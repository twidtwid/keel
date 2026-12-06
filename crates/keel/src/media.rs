use crate::actions::reset_child_signals;
use anyhow::{Context, Result};
use keel_render::{AlbumArt, MediaNowPlaying};
use nix::fcntl::{FcntlArg, OFlag, fcntl};
use nix::sys::signal::{Signal, kill};
use nix::unistd::{Pid, pipe, read, write};
use serde::Deserialize;
use std::collections::hash_map::DefaultHasher;
use std::f32::consts::PI;
use std::fs;
use std::hash::{Hash, Hasher};
use std::io::Read;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime};

/// Number of subtle spectrum bars displayed on the Galleon Media screen.
pub const VIZ_BARS: usize = 18;
/// Audio capture sample rate for the lightweight PipeWire monitor stream (16 kHz mono = 32 KB/s).
const AUDIO_SAMPLE_RATE: f32 = 16_000.0;
/// Samples per Hann-windowed Goertzel analysis frame (~32 ms).
const AUDIO_FRAME_SAMPLES: usize = 512;
/// Minimum interval between visualizer UI frames (~14 fps — smooth, calm, low USB/CPU load).
const VIZ_FRAME_INTERVAL: Duration = Duration::from_millis(70);
/// Interval between `omarchy-shell media status` refreshes while a deck is showing Media.
const MEDIA_POLL_INTERVAL: Duration = Duration::from_millis(1200);
/// Maximum cached album art PNGs on disk under `$XDG_CACHE_HOME/keel/art`.
const MAX_ART_CACHE_FILES: usize = 20;

/// Raw JSON shape returned by `omarchy-shell media status`.
#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
struct OmarchyMediaStatus {
    has_player: bool,
    has_media: bool,
    playing: bool,
    identity: String,
    desktop_entry: String,
    title: String,
    artist: String,
    album: String,
    art_url: String,
}

#[derive(Debug, Default)]
struct SharedState {
    active: bool,
    viz_active: bool,
    shutdown: bool,
    kick_seq: u64,
    meta_seq: u64,
    snapshot: MediaNowPlaying,
    /// Track metadata fingerprint so art & playing transitions are detected cleanly.
    art_key: Option<(String, Option<SystemTime>)>,
}

/// Non-blocking background media & subtle PipeWire audio visualizer service.
///
/// - Sleeps at 0% CPU whenever no connected deck with a screen is showing `ScreenLayout::Media`.
/// - Runs `omarchy-shell media status` on a background thread (never blocking HID/RGB `poll()`).
/// - Runs `parec` on `@DEFAULT_MONITOR@` ONLY when `active && playing`, stopping immediately on pause
///   or page switch.
/// - Signals the main daemon event loop via a non-blocking pipe wakeup fd.
pub struct MediaService {
    shared: Arc<(Mutex<SharedState>, Condvar)>,
    viz_cvar: Arc<Condvar>,
    viz_pid: Arc<AtomicI32>,
    wake_read: OwnedFd,
    meta_thread: Option<JoinHandle<()>>,
    viz_thread: Option<JoinHandle<()>>,
}

impl MediaService {
    pub fn new() -> Result<Self> {
        let (wake_read, wake_write) = pipe().context("failed to create media wakeup pipe")?;
        set_nonblock_cloexec(&wake_read)?;
        set_nonblock_cloexec(&wake_write)?;

        let shared = Arc::new((Mutex::new(SharedState::default()), Condvar::new()));
        let viz_cvar = Arc::new(Condvar::new());
        let viz_pid = Arc::new(AtomicI32::new(0));
        let wake_tx = Arc::new(wake_write);

        let meta_shared = Arc::clone(&shared);
        let meta_viz_cvar = Arc::clone(&viz_cvar);
        let meta_viz_pid = Arc::clone(&viz_pid);
        let meta_wake = Arc::clone(&wake_tx);
        let meta_thread = thread::Builder::new()
            .name("keel-media".to_string())
            .spawn(move || {
                metadata_worker_loop(meta_shared, meta_viz_cvar, meta_viz_pid, meta_wake);
            })
            .context("failed to spawn keel-media thread")?;

        let viz_shared = Arc::clone(&shared);
        let viz_cv = Arc::clone(&viz_cvar);
        let viz_pid_clone = Arc::clone(&viz_pid);
        let viz_wake = Arc::clone(&wake_tx);
        let viz_thread = thread::Builder::new()
            .name("keel-viz".to_string())
            .spawn(move || {
                visualizer_worker_loop(viz_shared, viz_cv, viz_pid_clone, viz_wake);
            })
            .context("failed to spawn keel-viz thread")?;

        Ok(Self {
            shared,
            viz_cvar,
            viz_pid,
            wake_read,
            meta_thread: Some(meta_thread),
            viz_thread: Some(viz_thread),
        })
    }

    pub fn wakeup_fd(&self) -> BorrowedFd<'_> {
        self.wake_read.as_fd()
    }

    /// Drain pending wakeup bytes after `poll()` reports readability.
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

    /// Enable or pause background media metadata polling and optional PipeWire audio visualizer.
    pub fn set_active(&self, active: bool, viz_active: bool) {
        let viz_active = active && viz_active;
        let (lock, cvar) = &*self.shared;
        let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
        if st.active == active && st.viz_active == viz_active {
            return;
        }
        let was_active = st.active;
        st.active = active;
        st.viz_active = viz_active;
        if active && !was_active {
            st.kick_seq = st.kick_seq.wrapping_add(1);
        }
        if !viz_active {
            st.snapshot.levels.clear();
            stop_visualizer_child(&self.viz_pid);
        }
        drop(st);
        cvar.notify_all();
        self.viz_cvar.notify_all();
    }

    /// Monotonic counter incremented whenever track metadata (title/artist/source/playing) changes.
    #[must_use]
    pub fn metadata_seq(&self) -> u64 {
        self.shared
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .meta_seq
    }

    /// Trigger an immediate metadata poll (e.g. right after pressing Play/Pause, Next, or Source).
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
    pub fn snapshot(&self) -> MediaNowPlaying {
        let (lock, _) = &*self.shared;
        lock.lock()
            .unwrap_or_else(|e| e.into_inner())
            .snapshot
            .clone()
    }
}

impl Drop for MediaService {
    fn drop(&mut self) {
        let (lock, cvar) = &*self.shared;
        if let Ok(mut st) = lock.lock() {
            st.shutdown = true;
            st.active = false;
        }
        stop_visualizer_child(&self.viz_pid);
        cvar.notify_all();
        self.viz_cvar.notify_all();
        if let Some(h) = self.meta_thread.take() {
            let _ = h.join();
        }
        if let Some(h) = self.viz_thread.take() {
            let _ = h.join();
        }
    }
}

/// Synchronously fetch live Omarchy media info + album art for `keel preview --page Media`.
#[must_use]
pub fn fetch_live_preview_media() -> Option<MediaNowPlaying> {
    let raw = query_omarchy_media_status()?;
    if !raw.has_media {
        return Some(MediaNowPlaying::default());
    }
    let art = if raw.art_url.is_empty() {
        None
    } else {
        load_album_art(&raw.art_url)
    };
    let levels = if raw.playing {
        // Gentle illustrative resting curve for static offline PNG previews
        vec![
            0.22, 0.36, 0.54, 0.68, 0.58, 0.74, 0.62, 0.48, 0.64, 0.52, 0.44, 0.56, 0.42, 0.34,
            0.28, 0.22, 0.16, 0.12,
        ]
    } else {
        Vec::new()
    };
    Some(MediaNowPlaying {
        has_media: raw.has_media,
        playing: raw.playing,
        source: format_source_name(&raw),
        title: raw.title,
        artist: raw.artist,
        album: raw.album,
        art,
        levels,
    })
}

fn metadata_worker_loop(
    shared: Arc<(Mutex<SharedState>, Condvar)>,
    viz_cvar: Arc<Condvar>,
    viz_pid: Arc<AtomicI32>,
    wake_tx: Arc<OwnedFd>,
) {
    let (lock, cvar) = &*shared;
    let mut last_kick = u64::MAX;

    loop {
        let (active, shutdown, prev_art_key, kicked) = {
            let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
            while !st.active && !st.shutdown {
                st = cvar.wait(st).unwrap_or_else(|e| e.into_inner());
            }
            if st.shutdown {
                return;
            }
            let kicked = st.kick_seq != last_kick;
            last_kick = st.kick_seq;
            (st.active, st.shutdown, st.art_key.clone(), kicked)
        };
        if shutdown || !active {
            continue;
        }

        // If kicked by a key press, wait a tiny moment so the player updates MPRIS first.
        if kicked {
            thread::sleep(Duration::from_millis(160));
        }

        let status = query_omarchy_media_status().unwrap_or_default();
        let next_art_key = if status.has_media && !status.art_url.is_empty() {
            let mtime = file_url_to_path(&status.art_url)
                .and_then(|p| fs::metadata(p).ok())
                .and_then(|m| m.modified().ok());
            Some((status.art_url.clone(), mtime))
        } else {
            None
        };

        let new_art = if next_art_key == prev_art_key {
            None // keep existing decoded artwork
        } else {
            Some(
                next_art_key
                    .as_ref()
                    .and_then(|(url, _)| load_album_art(url)),
            )
        };

        let source = format_source_name(&status);
        let mut changed = false;
        let mut playing_changed = false;

        {
            let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
            if st.shutdown {
                return;
            }
            let snap = &mut st.snapshot;
            if snap.has_media != status.has_media
                || snap.playing != status.playing
                || snap.source != source
                || snap.title != status.title
                || snap.artist != status.artist
                || snap.album != status.album
            {
                playing_changed =
                    snap.playing != status.playing || snap.has_media != status.has_media;
                snap.has_media = status.has_media;
                snap.playing = status.playing;
                snap.source = source;
                snap.title = status.title;
                snap.artist = status.artist;
                snap.album = status.album;
                if !snap.playing || !snap.has_media {
                    snap.levels.clear();
                }
                changed = true;
            }
            if let Some(art_opt) = new_art {
                snap.art = art_opt;
                st.art_key = next_art_key;
                changed = true;
            }
            if changed {
                st.meta_seq = st.meta_seq.wrapping_add(1);
            }
            if !st.viz_active || !st.snapshot.playing || !st.snapshot.has_media {
                stop_visualizer_child(&viz_pid);
            }
        }

        if playing_changed {
            viz_cvar.notify_all();
        }
        if changed {
            signal_wakeup(&wake_tx);
        }

        // Sleep until next poll interval or kick/state change.
        let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
        if !st.shutdown && st.active && st.kick_seq == last_kick {
            let (guard, _) = cvar
                .wait_timeout(st, MEDIA_POLL_INTERVAL)
                .unwrap_or_else(|e| e.into_inner());
            st = guard;
        }
        if st.shutdown {
            return;
        }
    }
}

fn visualizer_worker_loop(
    shared: Arc<(Mutex<SharedState>, Condvar)>,
    viz_cvar: Arc<Condvar>,
    viz_pid: Arc<AtomicI32>,
    wake_tx: Arc<OwnedFd>,
) {
    let (lock, _) = &*shared;
    let analyzer = SpectrumAnalyzer::new(VIZ_BARS, AUDIO_SAMPLE_RATE, AUDIO_FRAME_SAMPLES);
    let mut smoothed = [0.0f32; VIZ_BARS];
    let mut agc_peak = 0.004f32;

    loop {
        {
            let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
            while !st.shutdown && !(st.viz_active && st.snapshot.has_media && st.snapshot.playing) {
                st = viz_cvar.wait(st).unwrap_or_else(|e| e.into_inner());
            }
            if st.shutdown {
                return;
            }
        }

        let mut cmd = Command::new("parec");
        cmd.args([
            "--format=s16le",
            "--rate=16000",
            "--channels=1",
            "--latency-msec=40",
            "-d",
            "@DEFAULT_MONITOR@",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
        reset_child_signals(&mut cmd);

        let Ok(mut child) = cmd.spawn() else {
            // parec unavailable — sleep cleanly until state changes
            thread::sleep(Duration::from_secs(3));
            continue;
        };
        viz_pid.store(child.id() as i32, Ordering::SeqCst);

        let Some(mut stdout) = child.stdout.take() else {
            let _ = child.kill();
            let _ = child.wait();
            viz_pid.store(0, Ordering::SeqCst);
            continue;
        };

        let mut raw_buf = vec![0u8; AUDIO_FRAME_SAMPLES * 2];
        let mut samples = vec![0.0f32; AUDIO_FRAME_SAMPLES];
        let mut last_emit = Instant::now() - VIZ_FRAME_INTERVAL;
        let mut last_sent = [0.0f32; VIZ_BARS];
        let should_stop = AtomicBool::new(false);

        while !should_stop.load(Ordering::Relaxed) {
            if stdout.read_exact(&mut raw_buf).is_err() {
                break;
            }

            // Re-check active && playing cleanly without holding lock during read
            {
                let st = lock.lock().unwrap_or_else(|e| e.into_inner());
                if st.shutdown || !(st.viz_active && st.snapshot.has_media && st.snapshot.playing) {
                    should_stop.store(true, Ordering::Relaxed);
                    break;
                }
            }

            let (pairs, _) = raw_buf.as_chunks::<2>();
            for (dst, &chunk) in samples.iter_mut().zip(pairs) {
                let s = i16::from_le_bytes(chunk);
                *dst = f32::from(s) / 32768.0;
            }

            let raw_bands = analyzer.compute(&samples);
            let frame_peak = raw_bands.iter().copied().fold(0.0f32, f32::max);
            // Adaptive AGC calibrated for narrowband Goertzel magnitudes on desktop-volume music,
            // with a clean silence gate so quiet/silent audio rests flat.
            if frame_peak > agc_peak {
                agc_peak = agc_peak * 0.72 + frame_peak * 0.28;
            } else {
                agc_peak = (agc_peak * 0.985).max(0.0015);
            }

            let silent = frame_peak < 0.00025;
            for i in 0..VIZ_BARS {
                let target = if silent {
                    0.0
                } else {
                    let ratio = (raw_bands[i] / (agc_peak * 0.95)).clamp(0.0, 1.0);
                    // Perceptual compression so subtle melodies and bass hits both read clearly
                    ratio.powf(0.55)
                };
                let prev = smoothed[i];
                let alpha = if target > prev { 0.42 } else { 0.18 };
                smoothed[i] = prev + (target - prev) * alpha;
                if smoothed[i] < 0.015 {
                    smoothed[i] = 0.0;
                }
            }

            // Gentle spatial blend across neighboring bars (0.12 / 0.76 / 0.12)
            let mut soft = [0.0f32; VIZ_BARS];
            for i in 0..VIZ_BARS {
                let l = if i > 0 { smoothed[i - 1] } else { smoothed[i] };
                let r = if i + 1 < VIZ_BARS {
                    smoothed[i + 1]
                } else {
                    smoothed[i]
                };
                soft[i] = (l * 0.12 + smoothed[i] * 0.76 + r * 0.12).clamp(0.0, 1.0);
            }

            let now = Instant::now();
            if now.duration_since(last_emit) >= VIZ_FRAME_INTERVAL {
                let delta = soft
                    .iter()
                    .zip(last_sent.iter())
                    .map(|(a, b)| (a - b).abs())
                    .fold(0.0f32, f32::max);
                if delta >= 0.015 {
                    last_sent = soft;
                    last_emit = now;
                    {
                        let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
                        if st.active && st.snapshot.playing {
                            st.snapshot.levels = soft.to_vec();
                        }
                    }
                    signal_wakeup(&wake_tx);
                }
            }
        }

        stop_visualizer_child(&viz_pid);
        let _ = child.kill();
        let _ = child.wait();
        viz_pid.store(0, Ordering::SeqCst);
        smoothed.fill(0.0);
    }
}

fn stop_visualizer_child(viz_pid: &AtomicI32) {
    let pid = viz_pid.load(Ordering::SeqCst);
    if pid > 0 {
        let _ = kill(Pid::from_raw(pid), Signal::SIGTERM);
    }
}

fn signal_wakeup(fd: &OwnedFd) {
    let _ = write(fd, &[1u8]);
}

fn set_nonblock_cloexec(fd: &OwnedFd) -> Result<()> {
    let flags = OFlag::from_bits_truncate(fcntl(fd, FcntlArg::F_GETFL)?);
    fcntl(fd, FcntlArg::F_SETFL(flags | OFlag::O_NONBLOCK))?;
    fcntl(fd, FcntlArg::F_SETFD(nix::fcntl::FdFlag::FD_CLOEXEC))?;
    Ok(())
}

fn query_omarchy_media_status() -> Option<OmarchyMediaStatus> {
    let mut cmd = Command::new("omarchy-shell");
    cmd.args(["media", "status"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    reset_child_signals(&mut cmd);
    let out = cmd.output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8(out.stdout).ok()?;
    parse_omarchy_media_status(&text)
}

fn parse_omarchy_media_status(raw: &str) -> Option<OmarchyMediaStatus> {
    let trimmed = raw.trim();
    if !trimmed.starts_with('{') {
        return None;
    }
    serde_json::from_str::<OmarchyMediaStatus>(trimmed).ok()
}

fn format_source_name(st: &OmarchyMediaStatus) -> String {
    let combined = format!(
        "{} {} {}",
        st.identity.to_ascii_lowercase(),
        st.desktop_entry.to_ascii_lowercase(),
        st.art_url.to_ascii_lowercase()
    );
    if combined.contains("apple") || combined.contains("mzstatic") || combined.contains("cider") {
        "Apple Music".to_string()
    } else if combined.contains("spotify") || combined.contains("scdn.co") {
        "Spotify".to_string()
    } else if combined.contains("youtube") || combined.contains("ytimg") {
        "YouTube".to_string()
    } else if combined.contains("tidal") {
        "Tidal".to_string()
    } else if combined.contains("soundcloud") {
        "SoundCloud".to_string()
    } else if !st.identity.trim().is_empty() {
        st.identity.trim().to_string()
    } else if !st.desktop_entry.trim().is_empty() {
        st.desktop_entry.trim().to_string()
    } else {
        "Media".to_string()
    }
}

fn file_url_to_path(url: &str) -> Option<PathBuf> {
    let rest = url.strip_prefix("file://")?;
    Some(PathBuf::from(percent_decode(rest)))
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(h), Some(l)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2]))
        {
            out.push((h << 4) | l);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

const fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn art_cache_dir() -> PathBuf {
    if let Ok(cache) = std::env::var("XDG_CACHE_HOME")
        && !cache.is_empty()
    {
        return PathBuf::from(cache).join("keel").join("art");
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".to_string());
    PathBuf::from(home).join(".cache").join("keel").join("art")
}

fn load_album_art(url: &str) -> Option<AlbumArt> {
    // 1. Local `file://...` artwork (e.g. Chromium / Apple Music web app / local players)
    if let Some(path) = file_url_to_path(url) {
        let bytes = fs::read(&path).ok()?;
        if is_png(&bytes) {
            return AlbumArt::from_png_bytes(&bytes);
        }
        // Local JPEG / WebP file: convert to PNG via ffmpeg/magick into bounded cache
        return convert_local_to_album_art(&path, url);
    }

    // 2. Remote `https://...` / `http://...` artwork (e.g. Spotify scdn.co, Apple Music mzstatic.com)
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return None;
    }
    let cache_dir = art_cache_dir();
    let _ = fs::create_dir_all(&cache_dir);
    let key = hash_url(url);
    let cached_png = cache_dir.join(format!("{key:016x}.png"));
    if let Ok(bytes) = fs::read(&cached_png)
        && let Some(art) = AlbumArt::from_png_bytes(&bytes)
    {
        return Some(art);
    }

    let raw_tmp = cache_dir.join(format!("{key:016x}.tmp"));
    let mut curl = Command::new("curl");
    curl.args([
        "--silent",
        "--show-error",
        "--fail",
        "--location",
        "--max-time",
        "4",
        "--max-filesize",
        "5242880",
        "--output",
    ])
    .arg(&raw_tmp)
    .arg(url)
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::null());
    reset_child_signals(&mut curl);

    let ok = curl.status().is_ok_and(|s| s.success());
    if !ok {
        let _ = fs::remove_file(&raw_tmp);
        return None;
    }

    let result = if let Ok(bytes) = fs::read(&raw_tmp)
        && is_png(&bytes)
    {
        let _ = fs::rename(&raw_tmp, &cached_png);
        AlbumArt::from_png_bytes(&bytes)
    } else {
        let converted = convert_image_to_png(&raw_tmp, &cached_png);
        let _ = fs::remove_file(&raw_tmp);
        if converted {
            fs::read(&cached_png)
                .ok()
                .and_then(|b| AlbumArt::from_png_bytes(&b))
        } else {
            None
        }
    };

    prune_art_cache(&cache_dir);
    result
}

fn convert_local_to_album_art(src: &Path, key_url: &str) -> Option<AlbumArt> {
    let cache_dir = art_cache_dir();
    let _ = fs::create_dir_all(&cache_dir);
    let key = hash_url(key_url);
    let cached_png = cache_dir.join(format!("{key:016x}.png"));
    if !convert_image_to_png(src, &cached_png) {
        return None;
    }
    let art = fs::read(&cached_png)
        .ok()
        .and_then(|b| AlbumArt::from_png_bytes(&b));
    prune_art_cache(&cache_dir);
    art
}

fn convert_image_to_png(src: &Path, dst_png: &Path) -> bool {
    // Prefer ffmpeg (fast, supports JPEG/WebP/AVIF/PNG), fall back to ImageMagick `magick`.
    let mut ff = Command::new("ffmpeg");
    ff.args(["-y", "-loglevel", "error", "-i"])
        .arg(src)
        .args([
            "-vf",
            "scale=244:244:force_original_aspect_ratio=increase,crop=244:244",
            "-frames:v",
            "1",
        ])
        .arg(dst_png)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    reset_child_signals(&mut ff);
    if ff.status().is_ok_and(|s| s.success()) && dst_png.exists() {
        return true;
    }

    let mut mg = Command::new("magick");
    mg.arg(src)
        .args([
            "-resize", "244x244^", "-gravity", "center", "-extent", "244x244",
        ])
        .arg(dst_png)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    reset_child_signals(&mut mg);
    mg.status().is_ok_and(|s| s.success()) && dst_png.exists()
}

fn prune_art_cache(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(SystemTime, PathBuf)> = entries
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            if p.extension().and_then(|s| s.to_str()) != Some("png") {
                return None;
            }
            let mtime = e.metadata().ok()?.modified().ok()?;
            Some((mtime, p))
        })
        .collect();
    if files.len() <= MAX_ART_CACHE_FILES {
        return;
    }
    files.sort_by_key(|a| std::cmp::Reverse(a.0));
    for (_, old) in files.into_iter().skip(MAX_ART_CACHE_FILES) {
        let _ = fs::remove_file(old);
    }
}

fn is_png(bytes: &[u8]) -> bool {
    bytes.len() >= 8 && bytes[..8] == [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]
}

fn hash_url(url: &str) -> u64 {
    let mut h = DefaultHasher::new();
    url.hash(&mut h);
    h.finish()
}

/// Lightweight pure-Rust log-spaced Goertzel filter bank (zero FFT crate needed).
struct SpectrumAnalyzer {
    window: Vec<f32>,
    coeffs: Vec<f32>,
    band_weights: Vec<f32>,
}

impl SpectrumAnalyzer {
    fn new(bars: usize, sample_rate: f32, frame_len: usize) -> Self {
        let window: Vec<f32> = (0..frame_len)
            .map(|i| {
                0.5 * (1.0 - (2.0 * PI * i as f32 / (frame_len.saturating_sub(1)) as f32).cos())
            })
            .collect();

        // Log-spaced musical bands from 65 Hz (bass) to 5200 Hz (presence/air)
        let f_min = 65.0f32;
        let f_max = 5200.0f32;
        let ratio = (f_max / f_min).powf(1.0 / (bars.saturating_sub(1).max(1) as f32));

        let mut coeffs = Vec::with_capacity(bars);
        let mut band_weights = Vec::with_capacity(bars);
        for i in 0..bars {
            let freq = f_min * ratio.powi(i as i32);
            let omega = 2.0 * PI * freq / sample_rate;
            coeffs.push(2.0 * omega.cos());
            // Pink-spectrum tilt so mids and highs dance evenly alongside bass
            let tilt = 0.75 + 1.45 * (i as f32 / bars.saturating_sub(1).max(1) as f32);
            band_weights.push(tilt);
        }

        Self {
            window,
            coeffs,
            band_weights,
        }
    }

    fn compute(&self, samples: &[f32]) -> Vec<f32> {
        let n = samples.len().min(self.window.len());
        if n == 0 {
            return vec![0.0; self.coeffs.len()];
        }
        let inv_n = 2.0 / n as f32;
        let mut out = Vec::with_capacity(self.coeffs.len());

        for (&coeff, &weight) in self.coeffs.iter().zip(self.band_weights.iter()) {
            let mut s1 = 0.0f32;
            let mut s2 = 0.0f32;
            for i in 0..n {
                let x = samples[i] * self.window[i];
                let s0 = x + coeff * s1 - s2;
                s2 = s1;
                s1 = s0;
            }
            let power = (s1 * s1 + s2 * s2 - coeff * s1 * s2).max(0.0);
            let mag = power.sqrt() * inv_n * weight;
            out.push(mag);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_omarchy_media_json_and_detects_apple_music_and_spotify() {
        let raw = r#"{"hasPlayer":true,"hasMedia":true,"playing":true,"identity":"Chromium","desktopEntry":"","title":"Defected Radio","artist":"Monki","album":"","artUrl":"file:///tmp/.org.chromium.Chromium.abc"}"#;
        let st = parse_omarchy_media_status(raw).unwrap();
        assert!(st.has_media && st.playing);
        assert_eq!(format_source_name(&st), "Chromium");

        let apple = OmarchyMediaStatus {
            identity: "Chromium".into(),
            art_url: "https://is1-ssl.mzstatic.com/image/thumb/Music/600x600bb.jpg".into(),
            ..Default::default()
        };
        assert_eq!(format_source_name(&apple), "Apple Music");

        let spotify = OmarchyMediaStatus {
            identity: "Spotify".into(),
            art_url: "https://i.scdn.co/image/ab67616d0000b273".into(),
            ..Default::default()
        };
        assert_eq!(format_source_name(&spotify), "Spotify");
    }

    #[test]
    fn goertzel_spectrum_peaks_on_pure_tone_and_zeroes_on_silence() {
        let analyzer = SpectrumAnalyzer::new(VIZ_BARS, AUDIO_SAMPLE_RATE, AUDIO_FRAME_SAMPLES);
        let silence = vec![0.0f32; AUDIO_FRAME_SAMPLES];
        let z = analyzer.compute(&silence);
        assert!(z.iter().all(|&v| v == 0.0));

        // 440 Hz sine wave should peak sharply in the mid-low band (~band 7)
        let tone: Vec<f32> = (0..AUDIO_FRAME_SAMPLES)
            .map(|i| (2.0 * PI * 440.0 * i as f32 / AUDIO_SAMPLE_RATE).sin())
            .collect();
        let mags = analyzer.compute(&tone);
        let (peak_idx, peak_val) = mags
            .iter()
            .copied()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .unwrap();
        let avg = mags.iter().sum::<f32>() / mags.len() as f32;
        assert!(
            peak_val > 0.08 && peak_val > avg * 4.0,
            "expected sharp 440Hz peak, got peak={peak_val} avg={avg}"
        );
        assert!(
            (6..=9).contains(&peak_idx),
            "440Hz peaked at unexpected band {peak_idx}"
        );
    }

    #[test]
    fn decodes_percent_encoded_file_urls() {
        assert_eq!(
            file_url_to_path("file:///tmp/Album%20Art%2001.png"),
            Some(PathBuf::from("/tmp/Album Art 01.png"))
        );
        assert_eq!(file_url_to_path("https://example.com/a.jpg"), None);
    }
}
