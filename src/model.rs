//! Shared contract between collectors (src/collect/) and the UI (src/ui.rs).
//! DO NOT change field names without updating both sides.
use chrono::{DateTime, Local};
use serde::Serialize;

/// One quota window (e.g. "5h", "semana", "mes", "día").
#[derive(Clone, Debug, Serialize)]
pub struct Window {
    pub label: String,
    /// 0..=100, percentage USED in this window.
    pub used_pct: f64,
    pub resets_at: Option<DateTime<Local>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window_minutes: Option<i64>,
}

/// A real measured value: "Tokens 7d" -> "2.9M", "Coste 7d" -> "$0.89", "Créditos" -> "37/200".
#[derive(Clone, Debug, Serialize)]
pub struct Metric {
    pub label: String,
    pub value: String,
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq, PartialOrd, Ord)]
pub enum Health {
    Ok,
    Warn,
    Crit,
    Cooldown,
    Error,
}

#[derive(Clone, Debug, Serialize)]
pub struct Agent {
    pub id: String, // Collector id such as "claude", "agy", "copilot", "codex" or "router".
    pub name: String, // shown in UI
    pub kind: String, // "suscripción", "gratis", "estudiante", "local"
    pub windows: Vec<Window>,
    pub metrics: Vec<Metric>,
    /// Per-day usage for the last 7 days (oldest first) in the agent's natural unit, for sparklines.
    pub daily: Vec<u64>,
    pub daily_unit: String, // "tokens", "msgs", "trabajos", "créditos"
    pub health: Health,
    /// Short human note. If the source failed, the REAL reason + fix, e.g. "sin sesión: ejecuta `copilot login`".
    pub note: String,
    pub source: String, // Configured source displayed in the detail view.
    pub updated_at: DateTime<Local>,
}

pub trait Collector: Send + Sync {
    fn id(&self) -> &'static str;
    /// Return None when the tool is not installed at all (row hidden).
    fn collect(&self, config: &crate::config::Config) -> Option<Agent>;
}
