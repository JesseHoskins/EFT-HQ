//! tarkov-meta.json (tarkov.dev cache) + season_overrides.json (hand-maintained).
//! Precedence: when a quest exists in BOTH meta and season_overrides.json,
//! the meta entry wins for name/objectives/map so overrides stay safe forever.
//! Overrides may still supply note-level fields (e.g. `note`, `next`, `min_level`)
//! and fill in entries missing from meta.

use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::Path;

use crate::state::slugify;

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

#[derive(Default)]
pub struct Meta {
    quests: HashMap<String, QuestMeta>,
    overrides: HashMap<String, QuestMeta>, // by slug (or 24-hex id)
    slug_to_id: HashMap<String, String>,
    items: HashMap<String, String>,
    item_icons: HashMap<String, String>,
    item_icons_by_name: HashMap<String, String>,
    crafts: Vec<CraftMeta>,
    traders: HashMap<String, String>,
    trader_levels_by_name: HashMap<String, Vec<TraderLevel>>,
    daily_templates: HashSet<String>,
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
        if let Some(q) = self.slug_to_id.get(slug).and_then(|id| self.quests.get(id)) {
            return Some(q);
        }
        self.overrides.get(slug)
    }

    /// Resolve a quest by optional 24-hex id and key (id or slug).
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
        match (meta_q, ov_q) {
            (Some(mq), Some(oq)) => Some(merge_meta_and_override(mq, oq)),
            (Some(mq), None) => Some(mq.clone()),
            (None, Some(oq)) => Some(oq.clone()),
            (None, None) => None,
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
}
