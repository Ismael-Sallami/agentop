use crate::model::Agent;
use chrono::{DateTime, Local};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HistoryRecord {
    pub id: String,
    pub ts: DateTime<Local>,
    pub used_pct: BTreeMap<String, f64>,
}

pub fn path() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".cache/agentop/history.jsonl")
}

pub fn append_snapshot(agents: &[Agent]) -> Result<(), String> {
    let path = path();
    let parent = path
        .parent()
        .ok_or_else(|| format!("ruta de historial inválida: {}", path.display()))?;
    fs::create_dir_all(parent)
        .map_err(|error| format!("no se pudo crear {}: {error}", parent.display()))?;
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|error| format!("no se pudo abrir {}: {error}", path.display()))?;
    for agent in agents {
        let record = HistoryRecord {
            id: agent.id.clone(),
            ts: agent.updated_at,
            used_pct: agent
                .windows
                .iter()
                .map(|window| (window.label.clone(), window.used_pct))
                .collect(),
        };
        serde_json::to_writer(&mut file, &record)
            .map_err(|error| format!("no se pudo serializar el historial: {error}"))?;
        file.write_all(b"\n")
            .map_err(|error| format!("no se pudo escribir {}: {error}", path.display()))?;
    }
    Ok(())
}

pub fn read_agent(id: &str) -> Result<Vec<HistoryRecord>, String> {
    let path = path();
    let file = match fs::File::open(&path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(format!("no se pudo leer {}: {error}", path.display())),
    };
    let mut records = Vec::new();
    for (index, line) in BufReader::new(file).lines().enumerate() {
        let line = line.map_err(|error| format!("no se pudo leer {}: {error}", path.display()))?;
        let record: HistoryRecord = serde_json::from_str(&line)
            .map_err(|error| format!("historial inválido en línea {}: {error}", index + 1))?;
        if record.id == id {
            records.push(record);
        }
    }
    Ok(records)
}

pub fn primary_window_history(records: &[HistoryRecord], label: &str) -> Vec<(f64, f64)> {
    records
        .iter()
        .filter_map(|record| {
            record
                .used_pct
                .get(label)
                .map(|used| (record.ts.timestamp() as f64, *used))
        })
        .collect()
}
