use crate::config::Config;
use crate::model::{Agent, Collector, Health, Metric, Window};
use chrono::{DateTime, Local, TimeZone};
use serde_json::Value;
use std::fs;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::mpsc;
use std::thread;
use std::time::{Instant, UNIX_EPOCH};

mod agy;
mod claude;
mod codex;
mod copilot;
mod gemini;
mod opencode;
mod router;
pub(crate) use router::{running_jobs, RunningJob};

pub fn all(config: &Config) -> Vec<Agent> {
    let deadline = Instant::now() + std::time::Duration::from_secs(20);
    let claude_config = config.clone();
    let (claude_sender, claude_receiver) = mpsc::channel();
    drop(thread::spawn(move || {
        let _ = claude_sender.send(claude::collect_all(&claude_config));
    }));
    let collectors: Vec<Box<dyn Collector>> = vec![
        Box::new(agy::Agy),
        Box::new(copilot::Copilot),
        Box::new(opencode::OpenCode),
        Box::new(codex::Codex),
        Box::new(gemini::Gemini),
        Box::new(router::Router),
    ];
    let pending: Vec<_> = collectors
        .into_iter()
        .map(|collector| {
            let id = collector.id();
            let (sender, receiver) = mpsc::channel();
            let config = config.clone();
            drop(thread::spawn(move || {
                let _ = sender.send(collector.collect(&config));
            }));
            (id, receiver)
        })
        .collect();
    let mut agents = pending
        .into_iter()
        .filter_map(|(id, receiver)| {
            let remaining = deadline.saturating_duration_since(Instant::now());
            match receiver.recv_timeout(remaining) {
                Ok(Some(agent)) => Some(agent),
                Ok(None) => None,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    Some(error_agent(id, "timeout", "el recolector superó el límite de 20 s; revisa la fuente indicada y vuelve a intentarlo"))
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    Some(error_agent(id, "fallo interno", "el hilo del recolector terminó sin devolver datos; revisa el origen de uso"))
                }
            }
        })
        .collect::<Vec<_>>();
    match claude_receiver.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        Ok(mut claude_agents) => {
            claude_agents.extend(agents);
            claude_agents
        }
        Err(mpsc::RecvTimeoutError::Timeout)
            if config.claude_dirs.iter().any(|path| path.is_dir()) =>
        {
            agents.push(error_agent(
                "claude",
                "timeout",
                "la lectura de sesiones Claude superó el límite de 20 s",
            ));
            agents
        }
        Err(_) => agents,
    }
}

pub(crate) fn now() -> DateTime<Local> {
    Local::now()
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn agent(
    id: &str,
    name: &str,
    kind: &str,
    source: String,
    windows: Vec<Window>,
    metrics: Vec<Metric>,
    daily: Vec<u64>,
    daily_unit: &str,
    note: String,
) -> Agent {
    let health = health(&windows);
    Agent {
        id: id.into(),
        name: name.into(),
        kind: kind.into(),
        windows,
        metrics,
        daily,
        daily_unit: daily_unit.into(),
        health,
        note,
        source,
        updated_at: now(),
    }
}

pub(crate) fn error_agent(id: &str, cause: &str, fix: &str) -> Agent {
    let (name, kind, source) = identity(id);
    Agent {
        id: id.into(),
        name,
        kind,
        windows: Vec::new(),
        metrics: Vec::new(),
        daily: Vec::new(),
        daily_unit: String::new(),
        health: Health::Error,
        note: format!("{cause}: {fix}"),
        source,
        updated_at: now(),
    }
}

pub(crate) fn identity(id: &str) -> (String, String, String) {
    match id {
        "claude" => (
            "Claude".into(),
            "suscripción".into(),
            "sesiones locales".into(),
        ),
        "agy" => (
            "Antigravity".into(),
            "gratis".into(),
            "agy --output-format json -p /usage".into(),
        ),
        "copilot" => (
            "GitHub Copilot CLI".into(),
            "estudiante".into(),
            "Copilot CLI y router".into(),
        ),
        "opencode" => (
            "OpenCode".into(),
            "local".into(),
            "opencode stats --days N --models".into(),
        ),
        "codex" => (
            "Codex".into(),
            "suscripción".into(),
            "sesiones Codex".into(),
        ),
        "gemini" => (
            "Gemini CLI".into(),
            "suscripción".into(),
            "datos locales de Gemini".into(),
        ),
        _ => (
            "Router de agentes".into(),
            "gratis".into(),
            "directorio configurado del router".into(),
        ),
    }
}

pub(crate) fn error_agent_with_source(id: &str, cause: &str, fix: &str, source: String) -> Agent {
    let (name, kind, _) = identity(id);
    Agent {
        id: id.into(),
        name,
        kind,
        windows: Vec::new(),
        metrics: Vec::new(),
        daily: Vec::new(),
        daily_unit: String::new(),
        health: Health::Error,
        note: format!("{cause}: {fix}"),
        source,
        updated_at: now(),
    }
}

pub(crate) fn display_path(path: &Path) -> String {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    home.as_deref()
        .and_then(|home| path.strip_prefix(home).ok())
        .map(|relative| format!("~/{}", relative.display()))
        .unwrap_or_else(|| path.display().to_string())
}

pub(crate) fn health(windows: &[Window]) -> Health {
    if windows.iter().any(|w| w.used_pct > 85.0) {
        Health::Crit
    } else if windows.iter().any(|w| w.used_pct > 50.0) {
        Health::Warn
    } else {
        Health::Ok
    }
}

pub(crate) fn window(label: String, used_pct: f64, reset: Option<DateTime<Local>>) -> Window {
    Window {
        label,
        used_pct,
        resets_at: reset,
        window_minutes: None,
    }
}

pub(crate) fn parse_datetime(value: &Value) -> Option<DateTime<Local>> {
    let value = value.as_str()?;
    DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|date| date.with_timezone(&Local))
}

pub(crate) fn run(program: &str, args: &[&str], seconds: u64) -> Result<Output, String> {
    Command::new("timeout")
        .arg(format!("{seconds}"))
        .arg(program)
        .args(args)
        .output()
        .map_err(|error| format!("no se pudo ejecutar {program}: {error}"))
}

pub(crate) fn json_stdout(output: &Output, program: &str) -> Result<Value, String> {
    if !output.status.success() {
        return Err(format!("{program} terminó con código {}", output.status));
    }
    serde_json::from_slice(&output.stdout)
        .map_err(|error| format!("salida JSON inválida de {program}: {error}"))
}

pub(crate) fn command_missing(output: &Output) -> bool {
    output.status.code() == Some(127)
        && String::from_utf8_lossy(&output.stderr)
            .to_lowercase()
            .contains("no such file")
}

pub(crate) fn walk_recent(root: &Path, days: i64) -> Vec<PathBuf> {
    let mut files = Vec::new();
    walk(root, days, &mut files);
    files
}

fn walk(root: &Path, days: i64, files: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            walk(&path, days, files);
        } else if path.is_file() {
            let recent = fs::metadata(&path)
                .and_then(|meta| meta.modified())
                .ok()
                .and_then(|time| std::time::SystemTime::now().duration_since(time).ok())
                .map(|age| age.as_secs() <= (days as u64) * 86_400)
                .unwrap_or(false);
            if recent {
                files.push(path);
            }
        }
    }
}

pub(crate) fn walk_files(root: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    walk_all(root, &mut files);
    files
}

fn walk_all(root: &Path, files: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_dir() {
            walk_all(&path, files);
        } else if file_type.is_file() {
            files.push(path);
        }
    }
}

pub(crate) fn modified_at(path: &Path) -> Option<DateTime<Local>> {
    let modified = fs::metadata(path).ok()?.modified().ok()?;
    let elapsed = modified.duration_since(UNIX_EPOCH).ok()?;
    Local
        .timestamp_opt(elapsed.as_secs() as i64, elapsed.subsec_nanos())
        .single()
}

pub(crate) fn read_tail_text(path: &Path, max_bytes: u64) -> Result<String, String> {
    let mut file = fs::File::open(path)
        .map_err(|error| format!("no se pudo abrir {}: {error}", path.display()))?;
    let length = file
        .metadata()
        .map_err(|error| format!("no se pudo consultar {}: {error}", path.display()))?
        .len();
    let start = length.saturating_sub(max_bytes);
    file.seek(SeekFrom::Start(start))
        .map_err(|error| format!("no se pudo posicionar {}: {error}", path.display()))?;
    let mut bytes = Vec::with_capacity((length - start) as usize);
    file.read_to_end(&mut bytes)
        .map_err(|error| format!("no se pudo leer {}: {error}", path.display()))?;
    let text = String::from_utf8_lossy(&bytes);
    Ok(if start > 0 {
        text.split_once('\n')
            .map(|(_, rest)| rest)
            .unwrap_or("")
            .to_owned()
    } else {
        text.into_owned()
    })
}

pub(crate) fn read_jsonl(path: &Path) -> Vec<Value> {
    let Ok(file) = fs::File::open(path) else {
        return Vec::new();
    };
    BufReader::new(file)
        .lines()
        .map_while(Result::ok)
        .filter(|line| {
            ["\"usage\"", "token_count", "\"rate_limits\"", "\"credits\""]
                .iter()
                .any(|marker| line.contains(marker))
                || line.to_ascii_lowercase().contains("credit")
        })
        .filter_map(|line| serde_json::from_str(&line).ok())
        .collect()
}

pub(crate) fn day_buckets() -> Vec<u64> {
    vec![0; 7]
}

pub(crate) fn add_to_day(days: &mut [u64], timestamp: Option<DateTime<Local>>, value: u64) {
    let Some(timestamp) = timestamp else { return };
    let age = (Local::now().date_naive() - timestamp.date_naive()).num_days();
    if (0..7).contains(&age) {
        let index = 6 - age as usize;
        if let Some(day) = days.get_mut(index) {
            *day = day.saturating_add(value);
        }
    }
}

pub(crate) fn date_from_value(value: &Value) -> Option<DateTime<Local>> {
    parse_datetime(value).or_else(|| {
        let seconds = value.as_f64()?;
        if !seconds.is_finite() {
            return None;
        }
        let whole_seconds = seconds.floor() as i64;
        let nanos = ((seconds.fract()) * 1_000_000_000.0).round() as u32;
        if nanos == 1_000_000_000 {
            Local
                .timestamp_opt(whole_seconds.saturating_add(1), 0)
                .single()
        } else {
            Local.timestamp_opt(whole_seconds, nanos).single()
        }
    })
}

pub(crate) fn timestamp_from_object(value: &Value) -> Option<DateTime<Local>> {
    ["timestamp", "created_at", "time", "ts"]
        .iter()
        .find_map(|key| value.get(key).and_then(date_from_value))
}

pub(crate) fn jsonl_usage(path: &Path, days: i64) -> (Vec<u64>, u64, u64, u64, u64) {
    jsonl_usage_files(walk_recent(path, days), Some(days))
}

fn jsonl_usage_files(files: Vec<PathBuf>, days: Option<i64>) -> (Vec<u64>, u64, u64, u64, u64) {
    let mut daily = day_buckets();
    let mut input = 0u64;
    let mut output = 0u64;
    let mut cache = 0u64;
    let mut messages = 0u64;
    for file in files
        .into_iter()
        .filter(|file| file.extension().is_some_and(|ext| ext == "jsonl"))
    {
        let Ok(file) = fs::File::open(file) else {
            continue;
        };
        for line in BufReader::new(file).lines().map_while(Result::ok) {
            let has_usage = line.contains("\"usage\"") || line.contains("token_count");
            let is_message = json_string_field_is(&line, "type", "user")
                || json_string_field_is(&line, "type", "assistant");
            if !has_usage && !is_message {
                continue;
            }
            let event = has_usage
                .then(|| serde_json::from_str::<Value>(&line).ok())
                .flatten();
            let timestamp = event
                .as_ref()
                .and_then(timestamp_from_object)
                .or_else(|| timestamp_from_jsonl_line(&line));
            let in_window = days.is_none_or(|days| within_last_days(timestamp, days));
            if in_window && is_message {
                messages = messages.saturating_add(1);
            }
            if !in_window {
                continue;
            }
            let usage = event.as_ref().and_then(|event| {
                event
                    .pointer("/message/usage")
                    .or_else(|| event.get("usage"))
            });
            if let Some(usage) = usage {
                let incoming = usage
                    .get("input_tokens")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                let outgoing = usage
                    .get("output_tokens")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                let cached = usage
                    .as_object()
                    .map(|values| {
                        values
                            .iter()
                            .filter(|(key, _)| {
                                key.starts_with("cache_") && key.ends_with("_tokens")
                            })
                            .filter_map(|(_, value)| value.as_u64())
                            .fold(0u64, u64::saturating_add)
                    })
                    .unwrap_or(0);
                input = input.saturating_add(incoming);
                output = output.saturating_add(outgoing);
                cache = cache.saturating_add(cached);
                add_to_day(
                    &mut daily,
                    timestamp,
                    incoming.saturating_add(outgoing).saturating_add(cached),
                );
            }
        }
    }
    (daily, input, output, cache, messages)
}

fn json_string_field_is(line: &str, key: &str, expected: &str) -> bool {
    let needle = format!("\"{key}\"");
    let Some((_, rest)) = line.split_once(&needle) else {
        return false;
    };
    let Some((_, rest)) = rest.split_once(':') else {
        return false;
    };
    let rest = rest.trim_start();
    let Some(rest) = rest.strip_prefix('"') else {
        return false;
    };
    rest.strip_prefix(expected)
        .is_some_and(|rest| rest.starts_with('"'))
}

fn timestamp_from_jsonl_line(line: &str) -> Option<DateTime<Local>> {
    let needle = "\"timestamp\"";
    let (_, rest) = line.split_once(needle)?;
    let (_, rest) = rest.split_once(':')?;
    let rest = rest.trim_start().strip_prefix('"')?;
    let end = rest.find('"')?;
    DateTime::parse_from_rfc3339(&rest[..end])
        .ok()
        .map(|date| date.with_timezone(&Local))
}

pub(crate) fn within_last_days(timestamp: Option<DateTime<Local>>, days: i64) -> bool {
    timestamp.is_some_and(|date| {
        let age = (Local::now().date_naive() - date.date_naive()).num_days();
        (0..days).contains(&age)
    })
}

pub(crate) fn read_json(path: &Path) -> Result<Value, String> {
    let data =
        fs::read(path).map_err(|error| format!("no se pudo leer {}: {error}", path.display()))?;
    serde_json::from_slice(&data)
        .map_err(|error| format!("JSON inválido en {}: {error}", path.display()))
}
pub(crate) fn reset_from(value: &Value, parent: &Value) -> Option<DateTime<Local>> {
    value
        .get("resets_at")
        .and_then(date_from_value)
        .or_else(|| parent.get("resets_at").and_then(date_from_value))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_iso_z_timestamps_and_message_types_without_decoding_irrelevant_lines() {
        let line = r#"{"type":"assistant","timestamp":"2026-12-07T20:11:54Z","message":{"usage":{"input_tokens":120}}}"#;
        assert!(json_string_field_is(line, "type", "assistant"));
        assert!(!json_string_field_is(line, "type", "user"));
        assert_eq!(
            timestamp_from_jsonl_line(line)
                .unwrap()
                .with_timezone(&chrono::Utc)
                .format("%Y-%m-%d")
                .to_string(),
            "2026-12-07"
        );
    }
}
