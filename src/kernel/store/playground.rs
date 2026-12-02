//! 试验场的对话持久化：本地 JSON 文件，一个文件放全部对话。
//!
//! 网关没有对话存储接口（`/admin/conversations` 不存在），所以对话属于控制台本地数据，
//! 落在 `%APPDATA%\fag-console\conversations.json`。不伪造服务端会话。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    User,
    Assistant,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Role::User => "user",
            Role::Assistant => "assistant",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Usage {
    pub prompt: u64,
    pub completion: u64,
    pub total: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Msg {
    pub role: Role,
    pub content: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reasoning: String,
    #[serde(default)]
    pub ts_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elapsed_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<Usage>,
}

impl Msg {
    pub fn user(text: impl Into<String>) -> Self {
        Self {
            role: Role::User,
            content: text.into(),
            reasoning: String::new(),
            ts_ms: now_ms(),
            error: None,
            elapsed_ms: None,
            usage: None,
        }
    }

    pub fn assistant(text: impl Into<String>) -> Self {
        Self {
            role: Role::Assistant,
            content: text.into(),
            reasoning: String::new(),
            ts_ms: now_ms(),
            error: None,
            elapsed_ms: None,
            usage: None,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Conversation {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub provider: String,
    #[serde(default)]
    pub model: String,
    #[serde(default = "default_temp")]
    pub temperature: f32,
    #[serde(default = "default_max")]
    pub max_tokens: u32,
    #[serde(default)]
    pub system: String,
    #[serde(default)]
    pub created_ms: i64,
    #[serde(default)]
    pub updated_ms: i64,
    #[serde(default)]
    pub messages: Vec<Msg>,
}

fn default_temp() -> f32 {
    0.7
}

fn default_max() -> u32 {
    1024
}

impl Conversation {
    pub fn new() -> Self {
        let ts = now_ms();
        Self {
            id: new_id(),
            title: "新对话".to_string(),
            provider: String::new(),
            model: String::new(),
            temperature: 0.7,
            max_tokens: 1024,
            system: String::new(),
            created_ms: ts,
            updated_ms: ts,
            messages: Vec::new(),
        }
    }

    /// 首条用户消息自动成为标题（标题仍是「新对话」时）。
    pub fn maybe_title(&mut self, text: &str) {
        if self.title == "新对话" || self.title.trim().is_empty() {
            self.title = first_line(text, 28);
        }
    }

    pub fn touch(&mut self) {
        self.updated_ms = now_ms();
    }
}

impl Default for Conversation {
    fn default() -> Self {
        Self::new()
    }
}

fn first_line(text: &str, n: usize) -> String {
    let line = text.lines().next().unwrap_or("").trim();
    let line = if line.is_empty() { text.trim() } else { line };
    let mut out: String = line.chars().take(n).collect();
    if line.chars().count() > n {
        out.push('…');
    }
    if out.is_empty() {
        "新对话".to_string()
    } else {
        out
    }
}

// ── 文件 ────────────────────────────────────────────────────────────

#[derive(Serialize, Deserialize, Default)]
struct File {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    conversations: Vec<Conversation>,
}

pub fn store_path() -> PathBuf {
    if let Some(appdata) = std::env::var_os("APPDATA") {
        let dir = PathBuf::from(appdata).join("fag-console");
        if std::fs::create_dir_all(&dir).is_ok() {
            return dir.join("conversations.json");
        }
    }
    std::env::current_dir()
        .unwrap_or_else(|_| PathBuf::from("."))
        .join("fag-console-conversations.json")
}

/// 读取全部对话；文件不存在或损坏时返回空列表（不 panic）。
pub fn load(path: &Path) -> Vec<Conversation> {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(f) = serde_json::from_str::<File>(&raw) else {
        return Vec::new();
    };
    f.conversations
}

/// 原子写入：先写临时文件再 rename，避免中途失败把历史清空。
pub fn save(path: &Path, conversations: &[Conversation]) -> Result<(), String> {
    let f = File {
        version: 1,
        conversations: conversations.to_vec(),
    };
    let text = serde_json::to_string_pretty(&f).map_err(|e| e.to_string())?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, path).map_err(|e| e.to_string())
}

pub fn now_ms() -> i64 {
    chrono::Local::now().timestamp_millis()
}

static SEQ: AtomicU64 = AtomicU64::new(0);

fn new_id() -> String {
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    format!("c-{}-{}", now_ms(), n)
}
