//! Memory system - persistent storage for agent state

use crate::error::{CoreResult, MemoryError};
use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sled::{Db, Tree};
use std::path::Path;
use std::sync::Arc;
use uuid::Uuid;

/// Memory configuration
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct MemoryConfig {
    pub path: String,
    pub max_entries: Option<usize>,
    pub ttl_days: Option<u64>,
}

impl Default for MemoryConfig {
    fn default() -> Self {
        Self {
            path: "./.nemotron/memory".to_string(),
            max_entries: Some(10000),
            ttl_days: Some(30),
        }
    }
}

/// Memory entry types
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", content = "data")]
pub enum MemoryEntry {
    Fact {
        key: String,
        value: String,
        confidence: f32,
        source: String,
    },
    Conversation {
        role: String,
        content: String,
        metadata: Option<serde_json::Value>,
    },
    Task {
        id: String,
        description: String,
        status: String,
        result: Option<serde_json::Value>,
    },
    Skill {
        name: String,
        description: String,
        code: String,
        language: String,
    },
    Observation {
        timestamp: DateTime<Utc>,
        sensor: String,
        data: serde_json::Value,
    },
}

fn encode_entry(entry: &MemoryEntry) -> CoreResult<Vec<u8>> {
    // JSON (rather than bincode) supports the internally tagged enum shape used
    // by `MemoryEntry`, so entries written here can be read back consistently.
    let bytes = serde_json::to_vec(entry).map_err(|e| MemoryError::Serialization(e.to_string()))?;
    Ok(bytes)
}

fn decode_entry(bytes: &[u8]) -> CoreResult<MemoryEntry> {
    let entry =
        serde_json::from_slice(bytes).map_err(|e| MemoryError::Serialization(e.to_string()))?;
    Ok(entry)
}

/// Memory store using sled
pub struct Memory {
    db: Arc<Db>,
    facts: Tree,
    conversations: Tree,
    tasks: Tree,
    skills: Tree,
    observations: Tree,
    config: MemoryConfig,
}

impl Memory {
    /// Effective memory configuration.
    pub fn config(&self) -> &MemoryConfig {
        &self.config
    }

    pub fn new(config: MemoryConfig) -> CoreResult<Self> {
        let path = crate::config::expand_tilde(&config.path);
        std::fs::create_dir_all(&path).map_err(|e| MemoryError::Storage(e.to_string()))?;

        let db = Arc::new(
            sled::Config::new()
                .path(&path)
                .open()
                .map_err(|e| MemoryError::Storage(e.to_string()))?,
        );

        let facts = db
            .open_tree("facts")
            .map_err(|e| MemoryError::Storage(e.to_string()))?;
        let conversations = db
            .open_tree("conversations")
            .map_err(|e| MemoryError::Storage(e.to_string()))?;
        let tasks = db
            .open_tree("tasks")
            .map_err(|e| MemoryError::Storage(e.to_string()))?;
        let skills = db
            .open_tree("skills")
            .map_err(|e| MemoryError::Storage(e.to_string()))?;
        let observations = db
            .open_tree("observations")
            .map_err(|e| MemoryError::Storage(e.to_string()))?;

        Ok(Self {
            db,
            facts,
            conversations,
            tasks,
            skills,
            observations,
            config,
        })
    }

    pub fn open(path: &Path) -> CoreResult<Self> {
        Self::new(MemoryConfig {
            path: path.to_string_lossy().to_string(),
            ..Default::default()
        })
    }

    // Facts
    pub fn store_fact(
        &self,
        key: &str,
        value: &str,
        confidence: f32,
        source: &str,
    ) -> CoreResult<()> {
        let entry = MemoryEntry::Fact {
            key: key.to_string(),
            value: value.to_string(),
            confidence,
            source: source.to_string(),
        };
        let bytes = encode_entry(&entry)?;
        self.facts
            .insert(key, bytes)
            .map_err(|e| MemoryError::Storage(e.to_string()))?;
        Ok(())
    }

    pub fn get_fact(&self, key: &str) -> CoreResult<Option<MemoryEntry>> {
        let bytes = self
            .facts
            .get(key)
            .map_err(|e| MemoryError::Storage(e.to_string()))?;
        bytes.map(|b| decode_entry(&b)).transpose()
    }

    pub fn list_facts(&self) -> CoreResult<Vec<MemoryEntry>> {
        let mut result = Vec::new();
        for r in self.facts.iter() {
            let (_, v) = r.map_err(|e| MemoryError::Storage(e.to_string()))?;
            let entry = decode_entry(&v)?;
            result.push(entry);
        }
        Ok(result)
    }

    // Conversations
    pub fn add_conversation(
        &self,
        role: &str,
        content: &str,
        metadata: Option<serde_json::Value>,
    ) -> CoreResult<()> {
        let id = Uuid::now_v7().to_string();
        let entry = MemoryEntry::Conversation {
            role: role.to_string(),
            content: content.to_string(),
            metadata,
        };
        let bytes = encode_entry(&entry)?;
        self.conversations
            .insert(id, bytes)
            .map_err(|e| MemoryError::Storage(e.to_string()))?;
        Ok(())
    }

    pub fn get_recent_conversations(&self, limit: usize) -> CoreResult<Vec<MemoryEntry>> {
        let mut result = Vec::new();
        for r in self.conversations.iter().rev().take(limit) {
            let (_, v) = r.map_err(|e| MemoryError::Storage(e.to_string()))?;
            let entry = decode_entry(&v)?;
            result.push(entry);
        }
        Ok(result)
    }

    // Tasks
    pub fn store_task(&self, task: MemoryEntry) -> CoreResult<()> {
        if let MemoryEntry::Task { id, .. } = &task {
            let key = id.clone();
            let bytes = encode_entry(&task)?;
            self.tasks
                .insert(key, bytes)
                .map_err(|e| MemoryError::Storage(e.to_string()))?;
        }
        Ok(())
    }

    pub fn get_task(&self, id: &str) -> CoreResult<Option<MemoryEntry>> {
        let bytes = self
            .tasks
            .get(id)
            .map_err(|e| MemoryError::Storage(e.to_string()))?;
        bytes.map(|b| decode_entry(&b)).transpose()
    }

    // Skills
    pub fn store_skill(
        &self,
        name: &str,
        description: &str,
        code: &str,
        language: &str,
    ) -> CoreResult<()> {
        let entry = MemoryEntry::Skill {
            name: name.to_string(),
            description: description.to_string(),
            code: code.to_string(),
            language: language.to_string(),
        };
        let bytes = encode_entry(&entry)?;
        self.skills
            .insert(name, bytes)
            .map_err(|e| MemoryError::Storage(e.to_string()))?;
        Ok(())
    }

    pub fn get_skill(&self, name: &str) -> CoreResult<Option<MemoryEntry>> {
        let bytes = self
            .skills
            .get(name)
            .map_err(|e| MemoryError::Storage(e.to_string()))?;
        bytes.map(|b| decode_entry(&b)).transpose()
    }

    pub fn list_skills(&self) -> CoreResult<Vec<MemoryEntry>> {
        let mut result = Vec::new();
        for r in self.skills.iter() {
            let (_, v) = r.map_err(|e| MemoryError::Storage(e.to_string()))?;
            let entry = decode_entry(&v)?;
            result.push(entry);
        }
        Ok(result)
    }

    // Observations
    pub fn add_observation(&self, sensor: &str, data: serde_json::Value) -> CoreResult<()> {
        let entry = MemoryEntry::Observation {
            timestamp: Utc::now(),
            sensor: sensor.to_string(),
            data,
        };
        let id = Uuid::now_v7().to_string();
        let bytes = encode_entry(&entry)?;
        self.observations
            .insert(id, bytes)
            .map_err(|e| MemoryError::Storage(e.to_string()))?;
        Ok(())
    }

    pub fn get_recent_observations(
        &self,
        sensor: &str,
        limit: usize,
    ) -> CoreResult<Vec<MemoryEntry>> {
        let mut result = Vec::new();
        for r in self.observations.iter().rev() {
            if let Ok((_, v)) = r
                && let Ok(entry) = decode_entry(&v)
                && let MemoryEntry::Observation { sensor: s, .. } = &entry
                && s == sensor
            {
                result.push(entry);
                if result.len() >= limit {
                    break;
                }
            }
        }
        Ok(result)
    }

    pub fn flush(&self) -> CoreResult<()> {
        self.db
            .flush()
            .map_err(|e| MemoryError::Storage(e.to_string()))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unique_path() -> std::path::PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "nemotron-memory-test-{}-{nanos}",
            std::process::id()
        ))
    }

    #[test]
    fn entries_roundtrip_and_persist() {
        let path = unique_path();
        let config = MemoryConfig {
            path: path.to_string_lossy().to_string(),
            ..Default::default()
        };

        {
            let memory = Memory::new(config.clone()).expect("open memory");
            memory
                .store_fact("answer", "42", 0.9, "test")
                .expect("store fact");
            memory
                .add_conversation("user", "hello", None)
                .expect("store conversation");
            memory
                .store_task(MemoryEntry::Task {
                    id: "task-1".to_string(),
                    description: "test task".to_string(),
                    status: "completed".to_string(),
                    result: None,
                })
                .expect("store task");
            memory
                .store_skill("skill-1", "description", "code", "rust")
                .expect("store skill");
            memory
                .add_observation("accelerometer", serde_json::json!({"x": 1}))
                .expect("store observation");
            memory.flush().expect("flush");
        }

        let memory = Memory::new(config).expect("reopen memory");
        match memory.get_fact("answer").expect("get fact") {
            Some(MemoryEntry::Fact { value, .. }) => assert_eq!(value, "42"),
            other => panic!("unexpected fact entry: {other:?}"),
        }
        assert_eq!(memory.list_facts().expect("list facts").len(), 1);
        assert!(matches!(
            memory
                .get_recent_conversations(1)
                .expect("conversations")
                .as_slice(),
            [MemoryEntry::Conversation { .. }]
        ));
        assert!(matches!(
            memory.get_task("task-1").expect("get task"),
            Some(MemoryEntry::Task { .. })
        ));
        assert!(matches!(
            memory.get_skill("skill-1").expect("get skill"),
            Some(MemoryEntry::Skill { .. })
        ));
        assert_eq!(
            memory
                .get_recent_observations("accelerometer", 1)
                .expect("observations")
                .len(),
            1
        );
        drop(memory);
        std::fs::remove_dir_all(&path).ok();
    }
}
