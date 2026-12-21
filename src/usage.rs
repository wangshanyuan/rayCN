use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::config::data_dir;

/// 使用频率统计，常用的应用 / 命令排在前面
#[derive(Default, Serialize, Deserialize)]
pub struct Usage {
    counts: HashMap<String, u32>,
}

impl Usage {
    fn path() -> PathBuf {
        data_dir().join("usage.json")
    }

    pub fn load() -> Self {
        fs::read_to_string(Self::path())
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn get(&self, id: &str) -> u32 {
        self.counts.get(id).copied().unwrap_or(0)
    }

    pub fn bump(&mut self, id: &str) {
        *self.counts.entry(id.to_string()).or_insert(0) += 1;
        self.save();
    }

    fn save(&self) {
        let _ = fs::create_dir_all(data_dir());
        if let Ok(text) = serde_json::to_string(self) {
            let _ = fs::write(Self::path(), text);
        }
    }
}
