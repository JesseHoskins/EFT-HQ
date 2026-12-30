//! Automatic screen capture POC (v1.7).
//!
//! Hard constraints:
//! - OFF by default (`<data_dir>/capture.json` defaults to `{ "enabled": false }`).
//! - Screen pixels ONLY via Windows Graphics Capture (WGC). Never opens, reads,
//!   or injects into the game process; no input simulation, hotkeys, or macros.
//! - Foreground gated: only captures while the EFT game window
//!   (discovered by process image name `EscapeFromTarkov.exe`, with exact-title
//!   `FindWindowW` fallback) is the foreground window (`GetForegroundWindow`).
//! - Process discovery only queries the OS image filename (`PROCESS_QUERY_LIMITED_INFORMATION`
//!   with `TH32CS_SNAPPROCESS` fallback); never reads game memory or injects.
//! - Raid gated: fully suspended (no WGC session, zero frames pulled) while a
//!   raid is active per the log pipeline (`raid.started` or an open
//!   `net.connect` session span until `raid.match_over` or `net.disconnect`).
//! - Rate limited to at most 1 frame every 2 seconds.
//! - Every frame is immediately downscaled to a compact 160x90 thumbnail and
//!   classified cheaply as `TRADING`, `STASH`, or `None`. Non-target frames are
//!   discarded immediately.
//! - Requires 2 consecutive frames classified as the same target screen before
//!   submitting to the OCR worker.
//! - Skips OCR when the target OCR region's high-contrast text-mask hash is
//!   unchanged since the last submitted read for that screen.
//! - OCR runs asynchronously on a dedicated worker thread fed by a single
//!   latest-slot mailbox (stale frames are dropped when OCR is busy).
//! - Frames stay in memory only; no screenshots are ever written to disk.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::recognition;
use crate::state::{self, Config, Wallet};
use crate::timeutil;

/// Exact window title used as a fallback if process discovery finds nothing.
pub const EFT_WINDOW_TITLE: &str = "Escape from Tarkov";
/// Process image name matched during top-level window enumeration.
pub const EFT_PROCESS_NAME: &str = "EscapeFromTarkov.exe";
/// Minimum interval between captured frames.
pub const CAPTURE_INTERVAL: Duration = Duration::from_secs(2);
/// Minimum interval between incremental log-pipeline raid-state checks.
pub const RAID_POLL_INTERVAL: Duration = Duration::from_secs(2);
/// Minimum interval between unclassified-frame `HIDEOUT-MISS` OCR probes.
pub const HIDEOUT_MISS_PROBE_INTERVAL: Duration = Duration::from_secs(10);
/// Compact thumbnail width used for cheap classification.
pub const THUMB_W: usize = 160;
/// Compact thumbnail height used for cheap classification.
pub const THUMB_H: usize = 90;
/// Consecutive frames required before a classified screen is submitted to OCR.
pub const CONSECUTIVE_FRAMES_REQUIRED: u32 = 2;

/// Target screens recognized by the capture classifier.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ScreenKind {
    #[serde(rename = "TRADING")]
    Trading,
    #[serde(rename = "TASKS_LIST")]
    TasksList,
    #[serde(rename = "TASK_DETAIL")]
    TaskDetail,
    #[serde(rename = "HIDEOUT")]
    Hideout,
    #[serde(rename = "STASH")]
    Stash,
    #[serde(rename = "CHARACTER")]
    Character,
}

impl ScreenKind {
    pub fn as_str(self) -> &'static str {
        match self {
            ScreenKind::Trading => "TRADING",
            ScreenKind::TasksList => "TASKS_LIST",
            ScreenKind::TaskDetail => "TASK_DETAIL",
            ScreenKind::Hideout => "HIDEOUT",
            ScreenKind::Stash => "STASH",
            ScreenKind::Character => "CHARACTER",
        }
    }
}

/// Raw in-memory BGRA8 frame (row-major, `width * height * 4` bytes).
#[derive(Clone, Debug)]
pub struct CapturedFrame {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

/// Work item handed from the capture thread to the async OCR worker.
#[derive(Clone, Debug)]
pub struct CaptureWorkItem {
    pub screen: ScreenKind,
    pub frame: CapturedFrame,
    pub region_hash: u64,
    pub captured_utc: String,
}

/// Persisted capture configuration stored at `<data_dir>/capture.json`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct CaptureConfig {
    #[serde(default)]
    pub enabled: bool,
}

/// Live capture status returned by `GET /api/capture`, `PATCH /api/capture`,
/// and embedded under `snapshot.capture`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CaptureStatus {
    pub enabled: bool,
    pub running: bool,
    pub eft_window_found: bool,
    pub eft_foreground: bool,
    #[serde(default)]
    pub raid_suspended: bool,
    pub ocr_backend: String,
    pub last_read_utc: Option<String>,
    pub last_screen: Option<String>,
    pub last_standings_utc: Option<String>,
    #[serde(default)]
    pub last_hideout_utc: Option<String>,
    pub wallet: Option<Wallet>,
    #[serde(default)]
    pub last_note: Option<String>,
    pub last_error: Option<String>,
}

impl CaptureStatus {
    fn new(enabled: bool, data_dir: &Path) -> Self {
        let manual = state::load_manual(data_dir);
        let last_standings_utc = latest_standings_utc(&manual);
        let last_hideout_utc = state::latest_hideout_captured_utc(&manual);
        Self {
            enabled,
            running: false,
            eft_window_found: false,
            eft_foreground: false,
            raid_suspended: false,
            ocr_backend: recognition::ocr_backend_name().to_string(),
            last_read_utc: None,
            last_screen: None,
            last_standings_utc,
            last_hideout_utc,
            wallet: manual.wallet,
            last_note: None,
            last_error: None,
        }
    }
}

fn latest_standings_utc(manual: &state::Manual) -> Option<String> {
    manual
        .trader_state
        .values()
        .filter_map(|ts| ts.captured_utc.as_deref())
        .max()
        .map(str::to_string)
}

pub fn capture_config_path(data_dir: &Path) -> PathBuf {
    data_dir.join("capture.json")
}

/// Load `<data_dir>/capture.json`. Missing or invalid JSON safely defaults to
/// `{ enabled: false }`.
pub fn load_capture_config(data_dir: &Path) -> CaptureConfig {
    let path = capture_config_path(data_dir);
    let bytes = match std::fs::read(&path) {
        Ok(b) => b,
        Err(_) => return CaptureConfig::default(),
    };
    serde_json::from_slice(&bytes).unwrap_or_default()
}

/// Atomically persist `<data_dir>/capture.json`.
pub fn save_capture_config(data_dir: &Path, cfg: &CaptureConfig) -> std::io::Result<()> {
    let bytes = serde_json::to_vec_pretty(cfg)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    state::atomic_write(&capture_config_path(data_dir), &bytes)
}

// ---------------------------------------------------------------------------
// Pure image downscale, screen classification, region hash, stability tracker
// ---------------------------------------------------------------------------

/// Compact RGB thumbnail used for cheap per-frame classification.
#[derive(Clone, Debug)]
pub struct Thumbnail {
    pub w: usize,
    pub h: usize,
    pub rgb: Vec<[u8; 3]>,
}

impl Thumbnail {
    #[inline]
    fn get(&self, x: usize, y: usize) -> [u8; 3] {
        self.rgb[y * self.w + x]
    }

    #[inline]
    fn lum(&self, x: usize, y: usize) -> f32 {
        let [r, g, b] = self.get(x, y);
        (r as f32 + g as f32 + b as f32) / 3.0
    }
}

/// Fast downscale of a BGRA8 frame to `tw x th` RGB using 2x2 sub-cell sampling.
pub fn downscale_bgra(frame: &CapturedFrame, tw: usize, th: usize) -> Thumbnail {
    let w = frame.width as usize;
    let h = frame.height as usize;
    let mut rgb = vec![[0u8; 3]; tw * th];
    if w == 0 || h == 0 || tw == 0 || th == 0 || frame.bgra.len() < w * h * 4 {
        return Thumbnail { w: tw, h: th, rgb };
    }
    let px = &frame.bgra;
    for ty in 0..th {
        let y0 = (ty * h) / th;
        let y1 = (((ty + 1) * h) / th).max(y0 + 1).min(h);
        let sy_a = y0 + (y1 - y0) / 4;
        let sy_b = y0 + (3 * (y1 - y0)) / 4;
        for tx in 0..tw {
            let x0 = (tx * w) / tw;
            let x1 = (((tx + 1) * w) / tw).max(x0 + 1).min(w);
            let sx_a = x0 + (x1 - x0) / 4;
            let sx_b = x0 + (3 * (x1 - x0)) / 4;

            let mut rs = 0u32;
            let mut gs = 0u32;
            let mut bs = 0u32;
            for &(sx, sy) in &[(sx_a, sy_a), (sx_b, sy_a), (sx_a, sy_b), (sx_b, sy_b)] {
                let idx = (sy * w + sx) * 4;
                bs += px[idx] as u32;
                gs += px[idx + 1] as u32;
                rs += px[idx + 2] as u32;
            }
            rgb[ty * tw + tx] = [(rs / 4) as u8, (gs / 4) as u8, (bs / 4) as u8];
        }
    }
    Thumbnail { w: tw, h: th, rgb }
}

/// Average RGB over normalized box `[x0, x1) x [y0, y1)` within thumbnail rows
/// `[band_y0, band_y1)`.
fn region_avg_rgb(
    t: &Thumbnail,
    band_y0: f32,
    band_y1: f32,
    x0: f32,
    x1: f32,
    y0: f32,
    y1: f32,
) -> (f32, f32, f32) {
    let band_h = (band_y1 - band_y0).max(0.01);
    let fy0 = band_y0 + y0 * band_h;
    let fy1 = band_y0 + y1 * band_h;
    let ix0 = ((x0 * t.w as f32) as usize).min(t.w.saturating_sub(1));
    let ix1 = ((x1 * t.w as f32) as usize).max(ix0 + 1).min(t.w);
    let iy0 = ((fy0 * t.h as f32) as usize).min(t.h.saturating_sub(1));
    let iy1 = ((fy1 * t.h as f32) as usize).max(iy0 + 1).min(t.h);
    let mut rs = 0.0f32;
    let mut gs = 0.0f32;
    let mut bs = 0.0f32;
    let mut n = 0.0f32;
    for y in iy0..iy1 {
        for x in ix0..ix1 {
            let [r, g, b] = t.get(x, y);
            rs += r as f32;
            gs += g as f32;
            bs += b as f32;
            n += 1.0;
        }
    }
    if n == 0.0 {
        (0.0, 0.0, 0.0)
    } else {
        (rs / n, gs / n, bs / n)
    }
}

fn avg_lum(rgb: (f32, f32, f32)) -> f32 {
    (rgb.0 + rgb.1 + rgb.2) / 3.0
}

fn region_lum_stddev(
    t: &Thumbnail,
    band_y0: f32,
    band_y1: f32,
    x0: f32,
    x1: f32,
    y0: f32,
    y1: f32,
) -> f32 {
    let band_h = (band_y1 - band_y0).max(0.01);
    let iy0 = (((band_y0 + y0 * band_h) * t.h as f32) as usize).min(t.h.saturating_sub(1));
    let iy1 = (((band_y0 + y1 * band_h) * t.h as f32) as usize).max(iy0 + 1).min(t.h);
    let ix0 = ((x0 * t.w as f32) as usize).min(t.w.saturating_sub(1));
    let ix1 = ((x1 * t.w as f32) as usize).max(ix0 + 1).min(t.w);
    let mut sum = 0.0f32;
    let mut sq = 0.0f32;
    let mut n = 0.0f32;
    for y in iy0..iy1 {
        for x in ix0..ix1 {
            let l = t.lum(x, y);
            sum += l;
            sq += l * l;
            n += 1.0;
        }
    }
    if n <= 1.0 {
        return 0.0;
    }
    let mean = sum / n;
    (sq / n - mean * mean).max(0.0).sqrt()
}

/// Evaluate whether a normalized vertical band `[band_y0, band_y1)` of a thumbnail
/// matches the EFT TRADING top strip signature.
///
/// Calibrated directly from `tests/capture-fixtures/trader-strip-skier-selected.png`
/// (2308x289) and `trader-strip-peacekeeper-selected.png` (2306x286):
/// 1. Active `TRADING` tab (`x=0.00..0.09, y=0.04..0.19`) is markedly brighter
///    than the adjacent inactive `TASKS`/`SERVICES` tabs (`x=0.10..0.24`).
/// 2. Top header middle (`x=0.25..0.68, y=0.00..0.18`) is a cool slate-blue bar
///    (`B > G > R`, moderate-dark luminance).
/// 3. Exactly 9 trader columns sit across `x=0.00..0.65`, with a dark neutral
///    footer strip (`y=0.72..0.95`) where one selected trader column stands out
///    significantly brighter (cream/yellow highlight) than the dark unselected ones.
/// 4. Right-hand wallet/standing panel (`x=0.74..0.98, y=0.24..0.94`) is a calm,
///    uniform slate-blue card (`B >= R`, lum ~55-120).
fn matches_trading_band(t: &Thumbnail, band_y0: f32, band_y1: f32) -> bool {
    // 1. Active TRADING tab vs inactive TASKS/SERVICES tabs
    let tab_active = region_avg_rgb(t, band_y0, band_y1, 0.005, 0.085, 0.05, 0.19);
    let tab_inactive = region_avg_rgb(t, band_y0, band_y1, 0.10, 0.24, 0.02, 0.18);
    let active_lum = avg_lum(tab_active);
    let inactive_lum = avg_lum(tab_inactive);
    if active_lum < 55.0 || active_lum - inactive_lum < 32.0 {
        return false;
    }

    // 2. Cool slate header bar across center of top row
    let header_mid = region_avg_rgb(t, band_y0, band_y1, 0.25, 0.68, 0.01, 0.18);
    let header_lum = avg_lum(header_mid);
    if !(15.0..=145.0).contains(&header_lum) || header_mid.2 <= header_mid.0 + 12.0 {
        return false;
    }

    // 3. Trader footer row (y=0.72..0.92 across 9 columns in x=0.00..0.644):
    //    Expect mostly dark columns plus at least one bright selected column.
    let col_w = 0.644 / 9.0;
    let mut dark_cols = 0usize;
    let mut bright_cols = 0usize;
    let mut col_lums = [0.0f32; 9];
    for i in 0..9 {
        let cx0 = i as f32 * col_w + 0.008;
        let cx1 = (i as f32 + 1.0) * col_w - 0.008;
        let c = avg_lum(region_avg_rgb(t, band_y0, band_y1, cx0, cx1, 0.72, 0.92));
        col_lums[i] = c;
        if c < 65.0 {
            dark_cols += 1;
        } else if c > 95.0 {
            bright_cols += 1;
        }
    }
    let min_col = col_lums.iter().copied().fold(f32::INFINITY, f32::min);
    let max_col = col_lums.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    if dark_cols < 5 || bright_cols == 0 || bright_cols > 2 || (max_col - min_col) < 55.0 {
        return false;
    }

    // 4. Right-hand wallet/standing panel: calm slate-blue background
    let wallet_panel = region_avg_rgb(t, band_y0, band_y1, 0.74, 0.98, 0.24, 0.94);
    let panel_lum = avg_lum(wallet_panel);
    let panel_std = region_lum_stddev(t, band_y0, band_y1, 0.74, 0.98, 0.24, 0.94);
    if !(45.0..=140.0).contains(&panel_lum)
        || wallet_panel.2 + 4.0 < wallet_panel.0
        || panel_std > 48.0
    {
        return false;
    }

    // 5. Contrast check: portrait row mid-band should be brighter than dark footer median
    let portrait_row = avg_lum(region_avg_rgb(t, band_y0, band_y1, 0.02, 0.62, 0.28, 0.62));
    if portrait_row < 50.0 || portrait_row <= min_col + 20.0 {
        return false;
    }

    true
}

/// Conservative STASH screen heuristic for full-frame images.
///
/// NOTE: Initial uncalibrated heuristic (no STASH PNG fixture has been captured yet).
/// Designed to avoid false positives on in-raid scenes, loading screens, and desktop
/// windows: requires a dark neutral header bar, dark neutral low-variance stash grid
/// on the right, dark neutral center-left gear panel, and bright sparse currency text
/// in the top-right currency band (without matching TRADING).
fn matches_stash_fullframe(t: &Thumbnail) -> bool {
    let top_bar = region_avg_rgb(t, 0.0, 1.0, 0.02, 0.98, 0.00, 0.05);
    let top_lum = avg_lum(top_bar);
    if !(8.0..=60.0).contains(&top_lum) {
        return false;
    }
    let top_sat = (top_bar.0.max(top_bar.1).max(top_bar.2)) - (top_bar.0.min(top_bar.1).min(top_bar.2));
    if top_sat > 18.0 {
        return false;
    }

    // Right-hand stash grid area: dark, uniform neutral charcoal
    let stash_grid = region_avg_rgb(t, 0.0, 1.0, 0.65, 0.97, 0.14, 0.88);
    let grid_lum = avg_lum(stash_grid);
    let grid_std = region_lum_stddev(t, 0.0, 1.0, 0.65, 0.97, 0.14, 0.88);
    let grid_sat = (stash_grid.0.max(stash_grid.1).max(stash_grid.2))
        - (stash_grid.0.min(stash_grid.1).min(stash_grid.2));
    if !(10.0..=55.0).contains(&grid_lum) || grid_std > 28.0 || grid_sat > 18.0 {
        return false;
    }

    // Center-left equipment/health panel: dark neutral background
    let left_panel = region_avg_rgb(t, 0.0, 1.0, 0.05, 0.55, 0.14, 0.88);
    let left_lum = avg_lum(left_panel);
    let left_sat = (left_panel.0.max(left_panel.1).max(left_panel.2))
        - (left_panel.0.min(left_panel.1).min(left_panel.2));
    if !(8.0..=65.0).contains(&left_lum) || left_sat > 22.0 {
        return false;
    }

    // Top-right currency band (x=0.72..0.99, y=0.04..0.13): should contain sparse bright glyphs
    let x0 = (0.72 * t.w as f32) as usize;
    let x1 = ((0.99 * t.w as f32) as usize).min(t.w);
    let y0 = (0.04 * t.h as f32) as usize;
    let y1 = ((0.13 * t.h as f32) as usize).min(t.h);
    let mut bright = 0usize;
    let mut total = 0usize;
    for y in y0..y1 {
        for x in x0..x1 {
            total += 1;
            if t.lum(x, y) > 85.0 {
                bright += 1;
            }
        }
    }
    if total == 0 {
        return false;
    }
    let frac = bright as f32 / total as f32;
    (0.01..=0.22).contains(&frac)
}

/// Shared fraction of pixels inside `[x0, x1) x [y0, y1)` whose luminance
/// exceeds `threshold`.
fn region_bright_frac(
    t: &Thumbnail,
    band_y0: f32,
    band_y1: f32,
    x0: f32,
    x1: f32,
    y0: f32,
    y1: f32,
    threshold: f32,
) -> f32 {
    let band_h = (band_y1 - band_y0).max(0.01);
    let ix0 = ((x0 * t.w as f32) as usize).min(t.w.saturating_sub(1));
    let ix1 = ((x1 * t.w as f32) as usize).max(ix0 + 1).min(t.w);
    let iy0 = (((band_y0 + y0 * band_h) * t.h as f32) as usize).min(t.h.saturating_sub(1));
    let iy1 = (((band_y0 + y1 * band_h) * t.h as f32) as usize).max(iy0 + 1).min(t.h);
    let mut bright = 0usize;
    let mut total = 0usize;
    for y in iy0..iy1 {
        for x in ix0..ix1 {
            total += 1;
            if t.lum(x, y) > threshold {
                bright += 1;
            }
        }
    }
    if total == 0 {
        0.0
    } else {
        bright as f32 / total as f32
    }
}

/// Checks whether the top tab strip shows `TASKS` markedly brighter than both
/// `TRADING` and `SERVICES`, accompanied by a cool slate header bar across the
/// middle-right top row.
fn matches_tasks_tab_header(t: &Thumbnail) -> bool {
    let trading_tab = region_avg_rgb(t, 0.0, 1.0, 0.005, 0.085, 0.01, 0.045);
    let tasks_tab = region_avg_rgb(t, 0.0, 1.0, 0.095, 0.165, 0.01, 0.045);
    let services_tab = region_avg_rgb(t, 0.0, 1.0, 0.175, 0.245, 0.01, 0.045);
    let trading_lum = avg_lum(trading_tab);
    let tasks_lum = avg_lum(tasks_tab);
    let services_lum = avg_lum(services_tab);
    if tasks_lum < 55.0
        || (tasks_lum - trading_lum) < 25.0
        || (tasks_lum - services_lum) < 25.0
    {
        return false;
    }

    let header_mid = region_avg_rgb(t, 0.0, 1.0, 0.26, 0.72, 0.01, 0.045);
    let header_lum = avg_lum(header_mid);
    if !(15.0..=145.0).contains(&header_lum) || header_mid.2 < header_mid.0 + 6.0 {
        return false;
    }

    true
}

/// Conservative full-frame heuristic for the trader `TASK_DETAIL` screen:
/// active `TASKS` tab, dark-slate task list on the left (`x=0.03..0.44`),
/// and a calmer dark-slate detail card on the right (`x=0.45..0.95`) with a
/// distinctly brighter title banner/line near the top (`x=0.46..0.88, y=0.22..0.34`).
fn matches_task_detail_fullframe(t: &Thumbnail) -> bool {
    if !matches_tasks_tab_header(t) {
        return false;
    }

    let left_list = region_avg_rgb(t, 0.0, 1.0, 0.03, 0.44, 0.20, 0.88);
    let left_lum = avg_lum(left_list);
    if !(12.0..=90.0).contains(&left_lum) || left_list.2 + 4.0 < left_list.0 {
        return false;
    }

    let right_card = region_avg_rgb(t, 0.0, 1.0, 0.45, 0.95, 0.20, 0.85);
    let card_lum = avg_lum(right_card);
    let card_std = region_lum_stddev(t, 0.0, 1.0, 0.45, 0.95, 0.20, 0.85);
    if !(14.0..=95.0).contains(&card_lum)
        || card_std > 46.0
        || right_card.2 + 4.0 < right_card.0
    {
        return false;
    }

    let title_lum = avg_lum(region_avg_rgb(t, 0.0, 1.0, 0.46, 0.88, 0.22, 0.34));
    let body_lum = avg_lum(region_avg_rgb(t, 0.0, 1.0, 0.46, 0.92, 0.38, 0.82));
    if !(12.0..=85.0).contains(&body_lum) {
        return false;
    }
    let title_std = region_lum_stddev(t, 0.0, 1.0, 0.46, 0.88, 0.22, 0.34);
    let bright_thresh = (body_lum + 38.0).max(90.0);
    let title_bright = region_bright_frac(t, 0.0, 1.0, 0.46, 0.88, 0.22, 0.34, bright_thresh);
    let body_bright = region_bright_frac(t, 0.0, 1.0, 0.46, 0.92, 0.38, 0.82, bright_thresh);

    let has_banner = title_lum >= 45.0 && (title_lum - body_lum) >= 12.0;
    let has_title_text =
        title_std >= 12.0 && title_bright >= 0.015 && title_bright > body_bright + 0.01;
    has_banner || has_title_text
}

/// Conservative full-frame heuristic for the `TASKS_LIST` screen:
/// active `TASKS` tab without a strong right-side `TASK_DETAIL` title contrast,
/// and a structured dark-slate task list band on `x=0.03..0.52, y=0.20..0.88`.
fn matches_tasks_list_fullframe(t: &Thumbnail) -> bool {
    if !matches_tasks_tab_header(t) {
        return false;
    }

    let list_rgb = region_avg_rgb(t, 0.0, 1.0, 0.03, 0.52, 0.20, 0.88);
    let list_lum = avg_lum(list_rgb);
    let list_std = region_lum_stddev(t, 0.0, 1.0, 0.03, 0.52, 0.20, 0.88);
    if !(12.0..=92.0).contains(&list_lum)
        || list_std > 48.0
        || list_rgb.2 + 4.0 < list_rgb.0
    {
        return false;
    }

    // Require some list-row structure so a flat empty screen with a tab bar won't match.
    let list_bright = region_bright_frac(t, 0.0, 1.0, 0.03, 0.52, 0.20, 0.88, list_lum + 22.0);
    list_std >= 4.0 || list_bright >= 0.01
}

/// Full-frame heuristic for the EFT Hideout screen (overview or with right-side
/// station detail panel open).
///
/// Keys strictly on the persistent chrome — dark neutral top chrome, top-left
/// `HIDEOUT` hexagon + title header, bottom station-cards bar, and bottom nav
/// bar with highlighted `HIDEOUT` tab — NEVER on the 3D scene viewport or any
/// 3D station icons/numerals (which appear and vanish as the camera pans).
fn matches_hideout_overview_fullframe(t: &Thumbnail) -> bool {
    // 1. Dark neutral top chrome across middle (avoids bright desktop windows).
    let top_mid = region_avg_rgb(t, 0.0, 1.0, 0.15, 0.85, 0.00, 0.055);
    let top_lum = avg_lum(top_mid);
    let top_sat =
        top_mid.0.max(top_mid.1).max(top_mid.2) - top_mid.0.min(top_mid.1).min(top_mid.2);
    if !(4.0..=62.0).contains(&top_lum) || top_sat > 26.0 {
        return false;
    }

    // 2. Top-left HIDEOUT hexagon emblem + title anchor.
    let title_rgb = region_avg_rgb(t, 0.0, 1.0, 0.005, 0.12, 0.01, 0.095);
    let title_lum = avg_lum(title_rgb);
    let title_std = region_lum_stddev(t, 0.0, 1.0, 0.005, 0.12, 0.01, 0.095);
    let title_bright = region_bright_frac(t, 0.0, 1.0, 0.005, 0.12, 0.01, 0.095, 95.0);
    if !(20.0..=145.0).contains(&title_lum)
        || title_std < 24.0
        || !(0.04..=0.45).contains(&title_bright)
    {
        return false;
    }

    // 3. Bottom navigation bar anchor: highlighted HIDEOUT tab vs inactive neighbors.
    let main_tab_lum = avg_lum(region_avg_rgb(t, 0.0, 1.0, 0.005, 0.075, 0.968, 1.00));
    let hideout_tab_lum = avg_lum(region_avg_rgb(t, 0.0, 1.0, 0.08, 0.14, 0.968, 1.00));
    let char_tab_lum = avg_lum(region_avg_rgb(t, 0.0, 1.0, 0.41, 0.49, 0.968, 1.00));
    if hideout_tab_lum < 70.0
        || (hideout_tab_lum - main_tab_lum) < 32.0
        || (hideout_tab_lum - char_tab_lum) < 32.0
    {
        return false;
    }

    // 4. Bottom station-cards strip: dark neutral bar with sparse bright labels/icons.
    let strip = region_avg_rgb(t, 0.0, 1.0, 0.02, 0.98, 0.89, 0.965);
    let strip_lum = avg_lum(strip);
    let strip_std = region_lum_stddev(t, 0.0, 1.0, 0.02, 0.98, 0.89, 0.965);
    let strip_sat = strip.0.max(strip.1).max(strip.2) - strip.0.min(strip.1).min(strip.2);
    let strip_bright = region_bright_frac(t, 0.0, 1.0, 0.02, 0.98, 0.89, 0.965, 95.0);
    if !(6.0..=62.0).contains(&strip_lum)
        || strip_sat > 26.0
        || strip_std < 12.0
        || !(0.015..=0.35).contains(&strip_bright)
    {
        return false;
    }

    true
}

#[inline]
fn is_panel_border_gray(bgra: &[u8], w: usize, x: usize, y: usize) -> bool {
    let idx = (y * w + x) * 4;
    let b = bgra[idx] as i32;
    let g = bgra[idx + 1] as i32;
    let r = bgra[idx + 2] as i32;
    let lum = (299 * r + 587 * g + 114 * b) / 1000;
    let max_c = r.max(g).max(b);
    let min_c = r.min(g).min(b);
    (55..=150).contains(&lum) && (max_c - min_c) <= 16
}

/// Locate the EFT Hideout right-side station detail panel outer frame
/// `(x, y, w, h)` in full-resolution BGRA8 pixels.
///
/// Calibrated directly against real 16:9 captures:
/// - Intelligence Center full frame (`2558x1439`): crisp 1px neutral-gray
///   outer border at `x=0.4957`, `x=0.9887`, `y=0.0757`, `y=0.8596` and red
///   close `X` button at top-right of the panel header.
/// - Works for shorter panels (e.g. Rest Space) whether top-aligned or
///   vertically centered, and never fires on overview pans (`0.00` border hit).
pub fn find_hideout_detail_panel_rect(
    width: u32,
    height: u32,
    bgra: &[u8],
) -> Option<(u32, u32, u32, u32)> {
    let w = width as usize;
    let h = height as usize;
    if w < 320 || h < 200 || bgra.len() < w * h * 4 {
        return None;
    }

    // 1. Find strongest neutral-gray vertical left border in x=0.42..0.58.
    let lx0 = (w * 42) / 100;
    let lx1 = (w * 58) / 100;
    let vy0 = (h * 20) / 100;
    let vy1 = (h * 60) / 100;
    let vstep = (h / 180).max(1);
    let mut best_lx = None;
    let mut best_lfrac = 0.0f32;
    for x in lx0..=lx1.min(w - 1) {
        let mut hits = 0usize;
        let mut tot = 0usize;
        let mut y = vy0;
        while y < vy1 {
            if is_panel_border_gray(bgra, w, x, y) {
                hits += 1;
            }
            tot += 1;
            y += vstep;
        }
        let frac = if tot > 0 { hits as f32 / tot as f32 } else { 0.0 };
        if frac > best_lfrac {
            best_lfrac = frac;
            best_lx = Some(x);
        }
    }
    let px0 = best_lx?;
    if best_lfrac < 0.70 {
        return None;
    }

    // 2. Find strongest neutral-gray vertical right border in x=0.95..1.00.
    let rx0 = (w * 95) / 100;
    let mut best_rx = None;
    let mut best_rfrac = 0.0f32;
    for x in rx0..w {
        let mut hits = 0usize;
        let mut tot = 0usize;
        let mut y = vy0;
        while y < vy1 {
            if is_panel_border_gray(bgra, w, x, y) {
                hits += 1;
            }
            tot += 1;
            y += vstep;
        }
        let frac = if tot > 0 { hits as f32 / tot as f32 } else { 0.0 };
        if frac > best_rfrac {
            best_rfrac = frac;
            best_rx = Some(x);
        }
    }
    let px1 = best_rx?;
    if best_rfrac < 0.70 || px1 <= px0 {
        return None;
    }
    let pw = px1 - px0;
    if pw < (w * 38) / 100 || pw > (w * 56) / 100 {
        return None;
    }

    // 3. Find top horizontal neutral-gray border spanning the panel width.
    let ty0 = (h * 4) / 100;
    let ty1 = (h * 35) / 100;
    let hx0 = px0 + pw / 20;
    let hx1 = px1 - pw / 20;
    let hstep = (pw / 120).max(1);
    let mut best_ty = None;
    let mut best_tfrac = 0.0f32;
    for y in ty0..=ty1.min(h - 1) {
        let mut hits = 0usize;
        let mut tot = 0usize;
        let mut x = hx0;
        while x < hx1 {
            if is_panel_border_gray(bgra, w, x, y) {
                hits += 1;
            }
            tot += 1;
            x += hstep;
        }
        let frac = if tot > 0 { hits as f32 / tot as f32 } else { 0.0 };
        if frac > best_tfrac {
            best_tfrac = frac;
            best_ty = Some(y);
        }
    }
    let py0 = best_ty?;
    if best_tfrac < 0.70 {
        return None;
    }

    // 4. Confirm the panel header's red close X button in the top-right corner.
    let close_x0 = px1.saturating_sub((pw * 5) / 100).max(px0);
    let close_y1 = (py0 + (pw * 5) / 100).min(h);
    let mut red_hits = 0usize;
    for y in py0..close_y1 {
        for x in close_x0..px1 {
            let idx = (y * w + x) * 4;
            let b = bgra[idx] as u32;
            let g = bgra[idx + 1] as u32;
            let r = bgra[idx + 2] as u32;
            if r > 70 && r > g * 2 && r > b * 2 {
                red_hits += 1;
            }
        }
    }
    if red_hits < 6 {
        return None;
    }

    // 5. Find bottom border if present; otherwise clamp to 0.88*h (above bottom bar).
    let by0 = (py0 + (h * 30) / 100).min(h);
    let by1 = (h * 88) / 100;
    let mut best_by = by1.min(h);
    let mut best_bfrac = 0.0f32;
    for y in by0..=by1.min(h - 1) {
        let mut hits = 0usize;
        let mut tot = 0usize;
        let mut x = hx0;
        while x < hx1 {
            if is_panel_border_gray(bgra, w, x, y) {
                hits += 1;
            }
            tot += 1;
            x += hstep;
        }
        let frac = if tot > 0 { hits as f32 / tot as f32 } else { 0.0 };
        if frac > best_bfrac {
            best_bfrac = frac;
            best_by = y;
        }
    }
    let py1 = if best_bfrac >= 0.70 && best_by > py0 + h / 5 {
        best_by
    } else {
        by1.min(h)
    };

    Some((px0 as u32, py0 as u32, pw as u32, (py1 - py0) as u32))
}

fn matches_hideout_fullframe(t: &Thumbnail) -> bool {
    matches_hideout_overview_fullframe(t)
}

/// Returns `true` when `frame` shows a right-side Hideout station detail panel
/// (as opposed to the overview screen). Used to ensure station levels are read
/// ONLY from detail-panel header badges and never from overview icon numerals.
pub fn is_hideout_detail_frame(frame: &CapturedFrame) -> bool {
    is_hideout_detail_bgra(frame.width, frame.height, &frame.bgra)
}

/// Zero-copy slice variant of `is_hideout_detail_frame`.
pub fn is_hideout_detail_bgra(width: u32, height: u32, bgra: &[u8]) -> bool {
    find_hideout_detail_panel_rect(width, height, bgra).is_some()
}

/// Fast downscale of a BGRA8 slice to `tw x th` RGB using 2x2 sub-cell sampling.
pub fn downscale_bgra_slice(width: u32, height: u32, px: &[u8], tw: usize, th: usize) -> Thumbnail {
    let w = width as usize;
    let h = height as usize;
    let mut rgb = vec![[0u8; 3]; tw * th];
    if w == 0 || h == 0 || tw == 0 || th == 0 || px.len() < w * h * 4 {
        return Thumbnail { w: tw, h: th, rgb };
    }
    for ty in 0..th {
        let y0 = (ty * h) / th;
        let y1 = (((ty + 1) * h) / th).max(y0 + 1).min(h);
        let sy_a = y0 + (y1 - y0) / 4;
        let sy_b = y0 + (3 * (y1 - y0)) / 4;
        for tx in 0..tw {
            let x0 = (tx * w) / tw;
            let x1 = (((tx + 1) * w) / tw).max(x0 + 1).min(w);
            let sx_a = x0 + (x1 - x0) / 4;
            let sx_b = x0 + (3 * (x1 - x0)) / 4;

            let mut rs = 0u32;
            let mut gs = 0u32;
            let mut bs = 0u32;
            for &(sx, sy) in &[(sx_a, sy_a), (sx_b, sy_a), (sx_a, sy_b), (sx_b, sy_b)] {
                let idx = (sy * w + sx) * 4;
                bs += px[idx] as u32;
                gs += px[idx + 1] as u32;
                rs += px[idx + 2] as u32;
            }
            rgb[ty * tw + tx] = [(rs / 4) as u8, (gs / 4) as u8, (bs / 4) as u8];
        }
    }
    Thumbnail { w: tw, h: th, rgb }
}

/// Full-frame heuristic for the EFT Character screen (`OVERALL`, `GEAR`,
/// `HEALTH`, `CUSTOMIZATION`, `SKILLS`, `MAP`, `TASKS`, `ACHIEVEMENTS`).
///
/// Keys strictly on the persistent Character chrome:
/// 1. Top Character tab strip (`x=0.00..0.78, y=0.00..0.042`): cool slate-blue
///    bar with tab labels and icons.
/// 2. Top-right `BACK` control (`x=0.90..0.99, y=0.00..0.042`).
/// 3. Bottom navigation bar `CHARACTER` highlight (`x=0.41..0.49, y=0.968..1.00`)
///    markedly brighter than `MAIN MENU`, `HIDEOUT`, and `TRADERS`.
fn matches_character_fullframe(t: &Thumbnail) -> bool {
    // 1. Top tab strip across all 8 Character tabs: cool slate-blue bar with text contrast.
    let top_strip = region_avg_rgb(t, 0.0, 1.0, 0.00, 0.78, 0.00, 0.042);
    let strip_lum = avg_lum(top_strip);
    let strip_std = region_lum_stddev(t, 0.0, 1.0, 0.00, 0.78, 0.00, 0.042);
    let strip_bright = region_bright_frac(t, 0.0, 1.0, 0.00, 0.78, 0.00, 0.042, 95.0);
    if !(35.0..=145.0).contains(&strip_lum)
        || top_strip.2 < top_strip.0 + 12.0
        || strip_std < 18.0
        || strip_bright < 0.08
    {
        return false;
    }

    // 2. Top-right BACK button anchor.
    let back_rgb = region_avg_rgb(t, 0.0, 1.0, 0.90, 0.99, 0.00, 0.042);
    let back_lum = avg_lum(back_rgb);
    let back_bright = region_bright_frac(t, 0.0, 1.0, 0.90, 0.99, 0.00, 0.042, 95.0);
    if back_lum < 75.0 || back_bright < 0.30 {
        return false;
    }

    // 3. Bottom navigation bar anchor: highlighted CHARACTER tab vs inactive neighbors.
    let main_tab_lum = avg_lum(region_avg_rgb(t, 0.0, 1.0, 0.005, 0.075, 0.968, 1.00));
    let hideout_tab_lum = avg_lum(region_avg_rgb(t, 0.0, 1.0, 0.08, 0.14, 0.968, 1.00));
    let char_tab_lum = avg_lum(region_avg_rgb(t, 0.0, 1.0, 0.41, 0.49, 0.968, 1.00));
    let traders_tab_lum = avg_lum(region_avg_rgb(t, 0.0, 1.0, 0.49, 0.555, 0.968, 1.00));
    if char_tab_lum < 70.0
        || (char_tab_lum - main_tab_lum) < 32.0
        || (char_tab_lum - hideout_tab_lum) < 32.0
        || (char_tab_lum - traders_tab_lum) < 32.0
    {
        return false;
    }

    true
}

/// Classify a raw frame as `Some(ScreenKind::Trading)`, `Some(ScreenKind::Character)`,
/// `Some(ScreenKind::TaskDetail)`, `Some(ScreenKind::TasksList)`,
/// `Some(ScreenKind::Hideout)`, `Some(ScreenKind::Stash)`, or `None` using a
/// single compact thumbnail downscale.
///
/// Handles both full-frame captures (aspect ratio < 3.5) and cropped trader-strip
/// banners (aspect ratio >= 3.5, matching the real fixture crops).
pub fn classify_frame(frame: &CapturedFrame) -> Option<ScreenKind> {
    if frame.width < 64 || frame.height < 32 {
        return None;
    }
    let thumb = downscale_bgra(frame, THUMB_W, THUMB_H);
    classify_thumbnail(&thumb, frame.width, frame.height)
}

/// Classify a precomputed thumbnail with the original frame dimensions.
pub fn classify_thumbnail(thumb: &Thumbnail, orig_w: u32, orig_h: u32) -> Option<ScreenKind> {
    if orig_h == 0 || orig_w == 0 {
        return None;
    }
    let aspect = orig_w as f32 / orig_h as f32;
    if aspect >= 3.5 {
        // Cropped horizontal banner strip (e.g., trader-strip fixtures)
        if matches_trading_band(thumb, 0.0, 1.0) {
            return Some(ScreenKind::Trading);
        }
        return None;
    }

    // Full-frame capture: EFT trading strip occupies the top ~20-23% of the window.
    for &(y0, y1) in &[(0.0, 0.20), (0.0, 0.23), (0.02, 0.23)] {
        if matches_trading_band(thumb, y0, y1) {
            return Some(ScreenKind::Trading);
        }
    }
    if matches_character_fullframe(thumb) {
        return Some(ScreenKind::Character);
    }
    if matches_task_detail_fullframe(thumb) {
        return Some(ScreenKind::TaskDetail);
    }
    if matches_tasks_list_fullframe(thumb) {
        return Some(ScreenKind::TasksList);
    }
    if matches_hideout_fullframe(thumb) {
        return Some(ScreenKind::Hideout);
    }
    if matches_stash_fullframe(thumb) {
        return Some(ScreenKind::Stash);
    }
    None
}

// ---------------------------------------------------------------------------
// Static OCR-region perceptual hash (ignores ticking reset timers & bg blur)
// ---------------------------------------------------------------------------

#[inline]
fn fnv1a_update(h: &mut u64, byte: u8) {
    *h ^= byte as u64;
    *h = h.wrapping_mul(0x100000001b3);
}

#[inline]
fn pixel_lum(bgra: &[u8], w: usize, x: usize, y: usize) -> u8 {
    let idx = (y * w + x) * 4;
    let b = bgra[idx] as u16;
    let g = bgra[idx + 1] as u16;
    let r = bgra[idx + 2] as u16;
    ((r + g + b) / 3) as u8
}

/// Hash a high-contrast text mask inside normalized box `[x0, x1) x [y0, y1)`
/// of a region band `[0, band_h)`. Thresholds each pixel relative to the local
/// row mean so changing the selected trader column background or faint animated
/// background blur does not trigger spurious re-OCR.
fn hash_text_mask(
    h: &mut u64,
    frame: &CapturedFrame,
    y_offset: f32,
    band_h: f32,
    x0: f32,
    x1: f32,
    y0: f32,
    y1: f32,
    cols: usize,
    rows: usize,
) {
    let w = frame.width as usize;
    let fh = frame.height as usize;
    if w == 0 || fh == 0 || frame.bgra.len() < w * fh * 4 {
        return;
    }
    let px0 = (x0 * w as f32) as usize;
    let px1 = ((x1 * w as f32) as usize).max(px0 + 1).min(w);
    let py0 = ((y_offset + y0 * band_h) * fh as f32) as usize;
    let py1 = (((y_offset + y1 * band_h) * fh as f32) as usize).max(py0 + 1).min(fh);
    let rw = (px1 - px0).max(1);
    let rh = (py1 - py0).max(1);

    let mut row_lums = vec![0u8; cols];
    for r in 0..rows {
        let y = py0 + (r * rh) / rows;
        let mut sum = 0u32;
        for c in 0..cols {
            let x = px0 + (c * rw) / cols;
            let l = pixel_lum(&frame.bgra, w, x, y);
            row_lums[c] = l;
            sum += l as u32;
        }
        let mean = (sum / cols.max(1) as u32) as i32;
        // Pack 8 thresholded bits per byte using signed contrast relative to the
        // local row mean: handles both light text on dark bg (unselected column /
        // wallet) and dark text on light bg (selected trader column) without
        // turning both foreground and background on when coverage approaches 50%.
        let mut acc = 0u8;
        let mut bit = 0u8;
        for &l in &row_lums {
            let li = l as i32;
            let fg = if mean < 128 {
                (li - mean) > 28
            } else {
                (mean - li) > 28
            };
            acc = (acc << 1) | u8::from(fg);
            bit += 1;
            if bit == 8 {
                fnv1a_update(h, acc);
                acc = 0;
                bit = 0;
            }
        }
        if bit > 0 {
            fnv1a_update(h, acc << (8 - bit));
        }
    }
}

/// Hash the 9-column trader strip selection highlight band (`x=0.00..0.644, y=0.14..0.20`)
/// so switching trader tabs always changes the region hash.
fn hash_trader_strip_selection(h: &mut u64, frame: &CapturedFrame) {
    let w = frame.width as usize;
    let fh = frame.height as usize;
    if w == 0 || fh == 0 || frame.bgra.len() < w * fh * 4 {
        return;
    }
    let col_w = 0.644 / 9.0;
    let py0 = (0.14 * fh as f32) as usize;
    let py1 = ((0.20 * fh as f32) as usize).max(py0 + 1).min(fh);
    for i in 0..9 {
        let cx0 = ((i as f32 * col_w + 0.008) * w as f32) as usize;
        let cx1 = (((i as f32 + 1.0) * col_w - 0.008) * w as f32)
            .max((cx0 + 1) as f32) as usize;
        let cx1 = cx1.min(w);
        let mut sum = 0u64;
        let mut cnt = 0u64;
        let y_step = ((py1 - py0) / 4).max(1);
        let x_step = ((cx1 - cx0) / 8).max(1);
        let mut y = py0;
        while y < py1 {
            let mut x = cx0;
            while x < cx1 {
                sum += pixel_lum(&frame.bgra, w, x, y) as u64;
                cnt += 1;
                x += x_step;
            }
            y += y_step;
        }
        let bucket = if cnt > 0 { ((sum / cnt) / 16) as u8 } else { 0 };
        fnv1a_update(h, bucket);
    }
    hash_text_mask(h, frame, 0.0, 1.0, 0.0, 0.644, 0.14, 0.20, 72, 6);
}

/// Compute a 64-bit hash covering ONLY the OCR target regions for `screen`.
///
/// For `TRADING`: hashes the LL badge band, the rep value row (explicitly
/// excluding the ticking reset timer row below y=0.86), and the wallet digits
/// row (excluding the selected-trader attitude block below y=0.60).
/// For `TASK_DETAIL`: hashes the trader strip selection band and the detail title ROI.
/// For `TASKS_LIST`: hashes the trader strip selection band and the task list ROI.
/// For `HIDEOUT`: hashes the right-side station detail panel header (title + icon
/// badge) when open and the bottom station-cards bar (ignoring the 3D scene).
/// For `CHARACTER`: hashes the active tab strip plus the OVERALL/SKILLS level and
/// EXP regions (no wallet exists on Character tabs).
/// For `STASH`: hashes the top-right currency row.
pub fn region_hash(frame: &CapturedFrame, screen: ScreenKind) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    fnv1a_update(&mut h, screen as u8);
    let aspect = if frame.height > 0 {
        frame.width as f32 / frame.height as f32
    } else {
        1.0
    };
    match screen {
        ScreenKind::Trading => {
            let band_h = if aspect >= 3.5 { 1.0 } else { 0.21 };
            // 9 trader LL badges and per-column rep rows (excluding timer row below y=0.86).
            // Hashing per column ensures each column uses its own local background mean
            // (selected trader column has a bright cream footer vs dark unselected columns).
            let col_w = 0.644 / 9.0;
            for i in 0..9 {
                let cx0 = i as f32 * col_w;
                let ll_x1 = cx0 + col_w * 0.34;
                hash_text_mask(&mut h, frame, 0.0, band_h, cx0, ll_x1, 0.22, 0.36, 16, 10);
                let rep_x0 = cx0 + col_w * 0.10;
                let rep_x1 = cx0 + col_w * 0.90;
                hash_text_mask(&mut h, frame, 0.0, band_h, rep_x0, rep_x1, 0.77, 0.86, 20, 12);
            }
            // Wallet currency totals (0.42..0.56 on right panel)
            hash_text_mask(&mut h, frame, 0.0, band_h, 0.73, 0.96, 0.42, 0.56, 96, 14);
        }
        ScreenKind::TaskDetail => {
            hash_trader_strip_selection(&mut h, frame);
            hash_text_mask(&mut h, frame, 0.0, 1.0, 0.45, 0.92, 0.20, 0.36, 96, 16);
        }
        ScreenKind::TasksList => {
            hash_trader_strip_selection(&mut h, frame);
            hash_text_mask(&mut h, frame, 0.0, 1.0, 0.03, 0.52, 0.20, 0.88, 96, 32);
        }
        ScreenKind::Hideout => {
            // Right-side station detail panel header (title + icon badge) when open;
            // fixed marker when on overview so panning 3D scene icons never changes
            // the hash or triggers redundant re-OCR.
            if let Some((px, py, pw, _ph)) =
                find_hideout_detail_panel_rect(frame.width, frame.height, &frame.bgra)
            {
                fnv1a_update(&mut h, 1);
                let fx0 = (px as f32 / frame.width as f32).clamp(0.0, 1.0);
                let fx1 = ((px as f32 + pw as f32 * 0.88) / frame.width as f32).clamp(fx0, 1.0);
                let fy0 = (py as f32 / frame.height as f32).clamp(0.0, 1.0);
                let fy1 = ((py as f32 + pw as f32 * 0.14) / frame.height as f32).clamp(fy0, 1.0);
                hash_text_mask(&mut h, frame, 0.0, 1.0, fx0, fx1, fy0, fy1, 96, 20);
            } else {
                fnv1a_update(&mut h, 0);
            }
            // Bottom station-cards bar so scrolling the overview bar triggers re-OCR.
            hash_text_mask(&mut h, frame, 0.0, 1.0, 0.02, 0.98, 0.89, 0.965, 128, 12);
        }
        ScreenKind::Character => {
            // Top tab strip (detects switching between OVERALL/SKILLS/etc.)
            hash_text_mask(&mut h, frame, 0.0, 1.0, 0.00, 0.78, 0.00, 0.042, 96, 8);
            // OVERALL top-left big level numeral + bottom-left EXP+ row
            hash_text_mask(&mut h, frame, 0.0, 1.0, 0.04, 0.12, 0.055, 0.132, 24, 14);
            hash_text_mask(&mut h, frame, 0.0, 1.0, 0.115, 0.245, 0.832, 0.872, 32, 8);
            // SKILLS header current level numeral + "current: <EXP>"
            hash_text_mask(&mut h, frame, 0.0, 1.0, 0.125, 0.195, 0.110, 0.185, 24, 14);
            hash_text_mask(&mut h, frame, 0.0, 1.0, 0.170, 0.340, 0.148, 0.188, 36, 8);
        }
        ScreenKind::Stash => {
            // Top-right currency totals band on stash screen
            hash_text_mask(&mut h, frame, 0.0, 1.0, 0.70, 0.99, 0.03, 0.14, 96, 16);
        }
    }
    h
}

/// Enforces 2 consecutive matching frames before submitting a target screen,
/// holds `HIDEOUT` sticky once detected until a different screen classifies
/// with confidence, and skips OCR when the screen's region hash is unchanged
/// since the last submitted read of that screen.
#[derive(Clone, Debug, Default)]
pub struct ScreenStability {
    candidate: Option<ScreenKind>,
    streak: u32,
    sticky_hideout: bool,
    last_submitted_hash: Option<(ScreenKind, u64)>,
}

impl ScreenStability {
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns `true` when sticky `HIDEOUT` classification is currently held.
    pub fn is_sticky_hideout(&self) -> bool {
        self.sticky_hideout
    }

    /// Effective classified screen after applying sticky `HIDEOUT` hold.
    pub fn effective_screen(&self, raw: Option<ScreenKind>) -> Option<ScreenKind> {
        if self.sticky_hideout {
            match raw {
                None => Some(ScreenKind::Hideout),
                Some(ScreenKind::Hideout) => Some(ScreenKind::Hideout),
                Some(other) => {
                    if self.candidate == Some(other) && self.streak >= CONSECUTIVE_FRAMES_REQUIRED {
                        Some(other)
                    } else {
                        Some(ScreenKind::Hideout)
                    }
                }
            }
        } else {
            raw
        }
    }

    /// Clear transient streak and sticky hold (e.g. when EFT loses focus).
    pub fn clear_sticky(&mut self) {
        self.candidate = None;
        self.streak = 0;
        self.sticky_hideout = false;
    }

    /// Observe a classified frame result. Returns `Some(screen)` only once
    /// `CONSECUTIVE_FRAMES_REQUIRED` consecutive frames agree on the same screen.
    ///
    /// Once `ScreenKind::Hideout` is observed, sticky hold keeps `HIDEOUT`
    /// active through transient `None` frames (and single stray non-hideout
    /// frames) until a different screen reaches `CONSECUTIVE_FRAMES_REQUIRED`
    /// consecutive frames.
    pub fn observe(&mut self, screen: Option<ScreenKind>) -> Option<ScreenKind> {
        match screen {
            Some(ScreenKind::Hideout) => {
                self.sticky_hideout = true;
                if self.candidate == Some(ScreenKind::Hideout) {
                    self.streak = self.streak.saturating_add(1);
                } else {
                    self.candidate = Some(ScreenKind::Hideout);
                    self.streak = 1;
                }
                if self.streak >= CONSECUTIVE_FRAMES_REQUIRED {
                    Some(ScreenKind::Hideout)
                } else {
                    None
                }
            }
            None => {
                if self.sticky_hideout {
                    if self.candidate == Some(ScreenKind::Hideout) {
                        self.streak = self.streak.max(1);
                    } else {
                        self.candidate = Some(ScreenKind::Hideout);
                        self.streak = 1;
                    }
                    None
                } else {
                    self.candidate = None;
                    self.streak = 0;
                    None
                }
            }
            Some(s) => {
                if self.candidate == Some(s) {
                    self.streak = self.streak.saturating_add(1);
                } else {
                    self.candidate = Some(s);
                    self.streak = 1;
                }
                if self.streak >= CONSECUTIVE_FRAMES_REQUIRED {
                    self.sticky_hideout = false;
                    Some(s)
                } else {
                    None
                }
            }
        }
    }

    /// Returns `true` if `(screen, hash)` differs from the last submitted read.
    pub fn should_submit(&self, screen: ScreenKind, hash: u64) -> bool {
        self.last_submitted_hash != Some((screen, hash))
    }

    /// Record `(screen, hash)` as submitted to the OCR worker.
    pub fn mark_submitted(&mut self, screen: ScreenKind, hash: u64) {
        self.last_submitted_hash = Some((screen, hash));
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GateTransition {
    None,
    SuspendedLog,
    Resumed,
}

/// Tracks whether screen capture is currently suspended for an active raid.
///
/// Controlled solely by the log pipeline: `raid.started` or an open
/// `net.connect` session span suspends capture until resolved by a subsequent
/// `raid.match_over` or `net.disconnect`.
#[derive(Clone, Debug, Default)]
pub struct RaidGate {
    log_active: bool,
}

impl RaidGate {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_suspended(&self) -> bool {
        self.log_active
    }

    pub fn update_from_log(&mut self, raid: &state::RaidState) -> GateTransition {
        if raid.active {
            if !self.log_active {
                self.log_active = true;
                return GateTransition::SuspendedLog;
            }
            return GateTransition::None;
        }

        if self.log_active {
            self.log_active = false;
            return GateTransition::Resumed;
        }

        GateTransition::None
    }
}

/// Pure helper selecting the largest visible window (by client area) matching
/// the target process image name. Each item is `(visible, width, height)`.
#[cfg_attr(not(windows), allow(dead_code))]
fn select_largest_window_index(candidates: &[(bool, i32, i32)]) -> Option<usize> {
    candidates
        .iter()
        .enumerate()
        .filter(|(_, (visible, w, h))| *visible && *w > 0 && *h > 0)
        .max_by_key(|(_, (_, w, h))| (*w as i64) * (*h as i64))
        .map(|(i, _)| i)
}

fn log_lifecycle(data_dir: &Path, msg: &str) {
    let ts = timeutil::iso(timeutil::now());
    recognition::append_capture_log(data_dir, &format!("{} {}", ts, msg));
}

fn screen_label(screen: Option<ScreenKind>) -> &'static str {
    match screen {
        Some(s) => s.as_str(),
        None => "none",
    }
}

// ---------------------------------------------------------------------------
// Async latest-slot mailbox & controller
// ---------------------------------------------------------------------------

enum WorkerTask {
    Capture(CaptureWorkItem),
    ProbeHideoutMiss {
        frame: CapturedFrame,
        captured_utc: String,
    },
}

struct LatestSlot {
    item: Mutex<Option<WorkerTask>>,
    cv: Condvar,
    stop: AtomicBool,
}

impl LatestSlot {
    fn new() -> Self {
        Self {
            item: Mutex::new(None),
            cv: Condvar::new(),
            stop: AtomicBool::new(false),
        }
    }

    /// Non-blocking publish: replaces any unconsumed stale frame so the OCR
    /// worker always processes the newest frame without unbounded queueing.
    fn publish(&self, item: CaptureWorkItem) {
        if let Ok(mut guard) = self.item.lock() {
            *guard = Some(WorkerTask::Capture(item));
            self.cv.notify_one();
        }
    }

    /// Low-priority publish for unclassified `HIDEOUT-MISS` diagnostic probes:
    /// never overwrites a pending real capture item.
    #[cfg_attr(not(windows), allow(dead_code))]
    fn publish_probe_if_idle(&self, frame: CapturedFrame, captured_utc: String) {
        if let Ok(mut guard) = self.item.lock() {
            if guard.is_none() {
                *guard = Some(WorkerTask::ProbeHideoutMiss { frame, captured_utc });
                self.cv.notify_one();
            }
        }
    }

    fn take_blocking(&self) -> Option<WorkerTask> {
        let mut guard = self.item.lock().ok()?;
        loop {
            if let Some(item) = guard.take() {
                return Some(item);
            }
            if self.stop.load(Ordering::Acquire) {
                return None;
            }
            guard = self.cv.wait(guard).ok()?;
        }
    }

    fn signal_stop(&self) {
        self.stop.store(true, Ordering::Release);
        self.cv.notify_all();
    }
}

struct RunningWorkers {
    stop: Arc<AtomicBool>,
    slot: Arc<LatestSlot>,
    capture_thread: Option<JoinHandle<()>>,
    ocr_thread: Option<JoinHandle<()>>,
}

impl RunningWorkers {
    fn stop_and_join(mut self) {
        self.stop.store(true, Ordering::Release);
        self.slot.signal_stop();
        if let Some(h) = self.capture_thread.take() {
            let _ = h.join();
        }
        if let Some(h) = self.ocr_thread.take() {
            let _ = h.join();
        }
    }
}

/// Manages the optional WGC capture thread and async OCR worker thread.
pub struct CaptureController {
    cfg: Arc<Mutex<Config>>,
    data_dir: PathBuf,
    status: Arc<Mutex<CaptureStatus>>,
    workers: Mutex<Option<RunningWorkers>>,
}

impl CaptureController {
    /// Initialize controller using persisted `<data_dir>/capture.json`.
    /// Does NOT start capture unless `capture.json` has `"enabled": true`.
    pub fn new(cfg: Config) -> Self {
        let data_dir = cfg.data_dir.clone();
        let persisted = load_capture_config(&data_dir);
        let status = CaptureStatus::new(persisted.enabled, &data_dir);
        let controller = Self {
            cfg: Arc::new(Mutex::new(cfg)),
            data_dir,
            status: Arc::new(Mutex::new(status)),
            workers: Mutex::new(None),
        };
        if persisted.enabled {
            controller.start_workers();
        }
        controller
    }

    /// Update the live logs directory used for raid-state polling.
    pub fn set_logs_dir(&self, logs_dir: PathBuf) {
        if let Ok(mut g) = self.cfg.lock() {
            g.logs_dir = Some(logs_dir);
        }
    }

    /// Return a snapshot of the live capture status.
    pub fn status(&self) -> CaptureStatus {
        let mut s = self
            .status
            .lock()
            .map(|g| g.clone())
            .unwrap_or_else(|_| CaptureStatus::new(false, &self.data_dir));
        // Refresh wallet/standings/hideout from manual.json if not yet populated in memory
        // (e.g., updated externally or via manual edit).
        if s.wallet.is_none() || s.last_standings_utc.is_none() || s.last_hideout_utc.is_none() {
            let manual = state::load_manual(&self.data_dir);
            if s.last_standings_utc.is_none() {
                s.last_standings_utc = latest_standings_utc(&manual);
            }
            if s.last_hideout_utc.is_none() {
                s.last_hideout_utc = state::latest_hideout_captured_utc(&manual);
            }
            if s.wallet.is_none() {
                s.wallet = manual.wallet;
            }
        }
        s
    }

    /// Persist `enabled` to `<data_dir>/capture.json` and cleanly start or stop
    /// the capture and OCR threads without blocking the HTTP server.
    pub fn set_enabled(&self, enabled: bool) -> Result<CaptureStatus, String> {
        save_capture_config(&self.data_dir, &CaptureConfig { enabled })
            .map_err(|e| format!("failed to save capture.json: {}", e))?;
        if let Ok(mut s) = self.status.lock() {
            s.enabled = enabled;
            if !enabled {
                s.running = false;
                s.eft_window_found = false;
                s.eft_foreground = false;
                s.raid_suspended = false;
            } else {
                s.last_note = None;
                s.last_error = None;
            }
        }
        if enabled {
            self.start_workers();
        } else {
            self.stop_workers_async();
        }
        Ok(self.status())
    }

    fn start_workers(&self) {
        let mut wguard = match self.workers.lock() {
            Ok(g) => g,
            Err(_) => return,
        };
        if wguard.is_some() {
            return;
        }
        let stop = Arc::new(AtomicBool::new(false));
        let slot = Arc::new(LatestSlot::new());
        let wallet_unconfirmed = Arc::new(AtomicBool::new(false));
        let quest_unconfirmed = Arc::new(AtomicBool::new(false));
        let hideout_unconfirmed = Arc::new(AtomicBool::new(false));

        if let Ok(mut s) = self.status.lock() {
            s.running = true;
            s.raid_suspended = false;
            s.last_note = None;
            s.last_error = None;
        }

        // Dedicated async OCR worker thread
        let ocr_cfg = Arc::clone(&self.cfg);
        let ocr_data_dir = self.data_dir.clone();
        let ocr_slot = Arc::clone(&slot);
        let ocr_stop = Arc::clone(&stop);
        let ocr_status = Arc::clone(&self.status);
        let ocr_wallet_unconfirmed = Arc::clone(&wallet_unconfirmed);
        let ocr_quest_unconfirmed = Arc::clone(&quest_unconfirmed);
        let ocr_hideout_unconfirmed = Arc::clone(&hideout_unconfirmed);
        let ocr_thread = std::thread::Builder::new()
            .name("eft-hq-ocr".to_string())
            .spawn(move || {
                let mut wallet_confirmer = recognition::WalletConfirmer::new();
                let mut quest_confirmer = recognition::QuestNameConfirmer::new();
                let mut hideout_confirmer = recognition::HideoutLevelConfirmer::new();
                let mut standings_confirmer = recognition::StandingsConfirmer::new();
                while let Some(task) = ocr_slot.take_blocking() {
                    if ocr_stop.load(Ordering::Acquire) {
                        break;
                    }
                    let item = match task {
                        WorkerTask::Capture(item) => item,
                        WorkerTask::ProbeHideoutMiss {
                            frame,
                            captured_utc,
                        } => {
                            let _ = recognition::log_hideout_miss_if_found(
                                &ocr_data_dir,
                                frame.width,
                                frame.height,
                                &frame.bgra,
                                &captured_utc,
                            );
                            continue;
                        }
                    };
                    let outcome = recognition::process_capture_item_with_all_confirmers(
                        &ocr_data_dir,
                        &item,
                        &mut wallet_confirmer,
                        &mut quest_confirmer,
                        &mut hideout_confirmer,
                        &mut standings_confirmer,
                    );
                    let is_quest_unconfirmed = outcome.reason.as_deref()
                        == Some(recognition::QUEST_NAME_NOT_CONFIRMED_REASON);
                    let is_hideout_unconfirmed = outcome.reason.as_deref()
                        == Some(recognition::HIDEOUT_LEVEL_NOT_CONFIRMED_REASON)
                        || outcome.reason.as_deref()
                            == Some(recognition::HIDEOUT_STATUS_NOT_CONFIRMED_REASON);
                    ocr_wallet_unconfirmed.store(outcome.wallet_unconfirmed, Ordering::Release);
                    ocr_quest_unconfirmed.store(is_quest_unconfirmed, Ordering::Release);
                    ocr_hideout_unconfirmed.store(is_hideout_unconfirmed, Ordering::Release);
                    if outcome.updated {
                        let live_cfg = ocr_cfg.lock().map(|g| g.clone()).unwrap_or_default();
                        let _ = crate::server::rebuild_snapshot(&live_cfg);
                    }
                    if ocr_stop.load(Ordering::Acquire) {
                        break;
                    }
                    if let Ok(mut s) = ocr_status.lock() {
                        s.ocr_backend = recognition::ocr_backend_name().to_string();
                        if outcome.accepted {
                            s.last_read_utc = Some(outcome.captured_utc);
                            s.last_screen = Some(outcome.screen.as_str().to_string());
                            if outcome.standings_captured_utc.is_some() {
                                s.last_standings_utc = outcome.standings_captured_utc;
                            }
                            if outcome.hideout_captured_utc.is_some() {
                                s.last_hideout_utc = outcome.hideout_captured_utc;
                            }
                            if outcome.wallet.is_some() {
                                s.wallet = outcome.wallet;
                            }
                            s.last_note = None;
                            s.last_error = None;
                        } else if outcome.is_worker_error {
                            if let Some(reason) = outcome.reason {
                                s.last_error = Some(reason);
                            }
                        } else if !outcome.wallet_unconfirmed
                            && !is_quest_unconfirmed
                            && !is_hideout_unconfirmed
                        {
                            if let Some(reason) = outcome.reason {
                                s.last_note = Some(reason);
                            }
                        }
                    }
                }
            })
            .ok();

        // Capture thread (WGC on Windows, clean no-op notice on non-Windows)
        let cap_cfg = Arc::clone(&self.cfg);
        let cap_stop = Arc::clone(&stop);
        let cap_slot = Arc::clone(&slot);
        let cap_status = Arc::clone(&self.status);
        let cap_wallet_unconfirmed = Arc::clone(&wallet_unconfirmed);
        let cap_quest_unconfirmed = Arc::clone(&quest_unconfirmed);
        let cap_hideout_unconfirmed = Arc::clone(&hideout_unconfirmed);
        let capture_thread = std::thread::Builder::new()
            .name("eft-hq-capture".to_string())
            .spawn(move || {
                platform::run_capture_loop(
                    cap_cfg,
                    cap_stop,
                    cap_slot,
                    cap_status,
                    cap_wallet_unconfirmed,
                    cap_quest_unconfirmed,
                    cap_hideout_unconfirmed,
                );
            })
            .ok();

        *wguard = Some(RunningWorkers {
            stop,
            slot,
            capture_thread,
            ocr_thread,
        });
    }

    fn stop_workers_async(&self) {
        let taken = match self.workers.lock() {
            Ok(mut g) => g.take(),
            Err(_) => None,
        };
        if let Some(workers) = taken {
            workers.stop.store(true, Ordering::Release);
            workers.slot.signal_stop();
            // Join in a detached helper thread so PATCH /api/capture returns immediately.
            let _ = std::thread::Builder::new()
                .name("eft-hq-capture-stop".to_string())
                .spawn(move || workers.stop_and_join());
        }
    }
}

impl Drop for CaptureController {
    fn drop(&mut self) {
        if let Ok(mut g) = self.workers.lock() {
            if let Some(workers) = g.take() {
                workers.stop_and_join();
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Platform capture loop
// ---------------------------------------------------------------------------

#[cfg(not(windows))]
mod platform {
    use super::*;

    pub fn run_capture_loop(
        cfg: Arc<Mutex<Config>>,
        stop: Arc<AtomicBool>,
        slot: Arc<LatestSlot>,
        status: Arc<Mutex<CaptureStatus>>,
        _wallet_unconfirmed: Arc<AtomicBool>,
        _quest_unconfirmed: Arc<AtomicBool>,
        _hideout_unconfirmed: Arc<AtomicBool>,
    ) {
        let data_dir = cfg.lock().map(|g| g.data_dir.clone()).unwrap_or_default();
        log_lifecycle(&data_dir, "worker started");
        if let Ok(mut s) = status.lock() {
            s.running = false;
            s.eft_window_found = false;
            s.eft_foreground = false;
            s.raid_suspended = false;
            s.last_error = Some("screen capture is only supported on Windows".to_string());
        }
        // Keep waiting until stopped so restart logic stays clean.
        while !stop.load(Ordering::Acquire) {
            std::thread::sleep(Duration::from_millis(250));
        }
        log_lifecycle(&data_dir, "worker stopped");
        slot.signal_stop();
    }
}

#[cfg(windows)]
mod platform {
    use super::*;
    use std::collections::HashMap;
    use windows::core::{Interface, PCWSTR, PWSTR};
    use windows::Graphics::Capture::{
        Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession,
    };
    use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
    use windows::Graphics::DirectX::DirectXPixelFormat;
    use windows::Graphics::SizeInt32;
    use windows::Win32::Foundation::{CloseHandle, BOOL, HWND, LPARAM, RECT};
    use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
    use windows::Win32::Graphics::Direct3D11::{
        D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
        D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAPPED_SUBRESOURCE,
        D3D11_MAP_READ, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
    };
    use windows::Win32::Graphics::Dxgi::IDXGIDevice;
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows::Win32::System::WinRT::Direct3D11::{
        CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess,
    };
    use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
    use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, FindWindowW, GetClientRect, GetForegroundWindow, GetWindowTextLengthW,
        GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible,
    };

    #[derive(Clone, Debug)]
    struct WindowInfo {
        hwnd: HWND,
        title: String,
        width: i32,
        height: i32,
        via: &'static str,
    }

    fn wide_null(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn window_title(hwnd: HWND) -> String {
        let len = unsafe { GetWindowTextLengthW(hwnd) };
        if len <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; (len as usize) + 1];
        let copied = unsafe { GetWindowTextW(hwnd, &mut buf) };
        if copied <= 0 {
            return String::new();
        }
        String::from_utf16_lossy(&buf[..copied as usize])
    }

    fn window_client_size(hwnd: HWND) -> (i32, i32) {
        let mut rect = RECT::default();
        if unsafe { GetClientRect(hwnd, &mut rect) }.is_ok() {
            (rect.right - rect.left, rect.bottom - rect.top)
        } else {
            (0, 0)
        }
    }

    fn build_toolhelp_process_map() -> HashMap<u32, String> {
        let mut map = HashMap::new();
        let snap = match unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) } {
            Ok(h) => h,
            Err(_) => return map,
        };
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        if unsafe { Process32FirstW(snap, &mut entry) }.is_ok() {
            loop {
                let end = entry
                    .szExeFile
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(entry.szExeFile.len());
                let name = String::from_utf16_lossy(&entry.szExeFile[..end]);
                map.insert(entry.th32ProcessID, name);
                if unsafe { Process32NextW(snap, &mut entry) }.is_err() {
                    break;
                }
            }
        }
        unsafe {
            let _ = CloseHandle(snap);
        }
        map
    }

    fn process_image_name(
        pid: u32,
        cache: &mut HashMap<u32, Option<String>>,
        snapshot: &mut Option<HashMap<u32, String>>,
    ) -> Option<String> {
        if let Some(cached) = cache.get(&pid) {
            return cached.clone();
        }
        let mut found: Option<String> = None;
        if let Ok(handle) = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) } {
            let mut buf = vec![0u16; 512];
            let mut size = buf.len() as u32;
            let ok = unsafe {
                QueryFullProcessImageNameW(
                    handle,
                    PROCESS_NAME_WIN32,
                    PWSTR::from_raw(buf.as_mut_ptr()),
                    &mut size,
                )
            };
            unsafe {
                let _ = CloseHandle(handle);
            }
            if ok.is_ok() && size > 0 {
                let full = String::from_utf16_lossy(&buf[..size as usize]);
                let base = full.rsplit(['\\', '/']).next().unwrap_or(&full);
                found = Some(base.to_string());
            }
        }
        if found.is_none() {
            let snap = snapshot.get_or_insert_with(build_toolhelp_process_map);
            found = snap.get(&pid).cloned();
        }
        cache.insert(pid, found.clone());
        found
    }

    struct EnumState {
        candidates: Vec<(HWND, bool, i32, i32)>,
        proc_cache: HashMap<u32, Option<String>>,
        toolhelp_map: Option<HashMap<u32, String>>,
    }

    unsafe extern "system" fn enum_windows_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let state = &mut *(lparam.0 as *mut EnumState);
        let visible = IsWindowVisible(hwnd).as_bool();
        if !visible {
            return BOOL(1);
        }
        let (w, h) = window_client_size(hwnd);
        if w <= 0 || h <= 0 {
            return BOOL(1);
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 {
            return BOOL(1);
        }
        if let Some(name) = process_image_name(pid, &mut state.proc_cache, &mut state.toolhelp_map) {
            if name.eq_ignore_ascii_case(EFT_PROCESS_NAME) {
                state.candidates.push((hwnd, visible, w, h));
            }
        }
        BOOL(1)
    }

    fn find_eft_window() -> Option<WindowInfo> {
        let mut state = EnumState {
            candidates: Vec::new(),
            proc_cache: HashMap::new(),
            toolhelp_map: None,
        };
        let _ = unsafe {
            EnumWindows(
                Some(enum_windows_cb),
                LPARAM(&mut state as *mut EnumState as isize),
            )
        };
        let shape: Vec<(bool, i32, i32)> = state
            .candidates
            .iter()
            .map(|&(_, v, w, h)| (v, w, h))
            .collect();
        if let Some(idx) = select_largest_window_index(&shape) {
            let (hwnd, _, w, h) = state.candidates[idx];
            return Some(WindowInfo {
                hwnd,
                title: window_title(hwnd),
                width: w,
                height: h,
                via: "process",
            });
        }

        // Exact-title fallback if process discovery found nothing.
        let title = wide_null(EFT_WINDOW_TITLE);
        let hwnd = unsafe { FindWindowW(PCWSTR::null(), PCWSTR::from_raw(title.as_ptr())) };
        match hwnd {
            Ok(h) if !h.0.is_null() => {
                let (w, ht) = window_client_size(h);
                Some(WindowInfo {
                    hwnd: h,
                    title: window_title(h),
                    width: w,
                    height: ht,
                    via: "title-fallback",
                })
            }
            _ => None,
        }
    }

    fn is_foreground(hwnd: HWND) -> bool {
        let fg = unsafe { GetForegroundWindow() };
        fg == hwnd
    }

    struct WgcSession {
        hwnd: HWND,
        d3d_device: ID3D11Device,
        d3d_context: ID3D11DeviceContext,
        winrt_device: IDirect3DDevice,
        _item: GraphicsCaptureItem,
        pool: Direct3D11CaptureFramePool,
        session: GraphicsCaptureSession,
        size: SizeInt32,
        staging: Option<(ID3D11Texture2D, u32, u32)>,
    }

    impl WgcSession {
        fn create(hwnd: HWND) -> Result<Self, String> {
            let mut d3d_device: Option<ID3D11Device> = None;
            let mut d3d_context: Option<ID3D11DeviceContext> = None;
            unsafe {
                D3D11CreateDevice(
                    None,
                    D3D_DRIVER_TYPE_HARDWARE,
                    None,
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                    None,
                    D3D11_SDK_VERSION,
                    Some(&mut d3d_device),
                    None,
                    Some(&mut d3d_context),
                )
            }
            .map_err(|e| format!("D3D11CreateDevice failed: {}", e))?;

            let d3d_device = d3d_device.ok_or("D3D11CreateDevice returned null device")?;
            let d3d_context = d3d_context.ok_or("D3D11CreateDevice returned null context")?;
            let dxgi_device: IDXGIDevice = d3d_device
                .cast()
                .map_err(|e| format!("cast IDXGIDevice failed: {}", e))?;
            let inspectable = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi_device) }
                .map_err(|e| format!("CreateDirect3D11DeviceFromDXGIDevice failed: {}", e))?;
            let winrt_device: IDirect3DDevice = inspectable
                .cast()
                .map_err(|e| format!("cast IDirect3DDevice failed: {}", e))?;

            let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()
                .map_err(|e| format!("IGraphicsCaptureItemInterop factory failed: {}", e))?;
            let item: GraphicsCaptureItem = unsafe { interop.CreateForWindow(hwnd) }
                .map_err(|e| format!("CreateForWindow failed: {}", e))?;
            let size = item
                .Size()
                .map_err(|e| format!("GraphicsCaptureItem.Size failed: {}", e))?;
            if size.Width <= 0 || size.Height <= 0 {
                return Err("window has zero capture size".to_string());
            }

            let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
                &winrt_device,
                DirectXPixelFormat::B8G8R8A8UIntNormalized,
                2,
                size,
            )
            .map_err(|e| format!("CreateFreeThreaded failed: {}", e))?;
            let session = pool
                .CreateCaptureSession(&item)
                .map_err(|e| format!("CreateCaptureSession failed: {}", e))?;
            let _ = session.SetIsCursorCaptureEnabled(false);
            let _ = session.SetIsBorderRequired(false);
            session
                .StartCapture()
                .map_err(|e| format!("StartCapture failed: {}", e))?;

            Ok(Self {
                hwnd,
                d3d_device,
                d3d_context,
                winrt_device,
                _item: item,
                pool,
                session,
                size,
                staging: None,
            })
        }

        fn ensure_staging(&mut self, src: &ID3D11Texture2D) -> Result<ID3D11Texture2D, String> {
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            unsafe { src.GetDesc(&mut desc) };
            if let Some((ref tex, sw, sh)) = self.staging {
                if sw == desc.Width && sh == desc.Height {
                    return Ok(tex.clone());
                }
            }
            desc.Usage = D3D11_USAGE_STAGING;
            desc.BindFlags = 0;
            desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
            desc.MiscFlags = 0;
            let mut tex: Option<ID3D11Texture2D> = None;
            unsafe { self.d3d_device.CreateTexture2D(&desc, None, Some(&mut tex)) }
                .map_err(|e| format!("CreateTexture2D(staging) failed: {}", e))?;
            let tex = tex.ok_or("CreateTexture2D(staging) returned null")?;
            self.staging = Some((tex.clone(), desc.Width, desc.Height));
            Ok(tex)
        }

        fn grab_latest_frame(&mut self) -> Result<Option<CapturedFrame>, String> {
            // Drain to the most recent available frame in the pool.
            let mut latest = None;
            while let Ok(frame) = self.pool.TryGetNextFrame() {
                latest = Some(frame);
            }
            let frame = match latest {
                Some(f) => f,
                None => return Ok(None),
            };
            let content_size = frame
                .ContentSize()
                .map_err(|e| format!("ContentSize failed: {}", e))?;
            if content_size.Width <= 0 || content_size.Height <= 0 {
                let _ = frame.Close();
                return Ok(None);
            }
            if content_size.Width != self.size.Width || content_size.Height != self.size.Height {
                self.size = content_size;
                let _ = self.pool.Recreate(
                    &self.winrt_device,
                    DirectXPixelFormat::B8G8R8A8UIntNormalized,
                    2,
                    self.size,
                );
                let _ = frame.Close();
                return Ok(None);
            }

            let surface = frame
                .Surface()
                .map_err(|e| format!("frame.Surface failed: {}", e))?;
            let access: IDirect3DDxgiInterfaceAccess = surface
                .cast()
                .map_err(|e| format!("cast IDirect3DDxgiInterfaceAccess failed: {}", e))?;
            let src_tex: ID3D11Texture2D = unsafe { access.GetInterface() }
                .map_err(|e| format!("GetInterface(ID3D11Texture2D) failed: {}", e))?;

            let mut src_desc = D3D11_TEXTURE2D_DESC::default();
            unsafe { src_tex.GetDesc(&mut src_desc) };
            let w = src_desc.Width;
            let h = src_desc.Height;
            let staging = self.ensure_staging(&src_tex)?;

            unsafe {
                self.d3d_context.CopyResource(&staging, &src_tex);
            }

            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            unsafe {
                self.d3d_context
                    .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
            }
            .map_err(|e| format!("Map staging texture failed: {}", e))?;

            let row_bytes = (w as usize) * 4;
            let mut bgra = vec![0u8; row_bytes * (h as usize)];
            let pitch = mapped.RowPitch as usize;
            let src_ptr = mapped.pData as *const u8;
            unsafe {
                for y in 0..(h as usize) {
                    let s = src_ptr.add(y * pitch);
                    let d = bgra.as_mut_ptr().add(y * row_bytes);
                    std::ptr::copy_nonoverlapping(s, d, row_bytes);
                }
                self.d3d_context.Unmap(&staging, 0);
            }
            let _ = frame.Close();
            Ok(Some(CapturedFrame { width: w, height: h, bgra }))
        }
    }

    impl Drop for WgcSession {
        fn drop(&mut self) {
            let _ = self.session.Close();
            let _ = self.pool.Close();
        }
    }

    pub fn run_capture_loop(
        cfg_shared: Arc<Mutex<Config>>,
        stop: Arc<AtomicBool>,
        slot: Arc<LatestSlot>,
        status: Arc<Mutex<CaptureStatus>>,
        wallet_unconfirmed: Arc<AtomicBool>,
        quest_unconfirmed: Arc<AtomicBool>,
        hideout_unconfirmed: Arc<AtomicBool>,
    ) {
        let cfg = cfg_shared.lock().map(|g| g.clone()).unwrap_or_default();
        let _ = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
        log_lifecycle(&cfg.data_dir, "worker started");

        let mut session: Option<WgcSession> = None;
        let mut stability = ScreenStability::new();
        let mut raid_gate = RaidGate::new();
        let mut last_tick = Instant::now() - CAPTURE_INTERVAL;
        let mut last_raid_poll = Instant::now() - RAID_POLL_INTERVAL;
        let mut had_window = false;
        let mut last_screen_class: Option<Option<ScreenKind>> = None;
        let mut wallet_retry_hash: Option<u64> = None;
        let mut quest_retry_hash: Option<u64> = None;
        let mut hideout_retry_hash: Option<u64> = None;
        let mut last_miss_probe = Instant::now() - HIDEOUT_MISS_PROBE_INTERVAL;
        let mut last_miss_hash: Option<u64> = None;

        while !stop.load(Ordering::Acquire) {
            if last_raid_poll.elapsed() >= RAID_POLL_INTERVAL {
                last_raid_poll = Instant::now();
                let live_cfg = cfg_shared.lock().map(|g| g.clone()).unwrap_or_else(|_| cfg.clone());
                let cached_raid = state::poll_raid_state(&live_cfg);
                match raid_gate.update_from_log(&cached_raid) {
                    GateTransition::SuspendedLog => {
                        session = None;
                        stability = ScreenStability::new();
                        last_screen_class = None;
                        wallet_retry_hash = None;
                        quest_retry_hash = None;
                        hideout_retry_hash = None;
                        wallet_unconfirmed.store(false, Ordering::Release);
                        quest_unconfirmed.store(false, Ordering::Release);
                        hideout_unconfirmed.store(false, Ordering::Release);
                        log_lifecycle(&cfg.data_dir, "capture suspended: raid active");
                    }
                    GateTransition::Resumed => {
                        stability = ScreenStability::new();
                        last_screen_class = None;
                        wallet_retry_hash = None;
                        quest_retry_hash = None;
                        hideout_retry_hash = None;
                        wallet_unconfirmed.store(false, Ordering::Release);
                        quest_unconfirmed.store(false, Ordering::Release);
                        hideout_unconfirmed.store(false, Ordering::Release);
                        log_lifecycle(&cfg.data_dir, "capture resumed: raid ended");
                    }
                    GateTransition::None => {}
                }
            }

            let win_opt = find_eft_window();
            let fg = win_opt.as_ref().map(|w| is_foreground(w.hwnd)).unwrap_or(false);

            match &win_opt {
                Some(info) if !had_window => {
                    had_window = true;
                    log_lifecycle(
                        &cfg.data_dir,
                        &format!(
                            "window found title=\"{}\" size={}x{} via={}",
                            info.title, info.width, info.height, info.via
                        ),
                    );
                }
                None if had_window => {
                    had_window = false;
                    log_lifecycle(&cfg.data_dir, "window lost");
                }
                _ => {}
            }

            if let Ok(mut s) = status.lock() {
                s.eft_window_found = win_opt.is_some();
                s.eft_foreground = fg;
                s.raid_suspended = raid_gate.is_suspended();
            }

            if raid_gate.is_suspended() {
                session = None;
                sleep_interruptible(&stop, Duration::from_millis(500));
                continue;
            }

            let Some(win) = win_opt else {
                session = None;
                stability = ScreenStability::new();
                last_screen_class = None;
                sleep_interruptible(&stop, Duration::from_millis(500));
                continue;
            };
            let hwnd = win.hwnd;

            if !fg {
                // Foreground gating: do not read frames while EFT is unfocused.
                stability.clear_sticky();
                last_screen_class = None;
                sleep_interruptible(&stop, Duration::from_millis(300));
                continue;
            }

            let need_new = session
                .as_ref()
                .map(|s| s.hwnd != hwnd)
                .unwrap_or(true);
            if need_new {
                session = None;
                match WgcSession::create(hwnd) {
                    Ok(s) => {
                        session = Some(s);
                        if let Ok(mut st) = status.lock() {
                            st.last_error = None;
                        }
                    }
                    Err(e) => {
                        log_lifecycle(&cfg.data_dir, &format!("wgc create error: {}", e));
                        if let Ok(mut st) = status.lock() {
                            st.last_error = Some(e);
                        }
                        sleep_interruptible(&stop, CAPTURE_INTERVAL);
                        continue;
                    }
                }
            }

            let elapsed = last_tick.elapsed();
            if elapsed < CAPTURE_INTERVAL {
                sleep_interruptible(&stop, (CAPTURE_INTERVAL - elapsed).min(Duration::from_millis(250)));
                continue;
            }
            last_tick = Instant::now();

            let grabbed = match session.as_mut() {
                Some(s) => s.grab_latest_frame(),
                None => continue,
            };
            match grabbed {
                Ok(Some(frame)) => {
                    let raw_screen_opt = classify_frame(&frame);
                    let submitted = stability.observe(raw_screen_opt);
                    let effective_opt = stability.effective_screen(raw_screen_opt);
                    let prev_class = last_screen_class.unwrap_or(None);
                    if last_screen_class.is_none() && effective_opt.is_some()
                        || last_screen_class.is_some() && prev_class != effective_opt
                    {
                        log_lifecycle(
                            &cfg.data_dir,
                            &format!(
                                "screen {} -> {}",
                                screen_label(prev_class),
                                screen_label(effective_opt)
                            ),
                        );
                    }
                    last_screen_class = Some(effective_opt);

                    if let Some(screen) = submitted {
                        last_miss_hash = None;
                        let hash = region_hash(&frame, screen);
                        let retry_wallet = wallet_unconfirmed.swap(false, Ordering::AcqRel)
                            && wallet_retry_hash != Some(hash);
                        let retry_quest = quest_unconfirmed.swap(false, Ordering::AcqRel)
                            && quest_retry_hash != Some(hash);
                        let retry_hideout = hideout_unconfirmed.swap(false, Ordering::AcqRel)
                            && hideout_retry_hash != Some(hash);
                        if stability.should_submit(screen, hash)
                            || retry_wallet
                            || retry_quest
                            || retry_hideout
                        {
                            wallet_retry_hash = if retry_wallet { Some(hash) } else { None };
                            quest_retry_hash = if retry_quest { Some(hash) } else { None };
                            hideout_retry_hash = if retry_hideout { Some(hash) } else { None };
                            stability.mark_submitted(screen, hash);
                            slot.publish(CaptureWorkItem {
                                screen,
                                frame,
                                region_hash: hash,
                                captured_utc: timeutil::iso(timeutil::now()),
                            });
                        }
                    } else if raw_screen_opt.is_none()
                        && !stability.is_sticky_hideout()
                        && last_miss_probe.elapsed() >= HIDEOUT_MISS_PROBE_INTERVAL
                    {
                        let mut miss_h: u64 = 0xcbf29ce484222325;
                        hash_text_mask(&mut miss_h, &frame, 0.0, 1.0, 0.02, 0.98, 0.06, 0.94, 48, 24);
                        if last_miss_hash != Some(miss_h) {
                            last_miss_probe = Instant::now();
                            last_miss_hash = Some(miss_h);
                            slot.publish_probe_if_idle(frame, timeutil::iso(timeutil::now()));
                        }
                    }
                }
                Ok(None) => {}
                Err(e) => {
                    session = None;
                    log_lifecycle(&cfg.data_dir, &format!("wgc grab error: {}", e));
                    if let Ok(mut st) = status.lock() {
                        st.last_error = Some(e);
                    }
                }
            }
        }

        drop(session);
        if !stop.load(Ordering::Acquire) {
            if let Ok(mut s) = status.lock() {
                s.running = false;
                s.eft_window_found = false;
                s.eft_foreground = false;
                s.raid_suspended = false;
            }
        }
        log_lifecycle(&cfg.data_dir, "worker stopped");
        slot.signal_stop();
    }

    fn sleep_interruptible(stop: &AtomicBool, dur: Duration) {
        let end = Instant::now() + dur;
        while Instant::now() < end && !stop.load(Ordering::Acquire) {
            std::thread::sleep(Duration::from_millis(50).min(end.saturating_duration_since(Instant::now())));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid_frame(w: u32, h: u32, r: u8, g: u8, b: u8) -> CapturedFrame {
        let mut bgra = Vec::with_capacity((w * h * 4) as usize);
        for _ in 0..(w * h) {
            bgra.extend_from_slice(&[b, g, r, 255]);
        }
        CapturedFrame { width: w, height: h, bgra }
    }

    fn load_png_as_bgra(path: &Path) -> Option<CapturedFrame> {
        let file = std::fs::File::open(path).ok()?;
        let decoder = png::Decoder::new(file);
        let mut reader = decoder.read_info().ok()?;
        let mut buf = vec![0; reader.output_buffer_size()];
        let info = reader.next_frame(&mut buf).ok()?;
        let bytes = &buf[..info.buffer_size()];
        let bpp = match info.color_type {
            png::ColorType::Rgba => 4,
            png::ColorType::Rgb => 3,
            other => panic!("unexpected color type in fixture: {:?}", other),
        };
        let mut bgra = Vec::with_capacity((info.width * info.height * 4) as usize);
        for chunk in bytes.chunks_exact(bpp) {
            let (r, g, b) = (chunk[0], chunk[1], chunk[2]);
            let a = if bpp == 4 { chunk[3] } else { 255 };
            bgra.extend_from_slice(&[b, g, r, a]);
        }
        Some(CapturedFrame {
            width: info.width,
            height: info.height,
            bgra,
        })
    }

    /// Embed a horizontal strip frame into the top 20% of a synthetic 16:9 frame
    /// so we test the full-frame path as well as the cropped-strip path.
    fn embed_strip_in_fullframe(strip: &CapturedFrame, fw: u32, fh: u32) -> CapturedFrame {
        let mut out = solid_frame(fw, fh, 18, 22, 26);
        let copy_h = strip.height.min(fh / 4);
        let copy_w = strip.width.min(fw);
        for y in 0..copy_h {
            let src_row = (y * strip.width * 4) as usize;
            let dst_row = (y * fw * 4) as usize;
            let n = (copy_w * 4) as usize;
            out.bgra[dst_row..dst_row + n].copy_from_slice(&strip.bgra[src_row..src_row + n]);
        }
        out
    }

    #[test]
    fn non_target_frames_classified_none() {
        assert_eq!(classify_frame(&solid_frame(1280, 720, 0, 0, 0)), None);
        assert_eq!(classify_frame(&solid_frame(1280, 720, 220, 220, 220)), None);
        assert_eq!(classify_frame(&solid_frame(1280, 720, 72, 95, 52)), None); // outdoor raid green
        assert_eq!(classify_frame(&solid_frame(1280, 720, 30, 50, 90)), None); // flat blue menu
        assert_eq!(classify_frame(&solid_frame(2308, 289, 25, 30, 36)), None); // dark banner
    }

    #[test]
    fn synthetic_stash_fullframe_classified() {
        let mut f = solid_frame(1600, 900, 22, 23, 25);
        // Paint sparse bright currency text blocks in top-right (x=0.75..0.95, y=0.05..0.11)
        for y in 52..82 {
            for x in 1240..1500 {
                if (x / 12) % 3 == 0 && (y / 8) % 2 == 0 {
                    let idx = ((y * f.width + x) * 4) as usize;
                    f.bgra[idx..idx + 4].copy_from_slice(&[210, 210, 210, 255]);
                }
            }
        }
        assert_eq!(classify_frame(&f), Some(ScreenKind::Stash));
    }

    #[test]
    fn stability_requires_two_consecutive_frames_and_skips_unchanged_hash() {
        let mut st = ScreenStability::new();
        assert_eq!(st.observe(Some(ScreenKind::Trading)), None);
        assert_eq!(st.observe(Some(ScreenKind::Trading)), Some(ScreenKind::Trading));
        assert!(st.should_submit(ScreenKind::Trading, 111));
        st.mark_submitted(ScreenKind::Trading, 111);
        assert!(!st.should_submit(ScreenKind::Trading, 111));
        assert!(st.should_submit(ScreenKind::Trading, 222));

        // Interruption resets streak
        assert_eq!(st.observe(None), None);
        assert_eq!(st.observe(Some(ScreenKind::Trading)), None);
        assert_eq!(st.observe(Some(ScreenKind::Trading)), Some(ScreenKind::Trading));

        // Switching screens resets streak
        assert_eq!(st.observe(Some(ScreenKind::Stash)), None);
        assert_eq!(st.observe(Some(ScreenKind::Stash)), Some(ScreenKind::Stash));
        assert!(st.should_submit(ScreenKind::Stash, 111));
    }

    #[test]
    fn capture_config_defaults_off_and_roundtrips() {
        let dir = std::env::temp_dir().join(format!("eft-hq-cap-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        // Missing file -> disabled
        assert!(!load_capture_config(&dir).enabled);

        // Corrupt file -> disabled
        std::fs::write(capture_config_path(&dir), b"{not json").unwrap();
        assert!(!load_capture_config(&dir).enabled);

        // Save enabled -> persists
        save_capture_config(&dir, &CaptureConfig { enabled: true }).unwrap();
        assert!(load_capture_config(&dir).enabled);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn trading_classifier_matches_real_fixtures_when_present() {
        let fixtures = [
            "tests/capture-fixtures/trader-strip-skier-selected.png",
            "tests/capture-fixtures/trader-strip-peacekeeper-selected.png",
        ];
        for path in fixtures {
            let p = Path::new(path);
            if !p.exists() {
                eprintln!("skipping missing fixture: {}", path);
                continue;
            }
            let frame = load_png_as_bgra(p).expect("decode fixture png");
            assert_eq!(
                classify_frame(&frame),
                Some(ScreenKind::Trading),
                "cropped strip should classify as TRADING: {}",
                path
            );
            let full = embed_strip_in_fullframe(&frame, frame.width, 1440);
            assert_eq!(
                classify_frame(&full),
                Some(ScreenKind::Trading),
                "embedded 1440p fullframe should classify as TRADING: {}",
                path
            );
        }
    }

    #[test]
    fn region_hash_changes_on_rep_digit_change_and_ignores_timer_row() {
        let mut a = solid_frame(2308, 289, 24, 32, 40);
        let mut b = a.clone();
        // Paint identical rep text mark in y=0.80..0.84
        for y in 232..242 {
            for x in 60..90 {
                let idx = ((y * a.width + x) * 4) as usize;
                a.bgra[idx..idx + 4].copy_from_slice(&[220, 220, 220, 255]);
                b.bgra[idx..idx + 4].copy_from_slice(&[220, 220, 220, 255]);
            }
        }
        let ha = region_hash(&a, ScreenKind::Trading);
        assert_eq!(ha, region_hash(&b, ScreenKind::Trading));

        // Modify timer row (y=0.90..0.94) -> hash must stay identical
        for y in 260..272 {
            for x in 50..120 {
                let idx = ((y * b.width + x) * 4) as usize;
                b.bgra[idx..idx + 4].copy_from_slice(&[230, 230, 230, 255]);
            }
        }
        assert_eq!(ha, region_hash(&b, ScreenKind::Trading));

        // Modify rep row digit -> hash must change
        for y in 232..242 {
            for x in 100..130 {
                let idx = ((y * b.width + x) * 4) as usize;
                b.bgra[idx..idx + 4].copy_from_slice(&[220, 220, 220, 255]);
            }
        }
        assert_ne!(ha, region_hash(&b, ScreenKind::Trading));
    }

    #[test]
    fn select_largest_visible_window_ignores_hidden_and_zero_area() {
        assert_eq!(select_largest_window_index(&[]), None);
        assert_eq!(
            select_largest_window_index(&[(false, 2560, 1440), (true, 0, 100), (true, 100, 0)]),
            None
        );
        assert_eq!(
            select_largest_window_index(&[
                (false, 3840, 2160),
                (true, 1280, 720),
                (true, 2560, 1440),
                (true, 640, 480),
            ]),
            Some(2)
        );
    }

    #[test]
    fn raid_gate_log_only_never_suspends_on_non_target_frames() {
        let mut gate = RaidGate::new();
        let mut stability = ScreenStability::new();
        let idle = state::RaidState {
            active: false,
            last_start_ts: None,
            last_end_ts: Some(100),
        };
        assert_eq!(gate.update_from_log(&idle), GateTransition::None);
        assert!(!gate.is_suspended());

        // Accepted TRADING read happens.
        assert_eq!(stability.observe(Some(ScreenKind::Trading)), None);
        assert_eq!(stability.observe(Some(ScreenKind::Trading)), Some(ScreenKind::Trading));
        stability.mark_submitted(ScreenKind::Trading, 111);

        // User leaves TRADING for Skills / Character / main menu (None) and Stash.
        // Capture must NEVER suspend without a log event.
        for _ in 0..10 {
            assert_eq!(gate.update_from_log(&idle), GateTransition::None);
            assert!(!gate.is_suspended());
            assert_eq!(stability.observe(None), None);
        }
        assert_eq!(gate.update_from_log(&idle), GateTransition::None);
        assert!(!gate.is_suspended());
        assert_eq!(stability.observe(Some(ScreenKind::Stash)), None);
        assert_eq!(stability.observe(Some(ScreenKind::Stash)), Some(ScreenKind::Stash));

        // Returning to TRADING produces reads again without any log event.
        assert_eq!(stability.observe(None), None);
        assert_eq!(stability.observe(Some(ScreenKind::Trading)), None);
        assert_eq!(stability.observe(Some(ScreenKind::Trading)), Some(ScreenKind::Trading));
        assert!(stability.should_submit(ScreenKind::Trading, 222));
        assert!(!gate.is_suspended());

        // Primary log trigger: raid.started still suspends until match_over/net.disconnect.
        let active = state::RaidState {
            active: true,
            last_start_ts: Some(200),
            last_end_ts: Some(100),
        };
        assert_eq!(gate.update_from_log(&active), GateTransition::SuspendedLog);
        assert!(gate.is_suspended());
        assert_eq!(gate.update_from_log(&active), GateTransition::None);

        let ended = state::RaidState {
            active: false,
            last_start_ts: Some(200),
            last_end_ts: Some(300),
        };
        assert_eq!(gate.update_from_log(&ended), GateTransition::Resumed);
        assert!(!gate.is_suspended());
    }

    fn fill_rect(f: &mut CapturedFrame, x0: u32, y0: u32, x1: u32, y1: u32, r: u8, g: u8, b: u8) {
        let w = f.width;
        let x1 = x1.min(w);
        let y1 = y1.min(f.height);
        for y in y0.min(f.height)..y1 {
            for x in x0.min(w)..x1 {
                let idx = ((y * w + x) * 4) as usize;
                f.bgra[idx] = b;
                f.bgra[idx + 1] = g;
                f.bgra[idx + 2] = r;
                f.bgra[idx + 3] = 255;
            }
        }
    }

    fn synthetic_tasks_frame(detail: bool, selected_col: usize, title_variant: u8) -> CapturedFrame {
        let (w, h) = (1920u32, 1080u32);
        let mut f = solid_frame(w, h, 20, 26, 34);
        // Top tabs: TRADING inactive, TASKS active, SERVICES inactive
        fill_rect(&mut f, 10, 10, 163, 48, 30, 38, 46);
        fill_rect(&mut f, 182, 10, 316, 48, 155, 162, 168);
        fill_rect(&mut f, 336, 10, 470, 48, 30, 38, 46);
        // Cool slate-blue header bar across middle-right
        fill_rect(&mut f, 499, 10, 1382, 48, 36, 52, 68);
        // 9-trader portrait strip footer band (y=0.14..0.20)
        let col_w = (0.644 * w as f32) / 9.0;
        for i in 0..9 {
            let cx0 = (i as f32 * col_w) as u32 + 4;
            let cx1 = ((i + 1) as f32 * col_w) as u32 - 4;
            fill_rect(&mut f, cx0, 62, cx1, 152, 56, 64, 74);
            if i == selected_col {
                fill_rect(&mut f, cx0, 152, cx1, 212, 195, 192, 175);
            } else {
                fill_rect(&mut f, cx0, 152, cx1, 212, 34, 40, 48);
            }
        }
        // Left task list area (x=0.03..0.44, y=0.20..0.88)
        fill_rect(&mut f, 58, 216, 845, 950, 24, 30, 38);
        for row in 0..6 {
            let ry = 240 + row * 95;
            fill_rect(&mut f, 75, ry, 760, ry + 34, 42, 50, 60);
            fill_rect(&mut f, 90, ry + 10, 360, ry + 24, 175, 180, 186);
        }
        if detail {
            // Calm dark-slate detail card on the right with bright title banner
            fill_rect(&mut f, 864, 216, 1824, 918, 28, 36, 44);
            fill_rect(&mut f, 883, 238, 1690, 367, 68, 78, 90);
            let bar_x1 = if title_variant == 0 { 1320 } else { 1540 };
            fill_rect(&mut f, 910, 280, bar_x1, 322, 225, 228, 232);
        }
        f
    }

    #[test]
    fn classify_synthetic_task_detail_and_tasks_list_without_false_positives() {
        let detail = synthetic_tasks_frame(true, 0, 0);
        let list = synthetic_tasks_frame(false, 0, 0);
        assert_eq!(classify_frame(&detail), Some(ScreenKind::TaskDetail));
        assert_eq!(classify_frame(&list), Some(ScreenKind::TasksList));

        // Ensure Tasks header on a flat featureless screen does NOT classify as TasksList.
        let mut flat_hdr = solid_frame(1920, 1080, 20, 26, 34);
        fill_rect(&mut flat_hdr, 10, 10, 163, 48, 30, 38, 46);
        fill_rect(&mut flat_hdr, 182, 10, 316, 48, 155, 162, 168);
        fill_rect(&mut flat_hdr, 336, 10, 470, 48, 30, 38, 46);
        fill_rect(&mut flat_hdr, 499, 10, 1382, 48, 36, 52, 68);
        assert_eq!(classify_frame(&flat_hdr), None);

        // Ensure TRADING-style active tab does NOT classify as TASKS_*.
        let mut trading_like = synthetic_tasks_frame(true, 0, 0);
        fill_rect(&mut trading_like, 10, 10, 163, 48, 175, 180, 185);
        fill_rect(&mut trading_like, 182, 10, 316, 48, 30, 38, 46);
        assert_ne!(classify_frame(&trading_like), Some(ScreenKind::TaskDetail));
        assert_ne!(classify_frame(&trading_like), Some(ScreenKind::TasksList));

        // Ensure STASH still classifies as STASH.
        let mut stash = solid_frame(1600, 900, 22, 23, 25);
        for y in 52..82 {
            for x in 1240..1500 {
                if (x / 12) % 3 == 0 && (y / 8) % 2 == 0 {
                    let idx = ((y * stash.width + x) * 4) as usize;
                    stash.bgra[idx..idx + 4].copy_from_slice(&[210, 210, 210, 255]);
                }
            }
        }
        assert_eq!(classify_frame(&stash), Some(ScreenKind::Stash));
    }

    #[test]
    fn region_hash_for_tasks_changes_on_title_and_selected_trader_switch() {
        let d_a = synthetic_tasks_frame(true, 0, 0);
        let d_title = synthetic_tasks_frame(true, 0, 1);
        let d_trader = synthetic_tasks_frame(true, 3, 0);
        let h_a = region_hash(&d_a, ScreenKind::TaskDetail);
        assert_eq!(h_a, region_hash(&d_a, ScreenKind::TaskDetail));
        assert_ne!(h_a, region_hash(&d_title, ScreenKind::TaskDetail));
        assert_ne!(h_a, region_hash(&d_trader, ScreenKind::TaskDetail));

        let l_a = synthetic_tasks_frame(false, 0, 0);
        let l_trader = synthetic_tasks_frame(false, 2, 0);
        assert_ne!(
            region_hash(&l_a, ScreenKind::TasksList),
            region_hash(&l_trader, ScreenKind::TasksList)
        );
        assert_ne!(h_a, region_hash(&l_a, ScreenKind::TasksList));
    }

    #[test]
    fn stability_requires_two_consecutive_frames_for_tasks_screens() {
        let mut st = ScreenStability::new();
        assert_eq!(st.observe(Some(ScreenKind::TaskDetail)), None);
        assert_eq!(
            st.observe(Some(ScreenKind::TaskDetail)),
            Some(ScreenKind::TaskDetail)
        );
        assert_eq!(st.observe(Some(ScreenKind::TasksList)), None);
        assert_eq!(
            st.observe(Some(ScreenKind::TasksList)),
            Some(ScreenKind::TasksList)
        );
        // Switching back resets streak
        assert_eq!(st.observe(Some(ScreenKind::TaskDetail)), None);
        assert_eq!(
            st.observe(Some(ScreenKind::TaskDetail)),
            Some(ScreenKind::TaskDetail)
        );
    }

    fn synthetic_hideout_frame(title_variant: u8, level_variant: u8, bg_shade: u8) -> CapturedFrame {
        let (w, h) = (1920u32, 1080u32);
        let mut f = solid_frame(w, h, 16 + bg_shade, 15 + bg_shade, 11 + bg_shade);
        // Dark neutral top chrome bar
        fill_rect(&mut f, 0, 0, w, 58, 22, 20, 15);
        // Bright top-left HIDEOUT hexagon emblem + title anchor (x=0.005..0.12, y=0.01..0.095)
        fill_rect(&mut f, 20, 22, 62, 82, 220, 215, 200);
        fill_rect(&mut f, 76, 40, 195, 66, 215, 210, 195);
        // Dark neutral bottom station-cards strip (y=0.89..0.965)
        fill_rect(&mut f, 0, 960, w, 1044, 24, 22, 18);
        for i in 0..6 {
            let x = 120 + i * 280;
            fill_rect(&mut f, x, 982, x + 110, 1004, 210, 205, 195);
            fill_rect(&mut f, x + 10, 1012, x + 80, 1026, 155, 150, 140);
        }
        // Bottom nav bar: inactive MAIN MENU, bright HIDEOUT, inactive CHARACTER
        fill_rect(&mut f, 10, 1046, 140, 1078, 36, 36, 33);
        fill_rect(&mut f, 154, 1046, 268, 1078, 128, 126, 116);
        fill_rect(&mut f, 786, 1046, 940, 1078, 36, 36, 33);
        // Right-side dark-slate hideout station detail panel (x=952..1898, y=82..928)
        fill_rect(&mut f, 952, 82, 1898, 928, 12, 12, 12);
        fill_rect(&mut f, 953, 83, 1897, 222, 28, 28, 28);
        // 1px neutral-gray outer border (matching real EFT panel border lum=92)
        fill_rect(&mut f, 952, 82, 1899, 83, 92, 92, 92);
        fill_rect(&mut f, 952, 928, 1899, 929, 92, 92, 92);
        fill_rect(&mut f, 952, 82, 953, 929, 92, 92, 92);
        fill_rect(&mut f, 1898, 82, 1899, 929, 92, 92, 92);
        // Red X close button at top-right of panel
        fill_rect(&mut f, 1872, 90, 1888, 106, 120, 32, 32);
        // Bright station title bars inside panel header
        let title_x1 = if title_variant == 0 { 1320 } else { 1520 };
        fill_rect(&mut f, 1072, 124, title_x1, 156, 232, 235, 238);
        // Bright badge numeral inside bottom-right of hexagon icon
        let badge_x1 = if level_variant == 0 { 1036 } else { 1048 };
        fill_rect(&mut f, 1016, 162, badge_x1, 180, 236, 236, 236);
        f
    }

    #[test]
    fn classify_synthetic_hideout_without_false_positives() {
        let hideout = synthetic_hideout_frame(0, 0, 0);
        assert_eq!(classify_frame(&hideout), Some(ScreenKind::Hideout));

        // Solid/dark/empty screens must not classify as Hideout.
        assert_eq!(classify_frame(&solid_frame(1920, 1080, 18, 22, 26)), None);
        assert_eq!(classify_frame(&solid_frame(1920, 1080, 240, 240, 240)), None);

        // Chrome without left station panel must not classify as Hideout.
        let mut bare_chrome = solid_frame(1920, 1080, 40, 38, 34);
        fill_rect(&mut bare_chrome, 0, 0, 1920, 56, 18, 22, 26);
        fill_rect(&mut bare_chrome, 0, 972, 1920, 1080, 16, 20, 24);
        assert_eq!(classify_frame(&bare_chrome), None);

        // Ensure TASK_DETAIL, TASKS_LIST, and STASH remain classified as their own kinds.
        assert_eq!(
            classify_frame(&synthetic_tasks_frame(true, 0, 0)),
            Some(ScreenKind::TaskDetail)
        );
        assert_eq!(
            classify_frame(&synthetic_tasks_frame(false, 0, 0)),
            Some(ScreenKind::TasksList)
        );
        let mut stash = solid_frame(1600, 900, 22, 23, 25);
        for y in 52..82 {
            for x in 1240..1500 {
                if (x / 12) % 3 == 0 && (y / 8) % 2 == 0 {
                    let idx = ((y * stash.width + x) * 4) as usize;
                    stash.bgra[idx..idx + 4].copy_from_slice(&[210, 210, 210, 255]);
                }
            }
        }
        assert_eq!(classify_frame(&stash), Some(ScreenKind::Stash));
    }

    #[test]
    fn region_hash_for_hideout_changes_on_station_or_level_and_ignores_scene() {
        let base = synthetic_hideout_frame(0, 0, 0);
        let scene_changed = synthetic_hideout_frame(0, 0, 35);
        let title_changed = synthetic_hideout_frame(1, 0, 0);
        let level_changed = synthetic_hideout_frame(0, 1, 0);

        let h_base = region_hash(&base, ScreenKind::Hideout);
        assert_eq!(h_base, region_hash(&scene_changed, ScreenKind::Hideout));
        assert_ne!(h_base, region_hash(&title_changed, ScreenKind::Hideout));
        assert_ne!(h_base, region_hash(&level_changed, ScreenKind::Hideout));
    }

    #[test]
    fn hideout_screen_kind_serde_and_label() {
        assert_eq!(ScreenKind::Hideout.as_str(), "HIDEOUT");
        let s = serde_json::to_string(&ScreenKind::Hideout).unwrap();
        assert_eq!(s, "\"HIDEOUT\"");
        let back: ScreenKind = serde_json::from_str(&s).unwrap();
        assert_eq!(back, ScreenKind::Hideout);
    }

    #[test]
    fn latest_slot_probe_never_overwrites_capture_work() {
        let slot = LatestSlot::new();
        let cap = CaptureWorkItem {
            screen: ScreenKind::Trading,
            frame: solid_frame(64, 32, 10, 20, 30),
            region_hash: 99,
            captured_utc: "2026-12-29T07:00:00Z".into(),
        };
        slot.publish(cap);
        slot.publish_probe_if_idle(solid_frame(64, 32, 0, 0, 0), "2026-12-29T07:00:01Z".into());
        match slot.take_blocking() {
            Some(WorkerTask::Capture(item)) => {
                assert_eq!(item.screen, ScreenKind::Trading);
                assert_eq!(item.region_hash, 99);
            }
            _ => panic!("probe overwrote pending capture task"),
        }
        slot.publish_probe_if_idle(solid_frame(64, 32, 0, 0, 0), "2026-12-29T07:00:02Z".into());
        assert!(matches!(slot.take_blocking(), Some(WorkerTask::ProbeHideoutMiss { .. })));
    }

    fn synthetic_hideout_overview_frame(bar_variant: u8) -> CapturedFrame {
        let (w, h) = (1920u32, 1080u32);
        let mut f = solid_frame(w, h, 16, 15, 11);
        // Dark neutral top chrome bar
        fill_rect(&mut f, 0, 0, w, 58, 22, 20, 15);
        // Bright top-left HIDEOUT hexagon emblem + title anchor (x=0.005..0.12, y=0.01..0.095)
        fill_rect(&mut f, 20, 22, 62, 82, 220, 215, 200);
        fill_rect(&mut f, 76, 40, 195, 66, 215, 210, 195);
        // Dark neutral bottom station-cards strip (y=0.89..0.965)
        fill_rect(&mut f, 0, 960, w, 1044, 24, 22, 18);
        let shift = if bar_variant == 0 { 0 } else { 120 };
        for i in 0..6 {
            let x = (120 + i * 280 + shift).min(w - 140);
            fill_rect(&mut f, x, 982, x + 110, 1004, 210, 205, 195);
            fill_rect(&mut f, x + 10, 1012, x + 80, 1026, 155, 150, 140);
        }
        // Bottom nav bar: inactive MAIN MENU, bright HIDEOUT, inactive CHARACTER
        fill_rect(&mut f, 10, 1046, 140, 1078, 36, 36, 33);
        fill_rect(&mut f, 154, 1046, 268, 1078, 128, 126, 116);
        fill_rect(&mut f, 786, 1046, 940, 1078, 36, 36, 33);
        f
    }

    #[test]
    fn synthetic_hideout_overview_classified_and_not_detail() {
        let overview = synthetic_hideout_overview_frame(0);
        assert_eq!(classify_frame(&overview), Some(ScreenKind::Hideout));
        assert!(!is_hideout_detail_frame(&overview));

        let detail = synthetic_hideout_frame(0, 0, 0);
        assert_eq!(classify_frame(&detail), Some(ScreenKind::Hideout));
        assert!(is_hideout_detail_frame(&detail));

        // Overview bottom-bar change updates region_hash so scrolling triggers re-OCR.
        let overview_b = synthetic_hideout_overview_frame(1);
        assert_ne!(
            region_hash(&overview, ScreenKind::Hideout),
            region_hash(&overview_b, ScreenKind::Hideout)
        );
    }

    #[test]
    fn sticky_hideout_holds_through_none_and_single_other_frame() {
        let mut st = ScreenStability::new();
        assert!(!st.is_sticky_hideout());

        // Frame 1: HIDEOUT detected -> sticky engages immediately, not yet submitted.
        assert_eq!(st.observe(Some(ScreenKind::Hideout)), None);
        assert!(st.is_sticky_hideout());
        assert_eq!(st.effective_screen(Some(ScreenKind::Hideout)), Some(ScreenKind::Hideout));

        // Frame 2: bad/None frame -> must NOT drop to none.
        assert_eq!(st.observe(None), None);
        assert!(st.is_sticky_hideout());
        assert_eq!(st.effective_screen(None), Some(ScreenKind::Hideout));

        // Frame 3: HIDEOUT again -> submits immediately (streak preserved across None).
        assert_eq!(st.observe(Some(ScreenKind::Hideout)), Some(ScreenKind::Hideout));
        assert!(st.is_sticky_hideout());

        // Single stray TRADING frame must NOT break sticky HIDEOUT.
        assert_eq!(st.observe(Some(ScreenKind::Trading)), None);
        assert!(st.is_sticky_hideout());
        assert_eq!(st.effective_screen(Some(ScreenKind::Trading)), Some(ScreenKind::Hideout));

        // Returning to None clears stray TRADING candidate while keeping sticky HIDEOUT.
        assert_eq!(st.observe(None), None);
        assert!(st.is_sticky_hideout());
        assert_eq!(st.effective_screen(None), Some(ScreenKind::Hideout));

        // Two consecutive TRADING frames break sticky and transition cleanly.
        assert_eq!(st.observe(Some(ScreenKind::Trading)), None);
        assert!(st.is_sticky_hideout());
        assert_eq!(st.observe(Some(ScreenKind::Trading)), Some(ScreenKind::Trading));
        assert!(!st.is_sticky_hideout());
        assert_eq!(st.effective_screen(Some(ScreenKind::Trading)), Some(ScreenKind::Trading));

        // clear_sticky drops sticky (e.g. EFT loses foreground).
        assert_eq!(st.observe(Some(ScreenKind::Hideout)), None);
        assert!(st.is_sticky_hideout());
        st.clear_sticky();
        assert!(!st.is_sticky_hideout());
        assert_eq!(st.effective_screen(None), None);
    }

    fn synthetic_character_frame(level_variant: u8) -> CapturedFrame {
        let (w, h) = (1920u32, 1080u32);
        let mut f = solid_frame(w, h, 18, 22, 28);
        // Cool slate-blue top tab strip with active OVERALL tab highlight.
        fill_rect(&mut f, 0, 0, (w * 78) / 100, 46, 56, 78, 102);
        fill_rect(&mut f, 10, 6, 190, 40, 160, 174, 188);
        for i in 1..8 {
            let x = i * 180;
            fill_rect(&mut f, x + 20, 14, x + 120, 32, 140, 152, 164);
        }
        // Top-right BACK anchor.
        fill_rect(&mut f, (w * 90) / 100, 0, (w * 99) / 100, 46, 110, 118, 132);
        // Bottom nav bar: highlighted CHARACTER, inactive MAIN MENU / HIDEOUT / TRADERS.
        fill_rect(&mut f, 10, 1046, 140, 1078, 34, 35, 35);
        fill_rect(&mut f, 154, 1046, 268, 1078, 38, 39, 39);
        fill_rect(&mut f, 786, 1046, 940, 1078, 106, 106, 96);
        fill_rect(&mut f, 942, 1046, 1066, 1078, 36, 37, 37);
        // Level marker difference to verify region_hash sensitivity.
        let lx = if level_variant == 0 { 108 } else { 128 };
        fill_rect(&mut f, lx, 82, lx + 42, 128, 235, 238, 242);
        f
    }

    #[test]
    fn synthetic_character_classified_and_region_hash_tracks_level() {
        let ch_a = synthetic_character_frame(0);
        let ch_b = synthetic_character_frame(1);
        assert_eq!(classify_frame(&ch_a), Some(ScreenKind::Character));
        assert_eq!(classify_frame(&ch_b), Some(ScreenKind::Character));
        assert_ne!(
            region_hash(&ch_a, ScreenKind::Character),
            region_hash(&ch_b, ScreenKind::Character)
        );
    }
}
