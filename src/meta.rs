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

#[derive(Deserialize, Clone, Default)]
pub struct QuestMeta {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub trader: Option<String>,
    #[serde(default)]
    pub map: Option<String>,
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
    #[serde(default)]
    pub fir_items: Vec<FirItem>,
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

#[derive(Deserialize, Clone, Default)]
pub struct CraftMeta {
    #[serde(default)]
    pub station: Option<String>,
    #[serde(default)]
    pub level: Option<i64>,
    pub product: String,
    #[serde(default)]
    pub product_name: Option<String>,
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
    #[serde(default)]
    items: HashMap<String, String>,
    #[serde(default)]
    item_icons: HashMap<String, String>,
    #[serde(default)]
    crafts: Vec<CraftMeta>,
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
}

#[derive(Deserialize, Default)]
struct OverridesFile {
    #[serde(default)]
    daily_templates: Vec<String>,
    #[serde(default)]
    quests: HashMap<String, QuestMeta>,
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
    user_overrides: HashMap<String, QuestMeta>,
    rejections: Vec<QuestRejection>,
    slug_to_id: HashMap<String, String>,
    items: HashMap<String, String>,
    item_icons: HashMap<String, String>,
    item_icons_by_name: HashMap<String, String>,
    crafts: Vec<CraftMeta>,
    traders: HashMap<String, String>,
    trader_levels_by_name: HashMap<String, Vec<TraderLevel>>,
    daily_templates: HashSet<String>,
    hideout_stations: Vec<HideoutStationMeta>,
    hideout_source: Option<String>,
    hideout_fallback: bool,
}

fn merge_meta_and_override(m: &QuestMeta, o: &QuestMeta) -> QuestMeta {
    QuestMeta {
        // Meta wins for name, objectives, and map.
        name: if !m.name.is_empty() { m.name.clone() } else { o.name.clone() },
        trader: m.trader.clone().or_else(|| o.trader.clone()),
        map: m.map.clone().or_else(|| o.map.clone()),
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
        fir_items: if !m.fir_items.is_empty() {
            m.fir_items.clone()
        } else {
            o.fir_items.clone()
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
        fir_items: if !u.fir_items.is_empty() {
            u.fir_items.clone()
        } else {
            base.fir_items.clone()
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
            if let Ok(f) = serde_json::from_slice::<MetaFile>(&b) {
                m.quests = f.quests;
                m.items = f.items;
                m.item_icons = f.item_icons;
                m.crafts = f.crafts;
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
                m.traders.extend(f.traders);
                m.daily_templates = f
                    .daily_templates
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
        let base = match (meta_q, ov_q) {
            (Some(mq), Some(oq)) => Some(merge_meta_and_override(mq, oq)),
            (Some(mq), None) => Some(mq.clone()),
            (None, Some(oq)) => Some(oq.clone()),
            (None, None) => None,
        };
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

    pub fn craft_for(&self, item_id: &str) -> Option<&CraftMeta> {
        self.crafts.iter().find(|c| c.product == item_id)
    }

    pub fn all_items(&self) -> impl Iterator<Item = (&String, &String)> {
        self.items.iter()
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
}
