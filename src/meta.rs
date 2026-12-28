//! tarkov-meta.json (tarkov.dev cache) + season_overrides.json (hand-maintained,
//! wins over meta). Overrides are keyed by name slug; meta quests by 24-hex id.

use serde::Deserialize;
use std::collections::HashMap;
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
    pub objectives: Vec<String>,
    #[serde(default)]
    pub fir_items: Vec<FirItem>,
    #[serde(default)]
    pub keys: Vec<String>,
    #[serde(default)]
    pub requires: Vec<String>,
    #[serde(default)]
    pub next: Option<String>,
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
    crafts: Vec<CraftMeta>,
    #[serde(default)]
    traders: HashMap<String, String>,
}

#[derive(Deserialize, Default)]
struct OverridesFile {
    #[serde(default)]
    quests: HashMap<String, QuestMeta>,
    #[serde(default)]
    traders: HashMap<String, String>,
}

#[derive(Default)]
pub struct Meta {
    quests: HashMap<String, QuestMeta>,
    overrides: HashMap<String, QuestMeta>, // by slug
    slug_to_id: HashMap<String, String>,
    items: HashMap<String, String>,
    crafts: Vec<CraftMeta>,
    traders: HashMap<String, String>,
}

impl Meta {
    pub fn load(data_dir: &Path) -> Meta {
        let mut m = Meta::default();
        if let Ok(b) = std::fs::read(data_dir.join("tarkov-meta.json")) {
            if let Ok(f) = serde_json::from_slice::<MetaFile>(&b) {
                m.quests = f.quests;
                m.items = f.items;
                m.crafts = f.crafts;
                m.traders = f.traders;
            }
        }
        if let Ok(b) = std::fs::read(data_dir.join("season_overrides.json")) {
            if let Ok(f) = serde_json::from_slice::<OverridesFile>(&b) {
                m.overrides = f.quests;
                m.traders.extend(f.traders);
            }
        }
        for (id, q) in &m.quests {
            m.slug_to_id.insert(slugify(&q.name), id.clone());
        }
        m
    }

    pub fn quest(&self, id: &str) -> Option<&QuestMeta> {
        self.quests.get(id)
    }

    pub fn quest_by_slug(&self, slug: &str) -> Option<&QuestMeta> {
        if let Some(q) = self.overrides.get(slug) {
            return Some(q);
        }
        self.slug_to_id.get(slug).and_then(|id| self.quests.get(id))
    }

    pub fn id_for_slug(&self, slug: &str) -> Option<String> {
        self.slug_to_id.get(slug).cloned()
    }

    pub fn item_name(&self, id: &str) -> Option<&str> {
        self.items.get(id).map(|s| s.as_str())
    }

    pub fn trader_name(&self, id: &str) -> Option<&str> {
        self.traders.get(id).map(|s| s.as_str())
    }

    pub fn craft_for(&self, item_id: &str) -> Option<&CraftMeta> {
        self.crafts.iter().find(|c| c.product == item_id)
    }

    pub fn all_quests(&self) -> impl Iterator<Item = (&String, &QuestMeta)> {
        self.quests.iter()
    }

    pub fn all_overrides(&self) -> impl Iterator<Item = (&String, &QuestMeta)> {
        self.overrides.iter()
    }
}
