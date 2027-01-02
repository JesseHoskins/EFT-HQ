//! tarkov-meta.json (tarkov.dev cache) + season_overrides.json (hand-maintained)
//! + user_overrides.json (local user-confirmed quest mappings).
//! Precedence (highest first): user_overrides.json > tarkov-meta.json > season_overrides.json.
//! When a quest exists in BOTH meta and season_overrides.json, the meta entry wins for
//! name/objectives/map while overrides may supply note-level fields (`note`, `next`, `min_level`)
//! and fill in entries missing from meta. Any non-empty / Some / >0 field in user_overrides.json
//! wins over both while preserving omitted fields from the underlying layers.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use crate::state::{normalize_quest_name, slugify};
use crate::timeutil;

#[derive(Deserialize, Serialize, Clone, Default, Debug)]
pub struct RequiredItem {
    pub item: String,
    #[serde(default)]
    pub name: String,
    #[serde(default = "one")]
    pub count: i64,
    #[serde(default)]
    pub fir: bool,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub optional: bool,
}

#[derive(Deserialize, Serialize, Clone, Default, Debug)]
pub struct QuestItemMeta {
    pub item: String,
    #[serde(default)]
    pub name: String,
    #[serde(default = "one")]
    pub count: i64,
    #[serde(default)]
    pub kind: String,
}

#[derive(Deserialize, Serialize, Clone, Default, Debug)]
pub struct KeyItemMeta {
    pub item: String,
    #[serde(default)]
    pub name: String,
}

#[derive(Deserialize, Serialize, Clone, Default, Debug)]
pub struct ItemMarket {
    /// Primary loot filter group (v2.12): key/fuel/food/meds/ammo/weap/
    /// gear/barter/other. Absent in meta files fetched before v2.12.
    #[serde(default)]
    pub g: Option<String>,
    #[serde(default = "one")]
    pub w: i64,
    #[serde(default = "one")]
    pub h: i64,
    #[serde(default = "one")]
    pub s: i64,
    #[serde(default)]
    pub nf: bool,
    #[serde(default)]
    pub t: Option<String>,
    #[serde(default)]
    pub tp: i64,
    #[serde(default)]
    pub tps: i64,
    #[serde(default)]
    pub tr: f64,
    #[serde(default)]
    pub fp: i64,
    #[serde(default)]
    pub fps: i64,
    #[serde(default)]
    pub fl: i64,
    #[serde(default)]
    pub fh: i64,
    #[serde(default)]
    pub fo: i64,
    #[serde(default)]
    pub fc: Option<f64>,
}

#[derive(Deserialize, Serialize, Clone, Default, Debug)]
pub struct FleaMeta {
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default = "default_flea_min_level")]
    pub min_level: i64,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub allowed_currencies: Vec<String>,
    #[serde(default)]
    pub pvp_season_rub_count: i64,
    #[serde(default)]
    pub fetched_utc: Option<String>,
}

fn default_flea_min_level() -> i64 {
    15
}

#[derive(Deserialize, Clone, Default)]
pub struct FirItem {
    pub item: String,
    #[serde(default)]
    pub name: String,
    #[serde(default = "one")]
    pub count: i64,
}

fn one() -> i64 {
    1
}

#[derive(Deserialize, Serialize, Clone, Default, Debug)]
pub struct RepReward {
    pub trader: String,
    pub standing: f64,
}

#[derive(Deserialize, Serialize, Clone, Default, Debug)]
pub struct RewardItem {
    pub item: String,
    #[serde(default)]
    pub name: String,
    #[serde(default = "one")]
    pub count: i64,
}

#[derive(Deserialize, Serialize, Clone, Default, Debug)]
pub struct OfferUnlock {
    pub item: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub trader: Option<String>,
    #[serde(default)]
    pub level: Option<i64>,
}

#[derive(Deserialize, Serialize, Clone, Default, Debug)]
pub struct CraftUnlock {
    pub item: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub station: Option<String>,
    #[serde(default)]
    pub level: Option<i64>,
}

#[derive(Deserialize, Serialize, Clone, Default, Debug)]
pub struct TraderLevel {
    pub level: i64,
    #[serde(default)]
    pub min_level: i64,
    #[serde(default)]
    pub min_rep: f64,
}

/// v2.25B: one structured objective, as extracted by fetch_meta from
/// the dataset's objective fields (type / items / count / zones /
/// targets / kit conditions / transit flag). The Dispatch action
/// digests and the mapless-quest classification are built from these
/// fields only — never from objective prose. Fields the dataset does
/// not carry stay empty/null (zone display names, notably, exist for
/// only a small minority of zones).
#[derive(Deserialize, Serialize, Clone, Default, Debug)]
pub struct ObjStruct {
    #[serde(default, rename = "type")]
    pub otype: String,
    #[serde(default)]
    pub items: Vec<String>,
    #[serde(default = "one")]
    pub count: i64,
    #[serde(default)]
    pub fir: bool,
    #[serde(default)]
    pub optional: bool,
    #[serde(default)]
    pub zones: Vec<String>,
    #[serde(default)]
    pub maps: Vec<String>,
    #[serde(default)]
    pub targets: Vec<String>,
    #[serde(default)]
    pub weapon: Option<String>,
    #[serde(default)]
    pub wearing: Vec<String>,
    #[serde(default)]
    pub not_wearing: Vec<String>,
    #[serde(default)]
    pub time: Option<Vec<i64>>,
    #[serde(default)]
    pub exit: Option<String>,
    #[serde(default)]
    pub transit: bool,
    #[serde(default)]
    pub quest_item: Option<String>,
    #[serde(default)]
    pub marker: Option<String>,
    #[serde(default)]
    pub shot: Option<String>,
    #[serde(default)]
    pub body: Vec<String>,
    /// Shared non-root category name from the items dataset when `items`
    /// enumerates more than 8 alternatives (built by fetch_meta.py).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_category: Option<String>,
}

#[derive(Deserialize, Clone, Default)]
pub struct QuestMeta {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub trader: Option<String>,
    #[serde(default)]
    pub map: Option<String>,
    #[serde(default)]
    pub maps: Vec<String>,
    #[serde(default)]
    pub wiki: Option<String>,
    #[serde(default)]
    pub min_level: Option<i64>,
    #[serde(default)]
    pub experience: i64,
    #[serde(default)]
    pub kappa_required: bool,
    #[serde(default)]
    pub lightkeeper_required: bool,
    #[serde(default)]
    pub objectives: Vec<String>,
    /// v2.25A: collapsed objective lines for the High-Leverage card
    /// (fetch_meta builds them from structured objective chains).
    /// Empty when no chain collapses — consumers fall back to
    /// `objectives`.
    #[serde(default)]
    pub milestones: Vec<String>,
    /// v2.25B: structured shadow of `objectives` (same order, same
    /// length when present). Empty for overrides/manual quests, whose
    /// objectives are text-only.
    #[serde(default)]
    pub obj_struct: Vec<ObjStruct>,
    #[serde(default)]
    pub fir_items: Vec<FirItem>,
    #[serde(default)]
    pub required_items: Vec<RequiredItem>,
    #[serde(default)]
    pub quest_items: Vec<QuestItemMeta>,
    #[serde(default)]
    pub key_items: Vec<KeyItemMeta>,
    #[serde(default)]
    pub keys: Vec<String>,
    #[serde(default)]
    pub requires: Vec<String>,
    #[serde(default)]
    pub rep_rewards: Vec<RepReward>,
    #[serde(default)]
    pub item_rewards: Vec<RewardItem>,
    #[serde(default)]
    pub offer_unlocks: Vec<OfferUnlock>,
    #[serde(default)]
    pub craft_unlocks: Vec<CraftUnlock>,
    #[serde(default)]
    pub next: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
}

fn one_i64() -> i64 {
    1
}

/// Item counts are integers. The upstream dataset expresses some
/// currency-denominated barter requirements (Ref's GP coin barters) as
/// fractions — a RUB cost divided by the coin's price — which rendered
/// in the UI as "GP coin x157.68" (v2.19 bug). Normalize at this
/// ingestion boundary: any fractional count is rounded UP, because a
/// player must hand over whole items and must never be shown a
/// requirement smaller than the real one.
fn ceil_count<'de, D>(deserializer: D) -> Result<i64, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let v = serde_json::Value::deserialize(deserializer)?;
    match v {
        serde_json::Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Ok(i)
            } else if let Some(f) = n.as_f64() {
                Ok(f.ceil() as i64)
            } else {
                Ok(1)
            }
        }
        _ => Ok(1),
    }
}

#[derive(Deserialize, Serialize, Clone, Default, Debug)]
pub struct BarterReq {
    pub item: String,
    #[serde(default)]
    pub name: String,
    #[serde(default = "one_i64", deserialize_with = "ceil_count")]
    pub count: i64,
}

#[derive(Deserialize, Clone, Default)]
pub struct BarterMeta {
    pub item: String,
    #[serde(default)]
    pub item_name: Option<String>,
    #[serde(default)]
    pub trader: Option<String>,
    #[serde(default)]
    pub level: Option<i64>,
    #[serde(default)]
    pub task_unlock: Option<String>,
    #[serde(default)]
    pub task_unlock_name: Option<String>,
    #[serde(default)]
    pub requires: Vec<BarterReq>,
    #[serde(default)]
    pub buy_limit: Option<i64>,
}

#[derive(Deserialize, Clone, Default)]
pub struct TraderOfferMeta {
    pub item: String,
    #[serde(default)]
    pub item_name: Option<String>,
    #[serde(default)]
    pub trader: Option<String>,
    #[serde(default)]
    pub level: Option<i64>,
    #[serde(default)]
    pub price: Option<i64>,
    #[serde(default)]
    pub currency: Option<String>,
    #[serde(default)]
    pub price_rub: Option<i64>,
    #[serde(default)]
    pub task_unlock: Option<String>,
    #[serde(default)]
    pub task_unlock_name: Option<String>,
    #[serde(default)]
    pub buy_limit: Option<i64>,
}

#[derive(Deserialize, Clone, Default)]
pub struct CraftMeta {
    #[serde(default)]
    pub station: Option<String>,
    #[serde(default)]
    pub level: Option<i64>,
    pub product: String,
    #[serde(default)]
    pub product_name: Option<String>,
    #[serde(default)]
    pub task_unlock: Option<String>,
    #[serde(default)]
    pub task_unlock_name: Option<String>,
    #[serde(default)]
    pub requires: Vec<BarterReq>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct HideoutItemReq {
    pub item: String,
    #[serde(default)]
    pub name: String,
    #[serde(default = "one")]
    pub count: i64,
    #[serde(default)]
    pub fir: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct HideoutTraderReq {
    pub trader: String,
    #[serde(default)]
    pub level: i64,
    #[serde(default)]
    pub note: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct HideoutSkillReq {
    pub skill: String,
    #[serde(default)]
    pub level: i64,
    #[serde(default)]
    pub note: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct HideoutStationReq {
    pub station: String,
    #[serde(default)]
    pub level: i64,
    #[serde(default)]
    pub note: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct HideoutLevelMeta {
    pub level: i64,
    #[serde(default)]
    pub construction_time: i64,
    #[serde(default)]
    pub items: Vec<HideoutItemReq>,
    #[serde(default)]
    pub trader_requirements: Vec<HideoutTraderReq>,
    #[serde(default)]
    pub skill_requirements: Vec<HideoutSkillReq>,
    #[serde(default)]
    pub station_requirements: Vec<HideoutStationReq>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct HideoutStationMeta {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub normalized_name: String,
    #[serde(default)]
    pub levels: Vec<HideoutLevelMeta>,
}

#[derive(Deserialize, Default)]
struct MetaFile {
    #[serde(default)]
    quests: HashMap<String, QuestMeta>,
    /// v2.25A: ids of every item in the Key category (fetch_meta,
    /// category ancestry) — the bring derivation's key-routing signal.
    #[serde(default)]
    key_item_ids: Vec<String>,
    #[serde(default)]
    items: HashMap<String, String>,
    #[serde(default)]
    item_icons: HashMap<String, String>,
    #[serde(default)]
    item_market: HashMap<String, ItemMarket>,
    #[serde(default)]
    flea_meta: Option<FleaMeta>,
    #[serde(default)]
    crafts: Vec<CraftMeta>,
    #[serde(default)]
    barters: Vec<BarterMeta>,
    #[serde(default)]
    barters_source: Option<String>,
    #[serde(default)]
    trader_offers: Vec<TraderOfferMeta>,
    #[serde(default)]
    traders: HashMap<String, String>,
    #[serde(default)]
    trader_levels: HashMap<String, Vec<TraderLevel>>,
    #[serde(default)]
    hideout_stations: HashMap<String, HideoutStationMeta>,
    #[serde(default)]
    hideout_source: Option<String>,
    #[serde(default)]
    hideout_fallback: bool,
    /// Set only by legacy failed-fetch stubs; a file carrying it is not data.
    #[serde(default)]
    fetch_error: Option<String>,
}

/// One acquisition path inside a multi-path Target (v2.14).
#[derive(Deserialize, Clone, Debug, Default)]
pub struct TargetPathDef {
    pub id: String,
    pub label: String,
    pub kind: String,
    #[serde(default)]
    pub subtitle: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub curated: bool,
    #[serde(default)]
    pub trader: Option<String>,
    #[serde(default)]
    pub trader_ll: Option<i64>,
    #[serde(default)]
    pub chain: Option<String>,
    #[serde(default)]
    pub until: Option<String>,
    #[serde(default)]
    pub until_before: Option<String>,
    #[serde(default)]
    pub either: Vec<String>,
    #[serde(default)]
    pub optional: Vec<String>,
    #[serde(default)]
    pub root: Option<String>,
    #[serde(default)]
    pub level_gate: Option<i64>,
    #[serde(default)]
    pub ll_gates: HashMap<String, i64>,
    #[serde(default)]
    pub fence_rep_gate: Option<f64>,
    #[serde(default)]
    pub requires_items: Vec<BarterReq>,
}

/// One Target page definition (v2.13, extended v2.14 for multi-path items),
/// shipped in season_overrides.json. `root` targets route over the dataset
/// prerequisite graph; `chain*` targets walk a named list from `target_chains`;
/// multi-path targets supply `paths` and/or `derive_paths` from `item_id`.
#[derive(Deserialize, Clone, Debug, Default)]
pub struct TargetDef {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub subtitle: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub item_id: Option<String>,
    #[serde(default)]
    pub derive_paths: bool,
    #[serde(default)]
    pub paths: Vec<TargetPathDef>,
    #[serde(default)]
    pub root: Option<String>,
    #[serde(default)]
    pub chain: Option<String>,
    #[serde(default)]
    pub until: Option<String>,
    #[serde(default)]
    pub until_before: Option<String>,
    #[serde(default)]
    pub either: Vec<String>,
    #[serde(default)]
    pub optional: Vec<String>,
    #[serde(default)]
    pub level_gate: Option<i64>,
    #[serde(default)]
    pub ll_gates: HashMap<String, i64>,
    #[serde(default)]
    pub fence_rep_gate: Option<f64>,
    /// v2.30: id of the sibling target this item is a variant of
    /// (regular case <-> UNTAR case). An explicit curated pair —
    /// never derived by string matching. Unknown to pre-v2.30 code,
    /// which ignores the key (data-first push safety).
    #[serde(default)]
    pub variant_of: Option<String>,
    /// v2.30: container slot count for case targets (the regular
    /// Medicine Case's 64 vs the UNTAR variant's 80, etc.), shown
    /// in the variant panel.
    #[serde(default)]
    pub slots: Option<i64>,
}

/// v2.30: one parallel group inside a target chain — steps that
/// run side by side and rejoin (the UNTAR line's Decapitate the
/// Hydra + In and Out pair before Full Disclosure). Members are
/// quest names as they appear in `target_chains`.
#[derive(Deserialize, Clone, Debug, Default)]
pub struct TargetChainGroup {
    #[serde(default)]
    pub members: Vec<String>,
    #[serde(default)]
    pub note: Option<String>,
}

/// v2.30: lenient side-parse of season_overrides.json for the
/// `target_chain_groups` key only (see the Meta field doc for why
/// this is a sibling key rather than a nested chain array).
#[derive(Deserialize, Default)]
struct ChainGroupsFile {
    #[serde(default)]
    target_chain_groups: HashMap<String, Vec<TargetChainGroup>>,
}

/// Curated field-scoped correction applied AFTER the dataset/season merge
/// for a specific quest ID present in `tarkov-meta.json`.
///
/// Only fields present (`Some`) replace the merged value; everything else
/// (rewards, rep_rewards, craft_unlocks, item_rewards, trader, min_level, etc.)
/// remains untouched from the dataset. Entries whose ID matches no dataset
/// quest are ignored. `note` documents the source and date of the correction
/// without overwriting `QuestMeta.note`.
#[derive(Deserialize, Clone, Default, Debug)]
pub struct QuestCorrection {
    #[serde(default)]
    pub objectives: Option<Vec<String>>,
    #[serde(default)]
    pub maps: Option<Vec<String>>,
    #[serde(default)]
    pub obj_struct: Option<Vec<ObjStruct>>,
    #[serde(default)]
    #[allow(dead_code)]
    pub note: Option<String>,
}

#[derive(Deserialize, Default)]
struct OverridesFile {
    #[serde(default)]
    daily_templates: Vec<String>,
    #[serde(default)]
    daily_template_types: HashMap<String, String>,
    #[serde(default)]
    targets: Vec<TargetDef>,
    #[serde(default)]
    target_chains: HashMap<String, Vec<String>>,
    #[serde(default)]
    night_only_quests: Vec<String>,
    #[serde(default)]
    quests: HashMap<String, QuestMeta>,
    #[serde(default)]
    quest_corrections: HashMap<String, QuestCorrection>,
    #[serde(default)]
    traders: HashMap<String, String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct QuestRejection {
    pub quest_id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rejected_utc: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct UserOverrideEntry {
    #[serde(default)]
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trader: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub map: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wiki: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_level: Option<i64>,
    #[serde(default)]
    pub experience: i64,
    #[serde(default)]
    pub kappa_required: bool,
    #[serde(default)]
    pub lightkeeper_required: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub objectives: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_ocr: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirmed_utc: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

impl UserOverrideEntry {
    fn to_quest_meta(&self) -> QuestMeta {
        QuestMeta {
            name: self.name.clone(),
            trader: self.trader.clone(),
            map: self.map.clone(),
            wiki: self.wiki.clone(),
            min_level: self.min_level,
            experience: self.experience,
            kappa_required: self.kappa_required,
            lightkeeper_required: self.lightkeeper_required,
            objectives: self.objectives.clone(),
            next: self.next.clone(),
            note: self.note.clone(),
            ..QuestMeta::default()
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct UserOverridesFile {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub daily_templates: Vec<String>,
    #[serde(default)]
    pub quests: BTreeMap<String, UserOverrideEntry>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub traders: HashMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rejections: Vec<QuestRejection>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct QuestCandidate {
    pub name: String,
    pub trader: String,
    #[serde(default)]
    pub raw_ocr: String,
    pub seen_utc: String,
    #[serde(default)]
    pub screen: String,
    #[serde(default)]
    pub known: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct QuestCandidatesFile {
    #[serde(default)]
    pub candidates: Vec<QuestCandidate>,
}

pub fn load_user_overrides(data_dir: &Path) -> UserOverridesFile {
    std::fs::read(data_dir.join("user_overrides.json"))
        .ok()
        .and_then(|b| serde_json::from_slice::<UserOverridesFile>(&b).ok())
        .unwrap_or_default()
}

pub fn save_user_overrides(data_dir: &Path, uo: &UserOverridesFile) -> std::io::Result<()> {
    std::fs::create_dir_all(data_dir)?;
    let bytes = serde_json::to_vec_pretty(uo)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    crate::state::atomic_write(&data_dir.join("user_overrides.json"), &bytes)
}

pub fn is_pair_rejected(rejections: &[QuestRejection], quest_id: &str, name: &str) -> bool {
    let norm_name = normalize_quest_name(name);
    if norm_name.is_empty() {
        return false;
    }
    rejections.iter().any(|r| {
        r.quest_id.eq_ignore_ascii_case(quest_id) && normalize_quest_name(&r.name) == norm_name
    })
}

pub fn confirm_quest_mapping(
    data_dir: &Path,
    quest_id: &str,
    name: &str,
    trader: Option<&str>,
    raw_ocr: Option<&str>,
    confirmed_utc: &str,
) -> std::io::Result<UserOverridesFile> {
    let mut uo = load_user_overrides(data_dir);
    let trimmed_name = name.trim();
    let entry = uo.quests.entry(quest_id.to_string()).or_default();
    entry.name = trimmed_name.to_string();
    if let Some(t) = trader.map(str::trim).filter(|s| !s.is_empty()) {
        entry.trader = Some(t.to_string());
    }
    if let Some(raw) = raw_ocr.map(str::trim).filter(|s| !s.is_empty()) {
        entry.raw_ocr = Some(raw.to_string());
    }
    entry.confirmed_utc = Some(confirmed_utc.to_string());
    entry.source = Some("capture-confirm".to_string());

    let norm_name = normalize_quest_name(trimmed_name);
    uo.rejections.retain(|r| {
        !(r.quest_id.eq_ignore_ascii_case(quest_id) && normalize_quest_name(&r.name) == norm_name)
    });

    save_user_overrides(data_dir, &uo)?;
    Ok(uo)
}

pub fn reject_quest_mapping(
    data_dir: &Path,
    quest_id: &str,
    name: &str,
    rejected_utc: &str,
) -> std::io::Result<UserOverridesFile> {
    let mut uo = load_user_overrides(data_dir);
    if !is_pair_rejected(&uo.rejections, quest_id, name) {
        uo.rejections.push(QuestRejection {
            quest_id: quest_id.to_string(),
            name: name.trim().to_string(),
            rejected_utc: Some(rejected_utc.to_string()),
        });
    }
    save_user_overrides(data_dir, &uo)?;
    Ok(uo)
}

pub fn load_quest_candidates(data_dir: &Path) -> QuestCandidatesFile {
    std::fs::read(data_dir.join("quest_candidates.json"))
        .ok()
        .and_then(|b| serde_json::from_slice::<QuestCandidatesFile>(&b).ok())
        .unwrap_or_default()
}

pub fn save_quest_candidates(data_dir: &Path, cf: &QuestCandidatesFile) -> std::io::Result<()> {
    std::fs::create_dir_all(data_dir)?;
    let bytes = serde_json::to_vec_pretty(cf)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    crate::state::atomic_write(&data_dir.join("quest_candidates.json"), &bytes)
}

fn is_newer_utc(new_ts: &str, old_ts: &str) -> bool {
    match (timeutil::parse_iso(new_ts), timeutil::parse_iso(old_ts)) {
        (Some(n), Some(o)) => n > o,
        _ => new_ts > old_ts,
    }
}

pub fn record_quest_candidate(
    data_dir: &Path,
    mut candidate: QuestCandidate,
) -> std::io::Result<bool> {
    let norm_name = normalize_quest_name(&candidate.name);
    if norm_name.is_empty() {
        return Ok(false);
    }
    let meta = Meta::load(data_dir);
    candidate.known = candidate.known || meta.has_known_quest_name(&candidate.name);
    let trader_key = candidate.trader.to_ascii_lowercase();

    let mut cf = load_quest_candidates(data_dir);
    let changed = if let Some(existing) = cf.candidates.iter_mut().find(|c| {
        normalize_quest_name(&c.name) == norm_name
            && c.trader.to_ascii_lowercase() == trader_key
    }) {
        let mut dirty = false;
        if is_newer_utc(&candidate.seen_utc, &existing.seen_utc) {
            existing.seen_utc = candidate.seen_utc;
            dirty = true;
        }
        if existing.known != candidate.known {
            existing.known = candidate.known;
            dirty = true;
        }
        let new_is_detail = candidate.screen.eq_ignore_ascii_case("TASK_DETAIL");
        let existing_is_detail = existing.screen.eq_ignore_ascii_case("TASK_DETAIL");
        let upgrade_read = (new_is_detail && !existing_is_detail)
            || (!existing_is_detail && existing.raw_ocr.is_empty() && !candidate.raw_ocr.is_empty())
            || (new_is_detail && existing_is_detail && !candidate.raw_ocr.is_empty() && existing.raw_ocr != candidate.raw_ocr)
            || (existing.screen.is_empty() && !candidate.screen.is_empty())
            || (existing.raw_ocr.is_empty() && !candidate.raw_ocr.is_empty());
        if upgrade_read {
            if !candidate.raw_ocr.is_empty() && existing.raw_ocr != candidate.raw_ocr {
                existing.raw_ocr = candidate.raw_ocr;
                dirty = true;
            }
            if !candidate.screen.is_empty() && existing.screen != candidate.screen {
                existing.screen = candidate.screen;
                dirty = true;
            }
        }
        dirty
    } else {
        cf.candidates.push(candidate);
        true
    };

    if changed {
        save_quest_candidates(data_dir, &cf)?;
    }
    Ok(changed)
}

#[derive(Default)]
pub struct Meta {
    quests: HashMap<String, QuestMeta>,
    overrides: HashMap<String, QuestMeta>, // by slug (or 24-hex id)
    quest_corrections: HashMap<String, QuestCorrection>, // by quest id
    user_overrides: HashMap<String, QuestMeta>,
    rejections: Vec<QuestRejection>,
    slug_to_id: HashMap<String, String>,
    items: HashMap<String, String>,
    item_icons: HashMap<String, String>,
    item_icons_by_name: HashMap<String, String>,
    item_market: HashMap<String, ItemMarket>,
    flea_meta: Option<FleaMeta>,
    crafts: Vec<CraftMeta>,
    barters: Vec<BarterMeta>,
    barters_source: Option<String>,
    trader_offers: Vec<TraderOfferMeta>,
    traders: HashMap<String, String>,
    trader_levels_by_name: HashMap<String, Vec<TraderLevel>>,
    daily_templates: HashSet<String>,
    daily_template_types: HashMap<String, String>,
    /// v2.25A: item ids in the Key category (from the meta file's
    /// `key_item_ids`; older files without the list fall back to the
    /// item-market group in `is_key_item`).
    key_item_ids: HashSet<String>,
    targets: Vec<TargetDef>,
    target_chains: HashMap<String, Vec<String>>,
    /// v2.30: parallel step groups per chain (the UNTAR fork),
    /// from the `target_chain_groups` key of season_overrides.json.
    /// A sibling key, NOT a nested array inside `target_chains`:
    /// pre-v2.30 code parses `target_chains` as Vec<String>, so a
    /// nested array would fail its whole OverridesFile parse and
    /// silently drop every override (verified by probe). The
    /// sibling key is ignored by old code and parsed leniently
    /// here, separately, so a malformed group can never take the
    /// main overrides parse down with it.
    target_chain_groups: HashMap<String, Vec<TargetChainGroup>>,
    night_only_quests: HashSet<String>,
    hideout_stations: Vec<HideoutStationMeta>,
    hideout_source: Option<String>,
    hideout_fallback: bool,
}

fn apply_quest_correction(mut q: QuestMeta, c: &QuestCorrection) -> QuestMeta {
    if let Some(objs) = &c.objectives {
        q.objectives = objs.clone();
    }
    if let Some(maps) = &c.maps {
        q.maps = maps.clone();
    }
    if let Some(obj_struct) = &c.obj_struct {
        q.obj_struct = obj_struct.clone();
    }
    q
}

fn merge_meta_and_override(m: &QuestMeta, o: &QuestMeta) -> QuestMeta {
    QuestMeta {
        // Meta wins for name, objectives, and map.
        name: if !m.name.is_empty() { m.name.clone() } else { o.name.clone() },
        trader: m.trader.clone().or_else(|| o.trader.clone()),
        map: m.map.clone().or_else(|| o.map.clone()),
        maps: if !m.maps.is_empty() { m.maps.clone() } else { o.maps.clone() },
        wiki: m.wiki.clone().or_else(|| o.wiki.clone()),
        min_level: m.min_level.or(o.min_level),
        experience: if m.experience > 0 { m.experience } else { o.experience },
        kappa_required: m.kappa_required || o.kappa_required,
        lightkeeper_required: m.lightkeeper_required || o.lightkeeper_required,
        objectives: if !m.objectives.is_empty() {
            m.objectives.clone()
        } else {
            o.objectives.clone()
        },
        milestones: if !m.milestones.is_empty() {
            m.milestones.clone()
        } else {
            o.milestones.clone()
        },
        obj_struct: if !m.obj_struct.is_empty() {
            m.obj_struct.clone()
        } else {
            o.obj_struct.clone()
        },
        fir_items: if !m.fir_items.is_empty() {
            m.fir_items.clone()
        } else {
            o.fir_items.clone()
        },
        required_items: if !m.required_items.is_empty() {
            m.required_items.clone()
        } else {
            o.required_items.clone()
        },
        quest_items: if !m.quest_items.is_empty() {
            m.quest_items.clone()
        } else {
            o.quest_items.clone()
        },
        key_items: if !m.key_items.is_empty() {
            m.key_items.clone()
        } else {
            o.key_items.clone()
        },
        keys: if !m.keys.is_empty() { m.keys.clone() } else { o.keys.clone() },
        requires: if !m.requires.is_empty() {
            m.requires.clone()
        } else {
            o.requires.clone()
        },
        rep_rewards: if !m.rep_rewards.is_empty() {
            m.rep_rewards.clone()
        } else {
            o.rep_rewards.clone()
        },
        item_rewards: if !m.item_rewards.is_empty() {
            m.item_rewards.clone()
        } else {
            o.item_rewards.clone()
        },
        offer_unlocks: if !m.offer_unlocks.is_empty() {
            m.offer_unlocks.clone()
        } else {
            o.offer_unlocks.clone()
        },
        craft_unlocks: if !m.craft_unlocks.is_empty() {
            m.craft_unlocks.clone()
        } else {
            o.craft_unlocks.clone()
        },
        // Override may still supply note-level / chain annotation fields.
        next: o.next.clone().or_else(|| m.next.clone()),
        note: o.note.clone().or_else(|| m.note.clone()),
    }
}

fn merge_user_override_over(u: &QuestMeta, base: &QuestMeta) -> QuestMeta {
    QuestMeta {
        name: if !u.name.is_empty() { u.name.clone() } else { base.name.clone() },
        trader: u.trader.clone().or_else(|| base.trader.clone()),
        map: u.map.clone().or_else(|| base.map.clone()),
        maps: if !u.maps.is_empty() { u.maps.clone() } else { base.maps.clone() },
        wiki: u.wiki.clone().or_else(|| base.wiki.clone()),
        min_level: u.min_level.or(base.min_level),
        experience: if u.experience > 0 { u.experience } else { base.experience },
        kappa_required: u.kappa_required || base.kappa_required,
        lightkeeper_required: u.lightkeeper_required || base.lightkeeper_required,
        objectives: if !u.objectives.is_empty() {
            u.objectives.clone()
        } else {
            base.objectives.clone()
        },
        milestones: if !u.milestones.is_empty() {
            u.milestones.clone()
        } else {
            base.milestones.clone()
        },
        obj_struct: if !u.obj_struct.is_empty() {
            u.obj_struct.clone()
        } else {
            base.obj_struct.clone()
        },
        fir_items: if !u.fir_items.is_empty() {
            u.fir_items.clone()
        } else {
            base.fir_items.clone()
        },
        required_items: if !u.required_items.is_empty() {
            u.required_items.clone()
        } else {
            base.required_items.clone()
        },
        quest_items: if !u.quest_items.is_empty() {
            u.quest_items.clone()
        } else {
            base.quest_items.clone()
        },
        key_items: if !u.key_items.is_empty() {
            u.key_items.clone()
        } else {
            base.key_items.clone()
        },
        keys: if !u.keys.is_empty() { u.keys.clone() } else { base.keys.clone() },
        requires: if !u.requires.is_empty() {
            u.requires.clone()
        } else {
            base.requires.clone()
        },
        rep_rewards: if !u.rep_rewards.is_empty() {
            u.rep_rewards.clone()
        } else {
            base.rep_rewards.clone()
        },
        item_rewards: if !u.item_rewards.is_empty() {
            u.item_rewards.clone()
        } else {
            base.item_rewards.clone()
        },
        offer_unlocks: if !u.offer_unlocks.is_empty() {
            u.offer_unlocks.clone()
        } else {
            base.offer_unlocks.clone()
        },
        craft_unlocks: if !u.craft_unlocks.is_empty() {
            u.craft_unlocks.clone()
        } else {
            base.craft_unlocks.clone()
        },
        next: u.next.clone().or_else(|| base.next.clone()),
        note: u.note.clone().or_else(|| base.note.clone()),
    }
}

impl Meta {
    pub fn load(data_dir: &Path) -> Meta {
        let mut m = Meta::default();
        let mut raw_trader_levels: HashMap<String, Vec<TraderLevel>> = HashMap::new();
        if let Ok(b) = std::fs::read(data_dir.join("tarkov-meta.json")) {
            // A stub dataset left by a failed fetch must never pose as a
            // real one: skip files carrying `fetch_error`, or with no
            // quests, items, traders, or hideout stations at all. Partial
            // files with any real section still load.
            if let Some(f) = serde_json::from_slice::<MetaFile>(&b)
                .ok()
                .filter(|f| {
                    f.fetch_error.is_none()
                        && !(f.quests.is_empty()
                            && f.items.is_empty()
                            && f.traders.is_empty()
                            && f.hideout_stations.is_empty())
                })
            {
                m.quests = f.quests;
                m.key_item_ids = f.key_item_ids.into_iter().collect();
                m.items = f.items;
                m.item_icons = f.item_icons;
                m.item_market = f.item_market;
                m.flea_meta = f.flea_meta;
                m.crafts = f.crafts;
                m.barters = f.barters;
                m.barters_source = f.barters_source;
                m.trader_offers = f.trader_offers;
                m.traders = f.traders;
                raw_trader_levels = f.trader_levels;
                let mut stations: Vec<HideoutStationMeta> = f
                    .hideout_stations
                    .into_values()
                    .map(|mut s| {
                        s.levels.sort_by_key(|l| l.level);
                        s
                    })
                    .collect();
                stations.sort_by(|a, b| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()).then_with(|| a.name.cmp(&b.name)));
                m.hideout_stations = stations;
                m.hideout_source = f.hideout_source;
                m.hideout_fallback = f.hideout_fallback;
            }
        }
        if let Ok(b) = std::fs::read(data_dir.join("season_overrides.json")) {
            if let Ok(f) = serde_json::from_slice::<OverridesFile>(&b) {
                m.overrides = f.quests;
                m.quest_corrections = f.quest_corrections;
                m.traders.extend(f.traders);
                m.daily_templates = f
                    .daily_templates
                    .into_iter()
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
                m.daily_template_types = f
                    .daily_template_types
                    .into_iter()
                    .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
                    .filter(|(k, v)| !k.is_empty() && !v.is_empty())
                    .collect();
                m.targets = f.targets;
                m.target_chains = f.target_chains;
                // v2.30: parallel chain groups parse separately and
                // leniently from the same bytes (see the field doc).
                if let Ok(gf) = serde_json::from_slice::<ChainGroupsFile>(&b) {
                    m.target_chain_groups = gf
                        .target_chain_groups
                        .into_iter()
                        .map(|(chain, groups)| {
                            let kept: Vec<TargetChainGroup> = groups
                                .into_iter()
                                .filter(|g| {
                                    g.members.len() >= 2
                                        && g.members.iter().all(|m| !m.trim().is_empty())
                                })
                                .collect();
                            (chain, kept)
                        })
                        .filter(|(_, groups)| !groups.is_empty())
                        .collect();
                }
                m.night_only_quests = f
                    .night_only_quests
                    .into_iter()
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
            }
        }
        if let Ok(b) = std::fs::read(data_dir.join("user_overrides.json")) {
            if let Ok(f) = serde_json::from_slice::<UserOverridesFile>(&b) {
                m.user_overrides = f
                    .quests
                    .into_iter()
                    .map(|(k, v)| (k, v.to_quest_meta()))
                    .collect();
                m.traders.extend(f.traders);
                m.daily_templates.extend(
                    f.daily_templates
                        .into_iter()
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty()),
                );
                m.rejections = f.rejections;
            }
        }
        for (tid_or_name, mut lvls) in raw_trader_levels {
            lvls.sort_by_key(|l| l.level);
            let name = m
                .traders
                .get(&tid_or_name)
                .cloned()
                .unwrap_or(tid_or_name);
            m.trader_levels_by_name.insert(name, lvls);
        }
        for (id, q) in &m.quests {
            m.slug_to_id.insert(slugify(&q.name), id.clone());
        }
        for (id, name) in &m.items {
            if let Some(icon) = m.item_icons.get(id) {
                if !icon.is_empty() {
                    m.item_icons_by_name
                        .entry(name.to_ascii_lowercase())
                        .or_insert_with(|| icon.clone());
                }
            }
        }
        m
    }

    pub fn quest(&self, id: &str) -> Option<&QuestMeta> {
        self.quests.get(id)
    }

    /// v2.24.1: curated night-only quests (season_overrides.json
    /// `night_only_quests`, names as they appear in the meta). These quests
    /// are night-only in practice but their objective text states no time
    /// condition, so the client's data-driven detection cannot flag them;
    /// the snapshot carries this curation as a per-quest `night_only` flag.
    pub fn is_night_only(&self, name: &str) -> bool {
        self.night_only_quests.contains(name.trim())
    }

    pub fn quest_by_slug(&self, slug: &str) -> Option<&QuestMeta> {
        if let Some(q) = self.user_overrides.get(slug).filter(|q| !q.fir_items.is_empty()) {
            return Some(q);
        }
        if let Some(q) = self.slug_to_id.get(slug).and_then(|id| self.quests.get(id)) {
            return Some(q);
        }
        self.overrides.get(slug)
    }

    /// Resolve a quest by optional 24-hex id and key (id or slug).
    /// Precedence (highest first): user_overrides.json > tarkov-meta.json > season_overrides.json.
    /// When present in BOTH meta and season_overrides.json, meta wins for
    /// name/objectives/map while override may supply note-level fields.
    pub fn resolve_quest(&self, id: Option<&str>, key: &str) -> Option<QuestMeta> {
        let meta_q = id
            .and_then(|i| self.quests.get(i))
            .or_else(|| self.slug_to_id.get(key).and_then(|i| self.quests.get(i)));
        let ov_q = self
            .overrides
            .get(key)
            .or_else(|| id.and_then(|i| self.overrides.get(i)))
            .or_else(|| meta_q.and_then(|mq| self.overrides.get(&slugify(&mq.name))));
        let mut base = match (meta_q, ov_q) {
            (Some(mq), Some(oq)) => Some(merge_meta_and_override(mq, oq)),
            (Some(mq), None) => Some(mq.clone()),
            (None, Some(oq)) => Some(oq.clone()),
            (None, None) => None,
        };
        if meta_q.is_some() {
            let resolved_id = id
                .filter(|i| self.quests.contains_key(*i))
                .or_else(|| self.slug_to_id.get(key).map(|s| s.as_str()));
            if let Some(rid) = resolved_id {
                if let Some(corr) = self.quest_corrections.get(rid) {
                    base = base.map(|b| apply_quest_correction(b, corr));
                }
            }
        }
        let uo_q = self
            .user_overrides
            .get(key)
            .or_else(|| id.and_then(|i| self.user_overrides.get(i)))
            .or_else(|| base.as_ref().and_then(|b| self.user_overrides.get(&slugify(&b.name))));
        match (uo_q, base) {
            (Some(u), Some(b)) => Some(merge_user_override_over(u, &b)),
            (Some(u), None) => Some(u.clone()),
            (None, b) => b,
        }
    }

    pub fn id_for_slug(&self, slug: &str) -> Option<String> {
        self.slug_to_id.get(slug).cloned()
    }

    pub fn item_name(&self, id: &str) -> Option<&str> {
        self.items.get(id).map(|s| s.as_str())
    }

    /// v2.25A: is this item a key by type? Signal is the item's real
    /// category ancestry (fetch_meta's `key_item_ids`, built from the
    /// same "key" category the Items tab's Keys group uses), with the
    /// item-market group as a fallback for meta files fetched before
    /// the list existed. Never name matching.
    pub fn is_key_item(&self, id: &str) -> bool {
        if id.is_empty() {
            return false;
        }
        self.key_item_ids.contains(id)
            || self.item_market.get(id).and_then(|mk| mk.g.as_deref()) == Some("key")
    }

    pub fn item_icon(&self, id: &str) -> Option<&str> {
        self.item_icons.get(id).map(|s| s.as_str()).filter(|s| !s.is_empty())
    }

    pub fn item_icon_by_name(&self, name: &str) -> Option<&str> {
        self.item_icons_by_name
            .get(&name.to_ascii_lowercase())
            .map(|s| s.as_str())
            .filter(|s| !s.is_empty())
    }

    pub fn trader_name(&self, id: &str) -> Option<&str> {
        self.traders.get(id).map(|s| s.as_str())
    }

    pub fn trader_levels(&self, trader_name: &str) -> Option<&[TraderLevel]> {
        self.trader_levels_by_name
            .get(trader_name)
            .map(|v| v.as_slice())
    }

    pub fn all_trader_levels(&self) -> &HashMap<String, Vec<TraderLevel>> {
        &self.trader_levels_by_name
    }

    pub fn hideout_stations(&self) -> &[HideoutStationMeta] {
        &self.hideout_stations
    }

    pub fn hideout_source(&self) -> Option<&str> {
        self.hideout_source.as_deref()
    }

    pub fn hideout_fallback(&self) -> bool {
        self.hideout_fallback
    }

    pub fn find_hideout_station(&self, name_or_norm: &str) -> Option<&HideoutStationMeta> {
        let needle = name_or_norm.trim();
        if needle.is_empty() {
            return None;
        }
        self.hideout_stations.iter().find(|s| {
            s.name.eq_ignore_ascii_case(needle)
                || (!s.normalized_name.is_empty() && s.normalized_name.eq_ignore_ascii_case(needle))
        })
    }

    pub fn is_daily_template(&self, id: &str) -> bool {
        self.daily_templates.contains(id)
    }

    pub fn daily_templates(&self) -> &HashSet<String> {
        &self.daily_templates
    }

    /// Verified display type for a repeatable template (e.g. "Elimination").
    /// Only a few templates have a verified type; most return `None` —
    /// repeatables carry no name in any public dataset.
    pub fn daily_template_type(&self, id: &str) -> Option<&str> {
        self.daily_template_types.get(id).map(|s| s.as_str())
    }

    /// Target page definitions (v2.13) from season_overrides.json.
    pub fn targets(&self) -> &[TargetDef] {
        &self.targets
    }

    pub fn target_chain(&self, name: &str) -> Option<&Vec<String>> {
        self.target_chains.get(name)
    }

    /// v2.30: the parallel groups declared for a chain (empty when
    /// the chain has none or the data was malformed).
    pub fn target_chain_groups(&self, chain: &str) -> &[TargetChainGroup] {
        self.target_chain_groups
            .get(chain)
            .map(|g| g.as_slice())
            .unwrap_or(&[])
    }

    pub fn craft_for(&self, item_id: &str) -> Option<&CraftMeta> {
        self.crafts.iter().find(|c| c.product == item_id)
    }

    pub fn crafts_for(&self, item_id: &str) -> Vec<&CraftMeta> {
        self.crafts.iter().filter(|c| c.product == item_id).collect()
    }

    pub fn barters_for(&self, item_id: &str) -> Vec<&BarterMeta> {
        self.barters.iter().filter(|b| b.item == item_id).collect()
    }

    pub fn barters_source(&self) -> Option<&str> {
        self.barters_source.as_deref()
    }

    pub fn trader_offers_for(&self, item_id: &str) -> Vec<&TraderOfferMeta> {
        self.trader_offers.iter().filter(|o| o.item == item_id).collect()
    }

    pub fn all_items(&self) -> impl Iterator<Item = (&String, &String)> {
        self.items.iter()
    }

    pub fn item_market(&self, id: &str) -> Option<&ItemMarket> {
        self.item_market.get(id)
    }

    pub fn all_item_market(&self) -> impl Iterator<Item = (&String, &ItemMarket)> {
        self.item_market.iter()
    }

    pub fn flea_meta(&self) -> Option<&FleaMeta> {
        self.flea_meta.as_ref()
    }

    pub fn item_id_by_name(&self, name: &str) -> Option<&str> {
        let needle = name.trim();
        if needle.is_empty() {
            return None;
        }
        self.items
            .iter()
            .find(|(_, v)| v.eq_ignore_ascii_case(needle))
            .map(|(k, _)| k.as_str())
    }

    pub fn has_meta_quest(&self, id: Option<&str>, key: &str) -> bool {
        id.and_then(|i| self.quests.get(i)).is_some()
            || self.slug_to_id.get(key).and_then(|i| self.quests.get(i)).is_some()
    }

    pub fn all_quests(&self) -> impl Iterator<Item = (&String, &QuestMeta)> {
        self.quests.iter()
    }

    pub fn all_overrides(&self) -> impl Iterator<Item = (&String, &QuestMeta)> {
        self.overrides.iter()
    }

    pub fn all_user_overrides(&self) -> impl Iterator<Item = (&String, &QuestMeta)> {
        self.user_overrides.iter()
    }

    pub fn rejections(&self) -> &[QuestRejection] {
        &self.rejections
    }

    pub fn has_known_quest_name(&self, name: &str) -> bool {
        let norm = normalize_quest_name(name);
        if norm.is_empty() {
            return false;
        }
        self.user_overrides
            .values()
            .chain(self.quests.values())
            .chain(self.overrides.values())
            .any(|qm| !qm.name.is_empty() && normalize_quest_name(&qm.name) == norm)
    }
}

// ---------- maps-meta.json (per-map quest view) ----------

const EMBEDDED_MAPS_META: &[u8] = include_bytes!("../data/maps-meta.json");
const EMBEDDED_SEASON_OVERRIDES: &[u8] = include_bytes!("../data/season_overrides.json");

#[derive(Deserialize, Serialize, Clone, Debug, Default)]
pub struct MapLabel {
    pub text: String,
    pub x: f64,
    pub y: f64,
}

#[derive(Deserialize, Serialize, Clone, Debug, Default)]
pub struct MapExtract {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub faction: String,
    pub x: f64,
    pub y: f64,
    #[serde(default)]
    pub conditions: Vec<String>,
}

#[derive(Deserialize, Serialize, Clone, Debug, Default)]
pub struct MapTransit {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub destination_map: String,
    #[serde(default)]
    pub destination_name: String,
    pub x: f64,
    pub y: f64,
}

/// v2.28: one curated label addition (audit-driven POI labels the
/// upstream label data does not carry). Ships in season_overrides.json
/// under `map_label_additions`, which no fetcher ever writes, so
/// fetch_maps.py regenerating maps-meta.json cannot erase them; the
/// join happens in build_map_view and never moves a shipped label.
#[derive(Deserialize, Serialize, Clone, Debug, Default)]
pub struct MapLabelAddition {
    pub text: String,
    pub x: f64,
    pub y: f64,
    #[serde(default)]
    pub source: String,
}

/// v2.28: one recorded requirement on a curated extract class entry —
/// carried verbatim from the Phase 0 classification draft (kind, prose
/// detail, confidence, source). Nothing is displayed that is not here.
#[derive(Deserialize, Serialize, Clone, Debug, Default)]
pub struct ExtractRequirement {
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub detail: String,
    #[serde(default)]
    pub confidence: String,
    #[serde(default)]
    pub source: String,
}

/// v2.28: the curated Season 2 class of one maps-meta extract
/// (PMC / Scav / Shared / Co-op / UNTAR), from the Phase 0 draft.
/// A list per map, not an id-keyed object: maps-meta itself carries
/// Factory "Gate 3" twice under one id (a pmc and a scav entry), and
/// the join matches on (id, faction) so both keep their own class.
#[derive(Deserialize, Serialize, Clone, Debug, Default)]
pub struct ExtractClass {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub faction: String,
    #[serde(rename = "type", default)]
    pub class: String,
    #[serde(default)]
    pub requirements: Vec<ExtractRequirement>,
    #[serde(default)]
    pub source: String,
}

#[derive(Deserialize, Serialize, Clone, Debug, Default)]
pub struct ExtractClassMap {
    #[serde(default)]
    pub seasonal_rules_note: Option<String>,
    #[serde(default)]
    pub extracts: Vec<ExtractClass>,
}

/// The two v2.28 curated keys of season_overrides.json, parsed
/// separately from OverridesFile so the quest-side loader is untouched.
#[derive(Deserialize, Default, Clone, Debug)]
struct MapCuratedFile {
    #[serde(default)]
    extract_classes: BTreeMap<String, ExtractClassMap>,
    #[serde(default)]
    map_label_additions: BTreeMap<String, Vec<MapLabelAddition>>,
}

#[derive(Deserialize, Serialize, Clone, Debug, Default)]
pub struct MapPosition {
    #[serde(default)]
    pub zone_id: String,
    pub x: f64,
    pub y: f64,
    #[serde(default)]
    pub possible: bool,
}

#[derive(Deserialize, Serialize, Clone, Debug, Default)]
pub struct MapObjectiveMeta {
    #[serde(default)]
    pub id: String,
    #[serde(rename = "type", default)]
    pub obj_type: String,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub count: Option<i64>,
    #[serde(default)]
    pub location_kind: String,
    #[serde(default)]
    pub positions: Vec<MapPosition>,
}

#[derive(Deserialize, Serialize, Clone, Debug, Default)]
pub struct MapTaskMeta {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub trader: Option<String>,
    #[serde(default)]
    pub primary_map: bool,
    #[serde(default)]
    pub objectives: Vec<MapObjectiveMeta>,
}

#[derive(Deserialize, Serialize, Clone, Debug, Default)]
pub struct MapMeta {
    pub id: String,
    #[serde(default)]
    pub tarkov_id: String,
    pub name: String,
    #[serde(default = "default_true")]
    pub available: bool,
    #[serde(default)]
    pub image_url: String,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
    #[serde(default)]
    pub aspect_ratio: f64,
    #[serde(default)]
    pub coordinate_rotation: f64,
    #[serde(default)]
    pub labels: Vec<MapLabel>,
    #[serde(default)]
    pub extracts: Vec<MapExtract>,
    #[serde(default)]
    pub transits: Vec<MapTransit>,
    #[serde(default)]
    pub tasks: HashMap<String, MapTaskMeta>,
}

fn default_true() -> bool {
    true
}

#[derive(Deserialize, Default, Clone, Debug)]
pub struct MapsMeta {
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub fetched_utc: Option<String>,
    #[serde(default)]
    pub maps: BTreeMap<String, MapMeta>,
    /// v2.28 curated layers from season_overrides.json (never part of
    /// maps-meta.json, so parse_json leaves them empty; load() and
    /// load_from_file() attach them).
    #[serde(skip)]
    pub extract_classes: BTreeMap<String, ExtractClassMap>,
    #[serde(skip)]
    pub label_additions: BTreeMap<String, Vec<MapLabelAddition>>,
}

impl MapsMeta {
    pub fn parse_json(bytes: &[u8]) -> Result<MapsMeta, String> {
        serde_json::from_slice::<MapsMeta>(bytes).map_err(|e| e.to_string())
    }

    pub fn load_from_file(path: &Path) -> MapsMeta {
        let mut m = std::fs::read(path)
            .ok()
            .and_then(|b| Self::parse_json(&b).ok())
            .unwrap_or_default();
        m.attach_curated(None);
        m
    }

    /// v2.28: attach the curated season_overrides layers (extract
    /// classes + label additions). A data_dir copy wins over the
    /// bundled file, mirroring the maps-meta disk-first doctrine.
    fn attach_curated(&mut self, data_dir: Option<&Path>) {
        let bytes = data_dir
            .and_then(|d| std::fs::read(d.join("season_overrides.json")).ok())
            .unwrap_or_else(|| EMBEDDED_SEASON_OVERRIDES.to_vec());
        if let Ok(curated) = serde_json::from_slice::<MapCuratedFile>(&bytes) {
            self.extract_classes = curated.extract_classes;
            self.label_additions = curated.map_label_additions;
        }
    }

    /// The curated class of one extract on one map, matched on
    /// (extract id, dataset faction); a lone id match wins when the
    /// map carries the id only once. Curated wins over the raw
    /// dataset faction wherever an entry exists.
    fn extract_class(&self, map_id: &str, extract: &MapExtract) -> Option<&ExtractClass> {
        let class_map = self.extract_classes.get(map_id)?;
        let mut by_id: Option<&ExtractClass> = None;
        for c in &class_map.extracts {
            if c.id == extract.id {
                if c.faction.eq_ignore_ascii_case(&extract.faction) {
                    return Some(c);
                }
                if by_id.is_none() {
                    by_id = Some(c);
                }
            }
        }
        by_id
    }

    /// Prefer runtime `data_dir/maps-meta.json` so refreshed tarkov.dev data
    /// takes effect with zero rebuild; fall back to the bundled snapshot.
    pub fn load(data_dir: &Path) -> MapsMeta {
        let disk = data_dir.join("maps-meta.json");
        let mut m = None;
        if let Ok(b) = std::fs::read(&disk) {
            if let Ok(parsed) = Self::parse_json(&b) {
                if !parsed.maps.is_empty() {
                    m = Some(parsed);
                }
            }
        }
        let mut m = m.unwrap_or_else(|| Self::parse_json(EMBEDDED_MAPS_META).unwrap_or_default());
        m.attach_curated(Some(data_dir));
        m
    }

    fn find_map(&self, map_id: &str) -> Option<&MapMeta> {
        let needle = map_id.trim().to_ascii_lowercase();
        if needle.is_empty() {
            return None;
        }
        self.maps
            .get(&needle)
            .or_else(|| self.maps.values().find(|m| m.id.eq_ignore_ascii_case(&needle)))
    }

    pub fn list_maps(&self, snapshot: &serde_json::Value) -> serde_json::Value {
        let mut entries: Vec<serde_json::Value> = Vec::with_capacity(self.maps.len());
        let mut map_list: Vec<&MapMeta> = self.maps.values().collect();
        map_list.sort_by(|a, b| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()));
        for m in map_list {
            let (active_q, pin_cnt, legend_cnt, unpinned_cnt) = if let Some(view) = self.build_map_view(&m.id, snapshot) {
                let md = view.get("metadata");
                (
                    md.and_then(|x| x.get("active_quest_count")).and_then(|x| x.as_u64()).unwrap_or(0),
                    md.and_then(|x| x.get("pin_count")).and_then(|x| x.as_u64()).unwrap_or(0),
                    md.and_then(|x| x.get("legend_entry_count")).and_then(|x| x.as_u64()).unwrap_or(0),
                    md.and_then(|x| x.get("unpinned_quest_count")).and_then(|x| x.as_u64()).unwrap_or(0),
                )
            } else {
                (0, 0, 0, 0)
            };
            entries.push(serde_json::json!({
                "id": m.id,
                "name": m.name,
                "available": m.available,
                "image_url": m.image_url,
                "width": m.width,
                "height": m.height,
                "aspect_ratio": m.aspect_ratio,
                "extract_count": m.extracts.len(),
                "transit_count": m.transits.len(),
                "active_quest_count": active_q,
                "pinned_count": pin_cnt,
                "legend_entry_count": legend_cnt,
                "unpinned_count": unpinned_cnt,
            }));
        }
        let default_map = if self.maps.contains_key("woods") {
            Some("woods")
        } else {
            entries
                .first()
                .and_then(|v| v.get("id"))
                .and_then(|v| v.as_str())
        };
        serde_json::json!({
            "default_map": default_map,
            "maps": entries,
        })
    }

    pub fn build_map_view(
        &self,
        map_id: &str,
        snapshot: &serde_json::Value,
    ) -> Option<serde_json::Value> {
        let map = self.find_map(map_id)?;

        // Build normalized-name fallback lookup only for non-ID keys.
        let mut task_by_norm_name: HashMap<String, (&str, &MapTaskMeta)> = HashMap::new();
        for (tid, tmeta) in &map.tasks {
            let norm = normalize_quest_name(&tmeta.name);
            if !norm.is_empty() {
                task_by_norm_name.entry(norm).or_insert((tid.as_str(), tmeta));
            }
        }

        struct PinObjective {
            id: String,
            obj_type: String,
            text: String,
            count: Option<i64>,
            location_kind: String,
            exact_count: usize,
            possible_count: usize,
            map_positions: usize,
        }

        struct ZonePin {
            quest_id: String,
            quest_name: String,
            trader: String,
            trader_slug: String,
            zone_id: String,
            x: f64,
            y: f64,
            has_exact: bool,
            has_possible: bool,
            objectives: Vec<PinObjective>,
            multi_map: bool,
        }

        struct LegendGroup {
            trader: String,
            quest_name: String,
            leverage: Option<f64>,
            anchor_y: f64,
            anchor_x: f64,
            pins: Vec<ZonePin>,
        }

        struct UnpinnedEntry {
            quest_id: String,
            quest_name: String,
            trader: String,
            trader_slug: String,
            leverage: Option<f64>,
            objectives: Vec<String>,
            note: Option<String>,
            multi_map: bool,
        }

        let mut quest_steps_map: serde_json::Map<String, serde_json::Value> =
            serde_json::Map::new();
        let mut legend_groups: Vec<LegendGroup> = Vec::new();
        let mut unpinned: Vec<UnpinnedEntry> = Vec::new();
        let mut pinned_quest_count: usize = 0;
        let mut traders_set: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();

        let quests = snapshot
            .get("quests")
            .and_then(|v| v.as_array())
            .map(|v| v.as_slice())
            .unwrap_or(&[]);

        for q in quests {
            if q.get("state").and_then(|v| v.as_str()) != Some("active") {
                continue;
            }
            let qid = q
                .get("id")
                .and_then(|v| v.as_str())
                .or_else(|| q.get("key").and_then(|v| v.as_str()))
                .unwrap_or("");
            if qid.is_empty() {
                continue;
            }
            // Phase 2: annotate every quest's steps for this active map
            // (off-map steps stay present, tagged with their real map).
            if let Some(raw_steps) = q.get("steps").and_then(|v| v.as_array()) {
                if !raw_steps.is_empty() {
                    let annotated =
                        crate::state::annotate_steps_for_map(raw_steps, &map.name);
                    quest_steps_map
                        .insert(qid.to_string(), serde_json::Value::Array(annotated));
                }
            }
            let q_name = q
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or(qid)
                .to_string();
            let q_map = q.get("map").and_then(|v| v.as_str()).unwrap_or("");
            let q_map_matches = q_map.eq_ignore_ascii_case(&map.name)
                || q_map.eq_ignore_ascii_case(&map.id);
            // v2.29: a multi-map quest belongs to every map in its
            // snapshot `maps` list, not only its primary map. The old
            // rule (primary map OR this map's tasks dataset) silently
            // dropped such quests from maps whose dataset lacks them
            // — The Tarkov Shooter - Part 1 vanished from Ground Zero
            // while Dispatch counted it runnable there. The client's
            // computeMaps population uses the same maps list, so the
            // two derivations now agree on membership; positionless
            // inclusions land in the unpinned list, as before.
            let q_maps: Vec<&str> = q
                .get("maps")
                .and_then(|v| v.as_array())
                .map(|arr| arr.iter().filter_map(|v| v.as_str()).collect())
                .unwrap_or_default();
            let q_maps_match = q_maps
                .iter()
                .any(|m| m.eq_ignore_ascii_case(&map.name) || m.eq_ignore_ascii_case(&map.id));

            let task_opt: Option<&MapTaskMeta> = map.tasks.get(qid).or_else(|| {
                if !crate::parser::is_24hex(qid) {
                    task_by_norm_name
                        .get(&normalize_quest_name(&q_name))
                        .map(|(_, t)| *t)
                } else {
                    None
                }
            });

            if !q_map_matches && !q_maps_match && task_opt.is_none() {
                continue;
            }

            let trader = q
                .get("trader")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
                .or_else(|| task_opt.and_then(|t| t.trader.as_deref()))
                .unwrap_or("Unknown")
                .to_string();
            let trader_slug = slugify(&trader);
            if trader != "Unknown" {
                traders_set.insert(trader.clone());
            }
            let multi_map = task_opt
                .map(|t| !t.primary_map)
                .unwrap_or_else(|| q_maps.len() > 1 || (!q_map.is_empty() && q_maps_match && !q_map_matches));
            // v2.20B: carry the quest's Dispatch leverage into the map
            // view so the Maps rail can order and badge by it.
            let q_leverage = q.get("leverage").and_then(|v| v.as_f64());

            // One pin per unique zone coordinate within this quest; co-located objectives
            // merge onto that single pin. Distinct zone pins that share an objective are
            // then unioned into one legend group so the legend renders one row and repeats
            // the same legend_number on every zone pin.
            let mut quest_pins: Vec<ZonePin> = Vec::new();
            let mut pin_idx_by_coord: HashMap<(i64, i64), Vec<usize>> = HashMap::new();
            if let Some(tmeta) = task_opt {
                for obj in &tmeta.objectives {
                    let obj_exact = obj
                        .positions
                        .iter()
                        .filter(|p| p.x.is_finite() && p.y.is_finite() && !p.possible)
                        .count();
                    let obj_possible = obj
                        .positions
                        .iter()
                        .filter(|p| p.x.is_finite() && p.y.is_finite() && p.possible)
                        .count();
                    let obj_total = obj_exact + obj_possible;
                    let obj_loc_kind = if !obj.location_kind.is_empty() {
                        obj.location_kind.clone()
                    } else if obj_exact > 0 && obj_possible > 0 {
                        "mixed".to_string()
                    } else if obj_possible > 0 {
                        "possible".to_string()
                    } else if obj_exact > 0 {
                        "exact".to_string()
                    } else {
                        "none".to_string()
                    };
                    for pos in &obj.positions {
                        if !pos.x.is_finite() || !pos.y.is_finite() {
                            continue;
                        }
                        let x = pos.x.clamp(0.0, 1.0);
                        let y = pos.y.clamp(0.0, 1.0);
                        let key = ((x * 10_000.0).round() as i64, (y * 10_000.0).round() as i64);
                        let existing_opt = pin_idx_by_coord.get(&key).and_then(|indices| {
                            indices.iter().copied().find(|&i| {
                                let existing_zid = &quest_pins[i].zone_id;
                                existing_zid.is_empty()
                                    || pos.zone_id.is_empty()
                                    || existing_zid == &pos.zone_id
                            })
                        });
                        let idx = if let Some(existing) = existing_opt {
                            existing
                        } else {
                            let i = quest_pins.len();
                            pin_idx_by_coord.entry(key).or_default().push(i);
                            quest_pins.push(ZonePin {
                                quest_id: qid.to_string(),
                                quest_name: q_name.clone(),
                                trader: trader.clone(),
                                trader_slug: trader_slug.clone(),
                                zone_id: pos.zone_id.clone(),
                                x,
                                y,
                                has_exact: false,
                                has_possible: false,
                                objectives: Vec::new(),
                                multi_map,
                            });
                            i
                        };
                        let g = &mut quest_pins[idx];
                        if pos.possible {
                            g.has_possible = true;
                        } else {
                            g.has_exact = true;
                        }
                        if g.zone_id.is_empty() && !pos.zone_id.is_empty() {
                            g.zone_id = pos.zone_id.clone();
                        }
                        let already = g.objectives.iter().any(|po| {
                            if !obj.id.is_empty() && !po.id.is_empty() {
                                po.id == obj.id
                            } else {
                                po.text == obj.text
                            }
                        });
                        if !already {
                            g.objectives.push(PinObjective {
                                id: obj.id.clone(),
                                obj_type: obj.obj_type.clone(),
                                text: obj.text.clone(),
                                count: obj.count.filter(|&c| c > 0),
                                location_kind: obj_loc_kind.clone(),
                                exact_count: obj_exact,
                                possible_count: obj_possible,
                                map_positions: obj_total,
                            });
                        }
                    }
                }
            }

            if !quest_pins.is_empty() {
                pinned_quest_count += 1;
                let n = quest_pins.len();
                let mut parent: Vec<usize> = (0..n).collect();
                fn find(parent: &mut [usize], mut i: usize) -> usize {
                    while parent[i] != i {
                        parent[i] = parent[parent[i]];
                        i = parent[i];
                    }
                    i
                }
                let mut owner_by_obj: HashMap<String, usize> = HashMap::new();
                for (i, pin) in quest_pins.iter().enumerate() {
                    for po in &pin.objectives {
                        let okey = if !po.id.is_empty() {
                            format!("id:{}", po.id)
                        } else {
                            format!("text:{}", po.text)
                        };
                        if let Some(&other) = owner_by_obj.get(&okey) {
                            let ra = find(&mut parent, i);
                            let rb = find(&mut parent, other);
                            if ra != rb {
                                parent[ra] = rb;
                            }
                        } else {
                            owner_by_obj.insert(okey, i);
                        }
                    }
                }
                let mut buckets: BTreeMap<usize, Vec<ZonePin>> = BTreeMap::new();
                for (i, pin) in quest_pins.into_iter().enumerate() {
                    let root = find(&mut parent, i);
                    buckets.entry(root).or_default().push(pin);
                }
                for mut gpins in buckets.into_values() {
                    gpins.sort_by(|a, b| {
                        a.y.total_cmp(&b.y)
                            .then_with(|| a.x.total_cmp(&b.x))
                            .then_with(|| a.zone_id.cmp(&b.zone_id))
                    });
                    let anchor_y = gpins[0].y;
                    let anchor_x = gpins[0].x;
                    legend_groups.push(LegendGroup {
                        trader: trader.clone(),
                        quest_name: q_name.clone(),
                        leverage: q_leverage,
                        anchor_y,
                        anchor_x,
                        pins: gpins,
                    });
                }
            } else {
                let mut obj_texts: Vec<String> = q
                    .get("objectives")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|x| x.as_str())
                            .map(|s| s.to_string())
                            .collect()
                    })
                    .unwrap_or_default();
                if obj_texts.is_empty() {
                    if let Some(tmeta) = task_opt {
                        obj_texts = tmeta
                            .objectives
                            .iter()
                            .filter(|o| !o.text.trim().is_empty())
                            .map(|o| o.text.clone())
                            .collect();
                    }
                }
                let note = q
                    .get("note")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
                    .map(|s| s.to_string());
                unpinned.push(UnpinnedEntry {
                    quest_id: qid.to_string(),
                    quest_name: q_name,
                    trader,
                    trader_slug,
                    leverage: q_leverage,
                    objectives: obj_texts,
                    note,
                    multi_map,
                });
            }
        }

        // v2.20B: leverage first (the Maps rail reads in Dispatch
        // priority order); absent leverage degrades to the historical
        // trader/name order so unleveraged fixtures are unchanged.
        legend_groups.sort_by(|a, b| {
            b.leverage
                .unwrap_or(0.0)
                .total_cmp(&a.leverage.unwrap_or(0.0))
                .then_with(|| {
                    a.trader
                        .to_ascii_lowercase()
                        .cmp(&b.trader.to_ascii_lowercase())
                })
                .then_with(|| {
                    a.quest_name
                        .to_ascii_lowercase()
                        .cmp(&b.quest_name.to_ascii_lowercase())
                })
                .then_with(|| a.anchor_y.total_cmp(&b.anchor_y))
                .then_with(|| a.anchor_x.total_cmp(&b.anchor_x))
        });

        unpinned.sort_by(|a, b| {
            b.leverage
                .unwrap_or(0.0)
                .total_cmp(&a.leverage.unwrap_or(0.0))
                .then_with(|| {
                    a.trader
                        .to_ascii_lowercase()
                        .cmp(&b.trader.to_ascii_lowercase())
                })
                .then_with(|| {
                    a.quest_name
                        .to_ascii_lowercase()
                        .cmp(&b.quest_name.to_ascii_lowercase())
                })
        });

        let legend_entry_count = legend_groups.len();
        let mut pin_json: Vec<serde_json::Value> = Vec::new();
        for (gidx, group) in legend_groups.into_iter().enumerate() {
            let legend_number = gidx + 1;
            let zone_count = group.pins.len();
            for (zidx, p) in group.pins.into_iter().enumerate() {
                let first_id = p
                    .objectives
                    .first()
                    .map(|o| o.id.as_str())
                    .unwrap_or("");
                let first_text = p
                    .objectives
                    .first()
                    .map(|o| o.text.as_str())
                    .unwrap_or("");
                let objs_json: Vec<serde_json::Value> = p
                    .objectives
                    .iter()
                    .map(|o| {
                        let mut m = serde_json::Map::new();
                        m.insert("id".to_string(), serde_json::json!(o.id));
                        m.insert("type".to_string(), serde_json::json!(o.obj_type));
                        m.insert("text".to_string(), serde_json::json!(o.text));
                        if let Some(c) = o.count {
                            m.insert("count".to_string(), serde_json::json!(c));
                        }
                        if !o.location_kind.is_empty() {
                            m.insert("location_kind".to_string(), serde_json::json!(o.location_kind));
                        }
                        m.insert("exact_count".to_string(), serde_json::json!(o.exact_count));
                        m.insert("possible_count".to_string(), serde_json::json!(o.possible_count));
                        m.insert("map_positions".to_string(), serde_json::json!(o.map_positions));
                        serde_json::Value::Object(m)
                    })
                    .collect();
                let pin_possible = p.has_possible && !p.has_exact;
                let pin_location_kind = match (p.has_exact, p.has_possible) {
                    (true, true) => "mixed",
                    (false, true) => "possible",
                    _ => "exact",
                };
                let group_key = format!("{}:{}", p.quest_id, legend_number);
                pin_json.push(serde_json::json!({
                    "legend_number": legend_number,
                    "group_key": group_key,
                    "zone_index": zidx + 1,
                    "zone_count": zone_count,
                    "quest_id": p.quest_id,
                    "quest_name": p.quest_name,
                    "leverage": group.leverage,
                    "trader": p.trader,
                    "trader_slug": p.trader_slug,
                    "zone_id": p.zone_id,
                    "x": p.x,
                    "y": p.y,
                    "possible": pin_possible,
                    "has_possible": p.has_possible,
                    "location_kind": pin_location_kind,
                    "objective_id": first_id,
                    "objective_text": first_text,
                    "objectives": objs_json,
                    "multi_map": p.multi_map,
                }));
            }
        }

        let unpinned_json: Vec<serde_json::Value> = unpinned
            .into_iter()
            .map(|u| {
                let mut m = serde_json::Map::new();
                m.insert("quest_id".into(), serde_json::json!(u.quest_id));
                m.insert("quest_name".into(), serde_json::json!(u.quest_name));
                m.insert("leverage".into(), serde_json::json!(u.leverage));
                m.insert("trader".into(), serde_json::json!(u.trader));
                m.insert("trader_slug".into(), serde_json::json!(u.trader_slug));
                m.insert("reason".into(), serde_json::json!("no_zone_data"));
                m.insert("reason_label".into(), serde_json::json!("No zone position data"));
                m.insert("objectives".into(), serde_json::json!(u.objectives));
                m.insert("note".into(), serde_json::json!(u.note));
                m.insert("multi_map".into(), serde_json::json!(u.multi_map));
                if let Some(st) = quest_steps_map.get(&u.quest_id) {
                    m.insert("steps".into(), st.clone());
                }
                serde_json::Value::Object(m)
            })
            .collect();

        // v2.28: each extract carries its curated Season 2 class
        // (extract_classes in season_overrides.json) joined on
        // (id, faction); uncurated extracts fall back to their dataset
        // faction as the type. Requirements ship verbatim from the
        // curation — nothing is derived or invented here.
        let extracts_json: Vec<serde_json::Value> = map
            .extracts
            .iter()
            .map(|e| {
                let class = self.extract_class(&map.id, e);
                let requirements: Vec<serde_json::Value> = class
                    .map(|c| {
                        c.requirements
                            .iter()
                            .map(|r| {
                                serde_json::json!({
                                    "kind": r.kind,
                                    "detail": r.detail,
                                    "confidence": r.confidence,
                                    "source": r.source,
                                })
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                serde_json::json!({
                    "id": e.id,
                    "name": e.name,
                    "faction": e.faction,
                    "type": class.map(|c| c.class.as_str()).unwrap_or(e.faction.as_str()),
                    "requirements": requirements,
                    "class_source": class.map(|c| c.source.as_str()).unwrap_or(""),
                    "x": e.x.clamp(0.0, 1.0),
                    "y": e.y.clamp(0.0, 1.0),
                    "conditions": e.conditions,
                })
            })
            .collect();

        let transits_json: Vec<serde_json::Value> = map
            .transits
            .iter()
            .filter(|t| t.x.is_finite() && t.y.is_finite() && !t.destination_name.trim().is_empty())
            .map(|t| {
                serde_json::json!({
                    "id": t.id,
                    "name": t.name,
                    "destination_map": t.destination_map,
                    "destination_name": t.destination_name,
                    "x": t.x.clamp(0.0, 1.0),
                    "y": t.y.clamp(0.0, 1.0),
                })
            })
            .collect();

        // v2.28: curated label additions append after the shipped
        // labels (never moving one); an addition whose text a shipped
        // label already carries is skipped so a future upstream
        // addition cannot double-print.
        // Phase 2: emit `"name"` mirroring `"text"` so consumers
        // reading either key resolve the real sourced POI callout.
        let mut labels_json: Vec<serde_json::Value> = map
            .labels
            .iter()
            .map(|l| {
                serde_json::json!({
                    "text": l.text,
                    "name": l.text,
                    "x": l.x.clamp(0.0, 1.0),
                    "y": l.y.clamp(0.0, 1.0),
                })
            })
            .collect();
        if let Some(additions) = self.label_additions.get(&map.id) {
            for a in additions {
                let dup = map
                    .labels
                    .iter()
                    .any(|l| l.text.trim().eq_ignore_ascii_case(a.text.trim()));
                if dup {
                    continue;
                }
                labels_json.push(serde_json::json!({
                    "text": a.text,
                    "name": a.text,
                    "x": a.x.clamp(0.0, 1.0),
                    "y": a.y.clamp(0.0, 1.0),
                    "curated": true,
                }));
            }
        }

        // Phase 2: deterministic server-side POI clusters named strictly
        // from sourced labels (`maps-meta` or curated `season_overrides`).
        // Never invents a callout; `name` is null only if the map carries
        // no labels at all.
        let mut q_centroids: Vec<(String, String, f64, f64, f64)> = Vec::new();
        {
            let mut by_q: BTreeMap<String, (String, f64, f64, usize, f64)> = BTreeMap::new();
            for p in &pin_json {
                let qid = p.get("quest_id").and_then(|v| v.as_str()).unwrap_or("");
                if qid.is_empty() {
                    continue;
                }
                let qname = p.get("quest_name").and_then(|v| v.as_str()).unwrap_or("");
                let x = p.get("x").and_then(|v| v.as_f64()).unwrap_or(0.0);
                let y = p.get("y").and_then(|v| v.as_f64()).unwrap_or(0.0);
                let lev = p.get("leverage").and_then(|v| v.as_f64()).unwrap_or(0.0);
                let entry = by_q
                    .entry(qid.to_string())
                    .or_insert_with(|| (qname.to_string(), 0.0, 0.0, 0, lev));
                entry.1 += x;
                entry.2 += y;
                entry.3 += 1;
                if lev > entry.4 {
                    entry.4 = lev;
                }
            }
            for (qid, (qname, sx, sy, cnt, lev)) in by_q {
                if cnt > 0 {
                    q_centroids.push((qid, qname, sx / cnt as f64, sy / cnt as f64, lev));
                }
            }
        }
        let cluster_radius = 0.055_f64;
        let cn = q_centroids.len();
        let mut cparent: Vec<usize> = (0..cn).collect();
        fn cfind(parent: &mut [usize], mut i: usize) -> usize {
            while parent[i] != i {
                parent[i] = parent[parent[i]];
                i = parent[i];
            }
            i
        }
        for i in 0..cn {
            for j in (i + 1)..cn {
                let dx = q_centroids[i].2 - q_centroids[j].2;
                let dy = q_centroids[i].3 - q_centroids[j].3;
                if dx * dx + dy * dy < cluster_radius * cluster_radius {
                    let ra = cfind(&mut cparent, i);
                    let rb = cfind(&mut cparent, j);
                    if ra != rb {
                        cparent[ra] = rb;
                    }
                }
            }
        }
        let mut cgroups: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for i in 0..cn {
            let r = cfind(&mut cparent, i);
            cgroups.entry(r).or_default().push(i);
        }
        let mut raw_clusters: Vec<(String, Option<String>, Option<&'static str>, f64, f64, f64, Vec<&str>, Vec<&str>, usize, f64)> = Vec::new();
        for idxs in cgroups.into_values() {
            let count = idxs.len();
            let cx = idxs.iter().map(|&i| q_centroids[i].2).sum::<f64>() / count as f64;
            let cy = idxs.iter().map(|&i| q_centroids[i].3).sum::<f64>() / count as f64;
            let max_lev = idxs
                .iter()
                .map(|&i| q_centroids[i].4)
                .fold(0.0_f64, f64::max);
            let mut pairs: Vec<(&str, &str)> = idxs
                .iter()
                .map(|&i| (q_centroids[i].0.as_str(), q_centroids[i].1.as_str()))
                .collect();
            pairs.sort_by(|a, b| a.0.cmp(b.0));
            let qids: Vec<&str> = pairs.iter().map(|p| p.0).collect();
            let qnames: Vec<&str> = pairs.iter().map(|p| p.1).collect();
            let mut best_name: Option<String> = None;
            let mut best_source: Option<&'static str> = None;
            let mut best_dist = f64::INFINITY;
            for lbl in &labels_json {
                let lx = lbl.get("x").and_then(|v| v.as_f64()).unwrap_or(0.0);
                let ly = lbl.get("y").and_then(|v| v.as_f64()).unwrap_or(0.0);
                let text = lbl
                    .get("text")
                    .and_then(|v| v.as_str())
                    .map(|s| s.trim())
                    .unwrap_or("");
                if text.is_empty() {
                    continue;
                }
                let d = ((lx - cx) * (lx - cx) + (ly - cy) * (ly - cy)).sqrt();
                if d < best_dist {
                    best_dist = d;
                    best_name = Some(text.to_string());
                    best_source = if lbl.get("curated").and_then(|v| v.as_bool()) == Some(true) {
                        Some("season_overrides")
                    } else {
                        Some("maps-meta")
                    };
                }
            }
            // Deterministic unique cluster ID derived from sorted member IDs + centroid.
            let mut hash: u64 = 0xcbf29ce484222325;
            for qid in &qids {
                for b in qid.as_bytes() {
                    hash ^= *b as u64;
                    hash = hash.wrapping_mul(0x100000001b3);
                }
                hash ^= 0xff;
                hash = hash.wrapping_mul(0x100000001b3);
            }
            let cx_r = (cx * 1000.0).round() as i64;
            let cy_r = (cy * 1000.0).round() as i64;
            let cid = format!("{}:cluster:{:08x}-{}-{}", map.id, hash as u32, cx_r, cy_r);
            raw_clusters.push((
                cid,
                best_name,
                best_source,
                best_dist,
                cx,
                cy,
                qids,
                qnames,
                count,
                max_lev,
            ));
        }

        // Disambiguate duplicate display names deterministically while keeping
        // the sourced POI name intact (never inventing a callout name).
        let mut by_base_name: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        for (idx, c) in raw_clusters.iter().enumerate() {
            if let Some(ref base) = c.1 {
                by_base_name.entry(base.clone()).or_default().push(idx);
            }
        }
        let mut display_names: Vec<Option<String>> = raw_clusters.iter().map(|c| c.1.clone()).collect();
        for (base, mut idxs) in by_base_name {
            if idxs.len() < 2 {
                continue;
            }
            idxs.sort_by(|&a, &b| {
                raw_clusters[a]
                    .5
                    .total_cmp(&raw_clusters[b].5)
                    .then_with(|| raw_clusters[a].4.total_cmp(&raw_clusters[b].4))
                    .then_with(|| raw_clusters[a].0.cmp(&raw_clusters[b].0))
            });
            if idxs.len() == 2 {
                let (i0, i1) = (idxs[0], idxs[1]);
                let dx = raw_clusters[i1].4 - raw_clusters[i0].4;
                let dy = raw_clusters[i1].5 - raw_clusters[i0].5;
                if dx.abs() < 0.005 && dy.abs() < 0.005 {
                    display_names[i0] = Some(format!("{} (#1)", base));
                    display_names[i1] = Some(format!("{} (#2)", base));
                } else if dx.abs() >= dy.abs() {
                    if dx >= 0.0 {
                        display_names[i0] = Some(format!("{} (W)", base));
                        display_names[i1] = Some(format!("{} (E)", base));
                    } else {
                        display_names[i0] = Some(format!("{} (E)", base));
                        display_names[i1] = Some(format!("{} (W)", base));
                    }
                } else {
                    display_names[i0] = Some(format!("{} (N)", base));
                    display_names[i1] = Some(format!("{} (S)", base));
                }
            } else {
                for (rank, &idx) in idxs.iter().enumerate() {
                    display_names[idx] = Some(format!("{} (#{})", base, rank + 1));
                }
            }
        }

        let mut clusters_json: Vec<serde_json::Value> = raw_clusters
            .into_iter()
            .zip(display_names)
            .map(|((cid, _base, best_source, best_dist, cx, cy, qids, qnames, count, max_lev), name)| {
                serde_json::json!({
                    "id": cid,
                    "name": name,
                    "label_source": best_source,
                    "label_distance": if best_dist.is_finite() { Some((best_dist * 1000.0).round() / 1000.0) } else { None },
                    "x": (cx * 100000.0).round() / 100000.0,
                    "y": (cy * 100000.0).round() / 100000.0,
                    "quest_ids": qids,
                    "quest_names": qnames,
                    "quest_count": count,
                    "max_leverage": max_lev,
                })
            })
            .collect();
        clusters_json.sort_by(|a, b| {
            let la = a.get("max_leverage").and_then(|v| v.as_f64()).unwrap_or(0.0);
            let lb = b.get("max_leverage").and_then(|v| v.as_f64()).unwrap_or(0.0);
            lb.total_cmp(&la).then_with(|| {
                let ca = a.get("quest_count").and_then(|v| v.as_u64()).unwrap_or(0);
                let cb = b.get("quest_count").and_then(|v| v.as_u64()).unwrap_or(0);
                cb.cmp(&ca)
            })
        });

        // Data Fix A: filter `quest_steps` to quests belonging to this map
        // (pinned and unpinned quests keep their steps; unrelated active quests drop).
        let mut map_qids: HashSet<String> = HashSet::new();
        for p in &pin_json {
            if let Some(qid) = p.get("quest_id").and_then(|v| v.as_str()) {
                if !qid.is_empty() {
                    map_qids.insert(qid.to_string());
                }
            }
        }
        for u in &unpinned_json {
            if let Some(qid) = u.get("quest_id").and_then(|v| v.as_str()) {
                if !qid.is_empty() {
                    map_qids.insert(qid.to_string());
                }
            }
        }
        quest_steps_map.retain(|qid, _| map_qids.contains(qid));

        let pin_count = pin_json.len();
        let unpinned_count = unpinned_json.len();
        let active_quest_count = pinned_quest_count + unpinned_count;
        let extract_count = extracts_json.len();
        let transit_count = transits_json.len();
        let traders: Vec<String> = traders_set.into_iter().collect();

        Some(serde_json::json!({
            "map": {
                "id": map.id,
                "tarkov_id": map.tarkov_id,
                "name": map.name,
                "available": map.available,
                "image_url": map.image_url,
                "width": map.width,
                "height": map.height,
                "aspect_ratio": map.aspect_ratio,
                "coordinate_rotation": map.coordinate_rotation,
            },
            "labels": labels_json,
            "clusters": clusters_json,
            "pins": pin_json,
            "unpinned": unpinned_json,
            "quest_steps": quest_steps_map,
            "extracts": extracts_json,
            "transits": transits_json,
            "traders": traders,
            "metadata": {
                "source": self.source,
                "fetched_utc": self.fetched_utc,
                "active_quest_count": active_quest_count,
                "pinned_quest_count": pinned_quest_count,
                "pin_count": pin_count,
                "legend_entry_count": legend_entry_count,
                "unpinned_quest_count": unpinned_count,
                "extract_count": extract_count,
                "transit_count": transit_count,
                // v2.28: the curation's per-map honesty note about
                // unpublished per-extract seasonal gates (null when
                // the curation carries none for this map).
                "seasonal_rules_note": self
                    .extract_classes
                    .get(&map.id)
                    .and_then(|c| c.seasonal_rules_note.clone()),
            },
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_SEQ: AtomicU64 = AtomicU64::new(0);

    struct TestDir(std::path::PathBuf);
    impl TestDir {
        fn new(label: &str) -> Self {
            let seq = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
            let p = std::env::temp_dir().join(format!(
                "eft-hq-meta-{label}-{}-{seq}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&p);
            std::fs::create_dir_all(&p).unwrap();
            Self(p)
        }
    }
    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn precedence_three_layers() {
        let dir = TestDir::new("prec");
        let meta_json = serde_json::json!({
            "quests": {
                "meta_and_ov": {
                    "name": "Dataset Name",
                    "map": "Customs",
                    "objectives": ["Dataset obj"]
                },
                "all_three": {
                    "name": "Dataset Three",
                    "map": "Woods",
                    "objectives": ["Dataset three obj"],
                    "wiki": "https://example.com/three"
                }
            }
        });
        let ov_json = serde_json::json!({
            "quests": {
                "ov_only": {
                    "name": "Override Only",
                    "trader": "Prapor",
                    "map": "Shoreline"
                },
                "meta_and_ov": {
                    "name": "Override Name",
                    "map": "Factory",
                    "objectives": ["Override obj"],
                    "note": "Override note",
                    "next": "Next Quest"
                },
                "all_three": {
                    "name": "Override Three",
                    "map": "Reserve",
                    "note": "Override three note"
                }
            }
        });
        let uo_json = serde_json::json!({
            "quests": {
                "all_three": {
                    "name": "User Confirmed Three"
                },
                "user_only": {
                    "name": "User Only Quest",
                    "trader": "Mechanic",
                    "map": "Interchange"
                }
            }
        });
        std::fs::write(dir.0.join("tarkov-meta.json"), serde_json::to_vec(&meta_json).unwrap())
            .unwrap();
        std::fs::write(
            dir.0.join("season_overrides.json"),
            serde_json::to_vec(&ov_json).unwrap(),
        )
        .unwrap();
        std::fs::write(
            dir.0.join("user_overrides.json"),
            serde_json::to_vec(&uo_json).unwrap(),
        )
        .unwrap();

        let meta = Meta::load(&dir.0);

        // Only in season_overrides
        let q1 = meta.resolve_quest(Some("ov_only"), "ov_only").unwrap();
        assert_eq!(q1.name, "Override Only");
        assert_eq!(q1.map.as_deref(), Some("Shoreline"));

        // In tarkov-meta AND season_overrides -> meta wins for name/objectives/map; override keeps note/next
        let q2 = meta.resolve_quest(Some("meta_and_ov"), "meta_and_ov").unwrap();
        assert_eq!(q2.name, "Dataset Name");
        assert_eq!(q2.map.as_deref(), Some("Customs"));
        assert_eq!(q2.objectives, vec!["Dataset obj"]);
        assert_eq!(q2.note.as_deref(), Some("Override note"));
        assert_eq!(q2.next.as_deref(), Some("Next Quest"));

        // In all three -> user_overrides wins for set fields, preserves dataset map/objectives/wiki
        let q3 = meta.resolve_quest(Some("all_three"), "all_three").unwrap();
        assert_eq!(q3.name, "User Confirmed Three");
        assert_eq!(q3.map.as_deref(), Some("Woods"));
        assert_eq!(q3.objectives, vec!["Dataset three obj"]);
        assert_eq!(q3.wiki.as_deref(), Some("https://example.com/three"));
        assert_eq!(q3.note.as_deref(), Some("Override three note"));

        // Only in user_overrides
        let q4 = meta.resolve_quest(Some("user_only"), "user_only").unwrap();
        assert_eq!(q4.name, "User Only Quest");
        assert_eq!(q4.trader.as_deref(), Some("Mechanic"));
        assert_eq!(q4.map.as_deref(), Some("Interchange"));
    }

    #[test]
    fn night_only_quests_load_from_overrides() {
        let dir = TestDir::new("night-only-load");
        std::fs::write(
            dir.0.join("tarkov-meta.json"),
            r#"{"quests":{"m1":{"name":"Night Sweep"}}}"#,
        )
        .unwrap();
        std::fs::write(
            dir.0.join("season_overrides.json"),
            r#"{"night_only_quests":[" Night Sweep ","","The Cult"]}"#,
        )
        .unwrap();
        let meta = Meta::load(&dir.0);
        assert!(meta.is_night_only("Night Sweep"));
        assert!(meta.is_night_only("The Cult"));
        assert!(!meta.is_night_only("Insomnia"));
        assert!(!meta.is_night_only(""));

        // Absent key -> empty curation, no error.
        let dir2 = TestDir::new("night-only-absent");
        std::fs::write(dir2.0.join("season_overrides.json"), r#"{"quests":{}}"#).unwrap();
        let meta2 = Meta::load(&dir2.0);
        assert!(!meta2.is_night_only("Night Sweep"));
    }

    #[test]
    fn has_known_quest_name_all_layers() {
        let dir = TestDir::new("known");
        std::fs::write(
            dir.0.join("tarkov-meta.json"),
            r#"{"quests":{"m1":{"name":"Checking - Part 1"}}}"#,
        )
        .unwrap();
        std::fs::write(
            dir.0.join("season_overrides.json"),
            r#"{"quests":{"o1":{"name":"Seasonal Entry"}}}"#,
        )
        .unwrap();
        std::fs::write(
            dir.0.join("user_overrides.json"),
            r#"{"quests":{"u1":{"name":"User Mapped"}}}"#,
        )
        .unwrap();

        let meta = Meta::load(&dir.0);
        assert!(meta.has_known_quest_name("checking part 1"));
        assert!(meta.has_known_quest_name("SEASONAL ENTRY"));
        assert!(meta.has_known_quest_name("user-mapped!"));
        assert!(!meta.has_known_quest_name("Completely New Quest"));
    }

    #[test]
    fn quest_corrections_apply_field_scoped_and_ignore_unknown_ids() {
        let dir = TestDir::new("quest-corrections");
        let meta_json = serde_json::json!({
            "quests": {
                "64f5deac39e45b527a7c4232": {
                    "name": "Job for a Patriot",
                    "trader": "Prapor",
                    "min_level": 25,
                    "experience": 10000,
                    "maps": ["Customs", "Lighthouse", "Reserve"],
                    "objectives": ["Wrong 20 PMCs on Customs"],
                    "obj_struct": [{
                        "type": "shoot",
                        "count": 10,
                        "maps": ["Lighthouse", "Customs", "Reserve"],
                        "targets": ["AnyPmc"],
                        "weapon": "AK-12"
                    }],
                    "rep_rewards": [{"trader": "Prapor", "standing": 0.25}],
                    "craft_unlocks": [{"item": "x", "name": "VOG-25", "station": "Workbench", "level": 2}]
                },
                "untouched": {
                    "name": "Untouched Quest",
                    "maps": ["Woods"],
                    "objectives": ["Keep me"]
                }
            }
        });
        let ov_json = serde_json::json!({
            "quests": {
                "ov_only": {
                    "name": "Override Only",
                    "map": "Shoreline",
                    "objectives": ["Seasonal obj"]
                }
            },
            "quest_corrections": {
                "64f5deac39e45b527a7c4232": {
                    "objectives": ["Fixed 10 PMCs on Streets of Tarkov, Shoreline, or Ground Zero"],
                    "maps": ["Streets of Tarkov", "Shoreline", "Ground Zero"],
                    "obj_struct": [{
                        "type": "shoot",
                        "count": 10,
                        "maps": ["Streets of Tarkov", "Shoreline", "Ground Zero"],
                        "targets": ["AnyPmc"],
                        "weapon": "AK-12"
                    }],
                    "note": "Official wiki, 2027-01-01"
                },
                "ov_only": {
                    "objectives": ["Should NOT apply to non-dataset quest"]
                },
                "does_not_exist_00000000": {
                    "objectives": ["Ignored unknown quest"]
                }
            }
        });
        std::fs::write(dir.0.join("tarkov-meta.json"), serde_json::to_vec(&meta_json).unwrap()).unwrap();
        std::fs::write(dir.0.join("season_overrides.json"), serde_json::to_vec(&ov_json).unwrap()).unwrap();

        let meta = Meta::load(&dir.0);

        // Corrected dataset quest gets only the named fields replaced.
        let q = meta
            .resolve_quest(Some("64f5deac39e45b527a7c4232"), "job-for-a-patriot")
            .unwrap();
        assert_eq!(q.objectives, vec!["Fixed 10 PMCs on Streets of Tarkov, Shoreline, or Ground Zero"]);
        assert_eq!(q.maps, vec!["Streets of Tarkov", "Shoreline", "Ground Zero"]);
        assert_eq!(q.obj_struct.len(), 1);
        assert_eq!(q.obj_struct[0].count, 10);
        assert_eq!(q.obj_struct[0].maps, vec!["Streets of Tarkov", "Shoreline", "Ground Zero"]);
        assert_eq!(q.trader.as_deref(), Some("Prapor"));
        assert_eq!(q.min_level, Some(25));
        assert_eq!(q.experience, 10000);
        assert_eq!(q.rep_rewards.len(), 1);
        assert_eq!(q.rep_rewards[0].standing, 0.25);
        assert_eq!(q.craft_unlocks.len(), 1);
        // Correction note is metadata only and does not overwrite QuestMeta.note.
        assert_eq!(q.note, None);

        // Dataset-only quest is unaffected.
        let u = meta.resolve_quest(Some("untouched"), "untouched").unwrap();
        assert_eq!(u.objectives, vec!["Keep me"]);
        assert_eq!(u.maps, vec!["Woods"]);

        // Correction for an id not in the dataset (even if in season_overrides) is ignored.
        let ov = meta.resolve_quest(Some("ov_only"), "ov_only").unwrap();
        assert_eq!(ov.objectives, vec!["Seasonal obj"]);
        assert!(meta
            .resolve_quest(Some("does_not_exist_00000000"), "does_not_exist_00000000")
            .is_none());
    }

    #[test]
    fn confirm_and_reject_quest_mapping_lifecycle() {
        let dir = TestDir::new("confirm-reject");
        let qid = "aaaaaaaaaaaaaaaaaaaaaaaa";

        let uo = reject_quest_mapping(&dir.0, qid, "Ghost Quest", "2026-12-29T01:00:00Z").unwrap();
        assert_eq!(uo.rejections.len(), 1);
        assert!(is_pair_rejected(&uo.rejections, qid, "ghost-quest"));

        // Duplicate rejection (normalized name + case-insensitive id) is ignored
        let uo2 = reject_quest_mapping(
            &dir.0,
            &qid.to_ascii_uppercase(),
            "Ghost  Quest!",
            "2026-12-29T02:00:00Z",
        )
        .unwrap();
        assert_eq!(uo2.rejections.len(), 1);

        // Confirm writes entry and clears matching rejection
        let uo3 = confirm_quest_mapping(
            &dir.0,
            qid,
            "Ghost Quest",
            Some("Mechanic"),
            Some("GHOST QUEST"),
            "2026-12-29T03:00:00Z",
        )
        .unwrap();
        assert!(uo3.rejections.is_empty());
        let entry = uo3.quests.get(qid).unwrap();
        assert_eq!(entry.name, "Ghost Quest");
        assert_eq!(entry.trader.as_deref(), Some("Mechanic"));
        assert_eq!(entry.raw_ocr.as_deref(), Some("GHOST QUEST"));
        assert_eq!(entry.source.as_deref(), Some("capture-confirm"));
        assert_eq!(entry.confirmed_utc.as_deref(), Some("2026-12-29T03:00:00Z"));
    }

    #[test]
    fn record_quest_candidate_dedup_and_prefers_task_detail() {
        let dir = TestDir::new("cand");
        std::fs::write(
            dir.0.join("tarkov-meta.json"),
            r#"{"quests":{"m1":{"name":"Known Task"}}}"#,
        )
        .unwrap();

        let c_list = QuestCandidate {
            name: "New Task".into(),
            trader: "Mechanic".into(),
            raw_ocr: "NEW TSK".into(),
            seen_utc: "2026-12-29T01:00:00Z".into(),
            screen: "TASKS_LIST".into(),
            known: false,
        };
        assert!(record_quest_candidate(&dir.0, c_list.clone()).unwrap());
        // Exact duplicate returns false
        assert!(!record_quest_candidate(&dir.0, c_list).unwrap());

        // TASK_DETAIL upgrades raw_ocr/screen and seen_utc
        let c_detail = QuestCandidate {
            name: "new-task".into(),
            trader: "mechanic".into(),
            raw_ocr: "NEW TASK".into(),
            seen_utc: "2026-12-29T02:00:00Z".into(),
            screen: "TASK_DETAIL".into(),
            known: false,
        };
        assert!(record_quest_candidate(&dir.0, c_detail).unwrap());

        // Subsequent TASKS_LIST does NOT downgrade raw_ocr/screen
        let c_list_later = QuestCandidate {
            name: "New Task".into(),
            trader: "Mechanic".into(),
            raw_ocr: "NOISY".into(),
            seen_utc: "2026-12-29T02:00:00Z".into(),
            screen: "TASKS_LIST".into(),
            known: false,
        };
        assert!(!record_quest_candidate(&dir.0, c_list_later).unwrap());

        // Known name gets flagged automatically
        let c_known = QuestCandidate {
            name: "Known Task".into(),
            trader: "Prapor".into(),
            raw_ocr: "KNOWN TASK".into(),
            seen_utc: "2026-12-29T03:00:00Z".into(),
            screen: "TASK_DETAIL".into(),
            known: false,
        };
        assert!(record_quest_candidate(&dir.0, c_known).unwrap());

        let loaded = load_quest_candidates(&dir.0);
        assert_eq!(loaded.candidates.len(), 2);
        assert_eq!(loaded.candidates[0].screen, "TASK_DETAIL");
        assert_eq!(loaded.candidates[0].raw_ocr, "NEW TASK");
        assert!(!loaded.candidates[0].known);
        assert!(loaded.candidates[1].known);
    }

    #[test]
    fn hideout_meta_loads_sorted_and_finds_case_insensitively() {
        let dir = TestDir::new("hideout-meta");
        let meta_json = serde_json::json!({
            "hideout_source": "regular",
            "hideout_fallback": true,
            "hideout_stations": {
                "st-vents": {
                    "id": "st-vents",
                    "name": "Vents",
                    "normalized_name": "vents",
                    "levels": [
                        { "level": 2, "items": [] },
                        { "level": 1, "items": [] }
                    ]
                },
                "st-heating": {
                    "id": "st-heating",
                    "name": "Heating",
                    "normalized_name": "heating",
                    "levels": [
                        { "level": 1, "items": [] }
                    ]
                }
            }
        });
        std::fs::write(
            dir.0.join("tarkov-meta.json"),
            serde_json::to_vec(&meta_json).unwrap(),
        )
        .unwrap();

        let meta = Meta::load(&dir.0);
        assert_eq!(meta.hideout_source(), Some("regular"));
        assert!(meta.hideout_fallback());
        let stations = meta.hideout_stations();
        assert_eq!(stations.len(), 2);
        assert_eq!(stations[0].name, "Heating");
        assert_eq!(stations[1].name, "Vents");
        assert_eq!(stations[1].levels[0].level, 1);
        assert_eq!(stations[1].levels[1].level, 2);
        assert_eq!(meta.find_hideout_station("heating").unwrap().id, "st-heating");
        assert_eq!(meta.find_hideout_station("VENTS").unwrap().id, "st-vents");
        assert!(meta.find_hideout_station("nonexistent").is_none());
    }

    #[test]
    fn maps_meta_woods_fixture_pins_unpinned_and_extracts() {
        let raw = std::fs::read("tests/fixtures/woods_map_fixture.json").unwrap();
        let maps = MapsMeta::parse_json(&raw).unwrap();
        assert!(maps.build_map_view("nonexistent", &serde_json::json!({})).is_none());

        let snapshot = serde_json::json!({
            "quests": [
                {
                    "id": "5ae449b386f77446d8741719",
                    "name": "Gratitude",
                    "trader": "Ragman",
                    "map": "Woods",
                    "state": "active"
                },
                {
                    "id": "5d25b6be86f77444001e1b89",
                    "name": "The Survivalist Path - Thrifty",
                    "trader": "Jaeger",
                    "map": "Woods",
                    "state": "active"
                },
                {
                    "id": "5b4794cb86f774598100d5d4",
                    "name": "Metal Birds",
                    "trader": "Peacekeeper",
                    "map": "Woods",
                    "state": "active"
                },
                {
                    "id": "669fa38fad7f1eac2607ed46",
                    "name": "One Less Loose End",
                    "trader": "Peacekeeper",
                    "state": "active"
                },
                {
                    "id": "63a5cf262964a7488f5243ce",
                    "name": "Power of Persuasion",
                    "trader": "Prapor",
                    "state": "active"
                },
                {
                    "id": "6b13eec0a832ab56bd9466c3",
                    "name": "Rerouting…",
                    "trader": "Peacekeeper",
                    "map": "Woods",
                    "state": "active",
                    "objectives": ["Obtain the UNTAR mobile unit intelligence on Woods"]
                },
                {
                    "id": "59675d6c86f7740a842fc482",
                    "name": "Ice Cream Cones",
                    "trader": "Prapor",
                    "map": "Woods",
                    "state": "completed"
                }
            ]
        });

        let view = maps.build_map_view("woods", &snapshot).unwrap();
        assert_eq!(view["map"]["id"], "woods");
        assert_eq!(view["map"]["image_url"], "/assets/maps/woods-topdown.svg");

        let pins = view["pins"].as_array().unwrap();
        // Thrifty (2 bunkers) + Metal Birds (2 plocs) + One Less Loose End (1) + Gratitude (1 grouped) = 6 pins
        assert_eq!(pins.len(), 6);
        for (i, p) in pins.iter().enumerate() {
            assert_eq!(p["legend_number"], i + 1);
            let x = p["x"].as_f64().unwrap();
            let y = p["y"].as_f64().unwrap();
            assert!((0.0..=1.0).contains(&x), "pin x out of range: {x}");
            assert!((0.0..=1.0).contains(&y), "pin y out of range: {y}");
        }

        // Gratitude groups both sawmill-dock objectives into a single pin
        let grat: Vec<_> = pins.iter().filter(|p| p["quest_name"] == "Gratitude").collect();
        assert_eq!(grat.len(), 1);
        assert_eq!(grat[0]["objectives"].as_array().unwrap().len(), 2);

        // One Less Loose End is flagged multi_map
        let olle = pins.iter().find(|p| p["quest_name"] == "One Less Loose End").unwrap();
        assert_eq!(olle["multi_map"], true);

        // Unpinned contains Power of Persuasion (empty zones) and Season 2 Rerouting (missing from tarkov.dev)
        let unpinned = view["unpinned"].as_array().unwrap();
        assert_eq!(unpinned.len(), 2);
        let unpinned_names: Vec<_> = unpinned
            .iter()
            .map(|u| u["quest_name"].as_str().unwrap())
            .collect();
        assert!(unpinned_names.contains(&"Power of Persuasion"));
        assert!(unpinned_names.contains(&"Rerouting…"));
        assert!(unpinned.iter().all(|u| u["reason"] == "no_zone_data"));

        // Extracts preserve faction + data-backed conditions and stay in [0..1]
        let extracts = view["extracts"].as_array().unwrap();
        assert_eq!(extracts.len(), 7);
        for e in extracts {
            let x = e["x"].as_f64().unwrap();
            let y = e["y"].as_f64().unwrap();
            assert!((0.0..=1.0).contains(&x));
            assert!((0.0..=1.0).contains(&y));
        }
        let bridge = extracts
            .iter()
            .find(|e| e["name"] == "Friendship Bridge (Co-Op)")
            .unwrap();
        assert_eq!(bridge["faction"], "shared");
        assert!(bridge["conditions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c == "Co-op"));
        let mine = extracts
            .iter()
            .find(|e| e["name"] == "Railway Bridge to Tarkov")
            .unwrap();
        assert!(mine["conditions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c.as_str().unwrap_or("").contains("Minefield map")));

        let md = &view["metadata"];
        assert_eq!(md["active_quest_count"], 6);
        assert_eq!(md["pinned_quest_count"], 4);
        assert_eq!(md["pin_count"], 6);
        assert_eq!(md["unpinned_quest_count"], 2);
        assert_eq!(md["extract_count"], 7);

        let list = maps.list_maps(&snapshot);
        assert_eq!(list["default_map"], "woods");
        assert_eq!(list["maps"][0]["pinned_count"], 6);
        assert_eq!(list["maps"][0]["unpinned_count"], 2);
    }

    #[test]
    fn maps_meta_picks_up_new_positions_from_disk_with_no_code_change() {
        let dir = TestDir::new("maps-disk");
        let mut val: serde_json::Value =
            serde_json::from_slice(&std::fs::read("tests/fixtures/woods_map_fixture.json").unwrap())
                .unwrap();
        val["maps"]["woods"]["tasks"]["6b13eec0a832ab56bd9466c3"] = serde_json::json!({
            "name": "Rerouting…",
            "trader": "Peacekeeper",
            "primary_map": true,
            "objectives": [{
                "id": "rerouting-obj-1",
                "type": "findQuestItem",
                "text": "Obtain the UNTAR mobile unit intelligence on Woods",
                "positions": [{ "zone_id": "untar_suv", "x": 0.30, "y": 0.25 }]
            }]
        });
        std::fs::write(
            dir.0.join("maps-meta.json"),
            serde_json::to_vec(&val).unwrap(),
        )
        .unwrap();

        let maps = MapsMeta::load(&dir.0);
        let snapshot = serde_json::json!({
            "quests": [{
                "id": "6b13eec0a832ab56bd9466c3",
                "name": "Rerouting…",
                "trader": "Peacekeeper",
                "map": "Woods",
                "state": "active"
            }]
        });
        let view = maps.build_map_view("woods", &snapshot).unwrap();
        assert_eq!(view["pins"].as_array().unwrap().len(), 1);
        assert_eq!(view["unpinned"].as_array().unwrap().len(), 0);
        assert_eq!(view["pins"][0]["quest_name"], "Rerouting…");
    }

    #[test]
    fn maps_meta_v229_multimap_quest_appears_on_secondary_map() {
        // Regression (Track E divergence): The Tarkov Shooter - Part 1
        // has no primary map and is absent from Ground Zero's tasks
        // dataset, but its snapshot `maps` list includes Ground Zero.
        // The map view must include it (as an unpinned entry — it has
        // no zone data there), matching the client's runnable
        // population for the map.
        let maps = MapsMeta::load(Path::new("__nonexistent_dir_for_fallback__"));
        let snapshot = serde_json::json!({
            "quests": [{
                "id": "5bc4776586f774512d07cf05",
                "key": "5bc4776586f774512d07cf05",
                "name": "The Tarkov Shooter - Part 1",
                "trader": "Jaeger",
                "maps": ["Customs", "Factory", "Ground Zero", "Woods"],
                "state": "active"
            }]
        });
        let view = maps.build_map_view("ground-zero", &snapshot).unwrap();
        let in_pins = view["pins"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["quest_name"] == "The Tarkov Shooter - Part 1");
        let unpinned = view["unpinned"].as_array().unwrap();
        let in_unpinned = unpinned
            .iter()
            .any(|u| u["quest_name"] == "The Tarkov Shooter - Part 1");
        assert!(in_pins || in_unpinned, "multi-map quest must appear on Ground Zero");
        assert!(in_unpinned, "no Ground Zero zone data — the entry is unpinned");
        let entry = unpinned
            .iter()
            .find(|u| u["quest_name"] == "The Tarkov Shooter - Part 1")
            .unwrap();
        assert_eq!(entry["multi_map"], true);
    }

    #[test]
    fn maps_meta_embedded_woods_bundle_parses_cleanly() {
        let maps = MapsMeta::load(Path::new("__nonexistent_dir_for_fallback__"));
        let view = maps
            .build_map_view("woods", &serde_json::json!({ "quests": [] }))
            .unwrap();
        assert_eq!(view["map"]["id"], "woods");
        assert!(view["extracts"].as_array().unwrap().len() >= 15);
        assert!(view["pins"].as_array().unwrap().is_empty());
        assert!(view["unpinned"].as_array().unwrap().is_empty());
    }

    #[test]
    fn maps_meta_v228_extract_classes_join_with_draft_counts() {
        // The Phase 0 draft totals (141 extracts typed — PMC 52 /
        // Scav 47 / Shared 18 / Co-op 9 / UNTAR 15 — with 64 recorded
        // requirements) are asserted against the CURATION itself
        // (season_overrides.json, which no fetcher ever writes), NOT
        // against the joined view. CI's windows job fetches live
        // upstream data before testing, and on Dec 31, 2026
        // tarkov.dev restructured its maps dataset (extracts
        // 141 -> 130, vehicle extracts renamed/removed): asserting
        // shipped totals against the view made the suite hostage to
        // upstream drift. The view assertions below are therefore
        // join-consistency checks that hold at any upstream state:
        // every view extract is validly typed, and every curation
        // entry whose (id, faction) exists in the current maps-meta
        // joins with its curated class and verbatim requirements.
        let maps = MapsMeta::load(Path::new("__nonexistent_dir_for_fallback__"));
        let mut counts: HashMap<String, usize> = HashMap::new();
        let mut total = 0usize;
        let mut req_total = 0usize;
        for cmap in maps.extract_classes.values() {
            for e in &cmap.extracts {
                *counts.entry(e.class.clone()).or_default() += 1;
                total += 1;
                req_total += e.requirements.len();
            }
        }
        assert_eq!(total, 141);
        assert_eq!(counts.get("pmc"), Some(&52));
        assert_eq!(counts.get("scav"), Some(&47));
        assert_eq!(counts.get("shared"), Some(&18));
        assert_eq!(counts.get("co-op"), Some(&9));
        assert_eq!(counts.get("untar"), Some(&15));
        assert_eq!(req_total, 64);

        for id in [
            "woods",
            "interchange",
            "customs",
            "factory",
            "ground-zero",
            "lighthouse",
            "reserve",
            "shoreline",
            "streets-of-tarkov",
        ] {
            let view = maps
                .build_map_view(id, &serde_json::json!({ "quests": [] }))
                .unwrap();
            let view_extracts = view["extracts"].as_array().unwrap();
            for e in view_extracts {
                let t = e["type"].as_str().unwrap();
                assert!(
                    matches!(t, "pmc" | "scav" | "shared" | "co-op" | "untar"),
                    "{id}: unexpected extract type {t}"
                );
            }
            if let (Some(cmap), Some(raw)) = (
                maps.extract_classes.get(id),
                maps.maps.get(id),
            ) {
                for entry in &cmap.extracts {
                    let present = raw
                        .extracts
                        .iter()
                        .any(|x| x.id == entry.id && x.faction == entry.faction);
                    if !present {
                        continue;
                    }
                    let joined = view_extracts
                        .iter()
                        .find(|e| {
                            e["id"].as_str() == Some(entry.id.as_str())
                                && e["faction"].as_str() == Some(entry.faction.as_str())
                        })
                        .unwrap_or_else(|| {
                            panic!("{id}: curated extract {} missing from view", entry.id)
                        });
                    assert_eq!(
                        joined["type"].as_str(),
                        Some(entry.class.as_str()),
                        "{id}: extract {} joined with the wrong class",
                        entry.id
                    );
                    assert_eq!(
                        joined["requirements"].as_array().unwrap().len(),
                        entry.requirements.len(),
                        "{id}: extract {} requirements did not ship verbatim",
                        entry.id
                    );
                }
            }
        }

        // Factory Gate 3 ships twice under one id: the (id, faction)
        // join must keep the pmc entry pmc and the scav entry scav.
        let factory = maps
            .build_map_view("factory", &serde_json::json!({ "quests": [] }))
            .unwrap();
        let gate3: Vec<&serde_json::Value> = factory["extracts"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["name"] == "Gate 3")
            .collect();
        assert_eq!(gate3.len(), 2);
        assert!(gate3.iter().any(|e| e["faction"] == "pmc" && e["type"] == "pmc"));
        assert!(gate3.iter().any(|e| e["faction"] == "scav" && e["type"] == "scav"));

        // UNTAR stays category-level honest: the standing requirement
        // is present and marked category-inference.
        let woods = maps
            .build_map_view("woods", &serde_json::json!({ "quests": [] }))
            .unwrap();
        let un_bridge = woods["extracts"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["name"] == "UN Bridge V-Ex")
            .unwrap();
        assert_eq!(un_bridge["type"], "untar");
        assert!(un_bridge["requirements"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["confidence"] == "category-inference"));

        // A wiki-verified requirement from the draft survives verbatim.
        let reserve = maps
            .build_map_view("reserve", &serde_json::json!({ "quests": [] }))
            .unwrap();
        let cliff = reserve["extracts"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["name"] == "Cliff Descent")
            .unwrap();
        assert!(cliff["requirements"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["detail"].as_str().unwrap().contains("Red Rebel")));
        assert!(woods["metadata"]["seasonal_rules_note"]
            .as_str()
            .unwrap()
            .contains("NOT published"));
    }

    #[test]
    fn maps_meta_v228_label_additions_append_without_moving_shipped() {
        let maps = MapsMeta::load(Path::new("__nonexistent_dir_for_fallback__"));
        let woods = maps
            .build_map_view("woods", &serde_json::json!({ "quests": [] }))
            .unwrap();
        let labels = woods["labels"].as_array().unwrap();
        let shipped = maps.maps.get("woods").unwrap().labels.len();
        assert_eq!(labels.len(), shipped + 2);
        // Shipped labels keep their exact order and positions.
        for (i, l) in maps.maps.get("woods").unwrap().labels.iter().enumerate() {
            assert_eq!(labels[i]["text"], l.text);
            assert_eq!(labels[i]["x"].as_f64().unwrap(), l.x.clamp(0.0, 1.0));
            assert_eq!(labels[i]["y"].as_f64().unwrap(), l.y.clamp(0.0, 1.0));
        }
        let added: Vec<&str> = labels[shipped..]
            .iter()
            .map(|l| l["text"].as_str().unwrap())
            .collect();
        assert_eq!(added, vec!["Shatun's Hideout", "Old House"]);
        assert!(labels[shipped..]
            .iter()
            .all(|l| l["curated"] == serde_json::json!(true)));

        let streets = maps
            .build_map_view("streets-of-tarkov", &serde_json::json!({ "quests": [] }))
            .unwrap();
        let texts: Vec<&str> = streets["labels"]
            .as_array()
            .unwrap()
            .iter()
            .map(|l| l["text"].as_str().unwrap())
            .collect();
        for want in ["MVD Academy", "Chekannaya 15", "Stylobate"] {
            assert!(texts.contains(&want), "streets missing label {want}");
        }
    }

    #[test]
    fn maps_meta_embedded_all_nine_maps_valid() {
        let maps = MapsMeta::load(Path::new("__nonexistent_dir_for_fallback__"));
        let list = maps.list_maps(&serde_json::json!({ "quests": [] }));
        assert_eq!(list["default_map"], "woods");
        let ids: Vec<&str> = list["maps"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["id"].as_str().unwrap())
            .collect();
        assert_eq!(
            ids,
            vec![
                "customs",
                "factory",
                "ground-zero",
                "interchange",
                "lighthouse",
                "reserve",
                "shoreline",
                "streets-of-tarkov",
                "woods",
            ]
        );

        for (id, min_extracts, min_labels) in [
            ("woods", 15, 10),
            ("interchange", 10, 50),
            ("customs", 20, 20),
            ("factory", 5, 15),
            ("ground-zero", 5, 10),
            ("lighthouse", 10, 15),
            ("reserve", 8, 20),
            ("shoreline", 15, 15),
            ("streets-of-tarkov", 15, 30),
        ] {
            let view = maps
                .build_map_view(id, &serde_json::json!({ "quests": [] }))
                .unwrap();
            assert_eq!(view["map"]["id"], id);
            assert_eq!(
                view["map"]["image_url"],
                format!("/assets/maps/{id}-topdown.svg")
            );
            assert_eq!(view["map"]["available"], true);
            assert!(
                Path::new(&format!("ui/assets/maps/{id}-topdown.svg")).exists(),
                "missing SVG asset for {id}"
            );
            let extracts = view["extracts"].as_array().unwrap();
            assert!(
                extracts.len() >= min_extracts,
                "{id}: expected >= {min_extracts} extracts, got {}",
                extracts.len()
            );
            for e in extracts {
                let x = e["x"].as_f64().unwrap();
                let y = e["y"].as_f64().unwrap();
                assert!(x.is_finite() && (0.0..=1.0).contains(&x), "{id} extract x out of range: {x}");
                assert!(y.is_finite() && (0.0..=1.0).contains(&y), "{id} extract y out of range: {y}");
                assert!(matches!(e["faction"].as_str(), Some("pmc" | "scav" | "shared")));
            }
            let labels = view["labels"].as_array().unwrap();
            assert!(
                labels.len() >= min_labels,
                "{id}: expected >= {min_labels} labels, got {}",
                labels.len()
            );
            for l in labels {
                let x = l["x"].as_f64().unwrap();
                let y = l["y"].as_f64().unwrap();
                assert!(x.is_finite() && (0.0..=1.0).contains(&x), "{id} label x out of range: {x}");
                assert!(y.is_finite() && (0.0..=1.0).contains(&y), "{id} label y out of range: {y}");
            }
            let transits = view["transits"].as_array().unwrap();
            assert!(!transits.is_empty(), "{id}: expected transits to be present");
            assert_eq!(
                view["metadata"]["transit_count"].as_u64().unwrap(),
                transits.len() as u64
            );
            for t in transits {
                let x = t["x"].as_f64().unwrap();
                let y = t["y"].as_f64().unwrap();
                let dest = t["destination_name"].as_str().unwrap_or("");
                let name = t["name"].as_str().unwrap_or("");
                assert!(x.is_finite() && (0.0..=1.0).contains(&x), "{id} transit x out of range: {x}");
                assert!(y.is_finite() && (0.0..=1.0).contains(&y), "{id} transit y out of range: {y}");
                assert!(!dest.is_empty(), "{id} transit missing destination_name");
                assert!(!name.contains('_'), "{id} transit leaked raw internal name: {name}");
            }
        }

        // Guard against tarkov.dev broadcasting ZB-013 Power Switch onto every Customs extract.
        let customs = maps
            .build_map_view("customs", &serde_json::json!({ "quests": [] }))
            .unwrap();
        let exts = customs["extracts"].as_array().unwrap();
        let zb13 = exts.iter().find(|e| e["name"] == "ZB-1013").unwrap();
        assert!(zb13["conditions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c == "Switch required"));
        let crossroads = exts.iter().find(|e| e["name"] == "Crossroads").unwrap();
        assert!(crossroads["conditions"].as_array().unwrap().is_empty());

        // Ensure real embedded metadata populates `possible` and `count` cleanly.
        let gz = maps.maps.get("ground-zero").unwrap();
        let mole = gz
            .tasks
            .values()
            .find(|t| t.name == "Saving the Mole")
            .expect("Saving the Mole should exist on ground-zero");
        let hd_obj = mole
            .objectives
            .iter()
            .find(|o| o.text.contains("hard drive"))
            .expect("Saving the Mole hard drive objective");
        assert_eq!(hd_obj.location_kind, "possible");
        assert_eq!(hd_obj.count, Some(1));
        assert!(hd_obj.positions.iter().all(|p| p.possible));
    }

    #[test]
    fn maps_meta_possible_locations_and_objective_counts() {
        let raw = serde_json::json!({
            "version": 1,
            "maps": {
                "shoreline": {
                    "id": "shoreline",
                    "name": "Shoreline",
                    "available": true,
                    "tasks": {
                        "q_pos": {
                            "name": "Possible Test",
                            "trader": "Therapist",
                            "primary_map": true,
                            "objectives": [
                                {
                                    "id": "obj_exact",
                                    "type": "plantItem",
                                    "text": "Stash 3 items",
                                    "count": 3,
                                    "location_kind": "exact",
                                    "positions": [
                                        { "zone_id": "z1", "x": 0.2, "y": 0.3, "possible": false },
                                        { "zone_id": "z2", "x": 0.4, "y": 0.5, "possible": false }
                                    ]
                                },
                                {
                                    "id": "obj_possible",
                                    "type": "findQuestItem",
                                    "text": "Find 1 case",
                                    "count": 1,
                                    "location_kind": "possible",
                                    "positions": [
                                        { "zone_id": "", "x": 0.4, "y": 0.5, "possible": true },
                                        { "zone_id": "", "x": 0.8, "y": 0.7, "possible": true }
                                    ]
                                }
                            ]
                        }
                    }
                }
            }
        });
        let maps = MapsMeta::parse_json(&serde_json::to_vec(&raw).unwrap()).unwrap();
        let snap = serde_json::json!({
            "quests": [{
                "id": "q_pos",
                "name": "Possible Test",
                "trader": "Therapist",
                "map": "Shoreline",
                "state": "active"
            }]
        });
        let mv = maps.build_map_view("shoreline", &snap).unwrap();
        let pins = mv["pins"].as_array().unwrap();
        assert_eq!(pins.len(), 3);
        // All 3 pins union into 1 legend group because obj_exact & obj_possible share (0.4, 0.5).
        assert_eq!(mv["metadata"]["legend_entry_count"], 1);

        let p_exact = pins.iter().find(|p| p["zone_id"] == "z1").unwrap();
        assert_eq!(p_exact["possible"], false);
        assert_eq!(p_exact["has_possible"], false);
        assert_eq!(p_exact["location_kind"], "exact");
        let oe = &p_exact["objectives"][0];
        assert_eq!(oe["count"], 3);
        assert_eq!(oe["location_kind"], "exact");
        assert_eq!(oe["exact_count"], 2);
        assert_eq!(oe["possible_count"], 0);
        assert_eq!(oe["map_positions"], 2);

        let p_mixed = pins.iter().find(|p| p["zone_id"] == "z2").unwrap();
        assert_eq!(p_mixed["possible"], false, "mixed pin must not be marked possible=true");
        assert_eq!(p_mixed["has_possible"], true);
        assert_eq!(p_mixed["location_kind"], "mixed");
        assert_eq!(p_mixed["objectives"].as_array().unwrap().len(), 2);

        let p_poss = pins
            .iter()
            .find(|p| p["x"].as_f64().unwrap() == 0.8)
            .unwrap();
        assert_eq!(p_poss["possible"], true);
        assert_eq!(p_poss["has_possible"], true);
        assert_eq!(p_poss["location_kind"], "possible");
        let op = &p_poss["objectives"][0];
        assert_eq!(op["count"], 1);
        assert_eq!(op["location_kind"], "possible");
        assert_eq!(op["exact_count"], 0);
        assert_eq!(op["possible_count"], 2);
        assert_eq!(op["map_positions"], 2);
    }

    #[test]
    fn maps_meta_multizone_objectives_group_under_one_legend_entry() {
        let raw = std::fs::read("tests/fixtures/multizone_map_fixture.json").unwrap();
        let maps = MapsMeta::parse_json(&raw).unwrap();

        // 1. Real tarkov.dev Shoreline fixture: Health Care Privacy - Part 1
        //    (4 separate ambulance objectives, each deduplicated from 2 identical tarkov.dev rows).
        let sl_snap = serde_json::json!({
            "quests": [{
                "id": "5a68661a86f774500f48afb0",
                "name": "Health Care Privacy - Part 1",
                "trader": "Therapist",
                "map": "Shoreline",
                "state": "active"
            }]
        });
        let sl_view = maps.build_map_view("shoreline", &sl_snap).unwrap();
        let sl_pins = sl_view["pins"].as_array().unwrap();
        assert_eq!(sl_pins.len(), 4, "all 4 ambulance zones must get pins on Shoreline");
        assert_eq!(sl_view["metadata"]["pin_count"], 4);
        assert_eq!(sl_view["metadata"]["legend_entry_count"], 4);
        let sl_zids: HashSet<&str> = sl_pins
            .iter()
            .map(|p| p["zone_id"].as_str().unwrap())
            .collect();
        assert_eq!(
            sl_zids,
            HashSet::from([
                "ter_013_area_1",
                "ter_013_area_2",
                "ter_013_area_3",
                "ter_013_area_4",
            ])
        );

        // 2. Real tarkov.dev Customs fixture: Oil Run (1 objective, 4 distinct zones fuel1..4)
        //    and Work Smarter (1 objective, 3 positions for exit777).
        let cu_snap = serde_json::json!({
            "quests": [
                {
                    "id": "59c124d686f774189b3c843f",
                    "name": "Oil Run",
                    "trader": "Prapor",
                    "map": "Customs",
                    "state": "active"
                },
                {
                    "id": "675c1cf4a757ddd00404f0a3",
                    "name": "Work Smarter",
                    "trader": "Jaeger",
                    "map": "Customs",
                    "state": "active"
                }
            ]
        });
        let cu_view = maps.build_map_view("customs", &cu_snap).unwrap();
        let cu_pins = cu_view["pins"].as_array().unwrap();
        assert_eq!(cu_pins.len(), 7, "Oil Run (4) + Work Smarter (3) = 7 zone pins");
        assert_eq!(cu_view["metadata"]["pin_count"], 7);
        assert_eq!(cu_view["metadata"]["legend_entry_count"], 2);
        assert_eq!(cu_view["metadata"]["pinned_quest_count"], 2);

        let oil: Vec<_> = cu_pins
            .iter()
            .filter(|p| p["quest_name"] == "Oil Run")
            .collect();
        assert_eq!(oil.len(), 4);
        let oil_num = oil[0]["legend_number"].as_u64().unwrap();
        let oil_gk = oil[0]["group_key"].as_str().unwrap().to_string();
        for (idx, p) in oil.iter().enumerate() {
            assert_eq!(p["legend_number"], oil_num, "Oil Run zones must repeat one legend_number");
            assert_eq!(p["group_key"], oil_gk);
            assert_eq!(p["zone_index"], (idx + 1) as u64);
            assert_eq!(p["zone_count"], 4);
        }
        let oil_zids: HashSet<&str> = oil.iter().map(|p| p["zone_id"].as_str().unwrap()).collect();
        assert_eq!(oil_zids, HashSet::from(["fuel1", "fuel2", "fuel3", "fuel4"]));

        let ws: Vec<_> = cu_pins
            .iter()
            .filter(|p| p["quest_name"] == "Work Smarter")
            .collect();
        assert_eq!(ws.len(), 3);
        let ws_num = ws[0]["legend_number"].as_u64().unwrap();
        assert_ne!(ws_num, oil_num);
        assert!(ws.iter().all(|p| p["legend_number"] == ws_num && p["zone_count"] == 3));

        // 3. list_maps exposes legend_entry_count alongside pinned_count.
        let list = maps.list_maps(&cu_snap);
        let cu_entry = list["maps"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["id"] == "customs")
            .unwrap();
        assert_eq!(cu_entry["pinned_count"], 7);
        assert_eq!(cu_entry["legend_entry_count"], 2);

        // 4. Synthetic mixed check: one multi-zone objective sharing a zone with a second objective
        //    must union into a single legend group while keeping one pin per zone.
        let mixed_raw = serde_json::json!({
            "version": 1,
            "maps": {
                "shoreline": {
                    "id": "shoreline",
                    "name": "Shoreline",
                    "available": true,
                    "tasks": {
                        "q_mixed": {
                            "name": "Mixed Zones",
                            "trader": "Therapist",
                            "primary_map": true,
                            "objectives": [
                                {
                                    "id": "obj_a",
                                    "type": "mark",
                                    "text": "Mark both ambulances",
                                    "positions": [
                                        { "zone_id": "amb_1", "x": 0.2, "y": 0.3 },
                                        { "zone_id": "amb_2", "x": 0.8, "y": 0.7 }
                                    ]
                                },
                                {
                                    "id": "obj_b",
                                    "type": "visit",
                                    "text": "Inspect ambulance 2",
                                    "positions": [
                                        { "zone_id": "amb_2", "x": 0.8, "y": 0.7 }
                                    ]
                                }
                            ]
                        }
                    }
                }
            }
        });
        let mixed = MapsMeta::parse_json(&serde_json::to_vec(&mixed_raw).unwrap()).unwrap();
        let mv = mixed
            .build_map_view(
                "shoreline",
                &serde_json::json!({
                    "quests": [{ "id": "q_mixed", "name": "Mixed Zones", "trader": "Therapist", "map": "Shoreline", "state": "active" }]
                }),
            )
            .unwrap();
        assert_eq!(mv["metadata"]["pin_count"], 2);
        assert_eq!(mv["metadata"]["legend_entry_count"], 1);
        assert_eq!(mv["pins"][0]["legend_number"], 1);
        assert_eq!(mv["pins"][1]["legend_number"], 1);
        assert_eq!(mv["pins"][1]["objectives"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn phase2_cluster_headers_and_off_map_steps_on_real_maps_meta() {
        let maps = MapsMeta::load(Path::new("__nonexistent_dir_for_fallback__"));
        let ehkt_steps = serde_json::json!([
            {
                "index": 0,
                "type": "visit",
                "text": "Locate a good tripwire installation spot in the breach room on Factory",
                "maps": ["Factory"],
                "count": 1,
                "optional": false,
                "off_map": false,
                "map_tag": null
            },
            {
                "index": 1,
                "type": "visit",
                "text": "Locate a good tripwire installation spot at the three-story dorm stairs on Customs",
                "maps": ["Customs"],
                "count": 1,
                "optional": false,
                "off_map": true,
                "map_tag": "Customs"
            }
        ]);
        let snap = serde_json::json!({
            "quests": [
                {
                    "id": "66b38e144f2ab7cc530c3fe7",
                    "key": "every-hunter-knows-this",
                    "name": "Every Hunter Knows This",
                    "trader": "Jaeger",
                    "maps": ["Factory", "Customs"],
                    "state": "active",
                    "leverage": 10.0,
                    "steps": ehkt_steps
                },
                {
                    "id": "59c124d686f774189b3c843f",
                    "key": "operation-aquarius",
                    "name": "Operation Aquarius - Part 1",
                    "trader": "Therapist",
                    "map": "Customs",
                    "state": "active",
                    "leverage": 8.0
                }
            ]
        });

        let factory = maps.build_map_view("factory", &snap).unwrap();
        let f_steps = factory["quest_steps"]["66b38e144f2ab7cc530c3fe7"].as_array().unwrap();
        assert_eq!(f_steps.len(), 2);
        assert_eq!(f_steps[0]["off_map"], false);
        assert_eq!(f_steps[1]["off_map"], true);
        assert_eq!(f_steps[1]["map_tag"], "Customs");

        let customs = maps.build_map_view("customs", &snap).unwrap();
        let c_steps = customs["quest_steps"]["66b38e144f2ab7cc530c3fe7"].as_array().unwrap();
        assert_eq!(c_steps.len(), 2);
        assert_eq!(c_steps[0]["off_map"], true);
        assert_eq!(c_steps[0]["map_tag"], "Factory");
        assert_eq!(c_steps[1]["off_map"], false);

        // Every label emits `name` == `text` (fixes the UI's lb.name lookup).
        for lbl in customs["labels"].as_array().unwrap() {
            assert_eq!(lbl["name"], lbl["text"]);
        }

        // Data Fix A: unrelated active quests are excluded from `quest_steps`.
        let customs_qids = customs["quest_steps"].as_object().unwrap();
        assert!(customs_qids.contains_key("66b38e144f2ab7cc530c3fe7"));
        let factory_qids = factory["quest_steps"].as_object().unwrap();
        assert!(factory_qids.contains_key("66b38e144f2ab7cc530c3fe7"));
        assert!(!factory_qids.contains_key("59c124d686f774189b3c843f"));

        // Clusters carry real sourced POI callout names, never generic "N quests here",
        // and every cluster id is unique.
        let clusters = customs["clusters"].as_array().unwrap();
        assert!(!clusters.is_empty());
        let mut seen_ids = std::collections::HashSet::new();
        for cl in clusters {
            let cid = cl["id"].as_str().unwrap();
            assert!(seen_ids.insert(cid), "duplicate cluster id: {}", cid);
            let name = cl["name"].as_str().expect("cluster name sourced from labels");
            assert!(!name.is_empty());
            assert!(!name.contains("quests here"));
            assert!(matches!(
                cl["label_source"].as_str(),
                Some("maps-meta" | "season_overrides")
            ));
        }
    }
}
