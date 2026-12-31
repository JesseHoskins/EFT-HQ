//! Goal-driven discounted pull scoring model (v1.3).
//!
//! Pull(q -> t) = V(t) * gamma^d * H(gate, L)
//!   gamma = 0.65
//!   H(gate, L):
//!     no gate        -> 1.00
//!     L >= gate      -> 1.15
//!     gate - L 1..=4 -> 0.85
//!     gate - L 5..=8 -> 0.40
//!     gate - L >= 9  -> 0.15
//! Leverage(q) = max(pulls) + 0.15 * sum(remaining pulls) [+ 12.0 if time_gated]
//!
//! Distinct anchors are deduplicated per quest (max pull per anchor) so
//! fan-out chains never inflate Leverage through repeated copies of the same
//! rep/set/item reward.

use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::Path;

use crate::meta::{Meta, QuestMeta, TraderLevel};
use crate::parser;
use crate::state::{slugify, TraderState};

const DEFAULT_ANCHORS_JSON: &str = include_str!("../data/anchors.json");

pub const STANDARD_TRADERS: &[&str] = &[
    "Prapor",
    "Therapist",
    "Skier",
    "Peacekeeper",
    "Mechanic",
    "Ragman",
    "Jaeger",
    "Ref",
];

#[derive(Deserialize, Clone, Debug)]
pub struct ModelCfg {
    #[serde(default = "default_gamma")]
    pub gamma: f64,
    #[serde(default = "default_secondary")]
    pub secondary_weight: f64,
    #[serde(default = "default_time_gated_bonus")]
    pub time_gated_bonus: f64,
}

fn default_gamma() -> f64 {
    0.65
}
fn default_secondary() -> f64 {
    0.15
}
fn default_time_gated_bonus() -> f64 {
    12.0
}

impl Default for ModelCfg {
    fn default() -> Self {
        Self {
            gamma: default_gamma(),
            secondary_weight: default_secondary(),
            time_gated_bonus: default_time_gated_bonus(),
        }
    }
}

#[derive(Deserialize, Clone, Debug)]
pub struct HorizonCfg {
    #[serde(default = "default_no_gate")]
    pub no_gate: f64,
    #[serde(default = "default_met")]
    pub met: f64,
    #[serde(default = "default_near_max")]
    pub near_max_delta: i64,
    #[serde(default = "default_near")]
    pub near: f64,
    #[serde(default = "default_mid_max")]
    pub mid_max_delta: i64,
    #[serde(default = "default_mid")]
    pub mid: f64,
    #[serde(default = "default_far")]
    pub far: f64,
}

fn default_no_gate() -> f64 {
    1.0
}
fn default_met() -> f64 {
    1.15
}
fn default_near_max() -> i64 {
    4
}
fn default_near() -> f64 {
    0.85
}
fn default_mid_max() -> i64 {
    8
}
fn default_mid() -> f64 {
    0.40
}
fn default_far() -> f64 {
    0.15
}

impl Default for HorizonCfg {
    fn default() -> Self {
        Self {
            no_gate: default_no_gate(),
            met: default_met(),
            near_max_delta: default_near_max(),
            near: default_near(),
            mid_max_delta: default_mid_max(),
            mid: default_mid(),
            far: default_far(),
        }
    }
}

#[derive(Deserialize, Clone, Debug)]
pub struct RepCfg {
    #[serde(default = "default_min_rep_delta")]
    pub min_delta: f64,
    #[serde(default = "default_rep_on")]
    pub value_on: f64,
    #[serde(default = "default_rep_off")]
    pub value_off: f64,
    #[serde(default = "default_auto_within")]
    pub auto_within_levels: i64,
    #[serde(default = "default_auto_within_rep")]
    pub auto_within_rep: f64,
    #[serde(default = "default_always_on_traders")]
    pub always_on_traders: Vec<String>,
}

fn default_min_rep_delta() -> f64 {
    0.02
}
fn default_rep_on() -> f64 {
    80.0
}
fn default_rep_off() -> f64 {
    15.0
}
fn default_auto_within() -> i64 {
    3
}
fn default_auto_within_rep() -> f64 {
    0.50
}
fn default_always_on_traders() -> Vec<String> {
    vec!["Jaeger".to_string()]
}

impl Default for RepCfg {
    fn default() -> Self {
        Self {
            min_delta: default_min_rep_delta(),
            value_on: default_rep_on(),
            value_off: default_rep_off(),
            auto_within_levels: default_auto_within(),
            auto_within_rep: default_auto_within_rep(),
            always_on_traders: default_always_on_traders(),
        }
    }
}

#[derive(Deserialize, Clone, Debug)]
pub struct LargeExpCfg {
    #[serde(default = "default_min_exp")]
    pub min_exp: i64,
    #[serde(default = "default_exp_value")]
    pub value: f64,
    #[serde(default = "default_exp_max_levels")]
    pub max_levels_to_gate: i64,
    #[serde(default = "default_level_gates")]
    pub level_gates: Vec<i64>,
}

fn default_min_exp() -> i64 {
    15000
}
fn default_exp_value() -> f64 {
    50.0
}
fn default_exp_max_levels() -> i64 {
    4
}
fn default_level_gates() -> Vec<i64> {
    vec![15, 20, 25, 30, 35, 40]
}

impl Default for LargeExpCfg {
    fn default() -> Self {
        Self {
            min_exp: default_min_exp(),
            value: default_exp_value(),
            max_levels_to_gate: default_exp_max_levels(),
            level_gates: default_level_gates(),
        }
    }
}

#[derive(Deserialize, Clone, Debug)]
pub struct Tier2RulesCfg {
    #[serde(default = "default_craft_enabler_value")]
    pub craft_enabler_value: f64,
    #[serde(default = "default_key_barter_value")]
    pub key_barter_value: f64,
    #[serde(default)]
    pub large_exp: LargeExpCfg,
}

fn default_craft_enabler_value() -> f64 {
    55.0
}
fn default_key_barter_value() -> f64 {
    55.0
}

impl Default for Tier2RulesCfg {
    fn default() -> Self {
        Self {
            craft_enabler_value: default_craft_enabler_value(),
            key_barter_value: default_key_barter_value(),
            large_exp: LargeExpCfg::default(),
        }
    }
}

#[derive(Deserialize, Clone, Debug)]
pub struct SetAnchorCfg {
    pub value: f64,
    pub label: String,
}

#[derive(Deserialize, Clone, Debug)]
pub struct Tier3SetsCfg {
    #[serde(default = "default_kappa_cfg")]
    pub kappa: SetAnchorCfg,
    #[serde(default = "default_lk_cfg")]
    pub lightkeeper: SetAnchorCfg,
    #[serde(default = "default_phase_start_level")]
    pub phase_start_level: i64,
    #[serde(default = "default_phase_start_factor")]
    pub phase_start_factor: f64,
    #[serde(default = "default_phase_end_level")]
    pub phase_end_level: i64,
    #[serde(default = "default_phase_end_factor")]
    pub phase_end_factor: f64,
}

fn default_kappa_cfg() -> SetAnchorCfg {
    SetAnchorCfg {
        value: 20.0,
        label: "Kappa".to_string(),
    }
}
fn default_lk_cfg() -> SetAnchorCfg {
    SetAnchorCfg {
        value: 25.0,
        label: "Lightkeeper".to_string(),
    }
}
fn default_phase_start_level() -> i64 {
    16
}
fn default_phase_start_factor() -> f64 {
    0.15
}
fn default_phase_end_level() -> i64 {
    35
}
fn default_phase_end_factor() -> f64 {
    0.80
}

impl Default for Tier3SetsCfg {
    fn default() -> Self {
        Self {
            kappa: default_kappa_cfg(),
            lightkeeper: default_lk_cfg(),
            phase_start_level: default_phase_start_level(),
            phase_start_factor: default_phase_start_factor(),
            phase_end_level: default_phase_end_level(),
            phase_end_factor: default_phase_end_factor(),
        }
    }
}

#[derive(Deserialize, Clone, Debug)]
pub struct AnchorEntry {
    pub label: String,
    pub value: f64,
    #[serde(default = "default_tier")]
    pub tier: u8,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub min_level: Option<i64>,
    #[serde(default)]
    pub unlock_only: bool,
}

fn default_tier() -> u8 {
    1
}

#[derive(Deserialize, Clone, Default, Debug)]
pub struct Anchors {
    #[serde(default)]
    pub model: ModelCfg,
    #[serde(default)]
    pub horizon: HorizonCfg,
    #[serde(default)]
    pub rep: RepCfg,
    #[serde(default)]
    pub tier2_rules: Tier2RulesCfg,
    #[serde(default)]
    pub tier3_sets: Tier3SetsCfg,
    #[serde(default)]
    pub quest_anchors: HashMap<String, AnchorEntry>,
    #[serde(default)]
    pub item_anchors: HashMap<String, AnchorEntry>,
    #[serde(default)]
    pub time_gated: HashSet<String>,
}

impl Anchors {
    /// Load curated `anchors.json` from `data_dir`, falling back to the
    /// embedded default shipped with the binary.
    pub fn load(data_dir: &Path) -> Anchors {
        if let Ok(bytes) = std::fs::read(data_dir.join("anchors.json")) {
            if let Ok(a) = serde_json::from_slice::<Anchors>(&bytes) {
                return a;
            }
        }
        Self::embedded_default()
    }

    pub fn embedded_default() -> Anchors {
        serde_json::from_str::<Anchors>(DEFAULT_ANCHORS_JSON).unwrap_or_default()
    }

    pub fn is_time_gated(&self, key: &str, slug: &str) -> bool {
        self.time_gated.contains(key) || (!slug.is_empty() && self.time_gated.contains(slug))
    }
}

#[derive(Serialize, Clone, Debug)]
pub struct RepToggle {
    pub trader: String,
    pub next_ll: i64,
    pub next_level: i64,
    pub next_rep: f64,
    pub need_rep: bool,
    pub auto_default: bool,
    #[serde(rename = "override")]
    pub override_val: Option<bool>,
    pub has_trader_state: bool,
    pub current_ll: Option<i64>,
    pub current_rep: Option<f64>,
    pub level_gap: i64,
    pub rep_gap: Option<f64>,
    pub binding_gap: Option<String>,
    pub auto_reason: Option<String>,
}

#[derive(Clone, Debug)]
pub struct LeverageResult {
    pub leverage: f64,
    pub leverage_anchor: Option<String>,
    pub why: String,
    pub time_gated: bool,
}

#[derive(Clone, Debug)]
struct PullCandidate {
    pull: f64,
    label: String,
    why: String,
}

/// Exact horizon multiplier H(gate, L).
pub fn horizon(gate: Option<i64>, player_level: i64, h: &HorizonCfg) -> f64 {
    let g = match gate {
        Some(v) if v > 0 => v,
        _ => return h.no_gate,
    };
    if player_level <= 0 {
        return h.no_gate;
    }
    if player_level >= g {
        return h.met;
    }
    let delta = g - player_level;
    if delta <= h.near_max_delta {
        h.near
    } else if delta <= h.mid_max_delta {
        h.mid
    } else {
        h.far
    }
}

/// Level-phase scaling factor for Tier 3 (Kappa / Lightkeeper) anchors.
pub fn phase_factor(player_level: i64, cfg: &Tier3SetsCfg) -> f64 {
    if player_level <= cfg.phase_start_level {
        return cfg.phase_start_factor;
    }
    if player_level >= cfg.phase_end_level {
        return cfg.phase_end_factor;
    }
    let span = (cfg.phase_end_level - cfg.phase_start_level) as f64;
    if span <= 0.0 {
        return cfg.phase_end_factor;
    }
    let t = (player_level - cfg.phase_start_level) as f64 / span;
    cfg.phase_start_factor + t * (cfg.phase_end_factor - cfg.phase_start_factor)
}

pub fn round1(x: f64) -> f64 {
    (x * 10.0).round() / 10.0
}

pub fn round2(x: f64) -> f64 {
    (x * 100.0).round() / 100.0
}

/// Default `pvp-season` LL thresholds used when an older `tarkov-meta.json`
/// cache lacks `trader_levels`.
fn default_trader_levels(trader: &str) -> &'static [(i64, i64, f64)] {
    match trader {
        "Prapor" => &[(2, 6, 0.7), (3, 21, 2.7), (4, 36, 7.9)],
        "Therapist" => &[(2, 5, 0.6), (3, 18, 2.1), (4, 37, 5.8)],
        "Skier" => &[(2, 7, 0.6), (3, 22, 2.1), (4, 38, 5.8)],
        "Peacekeeper" => &[(2, 8, 0.5), (3, 19, 2.2), (4, 37, 6.0)],
        "Mechanic" => &[(2, 12, 0.6), (3, 26, 2.3), (4, 40, 7.6)],
        "Ragman" => &[(2, 12, 0.5), (3, 27, 2.0), (4, 42, 6.5)],
        "Jaeger" => &[(2, 9, 0.6), (3, 17, 2.1), (4, 33, 7.3)],
        "Ref" => &[(2, 15, 0.25), (3, 25, 0.5), (4, 35, 1.2)],
        _ => &[],
    }
}

fn trader_levels_for(trader: &str, meta: &Meta) -> Vec<TraderLevel> {
    if let Some(lvls) = meta.trader_levels(trader) {
        let filtered: Vec<TraderLevel> = lvls
            .iter()
            .filter(|l| l.level >= 2 && l.min_rep > 0.0)
            .cloned()
            .collect();
        if !filtered.is_empty() {
            return filtered;
        }
    }
    default_trader_levels(trader)
        .iter()
        .map(|&(level, min_level, min_rep)| TraderLevel {
            level,
            min_level,
            min_rep,
        })
        .collect()
}

/// Case-insensitive `trader_state` lookup — the single access path for
/// standings. Target route gates previously did an exact-key `get`, so a
/// differently-cased stored key read as 0/absent there while the NEED REP
/// bar (which used this fallback) saw the real value.
pub fn trader_state_lookup<'a>(
    trader_state: &'a BTreeMap<String, TraderState>,
    trader: &str,
) -> Option<&'a TraderState> {
    trader_state.get(trader).or_else(|| {
        trader_state
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(trader))
            .map(|(_, v)| v)
    })
}

/// THE loyalty-level derivation, shared by the NEED REP bar
/// (`compute_rep_toggles_with_state`) and target route gates
/// (`state::eval_target_gates`) so the two can never disagree about
/// whether a trader level is met (v2.19 Ref divergence fix).
///
/// Returns `None` when the hub has no standings row for the trader at
/// all. Otherwise the effective LL is the captured badge value, raised
/// by whatever the dataset thresholds prove: in game, LL is a pure
/// function of (player level, rep), so when rep is known, the highest
/// threshold the player satisfies is a floor the (possibly stale) badge
/// can only lag behind. When rep is unknown, only the badge counts —
/// an unknown rep must never "prove" a level.
pub fn current_trader_ll(
    trader: &str,
    trader_state: &BTreeMap<String, TraderState>,
    player_level: i64,
    meta: &Meta,
) -> Option<i64> {
    let ts = trader_state_lookup(trader_state, trader)?;
    let mut ll = ts.ll.unwrap_or(0);
    if ts.ll.is_some() || ts.rep.is_some() {
        ll = ll.max(1);
    }
    if let Some(rep) = ts.rep {
        for t in trader_levels_for(trader, meta) {
            if player_level >= t.min_level && rep >= t.min_rep - 1e-9 {
                ll = ll.max(t.level);
            }
        }
    }
    Some(ll)
}

pub fn compute_rep_toggles(
    player_level: i64,
    manual_need_rep: &BTreeMap<String, bool>,
    meta: &Meta,
    anchors: &Anchors,
) -> Vec<RepToggle> {
    compute_rep_toggles_with_state(player_level, manual_need_rep, &BTreeMap::new(), meta, anchors)
}

pub fn compute_rep_toggles_with_state(
    player_level: i64,
    manual_need_rep: &BTreeMap<String, bool>,
    trader_state: &BTreeMap<String, TraderState>,
    meta: &Meta,
    anchors: &Anchors,
) -> Vec<RepToggle> {
    let mut trader_names: Vec<String> = STANDARD_TRADERS.iter().map(|s| (*s).to_string()).collect();
    let mut extras: Vec<String> = meta
        .all_trader_levels()
        .keys()
        .filter(|name| name.as_str() != "Fence" && !trader_names.contains(name))
        .cloned()
        .collect();
    extras.sort();
    trader_names.extend(extras);

    let mut out = Vec::new();
    for trader in trader_names {
        let lvls = trader_levels_for(&trader, meta);
        if lvls.is_empty() {
            continue;
        }
        let always_on = anchors
            .rep
            .always_on_traders
            .iter()
            .any(|t| t.eq_ignore_ascii_case(&trader));
        let ts = trader_state_lookup(trader_state, &trader);
        let current_ll = current_trader_ll(&trader, trader_state, player_level, meta);
        let current_rep = ts.and_then(|s| s.rep);
        let next_ll_target = current_ll.and_then(|ll| lvls.iter().find(|l| l.level == ll + 1));

        let (target, has_trader_state, level_gap, rep_gap, binding_gap, auto_default, auto_reason) =
            if let Some(t) = next_ll_target {
                let lg = t.min_level - player_level;
                let rg = current_rep.map(|r| round2(t.min_rep - r));
                let rep_unmet = rg.map(|g| g > 1e-9).unwrap_or(false);
                let lvl_unmet = lg > 0;
                // "met" is a claim the player HAS the next level's
                // requirements — it requires a KNOWN rep at/above the
                // threshold. An unknown rep (Ref's rep is never
                // captured) must not read as met: that is exactly how
                // the bar used to announce "Ref LL2 · met" while route
                // gates correctly blocked on Ref LL2 (v2.19 fix).
                let bg = if rep_unmet {
                    Some("rep".to_string())
                } else if lvl_unmet {
                    Some("level".to_string())
                } else if rg.is_some() {
                    Some("met".to_string())
                } else {
                    None
                };
                let level_hit = lg <= anchors.rep.auto_within_levels;
                let rep_hit = rg
                    .map(|g| g <= anchors.rep.auto_within_rep + 1e-9)
                    .unwrap_or(false);
                let auto_on = always_on || level_hit || rep_hit;
                let reason = if always_on {
                    Some(if trader.eq_ignore_ascii_case("jaeger") {
                        "jaeger".to_string()
                    } else {
                        "always_on".to_string()
                    })
                } else if lvl_unmet && level_hit && rep_hit {
                    Some("level+rep".to_string())
                } else if rep_hit {
                    Some("rep".to_string())
                } else if level_hit {
                    Some("level".to_string())
                } else {
                    None
                };
                (t, true, lg, rg, bg, auto_on, reason)
            } else {
                // Fallback: smallest LL >= 2 whose required player level >= L;
                // if player is above all thresholds, pick the highest LL.
                let t = lvls
                    .iter()
                    .find(|l| l.min_level >= player_level)
                    .unwrap_or_else(|| lvls.last().unwrap());
                let lg = t.min_level - player_level;
                let rg = current_rep.map(|r| round2(t.min_rep - r));
                let auto_on = always_on || (lg <= anchors.rep.auto_within_levels);
                let reason = if always_on {
                    Some(if trader.eq_ignore_ascii_case("jaeger") {
                        "jaeger".to_string()
                    } else {
                        "always_on".to_string()
                    })
                } else if auto_on {
                    Some("fallback".to_string())
                } else {
                    None
                };
                (t, false, lg, rg, None, auto_on, reason)
            };

        let override_val = manual_need_rep
            .get(&trader)
            .or_else(|| {
                manual_need_rep
                    .iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case(&trader))
                    .map(|(_, v)| v)
            })
            .copied();
        let need_rep = override_val.unwrap_or(auto_default);
        out.push(RepToggle {
            trader,
            next_ll: target.level,
            next_level: target.min_level,
            next_rep: target.min_rep,
            need_rep,
            auto_default,
            override_val,
            has_trader_state,
            current_ll,
            current_rep,
            level_gap,
            rep_gap,
            binding_gap,
            auto_reason,
        });
    }
    out
}

/// Forward prerequisite graph: `prereq_node -> downstream_nodes`.
/// Includes both `meta.requires` (inverted) and `next` chains from meta/overrides.
pub fn build_forward_graph(meta: &Meta) -> HashMap<String, Vec<String>> {
    let resolve_node = |raw: &str| -> String {
        if parser::is_24hex(raw) {
            raw.to_string()
        } else if let Some(id) = meta.id_for_slug(raw) {
            id
        } else {
            raw.to_string()
        }
    };

    let mut known: HashSet<String> = HashSet::new();
    for (qid, _) in meta.all_quests() {
        known.insert(qid.clone());
    }
    for (slug, _) in meta.all_overrides() {
        known.insert(resolve_node(slug));
    }

    let mut adj: HashMap<String, HashSet<String>> = HashMap::new();
    for (qid, qm) in meta.all_quests() {
        for req in &qm.requires {
            let from = resolve_node(req);
            if from != *qid {
                adj.entry(from).or_default().insert(qid.clone());
            }
        }
        if let Some(nxt) = &qm.next {
            let to = resolve_node(nxt);
            if to != *qid && known.contains(&to) {
                adj.entry(qid.clone()).or_default().insert(to);
            }
        }
    }
    for (slug, qm) in meta.all_overrides() {
        let node = resolve_node(slug);
        for req in &qm.requires {
            let from = resolve_node(req);
            if from != node {
                adj.entry(from).or_default().insert(node.clone());
            }
        }
        if let Some(nxt) = &qm.next {
            let to = resolve_node(nxt);
            if to != node && known.contains(&to) {
                adj.entry(node.clone()).or_default().insert(to);
            }
        }
    }

    adj.into_iter()
        .map(|(k, v)| {
            let mut kids: Vec<String> = v.into_iter().collect();
            kids.sort();
            (k, kids)
        })
        .collect()
}

/// BFS shortest step distances from `start` (cycle-safe). Includes `(start, 0)`.
fn shortest_distances(start: &str, adj: &HashMap<String, Vec<String>>) -> Vec<(String, usize)> {
    let mut visited: HashSet<String> = HashSet::new();
    let mut queue: VecDeque<(String, usize)> = VecDeque::new();
    let mut out = Vec::new();
    visited.insert(start.to_string());
    queue.push_back((start.to_string(), 0));
    while let Some((cur, d)) = queue.pop_front() {
        out.push((cur.clone(), d));
        if let Some(kids) = adj.get(&cur) {
            for k in kids {
                if visited.insert(k.clone()) {
                    queue.push_back((k.clone(), d + 1));
                }
            }
        }
    }
    out
}

fn step_why(d: usize, label: &str) -> String {
    if d == 0 {
        format!("Directly unlocks {}", label)
    } else if d == 1 {
        format!("1 quest from {}", label)
    } else {
        format!("{} quests from {}", d, label)
    }
}

fn record_pull(map: &mut HashMap<String, PullCandidate>, dedupe_key: String, cand: PullCandidate) {
    match map.get(&dedupe_key) {
        Some(existing) if existing.pull >= cand.pull => {}
        _ => {
            map.insert(dedupe_key, cand);
        }
    }
}

fn nearest_upcoming_gate(player_level: i64, cfg: &LargeExpCfg, rep_toggles: &[RepToggle]) -> Option<i64> {
    if player_level <= 0 {
        return None;
    }
    let mut best: Option<i64> = None;
    let candidates = cfg
        .level_gates
        .iter()
        .copied()
        .chain(rep_toggles.iter().map(|t| t.next_level));
    for g in candidates {
        let delta = g - player_level;
        if delta >= 1 && delta <= cfg.max_levels_to_gate {
            best = Some(match best {
                Some(prev) => prev.min(g),
                None => g,
            });
        }
    }
    best
}

fn resolve_node_meta(node: &str, meta: &Meta) -> Option<QuestMeta> {
    let id = if parser::is_24hex(node) {
        Some(node)
    } else {
        None
    };
    meta.resolve_quest(id, node)
}

/// Compute goal-driven discounted Leverage for a single quest.
pub fn compute_leverage(
    quest_key: &str,
    quest_slug: &str,
    player_level: i64,
    unlocks_count: usize,
    meta: &Meta,
    anchors: &Anchors,
    adj: &HashMap<String, Vec<String>>,
    rep_toggles: &[RepToggle],
    completed_keys: &HashSet<String>,
) -> LeverageResult {
    let rep_map: HashMap<String, &RepToggle> = rep_toggles
        .iter()
        .map(|t| (t.trader.to_ascii_lowercase(), t))
        .collect();
    let gamma = anchors.model.gamma;
    let exp_gate = nearest_upcoming_gate(player_level, &anchors.tier2_rules.large_exp, rep_toggles);
    let phase = phase_factor(player_level, &anchors.tier3_sets);

    let dists = shortest_distances(quest_key, adj);
    let mut best_by_anchor: HashMap<String, PullCandidate> = HashMap::new();

    for (node, d) in dists {
        if d > 0 && completed_keys.contains(&node) {
            continue;
        }
        let qm = resolve_node_meta(&node, meta);
        let node_slug = qm
            .as_ref()
            .filter(|q| !q.name.is_empty())
            .map(|q| slugify(&q.name))
            .unwrap_or_default();
        let node_min_level = qm
            .as_ref()
            .and_then(|q| q.min_level)
            .filter(|&g| g > 0);
        let discount = gamma.powi(d as i32);

        // 1. Curated quest_anchors (by quest id/key OR slugified name).
        if let Some(qa) = anchors
            .quest_anchors
            .get(&node)
            .or_else(|| (!node_slug.is_empty()).then(|| anchors.quest_anchors.get(&node_slug)).flatten())
        {
            let gate = qa.min_level.filter(|&g| g > 0).or(node_min_level);
            let h = horizon(gate, player_level, &anchors.horizon);
            record_pull(
                &mut best_by_anchor,
                format!("q:{}", qa.label),
                PullCandidate {
                    pull: qa.value * discount * h,
                    label: qa.label.clone(),
                    why: step_why(d, &qa.label),
                },
            );
        }

        let Some(qm) = qm.as_ref() else {
            continue;
        };
        let h_node = horizon(node_min_level, player_level, &anchors.horizon);

        // 2. Item rewards (storage cases & non-unlock_only curated entries).
        for ir in &qm.item_rewards {
            if let Some(ia) = anchors.item_anchors.get(&ir.item) {
                if !ia.unlock_only {
                    let gate = ia.min_level.filter(|&g| g > 0).or(node_min_level);
                    let h = horizon(gate, player_level, &anchors.horizon);
                    record_pull(
                        &mut best_by_anchor,
                        format!("i:{}", ia.label),
                        PullCandidate {
                            pull: ia.value * discount * h,
                            label: ia.label.clone(),
                            why: step_why(d, &ia.label),
                        },
                    );
                }
            }
        }

        // 3. Offer unlocks (curated purchase allowlist + cases).
        for ou in &qm.offer_unlocks {
            if let Some(ia) = anchors.item_anchors.get(&ou.item) {
                let gate = ia.min_level.filter(|&g| g > 0).or(node_min_level);
                let h = horizon(gate, player_level, &anchors.horizon);
                record_pull(
                    &mut best_by_anchor,
                    format!("i:{}", ia.label),
                    PullCandidate {
                        pull: ia.value * discount * h,
                        label: ia.label.clone(),
                        why: step_why(d, &ia.label),
                    },
                );
            }
        }

        // 4. Craft unlocks (curated override or Tier 2 craft enabler).
        for cu in &qm.craft_unlocks {
            if let Some(ia) = anchors.item_anchors.get(&cu.item) {
                let gate = ia.min_level.filter(|&g| g > 0).or(node_min_level);
                let h = horizon(gate, player_level, &anchors.horizon);
                record_pull(
                    &mut best_by_anchor,
                    format!("i:{}", ia.label),
                    PullCandidate {
                        pull: ia.value * discount * h,
                        label: ia.label.clone(),
                        why: step_why(d, &ia.label),
                    },
                );
            } else {
                let item_lbl = if !cu.name.is_empty() {
                    format!("{} craft", cu.name)
                } else {
                    "Hideout craft".to_string()
                };
                record_pull(
                    &mut best_by_anchor,
                    format!("c:{}", cu.item),
                    PullCandidate {
                        pull: anchors.tier2_rules.craft_enabler_value * discount * h_node,
                        label: item_lbl.clone(),
                        why: step_why(d, &item_lbl),
                    },
                );
            }
        }

        // 5. Trader rep breakpoints (>= +0.02 rep delta).
        for rr in &qm.rep_rewards {
            if rr.standing + 1e-9 < anchors.rep.min_delta {
                continue;
            }
            let Some(toggle) = rep_map.get(&rr.trader.to_ascii_lowercase()) else {
                continue;
            };
            let v = if toggle.need_rep {
                anchors.rep.value_on
            } else {
                anchors.rep.value_off
            };
            let gate = match (node_min_level, (toggle.next_level > 0).then_some(toggle.next_level)) {
                (Some(a), Some(b)) => Some(a.max(b)),
                (Some(a), None) => Some(a),
                (None, Some(b)) => Some(b),
                (None, None) => None,
            };
            let h = horizon(gate, player_level, &anchors.horizon);
            let label = format!("{} LL{}", toggle.trader, toggle.next_ll);
            // "Crosses" is a factual claim: only make it when this quest's rep
            // reward actually covers the remaining gap to the next LL. When the
            // gap is known but larger than the reward, say how far the reward
            // cuts it instead. (rep_gap was computed but never read before.)
            // v2.25A: state the concrete delta and the gap it moves —
            // "+0.05 Jaeger rep · LL2 gap 0.20 → 0.15" — computed from
            // the same single-source standings as the NEED REP bar.
            // "Crosses" stays a factual claim, made only when the
            // reward actually covers the remaining gap (v2.10 rule).
            let why = if d == 0 && toggle.need_rep {
                match toggle.rep_gap {
                    Some(gap) if rr.standing + 1e-9 >= gap => {
                        format!(
                            "+{:.2} {} rep · crosses LL{} threshold",
                            rr.standing, toggle.trader, toggle.next_ll
                        )
                    }
                    Some(gap) => {
                        let remaining = round2(gap - rr.standing);
                        if remaining > 0.0 {
                            format!(
                                "+{:.2} {} rep · LL{} gap {:.2} → {:.2}",
                                rr.standing, toggle.trader, toggle.next_ll, gap, remaining
                            )
                        } else {
                            format!(
                                "+{:.2} {} rep · crosses LL{} threshold",
                                rr.standing, toggle.trader, toggle.next_ll
                            )
                        }
                    }
                    None => format!(
                        "+{:.2} {} rep · near LL{} threshold",
                        rr.standing, toggle.trader, toggle.next_ll
                    ),
                }
            } else {
                format!("Near {} LL{} threshold", toggle.trader, toggle.next_ll)
            };
            record_pull(
                &mut best_by_anchor,
                format!("rep:{}", toggle.trader),
                PullCandidate {
                    pull: v * discount * h,
                    label,
                    why,
                },
            );
        }

        // 6. Tier 2 large EXP reward landing just before a level gate.
        if let Some(target_gate) = exp_gate {
            if qm.experience >= anchors.tier2_rules.large_exp.min_exp {
                let h = horizon(Some(target_gate), player_level, &anchors.horizon);
                let label = format!("Lv{} gate EXP", target_gate);
                let why = if d == 0 {
                    format!("Large EXP toward Lv{}", target_gate)
                } else {
                    step_why(d, &label)
                };
                record_pull(
                    &mut best_by_anchor,
                    "exp:level-gate".to_string(),
                    PullCandidate {
                        pull: anchors.tier2_rules.large_exp.value * discount * h,
                        label,
                        why,
                    },
                );
            }
        }

        // 7. Tier 3 set membership (Kappa / Lightkeeper), scaled by level phase.
        if qm.kappa_required {
            let label = anchors.tier3_sets.kappa.label.clone();
            record_pull(
                &mut best_by_anchor,
                "set:kappa".to_string(),
                PullCandidate {
                    pull: anchors.tier3_sets.kappa.value * phase * discount * h_node,
                    label: label.clone(),
                    why: step_why(d, &label),
                },
            );
        }
        if qm.lightkeeper_required {
            let label = anchors.tier3_sets.lightkeeper.label.clone();
            record_pull(
                &mut best_by_anchor,
                "set:lightkeeper".to_string(),
                PullCandidate {
                    pull: anchors.tier3_sets.lightkeeper.value * phase * discount * h_node,
                    label: label.clone(),
                    why: step_why(d, &label),
                },
            );
        }
    }

    let mut pulls: Vec<PullCandidate> = best_by_anchor.into_values().collect();
    pulls.sort_by(|a, b| {
        b.pull
            .partial_cmp(&a.pull)
            .unwrap_or(Ordering::Equal)
            .then_with(|| a.label.cmp(&b.label))
    });

    let (base_lev, leverage_anchor, why) = if let Some(best) = pulls.first() {
        let rest: f64 = pulls.iter().skip(1).map(|p| p.pull).sum();
        // v2.25A: one line — strongest factor first, the next material
        // factor appended compactly. A large unlock count must not
        // hide under a target-proximity line.
        let mut why = best.why.clone();
        if unlocks_count >= 4 {
            why = format!("{} · +{} unlocks", why, unlocks_count);
        } else if let Some(second) = pulls.get(1) {
            if second.pull >= 0.5 * best.pull && second.why != why {
                why = format!("{} · {}", why, second.why);
            }
        }
        (
            best.pull + anchors.model.secondary_weight * rest,
            Some(best.label.clone()),
            why,
        )
    } else if unlocks_count > 0 {
        // v2.25A: name the actual next quests from the forward graph
        // instead of the dead "(no nearby breakpoint)" string.
        let mut child_names: Vec<String> = adj
            .get(quest_key)
            .map(|kids| {
                kids.iter()
                    .filter(|k| !completed_keys.contains(*k))
                    .filter_map(|k| resolve_node_meta(k, meta))
                    .map(|qm| qm.name.clone())
                    .filter(|n| !n.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        child_names.sort();
        child_names.dedup();
        let mut why = match child_names.len() {
            0 => format!(
                "Opens {} quest{}",
                unlocks_count,
                if unlocks_count == 1 { "" } else { "s" }
            ),
            1 => format!("Unlocks {}", child_names[0]),
            2 => format!("Unlocks {}, {}", child_names[0], child_names[1]),
            n => format!(
                "Unlocks {}, {} +{} more",
                child_names[0],
                child_names[1],
                n - 2
            ),
        };
        if child_names.len() > 0 && unlocks_count > child_names.len() {
            why = format!("{} · +{} downstream", why, unlocks_count);
        }
        (0.0, None, why)
    } else {
        // Nothing concrete to say: an empty why renders no line at
        // all (the client falls back to its chain builder, likewise
        // empty here) instead of a dead placeholder string.
        (0.0, None, String::new())
    };

    let time_gated = anchors.is_time_gated(quest_key, quest_slug);
    let leverage = round1(base_lev + if time_gated { anchors.model.time_gated_bonus } else { 0.0 });
    LeverageResult {
        leverage,
        leverage_anchor,
        why,
        time_gated,
    }
}

/// Classify a quest as passive (FiR-only collection or any-map kill quest
/// with no map-specific objective).
pub fn is_passive_quest(
    unmapped_seasonal: bool,
    map: Option<&str>,
    objectives: &[String],
    has_fir_items: bool,
) -> bool {
    if unmapped_seasonal {
        return false;
    }
    if objectives.is_empty() {
        return has_fir_items;
    }
    let has_map_action = |low: &str| {
        [
            "locate", "mark", "stash", "plant", "place", "visit", "extract", "survive",
            "pick up", "obtain", "signal jammer", "ms2000", "wi-fi camera", "camera",
            "assemble", "modify", "build", "access",
        ]
        .iter()
        .any(|kw| low.contains(kw))
    };
    let is_fir_line = |low: &str| {
        let fir_kw = low.contains("(fir)")
            || low.contains("found-in-raid")
            || low.contains("found in raid")
            || low.contains("fir ");
        let coll_kw = low.contains("find") || low.contains("hand over") || low.contains("turn in");
        fir_kw && coll_kw && !has_map_action(low)
    };
    let is_any_map_kill = |low: &str| {
        let kill_kw = low.contains("eliminate") || low.contains("kill");
        kill_kw && !has_map_action(low)
    };

    let all_fir = objectives.iter().all(|o| is_fir_line(&o.to_ascii_lowercase()));
    if all_fir {
        return true;
    }
    if map.is_none() {
        let all_generic = objectives.iter().all(|o| {
            let low = o.to_ascii_lowercase();
            is_fir_line(&low) || is_any_map_kill(&low)
        });
        if all_generic {
            return true;
        }
    }
    false
}

/// Classify a quest's blocked state into `"hard"` (level/prereq/manual-no-key)
/// or `"soft"` (manual blocked with keys).
pub fn classify_blocked(
    player_level: i64,
    min_level: Option<i64>,
    requires: &[String],
    quest_states: &HashMap<String, String>,
    tstate: Option<&str>,
    keys: &[String],
) -> (Option<&'static str>, Vec<String>) {
    if player_level > 0 {
        if let Some(ml) = min_level {
            if ml > player_level {
                return (Some("hard"), Vec::new());
            }
        }
    }
    if requires.iter().any(|r| {
        matches!(
            quest_states.get(r).map(|s| s.as_str()),
            Some("active") | Some("failed")
        )
    }) {
        return (Some("hard"), Vec::new());
    }
    if tstate == Some("blocked") {
        if !keys.is_empty() {
            return (Some("soft"), keys.to_vec());
        }
        return (Some("hard"), Vec::new());
    }
    (None, Vec::new())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn horizon_buckets_exact() {
        let h = HorizonCfg::default();
        assert!((horizon(None, 16, &h) - 1.0).abs() < 1e-9);
        assert!((horizon(Some(0), 16, &h) - 1.0).abs() < 1e-9);
        assert!((horizon(Some(15), 16, &h) - 1.15).abs() < 1e-9);
        assert!((horizon(Some(16), 16, &h) - 1.15).abs() < 1e-9);
        assert!((horizon(Some(17), 16, &h) - 0.85).abs() < 1e-9);
        assert!((horizon(Some(20), 16, &h) - 0.85).abs() < 1e-9);
        assert!((horizon(Some(21), 16, &h) - 0.40).abs() < 1e-9);
        assert!((horizon(Some(24), 16, &h) - 0.40).abs() < 1e-9);
        assert!((horizon(Some(25), 16, &h) - 0.15).abs() < 1e-9);
        assert!((horizon(Some(35), 16, &h) - 0.15).abs() < 1e-9);
    }

    #[test]
    fn phase_factor_ramps_smoothly() {
        let cfg = Tier3SetsCfg::default();
        assert!((phase_factor(10, &cfg) - 0.15).abs() < 1e-9);
        assert!((phase_factor(16, &cfg) - 0.15).abs() < 1e-9);
        assert!((phase_factor(35, &cfg) - 0.80).abs() < 1e-9);
        assert!((phase_factor(45, &cfg) - 0.80).abs() < 1e-9);
        let mid = phase_factor(25, &cfg);
        assert!(mid > 0.40 && mid < 0.50, "mid={}", mid);
    }

    #[test]
    fn passive_classification_cases() {
        assert!(is_passive_quest(
            false,
            Some("Interchange"),
            &["Hand over 7 found-in-raid backpacks (any, in one piece)".into()],
            true
        ));
        assert!(is_passive_quest(
            false,
            None,
            &["Eliminate 30 Scavs with a 5.56 weapon".into()],
            false
        ));
        assert!(!is_passive_quest(
            false,
            Some("Woods"),
            &["Eliminate 10 targets on Woods".into()],
            false
        ));
        assert!(!is_passive_quest(
            false,
            None,
            &["Assemble and hand over an HK G36".into()],
            false
        ));
        assert!(!is_passive_quest(
            true,
            None,
            &["Hand over 2 found-in-raid sausages".into()],
            true
        ));
    }
}
