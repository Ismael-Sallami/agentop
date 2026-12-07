use super::*;
use crate::config::Config;
use crate::model::Metric;
use std::collections::HashSet;

pub fn collect_all(config: &Config) -> Vec<Agent> {
    let mut seen = HashSet::new();
    let directories = config
        .claude_dirs
        .iter()
        .filter(|root| root.is_dir() && seen.insert((*root).clone()))
        .collect::<Vec<_>>();
    directories
        .iter()
        .enumerate()
        .map(|(index, root)| collect_directory(root, index, config))
        .collect()
}

fn collect_directory(root: &Path, index: usize, config: &Config) -> Agent {
    let sessions = root.join("projects");
    let usage_root = if sessions.is_dir() { &sessions } else { root };
    let (daily, input, output, cache, messages) = jsonl_usage(usage_root, 30);
    let id = if index == 0 {
        "claude".to_owned()
    } else {
        format!("claude-{}", index + 1)
    };
    let raw_directory_name = root
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .unwrap_or("sessions");
    let directory_name = raw_directory_name
        .strip_prefix(".claude-")
        .or_else(|| raw_directory_name.strip_prefix('.'))
        .unwrap_or(raw_directory_name);
    let name = format!("Claude ({directory_name})");
    let snapshot = (index == 0)
        .then(|| load_snapshot(&config.claude_snapshot))
        .flatten();
    let mut windows = Vec::new();
    if let Some(snapshot) = snapshot.as_ref() {
        if let Some(limits) = snapshot.get("rate_limits") {
            for (key, label) in [("five_hour", "5h"), ("seven_day", "semana")] {
                if let Some(used) = limits
                    .get(key)
                    .and_then(|limit| limit.get("used_percentage"))
                    .and_then(Value::as_f64)
                {
                    windows.push(window(
                        label.into(),
                        used,
                        reset_from(&limits[key], snapshot),
                    ));
                }
            }
        }
    }
    let mut metrics = Vec::new();
    if messages > 0 {
        metrics.push(Metric {
            label: "Mensajes (30 d)".into(),
            value: messages.to_string(),
        });
    }
    if input > 0 {
        metrics.push(Metric {
            label: "Tokens entrada (30 d)".into(),
            value: input.to_string(),
        });
    }
    if output > 0 {
        metrics.push(Metric {
            label: "Tokens salida (30 d)".into(),
            value: output.to_string(),
        });
    }
    if cache > 0 {
        metrics.push(Metric {
            label: "Tokens caché (30 d)".into(),
            value: cache.to_string(),
        });
    }
    let source = if index == 0 {
        format!(
            "{}; {}",
            display_path(&config.claude_snapshot),
            display_path(usage_root)
        )
    } else {
        display_path(usage_root)
    };
    agent(
        &id,
        &name,
        "suscripción",
        source,
        windows,
        metrics,
        daily,
        "tokens",
        if index == 0 && snapshot.is_none() {
            "Uso local medido; no se encontró el snapshot opcional de cuotas.".into()
        } else {
            "Uso local medido en los últimos 30 días.".into()
        },
    )
}

fn load_snapshot(path: &Path) -> Option<Value> {
    let mut snapshot = read_json(path).ok()?;
    let stale = snapshot
        .get("ts")
        .and_then(date_from_value)
        .or_else(|| modified_at(path))
        .map(|updated| Local::now().signed_duration_since(updated).num_minutes() > 15)
        .unwrap_or(true);
    if stale {
        if let Ok(output) = run("claude-usage-snapshot", &["--max-age", "15"], 100) {
            if output.status.success() {
                if let Ok(updated) = read_json(path) {
                    snapshot = updated;
                }
            }
        }
    }
    Some(snapshot)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_claude_rate_limit_fragment() {
        let source = r#"{"rate_limits":{"five_hour":{"used_percentage":42.0,"resets_at":1796674800.0},"seven_day":{"used_percentage":60.0,"resets_at":1796947200.0}},"ts":"2026-12-07T20:11:54Z"}"#;
        let parsed: Value = serde_json::from_str(source).unwrap();
        assert_eq!(
            parsed["rate_limits"]["five_hour"]["used_percentage"].as_f64(),
            Some(42.0)
        );
        assert!(reset_from(&parsed["rate_limits"]["five_hour"], &parsed).is_some());
    }
}
