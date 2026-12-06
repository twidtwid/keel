mod actions;
mod agents_ui;
mod compositor;
mod daemon;
mod ipc;
mod media;
mod notifications;
mod system;
mod timer;
mod watcher;

use anyhow::{Context, Result, bail};
use ipc::{KeyEffect, PulseStyle, Request, Response};
use keel_core::{
    ActionConfig, AgentStore, Config, Locale, OmarchyTheme, RgbMode, ScreenLayout, ThemeStyle,
};
use keel_render::{DialHint, FontSet, ScreenModel, encode_png, render_deck_preview};
use keel_streamdeck::ALL_DECKS;
use notifications::SignalKind;
use pico_args::Arguments;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

const HELP: &str = "\
keel — unified Corsair RGB & Stream Deck daemon for Linux / Omarchy

USAGE:
  keel daemon [--config PATH] [--socket PATH] [--exclude SLUG]...
  keel status [--json] [--socket PATH]
  keel signal <error|attention|warn|success|info> [TITLE] [BODY] [--duration SECS] [--device SLUG] [--no-rgb] [--no-toast] [--json]
  keel agents [--json] [--socket PATH]
  keel media [--json] [--socket PATH]
  keel timer <start|pause|toggle|reset|status> [--minutes N] [--json] [--socket PATH]
  keel locale [auto|en|fr|de|ja] [--json] [--socket PATH]
  keel rgb set <theme|onboard|COLOR> [--style palette|gradient|duotone|accent|focus|aurora] [--brightness 0..100] [--json]
  keel rgb style <next|prev|palette|gradient|duotone|accent|focus|aurora> [--json]
  keel rgb brightness <up|down|+N|-N|0..100> [STEP] [--json]
  keel rgb pulse <COLOR> [--style ripple|sweep|heartbeat|breathe] [--origin KEY] [--cycles N] [--duration SECS] [--json]
  keel rgb key <KEY[,KEY...]> <COLOR> [--effect steady|pulse] [--duration SECS] [--json]
  keel rgb clear [--json]
  keel page <NAME|next|prev> [--device SLUG] [--json]
  keel screen notify <TITLE> [BODY] [--duration SECS] [--device SLUG] [--json]
  keel preview --device <SLUG> [--page NAME] [--locale en|fr|de|ja] [--theme PATH] --out <PNG> [--config PATH]
  keel reload [--json]
  keel check [--config PATH] [--json]
  keel --version | --help

DEVICE SLUGS:
  galleon-100-sd | stream-deck-plus | stream-deck-mini
";

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("keel: {err:#}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<()> {
    let mut args = Arguments::from_env();
    if args.contains(["-V", "--version"]) {
        println!("keel {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }

    if args.contains(["-h", "--help"]) {
        print!("{HELP}");
        return Ok(());
    }

    let Some(cmd) = args.subcommand()? else {
        reject_extra(args)?;
        print!("{HELP}");
        return Ok(());
    };
    if cmd == "help" {
        print!("{HELP}");
        return Ok(());
    }

    let json_out = args.contains("--json");
    let socket: PathBuf = args
        .opt_value_from_str("--socket")?
        .unwrap_or_else(Config::default_socket_path);

    match cmd.as_str() {
        "daemon" => {
            let config: PathBuf = args
                .opt_value_from_str("--config")?
                .unwrap_or_else(Config::default_config_path);
            let exclude: Vec<String> = args.values_from_str("--exclude")?;
            reject_extra(args)?;
            daemon::Daemon::run(config, socket, exclude)
        }
        "check" => {
            let config_path: PathBuf = args
                .opt_value_from_str("--config")?
                .unwrap_or_else(Config::default_config_path);
            reject_extra(args)?;
            let cfg = Config::load_or_default(&config_path)?;
            let theme_path = cfg.theme_file();
            let theme_present = theme_path.exists();
            let theme = OmarchyTheme::load(&theme_path).unwrap_or_default();
            let locale = cfg.resolved_locale();
            if json_out {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "ok": true,
                        "config_path": config_path,
                        "config_exists": config_path.exists(),
                        "theme_path": theme_path,
                        "theme_exists": theme_present,
                        "theme_accent": theme.accent.to_hex(),
                        "rgb_mode": cfg.rgb.mode,
                        "rgb_style": cfg.rgb.style,
                        "brightness": cfg.rgb.brightness,
                        "locale": locale.code(),
                    }))?
                );
            } else {
                println!(
                    "ok: config={} (mode={:?}, style={:?}, brightness={}%, locale={}) theme={} (accent={})",
                    config_path.display(),
                    cfg.rgb.mode,
                    cfg.rgb.style,
                    cfg.rgb.brightness,
                    locale.code(),
                    if theme_present {
                        theme_path.display().to_string()
                    } else {
                        "fallback".to_string()
                    },
                    theme.accent
                );
            }
            Ok(())
        }
        "preview" => handle_preview(args),
        "status" => {
            reject_extra(args)?;
            let resp = send_ipc(&socket, &Request::Status)?;
            print_response(&resp, json_out)
        }
        "reload" => {
            reject_extra(args)?;
            let resp = send_ipc(&socket, &Request::Reload)?;
            print_response(&resp, json_out)
        }
        "signal" => handle_signal(args, &socket, json_out),
        "agents" => {
            reject_extra(args)?;
            let resp = send_ipc(&socket, &Request::AgentsStatus)?;
            print_response(&resp, json_out)
        }
        "media" => {
            reject_extra(args)?;
            let resp = send_ipc(&socket, &Request::MediaStatus)?;
            print_response(&resp, json_out)
        }
        "timer" => handle_timer(args, &socket, json_out),
        "locale" => {
            let target: Option<String> = args.opt_free_from_str()?;
            reject_extra(args)?;
            let resp = send_ipc(&socket, &Request::Locale { target })?;
            print_response(&resp, json_out)
        }
        "rgb" => handle_rgb(args, &socket, json_out),
        "page" => {
            let device: Option<String> = args.opt_value_from_str("--device")?;
            let target: String = args
                .free_from_str()
                .context("expected page target: <name> | next | prev")?;
            reject_extra(args)?;
            let resp = send_ipc(&socket, &Request::PageSet { device, target })?;
            print_response(&resp, json_out)
        }
        "screen" => handle_screen(args, &socket, json_out),
        other => bail!("unknown command '{other}' (run `keel --help`)"),
    }
}

fn handle_signal(mut args: Arguments, socket: &Path, json_out: bool) -> Result<()> {
    let device: Option<String> = args.opt_value_from_str("--device")?;
    let duration_secs: f32 = args.opt_value_from_str("--duration")?.unwrap_or(4.0);
    let no_rgb = args.contains("--no-rgb");
    let no_toast = args.contains("--no-toast");
    let kind_raw: String = args
        .free_from_str()
        .context("expected signal kind: error | attention | warn | success | info")?;
    let kind = SignalKind::parse(&kind_raw).ok_or_else(|| {
        anyhow::anyhow!(
            "unknown signal kind '{kind_raw}' (expected error, attention, warn, success, or info)"
        )
    })?;
    let title: Option<String> = args.opt_free_from_str()?;
    let body: Option<String> = args.opt_free_from_str()?;
    reject_extra(args)?;

    let resp = send_ipc(
        socket,
        &Request::Signal {
            kind,
            title,
            body,
            device,
            duration_secs,
            no_rgb,
            no_toast,
        },
    )?;
    print_response(&resp, json_out)
}

fn handle_timer(mut args: Arguments, socket: &Path, json_out: bool) -> Result<()> {
    let minutes: Option<u16> = args.opt_value_from_str("--minutes")?;
    let action: String = args
        .opt_free_from_str()?
        .unwrap_or_else(|| "status".to_string());
    reject_extra(args)?;
    let resp = send_ipc(socket, &Request::Timer { action, minutes })?;
    print_response(&resp, json_out)
}

fn handle_preview(mut args: Arguments) -> Result<()> {
    let config_path: PathBuf = args
        .opt_value_from_str("--config")?
        .unwrap_or_else(Config::default_config_path);
    let slug: String = args
        .value_from_str("--device")
        .context("expected --device <galleon-100-sd|stream-deck-plus|stream-deck-mini>")?;
    let page_name: Option<String> = args.opt_value_from_str("--page")?;
    let locale_arg: Option<String> = args.opt_value_from_str("--locale")?;
    let theme_arg: Option<PathBuf> = args.opt_value_from_str("--theme")?;
    let out_path: PathBuf = args
        .value_from_str("--out")
        .context("expected --out <PNG>")?;
    reject_extra(args)?;

    let spec = ALL_DECKS
        .iter()
        .find(|d| d.slug == slug)
        .ok_or_else(|| anyhow::anyhow!("unknown device slug '{slug}'"))?;
    let cfg = Config::load_or_default(&config_path)?;
    let theme_path = theme_arg.unwrap_or_else(|| cfg.theme_file());
    let theme = OmarchyTheme::load(&theme_path).unwrap_or_default();
    let locale = match locale_arg {
        Some(raw) => Locale::parse(&raw).ok_or_else(|| {
            anyhow::anyhow!("unsupported --locale '{raw}' (expected en, fr, de, or ja)")
        })?,
        None => cfg.resolved_locale(),
    };
    let tr = locale.strings();
    let fonts = FontSet::load_system()?;
    let deck_cfg = cfg.deck_config_for(spec.slug);
    let (page_idx, page) = match page_name {
        Some(ref name) => deck_cfg
            .pages
            .iter()
            .enumerate()
            .find(|(_, p)| p.name.eq_ignore_ascii_case(name))
            .ok_or_else(|| anyhow::anyhow!("unknown page '{name}'"))?,
        None => deck_cfg
            .pages
            .first()
            .map(|p| (0, p))
            .ok_or_else(|| anyhow::anyhow!("deck has no pages"))?,
    };

    let agents = AgentStore::load(cfg.agent_paths());
    let layout = deck_cfg.effective_screen(page_idx);
    let page_accent = page
        .color
        .as_deref()
        .and_then(|c| theme.resolve_color(c).ok());
    let loc_page_name = tr.localize_page(&page.name).to_string();
    let live_sys = if layout == ScreenLayout::System {
        Some(system::fetch_live_preview_system(
            false,
            cfg.rgb.style.name().to_string(),
            false,
            25 * 60,
            25 * 60,
        ))
    } else {
        None
    };

    let live_tile = agents_ui::TileLiveState {
        muted: false,
        nightlight_on: live_sys.as_ref().is_some_and(|s| s.nightlight_on),
        dnd_on: false,
        focus_running: false,
        focus_label: "25:00".to_string(),
        rgb_style: cfg.rgb.style.name().to_string(),
    };

    let screen = ScreenModel {
        layout,
        locale,
        page_name: loc_page_name.clone(),
        page_accent,
        volume_percent: Some(68),
        muted: false,
        notification: None,
        agents: agents_ui::build_dashboard_rows(&agents, locale, &theme),
        media: if layout == ScreenLayout::Media {
            media::fetch_live_preview_media()
        } else {
            None
        },
        system: live_sys,
        dials: deck_cfg
            .effective_dials(page_idx)
            .iter()
            .map(|d| {
                let (value, progress) = match d.turn.as_ref() {
                    Some(ActionConfig::Page { .. }) => (loc_page_name.clone(), None),
                    Some(ActionConfig::Volume { .. }) => ("68%".to_string(), Some(0.68)),
                    Some(ActionConfig::RgbBrightness { .. }) => (
                        format!("{}%", cfg.rgb.brightness),
                        Some(f32::from(cfg.rgb.brightness) / 100.0),
                    ),
                    Some(ActionConfig::WorkspaceStep | ActionConfig::AgentBucketStep) => {
                        (tr.prev_next.to_string(), None)
                    }
                    Some(ActionConfig::Media { command })
                        if command.eq_ignore_ascii_case("step") =>
                    {
                        (tr.prev_next.to_string(), None)
                    }
                    Some(ActionConfig::Media { command })
                        if command.eq_ignore_ascii_case("source-step") =>
                    {
                        (tr.prev_next.to_string(), None)
                    }
                    Some(ActionConfig::FocusTimer { .. }) => ("25:00".to_string(), Some(0.0)),
                    _ => (tr.ready.to_string(), None),
                };
                DialHint {
                    title: tr.localize_dial_title(&d.title).to_string(),
                    value,
                    accent: None,
                    progress,
                }
            })
            .collect(),
    };

    let resolved: Vec<agents_ui::ResolvedTile> = (0..spec.key_count() as u8)
        .map(|i| {
            let kc = page.keys.iter().find(|k| k.key == i);
            agents_ui::resolve_key_tile(kc, page_accent, 0, &agents, &live_tile, locale, &theme)
        })
        .collect();
    let tiles: Vec<_> = resolved.iter().map(|t| t.as_model(false)).collect();

    let pm = render_deck_preview(spec, &screen, &tiles, &theme, &fonts);
    let png = encode_png(&pm)?;
    fs::write(&out_path, png)
        .with_context(|| format!("failed to write preview PNG to {}", out_path.display()))?;
    println!(
        "wrote preview ({}x{}, locale={}) to {}",
        pm.width(),
        pm.height(),
        locale.code(),
        out_path.display()
    );
    Ok(())
}

fn handle_screen(mut args: Arguments, socket: &Path, json_out: bool) -> Result<()> {
    let Some(sub) = args.subcommand()? else {
        bail!("expected screen subcommand: notify");
    };
    match sub.as_str() {
        "notify" => {
            let device: Option<String> = args.opt_value_from_str("--device")?;
            let duration_secs: f32 = args.opt_value_from_str("--duration")?.unwrap_or(4.0);
            let title: String = args
                .free_from_str()
                .context("expected notification title")?;
            let body: String = args.opt_free_from_str()?.unwrap_or_default();
            reject_extra(args)?;
            let resp = send_ipc(
                socket,
                &Request::ScreenNotify {
                    device,
                    title,
                    body,
                    duration_secs,
                },
            )?;
            print_response(&resp, json_out)
        }
        other => bail!("unknown screen subcommand '{other}' (expected notify)"),
    }
}

fn handle_rgb(mut args: Arguments, socket: &Path, json_out: bool) -> Result<()> {
    let Some(sub) = args.subcommand()? else {
        bail!("expected rgb subcommand: set | style | brightness | pulse | key | clear");
    };

    let req = match sub.as_str() {
        "style" => {
            let target: String = args
                .free_from_str()
                .context("expected style: next | prev | palette | gradient | duotone | accent | focus | aurora")?;
            reject_extra(args)?;
            Request::RgbStyle { target }
        }
        "brightness" => {
            let arg: String = args
                .free_from_str()
                .context("expected brightness: up | down | +N | -N | 0..100")?;
            match arg.to_ascii_lowercase().as_str() {
                "up" => {
                    let step: i8 = args.opt_free_from_str()?.unwrap_or(10);
                    reject_extra(args)?;
                    Request::RgbBrightness {
                        delta: Some(step.abs()),
                        value: None,
                    }
                }
                "down" => {
                    let step: i8 = args.opt_free_from_str()?.unwrap_or(10);
                    reject_extra(args)?;
                    Request::RgbBrightness {
                        delta: Some(-step.abs()),
                        value: None,
                    }
                }
                raw if raw.starts_with('+') || raw.starts_with('-') => {
                    reject_extra(args)?;
                    let delta: i8 = raw
                        .parse()
                        .with_context(|| format!("invalid brightness delta '{raw}'"))?;
                    Request::RgbBrightness {
                        delta: Some(delta),
                        value: None,
                    }
                }
                raw => {
                    reject_extra(args)?;
                    let value: u8 = raw
                        .trim_end_matches('%')
                        .parse()
                        .with_context(|| format!("invalid brightness value '{raw}' (0..=100)"))?;
                    Request::RgbBrightness {
                        delta: None,
                        value: Some(value),
                    }
                }
            }
        }
        "set" => {
            let style: Option<ThemeStyle> = args.opt_value_from_fn("--style", parse_style)?;
            let brightness: Option<u8> = args.opt_value_from_str("--brightness")?;
            let target: String = args
                .free_from_str()
                .context("expected target: theme | onboard | <color>")?;
            reject_extra(args)?;

            let (mode, color) = match target.to_ascii_lowercase().as_str() {
                "theme" => (RgbMode::Theme, None),
                "onboard" | "hardware" => (RgbMode::Onboard, None),
                _ => (RgbMode::Solid, Some(target)),
            };
            Request::RgbSet {
                mode,
                color,
                style,
                brightness,
            }
        }
        "pulse" => {
            let style: PulseStyle = args
                .opt_value_from_fn("--style", parse_pulse_style)?
                .unwrap_or(PulseStyle::Ripple);
            let origin: Option<String> = args.opt_value_from_str("--origin")?;
            let cycles: f32 = args.opt_value_from_str("--cycles")?.unwrap_or(2.0);
            let duration_secs: f32 = args.opt_value_from_str("--duration")?.unwrap_or(2.2);
            let color: String = args
                .free_from_str()
                .context("expected color (e.g. green, accent, #00ff00)")?;
            reject_extra(args)?;
            Request::RgbPulse {
                color,
                style,
                origin,
                cycles,
                duration_secs,
            }
        }
        "key" => {
            let effect: KeyEffect = args
                .opt_value_from_fn("--effect", parse_effect)?
                .unwrap_or(KeyEffect::Steady);
            let duration_secs: f32 = args.opt_value_from_str("--duration")?.unwrap_or(10.0);
            let keys_csv: String = args
                .free_from_str()
                .context("expected key name(s), e.g. F13 or F1,F2")?;
            let color: String = args
                .free_from_str()
                .context("expected color (e.g. green, accent, #ff7800)")?;
            reject_extra(args)?;
            let keys: Vec<String> = keys_csv
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            Request::RgbKey {
                keys,
                color,
                effect,
                duration_secs,
            }
        }
        "clear" => {
            reject_extra(args)?;
            Request::RgbClear
        }
        other => {
            bail!(
                "unknown rgb subcommand '{other}' (expected set | style | brightness | pulse | key | clear)"
            )
        }
    };

    let resp = send_ipc(socket, &req)?;
    print_response(&resp, json_out)
}

fn send_ipc(socket: &Path, req: &Request) -> Result<Response> {
    let mut stream = UnixStream::connect(socket).with_context(|| {
        format!(
            "could not connect to keel daemon at {} (is `keel daemon` running?)",
            socket.display()
        )
    })?;
    stream.set_read_timeout(Some(Duration::from_secs(3)))?;
    stream.set_write_timeout(Some(Duration::from_secs(3)))?;

    let mut payload = serde_json::to_string(req)?;
    payload.push('\n');
    stream.write_all(payload.as_bytes())?;

    let mut line = String::new();
    BufReader::new(&stream).read_line(&mut line)?;
    let resp: Response =
        serde_json::from_str(line.trim()).context("invalid JSON response from daemon")?;
    Ok(resp)
}

fn print_response(resp: &Response, json_out: bool) -> Result<()> {
    if json_out {
        println!("{}", serde_json::to_string_pretty(resp)?);
    } else if let Some(status) = &resp.status {
        println!(
            "keel {} | mode={:?} style={:?} brightness={}% locale={} dnd={} overlays={}",
            status.version,
            status.rgb_mode,
            status.theme_style,
            status.brightness,
            status.locale,
            if status.dnd { "on" } else { "off" },
            status.active_overlays
        );
        println!(
            "theme: {:?} accent={} base={} ({})",
            status.theme.mode, status.theme.accent, status.theme.base, status.theme.source
        );
        for d in &status.devices {
            println!(
                "rgb:  {} [{}:{}] ({:?}, {} LEDs, fw={}, host={})",
                d.name,
                d.vid,
                d.pid,
                d.kind,
                d.led_count,
                d.firmware.as_deref().unwrap_or("-"),
                if d.host_control { "on" } else { "off" }
            );
        }
        for d in &status.decks {
            println!(
                "deck: {} [{}:{}] ({} keys, {} dials, page={}, pages={:?})",
                d.name, d.vid, d.pid, d.keys, d.dials, d.active_page, d.pages
            );
        }
    } else if let Some(msg) = &resp.message {
        if resp.ok {
            println!("{msg}");
        } else {
            bail!("{msg}");
        }
    }

    if !resp.ok {
        bail!(
            "{}",
            resp.message
                .as_deref()
                .unwrap_or("daemon returned an error")
        );
    }
    Ok(())
}

fn parse_style(s: &str) -> Result<ThemeStyle> {
    ThemeStyle::parse(s).ok_or_else(|| {
        anyhow::anyhow!(
            "invalid style '{s}' (expected palette, gradient, duotone, accent, focus, or aurora)"
        )
    })
}

fn parse_pulse_style(s: &str) -> Result<PulseStyle> {
    match s.to_ascii_lowercase().as_str() {
        "ripple" | "shockwave" => Ok(PulseStyle::Ripple),
        "sweep" | "scanner" => Ok(PulseStyle::Sweep),
        "heartbeat" | "thump" => Ok(PulseStyle::Heartbeat),
        "breathe" | "fade" => Ok(PulseStyle::Breathe),
        _ => bail!("invalid pulse style '{s}' (expected ripple, sweep, heartbeat, or breathe)"),
    }
}

fn parse_effect(s: &str) -> Result<KeyEffect> {
    match s.to_ascii_lowercase().as_str() {
        "steady" => Ok(KeyEffect::Steady),
        "pulse" => Ok(KeyEffect::Pulse),
        _ => bail!("invalid effect '{s}' (expected steady or pulse)"),
    }
}

fn reject_extra(args: Arguments) -> Result<()> {
    let rest = args.finish();
    if !rest.is_empty() {
        bail!("unexpected argument(s): {:?}", rest);
    }
    Ok(())
}
