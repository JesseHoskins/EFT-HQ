//! Screen recognition for EFT TRADING and STASH frames.
//!
//! Pure layout calibration, LL roman-numeral badge matching, rep/wallet parsing,
//! validation, atomic `manual.json` updates, and `capture.log` recording live
//! here so CI runs cleanly on Linux and Windows without screens or fixtures.
//!
//! On Windows, OCR runs in-memory through `Windows.Media.Ocr` (`winrt-crate`)
//! on upscaled, contrast-stretched BGRA `SoftwareBitmap` crops with ZERO disk
//! writes.

use std::collections::HashSet;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::Path;

use crate::capture::{CaptureWorkItem, ScreenKind};
use crate::meta::{self, Meta, QuestCandidate};
use crate::state::{self, CapturedLevel, HideoutStationState, HideoutStationStatus, Manual, TraderState, Wallet};

/// Fixed order of traders in EFT's TRADING strip (left to right).
pub const TRADERS: [&str; 9] = [
    "Prapor",
    "Therapist",
    "Fence",
    "Skier",
    "Peacekeeper",
    "Mechanic",
    "Ragman",
    "Jaeger",
    "Ref",
];

/// Maximum plausible trader reputation value.
pub const MAX_REP: f64 = 10.0;

/// Minimum valid player character level in EFT.
pub const MIN_PLAYER_LEVEL: i64 = 1;

/// Maximum valid player character level in EFT.
pub const MAX_PLAYER_LEVEL: i64 = 79;

/// Top tab labels displayed on the EFT Character screen.
pub const CHARACTER_TABS: [&str; 8] = [
    "OVERALL",
    "GEAR",
    "HEALTH",
    "CUSTOMIZATION",
    "SKILLS",
    "MAP",
    "TASKS",
    "ACHIEVEMENTS",
];

/// Level-only reading extracted from a `CHARACTER` screen (`OVERALL` or `SKILLS`).
///
/// NOTE: No wallet figures exist on any Character tab in the game UI, so wallet
/// parsing is intentionally omitted for `ScreenKind::Character`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CharacterReading {
    pub level: i64,
    pub exp: Option<u64>,
    pub remaining: Option<u64>,
    pub tab: Option<String>,
    pub raw_ocr: String,
}

/// Exact reason string written to capture.log when a changed wallet lacks two-read confirmation.
pub const WALLET_NOT_CONFIRMED_REASON: &str = "wallet not confirmed";

/// Exact reason string written to capture.log when a wallet candidate looks truncated.
pub const WALLET_SUSPECTED_TRUNCATION_REASON: &str = "suspected truncation";

/// Exact reason string written to capture.log when a quest name lacks two-read confirmation.
pub const QUEST_NAME_NOT_CONFIRMED_REASON: &str = "quest name not confirmed";

/// Exact reason string written to capture.log when a hideout level lacks two-read confirmation.
pub const HIDEOUT_LEVEL_NOT_CONFIRMED_REASON: &str = "hideout level not confirmed";

/// Exact reason string written to capture.log when a hideout status lacks two-read confirmation.
pub const HIDEOUT_STATUS_NOT_CONFIRMED_REASON: &str = "hideout status not confirmed";

/// Canonical hideout station statuses parsed from the overview bottom bar.
pub const HIDEOUT_STATUS_LOCKED: &str = "Locked";
pub const HIDEOUT_STATUS_READY_TO_UPGRADE: &str = "Ready to Upgrade";
pub const HIDEOUT_STATUS_BUILT: &str = "built";

/// Minimum valid hideout station level (0 = unconstructed).
pub const MIN_HIDEOUT_LEVEL: i64 = 0;

/// Maximum valid hideout station level (Defective Wall goes up to 6).
pub const MAX_HIDEOUT_LEVEL: i64 = 6;

/// Canonical EFT hideout station display names (27 stations).
pub const HIDEOUT_STATIONS: [&str; 27] = [
    "Air Filtering Unit",
    "Bitcoin Farm",
    "Booze Generator",
    "Christmas Tree",
    "Cultist Circle",
    "Defective Wall",
    "Gear Rack",
    "Generator",
    "Gym",
    "Hall of Fame",
    "Heating",
    "Illumination",
    "Intelligence Center",
    "Lavatory",
    "Library",
    "Medstation",
    "Nutrition Unit",
    "Rest Space",
    "Scav Case",
    "Security",
    "Shooting Range",
    "Solar Power",
    "Stash",
    "Vents",
    "Water Collector",
    "Weapon Rack",
    "Workbench",
];

/// Single parsed hideout station + level reading from a `HIDEOUT` detail panel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HideoutLevelReading {
    pub station: String,
    pub level: i64,
    pub raw_ocr: String,
}

/// Single parsed hideout station + status reading from the overview bottom bar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HideoutStatusReading {
    pub station: String,
    pub status: String,
    pub raw_ocr: String,
}

/// Combined reading from a `HIDEOUT` frame (detail-panel levels and/or overview statuses).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HideoutFrameRead {
    pub levels: Vec<HideoutLevelReading>,
    pub statuses: Vec<HideoutStatusReading>,
    pub raw_ocr: Option<String>,
}

/// Requires two consecutive reads containing the exact same `(station_lower, level)`
/// before any hideout station level is confirmed and persisted, and independently
/// requires two consecutive reads containing the exact same `(station_lower, status)`
/// before any hideout overview status is confirmed and persisted.
///
/// Mirrors `QuestNameConfirmer`'s anti-flicker discipline: a reading that disappears
/// or changes on the next frame drops out of `pending` and must repeat twice in a row.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HideoutLevelConfirmer {
    pending: HashSet<(String, i64)>,
    pending_statuses: HashSet<(String, String)>,
}

impl HideoutLevelConfirmer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Evaluate a batch of hideout detail-panel level readings from one frame.
    /// Returns `(confirmed, unconfirmed)`, replacing `pending` with the keys seen
    /// in the current batch.
    pub fn confirm_batch(
        &mut self,
        readings: &[HideoutLevelReading],
    ) -> (Vec<HideoutLevelReading>, Vec<HideoutLevelReading>) {
        let mut confirmed = Vec::new();
        let mut unconfirmed = Vec::new();
        let mut next_pending = HashSet::new();
        let mut seen = HashSet::new();

        for r in readings {
            let station_key = r.station.trim().to_ascii_lowercase();
            if station_key.is_empty() || !(MIN_HIDEOUT_LEVEL..=MAX_HIDEOUT_LEVEL).contains(&r.level) {
                continue;
            }
            let key = (station_key, r.level);
            if !seen.insert(key.clone()) {
                continue;
            }
            if self.pending.contains(&key) {
                confirmed.push(r.clone());
            } else {
                unconfirmed.push(r.clone());
            }
            next_pending.insert(key);
        }

        self.pending = next_pending;
        (confirmed, unconfirmed)
    }

    /// Evaluate a batch of hideout overview bottom-bar status readings from one frame.
    /// Returns `(confirmed, unconfirmed)`, replacing `pending_statuses` with the keys
    /// seen in the current batch.
    pub fn confirm_status_batch(
        &mut self,
        readings: &[HideoutStatusReading],
    ) -> (Vec<HideoutStatusReading>, Vec<HideoutStatusReading>) {
        let mut confirmed = Vec::new();
        let mut unconfirmed = Vec::new();
        let mut next_pending = HashSet::new();
        let mut seen = HashSet::new();

        for r in readings {
            let station_key = r.station.trim().to_ascii_lowercase();
            let status_key = r.status.trim().to_string();
            if station_key.is_empty() || status_key.is_empty() {
                continue;
            }
            let key = (station_key, status_key);
            if !seen.insert(key.clone()) {
                continue;
            }
            if self.pending_statuses.contains(&key) {
                confirmed.push(r.clone());
            } else {
                unconfirmed.push(r.clone());
            }
            next_pending.insert(key);
        }

        self.pending_statuses = next_pending;
        (confirmed, unconfirmed)
    }
}

/// Maximum characters logged for raw OCR snippets on wallet parse discards.
pub const MAX_LOGGED_OCR_LEN: usize = 200;

/// Single parsed quest title + trader reading from a TASKS_LIST or TASK_DETAIL screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuestNameReading {
    pub name: String,
    pub trader: String,
    pub raw_ocr: String,
    pub screen: ScreenKind,
    /// Objective lines parsed from a TASK_DETAIL screen's body region.
    /// Empty for every other screen; used for repeatable (daily) quests,
    /// whose objectives exist nowhere in the logs or datasets.
    pub objectives: Vec<String>,
}

/// Parsed quest name readings returned from a TASKS_LIST or TASK_DETAIL frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedTasks {
    pub readings: Vec<QuestNameReading>,
    pub raw_ocr: Option<String>,
}

/// Requires two consecutive reads containing the same `(normalized_name, trader_lower)`
/// before any quest name candidate is confirmed and recorded.
///
/// Mirrors `WalletConfirmer`'s anti-flicker discipline: a reading that disappears
/// on the next frame drops out of `pending` and must appear on two consecutive
/// reads again to confirm.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct QuestNameConfirmer {
    pending: HashSet<(String, String)>,
}

impl QuestNameConfirmer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Evaluate a batch of quest readings from one frame.
    /// Returns `(confirmed, unconfirmed)`, updating `pending` to the normalized
    /// keys observed in the current batch.
    pub fn confirm_batch(
        &mut self,
        readings: &[QuestNameReading],
    ) -> (Vec<QuestNameReading>, Vec<QuestNameReading>) {
        let mut confirmed = Vec::new();
        let mut unconfirmed = Vec::new();
        let mut next_pending = HashSet::new();
        let mut seen = HashSet::new();

        for r in readings {
            let norm = state::normalize_quest_name(&r.name);
            let trader_key = r.trader.trim().to_ascii_lowercase();
            if norm.is_empty() || trader_key.is_empty() {
                continue;
            }
            let key = (norm, trader_key);
            if !seen.insert(key.clone()) {
                continue;
            }
            if self.pending.contains(&key) {
                confirmed.push(r.clone());
            } else {
                unconfirmed.push(r.clone());
            }
            next_pending.insert(key);
        }

        self.pending = next_pending;
        (confirmed, unconfirmed)
    }
}

/// Normalize and truncate raw OCR text for safe single-line logging in `capture.log`.
pub fn format_ocr_snippet(raw: &str) -> String {
    let mut collapsed = String::with_capacity(raw.len().min(MAX_LOGGED_OCR_LEN + 8));
    let mut prev_space = true;
    let mut count = 0usize;
    let mut truncated = false;
    for c in raw.trim().chars() {
        let ch = if c.is_control() || c.is_whitespace() {
            ' '
        } else if c == '"' {
            '\''
        } else {
            c
        };
        if ch == ' ' {
            if prev_space {
                continue;
            }
            prev_space = true;
        } else {
            prev_space = false;
        }
        if count >= MAX_LOGGED_OCR_LEN {
            truncated = true;
            break;
        }
        collapsed.push(ch);
        count += 1;
    }
    let trimmed = collapsed.trim_end();
    if truncated {
        format!("{}...", trimmed)
    } else {
        trimmed.to_string()
    }
}

#[derive(Clone, Debug)]
pub struct RecognitionOutcome {
    pub accepted: bool,
    pub updated: bool,
    pub screen: ScreenKind,
    pub captured_utc: String,
    pub standings_captured_utc: Option<String>,
    pub hideout_captured_utc: Option<String>,
    pub wallet: Option<Wallet>,
    pub wallet_unconfirmed: bool,
    pub is_worker_error: bool,
    pub level: Option<i64>,
    pub reason: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TraderReading {
    pub trader: String,
    pub ll: Option<i64>,
    pub rep: Option<f64>,
    pub locked: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ParsedTrading {
    pub traders: Vec<TraderReading>,
    pub wallet: Option<Wallet>,
    pub wallet_raw_ocr: Option<String>,
    pub level: Option<i64>,
    pub reps_count: usize,
    pub lls_count: usize,
}

/// Parsed subset of wallet currencies (`RUB`, `EUR`, `USD`) from an OCR read.
/// Each currency is parsed, validated, confirmed, and persisted independently so
/// a dropped or corrupted group in one currency never blocks another.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PartialWallet {
    pub rub: Option<u64>,
    pub eur: Option<u64>,
    pub usd: Option<u64>,
}

impl PartialWallet {
    pub fn from_wallet(w: &Wallet) -> Self {
        Self {
            rub: Some(w.rub),
            eur: Some(w.eur),
            usd: Some(w.usd),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.rub.is_none() && self.eur.is_none() && self.usd.is_none()
    }

    pub fn present_count(&self) -> usize {
        usize::from(self.rub.is_some())
            + usize::from(self.eur.is_some())
            + usize::from(self.usd.is_some())
    }

    pub fn as_wallet(&self) -> Option<Wallet> {
        match (self.rub, self.eur, self.usd) {
            (Some(rub), Some(eur), Some(usd)) => Some(Wallet {
                rub,
                eur,
                usd,
                captured_utc: None,
            }),
            _ => None,
        }
    }
}

/// Returns `true` when `candidate` equals `confirmed` with one or more trailing
/// 3-digit groups stripped (e.g., `6,960 -> 6`, `5,249,736 -> 5` or `5,249`).
pub fn is_leading_digit_group_prefix(confirmed: u64, candidate: u64) -> bool {
    if candidate == 0 || confirmed <= candidate {
        return false;
    }
    let mut q = confirmed / 1000;
    while q > 0 {
        if q == candidate {
            return true;
        }
        q /= 1000;
    }
    false
}

/// Returns `true` when `candidate` drops by >=90% from `confirmed`
/// (exact integer arithmetic: `candidate * 10 <= confirmed`).
pub fn is_magnitude_drop_90pct(confirmed: u64, candidate: u64) -> bool {
    if confirmed == 0 || candidate >= confirmed {
        return false;
    }
    (candidate as u128) * 10 <= (confirmed as u128)
}

/// Check whether a single currency `candidate` is a suspected OCR truncation
/// relative to its own last confirmed/persisted `confirmed` value.
/// Returns `Some("prefix")` or `Some("magnitude")` when rejected.
pub fn check_currency_truncation(confirmed: u64, candidate: u64) -> Option<&'static str> {
    if is_leading_digit_group_prefix(confirmed, candidate) {
        return Some("prefix");
    }
    if is_magnitude_drop_90pct(confirmed, candidate) {
        return Some("magnitude");
    }
    None
}

/// Check whether any currency in `candidate` is a suspected OCR truncation
/// relative to the last confirmed/persisted `current` wallet.
/// Returns `Some("prefix")` or `Some("magnitude")` when rejected.
pub fn check_wallet_truncation(current: &Wallet, candidate: &Wallet) -> Option<&'static str> {
    for (cur, cand) in [
        (current.rub, candidate.rub),
        (current.eur, candidate.eur),
        (current.usd, candidate.usd),
    ] {
        if let Some(kind) = check_currency_truncation(cur, cand) {
            return Some(kind);
        }
    }
    None
}

/// Independent two-read confirmer for a single currency (`RUB`, `EUR`, or `USD`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct CurrencyConfirmer {
    pending: Option<u64>,
}

impl CurrencyConfirmer {
    fn check(&mut self, current: Option<u64>, candidate: Option<u64>) -> WalletConfirm {
        let Some(val) = candidate else {
            self.pending = None;
            return WalletConfirm::Missing;
        };
        if let Some(cur) = current {
            if cur == val {
                self.pending = None;
                return WalletConfirm::Unchanged;
            }
            if check_currency_truncation(cur, val).is_some() {
                self.pending = None;
                return WalletConfirm::SuspectedTruncation;
            }
        }
        if self.pending == Some(val) {
            self.pending = None;
            WalletConfirm::Confirmed
        } else {
            self.pending = Some(val);
            WalletConfirm::Unconfirmed
        }
    }
}

/// Per-currency confirmation outcomes from a single frame read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WalletConfirmTriple {
    pub rub: WalletConfirm,
    pub eur: WalletConfirm,
    pub usd: WalletConfirm,
}

impl WalletConfirmTriple {
    pub fn any_confirmed(&self) -> bool {
        self.rub == WalletConfirm::Confirmed
            || self.eur == WalletConfirm::Confirmed
            || self.usd == WalletConfirm::Confirmed
    }

    pub fn any_unconfirmed(&self) -> bool {
        self.rub == WalletConfirm::Unconfirmed
            || self.eur == WalletConfirm::Unconfirmed
            || self.usd == WalletConfirm::Unconfirmed
    }

    pub fn any_truncated(&self) -> bool {
        self.rub == WalletConfirm::SuspectedTruncation
            || self.eur == WalletConfirm::SuspectedTruncation
            || self.usd == WalletConfirm::SuspectedTruncation
    }

    pub fn all_missing(&self) -> bool {
        self.rub == WalletConfirm::Missing
            && self.eur == WalletConfirm::Missing
            && self.usd == WalletConfirm::Missing
    }
}

/// Maintains an independent two-read confirmer and truncation guard for each
/// currency (`RUB`, `EUR`, `USD`). One currency's discard or suspected truncation
/// never blocks another currency from confirming and writing.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WalletConfirmer {
    rub: CurrencyConfirmer,
    eur: CurrencyConfirmer,
    usd: CurrencyConfirmer,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WalletConfirm {
    /// Currency was not parsed in this read; clears that currency's pending candidate.
    Missing,
    /// Matches the currently persisted value for that currency; no write needed; clears pending.
    Unchanged,
    /// Suspected OCR truncation (leading digit-group prefix or >=90% drop vs persisted value).
    /// Clears that currency's pending; must never confirm and never be written.
    SuspectedTruncation,
    /// Changed from persisted value and matches previous consecutive accepted read for this currency.
    Confirmed,
    /// Changed from persisted value without two-read agreement for this currency; must not write.
    Unconfirmed,
}

impl WalletConfirmer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Check each currency independently against its own last confirmed value.
    ///
    /// When `current` is `None` (no persisted wallet yet), we cannot store a
    /// partial wallet with fabricated `0`s; any currency that confirms before
    /// all three have confirmed keeps its value armed in `pending` until all
    /// three are confirmed together on a read.
    pub fn check_partial(
        &mut self,
        current: Option<&Wallet>,
        candidate: Option<&PartialWallet>,
    ) -> WalletConfirmTriple {
        let cand = candidate.copied().unwrap_or_default();
        let rub = self.rub.check(current.map(|w| w.rub), cand.rub);
        let eur = self.eur.check(current.map(|w| w.eur), cand.eur);
        let usd = self.usd.check(current.map(|w| w.usd), cand.usd);

        if current.is_none() {
            let all_confirmed = rub == WalletConfirm::Confirmed
                && eur == WalletConfirm::Confirmed
                && usd == WalletConfirm::Confirmed;
            if !all_confirmed {
                if rub == WalletConfirm::Confirmed {
                    self.rub.pending = cand.rub;
                }
                if eur == WalletConfirm::Confirmed {
                    self.eur.pending = cand.eur;
                }
                if usd == WalletConfirm::Confirmed {
                    self.usd.pending = cand.usd;
                }
            }
        }

        WalletConfirmTriple { rub, eur, usd }
    }

    /// Aggregate check over a complete triple (retained for compatibility).
    pub fn check(&mut self, current: Option<&Wallet>, candidate: Option<&Wallet>) -> WalletConfirm {
        let partial = candidate.map(PartialWallet::from_wallet);
        let t = self.check_partial(current, partial.as_ref());
        if t.all_missing() {
            WalletConfirm::Missing
        } else if t.any_confirmed() {
            WalletConfirm::Confirmed
        } else if t.any_truncated() {
            WalletConfirm::SuspectedTruncation
        } else if t.any_unconfirmed() {
            WalletConfirm::Unconfirmed
        } else {
            WalletConfirm::Unchanged
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StandingConfirm {
    /// Nothing read for this trader/level in this frame; clears any pending candidate.
    Missing,
    /// Matches the persisted value; no write needed; clears pending.
    Unchanged,
    /// Changed from the persisted value and matches the previous consecutive read.
    Confirmed,
    /// Changed from the persisted value without two-read agreement; must not write.
    Unconfirmed,
}

/// Two-read confirmer for trader standings and character level, mirroring
/// `WalletConfirmer`. Before this existed, standings/level were written on a
/// SINGLE read while wallet, quest names, and hideout levels all required two
/// agreeing reads — one OCR flicker (0.80 vs 0.90) could land in `manual.json`
/// and skew Need Rep math. Only CHANGED values need confirmation; a read that
/// matches the persisted value is `Unchanged` and never blocked.
#[derive(Clone, Debug, Default)]
pub struct StandingsConfirmer {
    pending: std::collections::HashMap<String, (Option<f64>, Option<i64>)>,
    pending_level: Option<i64>,
}

impl StandingsConfirmer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn check_trader(
        &mut self,
        current: Option<&TraderState>,
        reading: &TraderReading,
    ) -> StandingConfirm {
        let key = reading.trader.to_ascii_lowercase();
        if reading.rep.is_none() && reading.ll.is_none() {
            self.pending.remove(&key);
            return StandingConfirm::Missing;
        }
        let cur_rep = current.and_then(|c| c.rep);
        let cur_ll = current.and_then(|c| c.ll);
        let changed = (reading.rep.is_some() && !rep_eq(reading.rep, cur_rep))
            || (reading.ll.is_some() && reading.ll != cur_ll);
        if !changed {
            self.pending.remove(&key);
            return StandingConfirm::Unchanged;
        }
        let cand = (reading.rep, reading.ll);
        if self.pending.get(&key) == Some(&cand) {
            self.pending.remove(&key);
            return StandingConfirm::Confirmed;
        }
        self.pending.insert(key, cand);
        StandingConfirm::Unconfirmed
    }

    pub fn check_level(&mut self, current: Option<i64>, level: Option<i64>) -> StandingConfirm {
        let Some(lv) = level else {
            self.pending_level = None;
            return StandingConfirm::Missing;
        };
        if current == Some(lv) {
            self.pending_level = None;
            return StandingConfirm::Unchanged;
        }
        if self.pending_level == Some(lv) {
            self.pending_level = None;
            return StandingConfirm::Confirmed;
        }
        self.pending_level = Some(lv);
        StandingConfirm::Unconfirmed
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StripLayout {
    pub strip_y0: u32,
    pub scale: f32,
    pub card_stride: f32,
    pub card_x0: f32,
    pub badge_dy: f32,
    pub badge_size: f32,
}

/// Active OCR backend identifier reported in `/api/capture`.
pub fn ocr_backend_name() -> &'static str {
    #[cfg(windows)]
    {
        "winrt-crate"
    }
    #[cfg(not(windows))]
    {
        "none"
    }
}

// ---------- Pixel helpers (pure, cross-platform) ----------

#[inline]
fn px_luma(bgra: &[u8], width: u32, x: u32, y: u32) -> u8 {
    let idx = ((y as usize) * (width as usize) + (x as usize)) * 4;
    let b = bgra[idx] as u32;
    let g = bgra[idx + 1] as u32;
    let r = bgra[idx + 2] as u32;
    // Fast perceptual luma (BT.601 integer approximation).
    ((r * 77 + g * 150 + b * 29) >> 8) as u8
}

#[inline]
fn is_neutral_bright(bgra: &[u8], width: u32, x: u32, y: u32, min_c: u8, max_sat: u8) -> bool {
    let idx = ((y as usize) * (width as usize) + (x as usize)) * 4;
    let b = bgra[idx];
    let g = bgra[idx + 1];
    let r = bgra[idx + 2];
    let mx = r.max(g).max(b);
    let mn = r.min(g).min(b);
    mn >= min_c && (mx - mn) <= max_sat
}

/// Extract grayscale luma crop clamped to image bounds.
fn extract_luma_crop(bgra: &[u8], width: u32, height: u32, rect: Rect) -> (Vec<u8>, usize, usize) {
    let x0 = rect.x.min(width);
    let y0 = rect.y.min(height);
    let x1 = rect.x.saturating_add(rect.w).min(width);
    let y1 = rect.y.saturating_add(rect.h).min(height);
    let cw = x1.saturating_sub(x0) as usize;
    let ch = y1.saturating_sub(y0) as usize;
    let mut out = Vec::with_capacity(cw * ch);
    for y in y0..y1 {
        for x in x0..x1 {
            out.push(px_luma(bgra, width, x, y));
        }
    }
    (out, cw, ch)
}

/// Prepare a cropped UI text region for WinRT OCR:
/// auto-detects polarity (bright-on-dark vs dark-on-light selected card),
/// contrast-stretches to dark-on-white, upscales with bilinear filtering,
/// and pads with a white border.
pub fn preprocess_crop_for_ocr(
    bgra: &[u8],
    width: u32,
    height: u32,
    rect: Rect,
    scale: usize,
    pad: usize,
    contrast_low: u8,
    contrast_high: u8,
) -> (Vec<u8>, u32, u32) {
    let (luma, cw, ch) = extract_luma_crop(bgra, width, height, rect);
    if cw == 0 || ch == 0 {
        return (Vec::new(), 0, 0);
    }
    // Determine background polarity from median pixel luminance.
    let mut sorted = luma.clone();
    sorted.sort_unstable();
    let median = sorted[sorted.len() / 2];
    let light_bg = median >= 115;

    let (eff_lo, eff_hi) = if light_bg {
        // Selected card: dark ink (~25) on light-gray bg (~180..200).
        (25.0, 165.0)
    } else {
        // Unselected card / wallet: bright ink on dark slate bg.
        (contrast_low as f32, contrast_high as f32)
    };
    let span = (eff_hi - eff_lo).max(1.0);

    let scale = scale.max(1);
    let sw = cw * scale;
    let sh = ch * scale;
    let ow = sw + pad * 2;
    let oh = sh + pad * 2;
    let mut out = vec![255u8; ow * oh * 4];

    let sample = |fx: f32, fy: f32| -> f32 {
        let x0 = fx.floor().clamp(0.0, (cw - 1) as f32) as usize;
        let y0 = fy.floor().clamp(0.0, (ch - 1) as f32) as usize;
        let x1 = (x0 + 1).min(cw - 1);
        let y1 = (y0 + 1).min(ch - 1);
        let tx = (fx - x0 as f32).clamp(0.0, 1.0);
        let ty = (fy - y0 as f32).clamp(0.0, 1.0);
        let p00 = luma[y0 * cw + x0] as f32;
        let p10 = luma[y0 * cw + x1] as f32;
        let p01 = luma[y1 * cw + x0] as f32;
        let p11 = luma[y1 * cw + x1] as f32;
        let top = p00 + (p10 - p00) * tx;
        let bot = p01 + (p11 - p01) * tx;
        top + (bot - top) * ty
    };

    for dy in 0..sh {
        let fy = if sh > 1 {
            (dy as f32) * ((ch - 1) as f32) / ((sh - 1) as f32)
        } else {
            0.0
        };
        for dx in 0..sw {
            let fx = if sw > 1 {
                (dx as f32) * ((cw - 1) as f32) / ((sw - 1) as f32)
            } else {
                0.0
            };
            let v = sample(fx, fy);
            let norm = ((v - eff_lo) / span).clamp(0.0, 1.0);
            let ink = if light_bg {
                (norm * 255.0).round() as u8
            } else {
                ((1.0 - norm) * 255.0).round() as u8
            };
            let oidx = ((dy + pad) * ow + (dx + pad)) * 4;
            out[oidx] = ink;
            out[oidx + 1] = ink;
            out[oidx + 2] = ink;
            out[oidx + 3] = 255;
        }
    }
    (out, ow as u32, oh as u32)
}

// ---------- TRADING strip layout calibration ----------

/// Locate the horizontal bright divider separating top tabs (`TRADING/TASKS/SERVICES`)
/// from the trader portrait strip, and robustly calibrate card stride & UI scale.
///
/// Works on both full frames (1080p, 1440p, 4K, ultrawide) and cropped strip PNGs.
pub fn detect_strip_layout(width: u32, height: u32, bgra: &[u8]) -> Option<StripLayout> {
    if width < 600 || height < 120 {
        return None;
    }
    let expected = (width as usize).checked_mul(height as usize)?.checked_mul(4)?;
    if bgra.len() < expected {
        return None;
    }

    let is_cropped_strip = (width as u64) > (height as u64) * 4;
    let search_y_max = if is_cropped_strip {
        (height * 40 / 100).min(height.saturating_sub(100))
    } else {
        (height * 18 / 100).min(height.saturating_sub(100))
    };

    let x_start = width * 3 / 100;
    let x_end = width * 55 / 100;
    let step = ((x_end - x_start) / 100).max(1);

    let mut strip_y0 = None;
    for y in 0..search_y_max {
        let mut bright = 0u32;
        let mut total = 0u32;
        let mut x = x_start;
        while x < x_end {
            if px_luma(bgra, width, x, y) >= 135 {
                bright += 1;
            }
            total += 1;
            x += step;
        }
        if total > 0 && bright * 2 >= total {
            strip_y0 = Some(y);
            break;
        }
    }
    let strip_y0 = strip_y0?;

    // Rough initial scale estimate:
    // - On cropped strips (e.g. 2308x289, 2306x286), strip_h ~ 230px (badge ~ 27px, stride ~ 166.67px).
    // - On full frames, EFT UI scales vertically (1440p -> ~230px strip, 1080p -> ~172px).
    let rough_scale = if is_cropped_strip {
        ((height - strip_y0) as f32 / 230.0).clamp(0.4, 3.0)
    } else {
        (height as f32 / 1440.0).clamp(0.4, 3.0)
    };

    // Detect the crisp dark vertical separator gaps between trader cards
    // (works across portraits, ignores yellow selection highlight, and never
    // gets confused by bright white portrait backgrounds!).
    let gap_y0 = (strip_y0 as f32 + 12.0 * rough_scale).round() as u32;
    let gap_y1 = (strip_y0 as f32 + 145.0 * rough_scale).round().min(height as f32) as u32;
    let scan_x_max = (width as f32 * 0.72).round().min(width as f32) as u32;
    let mut col_avg = vec![255.0f32; scan_x_max as usize];
    if gap_y1 > gap_y0 {
        let ys_step = ((gap_y1 - gap_y0) / 30).max(1);
        for x in 0..scan_x_max {
            let mut sum = 0u32;
            let mut cnt = 0u32;
            let mut y = gap_y0;
            while y < gap_y1 {
                sum += px_luma(bgra, width, x, y) as u32;
                cnt += 1;
                y += ys_step;
            }
            col_avg[x as usize] = sum as f32 / cnt.max(1) as f32;
        }
    }

    // Refine card_stride and card_x0 via dark-gap periodicity scoring around rough_scale.
    // On a real EFT strip, column gaps sit every `stride` pixels right before each card left edge:
    // card_i left edge = x0 + i * stride, gap center = card_i left edge - 3 * scale.
    // Score against the exact badge_x position by measuring local contrast drop at gap centers.
    let mut best_score = f32::MIN;
    let mut best_stride = 166.67 * rough_scale;
    let mut best_x0 = 15.0 * rough_scale;

    let stride_min = 166.67 * (rough_scale * 0.85);
    let stride_max = 166.67 * (rough_scale * 1.15);
    let mut stride_cand = stride_min;
    while stride_cand <= stride_max {
        let sc = stride_cand / 166.67;
        let x0_min = (8.0 * sc).round().max(0.0) as i32;
        let x0_max = (24.0 * sc).round().min(scan_x_max as f32 * 0.08) as i32;
        for x0_i in x0_min..=x0_max {
            let mut score = 0.0f32;
            for i in 0..9 {
                let gx = (x0_i as f32 + i as f32 * stride_cand - 3.5 * sc).round() as i32;
                let lx = (x0_i as f32 + i as f32 * stride_cand + 3.0 * sc).round() as i32;
                if gx >= 0 && (lx as u32) < scan_x_max {
                    // Reward dark gap right before a brighter card left edge!
                    score += col_avg[lx as usize] - col_avg[gx as usize];
                }
            }
            if score > best_score {
                best_score = score;
                best_stride = stride_cand;
                best_x0 = x0_i as f32;
            }
        }
        stride_cand += 0.25;
    }

    let scale = (best_stride / 166.67).clamp(0.4, 3.0);
    let badge_dy = 13.0 * scale;
    let badge_size = 27.0 * scale;

    // Refine card_x0 and badge_dy using the neutral bright square of Card 0 (and others that match tight size).
    let mut xs_off = Vec::new();
    let mut dys = Vec::new();
    let mut szs = Vec::new();
    for i in 0..9 {
        let cx = best_x0 + i as f32 * best_stride;
        let search = Rect {
            x: (cx - 4.0 * scale).round().max(0.0) as u32,
            y: (strip_y0 as f32 + 7.0 * scale).round().max(0.0) as u32,
            w: (36.0 * scale).round().max(12.0) as u32,
            h: (38.0 * scale).round().max(12.0) as u32,
        };
        if let Some(b) = find_badge_square(bgra, width, height, search) {
            let min_s = (22.0 * scale).round() as u32;
            let max_s = (31.0 * scale).round() as u32;
            if b.w >= min_s && b.w <= max_s && b.h >= min_s && b.h <= max_s {
                xs_off.push((i, b.x as f32));
                dys.push(b.y.saturating_sub(strip_y0) as f32);
                szs.push((b.w + b.h) as f32 * 0.5);
            }
        }
    }

    if xs_off.len() >= 3 {
        let n = xs_off.len() as f32;
        let mut sx = 0.0f32;
        let mut sy = 0.0f32;
        let mut sxx = 0.0f32;
        let mut sxy = 0.0f32;
        for &(i, fx) in &xs_off {
            let fi = i as f32;
            sx += fi;
            sy += fx;
            sxx += fi * fi;
            sxy += fi * fx;
        }
        let denom = n * sxx - sx * sx;
        if denom.abs() > 1e-3 {
            let fit_stride = (n * sxy - sx * sy) / denom;
            let fit_x0 = (sy - fit_stride * sx) / n;
            // Only adopt fit if consistent with the gap-detected stride.
            if (fit_stride - best_stride).abs() <= 6.0 * scale {
                best_stride = fit_stride;
                best_x0 = fit_x0;
            }
        }
        dys.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        szs.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let final_scale = (best_stride / 166.67).clamp(0.4, 3.0);
        return Some(StripLayout {
            strip_y0,
            scale: final_scale,
            card_stride: best_stride,
            card_x0: best_x0,
            badge_dy: dys[dys.len() / 2],
            badge_size: szs[szs.len() / 2],
        });
    }

    Some(StripLayout {
        strip_y0,
        scale,
        card_stride: best_stride,
        card_x0: best_x0,
        badge_dy,
        badge_size,
    })
}

/// Find the tight bounding box of the neutral bright gray LL square badge inside `search`.
fn find_badge_square(bgra: &[u8], width: u32, height: u32, search: Rect) -> Option<Rect> {
    let x0 = search.x.min(width);
    let y0 = search.y.min(height);
    let x1 = search.x.saturating_add(search.w).min(width);
    let y1 = search.y.saturating_add(search.h).min(height);
    let sw = x1.saturating_sub(x0) as usize;
    let sh = y1.saturating_sub(y0) as usize;
    if sw < 12 || sh < 12 {
        return None;
    }

    // Build bright badge mask (excludes dark yellow/orange selection border,
    // allows the cool cyan tint across the right side of EFT's tab bar!).
    let mut mask = vec![false; sw * sh];
    for dy in 0..sh {
        for dx in 0..sw {
            if is_neutral_bright(bgra, width, x0 + dx as u32, y0 + dy as u32, 165, 36) {
                mask[dy * sw + dx] = true;
            }
        }
    }

    // Find rows/cols with dense neutral-bright coverage to isolate the badge square
    // cleanly away from any thin 1-2px border lines.
    let mut col_cnt = vec![0usize; sw];
    let mut row_cnt = vec![0usize; sh];
    for dy in 0..sh {
        for dx in 0..sw {
            if mask[dy * sw + dx] {
                col_cnt[dx] += 1;
                row_cnt[dy] += 1;
            }
        }
    }

    let min_col = (sh / 3).max(8);
    let min_row = (sw / 4).max(8);
    let c_first = col_cnt.iter().position(|&c| c >= min_col)?;
    let c_last = col_cnt.iter().rposition(|&c| c >= min_col)?;
    let r_first = row_cnt.iter().position(|&c| c >= min_row)?;
    let r_last = row_cnt.iter().rposition(|&c| c >= min_row)?;

    let bw = (c_last + 1).saturating_sub(c_first) as u32;
    let bh = (r_last + 1).saturating_sub(r_first) as u32;
    if bw < 10 || bh < 10 {
        return None;
    }
    Some(Rect {
        x: x0 + c_first as u32,
        y: y0 + r_first as u32,
        w: bw,
        h: bh,
    })
}

/// Identify the currently selected trader card from the bright cream/yellow
/// footer highlight across the 9 trader columns of an EFT trader strip.
///
/// Returns `None` when contrast is too low (`max_col - min_col < 45.0`) or when
/// more than one column is similarly bright (ambiguous).
pub fn detect_selected_trader_from_strip(
    bgra: &[u8],
    width: u32,
    height: u32,
    layout: &StripLayout,
) -> Option<&'static str> {
    if width == 0 || height == 0 {
        return None;
    }
    let expected = (width as usize).checked_mul(height as usize)?.checked_mul(4)?;
    if bgra.len() < expected {
        return None;
    }
    let s = layout.scale;
    let fy0 = (layout.strip_y0 as f32 + 166.0 * s).round().max(0.0) as u32;
    let fy1 = (layout.strip_y0 as f32 + 210.0 * s)
        .round()
        .max((fy0 + 1) as f32)
        .min(height as f32) as u32;
    if fy0 >= height || fy1 <= fy0 {
        return None;
    }

    let mut col_lums = [0.0f32; 9];
    for i in 0..9 {
        let card_x = layout.card_x0 + i as f32 * layout.card_stride;
        let x0 = (card_x + 12.0 * s).round().max(0.0).min(width as f32) as u32;
        let x1 = (card_x + 144.0 * s).round().max(x0 as f32).min(width as f32) as u32;
        if x1 <= x0 {
            return None;
        }
        let step_x = ((x1 - x0) / 16).max(1);
        let step_y = ((fy1 - fy0) / 8).max(1);
        let mut sum = 0u64;
        let mut cnt = 0u64;
        let mut y = fy0;
        while y < fy1 {
            let mut x = x0;
            while x < x1 {
                sum += px_luma(bgra, width, x, y) as u64;
                cnt += 1;
                x += step_x;
            }
            y += step_y;
        }
        col_lums[i] = if cnt > 0 { sum as f32 / cnt as f32 } else { 0.0 };
    }

    let mut best_idx = 0usize;
    let mut max_col = f32::NEG_INFINITY;
    let mut second_col = f32::NEG_INFINITY;
    let mut min_col = f32::INFINITY;
    for (i, &lum) in col_lums.iter().enumerate() {
        if lum > max_col {
            second_col = max_col;
            max_col = lum;
            best_idx = i;
        } else if lum > second_col {
            second_col = lum;
        }
        if lum < min_col {
            min_col = lum;
        }
    }

    if (max_col - min_col) >= 45.0 && max_col >= 85.0 && (max_col - second_col) >= 25.0 {
        Some(TRADERS[best_idx])
    } else {
        None
    }
}

/// Detect whether the trader rep row contains the centered padlock icon (locked trader, e.g. Ref).
pub fn is_rep_row_padlock(bgra: &[u8], width: u32, height: u32, card_x: f32, layout: &StripLayout) -> bool {
    let s = layout.scale;
    // Card width is ~156*s; padlock is horizontally centered inside the card.
    let rx = (card_x + 42.0 * s).round().max(0.0) as u32;
    let ry = (layout.strip_y0 as f32 + 166.0 * s).round().max(0.0) as u32;
    let rw = (72.0 * s).round().max(1.0) as u32;
    let rh = (44.0 * s).round().max(1.0) as u32;
    let rect = Rect { x: rx, y: ry, w: rw, h: rh };
    let (luma, cw, ch) = extract_luma_crop(bgra, width, height, rect);
    if cw < 12 || ch < 12 {
        return false;
    }
    // Selected trader card has a bright light-gray footer (median > 110); never a padlock!
    let mut sorted = luma.clone();
    sorted.sort_unstable();
    if sorted[sorted.len() / 2] >= 100 {
        return false;
    }
    // Padlock sits centered horizontally and spans > 18px vertically as a dense bright block.
    let mut row_bright = 0usize;
    let mut bright_total = 0usize;
    let mut min_x = cw;
    let mut max_x = 0usize;
    let mut min_y = ch;
    let mut max_y = 0usize;
    for y in 0..ch {
        let mut r = 0usize;
        for x in 0..cw {
            if luma[y * cw + x] >= 135 {
                r += 1;
                bright_total += 1;
                min_x = min_x.min(x);
                max_x = max_x.max(x);
                min_y = min_y.min(y);
                max_y = max_y.max(y);
            }
        }
        if r >= (cw / 6).max(3) {
            row_bright += 1;
        }
    }
    if bright_total == 0 || max_y <= min_y || max_x <= min_x {
        return false;
    }
    let bh = max_y - min_y + 1;
    let bw = max_x - min_x + 1;
    let area = bw * bh;
    let fill = bright_total as f32 / area as f32;
    let center_x = (min_x + max_x) as f32 * 0.5;
    let expected_center = cw as f32 * 0.5;
    let centered = (center_x - expected_center).abs() <= cw as f32 * 0.30;
    // On an unlocked card, rep digits sit on one ~12px-tall line (bh <= 16*s).
    // The padlock is tall (bh >= 19*s) and dense (fill >= 0.34).
    centered && bh as f32 >= 19.0 * s && row_bright as f32 >= 12.0 * s && fill >= 0.34
}

// ---------- LL badge Roman numeral classifier (pure) ----------

/// Classify a trader Loyalty Level badge (I, II, III, IV) from its grayscale interior.
///
/// Uses dark-ink vertical stroke segmentation combined with V-shape/template scoring.
/// Returns `None` whenever the badge is noisy or ambiguous — never guesses an LL!
pub fn classify_ll_badge_luma(luma: &[u8], w: usize, h: usize) -> Option<i64> {
    if w < 12 || h < 12 || luma.len() < w * h {
        return None;
    }

    // Estimate background luminance from the upper half (avoiding bottom-right corner shadow).
    let mut bg_samples: Vec<u8> = Vec::with_capacity(w * h);
    for y in 1..(h.saturating_sub(2)) {
        for x in 1..(w.saturating_sub(2)) {
            if x + y < (w + h) * 70 / 100 {
                bg_samples.push(luma[y * w + x]);
            }
        }
    }
    if bg_samples.len() < 16 {
        return None;
    }
    bg_samples.sort_unstable();
    let bg = bg_samples[bg_samples.len() * 3 / 4] as f32;
    if bg < 140.0 {
        return None; // Not a valid light-gray LL badge.
    }

    // Threshold dark serif ink strictly inside the badge (ignoring 2px border & bottom-right corner triangle).
    let thresh = (bg * 0.62).min(135.0) as u8;
    let mut ink = vec![false; w * h];
    let mut min_x = w;
    let mut max_x = 0usize;
    let mut min_y = h;
    let mut max_y = 0usize;
    let mut count = 0usize;
    let diag_cut = (w + h) * 76 / 100;
    for y in 2..(h.saturating_sub(2)) {
        for x in 2..(w.saturating_sub(2)) {
            if x + y >= diag_cut {
                continue;
            }
            if luma[y * w + x] <= thresh {
                ink[y * w + x] = true;
                min_x = min_x.min(x);
                max_x = max_x.max(x);
                min_y = min_y.min(y);
                max_y = max_y.max(y);
                count += 1;
            }
        }
    }

    if count < 6 || max_y <= min_y || max_x < min_x {
        return None;
    }
    let gh = max_y - min_y + 1;
    let gw = max_x - min_x + 1;
    if gh < (h / 3).max(6) {
        return None;
    }

    // Vertical-stroke projection across the middle rows (ignoring top/bottom serifs!).
    let mid_y0 = min_y + (gh as f32 * 0.22).round() as usize;
    let mid_y1 = (min_y + (gh as f32 * 0.78).round() as usize).max(mid_y0 + 1).min(max_y + 1);
    let mid_h = mid_y1 - mid_y0;
    let mut col_mid = vec![0usize; gw];
    for x in 0..gw {
        for y in mid_y0..mid_y1 {
            if ink[y * w + (min_x + x)] {
                col_mid[x] += 1;
            }
        }
    }

    // Segment contiguous horizontal ink runs in the stem band.
    let stem_thresh = (mid_h as f32 * 0.35).ceil() as usize;
    let mut runs: Vec<(usize, usize)> = Vec::new();
    let mut x = 0;
    while x < gw {
        if col_mid[x] >= stem_thresh {
            let s = x;
            while x < gw && col_mid[x] >= stem_thresh {
                x += 1;
            }
            runs.push((s, x));
        } else {
            x += 1;
        }
    }

    // Also measure upper-vs-lower ink width ratio on the rightmost region to detect 'V' in "IV".
    let top_y0 = min_y + (gh as f32 * 0.20).round() as usize;
    let top_y1 = (min_y + (gh as f32 * 0.45).round() as usize).max(top_y0 + 1).min(max_y + 1);
    let bot_y0 = min_y + (gh as f32 * 0.65).round() as usize;
    let bot_y1 = (min_y + (gh as f32 * 0.88).round() as usize).max(bot_y0 + 1).min(max_y + 1);

    let span_in_band = |x_start: usize, y0: usize, y1: usize| -> Option<(usize, usize)> {
        let mut lo = None;
        let mut hi = 0usize;
        for xx in x_start..gw {
            let hit = (y0..y1).any(|yy| ink[yy * w + (min_x + xx)]);
            if hit {
                if lo.is_none() {
                    lo = Some(xx);
                }
                hi = xx;
            }
        }
        lo.map(|l| (l, hi))
    };

    // Match against normalized 16x16 serif templates as secondary confirmation.
    let mut norm = [false; 16 * 16];
    for ny in 0..16 {
        let sy = min_y + (ny * gh) / 16;
        for nx in 0..16 {
            let sx = min_x + (nx * gw) / 16;
            norm[ny * 16 + nx] = ink[sy * w + sx];
        }
    }
    let iou_i = template_iou(&norm, &TEMPLATE_I);
    let iou_ii = template_iou(&norm, &TEMPLATE_II);
    let iou_iii = template_iou(&norm, &TEMPLATE_III);
    let iou_iv = template_iou(&norm, &TEMPLATE_IV);

    let aspect = gw as f32 / gh as f32;

    match runs.len() {
        1 => {
            // Single vertical stem -> 'I' (allow square serif glyph, strong match to I).
            if aspect <= 1.05 && iou_i >= 0.30 {
                Some(1)
            } else {
                None
            }
        }
        2 => {
            // Either 'II' (two parallel stems) or 'IV' (narrow stem + slanted V).
            let right_start = runs[1].0;
            let top_span = span_in_band(right_start, top_y0, top_y1);
            let bot_span = span_in_band(right_start, bot_y0, bot_y1);
            let is_v_shape = match (top_span, bot_span) {
                (Some((tl, tr)), Some((bl, br))) => {
                    let tw = (tr + 1).saturating_sub(tl);
                    let bw = (br + 1).saturating_sub(bl);
                    // A serif 'V' is clearly wider at the top than at the vertex.
                    tw >= bw + (gw as f32 * 0.14).ceil() as usize && tw >= (gw as f32 * 0.35).ceil() as usize
                }
                _ => false,
            };
            if is_v_shape && iou_iv >= iou_ii {
                Some(4)
            } else if !is_v_shape && iou_ii >= 0.25 && aspect <= 1.25 {
                Some(2)
            } else if iou_iv > iou_ii + 0.12 {
                Some(4)
            } else if iou_ii > iou_iv + 0.12 {
                Some(2)
            } else {
                None
            }
        }
        3 => {
            // Either 'III' (three parallel stems) or 'IV' (stem + two arms of V separated in mid band).
            let right_start = runs[1].0;
            let top_span = span_in_band(right_start, top_y0, top_y1);
            let bot_span = span_in_band(right_start, bot_y0, bot_y1);
            let is_v_shape = match (top_span, bot_span) {
                (Some((tl, tr)), Some((bl, br))) => {
                    let tw = (tr + 1).saturating_sub(tl);
                    let bw = (br + 1).saturating_sub(bl);
                    tw >= bw + (gw as f32 * 0.16).ceil() as usize
                }
                _ => false,
            };
            if is_v_shape && iou_iv >= iou_iii + 0.04 {
                Some(4)
            } else if !is_v_shape && iou_iii >= 0.24 {
                Some(3)
            } else if iou_iv > iou_iii + 0.10 {
                Some(4)
            } else {
                None
            }
        }
        _ => None,
    }
}

fn template_iou(a: &[bool; 256], b: &[u8; 256]) -> f32 {
    let mut inter = 0u32;
    let mut union = 0u32;
    for i in 0..256 {
        let av = a[i];
        let bv = b[i] != 0;
        if av && bv {
            inter += 1;
        }
        if av || bv {
            union += 1;
        }
    }
    if union == 0 {
        0.0
    } else {
        inter as f32 / union as f32
    }
}

// Compact 16x16 serif Roman-numeral templates (normalized to glyph bbox).
#[rustfmt::skip]
const TEMPLATE_I: [u8; 256] = [
    1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,
    0,0,0,0,0,1,1,1,1,1,1,0,0,0,0,0,
    0,0,0,0,0,0,1,1,1,1,0,0,0,0,0,0,
    0,0,0,0,0,0,1,1,1,1,0,0,0,0,0,0,
    0,0,0,0,0,0,1,1,1,1,0,0,0,0,0,0,
    0,0,0,0,0,0,1,1,1,1,0,0,0,0,0,0,
    0,0,0,0,0,0,1,1,1,1,0,0,0,0,0,0,
    0,0,0,0,0,0,1,1,1,1,0,0,0,0,0,0,
    0,0,0,0,0,0,1,1,1,1,0,0,0,0,0,0,
    0,0,0,0,0,0,1,1,1,1,0,0,0,0,0,0,
    0,0,0,0,0,0,1,1,1,1,0,0,0,0,0,0,
    0,0,0,0,0,0,1,1,1,1,0,0,0,0,0,0,
    0,0,0,0,0,0,1,1,1,1,0,0,0,0,0,0,
    0,0,0,0,0,0,1,1,1,1,0,0,0,0,0,0,
    0,0,0,0,0,1,1,1,1,1,1,0,0,0,0,0,
    1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,
];

#[rustfmt::skip]
const TEMPLATE_II: [u8; 256] = [
    1,1,1,1,1,1,1,0,0,1,1,1,1,1,1,1,
    0,0,1,1,1,0,0,0,0,0,0,1,1,1,0,0,
    0,0,1,1,1,0,0,0,0,0,0,1,1,1,0,0,
    0,0,1,1,1,0,0,0,0,0,0,1,1,1,0,0,
    0,0,1,1,1,0,0,0,0,0,0,1,1,1,0,0,
    0,0,1,1,1,0,0,0,0,0,0,1,1,1,0,0,
    0,0,1,1,1,0,0,0,0,0,0,1,1,1,0,0,
    0,0,1,1,1,0,0,0,0,0,0,1,1,1,0,0,
    0,0,1,1,1,0,0,0,0,0,0,1,1,1,0,0,
    0,0,1,1,1,0,0,0,0,0,0,1,1,1,0,0,
    0,0,1,1,1,0,0,0,0,0,0,1,1,1,0,0,
    0,0,1,1,1,0,0,0,0,0,0,1,1,1,0,0,
    0,0,1,1,1,0,0,0,0,0,0,1,1,1,0,0,
    0,0,1,1,1,0,0,0,0,0,0,1,1,1,0,0,
    0,0,1,1,1,0,0,0,0,0,0,1,1,1,0,0,
    1,1,1,1,1,1,1,0,0,1,1,1,1,1,1,1,
];

#[rustfmt::skip]
const TEMPLATE_III: [u8; 256] = [
    1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,
    0,1,1,0,0,0,0,1,1,0,0,0,0,1,1,0,
    0,1,1,0,0,0,0,1,1,0,0,0,0,1,1,0,
    0,1,1,0,0,0,0,1,1,0,0,0,0,1,1,0,
    0,1,1,0,0,0,0,1,1,0,0,0,0,1,1,0,
    0,1,1,0,0,0,0,1,1,0,0,0,0,1,1,0,
    0,1,1,0,0,0,0,1,1,0,0,0,0,1,1,0,
    0,1,1,0,0,0,0,1,1,0,0,0,0,1,1,0,
    0,1,1,0,0,0,0,1,1,0,0,0,0,1,1,0,
    0,1,1,0,0,0,0,1,1,0,0,0,0,1,1,0,
    0,1,1,0,0,0,0,1,1,0,0,0,0,1,1,0,
    0,1,1,0,0,0,0,1,1,0,0,0,0,1,1,0,
    0,1,1,0,0,0,0,1,1,0,0,0,0,1,1,0,
    0,1,1,0,0,0,0,1,1,0,0,0,0,1,1,0,
    0,1,1,0,0,0,0,1,1,0,0,0,0,1,1,0,
    1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,
];

#[rustfmt::skip]
const TEMPLATE_IV: [u8; 256] = [
    1,1,1,1,1,0,1,1,1,0,0,0,0,1,1,1,
    0,1,1,0,0,0,1,1,0,0,0,0,0,1,1,0,
    0,1,1,0,0,0,1,1,0,0,0,0,0,1,1,0,
    0,1,1,0,0,0,1,1,0,0,0,0,0,1,1,0,
    0,1,1,0,0,0,0,1,1,0,0,0,1,1,0,0,
    0,1,1,0,0,0,0,1,1,0,0,0,1,1,0,0,
    0,1,1,0,0,0,0,1,1,0,0,0,1,1,0,0,
    0,1,1,0,0,0,0,0,1,1,0,1,1,0,0,0,
    0,1,1,0,0,0,0,0,1,1,0,1,1,0,0,0,
    0,1,1,0,0,0,0,0,1,1,0,1,1,0,0,0,
    0,1,1,0,0,0,0,0,1,1,1,1,0,0,0,0,
    0,1,1,0,0,0,0,0,0,1,1,1,0,0,0,0,
    0,1,1,0,0,0,0,0,0,1,1,1,0,0,0,0,
    0,1,1,0,0,0,0,0,0,1,1,0,0,0,0,0,
    0,1,1,0,0,0,0,0,0,1,1,0,0,0,0,0,
    1,1,1,1,1,0,0,0,0,1,1,0,0,0,0,0,
];

// ---------- Pure OCR text parsing & validation ----------

/// Normalize EFT's slashed-zero font OCR quirks inside numeric tokens.
fn normalize_numeric_char(c: char) -> char {
    match c {
        'Ø' | 'ø' | 'O' | 'o' | 'Q' | 'D' | 'Θ' | 'θ' => '0',
        'l' | 'I' | '|' => '1',
        // Tarkov's flat-bottomed '9' occasionally OCRs as lowercase 'q' or 'g' in rep crops (e.g. "øqø", "ø.gø" -> "0.90").
        'q' | 'g' => '9',
        ',' => '.',
        _ => c,
    }
}

/// Parse a single trader `rep` reading from OCR text.
/// Accepts values in `[0.0, 10.0]`, handles Tarkov's slashed zeros (`ø.7ø` -> `0.70`),
/// comma decimal separators, and missing dot (`027` -> `0.27` when 3 digits starting with 0).
pub fn parse_rep_token(raw: &str) -> Option<f64> {
    let cleaned: String = raw
        .chars()
        .filter(|c| !c.is_whitespace())
        .map(normalize_numeric_char)
        .collect();
    if cleaned.is_empty() {
        return None;
    }

    // First look for explicit decimal patterns like "0.70", "1.25", "10.00".
    // Never slice a suffix out of a larger invalid number like "10.01".
    let bytes = cleaned.as_bytes();
    let mut start = 0usize;
    while start < bytes.len() {
        if !bytes[start].is_ascii_digit() {
            start += 1;
            continue;
        }
        let mut end = start;
        let mut seen_dot = false;
        let mut digits_after_dot = 0usize;
        while end < bytes.len() {
            let b = bytes[end];
            if b.is_ascii_digit() {
                if seen_dot {
                    digits_after_dot += 1;
                }
                end += 1;
            } else if b == b'.' && !seen_dot {
                seen_dot = true;
                end += 1;
            } else {
                break;
            }
        }
        if seen_dot && digits_after_dot > 0 {
            let tok = &cleaned[start..end];
            // Reject tokens immediately adjacent to letters (e.g. "0.S0").
            let next_is_alpha = end < bytes.len() && bytes[end].is_ascii_alphabetic();
            let prev_is_dot_or_digit = start > 0 && (bytes[start - 1].is_ascii_digit() || bytes[start - 1] == b'.');
            if !next_is_alpha && !prev_is_dot_or_digit {
                if let Ok(v) = tok.parse::<f64>() {
                    if v.is_finite() && (0.0..=MAX_REP).contains(&v) {
                        return Some((v * 100.0).round() / 100.0);
                    }
                }
            }
        }
        start = end;
    }

    // Also reject if any alpha junk remains after normalization (e.g. "Ø.SØ" -> "0.S0").
    if cleaned.bytes().any(|b| b.is_ascii_alphabetic()) {
        return None;
    }

    // Secondary: EFT occasionally drops the tiny dot in WinRT OCR at small scale (e.g. "027" -> 0.27).
    let digits_only: String = cleaned.chars().filter(|c| c.is_ascii_digit()).collect();
    if digits_only.len() == 3 && digits_only.starts_with('0') {
        if let Ok(n) = digits_only.parse::<u32>() {
            let v = (n as f64) / 100.0;
            if (0.0..=MAX_REP).contains(&v) {
                return Some((v * 100.0).round() / 100.0);
            }
        }
    }
    None
}

/// Parse wallet totals (`RUB`, `EUR`, `USD`) from OCR text containing lines like:
/// `"P 3 884 øø8 e 6256 S 1197"` or `"₽ 3 884 008 € 6 256 $ 1 197"`.
/// Returns `Some(Wallet)` only when all three currencies parsed cleanly without
/// corrupted trailing groups.
pub fn parse_wallet_text(raw: &str) -> Option<Wallet> {
    let mut candidates: Vec<String> = raw.lines().map(|l| l.to_string()).collect();
    let joined = raw.lines().collect::<Vec<_>>().join(" ");
    if !joined.is_empty() {
        candidates.push(joined);
    }
    for line in candidates {
        if let Some(w) = parse_wallet_partial_line(&line).as_wallet() {
            return Some(w);
        }
    }
    None
}

/// Parse each wallet currency (`RUB`, `EUR`, `USD`) independently from OCR text.
/// A corrupted trailing group invalidates ONLY that currency, leaving any other
/// cleanly parsed currencies available for independent confirmation and writing.
pub fn parse_wallet_partial_text(raw: &str) -> PartialWallet {
    let mut candidates: Vec<String> = raw.lines().map(|l| l.to_string()).collect();
    let joined = raw.lines().collect::<Vec<_>>().join(" ");
    if !joined.is_empty() {
        candidates.push(joined);
    }
    let mut best = PartialWallet::default();
    let mut best_count = 0usize;
    for line in candidates {
        let p = parse_wallet_partial_line(&line);
        let cnt = p.present_count();
        if cnt == 3 {
            return p;
        }
        if cnt > best_count {
            best = p;
            best_count = cnt;
        }
    }
    best
}

fn is_corrupted_digit_group(tok: &str) -> bool {
    let char_count = tok.chars().count();
    if char_count == 0 || char_count > 4 {
        return false;
    }
    let has_digit = tok.chars().any(|c| c.is_ascii_digit());
    let has_alnum_junk = tok.chars().any(|c| {
        c.is_alphabetic()
            && !matches!(
                c,
                'Ø' | 'ø' | 'O' | 'o' | 'Q' | 'D' | 'Θ' | 'θ' | 'l' | 'I'
            )
    });
    has_digit && has_alnum_junk
}

fn clean_wallet_group(tok: &str) -> Option<String> {
    // A standalone pipe glyph is a vertical separator artifact, never the digit '1'.
    if tok == "|" {
        return None;
    }
    clean_digits(tok)
}

fn parse_wallet_partial_line(line: &str) -> PartialWallet {
    let mut rub: Option<u64> = None;
    let mut eur: Option<u64> = None;
    let mut usd: Option<u64> = None;

    // Split into Unicode whitespace tokens (handles ASCII space, NBSP, thin space),
    // classify currency markers, and join all adjacent numeric digit groups into the
    // full integer amount before parsing.
    let tokens: Vec<&str> = line.split_whitespace().collect();
    let mut i = 0usize;
    while i < tokens.len() {
        let t = tokens[i];
        let (kind, rest) = classify_currency_token(t);
        if let Some(k) = kind {
            let mut num_parts = String::new();
            let mut invalidated = false;
            if !rest.is_empty() {
                if let Some(d) = clean_wallet_group(rest) {
                    num_parts.push_str(&d);
                } else {
                    invalidated = true;
                }
            }
            let mut j = i + 1;
            while j < tokens.len() {
                if classify_currency_token(tokens[j]).0.is_some() {
                    break;
                }
                if let Some(d) = clean_wallet_group(tokens[j]) {
                    num_parts.push_str(&d);
                    j += 1;
                } else {
                    // Never emit a leading prefix when a trailing group is OCR garbage
                    // (e.g., "5 260 0q4" must NOT silently parse as 5260, nor "2 25z" as 2).
                    if !num_parts.is_empty() && is_corrupted_digit_group(tokens[j]) {
                        invalidated = true;
                        j += 1;
                    }
                    break;
                }
            }
            if !invalidated && !num_parts.is_empty() {
                if let Ok(val) = num_parts.parse::<u64>() {
                    match k {
                        CurrencyKind::Rub => rub = Some(val),
                        CurrencyKind::Eur => eur = Some(val),
                        CurrencyKind::Usd => usd = Some(val),
                    }
                    i = j;
                    continue;
                }
            }
            if invalidated {
                match k {
                    CurrencyKind::Rub => rub = None,
                    CurrencyKind::Eur => eur = None,
                    CurrencyKind::Usd => usd = None,
                }
                i = j;
                continue;
            }
        }
        i += 1;
    }

    PartialWallet { rub, eur, usd }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CurrencyKind {
    Rub,
    Eur,
    Usd,
}

fn classify_currency_token(tok: &str) -> (Option<CurrencyKind>, &str) {
    // Reject obvious non-wallet words like "spent", "Current", "LVL", etc.
    if tok.len() >= 4 {
        let low = tok.to_ascii_lowercase();
        if !low.starts_with("rub") && !low.starts_with("eur") && !low.starts_with("usd") {
            let first = tok.chars().next().unwrap_or('\0');
            if !matches!(first, '₽' | '€' | '$') {
                return (None, "");
            }
        }
    }
    let mut chars = tok.chars();
    let first = match chars.next() {
        Some(c) => c,
        None => return (None, ""),
    };
    let rest = chars.as_str();
    match first {
        '₽' | 'Р' | 'р' | 'P' | 'R' | 'p' => {
            if rest.is_empty() || is_digits_like(rest) || rest.eq_ignore_ascii_case("ub") {
                let tail = if rest.eq_ignore_ascii_case("ub") { "" } else { rest };
                (Some(CurrencyKind::Rub), tail)
            } else {
                (None, "")
            }
        }
        '€' | 'e' | 'E' | 'c' | 'C' => {
            // Note: 'e'/'E' alone or followed by digits; avoid matching words.
            if rest.is_empty() || is_digits_like(rest) || rest.eq_ignore_ascii_case("ur") {
                let tail = if rest.eq_ignore_ascii_case("ur") { "" } else { rest };
                (Some(CurrencyKind::Eur), tail)
            } else {
                (None, "")
            }
        }
        '$' | 'S' | 's' => {
            if rest.is_empty() || is_digits_like(rest) || rest.eq_ignore_ascii_case("d") {
                (Some(CurrencyKind::Usd), rest)
            } else if tok.eq_ignore_ascii_case("usd") {
                (Some(CurrencyKind::Usd), "")
            } else {
                (None, "")
            }
        }
        'U' | 'u' if tok.eq_ignore_ascii_case("usd") => (Some(CurrencyKind::Usd), ""),
        _ => (None, ""),
    }
}

fn is_digits_like(s: &str) -> bool {
    let mut has_digit = false;
    for c in s.chars() {
        match c {
            '0'..='9' | 'Ø' | 'ø' | 'O' | 'o' | 'Q' | 'D' | 'Θ' | 'θ' | 'l' | 'I' | '|' => {
                has_digit = true;
            }
            ',' | '.' => {}
            _ => return false,
        }
    }
    has_digit
}

fn clean_digits(s: &str) -> Option<String> {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            ',' | '.' | ' ' => {}
            '0'..='9' => out.push(c),
            'Ø' | 'ø' | 'O' | 'o' | 'Q' | 'D' | 'Θ' | 'θ' => out.push('0'),
            'l' | 'I' | '|' => out.push('1'),
            _ => return None,
        }
    }
    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

/// Parse the player's character level (`1..=79`) from the `Current attitude:` row
/// of the TRADING screen (e.g., `"Current attitude: I LVL 17 0.20"`).
///
/// Explicitly ignores any `"Next Loyalty Level"` line and returns `None` when
/// missing or out of bounds — never guesses.
pub fn parse_player_level_text(raw: &str) -> Option<i64> {
    for line in raw.lines() {
        let low = line.to_ascii_lowercase();
        if low.contains("next") || low.contains("loyalty") {
            continue;
        }
        let tokens: Vec<&str> = line.split_whitespace().collect();
        for (i, tok) in tokens.iter().enumerate() {
            let trimmed = tok.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != ':');
            let upper = trimmed.to_ascii_uppercase();
            // Handle "LVL 17", "LV1 17", "LVI 17", or glued "LVL17" / "LVL:17".
            let suffix_opt = if let Some(rest) = upper.strip_prefix("LVL") {
                Some(rest.trim_start_matches(':'))
            } else if let Some(rest) = upper.strip_prefix("LV1") {
                Some(rest.trim_start_matches(':'))
            } else if let Some(rest) = upper.strip_prefix("LVI") {
                Some(rest.trim_start_matches(':'))
            } else {
                None
            };
            let Some(suffix) = suffix_opt else {
                continue;
            };
            let cand = if !suffix.is_empty() {
                suffix
            } else if let Some(next) = tokens.get(i + 1) {
                next.trim_matches(|c: char| c == ',' || c == '.')
            } else {
                continue;
            };
            if let Some(digits) = clean_digits(cand) {
                if digits.len() <= 2 {
                    if let Ok(lvl) = digits.parse::<i64>() {
                        if (MIN_PLAYER_LEVEL..=MAX_PLAYER_LEVEL).contains(&lvl) {
                            return Some(lvl);
                        }
                    }
                }
            }
        }
    }
    None
}

// ---------- Character screen level & EXP parsing (pure, cross-platform) ----------

fn count_character_tab_hits(text: &str) -> usize {
    let norm = normalize_station_compare(text);
    if norm.is_empty() {
        return 0;
    }
    let skel = ocr_station_skeleton(&norm, true);
    let tokens: Vec<&str> = skel.split_whitespace().collect();
    let mut hits = 0usize;
    for &tab in &CHARACTER_TABS {
        let target = ocr_station_skeleton(tab, true);
        let matched = tokens.iter().any(|&tok| {
            if tok == target {
                return true;
            }
            let max_d = if target.len() >= 8 { 2 } else if target.len() >= 5 { 1 } else { 0 };
            max_d > 0 && tok.len().abs_diff(target.len()) <= max_d && levenshtein_distance(tok, &target) <= max_d
        });
        if matched {
            hits += 1;
        }
    }
    hits
}

/// Confirm that OCR text from the Character top tab strip and top-right `BACK`
/// button genuinely belongs to the EFT Character screen.
pub fn is_character_header_text(tab_strip_raw: &str, back_raw: &str) -> bool {
    let tab_hits = count_character_tab_hits(tab_strip_raw);
    let has_back = normalize_station_compare(back_raw)
        .split_whitespace()
        .any(|tok| {
            let s = ocr_station_skeleton(tok, false);
            s == "BACK" || (s.len() == 4 && levenshtein_distance(&s, "BACK") <= 1)
        });
    tab_hits >= 3 || (tab_hits >= 2 && has_back)
}

/// Parse a standalone player character level numeral (`1..=79`) from the
/// `OVERALL` or `SKILLS` header big numeral beside the faction logo.
pub fn parse_character_level_numeral(raw: &str) -> Option<i64> {
    for line in raw.lines() {
        let low = line.to_ascii_lowercase();
        if low.contains("next") || low.contains("remaining") || low.contains("current") || low.contains("exp") {
            continue;
        }
        for tok in line.split_whitespace() {
            let cleaned = tok.trim_matches(|c: char| !c.is_ascii_alphanumeric());
            if cleaned.is_empty() || cleaned.len() > 2 {
                continue;
            }
            if let Some(digits) = clean_digits(cleaned) {
                if digits.len() <= 2 {
                    if let Ok(lvl) = digits.parse::<i64>() {
                        if (MIN_PLAYER_LEVEL..=MAX_PLAYER_LEVEL).contains(&lvl) {
                            return Some(lvl);
                        }
                    }
                }
            }
        }
    }
    None
}

fn parse_grouped_integer_after_tokens(raw: &str, markers: &[&str]) -> Option<u64> {
    let mut best: Option<u64> = None;
    for line in raw.lines() {
        let low = line.to_ascii_lowercase();
        let after = markers.iter().find_map(|m| {
            low.find(m).map(|idx| &line[idx + m.len()..])
        });
        let Some(tail) = after else {
            continue;
        };
        let mut digits = String::new();
        for tok in tail.split(|c: char| c.is_whitespace() || c == ':' || c == '+' || c == '|') {
            if tok.is_empty() {
                continue;
            }
            let cleaned = tok.trim_matches(|c: char| c == ',' || c == '.');
            if let Some(d) = clean_digits(cleaned) {
                digits.push_str(&d);
            } else if !digits.is_empty() {
                break;
            }
        }
        if !digits.is_empty() {
            if let Ok(val) = digits.parse::<u64>() {
                best = Some(val);
                break;
            }
        }
    }
    best
}

/// Parse an EXP total from either `SKILLS` (`"current: 511 710"`) or
/// `OVERALL` (`"EXP+ 511 710"`).
pub fn parse_character_exp_value(raw: &str) -> Option<u64> {
    parse_grouped_integer_after_tokens(raw, &["current", "exp+", "exp"])
}

/// Parse remaining EXP from `SKILLS` (`"remaining: 66 268"` or `"66 268\nremaining:"`).
pub fn parse_character_remaining_value(raw: &str) -> Option<u64> {
    if let Some(v) = parse_grouped_integer_after_tokens(raw, &["remaining", "remain"]) {
        return Some(v);
    }
    let low = raw.to_ascii_lowercase();
    if low.contains("remaining") || low.contains("remain") {
        // WinRT OCR sometimes returns the numeric value on a separate line before "remaining:".
        let mut digits = String::new();
        for tok in raw.split(|c: char| c.is_whitespace() || c == ':' || c == '|') {
            if tok.is_empty() {
                continue;
            }
            let tlow = tok.to_ascii_lowercase();
            if tlow.starts_with("remain") {
                continue;
            }
            let cleaned = tok.trim_matches(|c: char| c == ',' || c == '.');
            if let Some(d) = clean_digits(cleaned) {
                digits.push_str(&d);
            } else if !digits.is_empty() {
                break;
            }
        }
        if !digits.is_empty() {
            return digits.parse::<u64>().ok();
        }
    }
    None
}

/// Parse a `CHARACTER` `OVERALL` tab reading from its top-left level crop and
/// bottom-left `EXP+` crop. Never parses wallet figures.
pub fn parse_character_overall_text(level_raw: &str, exp_raw: &str) -> Option<CharacterReading> {
    let level = parse_character_level_numeral(level_raw)?;
    let exp = parse_character_exp_value(exp_raw).or_else(|| {
        // Fallback when OCR drops the "EXP+" badge glyph and returns only "511 710".
        let mut digits = String::new();
        for tok in exp_raw.split_whitespace() {
            let cleaned = tok.trim_matches(|c: char| c == ',' || c == '.' || c == '+');
            if cleaned.eq_ignore_ascii_case("exp") {
                continue;
            }
            if let Some(d) = clean_digits(cleaned) {
                digits.push_str(&d);
            } else if !digits.is_empty() {
                break;
            }
        }
        if digits.len() >= 3 {
            digits.parse::<u64>().ok()
        } else {
            None
        }
    });
    Some(CharacterReading {
        level,
        exp,
        remaining: None,
        tab: Some("OVERALL".to_string()),
        raw_ocr: format_ocr_snippet(&format!("{} | {}", level_raw, exp_raw)),
    })
}

/// Parse a `CHARACTER` `SKILLS` tab reading from its header level numeral,
/// `"current: <EXP>"`, and `"remaining: <n>"` crops. Never reads the far-right
/// next-level numeral and never parses wallet figures.
pub fn parse_character_skills_text(
    level_raw: &str,
    current_raw: &str,
    remaining_raw: &str,
) -> Option<CharacterReading> {
    let level = parse_character_level_numeral(level_raw)?;
    let exp = parse_character_exp_value(current_raw);
    let remaining = parse_character_remaining_value(remaining_raw);
    // Require at least one SKILLS header EXP anchor so random text can't pass.
    if exp.is_none() && remaining.is_none() {
        return None;
    }
    Some(CharacterReading {
        level,
        exp,
        remaining,
        tab: Some("SKILLS".to_string()),
        raw_ocr: format_ocr_snippet(&format!("{} | {} | {}", level_raw, current_raw, remaining_raw)),
    })
}

/// Validate a single trader reputation value (finite and in `[0.0, MAX_REP]`).
pub fn is_valid_rep_value(rep: f64) -> bool {
    rep.is_finite() && (0.0..=MAX_REP).contains(&rep)
}

/// Validate a single trader loyalty level (`1..=4`).
pub fn is_valid_ll_value(ll: i64) -> bool {
    (1..=4).contains(&ll)
}

/// Partition trader readings into valid and invalid entries on a per-trader basis.
/// Never rejects a frame due to low trader count or another trader's bad value.
pub fn partition_valid_trader_readings(
    readings: &[TraderReading],
) -> (Vec<TraderReading>, Vec<(TraderReading, String)>) {
    let mut valid = Vec::new();
    let mut invalid = Vec::new();
    for r in readings {
        if let Some(rep) = r.rep {
            if !is_valid_rep_value(rep) {
                invalid.push((r.clone(), format!("invalid rep for {}: {}", r.trader, rep)));
                continue;
            }
        }
        if let Some(ll) = r.ll {
            if !is_valid_ll_value(ll) {
                invalid.push((r.clone(), format!("invalid ll for {}: {}", r.trader, ll)));
                continue;
            }
        }
        valid.push(r.clone());
    }
    (valid, invalid)
}

// ---------- Quest title & trader text parsing (pure, cross-platform) ----------

const ALL_KNOWN_TRADERS: [&str; 11] = [
    "BTR Driver",
    "Lightkeeper",
    "Peacekeeper",
    "Therapist",
    "Mechanic",
    "Prapor",
    "Ragman",
    "Jaeger",
    "Skier",
    "Fence",
    "Ref",
];

const REJECTED_QUEST_HEADERS: [&str; 22] = [
    "TRADING",
    "TASKS",
    "SERVICES",
    "ACCEPT",
    "COMPLETE",
    "RESTART",
    "LOCKED",
    "AVAILABLE",
    "ACTIVE",
    "OBJECTIVES",
    "REWARDS",
    "STARTING EQUIPMENT",
    "EXP",
    "ROUBLES",
    "EUROS",
    "DOLLARS",
    "SEARCH",
    "SHOW",
    "ALL",
    "TRADER",
    "DESCRIPTION",
    "NEXT LOYALTY LEVEL",
];

const OBJECTIVE_PREFIXES: [&str; 11] = [
    "eliminate ",
    "find ",
    "hand over ",
    "locate ",
    "survive ",
    "stash ",
    "mark ",
    "visit ",
    "kill ",
    "obtain ",
    "extract ",
];

fn is_noise_boundary_char(c: char) -> bool {
    c.is_whitespace()
        || c.is_control()
        || matches!(
            c,
            '|' | '•' | '·' | '>' | '<' | '[' | ']' | '—' | '–' | '-' | '»' | '«' | '*' | '~' | ':' | ';' | '/' | '\\'
        )
}

/// Clean a single quest title line extracted from OCR.
///
/// Strips control characters, boundary UI noise symbols, and collapses internal
/// whitespace. Rejects empty strings, strings shorter than 3 or longer than 96
/// chars, pure digits/punctuation, and obvious non-quest UI headers.
pub fn clean_quest_title(raw: &str) -> Option<String> {
    let normalized: String = raw
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let trimmed = normalized.trim_matches(is_noise_boundary_char);
    if trimmed.is_empty() {
        return None;
    }

    let mut collapsed = String::with_capacity(trimmed.len());
    let mut prev_space = false;
    for c in trimmed.chars() {
        if c.is_whitespace() {
            if !prev_space {
                collapsed.push(' ');
                prev_space = true;
            }
        } else {
            collapsed.push(c);
            prev_space = false;
        }
    }
    let s = collapsed
        .replace(" - ", " ")
        .trim_matches(is_noise_boundary_char)
        .to_string();
    let len = s.chars().count();
    if !(3..=96).contains(&len) {
        return None;
    }
    let alpha_count = s.chars().filter(|c| c.is_ascii_alphabetic()).count();
    if alpha_count < 2 {
        return None;
    }

    let upper = s.to_ascii_uppercase();
    let upper_clean = upper.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != ' ');
    if REJECTED_QUEST_HEADERS.iter().any(|&h| upper_clean == h) {
        return None;
    }

    Some(s)
}

/// Match any known EFT trader name (case-insensitive, word-bounded) inside a
/// panel or tab header line.
pub fn match_trader_name(text: &str) -> Option<&'static str> {
    let lower = text.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    for &trader in &ALL_KNOWN_TRADERS {
        let needle = trader.to_ascii_lowercase();
        let nb = needle.as_bytes();
        let mut start = 0usize;
        while start + nb.len() <= bytes.len() {
            if let Some(pos) = lower[start..].find(&needle) {
                let idx = start + pos;
                let end = idx + nb.len();
                let before_ok = idx == 0 || !bytes[idx - 1].is_ascii_alphanumeric();
                let after_ok = end == bytes.len() || !bytes[end].is_ascii_alphanumeric();
                if before_ok && after_ok {
                    return Some(trader);
                }
                start = idx + 1;
            } else {
                break;
            }
        }
    }
    None
}

fn is_objective_or_progress_line(line: &str) -> bool {
    let t = line.trim();
    if t.is_empty() {
        return true;
    }
    if t.ends_with('%') {
        return true;
    }
    let lower = t.to_ascii_lowercase();
    if OBJECTIVE_PREFIXES.iter().any(|&p| lower.starts_with(p)) {
        return true;
    }
    // Check leading progress counter like "0/", "1/", "12/", "(2/5)".
    let stripped = t.trim_start_matches(|c: char| matches!(c, '(' | '[' | '•' | '·' | '-' | '|' | ' '));
    let mut digits = 0usize;
    let bytes = stripped.as_bytes();
    while digits < bytes.len() && bytes[digits].is_ascii_digit() {
        digits += 1;
    }
    if digits > 0 && digits < bytes.len() && bytes[digits] == b'/' {
        return true;
    }
    // Standalone ratio token like "2/5" anywhere if the whole line is mostly digits/slashes.
    if stripped.contains('/') && stripped.chars().all(|c| c.is_ascii_digit() || matches!(c, '/' | ')' | ']' | ' ')) {
        return true;
    }
    false
}

fn parse_trader_header_line(line: &str) -> Option<&'static str> {
    let t = line.trim_matches(is_noise_boundary_char);
    if t.is_empty() {
        return None;
    }
    let trader = match_trader_name(t)?;
    let lower = t.to_ascii_lowercase();
    let t_low = trader.to_ascii_lowercase();
    if lower == t_low {
        return Some(trader);
    }
    // Allow "TRADER: Prapor", "Prapor TASKS", or "Prapor (3)".
    let stripped_prefix = lower.strip_prefix("trader").map(|r| r.trim_start_matches([':', ' ', '-'])).unwrap_or(&lower);
    if stripped_prefix == t_low {
        return Some(trader);
    }
    if let Some(rest) = stripped_prefix.strip_prefix(&t_low) {
        let rest_t = rest.trim();
        if rest_t.is_empty()
            || rest_t == "tasks"
            || (rest_t.starts_with('(') && rest_t.ends_with(')') && rest_t[1..rest_t.len() - 1].chars().all(|c| c.is_ascii_digit()))
        {
            return Some(trader);
        }
    }
    None
}

/// Parse a `TASK_DETAIL` screen's title and optional context text into a single
/// `QuestNameReading`.
///
/// Trader resolution order: `strip_trader`, then `match_trader_name(context_raw)`.
/// Returns `None` if either the quest title is illegible or the trader cannot be
/// determined (never guesses a trader).
pub fn parse_task_detail_text(
    title_raw: &str,
    context_raw: Option<&str>,
    strip_trader: Option<&str>,
) -> Option<QuestNameReading> {
    let trader = strip_trader
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| match_trader_name(s).unwrap_or(s))
        .or_else(|| context_raw.and_then(match_trader_name))?;

    let mut quest_name = None;
    for line in title_raw.lines() {
        if is_objective_or_progress_line(line) {
            continue;
        }
        if parse_trader_header_line(line).is_some() {
            continue;
        }
        if let Some(cleaned) = clean_quest_title(line) {
            quest_name = Some(cleaned);
            break;
        }
    }
    let name = quest_name?;
    Some(QuestNameReading {
        name,
        trader: trader.to_string(),
        raw_ocr: format_ocr_snippet(title_raw),
        screen: ScreenKind::TaskDetail,
        objectives: Vec::new(),
    })
}

/// Extra verbs that start EFT objective lines beyond `OBJECTIVE_PREFIXES`.
const OBJECTIVE_VERBS_EXTRA: [&str; 16] = [
    "get ", "destroy ", "place ", "install ", "signal ", "leave ", "reach ",
    "shoot ", "use ", "open ", "pick up ", "drop off ", "deploy ", "plant ",
    "repair ", "build ",
];

/// UI chrome lines that appear in a TASK_DETAIL body but are not objectives.
const OBJECTIVE_CHROME: [&str; 10] = [
    "rewards", "reward", "turn in", "complete", "completed", "back", "tasks",
    "description", "required", "objectives",
];

/// Parse objective lines out of a TASK_DETAIL body OCR dump.
///
/// Keeps lines that read as objectives (known objective verb start, or a
/// progress ratio like `3/10` anywhere in the line), drops chrome, the
/// quest's own title line, and near-empty fragments. Caps at 8 lines of
/// 160 chars. Pure and deterministic — the geometry that feeds it is the
/// only platform-specific part.
pub fn parse_task_objectives_text(body_raw: &str, quest_name: &str) -> Vec<String> {
    let title_norm = state::normalize_quest_name(quest_name);
    let mut out: Vec<String> = Vec::new();
    for line in body_raw.lines() {
        let t = line.trim().trim_matches(|c: char| matches!(c, '•' | '·' | '-' | '|' | '>'));
        let t = t.trim();
        if t.len() < 10 || t.len() > 200 {
            continue;
        }
        let lower = t.to_ascii_lowercase();
        if OBJECTIVE_CHROME.iter().any(|&c| lower == c) {
            continue;
        }
        if parse_trader_header_line(t).is_some() {
            continue;
        }
        if state::normalize_quest_name(t) == title_norm {
            continue;
        }
        let has_ratio = {
            let b = t.as_bytes();
            let mut found = false;
            let mut i = 0;
            while i + 2 < b.len() {
                if b[i].is_ascii_digit() && b[i + 1] == b'/' && b[i + 2].is_ascii_digit() {
                    found = true;
                    break;
                }
                i += 1;
            }
            found
        };
        let verb_start = OBJECTIVE_PREFIXES.iter().any(|&p| lower.starts_with(p))
            || OBJECTIVE_VERBS_EXTRA.iter().any(|&p| lower.starts_with(p));
        if !verb_start && !has_ratio {
            continue;
        }
        let cleaned: String = t.chars().take(160).collect();
        if !out.contains(&cleaned) {
            out.push(cleaned);
        }
        if out.len() >= 8 {
            break;
        }
    }
    out
}

/// Parse visible quest title lines from a `TASKS_LIST` OCR dump.
///
/// Updates trader context when a trader header line is encountered; skips
/// objective/progress/UI chrome lines; never guesses a trader; deduplicates by
/// `(normalize_quest_name(&name), trader_lower)`.
pub fn parse_tasks_list_text(list_raw: &str, strip_trader: Option<&str>) -> Vec<QuestNameReading> {
    let mut current_trader: Option<String> = strip_trader
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| match_trader_name(s).unwrap_or(s).to_string());

    let mut out = Vec::new();
    let mut seen = HashSet::new();

    for line in list_raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(hdr_trader) = parse_trader_header_line(trimmed) {
            current_trader = Some(hdr_trader.to_string());
            continue;
        }
        if is_objective_or_progress_line(trimmed) {
            continue;
        }
        let Some(name) = clean_quest_title(trimmed) else {
            continue;
        };
        let Some(ref trader) = current_trader else {
            continue;
        };
        let key = (
            state::normalize_quest_name(&name),
            trader.to_ascii_lowercase(),
        );
        if key.0.is_empty() || !seen.insert(key) {
            continue;
        }
        out.push(QuestNameReading {
            name,
            trader: trader.clone(),
            raw_ocr: format_ocr_snippet(trimmed),
            screen: ScreenKind::TasksList,
            objectives: Vec::new(),
        });
    }

    out
}

// ---------- Hideout station name & level parsing (pure, cross-platform) ----------

const HIDEOUT_NON_HEADER_PREFIXES: [&str; 6] = [
    "requires ",
    "require ",
    "need ",
    "needs ",
    "next ",
    "increases ",
];

fn normalize_station_compare(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut prev_space = true;
    for c in raw.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_uppercase());
            prev_space = false;
        } else if !prev_space {
            out.push(' ');
            prev_space = true;
        }
    }
    out.trim_end().to_string()
}

fn ocr_station_skeleton(norm: &str, fold_l_to_i: bool) -> String {
    norm.chars()
        .map(|c| match c {
            '0' => 'O',
            '1' | '|' => 'I',
            '5' => 'S',
            '8' => 'B',
            'L' if fold_l_to_i => 'I',
            other => other,
        })
        .collect()
}

fn is_trailing_level_word_value(tok: &str) -> bool {
    let cleaned = tok.trim_matches(|c: char| !c.is_ascii_alphanumeric());
    if cleaned.is_empty() {
        return false;
    }
    let upper = cleaned.to_ascii_uppercase();
    if matches!(upper.as_str(), "I" | "II" | "III" | "IV" | "V" | "VI") {
        return true;
    }
    if let Some(digits) = clean_digits(&upper) {
        if digits.len() == 1 || (digits.len() == 2 && digits.starts_with('0')) {
            if let Ok(v) = digits.parse::<i64>() {
                return (MIN_HIDEOUT_LEVEL..=MAX_HIDEOUT_LEVEL).contains(&v);
            }
        }
    }
    false
}

fn strip_trailing_hideout_level_clause(norm: &str) -> &str {
    let tokens: Vec<&str> = norm.split_whitespace().collect();
    if tokens.len() < 2 {
        return norm;
    }
    let last = tokens[tokens.len() - 1];
    // Handle "... LEVEL 2", "... LVL 2", "... LV 2", "... LVL II"
    if tokens.len() >= 3 {
        let prev = tokens[tokens.len() - 2];
        if matches!(prev, "LEVEL" | "LVL" | "LV" | "LV1" | "LVI")
            && is_trailing_level_word_value(last)
        {
            let keep_len = norm.len().saturating_sub(prev.len() + 1 + last.len());
            return norm[..keep_len].trim_end();
        }
    }
    // Handle "... LEVEL2", "... LVL2", "... LV2", "... L2"
    for prefix in ["LEVEL", "LVL", "LV"] {
        if let Some(rest) = last.strip_prefix(prefix) {
            if is_trailing_level_word_value(rest) {
                if let Some(pos) = norm.rfind(last) {
                    return norm[..pos].trim_end();
                }
            }
        }
    }
    if last.len() == 2 && last.starts_with('L') && is_trailing_level_word_value(&last[1..]) {
        if let Some(pos) = norm.rfind(last) {
            return norm[..pos].trim_end();
        }
    }
    norm
}

fn levenshtein_distance(a: &str, b: &str) -> usize {
    let ac: Vec<char> = a.chars().collect();
    let bc: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=bc.len()).collect();
    let mut curr = vec![0usize; bc.len() + 1];
    for (i, &ca) in ac.iter().enumerate() {
        curr[0] = i + 1;
        for (j, &cb) in bc.iter().enumerate() {
            let cost = usize::from(ca != cb);
            curr[j + 1] = (prev[j + 1] + 1).min(curr[j] + 1).min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[bc.len()]
}

fn match_station_candidate(norm: &str) -> Option<&'static str> {
    if norm.len() < 3 || norm.chars().filter(|c| c.is_ascii_alphabetic()).count() < 3 {
        return None;
    }

    // 1. Exact normalized match
    for &st in &HIDEOUT_STATIONS {
        if normalize_station_compare(st) == norm {
            return Some(st);
        }
    }

    // 2. OCR skeleton match (0/O, 1/I, 5/S, 8/B)
    let skel = ocr_station_skeleton(norm, false);
    let mut skel_hit: Option<&'static str> = None;
    for &st in &HIDEOUT_STATIONS {
        if ocr_station_skeleton(&normalize_station_compare(st), false) == skel {
            if skel_hit.is_some() {
                return None;
            }
            skel_hit = Some(st);
        }
    }
    if skel_hit.is_some() {
        return skel_hit;
    }

    // 3. Secondary OCR skeleton folding L->I (e.g. "HEATLNG" -> "Heating")
    let skel_l = ocr_station_skeleton(norm, true);
    let mut skel_l_hit: Option<&'static str> = None;
    for &st in &HIDEOUT_STATIONS {
        if ocr_station_skeleton(&normalize_station_compare(st), true) == skel_l {
            if skel_l_hit.is_some() {
                return None;
            }
            skel_l_hit = Some(st);
        }
    }
    if skel_l_hit.is_some() {
        return skel_l_hit;
    }

    // 4. Conservative unique Levenshtein match for longer station names only
    let mut best: Option<(&'static str, usize)> = None;
    let mut tied = false;
    for &st in &HIDEOUT_STATIONS {
        let target = ocr_station_skeleton(&normalize_station_compare(st), false);
        let max_dist = if target.len() >= 10 {
            2
        } else if target.len() >= 6 {
            1
        } else {
            continue;
        };
        if skel.len().abs_diff(target.len()) > max_dist {
            continue;
        }
        let d = levenshtein_distance(&skel, &target);
        if d <= max_dist {
            match best {
                None => {
                    best = Some((st, d));
                    tied = false;
                }
                Some((_, bd)) if d < bd => {
                    best = Some((st, d));
                    tied = false;
                }
                Some((_, bd)) if d == bd => {
                    tied = true;
                }
                _ => {}
            }
        }
    }
    if !tied {
        best.map(|(st, _)| st)
    } else {
        None
    }
}

/// Match a canonical EFT hideout station name from an OCR title line.
///
/// Tries exact normalized matching first, then OCR-tolerant skeleton matching
/// (`0/O`, `1/I/L`, `5/S`, `8/B`) and conservative edit-distance matching for
/// longer names. Rejects requirement/prose lines and short junk words.
pub fn match_hideout_station_name(text: &str) -> Option<&'static str> {
    let trimmed = text.trim_matches(is_noise_boundary_char);
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if HIDEOUT_NON_HEADER_PREFIXES.iter().any(|&p| lower.starts_with(p)) {
        return None;
    }

    let norm = normalize_station_compare(trimmed);
    if let Some(st) = match_station_candidate(&norm) {
        return Some(st);
    }

    let stripped = strip_trailing_hideout_level_clause(&norm);
    if stripped != norm {
        if let Some(st) = match_station_candidate(stripped) {
            return Some(st);
        }
    }

    // Handle "STATION: Heating" or "Heating - Level 2" segmented on colon/dash.
    for seg in trimmed.split([':', '|', '•', '·', '—', '–']) {
        let seg_norm = normalize_station_compare(seg);
        if seg_norm.is_empty() || seg_norm == norm {
            continue;
        }
        if let Some(st) = match_station_candidate(&seg_norm) {
            return Some(st);
        }
        let seg_stripped = strip_trailing_hideout_level_clause(&seg_norm);
        if seg_stripped != seg_norm {
            if let Some(st) = match_station_candidate(seg_stripped) {
                return Some(st);
            }
        }
    }

    None
}

/// Parse a hideout station icon **badge numeral** (`0..=6`) from OCR text.
///
/// EFT renders the station's CURRENT level as a zero-padded two-digit badge
/// (`01`..`06`, or `00`) on the bottom-right corner of the hexagon icon in the
/// detail-panel header. The panel footer `"LEVEL N"` shows the *viewed tab*
/// (the NEXT level when an upgrade is pending) and MUST NEVER be recorded as
/// the current level — any line containing `level`, `lvl`, `lv`, `require`,
/// `next`, `need`, `bonus`, `total`, or `production` is strictly rejected.
pub fn parse_hideout_badge_level(text: &str) -> Option<i64> {
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let low = trimmed.to_ascii_lowercase();
        if low.contains("level")
            || low.contains("lvl")
            || low.contains("require")
            || low.contains("next")
            || low.contains("need")
            || low.contains("bonus")
            || low.contains("total")
            || low.contains("production")
        {
            continue;
        }
        let tokens: Vec<&str> = trimmed.split_whitespace().collect();
        // Reject lines with standalone "L" / "LV" / "LVL" prefix (footer tab phrasing).
        if tokens.iter().any(|t| {
            let u = t.trim_matches(|c: char| !c.is_ascii_alphanumeric()).to_ascii_uppercase();
            matches!(u.as_str(), "L" | "LV" | "LVL" | "LV1" | "LVI")
        }) {
            continue;
        }
        for tok in tokens {
            let cleaned = tok.trim_matches(|c: char| !c.is_ascii_alphanumeric());
            if cleaned.is_empty() || cleaned.len() > 2 {
                continue;
            }
            let bytes = cleaned.as_bytes();
            let val_opt = match bytes.len() {
                2 => {
                    let tens = match bytes[0] {
                        b'0' | b'O' | b'o' => Some(0),
                        _ => None,
                    };
                    let ones = match bytes[1] {
                        b'0'..=b'6' => Some((bytes[1] - b'0') as i64),
                        b'O' | b'o' => Some(0),
                        b'I' | b'l' => Some(1),
                        _ => None,
                    };
                    match (tens, ones) {
                        (Some(0), Some(d)) => Some(d),
                        _ => None,
                    }
                }
                1 => match bytes[0] {
                    b'0'..=b'6' => Some((bytes[0] - b'0') as i64),
                    _ => None,
                },
                _ => None,
            };
            if let Some(val) = val_opt {
                if (MIN_HIDEOUT_LEVEL..=MAX_HIDEOUT_LEVEL).contains(&val) {
                    return Some(val);
                }
            }
        }
    }
    None
}

/// Parse a hideout station level (`0..=6`) from icon badge OCR text.
///
/// Calibrated round 2: delegates strictly to [`parse_hideout_badge_level`].
/// Footer tab strings such as `"LEVEL 3"` or `"LVL 2"` are NEVER parsed here
/// because they represent the viewed/next upgrade tab, not the current level.
pub fn parse_hideout_level_value(text: &str) -> Option<i64> {
    parse_hideout_badge_level(text)
}

/// Parse a hideout station detail panel's title and icon-badge OCR strings into
/// a single `HideoutLevelReading`.
///
/// Calibrated round 2: the level comes STRICTLY from the station icon badge
/// numeral (`00`..`06` or `0`..`6`). Panel footer `"LEVEL N"` strings are NEVER
/// recorded as the level, even when passed in either argument or combined text.
pub fn parse_hideout_detail_text(title_raw: &str, badge_raw: &str) -> Option<HideoutLevelReading> {
    let mut station = title_raw.lines().find_map(match_hideout_station_name);
    let mut level = parse_hideout_badge_level(badge_raw);

    let combined = if badge_raw.trim().is_empty() {
        title_raw.to_string()
    } else if title_raw.trim().is_empty() {
        badge_raw.to_string()
    } else {
        format!("{}\n{}", title_raw, badge_raw)
    };

    if station.is_none() {
        station = combined.lines().find_map(match_hideout_station_name);
    }
    // Only fall back to title_raw when badge_raw was empty (combined header crop).
    // Even then, parse_hideout_badge_level strictly rejects "LEVEL N" footer lines.
    if level.is_none() && badge_raw.trim().is_empty() {
        level = parse_hideout_badge_level(title_raw);
    }

    let station = station?;
    let level = level?;
    Some(HideoutLevelReading {
        station: station.to_string(),
        level,
        raw_ocr: format_ocr_snippet(&combined),
    })
}

// ---------- Hideout overview bottom-bar status parsing (pure, cross-platform) ----------

const HIDEOUT_OVERVIEW_CHROME_TOKENS: [&str; 22] = [
    "HIDEOUT",
    "ENTER",
    "BACK",
    "FLEA",
    "MARKET",
    "HANDBOOK",
    "MAIN",
    "MENU",
    "MFNL",
    "MFNU",
    "CHARACTER",
    "TRADERS",
    "BUILDS",
    "MESSENGER",
    "SURVEY",
    "EXPANSIONS",
    "PVP",
    "PVE",
    "INFO",
    "A",
    "I",
    "S",
];

fn normalize_overview_token(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for c in raw.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_uppercase());
        }
    }
    out
}

fn is_overview_chrome_or_noise(tok: &str) -> bool {
    if tok.is_empty() {
        return true;
    }
    if tok.chars().all(|c| c.is_ascii_digit()) {
        return true;
    }
    HIDEOUT_OVERVIEW_CHROME_TOKENS.contains(&tok)
}

/// Match a single-token hideout status (`Locked` or `built`), tolerating observed
/// WinRT OCR noise such as `Lacked`, `Locket`, `Lockec`, `L0cked`.
fn match_single_status_token(tok: &str) -> Option<&'static str> {
    if tok.is_empty() {
        return None;
    }
    let skel = ocr_station_skeleton(tok, false);
    if skel == "LOCKED" {
        return Some(HIDEOUT_STATUS_LOCKED);
    }
    if (5..=7).contains(&tok.len())
        && tok.starts_with('L')
        && levenshtein_distance(&skel, "LOCKED") <= 1
    {
        return Some(HIDEOUT_STATUS_LOCKED);
    }
    if matches!(
        skel.as_str(),
        "BUILT"
            | "CONSTRUCTED"
            | "MAXED"
            | "WORKING"
            | "IDLE"
            | "STANDBY"
            | "COMPLETED"
            | "ACTIVE"
            | "INSTALLING"
    ) {
        return Some(HIDEOUT_STATUS_BUILT);
    }
    None
}

/// Match a 3-token `Ready to Upgrade` (or `Ready to Build`) phrase, tolerating
/// observed OCR noise such as `Real,' to Loarane` in full-frame captures.
fn match_ready_to_upgrade_phrase(t0: &str, t1: &str, t2: &str) -> bool {
    let s0 = ocr_station_skeleton(t0, false);
    let s1 = ocr_station_skeleton(t1, false);
    let s2 = ocr_station_skeleton(t2, false);

    let ready_ok = (3..=6).contains(&s0.len())
        && s0.starts_with('R')
        && (s0 == "READY" || s0 == "REAL" || s0 == "READ" || levenshtein_distance(&s0, "READY") <= 1);
    let to_ok = s1 == "TO" || s1 == "70" || s1 == "FOR";
    if !ready_ok || !to_ok {
        return false;
    }
    if s2 == "UPGRADE"
        || s2 == "BUILD"
        || levenshtein_distance(&s2, "UPGRADE") <= 2
        || levenshtein_distance(&s2, "BUILD") <= 1
    {
        return true;
    }
    // Tolerate heavily garbled "Upgrade" right after "Ready/Real to" (e.g. "Loarane").
    (5..=8).contains(&s2.len())
        && (s2.ends_with("ADE")
            || s2.ends_with("ANE")
            || s2.ends_with("AOE")
            || s2.ends_with("ACE")
            || s2.ends_with("RDE"))
}

fn match_station_word(tok: &str, expected: &str) -> bool {
    if tok == expected {
        return true;
    }
    let st = ocr_station_skeleton(tok, false);
    let se = ocr_station_skeleton(expected, false);
    if st == se {
        return true;
    }
    if se.len() >= 5 && st.len().abs_diff(se.len()) <= 1 && levenshtein_distance(&st, &se) <= 1 {
        return true;
    }
    false
}

/// Try matching a canonical station name starting at `tokens[start]`, allowing
/// interleaved status phrases and chrome/noise tokens between consecutive words
/// of a multi-word station name (as emitted by WinRT OCR on the bottom bar, e.g.
/// `"Air Filtering Locked Unit"` or `"Booze Lacked ENTER Generator"`).
///
/// Returns `(station_name, next_index, interleaved_status)`.
fn match_station_at<'a>(
    tokens: &'a [String],
    start: usize,
    ordered_stations: &[(&'static str, Vec<String>)],
) -> Option<(&'static str, usize, Option<&'static str>)> {
    for (station_name, words) in ordered_stations {
        if words.is_empty() || !match_station_word(&tokens[start], &words[0]) {
            continue;
        }
        let mut idx = start + 1;
        let mut wi = 1usize;
        let mut interleaved_status: Option<&'static str> = None;
        let mut ok = true;

        while wi < words.len() {
            let mut skipped = 0usize;
            let mut matched_word = false;
            while idx < tokens.len() && skipped <= 5 {
                if match_station_word(&tokens[idx], &words[wi]) {
                    idx += 1;
                    matched_word = true;
                    break;
                }
                if idx + 2 < tokens.len()
                    && match_ready_to_upgrade_phrase(
                        &tokens[idx],
                        &tokens[idx + 1],
                        &tokens[idx + 2],
                    )
                {
                    if interleaved_status.is_none() {
                        interleaved_status = Some(HIDEOUT_STATUS_READY_TO_UPGRADE);
                    }
                    idx += 3;
                    skipped += 1;
                    continue;
                }
                if let Some(st) = match_single_status_token(&tokens[idx]) {
                    if interleaved_status.is_none() {
                        interleaved_status = Some(st);
                    }
                    idx += 1;
                    skipped += 1;
                    continue;
                }
                if is_overview_chrome_or_noise(&tokens[idx]) {
                    idx += 1;
                    skipped += 1;
                    continue;
                }
                break;
            }
            if !matched_word {
                ok = false;
                break;
            }
            wi += 1;
        }

        if ok {
            return Some((*station_name, idx, interleaved_status));
        }
    }
    None
}

/// Parse station name -> status (`"Locked"` / `"Ready to Upgrade"` / `"built"`)
/// readings from hideout overview bottom-bar OCR text.
///
/// Tolerates observed WinRT OCR noise (`"Lacked"`, `"Locket"`, `"Lockec"` for
/// `"Locked"`, `"Real,' to Loarane"` for `"Ready to Upgrade"`), interleaved
/// station/status word order (`"Air Filtering Locked Unit"`), and UI chrome
/// words (`ENTER`, `BACK`, `FLEA`, `HANDBOOK`, `MAIN`, `MENU`, numbers).
///
/// Never emits a station without an explicit matched status, and never parses
/// or returns any station level.
pub fn parse_hideout_overview_statuses(raw: &str) -> Vec<HideoutStatusReading> {
    let tokens: Vec<String> = raw
        .split_whitespace()
        .map(normalize_overview_token)
        .filter(|t| !t.is_empty())
        .collect();
    if tokens.is_empty() {
        return Vec::new();
    }

    // Prefer longer multi-word station names first to avoid prefix collisions.
    let mut ordered_stations: Vec<(&'static str, Vec<String>)> = HIDEOUT_STATIONS
        .iter()
        .map(|&name| {
            let words = normalize_station_compare(name)
                .split_whitespace()
                .map(str::to_string)
                .collect::<Vec<_>>();
            (name, words)
        })
        .collect();
    ordered_stations.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then_with(|| b.0.len().cmp(&a.0.len())));

    let snippet = format_ocr_snippet(raw);
    let mut found: Vec<(&'static str, Option<&'static str>)> = Vec::new();
    let mut unassigned_statuses: Vec<&'static str> = Vec::new();
    let mut i = 0usize;

    while i < tokens.len() {
        if i + 2 < tokens.len()
            && match_ready_to_upgrade_phrase(&tokens[i], &tokens[i + 1], &tokens[i + 2])
        {
            if let Some(last) = found.last_mut() {
                if last.1.is_none() {
                    last.1 = Some(HIDEOUT_STATUS_READY_TO_UPGRADE);
                    i += 3;
                    continue;
                }
            }
            unassigned_statuses.push(HIDEOUT_STATUS_READY_TO_UPGRADE);
            i += 3;
            continue;
        }
        if let Some(st) = match_single_status_token(&tokens[i]) {
            if let Some(last) = found.last_mut() {
                if last.1.is_none() {
                    last.1 = Some(st);
                    i += 1;
                    continue;
                }
            }
            unassigned_statuses.push(st);
            i += 1;
            continue;
        }
        if is_overview_chrome_or_noise(&tokens[i]) {
            i += 1;
            continue;
        }
        if let Some((station_name, next_i, interleaved)) =
            match_station_at(&tokens, i, &ordered_stations)
        {
            let mut status = interleaved;
            let mut j = next_i;
            if status.is_none() {
                // Look ahead past chrome/noise tokens for an immediately attached status.
                let mut skipped = 0usize;
                while j < tokens.len() && skipped <= 3 {
                    if j + 2 < tokens.len()
                        && match_ready_to_upgrade_phrase(&tokens[j], &tokens[j + 1], &tokens[j + 2])
                    {
                        status = Some(HIDEOUT_STATUS_READY_TO_UPGRADE);
                        j += 3;
                        break;
                    }
                    if let Some(st) = match_single_status_token(&tokens[j]) {
                        status = Some(st);
                        j += 1;
                        break;
                    }
                    if is_overview_chrome_or_noise(&tokens[j]) {
                        j += 1;
                        skipped += 1;
                        continue;
                    }
                    break;
                }
                if status.is_none() {
                    j = next_i;
                }
            }
            found.push((station_name, status));
            i = j;
            continue;
        }
        i += 1;
    }

    // Full-frame OCR sometimes separates one wrapped status line to the end of
    // the text (e.g. Rest Space's "Ready to Upgrade" in the 20:12:05Z log).
    // Pair trailing unassigned statuses 1-to-1 when counts match exactly.
    let missing_indices: Vec<usize> = found
        .iter()
        .enumerate()
        .filter_map(|(idx, (_, st))| st.is_none().then_some(idx))
        .collect();
    if !missing_indices.is_empty() && missing_indices.len() == unassigned_statuses.len() {
        for (idx, st) in missing_indices.into_iter().zip(unassigned_statuses.into_iter()) {
            found[idx].1 = Some(st);
        }
    }

    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for (station, status_opt) in found {
        let Some(status) = status_opt else {
            continue;
        };
        if !seen.insert(station) {
            continue;
        }
        out.push(HideoutStatusReading {
            station: station.to_string(),
            status: status.to_string(),
            raw_ocr: snippet.clone(),
        });
    }
    out
}

// ---------- Windows in-memory WinRT OCR ----------

#[cfg(windows)]
mod winrt_ocr {
    use windows::core::HSTRING;
    use windows::Globalization::Language;
    use windows::Graphics::Imaging::{BitmapAlphaMode, BitmapPixelFormat, SoftwareBitmap};
    use windows::Media::Ocr::OcrEngine;
    use windows::Storage::Streams::DataWriter;

    #[derive(Clone, Debug)]
    pub struct OcrLinePos {
        pub text: String,
        pub y_center: f32,
    }

    pub struct Engine {
        inner: OcrEngine,
    }

    impl Engine {
        pub fn new() -> Result<Self, String> {
            let lang = Language::CreateLanguage(&HSTRING::from("en-US"))
                .map_err(|e| format!("Language(en-US): {}", e))?;
            if !OcrEngine::IsLanguageSupported(&lang)
                .map_err(|e| format!("IsLanguageSupported: {}", e))?
            {
                return Err("WinRT OCR en-US language pack unavailable".to_string());
            }
            let inner = OcrEngine::TryCreateFromLanguage(&lang)
                .map_err(|e| format!("TryCreateFromLanguage: {}", e))?;
            Ok(Self { inner })
        }

        pub fn recognize_bgra_lines(&self, bgra: &[u8], width: u32, height: u32) -> Result<Vec<OcrLinePos>, String> {
            if width == 0 || height == 0 {
                return Ok(Vec::new());
            }
            let expected = (width as usize)
                .checked_mul(height as usize)
                .and_then(|n| n.checked_mul(4))
                .ok_or_else(|| "image dimensions overflow".to_string())?;
            if bgra.len() < expected {
                return Err(format!("bgra buffer too short: {} < {}", bgra.len(), expected));
            }

            let writer = DataWriter::new().map_err(|e| format!("DataWriter::new: {}", e))?;
            writer
                .WriteBytes(&bgra[..expected])
                .map_err(|e| format!("WriteBytes: {}", e))?;
            let buffer = writer
                .DetachBuffer()
                .map_err(|e| format!("DetachBuffer: {}", e))?;
            let bitmap = SoftwareBitmap::CreateCopyWithAlphaFromBuffer(
                &buffer,
                BitmapPixelFormat::Bgra8,
                width as i32,
                height as i32,
                BitmapAlphaMode::Ignore,
            )
            .map_err(|e| format!("CreateCopyWithAlphaFromBuffer: {}", e))?;
            let result = self
                .inner
                .RecognizeAsync(&bitmap)
                .map_err(|e| format!("RecognizeAsync: {}", e))?
                .get()
                .map_err(|e| format!("RecognizeAsync.get: {}", e))?;

            let lines = result.Lines().map_err(|e| format!("Lines: {}", e))?;
            let count = lines.Size().map_err(|e| format!("Lines.Size: {}", e))?;
            let mut out = Vec::with_capacity(count as usize);
            for i in 0..count {
                let line = lines.GetAt(i).map_err(|e| format!("Lines.GetAt: {}", e))?;
                let text = line.Text().map_err(|e| format!("Line.Text: {}", e))?;
                let words = line.Words().map_err(|e| format!("Line.Words: {}", e))?;
                let wc = words.Size().map_err(|e| format!("Words.Size: {}", e))?;
                let mut y_min = f32::MAX;
                let mut y_max = f32::MIN;
                for j in 0..wc {
                    let w = words.GetAt(j).map_err(|e| format!("Words.GetAt: {}", e))?;
                    let br = w.BoundingRect().map_err(|e| format!("Word.BoundingRect: {}", e))?;
                    y_min = y_min.min(br.Y);
                    y_max = y_max.max(br.Y + br.Height);
                }
                let y_center = if wc > 0 { (y_min + y_max) * 0.5 } else { 0.0 };
                out.push(OcrLinePos {
                    text: text.to_string_lossy(),
                    y_center,
                });
            }
            Ok(out)
        }

        pub fn recognize_bgra(&self, bgra: &[u8], width: u32, height: u32) -> Result<String, String> {
            Ok(self
                .recognize_bgra_lines(bgra, width, height)?
                .into_iter()
                .map(|l| l.text)
                .collect::<Vec<_>>()
                .join("\n"))
        }
    }
}

/// Stitch multiple preprocessed equal-sized BGRA row images vertically onto a single
/// white canvas with vertical spacing `gap`, returning `(canvas_bgra, width, height, row_stride)`.
#[cfg(windows)]
fn stack_crops_vertically(rows: &[(Vec<u8>, u32, u32)], gap: u32) -> (Vec<u8>, u32, u32, u32) {
    let max_w = rows.iter().map(|r| r.1).max().unwrap_or(0);
    let max_h = rows.iter().map(|r| r.2).max().unwrap_or(0);
    if rows.is_empty() || max_w == 0 || max_h == 0 {
        return (Vec::new(), 0, 0, 0);
    }
    let row_stride = max_h + gap;
    let cw = max_w + gap * 2;
    let ch = gap + row_stride * (rows.len() as u32);
    let mut canvas = vec![255u8; (cw as usize) * (ch as usize) * 4];
    for (idx, (buf, w, h)) in rows.iter().enumerate() {
        let oy = gap + (idx as u32) * row_stride;
        let ox = gap;
        for y in 0..*h {
            let src_start = (y * *w * 4) as usize;
            let src_end = src_start + (*w * 4) as usize;
            let dst_start = (((oy + y) * cw + ox) * 4) as usize;
            let dst_end = dst_start + (*w * 4) as usize;
            canvas[dst_start..dst_end].copy_from_slice(&buf[src_start..src_end]);
        }
    }
    (canvas, cw, ch, row_stride)
}

#[derive(Debug)]
struct RecognizeError {
    reason: String,
    raw_ocr: Option<String>,
    is_worker_error: bool,
}

impl RecognizeError {
    fn worker(reason: impl Into<String>) -> Self {
        Self {
            reason: reason.into(),
            raw_ocr: None,
            is_worker_error: true,
        }
    }

    #[cfg_attr(not(windows), allow(dead_code))]
    fn discard(reason: impl Into<String>, raw_ocr: Option<String>) -> Self {
        Self {
            reason: reason.into(),
            raw_ocr,
            is_worker_error: false,
        }
    }
}

#[cfg(windows)]
fn recognize_bgra_with_engine(
    width: u32,
    height: u32,
    bgra: &[u8],
    screen: ScreenKind,
    engine: &winrt_ocr::Engine,
) -> Result<FrameRead, RecognizeError> {
    match screen {
        ScreenKind::Trading => {
            let layout = detect_strip_layout(width, height, bgra)
                .ok_or_else(|| RecognizeError::discard("could not detect TRADING strip layout", None))?;
            let s = layout.scale;
            let mut traders = Vec::with_capacity(TRADERS.len());
            let mut lls_count = 0usize;

            // 1. LL badge classification + padlock check + collect rep crops for single-pass OCR.
            let mut rep_rects: Vec<Rect> = Vec::with_capacity(TRADERS.len());
            let mut rep_crops: Vec<(Vec<u8>, u32, u32)> = Vec::with_capacity(TRADERS.len());
            let mut rep_row_trader_idx: Vec<usize> = Vec::with_capacity(TRADERS.len());

            for (i, &name) in TRADERS.iter().enumerate() {
                let card_x = layout.card_x0 + i as f32 * layout.card_stride;

                // Crop exact badge square directly from calibrated strip grid (immune to sky wash!).
                let badge_rect = Rect {
                    x: card_x.round().max(0.0) as u32,
                    y: (layout.strip_y0 as f32 + layout.badge_dy).round().max(0.0) as u32,
                    w: layout.badge_size.round().max(12.0) as u32,
                    h: layout.badge_size.round().max(12.0) as u32,
                };
                let (bluma, bw, bh) = extract_luma_crop(bgra, width, height, badge_rect);
                let ll = classify_ll_badge_luma(&bluma, bw, bh);
                if ll.is_some() {
                    lls_count += 1;
                }

                let locked = is_rep_row_padlock(bgra, width, height, card_x, &layout);
                if !locked {
                    let rep_rect = Rect {
                        x: (card_x + 48.0 * s).round().max(0.0) as u32,
                        y: (layout.strip_y0 as f32 + 169.0 * s).round().max(0.0) as u32,
                        w: (68.0 * s).round().max(16.0) as u32,
                        h: (24.0 * s).round().max(10.0) as u32,
                    };
                    // Contrast window (48, 158) keeps anti-aliased edges and inner loops of '8'/'9'
                    // intact on dark unselected trader cards (bg~10..15); previously (55, 185) caused
                    // WinRT OCR to drop Therapist's 0.80 ~94% of the time and misread Prapor's 0.90.
                    let crop = preprocess_crop_for_ocr(bgra, width, height, rep_rect, 2, 4, 48, 158);
                    if crop.1 > 0 && crop.2 > 0 {
                        rep_rects.push(rep_rect);
                        rep_crops.push(crop);
                        rep_row_trader_idx.push(i);
                    }
                }

                traders.push(TraderReading {
                    trader: name.to_string(),
                    ll,
                    rep: None,
                    locked,
                });
            }

            // 2. Single-pass WinRT OCR on stacked rep crops, mapped back to traders by Y coordinate.
            //    If any unlocked trader still fails to parse, retry ONLY those missed crops once
            //    with the legacy (55, 185) stretch window so normal frames incur zero extra OCR work.
            let mut reps_count = 0usize;
            if !rep_crops.is_empty() {
                let gap = 16u32;
                let run_rep_pass = |crops: &[(Vec<u8>, u32, u32)],
                                    trader_indices: &[usize],
                                    traders: &mut [TraderReading],
                                    reps_count: &mut usize|
                 -> Result<(), RecognizeError> {
                    let (canvas, cw, ch, row_stride) = stack_crops_vertically(crops, gap);
                    if cw == 0 || ch == 0 {
                        return Ok(());
                    }
                    let lines = engine
                        .recognize_bgra_lines(&canvas, cw, ch)
                        .map_err(RecognizeError::worker)?;
                    for line in lines {
                        let rel_y = line.y_center - gap as f32;
                        if rel_y < 0.0 || row_stride == 0 {
                            continue;
                        }
                        let slot = (rel_y / row_stride as f32).floor() as usize;
                        if slot < trader_indices.len() {
                            let ti = trader_indices[slot];
                            if traders[ti].rep.is_none() {
                                if let Some(v) = parse_rep_token(&line.text) {
                                    traders[ti].rep = Some(v);
                                    *reps_count += 1;
                                }
                            }
                        }
                    }
                    Ok(())
                };

                run_rep_pass(&rep_crops, &rep_row_trader_idx, &mut traders, &mut reps_count)?;

                let mut fb_crops = Vec::new();
                let mut fb_indices = Vec::new();
                for (&rect, &ti) in rep_rects.iter().zip(rep_row_trader_idx.iter()) {
                    if traders[ti].rep.is_none() {
                        let crop = preprocess_crop_for_ocr(bgra, width, height, rect, 2, 4, 55, 185);
                        if crop.1 > 0 && crop.2 > 0 {
                            fb_crops.push(crop);
                            fb_indices.push(ti);
                        }
                    }
                }
                if !fb_crops.is_empty() {
                    run_rep_pass(&fb_crops, &fb_indices, &mut traders, &mut reps_count)?;
                }
            }

            // 3. Wallet totals in the right-hand panel of the TRADING strip.
            let wallet_x0 = (layout.card_x0 + 9.0 * layout.card_stride + 120.0 * s)
                .round()
                .max(width as f32 * 0.65)
                .min((width.saturating_sub(10)) as f32) as u32;
            let wallet_x1 = (width as f32 * 0.945).round().max((wallet_x0 + 1) as f32) as u32;
            let wallet_y0 = (layout.strip_y0 as f32 + 52.0 * s).round().max(0.0) as u32;
            let wallet_h = (60.0 * s).round().max(24.0) as u32;
            let wallet_rect = Rect {
                x: wallet_x0,
                y: wallet_y0,
                w: wallet_x1.saturating_sub(wallet_x0),
                h: wallet_h,
            };
            let (wcrop, wcw, wch) =
                preprocess_crop_for_ocr(bgra, width, height, wallet_rect, 3, 18, 70, 210);
            let (wallet, wallet_raw_ocr) = if wcw > 0 && wch > 0 {
                let text = engine
                    .recognize_bgra(&wcrop, wcw, wch)
                    .map_err(RecognizeError::worker)?;
                // Always retain raw OCR text so truncation discards can log the snippet.
                (parse_wallet_text(&text), Some(text))
            } else {
                (None, None)
            };

            // 4. Player character level from the "Current attitude: [LL] LVL <N>" row
            //    (strictly above the "Next Loyalty Level" row). Locate the bright LL
            //    badge on that row and crop strictly the "LVL <N>" region immediately
            //    to its right so neither the badge nor the spent column degrades OCR.
            //    An unreadable level never blocks the TRADING read.
            let att_y0 = (layout.strip_y0 as f32 + 132.0 * s).round().max(0.0) as u32;
            let att_h = (36.0 * s).round().max(18.0) as u32;
            let att_x0 = (width as f32 * 0.72).round().max(0.0) as u32;
            let att_x1 = (width as f32 * 0.92).round().min(width as f32) as u32;
            let level = {
                let mut badge_left: Option<u32> = None;
                let mut badge_right: Option<u32> = None;
                let y_end = att_y0.saturating_add(att_h).min(height);
                let min_col_bright = (14.0 * s).round().max(6.0) as u32;
                let max_inner_gap = (6.0 * s).round().max(3.0) as u32;
                let mut x = att_x0;
                let mut in_badge = false;
                let mut last_bright_x = 0u32;
                while x < att_x1 {
                    let mut cnt = 0u32;
                    for y in att_y0..y_end {
                        if px_luma(bgra, width, x, y) >= 165 {
                            cnt += 1;
                        }
                    }
                    if cnt >= min_col_bright {
                        if !in_badge {
                            badge_left = Some(x);
                            in_badge = true;
                        }
                        last_bright_x = x;
                    } else if in_badge && x.saturating_sub(last_bright_x) > max_inner_gap {
                        badge_right = Some(last_bright_x);
                        break;
                    }
                    x += 1;
                }
                if badge_right.is_none() && in_badge {
                    badge_right = Some(last_bright_x);
                }

                let mut parsed_level = None;
                // Primary: tight crop immediately right of the LL badge ("LVL <N>"),
                // stopping before the attitude-arrow icon (which previously caused
                // WinRT OCR to misread "LVL 18" as "EVE 18" at 90*s on 2560x1440 frames).
                if let Some(bx) = badge_right {
                    let lx0 = bx.saturating_add((3.0 * s).round().max(2.0) as u32).min(width);
                    for &(w_factor, scale, lo, hi) in &[(70.0f32, 4usize, 70u8, 210u8), (62.0, 3, 55, 185)] {
                        if parsed_level.is_some() {
                            break;
                        }
                        let lw = (w_factor * s).round().max(36.0) as u32;
                        let level_rect = Rect {
                            x: lx0,
                            y: att_y0,
                            w: lw.min(width.saturating_sub(lx0)),
                            h: att_h,
                        };
                        let (lcrop, lcw, lch) =
                            preprocess_crop_for_ocr(bgra, width, height, level_rect, scale, 20, lo, hi);
                        if lcw > 0 && lch > 0 {
                            if let Ok(text) = engine.recognize_bgra(&lcrop, lcw, lch) {
                                parsed_level = parse_player_level_text(&text);
                            }
                        }
                    }
                }
                // Fallback: portrait-safe "Current attitude" line (excluding Next Loyalty Level
                // below and the operator portrait on full-frame captures).
                if parsed_level.is_none() {
                    let (fb_x0, fb_x1) = if let (Some(bl), Some(br)) = (badge_left, badge_right) {
                        (
                            bl.saturating_sub((160.0 * s).round() as u32),
                            br.saturating_add((180.0 * s).round() as u32).min(width),
                        )
                    } else {
                        (
                            (width as f32 * 0.68).round().max(0.0) as u32,
                            (width as f32 * 0.90).round().min(width as f32) as u32,
                        )
                    };
                    let level_rect = Rect {
                        x: fb_x0,
                        y: att_y0,
                        w: fb_x1.saturating_sub(fb_x0),
                        h: att_h,
                    };
                    let (lcrop, lcw, lch) =
                        preprocess_crop_for_ocr(bgra, width, height, level_rect, 3, 18, 70, 210);
                    if lcw > 0 && lch > 0 {
                        if let Ok(text) = engine.recognize_bgra(&lcrop, lcw, lch) {
                            parsed_level = parse_player_level_text(&text);
                        }
                    }
                }
                parsed_level
            };

            Ok(FrameRead::Trading(ParsedTrading {
                traders,
                wallet,
                wallet_raw_ocr,
                level,
                reps_count,
                lls_count,
            }))
        }
        ScreenKind::TaskDetail => {
            let strip_trader = detect_strip_layout(width, height, bgra)
                .and_then(|layout| detect_selected_trader_from_strip(bgra, width, height, &layout));

            let title_x0 = (width as f32 * 0.45).round() as u32;
            let title_x1 = (width as f32 * 0.93).round().min(width as f32) as u32;
            let title_y0 = (height as f32 * 0.20).round() as u32;
            let title_y1 = (height as f32 * 0.34).round().min(height as f32) as u32;
            let title_rect = Rect {
                x: title_x0,
                y: title_y0,
                w: title_x1.saturating_sub(title_x0),
                h: title_y1.saturating_sub(title_y0),
            };
            let (tcrop, tcw, tch) =
                preprocess_crop_for_ocr(bgra, width, height, title_rect, 2, 16, 70, 210);
            if tcw == 0 || tch == 0 {
                return Err(RecognizeError::discard("empty TASK_DETAIL title ROI", None));
            }
            let title_text = engine
                .recognize_bgra(&tcrop, tcw, tch)
                .map_err(RecognizeError::worker)?;

            let ctx_text = if strip_trader.is_none() {
                let ctx_y0 = (height as f32 * 0.16).round() as u32;
                let ctx_y1 = (height as f32 * 0.24).round().min(height as f32) as u32;
                let ctx_rect = Rect {
                    x: title_x0,
                    y: ctx_y0,
                    w: title_x1.saturating_sub(title_x0),
                    h: ctx_y1.saturating_sub(ctx_y0),
                };
                let (ccrop, ccw, cch) =
                    preprocess_crop_for_ocr(bgra, width, height, ctx_rect, 2, 16, 70, 210);
                if ccw > 0 && cch > 0 {
                    engine.recognize_bgra(&ccrop, ccw, cch).ok()
                } else {
                    None
                }
            } else {
                None
            };

            let mut reading = parse_task_detail_text(&title_text, ctx_text.as_deref(), strip_trader)
                .ok_or_else(|| {
                    RecognizeError::discard(
                        "could not parse quest title or trader from TASK_DETAIL region",
                        Some(title_text.clone()),
                    )
                })?;
            // Best-effort objectives body (v2.11): the panel below the title
            // holds the objective lines (the only place daily objectives
            // exist). Failure or an empty parse never blocks the reading.
            let body_y0 = (height as f32 * 0.36).round() as u32;
            let body_y1 = (height as f32 * 0.80).round().min(height as f32) as u32;
            let body_rect = Rect {
                x: title_x0,
                y: body_y0,
                w: title_x1.saturating_sub(title_x0),
                h: body_y1.saturating_sub(body_y0),
            };
            let (bcrop, bcw, bch) =
                preprocess_crop_for_ocr(bgra, width, height, body_rect, 2, 16, 70, 210);
            if bcw > 0 && bch > 0 {
                if let Ok(body_text) = engine.recognize_bgra(&bcrop, bcw, bch) {
                    reading.objectives = parse_task_objectives_text(&body_text, &reading.name);
                }
            }
            Ok(FrameRead::TaskDetail(reading))
        }
        ScreenKind::TasksList => {
            let strip_trader = detect_strip_layout(width, height, bgra)
                .and_then(|layout| detect_selected_trader_from_strip(bgra, width, height, &layout));

            let list_x0 = (width as f32 * 0.03).round() as u32;
            let list_x1 = (width as f32 * 0.50).round().min(width as f32) as u32;
            let list_y0 = (height as f32 * 0.20).round() as u32;
            let list_y1 = (height as f32 * 0.88).round().min(height as f32) as u32;
            let list_rect = Rect {
                x: list_x0,
                y: list_y0,
                w: list_x1.saturating_sub(list_x0),
                h: list_y1.saturating_sub(list_y0),
            };
            let (lcrop, lcw, lch) =
                preprocess_crop_for_ocr(bgra, width, height, list_rect, 2, 16, 70, 210);
            if lcw == 0 || lch == 0 {
                return Err(RecognizeError::discard("empty TASKS_LIST ROI", None));
            }
            let list_text = engine
                .recognize_bgra(&lcrop, lcw, lch)
                .map_err(RecognizeError::worker)?;
            let readings = parse_tasks_list_text(&list_text, strip_trader);
            if readings.is_empty() {
                return Err(RecognizeError::discard(
                    "could not parse any legible quest titles from TASKS_LIST region",
                    Some(list_text.clone()),
                ));
            }
            Ok(FrameRead::TasksList(ParsedTasks {
                readings,
                raw_ocr: Some(list_text),
            }))
        }
        ScreenKind::Hideout => {
            // 1. Overview bottom bar: ALWAYS extract station -> status (never levels).
            let bar_y0 = (height as f32 * 0.87).round() as u32;
            let bar_y1 = (height as f32 * 0.97).round().min(height as f32) as u32;
            let bar_rect = Rect {
                x: 0,
                y: bar_y0,
                w: width,
                h: bar_y1.saturating_sub(bar_y0),
            };
            let (bcrop, bcw, bch) =
                preprocess_crop_for_ocr(bgra, width, height, bar_rect, 2, 16, 65, 205);
            let bar_text = if bcw > 0 && bch > 0 {
                engine
                    .recognize_bgra(&bcrop, bcw, bch)
                    .map_err(RecognizeError::worker)?
            } else {
                String::new()
            };
            let statuses = parse_hideout_overview_statuses(&bar_text);

            // 2. Levels come ONLY from a right-side station detail panel's header
            //    icon badge numeral — NEVER from the panel footer "LEVEL N" tab
            //    and NEVER from overview/bottom-bar icon numerals.
            let mut levels = Vec::new();
            let mut detail_raw = String::new();
            if let Some(panel) =
                crate::capture::find_hideout_detail_panel_rect(width, height, bgra)
            {
                let (reading_opt, raw) =
                    recognize_hideout_detail_panel_rect(bgra, width, height, panel, engine)?;
                detail_raw = raw;
                if let Some(reading) = reading_opt {
                    levels.push(reading);
                }
            }

            let raw_ocr = match (detail_raw.trim().is_empty(), bar_text.trim().is_empty()) {
                (true, true) => None,
                (false, true) => Some(detail_raw),
                (true, false) => Some(bar_text),
                (false, false) => Some(format!("{} || {}", detail_raw, bar_text)),
            };

            if levels.is_empty() && statuses.is_empty() {
                return Err(RecognizeError::discard(
                    "could not parse hideout station level or status from HIDEOUT screen",
                    raw_ocr,
                ));
            }
            Ok(FrameRead::Hideout(HideoutFrameRead {
                levels,
                statuses,
                raw_ocr,
            }))
        }
        ScreenKind::Character => {
            // Confirm Character screen header via the top tab strip + BACK button.
            // SCOPE IS LEVEL ONLY: no wallet figures exist on any Character tab.
            let tab_rect = Rect {
                x: 0,
                y: 0,
                w: (width as f32 * 0.78).round() as u32,
                h: (height as f32 * 0.045).round().max(20.0) as u32,
            };
            let back_rect = Rect {
                x: (width as f32 * 0.90).round() as u32,
                y: 0,
                w: (width as f32 * 0.095).round().max(20.0) as u32,
                h: (height as f32 * 0.045).round().max(20.0) as u32,
            };
            let (tbcrop, tbcw, tbch) =
                preprocess_crop_for_ocr(bgra, width, height, tab_rect, 2, 12, 70, 210);
            let (bkcrop, bkcw, bkch) =
                preprocess_crop_for_ocr(bgra, width, height, back_rect, 2, 12, 70, 210);
            let tab_text = if tbcw > 0 && tbch > 0 {
                engine
                    .recognize_bgra(&tbcrop, tbcw, tbch)
                    .map_err(RecognizeError::worker)?
            } else {
                String::new()
            };
            let back_text = if bkcw > 0 && bkch > 0 {
                engine
                    .recognize_bgra(&bkcrop, bkcw, bkch)
                    .map_err(RecognizeError::worker)?
            } else {
                String::new()
            };
            if !is_character_header_text(&tab_text, &back_text) {
                return Err(RecognizeError::discard(
                    "could not verify CHARACTER tab strip / BACK header",
                    Some(format!("{} | {}", tab_text, back_text)),
                ));
            }

            // 1. Try SKILLS header: current level numeral beside faction logo
            //    (strictly excluding far-right next-level numeral) + "current: <EXP>"
            //    + "remaining: <n>".
            let sk_lvl_rect = Rect {
                x: (width as f32 * 0.123).round() as u32,
                y: (height as f32 * 0.115).round() as u32,
                w: (width as f32 * 0.055).round().max(24.0) as u32,
                h: (height as f32 * 0.072).round().max(24.0) as u32,
            };
            let sk_cur_rect = Rect {
                x: (width as f32 * 0.175).round() as u32,
                y: (height as f32 * 0.150).round() as u32,
                w: (width as f32 * 0.160).round().max(40.0) as u32,
                h: (height as f32 * 0.036).round().max(18.0) as u32,
            };
            let sk_rem_rect = Rect {
                x: (width as f32 * 0.680).round() as u32,
                y: (height as f32 * 0.150).round() as u32,
                w: (width as f32 * 0.145).round().max(40.0) as u32,
                h: (height as f32 * 0.036).round().max(18.0) as u32,
            };
            let (scc, scw, sch) =
                preprocess_crop_for_ocr(bgra, width, height, sk_cur_rect, 3, 16, 50, 175);
            let (src, srw, srh) =
                preprocess_crop_for_ocr(bgra, width, height, sk_rem_rect, 3, 16, 50, 175);
            let sk_cur_text = if scw > 0 && sch > 0 {
                engine
                    .recognize_bgra(&scc, scw, sch)
                    .map_err(RecognizeError::worker)?
            } else {
                String::new()
            };
            let sk_rem_text = if srw > 0 && srh > 0 {
                engine
                    .recognize_bgra(&src, srw, srh)
                    .map_err(RecognizeError::worker)?
            } else {
                String::new()
            };
            let mut sk_lvl_text = String::new();
            for &(scale, pad) in &[(1usize, 28usize), (2, 32)] {
                let (slc, slw, slh) =
                    preprocess_crop_for_ocr(bgra, width, height, sk_lvl_rect, scale, pad, 70, 210);
                if slw > 0 && slh > 0 {
                    let t = engine
                        .recognize_bgra(&slc, slw, slh)
                        .map_err(RecognizeError::worker)?;
                    if parse_character_level_numeral(&t).is_some() {
                        sk_lvl_text = t;
                        break;
                    }
                    if sk_lvl_text.is_empty() {
                        sk_lvl_text = t;
                    }
                }
            }
            if let Some(reading) =
                parse_character_skills_text(&sk_lvl_text, &sk_cur_text, &sk_rem_text)
            {
                return Ok(FrameRead::Character(reading));
            }

            // 2. Try OVERALL tab: big level numeral top-left beside faction logo
            //    + bottom-left "EXP+ <EXP>".
            let ov_lvl_rect = Rect {
                x: (width as f32 * 0.045).round() as u32,
                y: (height as f32 * 0.055).round() as u32,
                w: (width as f32 * 0.070).round().max(24.0) as u32,
                h: (height as f32 * 0.077).round().max(24.0) as u32,
            };
            let ov_exp_rect = Rect {
                x: (width as f32 * 0.115).round() as u32,
                y: (height as f32 * 0.832).round() as u32,
                w: (width as f32 * 0.130).round().max(40.0) as u32,
                h: (height as f32 * 0.040).round().max(18.0) as u32,
            };
            let (olc, olw, olh) =
                preprocess_crop_for_ocr(bgra, width, height, ov_lvl_rect, 2, 16, 70, 210);
            let (oec, oew, oeh) =
                preprocess_crop_for_ocr(bgra, width, height, ov_exp_rect, 3, 16, 65, 200);
            let ov_lvl_text = if olw > 0 && olh > 0 {
                engine
                    .recognize_bgra(&olc, olw, olh)
                    .map_err(RecognizeError::worker)?
            } else {
                String::new()
            };
            let ov_exp_text = if oew > 0 && oeh > 0 {
                engine
                    .recognize_bgra(&oec, oew, oeh)
                    .map_err(RecognizeError::worker)?
            } else {
                String::new()
            };
            if let Some(reading) = parse_character_overall_text(&ov_lvl_text, &ov_exp_text) {
                return Ok(FrameRead::Character(reading));
            }

            Err(RecognizeError::discard(
                "could not parse player level from CHARACTER screen",
                Some(format!(
                    "ov=({}|{}) sk=({}|{}|{})",
                    ov_lvl_text, ov_exp_text, sk_lvl_text, sk_cur_text, sk_rem_text
                )),
            ))
        }
        ScreenKind::Stash => {
            // STASH screen currency totals live in the top-right band
            // (position varies slightly by resolution/aspect ratio, so scan a widened
            // proportional ROI reaching all the way to the top and right edges).
            let label = screen.as_str();
            let rx = ((width as u64) * 55 / 100) as u32;
            let ry = 0;
            let rw = width.saturating_sub(rx);
            let rh = (((height as u64) * 18 / 100) as u32)
                .max(80)
                .min(height.saturating_sub(ry));
            let rect = Rect { x: rx, y: ry, w: rw, h: rh };
            let (crop, cw, ch) = preprocess_crop_for_ocr(bgra, width, height, rect, 2, 16, 70, 210);
            if cw == 0 || ch == 0 {
                return Err(RecognizeError::discard(
                    format!("empty {} wallet ROI", label),
                    None,
                ));
            }
            let text = engine
                .recognize_bgra(&crop, cw, ch)
                .map_err(RecognizeError::worker)?;
            let partial = parse_wallet_partial_text(&text);
            if partial.is_empty() {
                return Err(RecognizeError::discard(
                    format!("could not parse RUB/EUR/USD wallet totals from {} region", label),
                    Some(text.clone()),
                ));
            }
            Ok(FrameRead::Stash(partial, Some(text)))
        }
    }
}

#[derive(Debug)]
enum FrameRead {
    Trading(ParsedTrading),
    TaskDetail(QuestNameReading),
    TasksList(ParsedTasks),
    Hideout(HideoutFrameRead),
    Character(CharacterReading),
    Stash(PartialWallet, Option<String>),
}

#[cfg(windows)]
fn recognize_character_frame_inner(
    width: u32,
    height: u32,
    bgra: &[u8],
) -> Result<CharacterReading, RecognizeError> {
    let engine = winrt_ocr::Engine::new().map_err(RecognizeError::worker)?;
    match recognize_bgra_with_engine(width, height, bgra, ScreenKind::Character, &engine)? {
        FrameRead::Character(r) => Ok(r),
        _ => unreachable!(),
    }
}

#[cfg(not(windows))]
fn recognize_character_frame_inner(
    _width: u32,
    _height: u32,
    _bgra: &[u8],
) -> Result<CharacterReading, RecognizeError> {
    Err(RecognizeError::worker("OCR backend unavailable on non-Windows platform"))
}

/// Run real OCR recognition on an in-memory CHARACTER frame (level & EXP only;
/// no wallet figures exist on any Character tab in the game UI).
pub fn recognize_character_frame(
    width: u32,
    height: u32,
    bgra: &[u8],
) -> Result<CharacterReading, String> {
    recognize_character_frame_inner(width, height, bgra).map_err(|e| match e.raw_ocr {
        Some(raw) => format!("{} (ocr=\"{}\")", e.reason, format_ocr_snippet(&raw)),
        None => e.reason,
    })
}

#[cfg(windows)]
fn recognize_trading_frame_inner(width: u32, height: u32, bgra: &[u8]) -> Result<ParsedTrading, RecognizeError> {
    let engine = winrt_ocr::Engine::new().map_err(RecognizeError::worker)?;
    match recognize_bgra_with_engine(width, height, bgra, ScreenKind::Trading, &engine)? {
        FrameRead::Trading(t) => Ok(t),
        _ => unreachable!(),
    }
}

#[cfg(windows)]
fn recognize_wallet_only_frame_inner(
    width: u32,
    height: u32,
    bgra: &[u8],
    screen: ScreenKind,
) -> Result<(PartialWallet, Option<String>), RecognizeError> {
    let engine = winrt_ocr::Engine::new().map_err(RecognizeError::worker)?;
    match recognize_bgra_with_engine(width, height, bgra, screen, &engine)? {
        FrameRead::Stash(w, raw_ocr) => Ok((w, raw_ocr)),
        _ => unreachable!(),
    }
}

#[cfg(windows)]
fn recognize_stash_frame_inner(width: u32, height: u32, bgra: &[u8]) -> Result<(PartialWallet, Option<String>), RecognizeError> {
    recognize_wallet_only_frame_inner(width, height, bgra, ScreenKind::Stash)
}

#[cfg(windows)]
fn recognize_task_detail_frame_inner(
    width: u32,
    height: u32,
    bgra: &[u8],
) -> Result<QuestNameReading, RecognizeError> {
    let engine = winrt_ocr::Engine::new().map_err(RecognizeError::worker)?;
    match recognize_bgra_with_engine(width, height, bgra, ScreenKind::TaskDetail, &engine)? {
        FrameRead::TaskDetail(r) => Ok(r),
        _ => unreachable!(),
    }
}

#[cfg(windows)]
fn recognize_tasks_list_frame_inner(
    width: u32,
    height: u32,
    bgra: &[u8],
) -> Result<ParsedTasks, RecognizeError> {
    let engine = winrt_ocr::Engine::new().map_err(RecognizeError::worker)?;
    match recognize_bgra_with_engine(width, height, bgra, ScreenKind::TasksList, &engine)? {
        FrameRead::TasksList(t) => Ok(t),
        _ => unreachable!(),
    }
}

#[cfg(not(windows))]
fn recognize_trading_frame_inner(_width: u32, _height: u32, _bgra: &[u8]) -> Result<ParsedTrading, RecognizeError> {
    Err(RecognizeError::worker("OCR backend unavailable on non-Windows platform"))
}

#[cfg(not(windows))]
fn recognize_wallet_only_frame_inner(
    _width: u32,
    _height: u32,
    _bgra: &[u8],
    _screen: ScreenKind,
) -> Result<(PartialWallet, Option<String>), RecognizeError> {
    Err(RecognizeError::worker("OCR backend unavailable on non-Windows platform"))
}

#[cfg(not(windows))]
fn recognize_stash_frame_inner(_width: u32, _height: u32, _bgra: &[u8]) -> Result<(PartialWallet, Option<String>), RecognizeError> {
    Err(RecognizeError::worker("OCR backend unavailable on non-Windows platform"))
}

#[cfg(not(windows))]
fn recognize_task_detail_frame_inner(
    _width: u32,
    _height: u32,
    _bgra: &[u8],
) -> Result<QuestNameReading, RecognizeError> {
    Err(RecognizeError::worker("OCR backend unavailable on non-Windows platform"))
}

#[cfg(not(windows))]
fn recognize_tasks_list_frame_inner(
    _width: u32,
    _height: u32,
    _bgra: &[u8],
) -> Result<ParsedTasks, RecognizeError> {
    Err(RecognizeError::worker("OCR backend unavailable on non-Windows platform"))
}

/// Run real OCR recognition on an in-memory TRADING frame (PNG fixtures or live WGC frame).
pub fn recognize_trading_frame(width: u32, height: u32, bgra: &[u8]) -> Result<ParsedTrading, String> {
    recognize_trading_frame_inner(width, height, bgra).map_err(|e| e.reason)
}

/// Run real OCR recognition on an in-memory STASH frame.
pub fn recognize_stash_frame(width: u32, height: u32, bgra: &[u8]) -> Result<Wallet, String> {
    recognize_stash_frame_inner(width, height, bgra)
        .map_err(|e| e.reason)
        .and_then(|(w, _)| {
            w.as_wallet()
                .ok_or_else(|| "could not parse RUB/EUR/USD wallet totals from STASH region".to_string())
        })
}

/// Run real OCR recognition on an in-memory TASK_DETAIL frame.
pub fn recognize_task_detail_frame(
    width: u32,
    height: u32,
    bgra: &[u8],
) -> Result<QuestNameReading, String> {
    recognize_task_detail_frame_inner(width, height, bgra).map_err(|e| e.reason)
}

#[cfg(windows)]
fn recognize_hideout_frame_inner(
    width: u32,
    height: u32,
    bgra: &[u8],
) -> Result<HideoutFrameRead, RecognizeError> {
    let engine = winrt_ocr::Engine::new().map_err(RecognizeError::worker)?;
    match recognize_bgra_with_engine(width, height, bgra, ScreenKind::Hideout, &engine)? {
        FrameRead::Hideout(read) => Ok(read),
        _ => unreachable!(),
    }
}

#[cfg(not(windows))]
fn recognize_hideout_frame_inner(
    _width: u32,
    _height: u32,
    _bgra: &[u8],
) -> Result<HideoutFrameRead, RecognizeError> {
    Err(RecognizeError::worker("OCR backend unavailable on non-Windows platform"))
}

/// Check whether raw OCR text from an unclassified screen contains any known
/// canonical hideout station name (word-bounded, case-insensitive, OCR-skeleton
/// tolerant for `0/O`, `1/I`, `5/S`, `8/B`).
///
/// Excludes `"Stash"` because the Stash/Character/Trading screens show `"STASH"`
/// frequently and would drown out real hideout near-misses.
pub fn find_hideout_station_mention(raw: &str) -> Option<&'static str> {
    let norm = normalize_station_compare(raw);
    if norm.is_empty() {
        return None;
    }
    let padded = format!(" {} ", norm);
    for &st in &HIDEOUT_STATIONS {
        if st == "Stash" {
            continue;
        }
        let target = normalize_station_compare(st);
        let needle = format!(" {} ", target);
        if padded.contains(&needle) {
            return Some(st);
        }
    }
    let skel = ocr_station_skeleton(&norm, false);
    let skel_padded = format!(" {} ", skel);
    for &st in &HIDEOUT_STATIONS {
        if st == "Stash" {
            continue;
        }
        let target = ocr_station_skeleton(&normalize_station_compare(st), false);
        let needle = format!(" {} ", target);
        if skel_padded.contains(&needle) {
            return Some(st);
        }
    }
    None
}

/// Format a `HIDEOUT-MISS` diagnostic line for `capture.log`.
pub fn format_hideout_miss_line(captured_utc: &str, station: &str, raw_ocr: &str) -> String {
    format!(
        "{} HIDEOUT-MISS station=\"{}\" ocr=\"{}\"",
        captured_utc,
        format_ocr_snippet(station),
        format_ocr_snippet(raw_ocr)
    )
}

/// Downscale a BGRA8 frame to grayscale-BGRA capped at `max_w` pixels wide for fast
/// in-memory WinRT OCR probing of unclassified screens.
#[cfg(windows)]
fn downscale_bgra_for_probe(bgra: &[u8], width: u32, height: u32, max_w: u32) -> (Vec<u8>, u32, u32) {
    let w = width as usize;
    let h = height as usize;
    if w == 0 || h == 0 || bgra.len() < w * h * 4 {
        return (Vec::new(), 0, 0);
    }
    let (tw, th) = if width > max_w {
        let nw = max_w as usize;
        let nh = ((h * nw) / w).max(1);
        (nw, nh)
    } else {
        (w, h)
    };
    let pad = 8usize;
    let ow = tw + pad * 2;
    let oh = th + pad * 2;
    let mut out = vec![255u8; ow * oh * 4];
    for ty in 0..th {
        let y0 = (ty * h) / th;
        let y1 = (((ty + 1) * h) / th).max(y0 + 1).min(h);
        for tx in 0..tw {
            let x0 = (tx * w) / tw;
            let x1 = (((tx + 1) * w) / tw).max(x0 + 1).min(w);
            let mut sum = 0u32;
            let mut cnt = 0u32;
            for sy in y0..y1 {
                for sx in x0..x1 {
                    sum += px_luma(bgra, width, sx as u32, sy as u32) as u32;
                    cnt += 1;
                }
            }
            let lum = (sum / cnt.max(1)) as f32;
            // Contrast-stretch bright-on-dark UI text to dark-on-white (matching
            // preprocess_crop_for_ocr) so WinRT OCR reliably reads panel headers.
            let norm = ((lum - 70.0) / 140.0).clamp(0.0, 1.0);
            let ink = ((1.0 - norm) * 255.0).round() as u8;
            let di = ((ty + pad) * ow + (tx + pad)) * 4;
            out[di] = ink;
            out[di + 1] = ink;
            out[di + 2] = ink;
            out[di + 3] = 255;
        }
    }
    (out, ow as u32, oh as u32)
}

/// Probe an unclassified frame for known hideout station names.
/// When a station name is found in OCR, logs a `HIDEOUT-MISS` line to
/// `<data_dir>/capture.log` and returns `Some((station, snippet))`.
pub fn log_hideout_miss_if_found(
    data_dir: &Path,
    width: u32,
    height: u32,
    bgra: &[u8],
    captured_utc: &str,
) -> Option<(&'static str, String)> {
    #[cfg(windows)]
    {
        let (probe_buf, pw, ph) = downscale_bgra_for_probe(bgra, width, height, 1280);
        if pw == 0 || ph == 0 {
            return None;
        }
        let engine = winrt_ocr::Engine::new().ok()?;
        let text = engine.recognize_bgra(&probe_buf, pw, ph).ok()?;
        let station = find_hideout_station_mention(&text)?;
        let snippet = format_ocr_snippet(&text);
        append_capture_log(data_dir, &format_hideout_miss_line(captured_utc, station, &snippet));
        Some((station, snippet))
    }
    #[cfg(not(windows))]
    {
        let _ = (data_dir, width, height, bgra, captured_utc);
        None
    }
}

/// Extract a station + current badge level from a Hideout detail panel rect
/// `(px, py, pw, _ph)`.
///
/// Header coordinates are expressed as fractions of `pw` (NOT `ph`) because
/// the EFT station header has fixed aspect ratio regardless of whether the body
/// has a Production list (tall, e.g. Intelligence Center) or bonuses only
/// (short, e.g. Rest Space). The footer `"LEVEL N"` tab is physically excluded
/// from every crop and can NEVER be read.
#[cfg(windows)]
fn recognize_hideout_detail_panel_rect(
    bgra: &[u8],
    width: u32,
    height: u32,
    panel: (u32, u32, u32, u32),
    engine: &winrt_ocr::Engine,
) -> Result<(Option<HideoutLevelReading>, String), RecognizeError> {
    let (px, py, pw, _ph) = panel;
    let pw_f = pw as f32;

    // 1. Primary: tight station title + tight icon badge numeral crops.
    let title_rect = Rect {
        x: (px as f32 + pw_f * 0.112).round() as u32,
        y: (py as f32 + pw_f * 0.025).round() as u32,
        w: (pw_f * 0.768).round() as u32,
        h: (pw_f * 0.080).round() as u32,
    };
    let badge_rect = Rect {
        x: (px as f32 + pw_f * 0.055).round() as u32,
        y: (py as f32 + pw_f * 0.076).round() as u32,
        w: (pw_f * 0.054).round() as u32,
        h: (pw_f * 0.042).round() as u32,
    };

    let (tcrop, tcw, tch) =
        preprocess_crop_for_ocr(bgra, width, height, title_rect, 2, 16, 70, 210);
    let (bcrop, bcw, bch) =
        preprocess_crop_for_ocr(bgra, width, height, badge_rect, 4, 16, 70, 210);

    let mut detail_raw = String::new();
    if tcw > 0 && tch > 0 && bcw > 0 && bch > 0 {
        let title_text = engine
            .recognize_bgra(&tcrop, tcw, tch)
            .map_err(RecognizeError::worker)?;
        let badge_text = engine
            .recognize_bgra(&bcrop, bcw, bch)
            .map_err(RecognizeError::worker)?;
        detail_raw = format!("{} | {}", title_text, badge_text);
        if let Some(reading) = parse_hideout_detail_text(&title_text, &badge_text) {
            return Ok((Some(reading), detail_raw));
        }
    }

    // 2. Fallback: single combined HEADER-only crop (y <= py + 0.132*pw — still
    //    physically far above the footer "LEVEL N" tab).
    let combo_rect = Rect {
        x: px,
        y: py,
        w: (pw_f * 0.72).round() as u32,
        h: (pw_f * 0.132).round() as u32,
    };
    let (ccrop, ccw, cch) =
        preprocess_crop_for_ocr(bgra, width, height, combo_rect, 2, 16, 70, 210);
    if ccw > 0 && cch > 0 {
        let combo_text = engine.recognize_bgra(&ccrop, ccw, cch).unwrap_or_default();
        if !combo_text.trim().is_empty() {
            detail_raw = combo_text.clone();
        }
        if let Some(reading) = parse_hideout_detail_text(&combo_text, "") {
            return Ok((Some(reading), detail_raw));
        }
    }

    Ok((None, detail_raw))
}

/// Run real OCR recognition on a cropped Hideout station detail panel image
/// (e.g. a panel-only reference fixture). Reads ONLY the header station title
/// and icon badge numeral — NEVER the panel footer `"LEVEL N"`.
pub fn recognize_hideout_detail_panel(
    width: u32,
    height: u32,
    bgra: &[u8],
) -> Result<HideoutLevelReading, String> {
    #[cfg(windows)]
    {
        let engine = winrt_ocr::Engine::new()?;
        let (reading, raw) =
            recognize_hideout_detail_panel_rect(bgra, width, height, (0, 0, width, height), &engine)
                .map_err(|e| e.reason)?;
        reading.ok_or_else(|| {
            format!(
                "could not parse hideout station title and icon badge from panel (ocr=\"{}\")",
                format_ocr_snippet(&raw)
            )
        })
    }
    #[cfg(not(windows))]
    {
        let _ = (width, height, bgra);
        Err("OCR backend unavailable on non-Windows platform".to_string())
    }
}

/// Run real OCR recognition on an in-memory HIDEOUT frame (detail levels).
pub fn recognize_hideout_frame(
    width: u32,
    height: u32,
    bgra: &[u8],
) -> Result<Vec<HideoutLevelReading>, String> {
    recognize_hideout_frame_inner(width, height, bgra)
        .map(|read| read.levels)
        .map_err(|e| e.reason)
}

/// Run real OCR recognition on an in-memory HIDEOUT frame returning both
/// detail-panel levels and overview bottom-bar statuses.
pub fn recognize_hideout_frame_full(
    width: u32,
    height: u32,
    bgra: &[u8],
) -> Result<HideoutFrameRead, String> {
    recognize_hideout_frame_inner(width, height, bgra).map_err(|e| e.reason)
}

/// Run real OCR recognition on an in-memory TASKS_LIST frame.
pub fn recognize_tasks_list_frame(
    width: u32,
    height: u32,
    bgra: &[u8],
) -> Result<Vec<QuestNameReading>, String> {
    recognize_tasks_list_frame_inner(width, height, bgra)
        .map(|p| p.readings)
        .map_err(|e| e.reason)
}

// ---------- State updates & capture.log ----------

pub(crate) fn append_capture_log(data_dir: &Path, line: &str) {
    let _ = std::fs::create_dir_all(data_dir);
    let path = data_dir.join("capture.log");
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "{}", line);
    }
}

fn rep_eq(a: Option<f64>, b: Option<f64>) -> bool {
    match (a, b) {
        (Some(x), Some(y)) => (x - y).abs() < 1e-4,
        (None, None) => true,
        _ => false,
    }
}

fn format_ll(ll: Option<i64>) -> &'static str {
    match ll {
        Some(1) => "I",
        Some(2) => "II",
        Some(3) => "III",
        Some(4) => "IV",
        _ => "?",
    }
}

/// Apply a validated TRADING read to `manual`.
/// Returns `(standings_changed, wallet_changed)`.
/// Preserves existing `ll` when `reading.ll` is `None`.
pub fn apply_trading_to_manual(
    manual: &mut Manual,
    parsed: &ParsedTrading,
    captured_utc: &str,
) -> (bool, bool) {
    let (sc, wc, _lc) = apply_trading_to_manual_full(manual, parsed, captured_utc, true);
    (sc, wc)
}

/// Apply a validated TRADING read to `manual`, returning
/// `(standings_changed, wallet_changed, level_changed)`.
/// When `write_wallet` is `false`, `manual.wallet` is left untouched.
pub fn apply_trading_to_manual_full(
    manual: &mut Manual,
    parsed: &ParsedTrading,
    captured_utc: &str,
    write_wallet: bool,
) -> (bool, bool, bool) {
    let mut standings_changed = false;
    for r in &parsed.traders {
        // Never touch a trader if neither rep nor ll was read (e.g. locked Ref with None/None).
        if r.rep.is_none() && r.ll.is_none() {
            continue;
        }
        // Per-trader defense-in-depth bounds check: skip only the bad reading.
        if let Some(rep) = r.rep {
            if !is_valid_rep_value(rep) {
                continue;
            }
        }
        if let Some(ll) = r.ll {
            if !is_valid_ll_value(ll) {
                continue;
            }
        }
        let existing_key = manual
            .trader_state
            .keys()
            .find(|k| k.eq_ignore_ascii_case(&r.trader))
            .cloned();
        let cur = existing_key
            .as_deref()
            .and_then(|k| manual.trader_state.get(k))
            .cloned()
            .unwrap_or_default();

        let new_rep = if r.rep.is_some() { r.rep } else { cur.rep };
        // Preserve existing LL if badge could not be read confidently!
        let new_ll = if r.ll.is_some() { r.ll } else { cur.ll };

        if new_ll != cur.ll || !rep_eq(new_rep, cur.rep) {
            if let Some(old_k) = existing_key {
                if old_k != r.trader {
                    manual.trader_state.remove(&old_k);
                }
            }
            manual.trader_state.insert(
                r.trader.clone(),
                TraderState {
                    ll: new_ll,
                    rep: new_rep,
                    captured_utc: Some(captured_utc.to_string()),
                },
            );
            standings_changed = true;
        }
    }

    let wallet_changed = if write_wallet {
        if let Some(w) = &parsed.wallet {
            apply_wallet_to_manual(manual, w, captured_utc)
        } else {
            false
        }
    } else {
        false
    };

    let level_changed = if let Some(lv) = parsed.level {
        apply_captured_level_to_manual(manual, lv, captured_utc)
    } else {
        false
    };

    (standings_changed, wallet_changed, level_changed)
}

/// Apply a sanity-checked captured player level (`1..=79`) to `manual.level_captured`.
/// Returns `true` iff the stored captured level value changed.
pub fn apply_captured_level_to_manual(
    manual: &mut Manual,
    level: i64,
    captured_utc: &str,
) -> bool {
    if !(MIN_PLAYER_LEVEL..=MAX_PLAYER_LEVEL).contains(&level) {
        return false;
    }
    let changed = manual.level_captured.as_ref().map(|c| c.value) != Some(level);
    if changed {
        manual.level_captured = Some(CapturedLevel {
            value: level,
            captured_utc: Some(captured_utc.to_string()),
        });
    }
    changed
}

/// Apply a validated wallet read to `manual`.
/// Returns `true` iff any currency amount changed.
/// Refuses suspected OCR truncations per currency so no capture code path can ever write one.
pub fn apply_wallet_to_manual(manual: &mut Manual, w: &Wallet, captured_utc: &str) -> bool {
    let partial = PartialWallet::from_wallet(w);
    let triple = WalletConfirmTriple {
        rub: WalletConfirm::Confirmed,
        eur: WalletConfirm::Confirmed,
        usd: WalletConfirm::Confirmed,
    };
    apply_partial_wallet_to_manual(manual, &partial, triple, captured_utc)
}

/// Apply independently confirmed wallet currencies to `manual.wallet`.
///
/// For an existing `manual.wallet`, each `Confirmed` currency is defense-in-depth
/// checked against its own previous value (`check_currency_truncation`) and
/// written independently without touching other currencies.
/// For a brand-new `manual.wallet` (`None`), only initializes the record once all
/// three currencies have confirmed values so no currency is ever fabricated as `0`.
pub fn apply_partial_wallet_to_manual(
    manual: &mut Manual,
    partial: &PartialWallet,
    triple: WalletConfirmTriple,
    captured_utc: &str,
) -> bool {
    match &mut manual.wallet {
        Some(cur) => {
            let mut changed = false;
            if triple.rub == WalletConfirm::Confirmed {
                if let Some(val) = partial.rub {
                    if check_currency_truncation(cur.rub, val).is_none() && cur.rub != val {
                        cur.rub = val;
                        changed = true;
                    }
                }
            }
            if triple.eur == WalletConfirm::Confirmed {
                if let Some(val) = partial.eur {
                    if check_currency_truncation(cur.eur, val).is_none() && cur.eur != val {
                        cur.eur = val;
                        changed = true;
                    }
                }
            }
            if triple.usd == WalletConfirm::Confirmed {
                if let Some(val) = partial.usd {
                    if check_currency_truncation(cur.usd, val).is_none() && cur.usd != val {
                        cur.usd = val;
                        changed = true;
                    }
                }
            }
            if changed {
                cur.captured_utc = Some(captured_utc.to_string());
            }
            changed
        }
        None => {
            if triple.rub == WalletConfirm::Confirmed
                && triple.eur == WalletConfirm::Confirmed
                && triple.usd == WalletConfirm::Confirmed
            {
                if let (Some(rub), Some(eur), Some(usd)) = (partial.rub, partial.eur, partial.usd) {
                    manual.wallet = Some(Wallet {
                        rub,
                        eur,
                        usd,
                        captured_utc: Some(captured_utc.to_string()),
                    });
                    return true;
                }
            }
            false
        }
    }
}

fn effective_partial_wallet(parsed: &ParsedTrading) -> PartialWallet {
    if let Some(w) = &parsed.wallet {
        PartialWallet::from_wallet(w)
    } else if let Some(raw) = parsed.wallet_raw_ocr.as_deref() {
        parse_wallet_partial_text(raw)
    } else {
        PartialWallet::default()
    }
}

fn log_per_currency_wallet_discards(
    data_dir: &Path,
    captured_utc: &str,
    screen_label: &str,
    partial: &PartialWallet,
    triple: WalletConfirmTriple,
    raw_ocr: Option<&str>,
) {
    let ocr_part = raw_ocr
        .map(|t| format!(" ocr=\"{}\"", format_ocr_snippet(t)))
        .unwrap_or_default();

    if partial.is_empty() {
        if let Some(raw) = raw_ocr {
            append_capture_log(
                data_dir,
                &format!(
                    "{} {} DISCARDED reason=\"could not parse RUB/EUR/USD wallet totals from {} region\" ocr=\"{}\"",
                    captured_utc,
                    screen_label,
                    screen_label,
                    format_ocr_snippet(raw)
                ),
            );
        }
        return;
    }

    for (label, cand, status) in [
        ("RUB", partial.rub, triple.rub),
        ("EUR", partial.eur, triple.eur),
        ("USD", partial.usd, triple.usd),
    ] {
        match (status, cand) {
            (WalletConfirm::SuspectedTruncation, Some(val)) => {
                append_capture_log(
                    data_dir,
                    &format!(
                        "{} {} DISCARDED reason=\"{}\" currency={} candidate={}:{}{}",
                        captured_utc,
                        screen_label,
                        WALLET_SUSPECTED_TRUNCATION_REASON,
                        label,
                        label,
                        val,
                        ocr_part
                    ),
                );
            }
            (WalletConfirm::Unconfirmed, Some(val)) => {
                append_capture_log(
                    data_dir,
                    &format!(
                        "{} {} DISCARDED reason=\"{}\" currency={} candidate={}:{}",
                        captured_utc,
                        screen_label,
                        WALLET_NOT_CONFIRMED_REASON,
                        label,
                        label,
                        val
                    ),
                );
            }
            (WalletConfirm::Missing, None) if raw_ocr.is_some() => {
                append_capture_log(
                    data_dir,
                    &format!(
                        "{} {} DISCARDED reason=\"could not parse {} wallet total from {} region\" currency={}{}",
                        captured_utc, screen_label, label, screen_label, label, ocr_part
                    ),
                );
            }
            _ => {}
        }
    }
}

fn format_wallet_summary(partial: &PartialWallet, triple: WalletConfirmTriple) -> String {
    if partial.is_empty() {
        return "wallet=UNREAD".to_string();
    }
    let fmt_one = |label: &str, cand: Option<u64>, status: WalletConfirm| -> String {
        match (status, cand) {
            (WalletConfirm::Unconfirmed, Some(v)) => format!("{}:UNCONFIRMED({})", label, v),
            (WalletConfirm::SuspectedTruncation, Some(v)) => format!("{}:DISCARDED({})", label, v),
            (WalletConfirm::Missing, None) => format!("{}:UNREAD", label),
            (_, Some(v)) => format!("{}:{}", label, v),
            (_, None) => format!("{}:UNREAD", label),
        }
    };
    format!(
        "wallet={},{},{}",
        fmt_one("RUB", partial.rub, triple.rub),
        fmt_one("EUR", partial.eur, triple.eur),
        fmt_one("USD", partial.usd, triple.usd),
    )
}

fn summarize_traders(traders: &[TraderReading]) -> String {
    traders
        .iter()
        .map(|r| {
            let rep_s = match r.rep {
                Some(v) => format!("{:.2}", v),
                None if r.locked => "LOCKED".to_string(),
                None => "-".to_string(),
            };
            format!("{}={}/{}", r.trader, format_ll(r.ll), rep_s)
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Process an already-parsed TRADING (or single-trader / trade-screen) read against
/// `<data_dir>/manual.json` and `<data_dir>/capture.log` using the v2.2.2 mosaic model:
/// - NO minimum trader-count frame gate (even 0/9 or 1/9 traders is valid).
/// - Each trader reading is validated and merged independently without wiping others.
/// - Wallet is validated and confirmed independently per currency regardless of trader count.
/// - Player level is validated and applied independently of standings and wallet.
pub fn apply_trading_read_to_dir(
    data_dir: &Path,
    parsed: &ParsedTrading,
    captured_utc: &str,
    wallet_confirmer: &mut WalletConfirmer,
    standings_confirmer: &mut StandingsConfirmer,
) -> RecognitionOutcome {
    apply_mosaic_read_to_dir(data_dir, ScreenKind::Trading, parsed, captured_utc, wallet_confirmer, standings_confirmer)
}

/// Apply a single trader standing reading (e.g. from a trader's own screen or trade screen)
/// to `manual.json` without touching any other trader. Wallet and level are also applied
/// independently if present.
pub fn apply_single_trader_read_to_dir(
    data_dir: &Path,
    reading: &TraderReading,
    wallet: Option<&PartialWallet>,
    wallet_raw_ocr: Option<&str>,
    level: Option<i64>,
    captured_utc: &str,
    wallet_confirmer: &mut WalletConfirmer,
    standings_confirmer: &mut StandingsConfirmer,
) -> RecognitionOutcome {
    let parsed = ParsedTrading {
        traders: vec![reading.clone()],
        wallet: wallet.and_then(PartialWallet::as_wallet),
        wallet_raw_ocr: wallet_raw_ocr.map(str::to_string),
        level,
        reps_count: usize::from(reading.rep.is_some()),
        lls_count: usize::from(reading.ll.is_some()),
    };
    let effective_wallet = wallet.copied().unwrap_or_default();
    apply_mosaic_read_to_dir_with_partial(
        data_dir,
        ScreenKind::Trading,
        &parsed,
        &effective_wallet,
        captured_utc,
        wallet_confirmer,
        standings_confirmer,
    )
}

fn apply_mosaic_read_to_dir(
    data_dir: &Path,
    screen: ScreenKind,
    parsed: &ParsedTrading,
    captured_utc: &str,
    wallet_confirmer: &mut WalletConfirmer,
    standings_confirmer: &mut StandingsConfirmer,
) -> RecognitionOutcome {
    let partial = effective_partial_wallet(parsed);
    apply_mosaic_read_to_dir_with_partial(
        data_dir,
        screen,
        parsed,
        &partial,
        captured_utc,
        wallet_confirmer,
        standings_confirmer,
    )
}

fn apply_mosaic_read_to_dir_with_partial(
    data_dir: &Path,
    screen: ScreenKind,
    parsed: &ParsedTrading,
    partial: &PartialWallet,
    captured_utc: &str,
    wallet_confirmer: &mut WalletConfirmer,
    standings_confirmer: &mut StandingsConfirmer,
) -> RecognitionOutcome {
    let captured_utc = captured_utc.to_string();
    let screen_label = screen.as_str();
    let (valid_traders, invalid_traders) = partition_valid_trader_readings(&parsed.traders);
    for (bad, reason) in &invalid_traders {
        append_capture_log(
            data_dir,
            &format!(
                "{} {} DISCARDED family=standings trader={} reason=\"{}\"",
                captured_utc, screen_label, bad.trader, reason
            ),
        );
    }

    let valid_reps_count = valid_traders.iter().filter(|r| r.rep.is_some()).count();
    let valid_lls_count = valid_traders.iter().filter(|r| r.ll.is_some()).count();
    let has_standings_read = valid_traders
        .iter()
        .any(|r| r.rep.is_some() || r.ll.is_some());
    let has_wallet_read = !partial.is_empty();
    let valid_level = parsed
        .level
        .filter(|&lv| (MIN_PLAYER_LEVEL..=MAX_PLAYER_LEVEL).contains(&lv));

    let mut manual = state::load_manual(data_dir);
    let partial_opt = has_wallet_read.then_some(partial);
    let triple = wallet_confirmer.check_partial(manual.wallet.as_ref(), partial_opt);
    let wallet_unconfirmed = triple.any_unconfirmed();
    let wallet_truncated = triple.any_truncated();

    // Two-read confirmation for CHANGED standings/level (v2.10): a changed
    // value must be read identically twice before it may overwrite the
    // persisted one. Unchanged reads pass straight through.
    let mut confirmed_traders: Vec<TraderReading> = Vec::with_capacity(valid_traders.len());
    for r in &valid_traders {
        let cur = manual
            .trader_state
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(&r.trader))
            .map(|(_, v)| v);
        match standings_confirmer.check_trader(cur, r) {
            StandingConfirm::Confirmed | StandingConfirm::Unchanged | StandingConfirm::Missing => {
                confirmed_traders.push(r.clone());
            }
            StandingConfirm::Unconfirmed => {
                append_capture_log(
                    data_dir,
                    &format!(
                        "{} {} DISCARDED family=standings trader={} reason=\"changed standing awaiting two-read confirmation\"",
                        captured_utc, screen_label, r.trader
                    ),
                );
            }
        }
    }
    let confirmed_level = match standings_confirmer.check_level(
        manual.level_captured.as_ref().map(|c| c.value),
        valid_level,
    ) {
        StandingConfirm::Confirmed | StandingConfirm::Unchanged => valid_level,
        StandingConfirm::Missing => None,
        StandingConfirm::Unconfirmed => {
            append_capture_log(
                data_dir,
                &format!(
                    "{} {} DISCARDED family=level reason=\"changed level awaiting two-read confirmation\"",
                    captured_utc, screen_label
                ),
            );
            None
        }
    };

    let filtered = ParsedTrading {
        traders: confirmed_traders,
        wallet: None,
        wallet_raw_ocr: parsed.wallet_raw_ocr.clone(),
        level: confirmed_level,
        reps_count: valid_reps_count,
        lls_count: valid_lls_count,
    };

    let (standings_changed, _ignored_wallet_changed, level_changed) =
        apply_trading_to_manual_full(&mut manual, &filtered, &captured_utc, false);
    let wallet_changed = if triple.any_confirmed() {
        apply_partial_wallet_to_manual(&mut manual, partial, triple, &captured_utc)
    } else {
        false
    };
    let updated = standings_changed || wallet_changed || level_changed;
    if updated {
        if let Err(e) = state::save_manual(data_dir, &manual) {
            let reason = format!("save manual.json failed: {}", e);
            append_capture_log(
                data_dir,
                &format!("{} {} DISCARDED reason=\"{}\"", captured_utc, screen_label, reason),
            );
            return RecognitionOutcome {
                accepted: false,
                updated: false,
                screen,
                captured_utc,
                standings_captured_utc: state::latest_standings_captured_utc(&manual),
                hideout_captured_utc: None,
                wallet: manual.wallet.clone(),
                wallet_unconfirmed: false,
                is_worker_error: true,
                level: manual.level_captured.as_ref().map(|c| c.value),
                reason: Some(reason),
            };
        }
    }

    log_per_currency_wallet_discards(
        data_dir,
        &captured_utc,
        screen_label,
        partial,
        triple,
        parsed.wallet_raw_ocr.as_deref(),
    );

    if !has_standings_read && !has_wallet_read && valid_level.is_none() {
        let reason = if !invalid_traders.is_empty() {
            invalid_traders[0].1.clone()
        } else {
            "no legible standings, wallet, or level parsed".to_string()
        };
        let ocr_part = parsed
            .wallet_raw_ocr
            .as_deref()
            .map(|t| format!(" wallet_ocr=\"{}\"", format_ocr_snippet(t)))
            .unwrap_or_default();
        append_capture_log(
            data_dir,
            &format!(
                "{} {} DISCARDED reason=\"{}\" reps={}/{} lls={}/{} level=MISSING{}",
                captured_utc,
                screen_label,
                reason,
                valid_reps_count,
                TRADERS.len(),
                valid_lls_count,
                TRADERS.len(),
                ocr_part
            ),
        );
        return RecognitionOutcome {
            accepted: false,
            updated: false,
            screen,
            captured_utc,
            standings_captured_utc: state::latest_standings_captured_utc(&manual),
            hideout_captured_utc: None,
            wallet: manual.wallet.clone(),
            wallet_unconfirmed: false,
            is_worker_error: false,
            level: manual.level_captured.as_ref().map(|c| c.value),
            reason: Some(reason),
        };
    }

    // If only the wallet was legible on this frame and it did not confirm or was truncated,
    // surface accepted=false (matching STASH/CHARACTER) while preserving wallet_unconfirmed
    // so the capture worker retries the next frame.
    if !updated
        && !has_standings_read
        && valid_level.is_none()
        && (wallet_truncated || wallet_unconfirmed)
    {
        return RecognitionOutcome {
            accepted: false,
            updated: false,
            screen,
            captured_utc,
            standings_captured_utc: state::latest_standings_captured_utc(&manual),
            hideout_captured_utc: None,
            wallet: manual.wallet.clone(),
            wallet_unconfirmed,
            is_worker_error: false,
            level: manual.level_captured.as_ref().map(|c| c.value),
            reason: if wallet_truncated {
                Some(WALLET_SUSPECTED_TRUNCATION_REASON.to_string())
            } else {
                Some(WALLET_NOT_CONFIRMED_REASON.to_string())
            },
        };
    }

    let level_summary = match valid_level {
        Some(lv) => format!("level={}", lv),
        None => "level=MISSING".to_string(),
    };
    let wallet_summary = format_wallet_summary(partial, triple);
    append_capture_log(
        data_dir,
        &format!(
            "{} {} ACCEPTED reps={}/{} lls={}/{} {} standings_changed={} wallet_changed={} level_changed={} changed={} {} {}",
            captured_utc,
            screen_label,
            valid_reps_count,
            TRADERS.len(),
            valid_lls_count,
            TRADERS.len(),
            level_summary,
            standings_changed,
            wallet_changed,
            level_changed,
            updated,
            summarize_traders(&filtered.traders),
            wallet_summary
        ),
    );

    RecognitionOutcome {
        accepted: true,
        updated,
        screen,
        captured_utc,
        standings_captured_utc: state::latest_standings_captured_utc(&manual),
        hideout_captured_utc: None,
        wallet: manual.wallet.clone(),
        wallet_unconfirmed,
        is_worker_error: false,
        level: manual.level_captured.as_ref().map(|c| c.value),
        reason: if wallet_truncated {
            Some(WALLET_SUSPECTED_TRUNCATION_REASON.to_string())
        } else if wallet_unconfirmed {
            Some(WALLET_NOT_CONFIRMED_REASON.to_string())
        } else {
            None
        },
    }
}

/// Process an already-parsed STASH wallet read against `<data_dir>/manual.json`
/// and `<data_dir>/capture.log` using independent per-currency two-read confirmation.
pub fn apply_stash_read_to_dir(
    data_dir: &Path,
    wallet: &Wallet,
    captured_utc: &str,
    wallet_confirmer: &mut WalletConfirmer,
) -> RecognitionOutcome {
    apply_stash_read_to_dir_with_ocr(data_dir, wallet, None, captured_utc, wallet_confirmer)
}

/// Same as `apply_stash_read_to_dir`, additionally logging `raw_ocr` when discarded
/// as suspected truncation.
pub fn apply_stash_read_to_dir_with_ocr(
    data_dir: &Path,
    wallet: &Wallet,
    raw_ocr: Option<&str>,
    captured_utc: &str,
    wallet_confirmer: &mut WalletConfirmer,
) -> RecognitionOutcome {
    let partial = PartialWallet::from_wallet(wallet);
    apply_stash_partial_read_to_dir_with_ocr(
        data_dir,
        &partial,
        raw_ocr,
        captured_utc,
        wallet_confirmer,
    )
}

/// Process an already-parsed partial STASH wallet read with independent per-currency
/// confirmation, truncation guards, persistence, and logging.
pub fn apply_stash_partial_read_to_dir_with_ocr(
    data_dir: &Path,
    partial: &PartialWallet,
    raw_ocr: Option<&str>,
    captured_utc: &str,
    wallet_confirmer: &mut WalletConfirmer,
) -> RecognitionOutcome {
    apply_wallet_only_read_to_dir(
        data_dir,
        ScreenKind::Stash,
        partial,
        raw_ocr,
        captured_utc,
        wallet_confirmer,
    )
}

/// Legacy helper retained for compatibility with v2.2.2 wallet-confirmation unit
/// tests. NOTE: inert by design on real game frames because no wallet figures
/// exist on any Character tab; live `ScreenKind::Character` recognition is
/// strictly level-only (see `apply_character_level_read_to_dir`).
pub fn apply_character_wallet_read_to_dir(
    data_dir: &Path,
    partial: &PartialWallet,
    raw_ocr: Option<&str>,
    captured_utc: &str,
    wallet_confirmer: &mut WalletConfirmer,
) -> RecognitionOutcome {
    apply_wallet_only_read_to_dir(
        data_dir,
        ScreenKind::Character,
        partial,
        raw_ocr,
        captured_utc,
        wallet_confirmer,
    )
}

/// Apply a parsed level-only `CHARACTER` screen reading to `manual.level_captured`.
/// NEVER writes or modifies `manual.wallet` or `manual.trader_state`.
pub fn apply_character_level_read_to_dir(
    data_dir: &Path,
    reading: &CharacterReading,
    captured_utc: &str,
    standings_confirmer: &mut StandingsConfirmer,
) -> RecognitionOutcome {
    let captured_utc = captured_utc.to_string();
    if !(MIN_PLAYER_LEVEL..=MAX_PLAYER_LEVEL).contains(&reading.level) {
        let reason = format!("invalid character level: {}", reading.level);
        append_capture_log(
            data_dir,
            &format!(
                "{} CHARACTER DISCARDED reason=\"{}\" ocr=\"{}\"",
                captured_utc,
                reason,
                format_ocr_snippet(&reading.raw_ocr)
            ),
        );
        return RecognitionOutcome {
            accepted: false,
            updated: false,
            screen: ScreenKind::Character,
            captured_utc,
            standings_captured_utc: None,
            hideout_captured_utc: None,
            wallet: None,
            wallet_unconfirmed: false,
            is_worker_error: false,
            level: None,
            reason: Some(reason),
        };
    }

    let mut manual = state::load_manual(data_dir);
    // Two-read confirmation for a CHANGED level (v2.10), same rule as standings.
    if standings_confirmer.check_level(manual.level_captured.as_ref().map(|c| c.value), Some(reading.level))
        == StandingConfirm::Unconfirmed
    {
        append_capture_log(
            data_dir,
            &format!(
                "{} CHARACTER DISCARDED family=level reason=\"changed level awaiting two-read confirmation\" level={}",
                captured_utc, reading.level
            ),
        );
        return RecognitionOutcome {
            accepted: false,
            updated: false,
            screen: ScreenKind::Character,
            captured_utc,
            standings_captured_utc: state::latest_standings_captured_utc(&manual),
            hideout_captured_utc: state::latest_hideout_captured_utc(&manual),
            wallet: manual.wallet.clone(),
            wallet_unconfirmed: false,
            is_worker_error: false,
            level: manual.level_captured.as_ref().map(|c| c.value),
            reason: Some("changed level awaiting two-read confirmation".to_string()),
        };
    }
    let updated = apply_captured_level_to_manual(&mut manual, reading.level, &captured_utc);
    if updated {
        if let Err(e) = state::save_manual(data_dir, &manual) {
            let reason = format!("save manual.json failed: {}", e);
            append_capture_log(
                data_dir,
                &format!("{} CHARACTER DISCARDED reason=\"{}\"", captured_utc, reason),
            );
            return RecognitionOutcome {
                accepted: false,
                updated: false,
                screen: ScreenKind::Character,
                captured_utc,
                standings_captured_utc: state::latest_standings_captured_utc(&manual),
                hideout_captured_utc: state::latest_hideout_captured_utc(&manual),
                wallet: manual.wallet.clone(),
                wallet_unconfirmed: false,
                is_worker_error: true,
                level: manual.level_captured.as_ref().map(|c| c.value),
                reason: Some(reason),
            };
        }
    }

    let tab_s = reading.tab.as_deref().unwrap_or("UNKNOWN");
    let exp_s = reading
        .exp
        .map(|v| v.to_string())
        .unwrap_or_else(|| "NONE".to_string());
    let rem_s = reading
        .remaining
        .map(|v| v.to_string())
        .unwrap_or_else(|| "NONE".to_string());
    append_capture_log(
        data_dir,
        &format!(
            "{} CHARACTER ACCEPTED tab={} level={} exp={} remaining={} changed={}",
            captured_utc, tab_s, reading.level, exp_s, rem_s, updated
        ),
    );

    RecognitionOutcome {
        accepted: true,
        updated,
        screen: ScreenKind::Character,
        captured_utc,
        standings_captured_utc: state::latest_standings_captured_utc(&manual),
        hideout_captured_utc: state::latest_hideout_captured_utc(&manual),
        wallet: manual.wallet.clone(),
        wallet_unconfirmed: false,
        is_worker_error: false,
        level: Some(reading.level),
        reason: None,
    }
}

fn apply_wallet_only_read_to_dir(
    data_dir: &Path,
    screen: ScreenKind,
    partial: &PartialWallet,
    raw_ocr: Option<&str>,
    captured_utc: &str,
    wallet_confirmer: &mut WalletConfirmer,
) -> RecognitionOutcome {
    let captured_utc = captured_utc.to_string();
    let screen_label = screen.as_str();
    let mut manual = state::load_manual(data_dir);
    let partial_opt = (!partial.is_empty()).then_some(partial);
    let triple = wallet_confirmer.check_partial(manual.wallet.as_ref(), partial_opt);
    let wallet_unconfirmed = triple.any_unconfirmed();
    let wallet_truncated = triple.any_truncated();

    let updated = if triple.any_confirmed() {
        apply_partial_wallet_to_manual(&mut manual, partial, triple, &captured_utc)
    } else {
        false
    };
    if updated {
        if let Err(e) = state::save_manual(data_dir, &manual) {
            let reason = format!("save manual.json failed: {}", e);
            append_capture_log(
                data_dir,
                &format!("{} {} DISCARDED reason=\"{}\"", captured_utc, screen_label, reason),
            );
            return RecognitionOutcome {
                accepted: false,
                updated: false,
                screen,
                captured_utc,
                standings_captured_utc: state::latest_standings_captured_utc(&manual),
                hideout_captured_utc: None,
                wallet: manual.wallet.clone(),
                wallet_unconfirmed: false,
                is_worker_error: true,
                level: manual.level_captured.as_ref().map(|c| c.value),
                reason: Some(reason),
            };
        }
    }

    log_per_currency_wallet_discards(
        data_dir,
        &captured_utc,
        screen_label,
        partial,
        triple,
        raw_ocr,
    );

    if !updated && wallet_truncated {
        return RecognitionOutcome {
            accepted: false,
            updated: false,
            screen,
            captured_utc,
            standings_captured_utc: state::latest_standings_captured_utc(&manual),
            hideout_captured_utc: None,
            wallet: manual.wallet.clone(),
            wallet_unconfirmed,
            is_worker_error: false,
            level: manual.level_captured.as_ref().map(|c| c.value),
            reason: Some(WALLET_SUSPECTED_TRUNCATION_REASON.to_string()),
        };
    }
    if !updated && wallet_unconfirmed {
        return RecognitionOutcome {
            accepted: false,
            updated: false,
            screen,
            captured_utc,
            standings_captured_utc: state::latest_standings_captured_utc(&manual),
            hideout_captured_utc: None,
            wallet: manual.wallet.clone(),
            wallet_unconfirmed: true,
            is_worker_error: false,
            level: manual.level_captured.as_ref().map(|c| c.value),
            reason: Some(WALLET_NOT_CONFIRMED_REASON.to_string()),
        };
    }

    append_capture_log(
        data_dir,
        &format!(
            "{} {} ACCEPTED changed={} {}",
            captured_utc,
            screen_label,
            updated,
            format_wallet_summary(partial, triple)
        ),
    );

    RecognitionOutcome {
        accepted: true,
        updated,
        screen,
        captured_utc,
        standings_captured_utc: state::latest_standings_captured_utc(&manual),
        hideout_captured_utc: None,
        wallet: manual.wallet.clone(),
        wallet_unconfirmed,
        is_worker_error: false,
        level: manual.level_captured.as_ref().map(|c| c.value),
        reason: if wallet_truncated {
            Some(WALLET_SUSPECTED_TRUNCATION_REASON.to_string())
        } else if wallet_unconfirmed {
            Some(WALLET_NOT_CONFIRMED_REASON.to_string())
        } else {
            None
        },
    }
}

/// Apply parsed `TASKS_LIST` or `TASK_DETAIL` quest name readings to
/// `<data_dir>/quest_candidates.json` and `<data_dir>/capture.log` using
/// two-read confirmation via `confirmer`.
pub fn apply_task_readings_to_dir(
    data_dir: &Path,
    screen: ScreenKind,
    readings: &[QuestNameReading],
    raw_ocr: Option<&str>,
    captured_utc: &str,
    confirmer: &mut QuestNameConfirmer,
) -> RecognitionOutcome {
    let captured_utc = captured_utc.to_string();
    let screen_label = screen.as_str();
    if readings.is_empty() {
        let ocr_part = raw_ocr
            .map(|t| format!(" ocr=\"{}\"", format_ocr_snippet(t)))
            .unwrap_or_default();
        append_capture_log(
            data_dir,
            &format!(
                "{} {} DISCARDED reason=\"no legible quest name parsed\"{}",
                captured_utc, screen_label, ocr_part
            ),
        );
        return RecognitionOutcome {
            accepted: false,
            updated: false,
            screen,
            captured_utc,
            standings_captured_utc: None,
            hideout_captured_utc: None,
            wallet: None,
            wallet_unconfirmed: false,
            is_worker_error: false,
            level: None,
            reason: Some("no legible quest name parsed".to_string()),
        };
    }

    let (confirmed, unconfirmed) = confirmer.confirm_batch(readings);
    for u in &unconfirmed {
        append_capture_log(
            data_dir,
            &format!(
                "{} {} DISCARDED reason=\"{}\" trader={} name=\"{}\" ocr=\"{}\"",
                captured_utc,
                u.screen.as_str(),
                QUEST_NAME_NOT_CONFIRMED_REASON,
                u.trader,
                format_ocr_snippet(&u.name),
                format_ocr_snippet(&u.raw_ocr)
            ),
        );
    }

    let meta = Meta::load(data_dir);
    let mut any_unmapped_updated = false;
    let mut accepted_count = 0usize;
    let mut last_err: Option<String> = None;

    let mut daily_updated = false;
    for c in &confirmed {
        let known = meta.has_known_quest_name(&c.name);
        // Daily objectives (v2.11): a confirmed TASK_DETAIL reading with
        // objectives whose title is NOT a known quest is a repeatable
        // (daily/weekly) detail screen. Try to attach its objectives to the
        // trader's active daily instance; an attached reading is explained,
        // so it must not also become a name candidate.
        if !known && !c.objectives.is_empty() {
            match state::record_daily_objectives(
                data_dir,
                &meta,
                &c.trader,
                &c.name,
                &c.objectives,
                &captured_utc,
            ) {
                Ok(Some((qid, changed))) => {
                    accepted_count += 1;
                    if changed {
                        daily_updated = true;
                    }
                    append_capture_log(
                        data_dir,
                        &format!(
                            "{} {} ACCEPTED family=daily_objectives trader={} quest={} objectives={} changed={}",
                            captured_utc,
                            c.screen.as_str(),
                            c.trader,
                            qid,
                            c.objectives.len(),
                            changed
                        ),
                    );
                    continue;
                }
                Ok(None) => {
                    append_capture_log(
                        data_dir,
                        &format!(
                            "{} {} DISCARDED family=daily_objectives trader={} name=\"{}\" reason=\"no unique active daily instance\"",
                            captured_utc,
                            c.screen.as_str(),
                            c.trader,
                            format_ocr_snippet(&c.name)
                        ),
                    );
                }
                Err(e) => {
                    append_capture_log(
                        data_dir,
                        &format!(
                            "{} {} DISCARDED family=daily_objectives trader={} reason=\"{}\"",
                            captured_utc,
                            c.screen.as_str(),
                            c.trader,
                            e
                        ),
                    );
                }
            }
        }
        let cand = QuestCandidate {
            name: c.name.clone(),
            trader: c.trader.clone(),
            raw_ocr: c.raw_ocr.clone(),
            seen_utc: captured_utc.clone(),
            screen: c.screen.as_str().to_string(),
            known,
        };
        match meta::record_quest_candidate(data_dir, cand) {
            Ok(changed) => {
                accepted_count += 1;
                if !known && changed {
                    any_unmapped_updated = true;
                }
                append_capture_log(
                    data_dir,
                    &format!(
                        "{} {} ACCEPTED trader={} name=\"{}\" known={} changed={} ocr=\"{}\"",
                        captured_utc,
                        c.screen.as_str(),
                        c.trader,
                        format_ocr_snippet(&c.name),
                        known,
                        changed,
                        format_ocr_snippet(&c.raw_ocr)
                    ),
                );
            }
            Err(e) => {
                let msg = format!("record quest candidate failed: {}", e);
                append_capture_log(
                    data_dir,
                    &format!(
                        "{} {} DISCARDED reason=\"{}\" trader={} name=\"{}\"",
                        captured_utc,
                        c.screen.as_str(),
                        msg,
                        c.trader,
                        format_ocr_snippet(&c.name)
                    ),
                );
                last_err = Some(msg);
            }
        }
    }

    let accepted = accepted_count > 0;
    let is_worker_error = !accepted && last_err.is_some();
    let reason = if accepted {
        None
    } else if let Some(err) = last_err {
        Some(err)
    } else if !unconfirmed.is_empty() {
        Some(QUEST_NAME_NOT_CONFIRMED_REASON.to_string())
    } else {
        Some("no legible quest name parsed".to_string())
    };

    RecognitionOutcome {
        accepted,
        updated: any_unmapped_updated || daily_updated,
        screen,
        captured_utc,
        standings_captured_utc: None,
        hideout_captured_utc: None,
        wallet: None,
        wallet_unconfirmed: false,
        is_worker_error,
        level: None,
        reason,
    }
}

/// Apply parsed hideout station level readings to `manual.hideout_levels`.
///
/// Updates ONLY the stations present in `readings` (replacing any differently
/// cased existing key with the canonical name). Never clears or modifies other
/// stations in `manual.hideout_levels`. Returns `true` iff any station level
/// was newly added or changed.
pub fn apply_hideout_levels_to_manual(
    manual: &mut Manual,
    readings: &[HideoutLevelReading],
    captured_utc: &str,
) -> bool {
    let mut changed = false;
    for r in readings {
        if !(MIN_HIDEOUT_LEVEL..=MAX_HIDEOUT_LEVEL).contains(&r.level) {
            continue;
        }
        let raw_station = r.station.trim();
        if raw_station.is_empty() {
            continue;
        }
        let canonical = match_hideout_station_name(raw_station).unwrap_or(raw_station);
        let existing_key = manual
            .hideout_levels
            .keys()
            .find(|k| k.eq_ignore_ascii_case(canonical))
            .cloned();
        let same = existing_key.as_deref().is_some_and(|k| {
            k == canonical
                && manual
                    .hideout_levels
                    .get(k)
                    .is_some_and(|st| st.level == r.level)
        });
        if same {
            continue;
        }
        if let Some(old_k) = existing_key {
            if old_k != canonical {
                manual.hideout_levels.remove(&old_k);
            }
        }
        manual.hideout_levels.insert(
            canonical.to_string(),
            HideoutStationState {
                level: r.level,
                captured_utc: Some(captured_utc.to_string()),
                source: Some("capture".to_string()),
            },
        );
        changed = true;
    }
    changed
}

/// Apply parsed hideout overview bottom-bar statuses to `manual.hideout_statuses`.
///
/// Updates ONLY the stations present in `readings` (replacing any differently
/// cased existing key with the canonical name). NEVER writes or modifies
/// `manual.hideout_levels`. Returns `true` iff any station status was added or changed.
pub fn apply_hideout_statuses_to_manual(
    manual: &mut Manual,
    readings: &[HideoutStatusReading],
    captured_utc: &str,
) -> bool {
    let mut changed = false;
    for r in readings {
        let raw_station = r.station.trim();
        let status = r.status.trim();
        if raw_station.is_empty() || status.is_empty() {
            continue;
        }
        let canonical = match_hideout_station_name(raw_station).unwrap_or(raw_station);
        let existing_key = manual
            .hideout_statuses
            .keys()
            .find(|k| k.eq_ignore_ascii_case(canonical))
            .cloned();
        let same = existing_key.as_deref().is_some_and(|k| {
            k == canonical
                && manual
                    .hideout_statuses
                    .get(k)
                    .is_some_and(|st| st.status == status)
        });
        if same {
            continue;
        }
        if let Some(old_k) = existing_key {
            if old_k != canonical {
                manual.hideout_statuses.remove(&old_k);
            }
        }
        manual.hideout_statuses.insert(
            canonical.to_string(),
            HideoutStationStatus {
                status: status.to_string(),
                captured_utc: Some(captured_utc.to_string()),
                source: Some("overview".to_string()),
            },
        );
        changed = true;
    }
    changed
}

/// Apply parsed `HIDEOUT` detail-panel level readings to `<data_dir>/manual.json`
/// and `<data_dir>/capture.log` using two-read confirmation via `hideout_confirmer`.
pub fn apply_hideout_readings_to_dir(
    data_dir: &Path,
    readings: &[HideoutLevelReading],
    raw_ocr: Option<&str>,
    captured_utc: &str,
    hideout_confirmer: &mut HideoutLevelConfirmer,
) -> RecognitionOutcome {
    apply_hideout_frame_to_dir(data_dir, readings, &[], raw_ocr, captured_utc, hideout_confirmer)
}

/// Apply parsed `HIDEOUT` detail-panel level readings and/or overview bottom-bar
/// status readings to `<data_dir>/manual.json` and `<data_dir>/capture.log`
/// using independent two-read confirmation.
///
/// Overview statuses NEVER write to `manual.hideout_levels`.
pub fn apply_hideout_frame_to_dir(
    data_dir: &Path,
    level_readings: &[HideoutLevelReading],
    status_readings: &[HideoutStatusReading],
    raw_ocr: Option<&str>,
    captured_utc: &str,
    hideout_confirmer: &mut HideoutLevelConfirmer,
) -> RecognitionOutcome {
    let captured_utc = captured_utc.to_string();
    if level_readings.is_empty() && status_readings.is_empty() {
        let ocr_part = raw_ocr
            .map(|t| format!(" ocr=\"{}\"", format_ocr_snippet(t)))
            .unwrap_or_default();
        append_capture_log(
            data_dir,
            &format!(
                "{} HIDEOUT DISCARDED reason=\"no legible hideout station level parsed\"{}",
                captured_utc, ocr_part
            ),
        );
        return RecognitionOutcome {
            accepted: false,
            updated: false,
            screen: ScreenKind::Hideout,
            captured_utc,
            standings_captured_utc: None,
            hideout_captured_utc: None,
            wallet: None,
            wallet_unconfirmed: false,
            is_worker_error: false,
            level: None,
            reason: Some("no legible hideout station level parsed".to_string()),
        };
    }

    let (confirmed_levels, unconfirmed_levels) = hideout_confirmer.confirm_batch(level_readings);
    let (confirmed_statuses, unconfirmed_statuses) =
        hideout_confirmer.confirm_status_batch(status_readings);

    for u in &unconfirmed_levels {
        append_capture_log(
            data_dir,
            &format!(
                "{} HIDEOUT DISCARDED reason=\"{}\" station=\"{}\" level={} ocr=\"{}\"",
                captured_utc,
                HIDEOUT_LEVEL_NOT_CONFIRMED_REASON,
                format_ocr_snippet(&u.station),
                u.level,
                format_ocr_snippet(&u.raw_ocr)
            ),
        );
    }
    for u in &unconfirmed_statuses {
        append_capture_log(
            data_dir,
            &format!(
                "{} HIDEOUT DISCARDED reason=\"{}\" station=\"{}\" status=\"{}\" ocr=\"{}\"",
                captured_utc,
                HIDEOUT_STATUS_NOT_CONFIRMED_REASON,
                format_ocr_snippet(&u.station),
                format_ocr_snippet(&u.status),
                format_ocr_snippet(&u.raw_ocr)
            ),
        );
    }

    if confirmed_levels.is_empty() && confirmed_statuses.is_empty() {
        let reason = if !unconfirmed_levels.is_empty() {
            HIDEOUT_LEVEL_NOT_CONFIRMED_REASON
        } else {
            HIDEOUT_STATUS_NOT_CONFIRMED_REASON
        };
        return RecognitionOutcome {
            accepted: false,
            updated: false,
            screen: ScreenKind::Hideout,
            captured_utc,
            standings_captured_utc: None,
            hideout_captured_utc: None,
            wallet: None,
            wallet_unconfirmed: false,
            is_worker_error: false,
            level: None,
            reason: Some(reason.to_string()),
        };
    }

    let mut manual = state::load_manual(data_dir);
    let levels_updated = if !confirmed_levels.is_empty() {
        apply_hideout_levels_to_manual(&mut manual, &confirmed_levels, &captured_utc)
    } else {
        false
    };
    let statuses_updated = if !confirmed_statuses.is_empty() {
        apply_hideout_statuses_to_manual(&mut manual, &confirmed_statuses, &captured_utc)
    } else {
        false
    };
    let updated = levels_updated || statuses_updated;
    if updated {
        if let Err(e) = state::save_manual(data_dir, &manual) {
            let reason = format!("save manual.json failed: {}", e);
            append_capture_log(
                data_dir,
                &format!("{} HIDEOUT DISCARDED reason=\"{}\"", captured_utc, reason),
            );
            return RecognitionOutcome {
                accepted: false,
                updated: false,
                screen: ScreenKind::Hideout,
                captured_utc,
                standings_captured_utc: state::latest_standings_captured_utc(&manual),
                hideout_captured_utc: state::latest_hideout_captured_utc(&manual),
                wallet: manual.wallet.clone(),
                wallet_unconfirmed: false,
                is_worker_error: true,
                level: manual.level_captured.as_ref().map(|c| c.value),
                reason: Some(reason),
            };
        }
    }

    for c in &confirmed_levels {
        append_capture_log(
            data_dir,
            &format!(
                "{} HIDEOUT ACCEPTED station=\"{}\" level={} changed={} ocr=\"{}\"",
                captured_utc,
                format_ocr_snippet(&c.station),
                c.level,
                levels_updated,
                format_ocr_snippet(&c.raw_ocr)
            ),
        );
    }
    for c in &confirmed_statuses {
        append_capture_log(
            data_dir,
            &format!(
                "{} HIDEOUT ACCEPTED station=\"{}\" status=\"{}\" changed={} ocr=\"{}\"",
                captured_utc,
                format_ocr_snippet(&c.station),
                format_ocr_snippet(&c.status),
                statuses_updated,
                format_ocr_snippet(&c.raw_ocr)
            ),
        );
    }

    RecognitionOutcome {
        accepted: true,
        updated,
        screen: ScreenKind::Hideout,
        captured_utc,
        standings_captured_utc: state::latest_standings_captured_utc(&manual),
        hideout_captured_utc: state::latest_hideout_captured_utc(&manual),
        wallet: manual.wallet.clone(),
        wallet_unconfirmed: false,
        is_worker_error: false,
        level: manual.level_captured.as_ref().map(|c| c.value),
        reason: if !unconfirmed_levels.is_empty() {
            Some(HIDEOUT_LEVEL_NOT_CONFIRMED_REASON.to_string())
        } else if !unconfirmed_statuses.is_empty() {
            Some(HIDEOUT_STATUS_NOT_CONFIRMED_REASON.to_string())
        } else {
            None
        },
    }
}

/// Entry point called by tests or single-shot callers without persistent confirmers.
pub fn process_capture_item(data_dir: &Path, item: &CaptureWorkItem) -> RecognitionOutcome {
    let mut wallet_confirmer = WalletConfirmer::new();
    let mut quest_confirmer = QuestNameConfirmer::new();
    let mut hideout_confirmer = HideoutLevelConfirmer::new();
    let mut standings_confirmer = StandingsConfirmer::new();
    process_capture_item_with_all_confirmers(
        data_dir,
        item,
        &mut wallet_confirmer,
        &mut quest_confirmer,
        &mut hideout_confirmer,
        &mut standings_confirmer,
    )
}

/// Backwards-compatible entry point using fresh `QuestNameConfirmer` and `HideoutLevelConfirmer`.
pub fn process_capture_item_with_confirmer(
    data_dir: &Path,
    item: &CaptureWorkItem,
    wallet_confirmer: &mut WalletConfirmer,
) -> RecognitionOutcome {
    let mut quest_confirmer = QuestNameConfirmer::new();
    let mut hideout_confirmer = HideoutLevelConfirmer::new();
    let mut standings_confirmer = StandingsConfirmer::new();
    process_capture_item_with_all_confirmers(
        data_dir,
        item,
        wallet_confirmer,
        &mut quest_confirmer,
        &mut hideout_confirmer,
        &mut standings_confirmer,
    )
}

/// Backwards-compatible entry point using a fresh `HideoutLevelConfirmer`.
pub fn process_capture_item_with_confirmers(
    data_dir: &Path,
    item: &CaptureWorkItem,
    wallet_confirmer: &mut WalletConfirmer,
    quest_confirmer: &mut QuestNameConfirmer,
) -> RecognitionOutcome {
    let mut hideout_confirmer = HideoutLevelConfirmer::new();
    let mut standings_confirmer = StandingsConfirmer::new();
    process_capture_item_with_all_confirmers(
        data_dir,
        item,
        wallet_confirmer,
        quest_confirmer,
        &mut hideout_confirmer,
        &mut standings_confirmer,
    )
}

/// Entry point called by the capture OCR worker thread.
///
/// Validates reads, enforces two-read confirmation for wallets, quest names,
/// and hideout station levels, atomically persists `manual.json` /
/// `quest_candidates.json` ONLY when values actually change, and appends
/// summary lines to `<data_dir>/capture.log` for every accepted or discarded read.
pub fn process_capture_item_with_all_confirmers(
    data_dir: &Path,
    item: &CaptureWorkItem,
    wallet_confirmer: &mut WalletConfirmer,
    quest_confirmer: &mut QuestNameConfirmer,
    hideout_confirmer: &mut HideoutLevelConfirmer,
    standings_confirmer: &mut StandingsConfirmer,
) -> RecognitionOutcome {
    let captured_utc = item.captured_utc.clone();
    match item.screen {
        ScreenKind::Trading => {
            let parsed = match recognize_trading_frame_inner(
                item.frame.width,
                item.frame.height,
                &item.frame.bgra,
            ) {
                Ok(p) => p,
                Err(err) => {
                    let ocr_part = err
                        .raw_ocr
                        .as_deref()
                        .map(|t| format!(" ocr=\"{}\"", format_ocr_snippet(t)))
                        .unwrap_or_default();
                    append_capture_log(
                        data_dir,
                        &format!("{} TRADING DISCARDED reason=\"{}\"{}", captured_utc, err.reason, ocr_part),
                    );
                    return RecognitionOutcome {
                        accepted: false,
                        updated: false,
                        screen: ScreenKind::Trading,
                        captured_utc,
                        standings_captured_utc: None,
                        hideout_captured_utc: None,
                        wallet: None,
                        wallet_unconfirmed: false,
                        is_worker_error: err.is_worker_error,
                        level: None,
                        reason: Some(err.reason),
                    };
                }
            };
            apply_trading_read_to_dir(data_dir, &parsed, &captured_utc, wallet_confirmer, standings_confirmer)
        }
        ScreenKind::TaskDetail => {
            let reading = match recognize_task_detail_frame_inner(
                item.frame.width,
                item.frame.height,
                &item.frame.bgra,
            ) {
                Ok(r) => r,
                Err(err) => {
                    let ocr_part = err
                        .raw_ocr
                        .as_deref()
                        .map(|t| format!(" ocr=\"{}\"", format_ocr_snippet(t)))
                        .unwrap_or_default();
                    append_capture_log(
                        data_dir,
                        &format!("{} TASK_DETAIL DISCARDED reason=\"{}\"{}", captured_utc, err.reason, ocr_part),
                    );
                    return RecognitionOutcome {
                        accepted: false,
                        updated: false,
                        screen: ScreenKind::TaskDetail,
                        captured_utc,
                        standings_captured_utc: None,
                        hideout_captured_utc: None,
                        wallet: None,
                        wallet_unconfirmed: false,
                        is_worker_error: err.is_worker_error,
                        level: None,
                        reason: Some(err.reason),
                    };
                }
            };
            let raw = reading.raw_ocr.clone();
            apply_task_readings_to_dir(
                data_dir,
                ScreenKind::TaskDetail,
                &[reading],
                Some(&raw),
                &captured_utc,
                quest_confirmer,
            )
        }
        ScreenKind::TasksList => {
            let parsed = match recognize_tasks_list_frame_inner(
                item.frame.width,
                item.frame.height,
                &item.frame.bgra,
            ) {
                Ok(p) => p,
                Err(err) => {
                    let ocr_part = err
                        .raw_ocr
                        .as_deref()
                        .map(|t| format!(" ocr=\"{}\"", format_ocr_snippet(t)))
                        .unwrap_or_default();
                    append_capture_log(
                        data_dir,
                        &format!("{} TASKS_LIST DISCARDED reason=\"{}\"{}", captured_utc, err.reason, ocr_part),
                    );
                    return RecognitionOutcome {
                        accepted: false,
                        updated: false,
                        screen: ScreenKind::TasksList,
                        captured_utc,
                        standings_captured_utc: None,
                        hideout_captured_utc: None,
                        wallet: None,
                        wallet_unconfirmed: false,
                        is_worker_error: err.is_worker_error,
                        level: None,
                        reason: Some(err.reason),
                    };
                }
            };
            apply_task_readings_to_dir(
                data_dir,
                ScreenKind::TasksList,
                &parsed.readings,
                parsed.raw_ocr.as_deref(),
                &captured_utc,
                quest_confirmer,
            )
        }
        ScreenKind::Hideout => {
            let read = match recognize_hideout_frame_inner(
                item.frame.width,
                item.frame.height,
                &item.frame.bgra,
            ) {
                Ok(r) => r,
                Err(err) => {
                    let ocr_part = err
                        .raw_ocr
                        .as_deref()
                        .map(|t| format!(" ocr=\"{}\"", format_ocr_snippet(t)))
                        .unwrap_or_default();
                    append_capture_log(
                        data_dir,
                        &format!("{} HIDEOUT DISCARDED reason=\"{}\"{}", captured_utc, err.reason, ocr_part),
                    );
                    return RecognitionOutcome {
                        accepted: false,
                        updated: false,
                        screen: ScreenKind::Hideout,
                        captured_utc,
                        standings_captured_utc: None,
                        hideout_captured_utc: None,
                        wallet: None,
                        wallet_unconfirmed: false,
                        is_worker_error: err.is_worker_error,
                        level: None,
                        reason: Some(err.reason),
                    };
                }
            };
            apply_hideout_frame_to_dir(
                data_dir,
                &read.levels,
                &read.statuses,
                read.raw_ocr.as_deref(),
                &captured_utc,
                hideout_confirmer,
            )
        }
        ScreenKind::Character => {
            let reading = match recognize_character_frame_inner(
                item.frame.width,
                item.frame.height,
                &item.frame.bgra,
            ) {
                Ok(r) => r,
                Err(err) => {
                    let ocr_part = err
                        .raw_ocr
                        .as_deref()
                        .map(|t| format!(" ocr=\"{}\"", format_ocr_snippet(t)))
                        .unwrap_or_default();
                    append_capture_log(
                        data_dir,
                        &format!(
                            "{} CHARACTER DISCARDED reason=\"{}\"{}",
                            captured_utc, err.reason, ocr_part
                        ),
                    );
                    return RecognitionOutcome {
                        accepted: false,
                        updated: false,
                        screen: ScreenKind::Character,
                        captured_utc,
                        standings_captured_utc: None,
                        hideout_captured_utc: None,
                        wallet: None,
                        wallet_unconfirmed: false,
                        is_worker_error: err.is_worker_error,
                        level: None,
                        reason: Some(err.reason),
                    };
                }
            };
            apply_character_level_read_to_dir(data_dir, &reading, &captured_utc, standings_confirmer)
        }
        ScreenKind::Stash => {
            let screen = item.screen;
            let screen_label = screen.as_str();
            let (wallet, raw_ocr) = match recognize_wallet_only_frame_inner(
                item.frame.width,
                item.frame.height,
                &item.frame.bgra,
                screen,
            ) {
                Ok(pair) => pair,
                Err(err) => {
                    let ocr_part = err
                        .raw_ocr
                        .as_deref()
                        .map(|t| format!(" ocr=\"{}\"", format_ocr_snippet(t)))
                        .unwrap_or_default();
                    append_capture_log(
                        data_dir,
                        &format!("{} {} DISCARDED reason=\"{}\"{}", captured_utc, screen_label, err.reason, ocr_part),
                    );
                    return RecognitionOutcome {
                        accepted: false,
                        updated: false,
                        screen,
                        captured_utc,
                        standings_captured_utc: None,
                        hideout_captured_utc: None,
                        wallet: None,
                        wallet_unconfirmed: false,
                        is_worker_error: err.is_worker_error,
                        level: None,
                        reason: Some(err.reason),
                    };
                }
            };
            apply_wallet_only_read_to_dir(
                data_dir,
                screen,
                &wallet,
                raw_ocr.as_deref(),
                &captured_utc,
                wallet_confirmer,
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_rep_handles_slashed_zeros_and_bounds() {
        assert_eq!(parse_rep_token("0.70"), Some(0.70));
        assert_eq!(parse_rep_token("ø.7ø"), Some(0.70));
        assert_eq!(parse_rep_token("0.80"), Some(0.80));
        assert_eq!(parse_rep_token("Ø.8Ø"), Some(0.80)); // live Therapist 0.80 with calibrated (48, 158) stretch
        assert_eq!(parse_rep_token("Ø8Ø"), Some(0.80));
        assert_eq!(parse_rep_token("øqø"), Some(0.90)); // live Prapor 0.90 misread
        assert_eq!(parse_rep_token("0.q0"), Some(0.90));
        assert_eq!(parse_rep_token("ø.gø"), Some(0.90)); // Prapor 0.90 with calibrated (48, 158) stretch
        assert_eq!(parse_rep_token("øgø"), Some(0.90));
        assert_eq!(parse_rep_token("Ø.SØ"), None); // ambiguous S should not be guessed as 6/5
        assert_eq!(parse_rep_token("0,60"), Some(0.60));
        assert_eq!(parse_rep_token("O.40"), Some(0.40));
        assert_eq!(parse_rep_token("027"), Some(0.27));
        assert_eq!(parse_rep_token("1.25"), Some(1.25));
        assert_eq!(parse_rep_token("10.00"), Some(10.0));
        assert_eq!(parse_rep_token("10.01"), None);
        assert_eq!(parse_rep_token("99.0"), None);
        assert_eq!(parse_rep_token("—"), None);
        assert_eq!(parse_rep_token(""), None);
    }

    #[test]
    fn preprocess_crop_dark_rep_window_preserves_mid_tones_better_than_legacy() {
        // An anti-aliased edge pixel at luma=52 on dark unselected card bg=10
        // and a curve pixel at luma=160 should stay clearly visible / solid ink
        // under the calibrated (48, 158) rep stretch window.
        let (w, h) = (4u32, 2u32);
        let mut bgra = vec![0u8; (w * h * 4) as usize];
        let lums = [10u8, 10, 52, 160, 10, 10, 120, 200];
        for (i, &lum) in lums.iter().enumerate() {
            bgra[i * 4] = lum;
            bgra[i * 4 + 1] = lum;
            bgra[i * 4 + 2] = lum;
            bgra[i * 4 + 3] = 255;
        }
        let rect = Rect { x: 0, y: 0, w, h };
        let (cal, cw, ch) = preprocess_crop_for_ocr(&bgra, w, h, rect, 1, 0, 48, 158);
        let (old, _, _) = preprocess_crop_for_ocr(&bgra, w, h, rect, 1, 0, 55, 185);
        assert_eq!((cw, ch), (4, 2));
        // luma=52: clipped to pure white (255) under old (55, 185), retained (<255) under (48, 158).
        assert_eq!(old[2 * 4], 255);
        assert!(cal[2 * 4] < 255);
        // luma=160: solid ink (0) under (48, 158), washed out gray (>0) under old (55, 185).
        assert_eq!(cal[3 * 4], 0);
        assert!(old[3 * 4] > 40);
    }

    #[test]
    fn parse_wallet_handles_symbols_and_ocr_variants() {
        let w = parse_wallet_text("P 3 884 øø8 e 6256 S 1197").unwrap();
        assert_eq!((w.rub, w.eur, w.usd), (3_884_008, 6_256, 1_197));

        let w2 = parse_wallet_text("₽ 3,884,008   € 6,256   $ 1,197").unwrap();
        assert_eq!((w2.rub, w2.eur, w2.usd), (3_884_008, 6_256, 1_197));

        let w3 = parse_wallet_text("1-800-CASH-NOW (you)\n₽ 3 884 008 € 6 256 $ 1 197\nCurrent attitude: LVL 17").unwrap();
        assert_eq!((w3.rub, w3.eur, w3.usd), (3_884_008, 6_256, 1_197));

        assert!(parse_wallet_text("only ₽ 500 € 10").is_none());
        assert!(parse_wallet_text("no numbers here").is_none());
    }

    #[test]
    fn parse_wallet_joins_space_groups_and_rejects_corrupted_trailing_groups() {
        // Space-grouped amounts verbatim from the 2026-12-29 live display.
        let w = parse_wallet_text("₽ 5 260 094 · € 6 960 · $ 2 254").unwrap();
        assert_eq!((w.rub, w.eur, w.usd), (5_260_094, 6_960, 2_254));

        let w_nbsp = parse_wallet_text("₽\u{00a0}5\u{202f}260\u{202f}094 €\u{00a0}6\u{00a0}960 $\u{00a0}2\u{00a0}254").unwrap();
        assert_eq!((w_nbsp.rub, w_nbsp.eur, w_nbsp.usd), (5_260_094, 6_960, 2_254));

        let w_slashed = parse_wallet_text("P 5 260 Ø94 e 6 96Ø S 2 254").unwrap();
        assert_eq!((w_slashed.rub, w_slashed.eur, w_slashed.usd), (5_260_094, 6_960, 2_254));

        // Standalone '|' separator artifact must NOT be appended as digit '1'.
        let w_pipe = parse_wallet_text("P 5 260 094 e 6 960 | s 2 254").unwrap();
        assert_eq!((w_pipe.rub, w_pipe.eur, w_pipe.usd), (5_260_094, 6_960, 2_254));

        // Corrupted trailing digit groups must invalidate the amount instead of returning a prefix.
        assert!(parse_wallet_text("P 5 260 0q4 e 6 960 s 2 254").is_none());
        assert!(parse_wallet_text("P 5 260 €6 s 2 25z").is_none());
        assert!(parse_wallet_text("P 5 e 6 960 | s 2 25z").is_none());
        assert!(parse_wallet_text("P 5260 e 6 960 s 2 25z").is_none());
    }

    #[test]
    fn per_trader_validation_rejects_bad_values_without_frame_gate() {
        let mk = |reps: &[Option<f64>]| -> Vec<TraderReading> {
            TRADERS
                .iter()
                .zip(reps.iter())
                .map(|(&name, &rep)| TraderReading {
                    trader: name.to_string(),
                    ll: Some(1),
                    rep,
                    locked: rep.is_none(),
                })
                .collect()
        };

        // Even 1/9 or 3/9 valid traders pass cleanly — no >=7/9 frame gate.
        let three = mk(&[Some(0.7), Some(0.6), Some(0.27), None, None, None, None, None, None]);
        let (v3, bad3) = partition_valid_trader_readings(&three);
        assert_eq!(v3.len(), 9);
        assert_eq!(v3.iter().filter(|r| r.rep.is_some()).count(), 3);
        assert!(bad3.is_empty());

        // Single out-of-range rep is filtered individually; all other 7 valid traders remain.
        let bad_val = mk(&[Some(12.5), Some(0.6), Some(0.27), Some(0.2), Some(0.4), Some(0.6), Some(0.95), Some(0.7), None]);
        let (v_bad, bad) = partition_valid_trader_readings(&bad_val);
        assert_eq!(bad.len(), 1);
        assert_eq!(bad[0].0.trader, "Prapor");
        assert_eq!(v_bad.iter().filter(|r| r.rep.is_some()).count(), 7);
    }

    #[test]
    fn apply_trading_preserves_ll_when_unread_and_skips_unchanged() {
        let mut manual = Manual::default();
        manual.trader_state.insert(
            "Prapor".into(),
            TraderState {
                ll: Some(2),
                rep: Some(0.65),
                captured_utc: Some("2026-12-28T00:00:00Z".into()),
            },
        );
        let parsed = ParsedTrading {
            traders: vec![
                TraderReading { trader: "Prapor".into(), ll: None, rep: Some(0.70), locked: false },
                TraderReading { trader: "Ref".into(), ll: Some(1), rep: None, locked: true },
            ],
            wallet: Some(Wallet { rub: 100, eur: 20, usd: 5, captured_utc: None }),
            wallet_raw_ocr: None,
            level: Some(17),
            reps_count: 1,
            lls_count: 1,
        };
        let (sc, wc) = apply_trading_to_manual(&mut manual, &parsed, "2026-12-28T01:00:00Z");
        assert!(sc && wc);
        let pr = manual.trader_state.get("Prapor").unwrap();
        assert_eq!(pr.ll, Some(2)); // preserved!
        assert_eq!(pr.rep, Some(0.70));
        assert_eq!(pr.captured_utc.as_deref(), Some("2026-12-28T01:00:00Z"));
        let rf = manual.trader_state.get("Ref").unwrap();
        assert_eq!(rf.ll, Some(1));
        assert_eq!(rf.rep, None);
        assert_eq!(
            manual.level_captured.as_ref().map(|c| (c.value, c.captured_utc.as_deref())),
            Some((17, Some("2026-12-28T01:00:00Z")))
        );

        // Re-applying identical values reports NO change.
        let (sc2, wc2, lc2) = apply_trading_to_manual_full(&mut manual, &parsed, "2026-12-28T02:00:00Z", true);
        assert!(!sc2 && !wc2 && !lc2);
        assert_eq!(
            manual.trader_state.get("Prapor").unwrap().captured_utc.as_deref(),
            Some("2026-12-28T01:00:00Z")
        );
    }

    #[test]
    fn parse_player_level_checks_bounds_and_ignores_next_ll() {
        assert_eq!(parse_player_level_text("Current attitude: I LVL 17 0.20 616.7k (spent)"), Some(17));
        assert_eq!(parse_player_level_text("Current attitude: LVL 1"), Some(1));
        assert_eq!(parse_player_level_text("Current attitude: LVL 79"), Some(79));
        assert_eq!(parse_player_level_text("Current attitude: LVL17"), Some(17));
        assert_eq!(parse_player_level_text("Current attitude: LVL:17"), Some(17));
        assert_eq!(parse_player_level_text("Current attitude: LV1 17"), Some(17));
        assert_eq!(parse_player_level_text("Current attitude: LVL 0"), None);
        assert_eq!(parse_player_level_text("Current attitude: LVL 80"), None);
        assert_eq!(parse_player_level_text("Current attitude: LVL 170"), None);
        assert_eq!(parse_player_level_text("Next Loyalty Level: II LVL 7 0.60"), None);
        assert_eq!(parse_player_level_text("Current attitude: garbage"), None);
        assert_eq!(parse_player_level_text(""), None);
    }

    #[test]
    fn wallet_confirmer_6952_6_6952_never_writes_6_and_requires_two_reads_for_first_and_change() {
        let dir = std::env::temp_dir().join(format!("eft-hq-wallet-confirm-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let mk_wallet = |rub, eur, usd| Wallet {
            rub,
            eur,
            usd,
            captured_utc: None,
        };
        let mk_trading = |wallet: Option<Wallet>, level: Option<i64>| ParsedTrading {
            traders: TRADERS
                .iter()
                .take(8)
                .map(|&name| TraderReading {
                    trader: name.to_string(),
                    ll: Some(2),
                    rep: Some(0.60),
                    locked: false,
                })
                .collect(),
            wallet,
            wallet_raw_ocr: None,
            level,
            reps_count: 8,
            lls_count: 8,
        };

        let mut confirmer = WalletConfirmer::new();
        let mut sconf = StandingsConfirmer::new();
        let w_6952 = mk_wallet(3_884_008, 6952, 1197);
        let w_6 = mk_wallet(3_884_008, 6, 1197);
        let w_6256 = mk_wallet(3_884_008, 6256, 1197);

        // First-ever wallet (no prior value) needs two consecutive agreeing reads.
        let r1 = apply_trading_read_to_dir(&dir, &mk_trading(Some(w_6952.clone()), Some(17)), "2026-12-28T01:00:00Z", &mut confirmer, &mut sconf);
        assert!(r1.accepted);
        assert!(r1.wallet_unconfirmed);
        assert_eq!(state::load_manual(&dir).wallet, None);

        // Second consecutive read confirms 6952 and writes it.
        let r2 = apply_trading_read_to_dir(&dir, &mk_trading(Some(w_6952.clone()), Some(17)), "2026-12-28T01:00:02Z", &mut confirmer, &mut sconf);
        assert!(r2.accepted);
        assert!(!r2.wallet_unconfirmed);
        assert_eq!(
            state::load_manual(&dir).wallet.as_ref().map(|w| (w.rub, w.eur, w.usd)),
            Some((3_884_008, 6952, 1197))
        );

        // Regression sequence: 6952 -> 6 -> 6952 must NEVER write 6 (rejected outright as truncation).
        let r3 = apply_trading_read_to_dir(&dir, &mk_trading(Some(w_6952.clone()), Some(17)), "2026-12-28T01:00:04Z", &mut confirmer, &mut sconf);
        assert!(r3.accepted && !r3.wallet_unconfirmed && !r3.updated);

        let r4 = apply_trading_read_to_dir(&dir, &mk_trading(Some(w_6.clone()), Some(17)), "2026-12-28T01:00:06Z", &mut confirmer, &mut sconf);
        assert!(r4.accepted && !r4.wallet_unconfirmed);
        assert_eq!(r4.reason.as_deref(), Some(WALLET_SUSPECTED_TRUNCATION_REASON));
        assert_eq!(
            state::load_manual(&dir).wallet.as_ref().map(|w| w.eur),
            Some(6952),
            "EUR:6 read must be rejected as suspected truncation and NOT overwrite EUR:6952"
        );

        let r5 = apply_trading_read_to_dir(&dir, &mk_trading(Some(w_6952.clone()), Some(17)), "2026-12-28T01:00:08Z", &mut confirmer, &mut sconf);
        assert!(r5.accepted && !r5.wallet_unconfirmed && !r5.updated);
        assert_eq!(state::load_manual(&dir).wallet.as_ref().map(|w| w.eur), Some(6952));

        // Non-truncated change interrupted by unchanged read must NOT confirm on retry.
        let r6 = apply_trading_read_to_dir(&dir, &mk_trading(Some(w_6256.clone()), Some(17)), "2026-12-28T01:00:10Z", &mut confirmer, &mut sconf);
        assert!(r6.wallet_unconfirmed);
        assert_eq!(state::load_manual(&dir).wallet.as_ref().map(|w| w.eur), Some(6952));
        let r6b = apply_trading_read_to_dir(&dir, &mk_trading(Some(w_6952.clone()), Some(17)), "2026-12-28T01:00:11Z", &mut confirmer, &mut sconf);
        assert!(!r6b.wallet_unconfirmed && !r6b.updated);

        // Missing wallet between two identical changed reads must NOT confirm.
        let r7a = apply_trading_read_to_dir(&dir, &mk_trading(Some(w_6256.clone()), None), "2026-12-28T01:00:12Z", &mut confirmer, &mut sconf);
        assert!(r7a.wallet_unconfirmed);
        let r7 = apply_trading_read_to_dir(&dir, &mk_trading(None, None), "2026-12-28T01:00:13Z", &mut confirmer, &mut sconf);
        assert!(r7.accepted);
        let r8 = apply_trading_read_to_dir(&dir, &mk_trading(Some(w_6256.clone()), None), "2026-12-28T01:00:14Z", &mut confirmer, &mut sconf);
        assert!(r8.wallet_unconfirmed);
        assert_eq!(state::load_manual(&dir).wallet.as_ref().map(|w| w.eur), Some(6952));

        // Stash path rejects truncation outright and requires two reads for non-truncated changes.
        let s_trunc = apply_stash_read_to_dir(&dir, &w_6, "2026-12-28T01:00:15Z", &mut confirmer);
        assert!(!s_trunc.accepted && !s_trunc.wallet_unconfirmed && !s_trunc.updated);
        assert_eq!(s_trunc.reason.as_deref(), Some(WALLET_SUSPECTED_TRUNCATION_REASON));
        assert_eq!(state::load_manual(&dir).wallet.as_ref().map(|w| w.eur), Some(6952));

        // Legitimate change confirmed by two consecutive reads (6256 -> 6256) IS written.
        let r9 = apply_trading_read_to_dir(&dir, &mk_trading(Some(w_6256.clone()), Some(17)), "2026-12-28T01:00:16Z", &mut confirmer, &mut sconf);
        assert!(r9.wallet_unconfirmed);
        assert_eq!(state::load_manual(&dir).wallet.as_ref().map(|w| w.eur), Some(6952));
        let r10 = apply_trading_read_to_dir(&dir, &mk_trading(Some(w_6256.clone()), Some(17)), "2026-12-28T01:00:18Z", &mut confirmer, &mut sconf);
        assert!(!r10.wallet_unconfirmed && r10.updated);
        assert_eq!(state::load_manual(&dir).wallet.as_ref().map(|w| w.eur), Some(6256));

        // Stash path also requires two-read confirmation for legitimate non-truncated changes.
        let w_6000 = mk_wallet(3_884_008, 6000, 1197);
        let s1 = apply_stash_read_to_dir(&dir, &w_6000, "2026-12-28T01:00:20Z", &mut confirmer);
        assert!(!s1.accepted && s1.wallet_unconfirmed && !s1.updated);
        assert_eq!(state::load_manual(&dir).wallet.as_ref().map(|w| w.eur), Some(6256));

        let log = std::fs::read_to_string(dir.join("capture.log")).unwrap();
        assert!(log.contains("TRADING DISCARDED reason=\"suspected truncation\""));
        assert!(log.contains("STASH DISCARDED reason=\"suspected truncation\""));
        assert!(log.contains("TRADING DISCARDED reason=\"wallet not confirmed\""));
        assert!(log.contains("STASH DISCARDED reason=\"wallet not confirmed\""));
        assert!(log.contains("level=17"));
        assert!(log.contains("level=MISSING"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn trading_read_with_missing_level_still_writes_standings_and_wallet() {
        let dir = std::env::temp_dir().join(format!("eft-hq-missing-lvl-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let parsed = ParsedTrading {
            traders: TRADERS
                .iter()
                .take(8)
                .map(|&name| TraderReading {
                    trader: name.to_string(),
                    ll: Some(2),
                    rep: Some(0.55),
                    locked: false,
                })
                .collect(),
            wallet: Some(Wallet { rub: 500, eur: 10, usd: 2, captured_utc: None }),
            wallet_raw_ocr: None,
            level: None,
            reps_count: 8,
            lls_count: 8,
        };
        let mut confirmer = WalletConfirmer::new();
        let mut sconf = StandingsConfirmer::new();
        let r1 = apply_trading_read_to_dir(&dir, &parsed, "2026-12-28T01:00:00Z", &mut confirmer, &mut sconf);
        // First read: wallet AND standings are both changed values awaiting
        // two-read confirmation (v2.10), so nothing is written yet.
        assert!(r1.accepted && !r1.updated);
        let r2 = apply_trading_read_to_dir(&dir, &parsed, "2026-12-28T01:00:02Z", &mut confirmer, &mut sconf);
        assert!(r2.accepted && r2.updated);

        let manual = state::load_manual(&dir);
        assert_eq!(manual.trader_state.len(), 8);
        assert_eq!(manual.wallet.as_ref().map(|w| (w.rub, w.eur, w.usd)), Some((500, 10, 2)));
        assert_eq!(manual.level_captured, None);

        let log = std::fs::read_to_string(dir.join("capture.log")).unwrap();
        assert!(log.contains("level=MISSING"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn snapshot_level_picks_newest_of_log_captured_and_manual() {
        use crate::meta::Meta;
        use crate::parser::Event;
        use crate::state::{build_snapshot, Cursor};
        use serde_json::json;

        let mk_ev = |ts: i64, lv: i64| Event {
            id: format!("ev-{}", ts),
            v: 1,
            ts,
            kind: "level.observed".into(),
            session: Some("s1".into()),
            data: json!({ "level": lv }),
        };

        let mut manual = Manual {
            level: Some(16),
            level_updated_utc: Some("2026-12-28T10:00:00Z".into()),
            level_captured: Some(CapturedLevel {
                value: 17,
                captured_utc: Some("2026-12-28T11:00:00Z".into()),
            }),
            ..Default::default()
        };
        let log_old = vec![mk_ev(crate::timeutil::parse_iso("2026-12-28T09:00:00Z").unwrap(), 15)];
        let snap1 = build_snapshot(&log_old, &manual, &Meta::default(), &Cursor::default());
        assert_eq!(snap1["level"]["value"], 17);
        assert_eq!(snap1["level"]["source"], "capture");

        // Newer log observation wins.
        let log_new = vec![mk_ev(crate::timeutil::parse_iso("2026-12-28T12:00:00Z").unwrap(), 18)];
        let snap2 = build_snapshot(&log_new, &manual, &Meta::default(), &Cursor::default());
        assert_eq!(snap2["level"]["value"], 18);
        assert_eq!(snap2["level"]["source"], "log");

        // Newer manual override wins.
        manual.level = Some(19);
        manual.level_updated_utc = Some("2026-12-28T13:00:00Z".into());
        let snap3 = build_snapshot(&log_new, &manual, &Meta::default(), &Cursor::default());
        assert_eq!(snap3["level"]["value"], 19);
        assert_eq!(snap3["level"]["source"], "manual");
    }

    #[test]
    fn ll_badge_classifier_reads_synthetic_roman_numerals() {
        let render = |tmpl: &[u8; 256]| -> (Vec<u8>, usize, usize) {
            let (w, h) = (27usize, 27usize);
            let mut luma = vec![205u8; w * h];
            for ny in 0..16 {
                for nx in 0..16 {
                    if tmpl[ny * 16 + nx] != 0 {
                        let px = 4 + nx;
                        let py = 4 + ny;
                        if px < w && py < h {
                            luma[py * w + px] = 45;
                        }
                    }
                }
            }
            (luma, w, h)
        };
        let (b1, w, h) = render(&TEMPLATE_I);
        assert_eq!(classify_ll_badge_luma(&b1, w, h), Some(1));
        let (b2, w, h) = render(&TEMPLATE_II);
        assert_eq!(classify_ll_badge_luma(&b2, w, h), Some(2));
        let (b3, w, h) = render(&TEMPLATE_III);
        assert_eq!(classify_ll_badge_luma(&b3, w, h), Some(3));
        let (b4, w, h) = render(&TEMPLATE_IV);
        assert_eq!(classify_ll_badge_luma(&b4, w, h), Some(4));

        // Blank badge -> None (never guess!).
        let blank = vec![205u8; 27 * 27];
        assert_eq!(classify_ll_badge_luma(&blank, 27, 27), None);
    }

    #[test]
    fn ocr_snippet_normalizes_quotes_whitespace_and_truncates() {
        assert_eq!(format_ocr_snippet("  line1\n\t\"quoted\"\r\nline2  "), "line1 'quoted' line2");
        assert_eq!(format_ocr_snippet("   \n\t  "), "");
        let exact_with_ws = format!("{}   \n", "a".repeat(MAX_LOGGED_OCR_LEN));
        assert_eq!(format_ocr_snippet(&exact_with_ws).chars().count(), MAX_LOGGED_OCR_LEN);
        let long = "a".repeat(MAX_LOGGED_OCR_LEN + 50);
        let snip = format_ocr_snippet(&long);
        assert!(snip.ends_with("..."));
        assert_eq!(snip.chars().count(), MAX_LOGGED_OCR_LEN + 3);
    }

    #[test]
    fn trading_wallet_parse_discard_logs_raw_ocr_and_is_not_worker_error() {
        let dir = std::env::temp_dir().join(format!("eft-hq-wallet-ocr-log-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let parsed = ParsedTrading {
            traders: TRADERS
                .iter()
                .take(8)
                .map(|&name| TraderReading {
                    trader: name.to_string(),
                    ll: Some(2),
                    rep: Some(0.55),
                    locked: false,
                })
                .collect(),
            wallet: None,
            wallet_raw_ocr: Some("WEIGHT 34.2 / 60.0\n\"NO RUB\"".into()),
            level: Some(17),
            reps_count: 8,
            lls_count: 8,
        };
        let mut confirmer = WalletConfirmer::new();
        let mut sconf = StandingsConfirmer::new();
        let out = apply_trading_read_to_dir(&dir, &parsed, "2026-12-29T03:00:00Z", &mut confirmer, &mut sconf);
        assert!(out.accepted);
        assert!(!out.is_worker_error);

        let log = std::fs::read_to_string(dir.join("capture.log")).unwrap();
        assert!(log.contains("TRADING DISCARDED reason=\"could not parse RUB/EUR/USD wallet totals from TRADING region\" ocr=\"WEIGHT 34.2 / 60.0 'NO RUB'\""));

        // Partial 3/9 standings read is ACCEPTED under the v2.2.2 mosaic model
        // (no >=7/9 gate), logging wallet parse failure independently without worker error.
        let low_reps = ParsedTrading {
            traders: parsed.traders[..3].to_vec(),
            wallet: None,
            wallet_raw_ocr: Some("GARBAGE 123".into()),
            level: None,
            reps_count: 3,
            lls_count: 3,
        };
        let out2 = apply_trading_read_to_dir(&dir, &low_reps, "2026-12-29T03:00:02Z", &mut confirmer, &mut sconf);
        assert!(out2.accepted);
        assert!(!out2.is_worker_error);
        let log2 = std::fs::read_to_string(dir.join("capture.log")).unwrap();
        assert!(log2.contains("reps=3/9"));
        assert!(log2.contains("ocr=\"GARBAGE 123\""));

        // Completely empty frame (0/9 reps, unparsed wallet, missing level) discards cleanly with wallet_ocr.
        let empty = ParsedTrading {
            traders: Vec::new(),
            wallet: None,
            wallet_raw_ocr: Some("EMPTY GARBAGE".into()),
            level: None,
            reps_count: 0,
            lls_count: 0,
        };
        let out3 = apply_trading_read_to_dir(&dir, &empty, "2026-12-29T03:00:04Z", &mut confirmer, &mut sconf);
        assert!(!out3.accepted);
        assert!(!out3.is_worker_error);
        let log3 = std::fs::read_to_string(dir.join("capture.log")).unwrap();
        assert!(log3.contains("wallet_ocr=\"EMPTY GARBAGE\""));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn stash_wallet_parse_discard_logs_ocr_field_without_worker_error() {
        let dir = std::env::temp_dir().join(format!("eft-hq-stash-ocr-log-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let item = CaptureWorkItem {
            screen: ScreenKind::Stash,
            frame: crate::capture::CapturedFrame {
                width: 640,
                height: 360,
                bgra: vec![24u8; 640 * 360 * 4],
            },
            region_hash: 42,
            captured_utc: "2026-12-29T03:01:00Z".into(),
        };
        let out = process_capture_item(&dir, &item);
        assert!(!out.accepted);
        assert!(!out.is_worker_error);
        assert!(out
            .reason
            .as_deref()
            .unwrap_or("")
            .contains("could not parse RUB/EUR/USD wallet totals from STASH region"));
        let log = std::fs::read_to_string(dir.join("capture.log")).unwrap();
        assert!(log.contains("STASH DISCARDED reason=\"could not parse RUB/EUR/USD wallet totals from STASH region\" ocr=\""));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn truncation_and_magnitude_helpers_exact_boundaries() {
        // Leading 3-digit-group prefixes.
        assert!(is_leading_digit_group_prefix(6_960, 6));
        assert!(is_leading_digit_group_prefix(5_249_736, 5));
        assert!(is_leading_digit_group_prefix(5_249_736, 5_249));
        assert!(is_leading_digit_group_prefix(12_345_678, 12_345));
        assert!(is_leading_digit_group_prefix(12_345_678, 12));
        assert!(is_leading_digit_group_prefix(5_057, 5));
        assert!(!is_leading_digit_group_prefix(4_953_063, 5_057)); // caught by magnitude guard
        assert!(!is_leading_digit_group_prefix(5_249_736, 5_249_736));
        assert!(!is_leading_digit_group_prefix(4_835_179, 4_862_342));
        assert!(!is_leading_digit_group_prefix(6_960, 0));

        // Exact >=90% drop boundary (candidate * 10 <= confirmed).
        assert!(is_magnitude_drop_90pct(1_000, 100)); // 90.0% drop
        assert!(!is_magnitude_drop_90pct(1_000, 101)); // 89.9% drop
        assert!(is_magnitude_drop_90pct(4_953_063, 5_057));
        assert!(is_magnitude_drop_90pct(5_057, 5));
        assert!(is_magnitude_drop_90pct(6_960, 6));
        assert!(is_magnitude_drop_90pct(4_881_363, 4_063));
        assert!(is_magnitude_drop_90pct(5_249_736, 5_260));
        assert!(!is_magnitude_drop_90pct(4_835_179, 4_862_342));
        assert!(!is_magnitude_drop_90pct(4_835_179, 4_000_000));
        assert!(!is_magnitude_drop_90pct(0, 0));
    }

    #[test]
    fn wallet_truncation_guards_replay_2026_12_29_sequences() {
        let dir = std::env::temp_dir().join(format!("eft-hq-trunc-replay-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let mk_wallet = |rub, eur, usd| Wallet {
            rub,
            eur,
            usd,
            captured_utc: None,
        };
        let mk_trading = |wallet: Wallet, raw_ocr: &str| ParsedTrading {
            traders: TRADERS
                .iter()
                .take(8)
                .map(|&name| TraderReading {
                    trader: name.to_string(),
                    ll: Some(2),
                    rep: Some(0.60),
                    locked: false,
                })
                .collect(),
            wallet: Some(wallet),
            wallet_raw_ocr: Some(raw_ocr.to_string()),
            level: Some(18),
            reps_count: 8,
            lls_count: 8,
        };

        // Seed persisted manual.wallet as confirmed EUR:6,960, RUB:4,953,063, USD:2,254.
        let mut seed = Manual::default();
        seed.wallet = Some(Wallet {
            rub: 4_953_063,
            eur: 6_960,
            usd: 2_254,
            captured_utc: Some("2026-12-29T03:28:21Z".into()),
        });
        state::save_manual(&dir, &seed).unwrap();

        // Sequence 1 (fresh confirmer simulating restart): [confirmed EUR 6,960 -> 6 -> 6] never writes 6.
        let mut confirmer = WalletConfirmer::new();
        let mut sconf = StandingsConfirmer::new();
        for (ts, ocr) in [
            ("2026-12-29T03:28:23Z", "P 4 953 063 e 6 s 2254"),
            ("2026-12-29T03:28:25Z", "P 4 953 063 e 6 s 2254"),
        ] {
            let out = apply_trading_read_to_dir(
                &dir,
                &mk_trading(mk_wallet(4_953_063, 6, 2_254), ocr),
                ts,
                &mut confirmer,
            &mut sconf);
            assert!(out.accepted);
            assert!(!out.wallet_unconfirmed);
            assert_eq!(out.reason.as_deref(), Some(WALLET_SUSPECTED_TRUNCATION_REASON));
            assert_eq!(state::load_manual(&dir).wallet.as_ref().map(|w| w.eur), Some(6_960));
        }

        // Sequence 2: [confirmed RUB 4,953,063 -> 5,057 -> 5,057] never writes 5,057.
        for ts in ["2026-12-29T03:28:53Z", "2026-12-29T03:29:03Z"] {
            let out = apply_trading_read_to_dir(
                &dir,
                &mk_trading(mk_wallet(5_057, 6_960, 2_254), "P 5 057 e 6 960 s 2254"),
                ts,
                &mut confirmer,
            &mut sconf);
            assert!(!out.wallet_unconfirmed);
            assert_eq!(out.reason.as_deref(), Some(WALLET_SUSPECTED_TRUNCATION_REASON));
            assert_eq!(state::load_manual(&dir).wallet.as_ref().map(|w| w.rub), Some(4_953_063));
        }

        // Sequence 3: [confirmed RUB 4,953,063 -> 5 -> 5] never writes 5.
        for ts in ["2026-12-29T03:29:07Z", "2026-12-29T03:29:09Z"] {
            let out = apply_trading_read_to_dir(
                &dir,
                &mk_trading(mk_wallet(5, 6_960, 2_254), "P 5 e 6 960 s 2254"),
                ts,
                &mut confirmer,
            &mut sconf);
            assert!(!out.wallet_unconfirmed);
            assert_eq!(out.reason.as_deref(), Some(WALLET_SUSPECTED_TRUNCATION_REASON));
            assert_eq!(state::load_manual(&dir).wallet.as_ref().map(|w| w.rub), Some(4_953_063));
        }

        // Sequence 4: fresh restart with persisted RUB:5,249,736 rejects prefix 5,249 -> 5,249 and 5 -> 5 on first read.
        let mut restart_manual = state::load_manual(&dir);
        restart_manual.wallet = Some(Wallet {
            rub: 5_249_736,
            eur: 6_960,
            usd: 2_254,
            captured_utc: Some("2026-12-29T03:29:17Z".into()),
        });
        state::save_manual(&dir, &restart_manual).unwrap();
        let mut restarted_confirmer = WalletConfirmer::new();
        let mut sconf = StandingsConfirmer::new();
        for (ts, rub, ocr) in [
            ("2026-12-29T03:29:19Z", 5_249, "P 5 249 e 6 960 s 2254"),
            ("2026-12-29T03:29:21Z", 5_249, "P 5 249 e 6 960 s 2254"),
            ("2026-12-29T03:29:23Z", 5, "P 5 e 6 960 s 2254"),
            ("2026-12-29T03:29:25Z", 5, "P 5 e 6 960 s 2254"),
        ] {
            let out = apply_trading_read_to_dir(
                &dir,
                &mk_trading(mk_wallet(rub, 6_960, 2_254), ocr),
                ts,
                &mut restarted_confirmer,
            &mut sconf);
            assert!(!out.wallet_unconfirmed);
            assert_eq!(out.reason.as_deref(), Some(WALLET_SUSPECTED_TRUNCATION_REASON));
            assert_eq!(state::load_manual(&dir).wallet.as_ref().map(|w| w.rub), Some(5_249_736));
        }

        // STASH path also rejects truncation suspect with OCR snippet and never writes.
        let stash_out = apply_stash_read_to_dir_with_ocr(
            &dir,
            &mk_wallet(5_249, 6, 2_254),
            Some("P 5 249 e 6 s 2254"),
            "2026-12-29T03:29:27Z",
            &mut restarted_confirmer,
        );
        assert!(!stash_out.accepted && !stash_out.updated && !stash_out.wallet_unconfirmed);
        assert_eq!(stash_out.reason.as_deref(), Some(WALLET_SUSPECTED_TRUNCATION_REASON));
        assert_eq!(
            state::load_manual(&dir).wallet.as_ref().map(|w| (w.rub, w.eur, w.usd)),
            Some((5_249_736, 6_960, 2_254))
        );

        // Direct defense-in-depth: apply_wallet_to_manual also refuses truncation suspects.
        let mut m = state::load_manual(&dir);
        assert!(!apply_wallet_to_manual(&mut m, &mk_wallet(5, 6, 2_254), "2026-12-29T03:29:29Z"));
        assert!(!apply_wallet_to_manual(&mut m, &mk_wallet(5_249, 6_960, 2_254), "2026-12-29T03:29:29Z"));
        assert_eq!(m.wallet.as_ref().map(|w| (w.rub, w.eur, w.usd)), Some((5_249_736, 6_960, 2_254)));

        // Legitimate rising sequence from selling: 4,835,179 -> 4,862,342 -> 4,862,342 confirms and writes.
        let mut sell_manual = state::load_manual(&dir);
        sell_manual.wallet = Some(Wallet {
            rub: 4_835_179,
            eur: 6_960,
            usd: 2_254,
            captured_utc: Some("2026-12-29T03:27:55Z".into()),
        });
        state::save_manual(&dir, &sell_manual).unwrap();
        let mut sell_confirmer = WalletConfirmer::new();
        let mut sconf = StandingsConfirmer::new();
        let s1 = apply_trading_read_to_dir(
            &dir,
            &mk_trading(mk_wallet(4_862_342, 6_960, 2_254), "P 4 862 342 e 6 960 s 2254"),
            "2026-12-29T03:27:57Z",
            &mut sell_confirmer,
        &mut sconf);
        assert!(s1.accepted && s1.wallet_unconfirmed);
        assert_eq!(state::load_manual(&dir).wallet.as_ref().map(|w| w.rub), Some(4_835_179));

        let s2 = apply_trading_read_to_dir(
            &dir,
            &mk_trading(mk_wallet(4_862_342, 6_960, 2_254), "P 4 862 342 e 6 960 s 2254"),
            "2026-12-29T03:27:59Z",
            &mut sell_confirmer,
        &mut sconf);
        assert!(s2.accepted && !s2.wallet_unconfirmed && s2.updated);
        assert_eq!(state::load_manual(&dir).wallet.as_ref().map(|w| w.rub), Some(4_862_342));

        // Verify capture.log recorded per-currency suspected truncation reason + OCR snippets.
        let log = std::fs::read_to_string(dir.join("capture.log")).unwrap();
        assert!(log.contains(
            "TRADING DISCARDED reason=\"suspected truncation\" currency=EUR candidate=EUR:6 ocr=\"P 4 953 063 e 6 s 2254\""
        ));
        assert!(log.contains(
            "TRADING DISCARDED reason=\"suspected truncation\" currency=RUB candidate=RUB:5057 ocr=\"P 5 057 e 6 960 s 2254\""
        ));
        assert!(log.contains(
            "TRADING DISCARDED reason=\"suspected truncation\" currency=RUB candidate=RUB:5 ocr=\"P 5 e 6 960 s 2254\""
        ));
        assert!(log.contains(
            "STASH DISCARDED reason=\"suspected truncation\" currency=RUB candidate=RUB:5249 ocr=\"P 5 249 e 6 s 2254\""
        ));
        assert!(log.contains(
            "STASH DISCARDED reason=\"suspected truncation\" currency=EUR candidate=EUR:6 ocr=\"P 5 249 e 6 s 2254\""
        ));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn wallet_per_currency_live_proof_updates_rub_while_eur_truncated() {
        let dir = std::env::temp_dir().join(format!(
            "eft-hq-wallet-live-proof-{}-{}",
            std::process::id(),
            timeutil_test_seq()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        // Exact stored wallet from Jesse's Dec 29 manual.json.
        let mut seed = Manual::default();
        seed.wallet = Some(Wallet {
            rub: 5_108_407,
            eur: 6_960,
            usd: 2_254,
            captured_utc: Some("2026-12-29T05:47:37Z".into()),
        });
        state::save_manual(&dir, &seed).unwrap();

        // Exact OCR string from Jesse's Dec 29 capture.log (15+ repeated reads).
        let live_ocr = "P 5 348 207 e 6 s 2 254";
        let partial = parse_wallet_partial_text(live_ocr);
        assert_eq!(
            partial,
            PartialWallet {
                rub: Some(5_348_207),
                eur: Some(6),
                usd: Some(2_254),
            }
        );

        let mk_trading = |raw_ocr: &str| ParsedTrading {
            traders: TRADERS
                .iter()
                .take(8)
                .map(|&name| TraderReading {
                    trader: name.to_string(),
                    ll: Some(2),
                    rep: Some(0.60),
                    locked: false,
                })
                .collect(),
            wallet: parse_wallet_text(raw_ocr),
            wallet_raw_ocr: Some(raw_ocr.to_string()),
            level: Some(19),
            reps_count: 8,
            lls_count: 8,
        };

        let mut confirmer = WalletConfirmer::new();
        let mut sconf = StandingsConfirmer::new();
        // Read 1: RUB unconfirmed, EUR rejected as suspected truncation, USD unchanged.
        let r1 = apply_trading_read_to_dir(
            &dir,
            &mk_trading(live_ocr),
            "2026-12-29T06:25:14Z",
            &mut confirmer,
        &mut sconf);
        assert!(r1.accepted);
        assert!(r1.wallet_unconfirmed);
        assert_eq!(r1.reason.as_deref(), Some(WALLET_SUSPECTED_TRUNCATION_REASON));
        assert_eq!(
            state::load_manual(&dir).wallet.as_ref().map(|w| (w.rub, w.eur, w.usd)),
            Some((5_108_407, 6_960, 2_254))
        );

        // Read 2: RUB confirms independently -> updates to 5,348,207; EUR holds 6,960; USD holds 2,254.
        let r2 = apply_trading_read_to_dir(
            &dir,
            &mk_trading(live_ocr),
            "2026-12-29T06:25:16Z",
            &mut confirmer,
        &mut sconf);
        assert!(r2.accepted && r2.updated);
        assert!(!r2.wallet_unconfirmed);
        assert_eq!(
            state::load_manual(&dir).wallet.as_ref().map(|w| (w.rub, w.eur, w.usd)),
            Some((5_348_207, 6_960, 2_254))
        );

        // Repeat 15 more times: EUR=6 NEVER confirms, RUB and USD hold steady.
        for i in 0..15 {
            let ts = format!("2026-12-29T06:25:{:02}Z", 18 + i * 2);
            let ri = apply_trading_read_to_dir(&dir, &mk_trading(live_ocr), &ts, &mut confirmer, &mut sconf);
            assert!(ri.accepted && !ri.updated && !ri.wallet_unconfirmed);
            assert_eq!(
                state::load_manual(&dir).wallet.as_ref().map(|w| (w.rub, w.eur, w.usd)),
                Some((5_348_207, 6_960, 2_254))
            );
        }

        // Same live string on STASH path also updates RUB independently while holding EUR & USD.
        let mut seed_stash = Manual::default();
        seed_stash.wallet = Some(Wallet {
            rub: 5_108_407,
            eur: 6_960,
            usd: 2_254,
            captured_utc: Some("2026-12-29T05:47:37Z".into()),
        });
        state::save_manual(&dir, &seed_stash).unwrap();
        let mut stash_confirmer = WalletConfirmer::new();
        let mut sconf = StandingsConfirmer::new();
        let s1 = apply_stash_partial_read_to_dir_with_ocr(
            &dir,
            &partial,
            Some(live_ocr),
            "2026-12-29T06:26:00Z",
            &mut stash_confirmer,
        );
        assert!(!s1.accepted && !s1.updated && s1.wallet_unconfirmed);
        let s2 = apply_stash_partial_read_to_dir_with_ocr(
            &dir,
            &partial,
            Some(live_ocr),
            "2026-12-29T06:26:02Z",
            &mut stash_confirmer,
        );
        assert!(s2.accepted && s2.updated && !s2.wallet_unconfirmed);
        assert_eq!(
            state::load_manual(&dir).wallet.as_ref().map(|w| (w.rub, w.eur, w.usd)),
            Some((5_348_207, 6_960, 2_254))
        );

        let log = std::fs::read_to_string(dir.join("capture.log")).unwrap();
        assert!(log.contains(
            "TRADING DISCARDED reason=\"suspected truncation\" currency=EUR candidate=EUR:6 ocr=\"P 5 348 207 e 6 s 2 254\""
        ));
        assert!(log.contains(
            "TRADING DISCARDED reason=\"wallet not confirmed\" currency=RUB candidate=RUB:5348207"
        ));
        assert!(log.contains("wallet=RUB:5348207,EUR:DISCARDED(6),USD:2254"));
        assert!(log.contains("STASH ACCEPTED changed=true wallet=RUB:5348207,EUR:DISCARDED(6),USD:2254"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn wallet_corrupted_group_fixtures_scoped_per_currency() {
        // Strict triple parse still rejects every v1.8.3 corrupted-group fixture.
        // Partial parse rejects ONLY the corrupted currency and keeps clean siblings.
        assert_eq!(
            parse_wallet_partial_text("P 5 260 0q4 e 6 960 s 2 254"),
            PartialWallet {
                rub: None,
                eur: Some(6_960),
                usd: Some(2_254),
            }
        );
        assert_eq!(
            parse_wallet_partial_text("P 5 260 €6 s 2 25z"),
            PartialWallet {
                rub: Some(5_260),
                eur: Some(6),
                usd: None,
            }
        );
        assert_eq!(
            parse_wallet_partial_text("P 5 e 6 960 | s 2 25z"),
            PartialWallet {
                rub: Some(5),
                eur: Some(6_960),
                usd: None,
            }
        );
        assert_eq!(
            parse_wallet_partial_text("P 5260 e 6 960 s 2 25z"),
            PartialWallet {
                rub: Some(5_260),
                eur: Some(6_960),
                usd: None,
            }
        );

        // End-to-end: corrupted RUB ("0q4") never blocks EUR updating from 6960 -> 7010.
        let dir = std::env::temp_dir().join(format!(
            "eft-hq-wallet-corrupt-per-cur-{}-{}",
            std::process::id(),
            timeutil_test_seq()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let mut seed = Manual::default();
        seed.wallet = Some(Wallet {
            rub: 5_260_094,
            eur: 6_960,
            usd: 2_254,
            captured_utc: Some("2026-12-29T05:00:00Z".into()),
        });
        state::save_manual(&dir, &seed).unwrap();

        let mk_trading = |raw_ocr: &str| ParsedTrading {
            traders: TRADERS
                .iter()
                .take(8)
                .map(|&name| TraderReading {
                    trader: name.to_string(),
                    ll: Some(2),
                    rep: Some(0.60),
                    locked: false,
                })
                .collect(),
            wallet: parse_wallet_text(raw_ocr), // None when any currency corrupted
            wallet_raw_ocr: Some(raw_ocr.to_string()),
            level: Some(19),
            reps_count: 8,
            lls_count: 8,
        };

        let mut confirmer = WalletConfirmer::new();
        let mut sconf = StandingsConfirmer::new();
        let ocr_rub_corrupt = "P 5 260 0q4 e 7 010 s 2 254";
        let r1 = apply_trading_read_to_dir(&dir, &mk_trading(ocr_rub_corrupt), "2026-12-29T06:30:00Z", &mut confirmer, &mut sconf);
        assert!(r1.accepted && r1.wallet_unconfirmed);
        assert_eq!(
            state::load_manual(&dir).wallet.as_ref().map(|w| (w.rub, w.eur, w.usd)),
            Some((5_260_094, 6_960, 2_254))
        );
        let r2 = apply_trading_read_to_dir(&dir, &mk_trading(ocr_rub_corrupt), "2026-12-29T06:30:02Z", &mut confirmer, &mut sconf);
        assert!(r2.accepted && r2.updated && !r2.wallet_unconfirmed);
        assert_eq!(
            state::load_manual(&dir).wallet.as_ref().map(|w| (w.rub, w.eur, w.usd)),
            Some((5_260_094, 7_010, 2_254))
        );

        // End-to-end: corrupted USD ("25z") + truncated RUB ("5 260") + truncated EUR ("€6")
        // leaves ALL three stored balances untouched even across repeated reads!
        let ocr_all_bad = "P 5 260 €6 s 2 25z";
        for ts in ["2026-12-29T06:30:04Z", "2026-12-29T06:30:06Z"] {
            let out = apply_trading_read_to_dir(&dir, &mk_trading(ocr_all_bad), ts, &mut confirmer, &mut sconf);
            assert!(out.accepted && !out.updated && !out.wallet_unconfirmed);
            assert_eq!(out.reason.as_deref(), Some(WALLET_SUSPECTED_TRUNCATION_REASON));
            assert_eq!(
                state::load_manual(&dir).wallet.as_ref().map(|w| (w.rub, w.eur, w.usd)),
                Some((5_260_094, 7_010, 2_254))
            );
        }

        // End-to-end: USD flickering between 2300 and 2254 does not block RUB updating cleanly.
        let r_a = apply_trading_read_to_dir(
            &dir,
            &mk_trading("P 5 300 000 e 7 010 s 2 300"),
            "2026-12-29T06:30:08Z",
            &mut confirmer,
        &mut sconf);
        assert!(r_a.wallet_unconfirmed && !r_a.updated);
        let r_b = apply_trading_read_to_dir(
            &dir,
            &mk_trading("P 5 300 000 e 7 010 s 2 254"),
            "2026-12-29T06:30:10Z",
            &mut confirmer,
        &mut sconf);
        assert!(r_b.updated && !r_b.wallet_unconfirmed);
        assert_eq!(
            state::load_manual(&dir).wallet.as_ref().map(|w| (w.rub, w.eur, w.usd)),
            Some((5_300_000, 7_010, 2_254))
        );

        let log = std::fs::read_to_string(dir.join("capture.log")).unwrap();
        assert!(log.contains("currency=RUB"));
        assert!(log.contains("currency=USD"));
        assert!(log.contains("could not parse RUB wallet total"));
        assert!(log.contains("could not parse USD wallet total"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn wallet_initial_seed_waits_for_all_three_confirmed_without_fabricating_zeros() {
        let dir = std::env::temp_dir().join(format!(
            "eft-hq-wallet-init-{}-{}",
            std::process::id(),
            timeutil_test_seq()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let mut confirmer = WalletConfirmer::new();
        let mut sconf = StandingsConfirmer::new();
        let p_partial = PartialWallet {
            rub: Some(5_000_000),
            eur: None,
            usd: Some(2_000),
        };
        let p_full = PartialWallet {
            rub: Some(5_000_000),
            eur: Some(6_500),
            usd: Some(2_000),
        };

        // Two reads missing EUR must NOT create a wallet with eur=0.
        let r1 = apply_stash_partial_read_to_dir_with_ocr(&dir, &p_partial, Some("P 5 000 000 s 2 000"), "2026-12-29T06:40:00Z", &mut confirmer);
        assert!(r1.wallet_unconfirmed && !r1.updated);
        assert_eq!(state::load_manual(&dir).wallet, None);

        let r2 = apply_stash_partial_read_to_dir_with_ocr(&dir, &p_partial, Some("P 5 000 000 s 2 000"), "2026-12-29T06:40:02Z", &mut confirmer);
        assert!(!r2.updated);
        assert_eq!(state::load_manual(&dir).wallet, None);

        // Next two reads include EUR -> RUB and USD stay armed, EUR confirms on second read, all 3 initialize.
        let r3 = apply_stash_partial_read_to_dir_with_ocr(&dir, &p_full, Some("P 5 000 000 e 6 500 s 2 000"), "2026-12-29T06:40:04Z", &mut confirmer);
        assert!(r3.wallet_unconfirmed && !r3.updated);
        assert_eq!(state::load_manual(&dir).wallet, None);

        let r4 = apply_stash_partial_read_to_dir_with_ocr(&dir, &p_full, Some("P 5 000 000 e 6 500 s 2 000"), "2026-12-29T06:40:06Z", &mut confirmer);
        assert!(r4.accepted && r4.updated && !r4.wallet_unconfirmed);
        assert_eq!(
            state::load_manual(&dir).wallet.as_ref().map(|w| (w.rub, w.eur, w.usd)),
            Some((5_000_000, 6_500, 2_000))
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    fn mk_qreading(name: &str, trader: &str, screen: ScreenKind) -> QuestNameReading {
        QuestNameReading {
            name: name.to_string(),
            trader: trader.to_string(),
            raw_ocr: name.to_string(),
            screen,
            objectives: Vec::new(),
        }
    }

    #[test]
    fn quest_name_confirmer_requires_two_consecutive_reads_and_resets_on_flicker() {
        let mut c = QuestNameConfirmer::new();
        let a = mk_qreading("Debut", "Prapor", ScreenKind::TaskDetail);
        let b = mk_qreading("Checking", "Prapor", ScreenKind::TaskDetail);
        let cc = mk_qreading("Shortage", "Therapist", ScreenKind::TasksList);

        // Single frame [A] -> unconfirmed
        let (conf, unconf) = c.confirm_batch(&[a.clone()]);
        assert!(conf.is_empty());
        assert_eq!(unconf, vec![a.clone()]);

        // Second consecutive frame [A] -> confirmed
        let (conf, unconf) = c.confirm_batch(&[a.clone()]);
        assert_eq!(conf, vec![a.clone()]);
        assert!(unconf.is_empty());

        // Third frame [B] -> B unconfirmed, A evicted
        let (conf, unconf) = c.confirm_batch(&[b.clone()]);
        assert!(conf.is_empty());
        assert_eq!(unconf, vec![b.clone()]);

        // Fourth frame [A] -> A must re-confirm after disappearing
        let (conf, unconf) = c.confirm_batch(&[a.clone()]);
        assert!(conf.is_empty());
        assert_eq!(unconf, vec![a.clone()]);

        // Partial overlap: [A, B] -> only A confirms, B is unconfirmed
        let (conf, unconf) = c.confirm_batch(&[a.clone(), b.clone()]);
        assert_eq!(conf, vec![a.clone()]);
        assert_eq!(unconf, vec![b.clone()]);

        // Next batch [A, C] -> A confirms, C unconfirmed
        let (conf, unconf) = c.confirm_batch(&[a.clone(), cc.clone()]);
        assert_eq!(conf, vec![a]);
        assert_eq!(unconf, vec![cc]);
    }

    #[test]
    fn clean_quest_title_and_match_trader_edge_cases() {
        assert_eq!(clean_quest_title("  | • Debut > ]  "), Some("Debut".into()));
        assert_eq!(
            clean_quest_title("  Shootout   Picnic  — "),
            Some("Shootout Picnic".into())
        );
        assert_eq!(clean_quest_title("A"), None);
        assert_eq!(clean_quest_title("12345"), None);
        assert_eq!(clean_quest_title("/// --- |"), None);
        assert_eq!(clean_quest_title(&"X".repeat(97)), None);
        for hdr in [
            "TRADING",
            "TASKS",
            "SERVICES",
            "ACCEPT",
            "COMPLETE",
            "RESTART",
            "LOCKED",
            "AVAILABLE",
            "ACTIVE",
            "OBJECTIVES",
            "REWARDS",
            "STARTING EQUIPMENT",
            "EXP",
            "ROUBLES",
            "EUROS",
            "DOLLARS",
            "SEARCH",
            "SHOW",
            "ALL",
            "TRADER",
            "DESCRIPTION",
            "NEXT LOYALTY LEVEL",
        ] {
            assert_eq!(clean_quest_title(hdr), None, "should reject header {}", hdr);
            assert_eq!(
                clean_quest_title(&hdr.to_ascii_lowercase()),
                None,
                "should reject lowercase header {}",
                hdr
            );
        }

        // Word-bounded trader matching
        assert_eq!(match_trader_name("TRADER: Prapor"), Some("Prapor"));
        assert_eq!(match_trader_name("lightkeeper tasks"), Some("Lightkeeper"));
        assert_eq!(match_trader_name("BTR Driver"), Some("BTR Driver"));
        assert_eq!(match_trader_name("Ref"), Some("Ref"));
        assert_eq!(match_trader_name("Refresh preferences"), None);
        assert_eq!(match_trader_name("No trader here"), None);
    }

    #[test]
    #[test]
    fn v211_parse_task_objectives_keeps_objectives_drops_chrome() {
        let body = "\
ELIMINATION
Eliminate 10 Scavs on Customs
0/10
Find 2 Salewa first aid kits
Hand over the found items
Rewards
Turn in
Some flavor text that is not an objective at all
Survive and extract from the location
Eliminate 10 Scavs on Customs
";
        let got = parse_task_objectives_text(body, "Elimination");
        assert_eq!(
            got,
            vec![
                "Eliminate 10 Scavs on Customs".to_string(),
                "Find 2 Salewa first aid kits".to_string(),
                "Hand over the found items".to_string(),
                "Survive and extract from the location".to_string(),
            ]
        );
        // Ratio-bearing lines count even without a known verb; junk doesn't.
        let got2 = parse_task_objectives_text("Shoot PMCs in the leg 3 times\nStash the package at the pier\nblah", "Elimination");
        assert_eq!(got2.len(), 2);
        assert!(parse_task_objectives_text("", "Elimination").is_empty());
    }

    fn parse_task_detail_and_tasks_list_filter_objectives_and_require_trader() {
        // Task detail prefers strip_trader over context
        let d = parse_task_detail_text("| Bronze Pocket Watch ]", Some("Therapist"), Some("Prapor"))
            .expect("should parse detail");
        assert_eq!(d.name, "Bronze Pocket Watch");
        assert_eq!(d.trader, "Prapor");
        assert_eq!(d.screen, ScreenKind::TaskDetail);

        // Falls back to context_raw when strip_trader is absent
        let d2 = parse_task_detail_text("Sanitary Standards", Some("TRADER: Therapist"), None)
            .expect("should parse detail from context");
        assert_eq!(d2.trader, "Therapist");

        // Missing trader -> None (never guesses!)
        assert_eq!(parse_task_detail_text("Mystery Quest", Some("NO MATCH"), None), None);
        assert_eq!(parse_task_detail_text("OBJECTIVES", Some("Prapor"), None), None);

        // Tasks list parses headers, skips objectives/progress/chrome, deduplicates
        let raw_list = "\
TASKS
Prapor (3)
• Debut
0/5 Eliminate Scavs on Customs
Find 2 MP-133 shotguns
2/5
75%
Hand over the watch
Locate the tanker
Survive and extract
Stash the camera
Mark the fuel tank
Visit the dorms
Kill 3 PMCs
Obtain the folder
Extract from Woods
DEBUT
Shootout Picnic
Therapist
Sanitary Standards - Part 1
OBJECTIVES
REWARDS
";
        let list = parse_tasks_list_text(raw_list, None);
        assert_eq!(list.len(), 3, "got {:?}", list);
        assert_eq!((list[0].name.as_str(), list[0].trader.as_str()), ("Debut", "Prapor"));
        assert_eq!(
            (list[1].name.as_str(), list[1].trader.as_str()),
            ("Shootout Picnic", "Prapor")
        );
        assert_eq!(
            (list[2].name.as_str(), list[2].trader.as_str()),
            ("Sanitary Standards Part 1", "Therapist")
        );

        // Without any trader context, nothing is guessed
        assert!(parse_tasks_list_text("Debut\nChecking", None).is_empty());
    }

    #[test]
    fn detect_selected_trader_from_strip_finds_single_bright_column_and_rejects_ambiguous() {
        let layout = StripLayout {
            strip_y0: 50,
            scale: 1.0,
            card_stride: 160.0,
            card_x0: 10.0,
            badge_dy: 13.0,
            badge_size: 27.0,
        };
        let (w, h) = (1600u32, 320u32);
        let mk_strip = |bright_cols: &[usize]| -> Vec<u8> {
            let mut bgra = vec![40u8; (w * h * 4) as usize];
            for &col in bright_cols {
                let x0 = (layout.card_x0 + col as f32 * layout.card_stride) as u32;
                let x1 = (x0 + 150).min(w);
                for y in 216..260 {
                    for x in x0..x1 {
                        let idx = ((y * w + x) * 4) as usize;
                        bgra[idx] = 185;
                        bgra[idx + 1] = 195;
                        bgra[idx + 2] = 200;
                        bgra[idx + 3] = 255;
                    }
                }
            }
            bgra
        };

        assert_eq!(
            detect_selected_trader_from_strip(&mk_strip(&[3]), w, h, &layout),
            Some("Skier")
        );
        assert_eq!(
            detect_selected_trader_from_strip(&mk_strip(&[]), w, h, &layout),
            None
        );
        assert_eq!(
            detect_selected_trader_from_strip(&mk_strip(&[1, 4]), w, h, &layout),
            None
        );
    }

    #[test]
    fn apply_task_readings_confirms_records_and_respects_known_sources() {
        let dir = std::env::temp_dir().join(format!(
            "eft-hq-task-apply-{}-{}",
            std::process::id(),
            timeutil_test_seq()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        // Seed all three known-quest layers.
        std::fs::write(
            dir.join("tarkov-meta.json"),
            serde_json::to_vec(&serde_json::json!({
                "quests": { "q1": { "name": "Debut", "trader": "Prapor" } }
            }))
            .unwrap(),
        )
        .unwrap();
        std::fs::write(
            dir.join("season_overrides.json"),
            serde_json::to_vec(&serde_json::json!({
                "quests": { "ov1": { "name": "Seasonal Special", "trader": "Skier" } }
            }))
            .unwrap(),
        )
        .unwrap();
        std::fs::write(
            dir.join("user_overrides.json"),
            serde_json::to_vec(&serde_json::json!({
                "quests": { "u1": { "name": "User Mapped Task", "trader": "Mechanic" } }
            }))
            .unwrap(),
        )
        .unwrap();

        let mut confirmer = QuestNameConfirmer::new();
        let unmapped = mk_qreading("Brand New Quest", "Prapor", ScreenKind::TaskDetail);

        // First read -> discarded with quest name not confirmed, nothing written.
        let r1 = apply_task_readings_to_dir(
            &dir,
            ScreenKind::TaskDetail,
            &[unmapped.clone()],
            Some("Brand New Quest"),
            "2026-12-29T05:00:00Z",
            &mut confirmer,
        );
        assert!(!r1.accepted);
        assert!(!r1.updated);
        assert_eq!(r1.reason.as_deref(), Some(QUEST_NAME_NOT_CONFIRMED_REASON));
        assert!(meta::load_quest_candidates(&dir).candidates.is_empty());

        // Second consecutive read -> accepted, recorded with known: false, updated: true.
        let r2 = apply_task_readings_to_dir(
            &dir,
            ScreenKind::TaskDetail,
            &[unmapped],
            Some("Brand New Quest"),
            "2026-12-29T05:00:02Z",
            &mut confirmer,
        );
        assert!(r2.accepted);
        assert!(r2.updated);
        let cf = meta::load_quest_candidates(&dir);
        assert_eq!(cf.candidates.len(), 1);
        assert_eq!(cf.candidates[0].name, "Brand New Quest");
        assert!(!cf.candidates[0].known);

        // Known quests across tarkov-meta, season_overrides, user_overrides:
        // recorded with known: true, updated: false.
        let known_batch = vec![
            mk_qreading("Debut", "Prapor", ScreenKind::TasksList),
            mk_qreading("Seasonal Special", "Skier", ScreenKind::TasksList),
            mk_qreading("User Mapped Task", "Mechanic", ScreenKind::TasksList),
        ];
        let k1 = apply_task_readings_to_dir(
            &dir,
            ScreenKind::TasksList,
            &known_batch,
            None,
            "2026-12-29T05:00:04Z",
            &mut confirmer,
        );
        assert!(!k1.accepted && !k1.updated);
        let k2 = apply_task_readings_to_dir(
            &dir,
            ScreenKind::TasksList,
            &known_batch,
            None,
            "2026-12-29T05:00:06Z",
            &mut confirmer,
        );
        assert!(k2.accepted);
        assert!(!k2.updated, "known quest names should not report updated=true");

        let cf2 = meta::load_quest_candidates(&dir);
        for name in ["Debut", "Seasonal Special", "User Mapped Task"] {
            let entry = cf2
                .candidates
                .iter()
                .find(|c| c.name == name)
                .unwrap_or_else(|| panic!("missing candidate {}", name));
            assert!(entry.known, "expected {} to be marked known=true", name);
        }

        let log = std::fs::read_to_string(dir.join("capture.log")).unwrap();
        assert!(log.contains("TASK_DETAIL DISCARDED reason=\"quest name not confirmed\""));
        assert!(log.contains("TASK_DETAIL ACCEPTED trader=Prapor name=\"Brand New Quest\" known=false changed=true"));
        assert!(log.contains("TASKS_LIST ACCEPTED trader=Prapor name=\"Debut\" known=true"));
        assert!(log.contains("TASKS_LIST ACCEPTED trader=Skier name=\"Seasonal Special\" known=true"));
        assert!(log.contains("TASKS_LIST ACCEPTED trader=Mechanic name=\"User Mapped Task\" known=true"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    fn timeutil_test_seq() -> u64 {
        use std::sync::atomic::{AtomicU64, Ordering};
        static SEQ: AtomicU64 = AtomicU64::new(0);
        SEQ.fetch_add(1, Ordering::Relaxed)
    }

    fn mk_hreading(station: &str, level: i64) -> HideoutLevelReading {
        HideoutLevelReading {
            station: station.to_string(),
            level,
            raw_ocr: format!("{} LEVEL {}", station, level),
        }
    }

    #[test]
    fn hideout_station_name_matching_exact_ocr_noise_and_rejections() {
        assert_eq!(HIDEOUT_STATIONS.len(), 27);
        for &st in &HIDEOUT_STATIONS {
            assert_eq!(
                match_hideout_station_name(st),
                Some(st),
                "exact station should match: {}",
                st
            );
            assert_eq!(
                match_hideout_station_name(&st.to_ascii_uppercase()),
                Some(st),
                "uppercase station should match: {}",
                st
            );
        }

        // Trailing punctuation and combined level suffix
        assert_eq!(match_hideout_station_name("• HEATING: "), Some("Heating"));
        assert_eq!(match_hideout_station_name("HEATING LEVEL 2"), Some("Heating"));
        assert_eq!(match_hideout_station_name("STATION: Medstation"), Some("Medstation"));
        assert_eq!(match_hideout_station_name("Bitcoin Farm - LVL 3"), Some("Bitcoin Farm"));

        // OCR lookalikes (1/I/L, 0/O, 5/S) and minor edit distance on longer names
        assert_eq!(match_hideout_station_name("HEAT1NG"), Some("Heating"));
        assert_eq!(match_hideout_station_name("HEATLNG"), Some("Heating"));
        assert_eq!(match_hideout_station_name("MEDSTAT10N"), Some("Medstation"));
        assert_eq!(match_hideout_station_name("W0RKBENCH"), Some("Workbench"));
        assert_eq!(match_hideout_station_name("5TASH"), Some("Stash"));
        assert_eq!(match_hideout_station_name("MEDSTATON"), Some("Medstation"));
        assert_eq!(match_hideout_station_name("INTELLIGENCE CENTE"), Some("Intelligence Center"));

        // Reject garbage, short tokens, unrelated UI words, and requirement lines
        assert_eq!(match_hideout_station_name(""), None);
        assert_eq!(match_hideout_station_name("GY"), None);
        assert_eq!(match_hideout_station_name("NO"), None);
        assert_eq!(match_hideout_station_name("12345"), None);
        assert_eq!(match_hideout_station_name("OBJECTIVES"), None);
        assert_eq!(match_hideout_station_name("REWARDS"), None);
        assert_eq!(match_hideout_station_name("TENTS"), None);
        assert_eq!(match_hideout_station_name("Requires Generator level 2"), None);
        assert_eq!(match_hideout_station_name("Increases heating efficiency"), None);
    }

    #[test]
    fn hideout_level_parsing_variants_and_bounds() {
        // Zero-padded icon badge numerals ("00".."06") and single digits ("0".."6")
        assert_eq!(parse_hideout_badge_level("00"), Some(0));
        assert_eq!(parse_hideout_badge_level("01"), Some(1));
        assert_eq!(parse_hideout_badge_level("02"), Some(2));
        assert_eq!(parse_hideout_badge_level("03"), Some(3));
        assert_eq!(parse_hideout_badge_level("04"), Some(4));
        assert_eq!(parse_hideout_badge_level("05"), Some(5));
        assert_eq!(parse_hideout_badge_level("06"), Some(6));
        assert_eq!(parse_hideout_badge_level("0"), Some(0));
        assert_eq!(parse_hideout_badge_level("6"), Some(6));
        assert_eq!(parse_hideout_badge_level("O2"), Some(2));
        assert_eq!(parse_hideout_badge_level("0I"), Some(1));
        assert_eq!(parse_hideout_level_value("02"), Some(2));
        assert_eq!(parse_hideout_level_value("01"), Some(1));

        // Footer "LEVEL N" / "LVL N" / "LV N" MUST NEVER be parsed as current level!
        assert_eq!(parse_hideout_badge_level("LEVEL 3"), None);
        assert_eq!(parse_hideout_badge_level("LEVEL 2"), None);
        assert_eq!(parse_hideout_level_value("LEVEL 2"), None);
        assert_eq!(parse_hideout_level_value("LVL 1"), None);
        assert_eq!(parse_hideout_level_value("LV. 3"), None);
        assert_eq!(parse_hideout_level_value("LV 4"), None);
        assert_eq!(parse_hideout_level_value("LEVEL2"), None);
        assert_eq!(parse_hideout_level_value("LEVEL II"), None);

        // Invalid / out-of-bounds / notification / requirement lines
        assert_eq!(parse_hideout_badge_level("07"), None);
        assert_eq!(parse_hideout_badge_level("7"), None);
        assert_eq!(parse_hideout_badge_level("39"), None);
        assert_eq!(parse_hideout_badge_level("50"), None);
        assert_eq!(parse_hideout_badge_level("99"), None);
        assert_eq!(parse_hideout_badge_level("Requires Generator level 2"), None);
        assert_eq!(parse_hideout_badge_level("Next level 3"), None);
        assert_eq!(parse_hideout_badge_level(""), None);

        // Detail-panel badge takes priority and footer "LEVEL N" is strictly ignored:
        // Rest Space badge 02 / footer LEVEL 3 -> record 2
        let rs = parse_hideout_detail_text("Rest Space", "02\nLEVEL 3").unwrap();
        assert_eq!((rs.station.as_str(), rs.level), ("Rest Space", 2));
        assert!(parse_hideout_detail_text("Rest Space", "LEVEL 3").is_none());
        let rs_combo = parse_hideout_detail_text("Rest Space\n02\nLEVEL 3", "").unwrap();
        assert_eq!((rs_combo.station.as_str(), rs_combo.level), ("Rest Space", 2));

        // Intelligence Center badge 01 / footer LEVEL 2 -> record 1
        let ic = parse_hideout_detail_text("Intelligence Center", "01\nLEVEL 2").unwrap();
        assert_eq!((ic.station.as_str(), ic.level), ("Intelligence Center", 1));
        assert!(parse_hideout_detail_text("Intelligence Center", "LEVEL 2").is_none());
        let ic_combo = parse_hideout_detail_text("Intelligence Center\n01\nLEVEL 2", "").unwrap();
        assert_eq!((ic_combo.station.as_str(), ic_combo.level), ("Intelligence Center", 1));

        assert!(parse_hideout_detail_text("HEATING", "09").is_none());
        assert!(parse_hideout_detail_text("UNKNOWN", "02").is_none());
        // Footer-only or trailing "LEVEL N" in title must NOT leak through.
        assert!(parse_hideout_detail_text("HEATING LEVEL 2", "").is_none());
    }

    #[test]
    fn hideout_confirmer_two_read_flicker_discipline() {
        let mut c = HideoutLevelConfirmer::new();
        let h1 = mk_hreading("Heating", 1);
        let h2 = mk_hreading("Heating", 2);
        let h3 = mk_hreading("Heating", 3);

        // Heating=1 -> unconfirmed
        let (conf, unconf) = c.confirm_batch(&[h1]);
        assert!(conf.is_empty());
        assert_eq!(unconf.len(), 1);

        // Heating=2 -> unconfirmed (replaces pending Heating=1)
        let (conf, unconf) = c.confirm_batch(&[h2.clone()]);
        assert!(conf.is_empty());
        assert_eq!(unconf, vec![h2.clone()]);

        // Heating=2 -> confirmed
        let (conf, unconf) = c.confirm_batch(&[h2.clone()]);
        assert_eq!(conf, vec![h2.clone()]);
        assert!(unconf.is_empty());

        // Heating=3 -> unconfirmed
        let (conf, unconf) = c.confirm_batch(&[h3.clone()]);
        assert!(conf.is_empty());
        assert_eq!(unconf, vec![h3.clone()]);

        // Flicker to empty batch drops pending
        let (conf, unconf) = c.confirm_batch(&[]);
        assert!(conf.is_empty() && unconf.is_empty());

        // Heating=3 again must re-confirm
        let (conf, unconf) = c.confirm_batch(&[h3]);
        assert!(conf.is_empty());
        assert_eq!(unconf.len(), 1);
    }

    #[test]
    fn apply_hideout_readings_partial_update_preserves_other_stations_and_logs() {
        let dir = std::env::temp_dir().join(format!(
            "eft-hq-hideout-apply-{}-{}",
            std::process::id(),
            timeutil_test_seq()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        // Seed an existing station (including lowercase key to verify canonical replacement).
        let mut seed = Manual::default();
        seed.hideout_levels.insert(
            "generator".into(),
            HideoutStationState {
                level: 2,
                captured_utc: Some("2026-12-28T00:00:00Z".into()),
                source: Some("manual".into()),
            },
        );
        seed.hideout_levels.insert(
            "Stash".into(),
            HideoutStationState {
                level: 3,
                captured_utc: Some("2026-12-28T00:00:00Z".into()),
                source: Some("manual".into()),
            },
        );
        state::save_manual(&dir, &seed).unwrap();

        let mut confirmer = HideoutLevelConfirmer::new();
        let heating2 = mk_hreading("Heating", 2);

        // First read -> discarded (unconfirmed), manual untouched
        let r1 = apply_hideout_readings_to_dir(
            &dir,
            &[heating2.clone()],
            Some("HEATING LEVEL 2"),
            "2026-12-29T06:00:00Z",
            &mut confirmer,
        );
        assert!(!r1.accepted && !r1.updated);
        assert_eq!(r1.reason.as_deref(), Some(HIDEOUT_LEVEL_NOT_CONFIRMED_REASON));
        assert!(!state::load_manual(&dir).hideout_levels.contains_key("Heating"));

        // Second consecutive read -> accepted and saved, Stash & generator preserved
        let r2 = apply_hideout_readings_to_dir(
            &dir,
            &[heating2.clone()],
            Some("HEATING LEVEL 2"),
            "2026-12-29T06:00:02Z",
            &mut confirmer,
        );
        assert!(r2.accepted && r2.updated);
        assert_eq!(r2.hideout_captured_utc.as_deref(), Some("2026-12-29T06:00:02Z"));
        let loaded = state::load_manual(&dir);
        assert_eq!(loaded.hideout_levels.get("Heating").map(|s| s.level), Some(2));
        assert_eq!(
            loaded.hideout_levels.get("Heating").and_then(|s| s.source.as_deref()),
            Some("capture")
        );
        assert_eq!(loaded.hideout_levels.get("Stash").map(|s| s.level), Some(3));
        assert_eq!(loaded.hideout_levels.get("generator").map(|s| s.level), Some(2));

        // Third identical read -> accepted, updated=false
        let r3 = apply_hideout_readings_to_dir(
            &dir,
            &[heating2],
            Some("HEATING LEVEL 2"),
            "2026-12-29T06:00:04Z",
            &mut confirmer,
        );
        assert!(r3.accepted && !r3.updated);

        // Partial update for Generator normalizes lowercase key without duplicating or wiping others.
        let mut m = state::load_manual(&dir);
        assert!(apply_hideout_levels_to_manual(
            &mut m,
            &[mk_hreading("Generator", 3)],
            "2026-12-29T06:00:06Z"
        ));
        assert!(!m.hideout_levels.contains_key("generator"));
        assert_eq!(m.hideout_levels.get("Generator").map(|s| s.level), Some(3));
        assert_eq!(m.hideout_levels.get("Heating").map(|s| s.level), Some(2));
        assert_eq!(m.hideout_levels.get("Stash").map(|s| s.level), Some(3));

        // Empty read logs discard
        let r4 = apply_hideout_readings_to_dir(
            &dir,
            &[],
            Some("NOISE"),
            "2026-12-29T06:00:08Z",
            &mut confirmer,
        );
        assert!(!r4.accepted && !r4.updated);

        let log = std::fs::read_to_string(dir.join("capture.log")).unwrap();
        assert!(log.contains(
            "HIDEOUT DISCARDED reason=\"hideout level not confirmed\" station=\"Heating\" level=2"
        ));
        assert!(log.contains("HIDEOUT ACCEPTED station=\"Heating\" level=2 changed=true"));
        assert!(log.contains("HIDEOUT ACCEPTED station=\"Heating\" level=2 changed=false"));
        assert!(log.contains("HIDEOUT DISCARDED reason=\"no legible hideout station level parsed\" ocr=\"NOISE\""));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hideout_miss_detection_and_log_formatting() {
        assert_eq!(find_hideout_station_mention("MAIN MENU HIDEOUT EXIT"), None);
        assert_eq!(find_hideout_station_mention("OPEN STASH INVENTORY"), None);
        assert_eq!(find_hideout_station_mention("REST AREA"), None);
        assert_eq!(find_hideout_station_mention("VENTILATION FAN"), None);
        assert_eq!(find_hideout_station_mention("GENERATOR LVL 2"), Some("Generator"));
        assert_eq!(find_hideout_station_mention("bitcoin farm | 10/50"), Some("Bitcoin Farm"));
        assert_eq!(find_hideout_station_mention("• Medstation\nUpgrade"), Some("Medstation"));
        assert_eq!(find_hideout_station_mention("NUTRITION UNIT"), Some("Nutrition Unit"));
        assert_eq!(find_hideout_station_mention("INTELLIGENCE CENTER"), Some("Intelligence Center"));
        assert_eq!(find_hideout_station_mention("No station here at all"), None);

        let line = format_hideout_miss_line(
            "2026-12-29T07:00:00Z",
            "Generator",
            "  GENERATOR\n\"LEVEL 2\"  ",
        );
        assert_eq!(
            line,
            "2026-12-29T07:00:00Z HIDEOUT-MISS station=\"Generator\" ocr=\"GENERATOR 'LEVEL 2'\""
        );
    }

    #[test]
    fn hideout_miss_20_12_05z_regression_parses_seven_stations() {
        // Exact OCR string from Jesse's live capture.log at 2026-12-29T20:12:05Z.
        let ocr = "HIDEOUT Rest Space Air Filtering Locked Unit Booze Lacked ENTER Generator 12 cultist Circle Locket FLEA Gear Rack Locked a HANDBOOK Library Locked BACK Solar power Lockec MAIN MFNL] Real,' to Loarane....";
        let parsed = parse_hideout_overview_statuses(ocr);
        let pairs: Vec<(&str, &str)> = parsed
            .iter()
            .map(|r| (r.station.as_str(), r.status.as_str()))
            .collect();
        assert_eq!(
            pairs,
            vec![
                ("Rest Space", HIDEOUT_STATUS_READY_TO_UPGRADE),
                ("Air Filtering Unit", HIDEOUT_STATUS_LOCKED),
                ("Booze Generator", HIDEOUT_STATUS_LOCKED),
                ("Cultist Circle", HIDEOUT_STATUS_LOCKED),
                ("Gear Rack", HIDEOUT_STATUS_LOCKED),
                ("Library", HIDEOUT_STATUS_LOCKED),
                ("Solar Power", HIDEOUT_STATUS_LOCKED),
            ]
        );
    }

    #[test]
    fn parse_hideout_overview_statuses_clean_and_built_variants() {
        let bottom_bar = "Rest Space Ready to upgrade I PvP S Air Filtering Locked Unit Booze Locked Generator Cultist Locked Circle Gear Locked Rack Library Locked Solar Power Locked";
        let parsed = parse_hideout_overview_statuses(bottom_bar);
        let pairs: Vec<(&str, &str)> = parsed
            .iter()
            .map(|r| (r.station.as_str(), r.status.as_str()))
            .collect();
        assert_eq!(
            pairs,
            vec![
                ("Rest Space", HIDEOUT_STATUS_READY_TO_UPGRADE),
                ("Air Filtering Unit", HIDEOUT_STATUS_LOCKED),
                ("Booze Generator", HIDEOUT_STATUS_LOCKED),
                ("Cultist Circle", HIDEOUT_STATUS_LOCKED),
                ("Gear Rack", HIDEOUT_STATUS_LOCKED),
                ("Library", HIDEOUT_STATUS_LOCKED),
                ("Solar Power", HIDEOUT_STATUS_LOCKED),
            ]
        );

        let built_ocr = "Heating Working Generator Active Workbench Idle";
        let built_parsed = parse_hideout_overview_statuses(built_ocr);
        let built: Vec<(&str, &str)> = built_parsed
            .iter()
            .map(|r| (r.station.as_str(), r.status.as_str()))
            .collect();
        assert_eq!(
            built,
            vec![
                ("Heating", HIDEOUT_STATUS_BUILT),
                ("Generator", HIDEOUT_STATUS_BUILT),
                ("Workbench", HIDEOUT_STATUS_BUILT),
            ]
        );

        // No status token -> nothing emitted (never guesses status or mentions STASH).
        assert!(parse_hideout_overview_statuses("OPEN STASH INVENTORY").is_empty());
        assert!(parse_hideout_overview_statuses("Heating 01 Workbench 02").is_empty());
    }

    #[test]
    fn hideout_status_confirmer_and_apply_never_writes_levels() {
        let dir = std::env::temp_dir().join(format!(
            "eft-hq-hideout-status-{}-{}",
            std::process::id(),
            timeutil_test_seq()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let ocr = "Cultist Circle Locket Solar power Lockec Rest Space Ready to Upgrade";
        let statuses = parse_hideout_overview_statuses(ocr);
        assert_eq!(statuses.len(), 3);

        let mut confirmer = HideoutLevelConfirmer::new();
        // First read -> unconfirmed, nothing written.
        let r1 = apply_hideout_frame_to_dir(
            &dir,
            &[],
            &statuses,
            Some(ocr),
            "2026-12-29T20:15:00Z",
            &mut confirmer,
        );
        assert!(!r1.accepted && !r1.updated);
        assert_eq!(r1.reason.as_deref(), Some(HIDEOUT_STATUS_NOT_CONFIRMED_REASON));
        let m1 = state::load_manual(&dir);
        assert!(m1.hideout_levels.is_empty());
        assert!(m1.hideout_statuses.is_empty());

        // Second consecutive read -> confirms statuses, NEVER writes any level.
        let r2 = apply_hideout_frame_to_dir(
            &dir,
            &[],
            &statuses,
            Some(ocr),
            "2026-12-29T20:15:02Z",
            &mut confirmer,
        );
        assert!(r2.accepted && r2.updated);
        let m2 = state::load_manual(&dir);
        assert!(m2.hideout_levels.is_empty(), "overview must never write levels");
        assert_eq!(
            m2.hideout_statuses.get("Cultist Circle").map(|s| s.status.as_str()),
            Some(HIDEOUT_STATUS_LOCKED)
        );
        assert_eq!(
            m2.hideout_statuses.get("Solar Power").map(|s| s.status.as_str()),
            Some(HIDEOUT_STATUS_LOCKED)
        );
        assert_eq!(
            m2.hideout_statuses.get("Rest Space").map(|s| s.status.as_str()),
            Some(HIDEOUT_STATUS_READY_TO_UPGRADE)
        );

        let log = std::fs::read_to_string(dir.join("capture.log")).unwrap();
        assert!(log.contains("HIDEOUT ACCEPTED station=\"Cultist Circle\" status=\"Locked\" changed=true"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn character_parsers_handle_overall_and_skills_and_ignore_non_level_lines() {
        // Header verification
        assert!(is_character_header_text(
            "OVERALL GEAR HEALTH CUSTOMIZATION SKILLS MAP TASKS ACHIEVEMENTS",
            "BACK"
        ));
        assert!(is_character_header_text("0VERALL SK1LLS", "BACK"));
        assert!(!is_character_header_text("TRADING TASKS SERVICES", ""));
        assert!(!is_character_header_text("OVERALL", "BACK"));

        // Level numeral bounds & noise rejection
        assert_eq!(parse_character_level_numeral("21"), Some(21));
        assert_eq!(parse_character_level_numeral("O7"), Some(7));
        assert_eq!(parse_character_level_numeral("0"), None);
        assert_eq!(parse_character_level_numeral("80"), None);
        assert_eq!(parse_character_level_numeral("next 22"), None);
        assert_eq!(parse_character_level_numeral("remaining: 66 268"), None);
        assert_eq!(parse_character_level_numeral("current: 511 710"), None);

        // EXP and remaining parsing (including WinRT line-reordered remaining)
        assert_eq!(parse_character_exp_value("current: 511 710"), Some(511_710));
        assert_eq!(parse_character_exp_value("EXP+ 511 710"), Some(511_710));
        assert_eq!(parse_character_remaining_value("remaining: 66 268"), Some(66_268));
        assert_eq!(parse_character_remaining_value("66 268\nremaining:"), Some(66_268));

        // Tab parsers
        let ov = parse_character_overall_text("21", "511 710").unwrap();
        assert_eq!(ov.tab.as_deref(), Some("OVERALL"));
        assert_eq!(ov.level, 21);
        assert_eq!(ov.exp, Some(511_710));
        assert_eq!(ov.remaining, None);

        let sk = parse_character_skills_text("21", "current: 511 710", "66 268\nremaining:").unwrap();
        assert_eq!(sk.tab.as_deref(), Some("SKILLS"));
        assert_eq!(sk.level, 21);
        assert_eq!(sk.exp, Some(511_710));
        assert_eq!(sk.remaining, Some(66_268));

        // SKILLS parser rejects missing EXP/remaining anchors
        assert!(parse_character_skills_text("21", "", "").is_none());

        // Apply level-only reading leaves wallet and traders untouched
        let mut sconf = StandingsConfirmer::new();
        let dir = std::env::temp_dir().join(format!(
            "eft-hq-char-level-only-{}-{}",
            std::process::id(),
            timeutil_test_seq()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut seed = Manual::default();
        seed.wallet = Some(Wallet {
            rub: 5_117_600,
            eur: 6_960,
            usd: 2_254,
            captured_utc: Some("2026-12-29T18:44:28Z".into()),
        });
        state::save_manual(&dir, &seed).unwrap();

        // v2.10: a changed level needs two agreeing reads. The first read is
        // held; the second (same level, other tab) confirms and writes.
        let out1 = apply_character_level_read_to_dir(&dir, &sk, "2026-12-29T23:55:00Z", &mut sconf);
        assert!(!out1.accepted && !out1.updated);
        let m = state::load_manual(&dir);
        assert_eq!(m.level_captured, None);

        let out2 = apply_character_level_read_to_dir(&dir, &ov, "2026-12-29T23:55:02Z", &mut sconf);
        assert!(out2.accepted && out2.updated);
        assert_eq!(out2.level, Some(21));
        let m = state::load_manual(&dir);
        assert_eq!(m.level_captured.as_ref().map(|c| c.value), Some(21));
        assert_eq!(m.wallet, seed.wallet);
        assert!(m.trader_state.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
