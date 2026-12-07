use super::*;
use crate::model::{Collector, Metric};
use std::cmp::Ordering;

pub struct Codex;

impl Collector for Codex {
    fn id(&self) -> &'static str {
        "codex"
    }

    fn collect(&self, config: &crate::config::Config) -> Option<Agent> {
        let root = config.codex_dir.join("sessions");
        if !root.is_dir() {
            return None;
        }
        let files = walk_files(&root)
            .into_iter()
            .filter(|path| path.extension().is_some_and(|ext| ext == "jsonl"))
            .collect::<Vec<_>>();
        if files.is_empty() {
            let db = config.codex_dir.join("logs_2.sqlite");
            let result = run("sqlite3", &[db.to_str().unwrap_or_default(), ".tables"], 10);
            let detail = match result {
                Ok(output) if output.status.success() && !String::from_utf8_lossy(&output.stdout).trim().is_empty() =>
                    "no hay sesiones JSONL; logs_2.sqlite contiene tablas sin esquema de uso verificado",
                Ok(_) => "no hay sesiones recientes ni tablas SQLite utilizables",
                Err(_) => "no hay sesiones recientes y no se pudo consultar logs_2.sqlite",
            };
            return Some(error_agent_with_source("codex", detail, "comprueba el directorio de sesiones configurado y revisa el esquema de logs_2.sqlite", display_path(&config.codex_dir)));
        }
        let latest_file = files.iter().max_by_key(|path| modified_at(path));
        let latest_events = latest_file.map(|path| read_jsonl(path)).unwrap_or_default();
        let latest_limits = latest_events
            .iter()
            .filter_map(|event| {
                find_key(event, "rate_limits").map(|limits| (timestamp_from_object(event), limits))
            })
            .max_by(|left, right| match (left.0, right.0) {
                (Some(left), Some(right)) => left.cmp(&right),
                (Some(_), None) => Ordering::Greater,
                (None, Some(_)) => Ordering::Less,
                (None, None) => Ordering::Equal,
            });
        let mut windows = Vec::new();
        if let Some((_, limits)) = latest_limits {
            for key in ["primary", "secondary"] {
                if let Some(limit) = limits.get(key) {
                    if let Some(used) = limit.get("used_percent").and_then(Value::as_f64) {
                        let window_minutes = limit.get("window_minutes").and_then(Value::as_i64);
                        let label = window_minutes
                            .map(format_window_minutes)
                            .unwrap_or_else(|| key.to_string());
                        let mut collected = window(label, used, codex_reset(limit));
                        collected.window_minutes = window_minutes;
                        windows.push(collected);
                    }
                }
            }
        }
        let mut daily = day_buckets();
        let mut total_tokens = 0u64;
        let recent_files = walk_recent(&root, 7)
            .into_iter()
            .filter(|path| path.extension().is_some_and(|ext| ext == "jsonl"));
        for file in recent_files {
            for event in read_jsonl(&file) {
                if !is_token_count_event(&event) {
                    continue;
                }
                let count = token_count(&event);
                let timestamp = timestamp_from_object(&event);
                if count > 0 && within_last_days(timestamp, 7) {
                    total_tokens = total_tokens.saturating_add(count);
                    add_to_day(&mut daily, timestamp, count);
                }
            }
        }
        if windows.is_empty() && total_tokens == 0 {
            return Some(error_agent_with_source(
                "codex",
                "no se encontraron eventos rate_limits ni token_count interpretables",
                "comprueba el formato de los ficheros JSONL de sesiones",
                display_path(&root),
            ));
        }
        let mut metrics = Vec::new();
        if total_tokens > 0 {
            metrics.push(Metric {
                label: "Tokens (7 d)".into(),
                value: total_tokens.to_string(),
            });
        }
        let recent_sessions = files
            .iter()
            .filter(|path| {
                modified_at(path).is_some_and(|date| (Local::now() - date).num_days() < 7)
            })
            .count();
        metrics.push(Metric {
            label: "Sesiones locales".into(),
            value: files.len().to_string(),
        });
        metrics.push(Metric {
            label: "Sesiones recientes (7 d)".into(),
            value: recent_sessions.to_string(),
        });
        Some(agent(
            "codex",
            "Codex",
            "suscripción",
            display_path(&root),
            windows,
            metrics,
            daily,
            "tokens",
            "Cuotas y/o eventos de tokens leídos de sesiones locales.".into(),
        ))
    }
}

fn format_window_minutes(minutes: i64) -> String {
    match minutes {
        300 => "5h".into(),
        10080 => "semana".into(),
        43200 => "mes".into(),
        value if value > 0 && value % 1440 == 0 => format!("{}d", value / 1440),
        value if value > 0 && value % 60 == 0 => format!("{}h", value / 60),
        value if value > 0 => format!("{:.1}h", value as f64 / 60.0),
        value => format!("{value} min"),
    }
}

fn find_key<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    match value {
        Value::Object(object) => object
            .get(key)
            .or_else(|| object.values().find_map(|value| find_key(value, key))),
        Value::Array(values) => values.iter().find_map(|value| find_key(value, key)),
        _ => None,
    }
}

fn is_token_count_event(value: &Value) -> bool {
    match value {
        Value::Object(object) => object.iter().any(|(key, child)| {
            (key.eq_ignore_ascii_case("type")
                && child
                    .as_str()
                    .is_some_and(|kind| kind.to_lowercase().contains("token_count")))
                || is_token_count_event(child)
        }),
        Value::Array(values) => values.iter().any(is_token_count_event),
        _ => false,
    }
}

fn token_count(event: &Value) -> u64 {
    let usage = find_key(event, "last_token_usage")
        .or_else(|| find_key(event, "token_usage"))
        .or_else(|| find_key(event, "usage"));
    let usage = usage.unwrap_or(event);
    find_key(usage, "total_tokens")
        .and_then(Value::as_u64)
        .unwrap_or_else(|| {
            ["input_tokens", "output_tokens", "cached_input_tokens"]
                .iter()
                .filter_map(|key| find_key(usage, key).and_then(Value::as_u64))
                .fold(0u64, u64::saturating_add)
        })
}

fn codex_reset(limit: &Value) -> Option<DateTime<Local>> {
    limit
        .get("resets_at")
        .and_then(date_from_value)
        .or_else(|| {
            limit
                .get("resets_in_seconds")
                .and_then(Value::as_i64)
                .map(|seconds| Local::now() + chrono::Duration::seconds(seconds))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_codex_limit_and_token_fragment() {
        let event: Value = serde_json::from_str(
            r#"{"ordinal":1,"timestamp":"2026-12-07T20:11:54Z","type":"event_msg","payload":{"type":"token_count","info":{"last_token_usage":{"input_tokens":100,"output_tokens":25,"total_tokens":125}},"rate_limits":{"primary":{"used_percent":54.0,"window_minutes":300,"resets_at":1796674956}}}}"#,
        ).unwrap();
        assert_eq!(
            find_key(&event["payload"]["rate_limits"], "used_percent").and_then(Value::as_f64),
            Some(54.0)
        );
        assert!(is_token_count_event(&event));
        assert_eq!(token_count(&event), 125);
        assert!(codex_reset(&event["payload"]["rate_limits"]["primary"]).is_some());
    }

    #[test]
    fn formats_known_and_other_window_durations() {
        assert_eq!(format_window_minutes(300), "5h");
        assert_eq!(format_window_minutes(10080), "semana");
        assert_eq!(format_window_minutes(43200), "mes");
        assert_eq!(format_window_minutes(1440), "1d");
        assert_eq!(format_window_minutes(90), "1.5h");
    }
}
