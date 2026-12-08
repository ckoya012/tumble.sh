//! Durable HN job identities and source-cache keys.
use crate::Error;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tumble_ingestion_state::{JobKind, NewJob};
#[derive(Serialize, Deserialize, Clone)]
#[serde(tag = "role", rename_all = "snake_case", deny_unknown_fields)]
pub enum HnFetchTask {
    Root {
        thread_id: u64,
        generation: String,
    },
    Comment {
        thread_id: u64,
        generation: String,
        item_id: u64,
        parent_id: u64,
    },
}
impl HnFetchTask {
    pub fn root(&self) -> u64 {
        match self {
            Self::Root { thread_id, .. } | Self::Comment { thread_id, .. } => *thread_id,
        }
    }
    pub fn generation(&self) -> &str {
        match self {
            Self::Root { generation, .. } | Self::Comment { generation, .. } => generation,
        }
    }
    pub(super) fn item(&self) -> u64 {
        match self {
            Self::Root { thread_id, .. } => *thread_id,
            Self::Comment { item_id, .. } => *item_id,
        }
    }
    pub(super) fn job(&self) -> Result<NewJob, Error> {
        Ok(NewJob {
            document_key: self.root().to_string(),
            kind: JobKind::Fetch,
            work_key: match self {
                Self::Root {
                    thread_id,
                    generation,
                } => format!("hn:{generation}:root:{thread_id}"),
                Self::Comment {
                    generation,
                    item_id,
                    ..
                } => comment_work_key(generation, *item_id),
            },
            payload: serde_json::to_value(self)?,
        })
    }
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HnConstructTask {
    pub thread_id: u64,
    pub generation: String,
}
pub fn node_key(root: u64, generation: &str, item: u64) -> String {
    format!("hn_node:{root}:{generation}:{item}")
}
/// Fetch job work key of one comment in one generation; pruning deletes these exact keys.
pub fn comment_work_key(generation: &str, item: u64) -> String {
    format!("hn:{generation}:comment:{item}")
}
pub fn root_key(root: u64) -> String {
    format!("hn_root:{root}")
}
pub(super) fn generation(value: &Value) -> String {
    hex::encode(Sha256::digest(value.to_string().as_bytes()))
}
