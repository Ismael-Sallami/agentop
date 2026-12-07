use super::*;
use crate::model::{Collector, Metric};
use chrono::{Datelike, TimeZone};
use std::collections::BTreeSet;

pub struct Copilot;

impl Collector for Copilot {
    fn id(&self) -> &'static str {
        "copilot"
    }

    fn collect(&self, config: &crate::config::Config) -> Option<Agent> {
        let now = Local::now();
        let month = now.format("%Y-%m").to_string();
        let jobs_root = config.router_dir.as_ref().map(|root| root.join("jobs"));
        let mut router_credits = 0.0;
        let mut daily_router_credits = day_buckets();
        let mut has_router_credits = false;
        let mut fractional_daily_credits = false;
        for path in jobs_root
            .as_ref()
            .map(|root| walk_files(root))
            .unwrap_or_default()
            .into_iter()
            .filter(|path| path.file_name().and_then(|name| name.to_str()) == Some("backends.log"))
        {
            let Some(job_time) = super::router::job_time(&path) else {
                continue;
            };
            if job_time.format("%Y-%m").to_string() != month {
                continue;
            }
            let Ok(text) = read_tail_text(&path, 2 * 1024 * 1024) else {
                continue;
            };
            for line in text.lines() {
                if let Some(credits) = parse_router_credit_line(line) {
                    has_router_credits = true;
                    fractional_daily_credits |= credits.fract() != 0.0;
                    router_credits += credits;
                    add_to_day(
                        &mut daily_router_credits,
                        Some(job_time),
                        credits.round() as u64,
                    );
                }
            }
        }

        let root = config.copilot_dir.clone();
        if !root.is_dir() && jobs_root.as_ref().is_none_or(|path| !path.is_dir()) {
            return None;
        }
        let mut local_credits = 0.0;
        let mut has_local_credits = false;
        let mut local_credit_sources = BTreeSet::new();
        let mut local_tokens = 0u64;
        let mut local_usage_events = 0u64;
        let mut daily_local_tokens = day_buckets();
        let mut daily_local_credits = day_buckets();
        for directory in [root.join("logs"), root.join("session-state")] {
            for path in walk_recent(&directory, 35) {
                let extension = path
                    .extension()
                    .and_then(|value| value.to_str())
                    .unwrap_or("");
                if !matches!(extension, "log" | "json" | "jsonl") {
                    continue;
                }
                if modified_at(&path).is_none_or(|date| date.format("%Y-%m").to_string() != month) {
                    continue;
                }
                if extension == "log" {
                    if let Ok(text) = read_tail_text(&path, 2 * 1024 * 1024) {
                        for line in text.lines() {
                            let timestamp = modified_at(&path);
                            if let Some(credits) = parse_router_credit_line(line) {
                                has_local_credits = true;
                                fractional_daily_credits |= credits.fract() != 0.0;
                                local_credit_sources.insert("logs");
                                local_credits += credits;
                            } else if let Ok(event) = serde_json::from_str::<Value>(line) {
                                let credits = explicit_credit_usage(&event);
                                if credits > 0.0 {
                                    has_local_credits = true;
                                    fractional_daily_credits |= credits.fract() != 0.0;
                                    local_credit_sources.insert("logs");
                                    local_credits += credits;
                                    add_to_day(
                                        &mut daily_local_credits,
                                        timestamp,
                                        credits.round() as u64,
                                    );
                                }
                                if let Some(tokens) =
                                    copilot_usage(&event).filter(|tokens| *tokens > 0)
                                {
                                    local_usage_events = local_usage_events.saturating_add(1);
                                    local_tokens = local_tokens.saturating_add(tokens);
                                    add_to_day(&mut daily_local_tokens, timestamp, tokens);
                                }
                            } else {
                                if let Some(credits) = text_number_after(
                                    line,
                                    &["creditsUsed", "credits_used", "aiCredits", "AI Credits"],
                                ) {
                                    has_local_credits = true;
                                    fractional_daily_credits |= credits.fract() != 0.0;
                                    local_credit_sources.insert("logs");
                                    local_credits += credits;
                                    add_to_day(
                                        &mut daily_local_credits,
                                        timestamp,
                                        credits.round() as u64,
                                    );
                                }
                                if let Some(tokens) = text_token_usage(line) {
                                    local_usage_events = local_usage_events.saturating_add(1);
                                    local_tokens = local_tokens.saturating_add(tokens);
                                    add_to_day(&mut daily_local_tokens, timestamp, tokens);
                                }
                            }
                        }
                    }
                    continue;
                }
                let events = if extension == "jsonl" {
                    read_jsonl(&path)
                } else {
                    read_json(&path).ok().into_iter().collect()
                };
                for event in events {
                    let timestamp = timestamp_from_object(&event).or_else(|| modified_at(&path));
                    if timestamp.is_some_and(|date| date.format("%Y-%m").to_string() != month) {
                        continue;
                    }
                    let credits = explicit_credit_usage(&event);
                    if credits > 0.0 {
                        has_local_credits = true;
                        fractional_daily_credits |= credits.fract() != 0.0;
                        local_credit_sources.insert("session-state");
                        local_credits += credits;
                        add_to_day(&mut daily_local_credits, timestamp, credits.round() as u64);
                    }
                    if let Some(usage) = copilot_usage(&event) {
                        let tokens = usage;
                        if tokens > 0 {
                            local_usage_events = local_usage_events.saturating_add(1);
                            local_tokens = local_tokens.saturating_add(tokens);
                            add_to_day(&mut daily_local_tokens, timestamp, tokens);
                        }
                    }
                }
            }
        }
        let command_history = root.join("command-history-state.json");
        if command_history.exists()
            && modified_at(&command_history)
                .is_some_and(|date| date.format("%Y-%m").to_string() == month)
        {
            if let Ok(value) = read_json(&command_history) {
                let credits = explicit_credit_usage(&value);
                if credits > 0.0 {
                    has_local_credits = true;
                    fractional_daily_credits |= credits.fract() != 0.0;
                    local_credit_sources.insert("command-history-state");
                    local_credits += credits;
                }
            }
        }

        if !has_router_credits && !has_local_credits && local_tokens == 0 {
            if !root.exists() && jobs_root.as_ref().is_none_or(|path| !path.exists()) {
                return None;
            }
            return Some(error_agent_with_source(
                "copilot",
                "no se encontraron créditos ni tokens medidos este mes en las fuentes locales",
                "comprueba los directorios locales configurados y los backends.log del router",
                display_path(&root),
            ));
        }

        let total_credits = router_credits + local_credits;
        let mut windows = Vec::new();
        let mut metrics = Vec::new();
        if has_router_credits || has_local_credits {
            let mixed_sources =
                (has_router_credits && has_local_credits) || local_credit_sources.len() > 1;
            let reset = next_month_reset(now);
            let credit_limit = f64::from(config.copilot_monthly_credits.max(1));
            windows.push(window(
                "mes".into(),
                (total_credits / credit_limit * 100.0).clamp(0.0, 100.0),
                reset,
            ));
            metrics.push(Metric {
                label: if mixed_sources {
                    "Créditos (≈)"
                } else {
                    "Créditos"
                }
                .into(),
                value: format!("{total_credits:.2}/{}", config.copilot_monthly_credits),
            });
        }
        if local_tokens > 0 {
            metrics.push(Metric {
                label: "Tokens locales (mes)".into(),
                value: local_tokens.to_string(),
            });
            metrics.push(Metric {
                label: "Sesiones con uso".into(),
                value: local_usage_events.to_string(),
            });
        }
        let (daily, unit) = if has_router_credits || has_local_credits {
            let mut days = daily_router_credits;
            for (day, amount) in days.iter_mut().zip(daily_local_credits) {
                *day = day.saturating_add(amount);
            }
            (days, "créditos")
        } else {
            (daily_local_tokens, "tokens")
        };
        Some(agent(
            "copilot",
            "GitHub Copilot CLI",
            "estudiante",
            format!(
                "{}; {}",
                display_path(&root),
                jobs_root
                    .as_ref()
                    .map(|path| display_path(path))
                    .unwrap_or_else(|| "router desactivado".into())
            ),
            windows,
            metrics,
            daily,
            if unit == "créditos" && fractional_daily_credits {
                "créditos (≈)"
            } else {
                unit
            },
            if has_router_credits && has_local_credits {
                "Créditos sumados desde el router y las sesiones locales (≈).".into()
            } else if has_router_credits {
                "Créditos sumados desde los backends.log del router.".into()
            } else if has_local_credits {
                "Créditos leídos de los registros locales de Copilot.".into()
            } else {
                "Tokens de uso local medidos; no se convierten a créditos.".into()
            },
        ))
    }
}

fn parse_router_credit_line(line: &str) -> Option<f64> {
    let (_, value) = line.split_once("AI Credits")?;
    value.split_whitespace().next()?.parse().ok()
}

fn text_number_after(line: &str, labels: &[&str]) -> Option<f64> {
    let lower = line.to_lowercase();
    let (index, label) = labels.iter().find_map(|label| {
        lower
            .find(&label.to_lowercase())
            .map(|index| (index, *label))
    })?;
    let tail = line
        .get(index + label.len()..)?
        .trim_start_matches(|character: char| {
            !character.is_ascii_digit() && character != '-' && character != '.'
        });
    let number = tail
        .split(|character: char| {
            !character.is_ascii_digit() && character != '.' && character != '-'
        })
        .next()?;
    number.parse().ok()
}

fn text_token_usage(line: &str) -> Option<u64> {
    let keys = [
        "inputTokens",
        "outputTokens",
        "cacheReadTokens",
        "cacheWriteTokens",
        "input_tokens",
        "output_tokens",
        "cache_read_tokens",
        "cache_write_tokens",
    ];
    let total = keys
        .iter()
        .filter_map(|key| text_number_after(line, &[*key]).map(|value| value as u64))
        .fold(0u64, u64::saturating_add);
    (total > 0).then_some(total)
}

fn explicit_credit_usage(value: &Value) -> f64 {
    match value {
        Value::Object(object) => object.iter().fold(0.0, |total, (key, child)| {
            let key = key.to_lowercase();
            let is_usage = key == "credits"
                || key == "aicredits"
                || ((key.contains("credit") || key.contains("credits"))
                    && (key.contains("used") || key.contains("consumed")));
            let excluded = key.contains("limit")
                || key.contains("max")
                || key.contains("balance")
                || key.contains("status");
            let direct = if is_usage && !excluded {
                child
                    .as_f64()
                    .or_else(|| child.as_str()?.parse().ok())
                    .unwrap_or(0.0)
            } else {
                0.0
            };
            total + direct + explicit_credit_usage(child)
        }),
        Value::Array(values) => values.iter().map(explicit_credit_usage).sum(),
        _ => 0.0,
    }
}

fn copilot_usage(event: &Value) -> Option<u64> {
    let usage = event
        .pointer("/data/usage")
        .or_else(|| event.get("usage"))?;
    let values = [
        "inputTokens",
        "outputTokens",
        "cacheReadTokens",
        "cacheWriteTokens",
        "input_tokens",
        "output_tokens",
        "cache_read_tokens",
        "cache_write_tokens",
    ];
    let direct = values
        .iter()
        .filter_map(|key| usage.get(key).and_then(Value::as_u64))
        .fold(0u64, u64::saturating_add);
    if direct > 0 {
        return Some(direct);
    }
    let details = usage
        .pointer("/copilotUsage/tokenDetails")
        .and_then(Value::as_array)?;
    Some(
        details
            .iter()
            .filter_map(|entry| entry.get("tokenCount").and_then(Value::as_u64))
            .fold(0u64, u64::saturating_add),
    )
}

fn next_month_reset(now: DateTime<Local>) -> Option<DateTime<Local>> {
    let (year, month) = if now.month() == 12 {
        (now.year() + 1, 1)
    } else {
        (now.year(), now.month() + 1)
    };
    Local.with_ymd_and_hms(year, month, 1, 0, 0, 0).single()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_router_credit_line_from_probe() {
        assert_eq!(
            parse_router_credit_line("copilot: AI Credits 4.89 (7m 10s)"),
            Some(4.89),
        );
    }

    #[test]
    fn reads_explicit_credit_fields_without_treating_limits_as_usage() {
        let value: Value = serde_json::from_str(
            r#"{"creditsUsed":4.89,"maxAiCredits":200,"usage":{"aiCredits":1.1}}"#,
        )
        .unwrap();
        assert!((explicit_credit_usage(&value) - 5.99).abs() < 0.001);
    }

    #[test]
    fn parses_copilot_session_token_usage_shape() {
        let value: Value = serde_json::from_str(
            r#"{"data":{"usage":{"cacheReadTokens":10,"cacheWriteTokens":2,"inputTokens":100,"outputTokens":25}}}"#,
        ).unwrap();
        assert_eq!(copilot_usage(&value), Some(137));
    }
}
