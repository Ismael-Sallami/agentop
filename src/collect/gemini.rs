use super::*;
use crate::model::{Collector, Metric};

pub struct Gemini;

impl Collector for Gemini {
    fn id(&self) -> &'static str {
        "gemini"
    }

    fn collect(&self, config: &crate::config::Config) -> Option<Agent> {
        let root = config.gemini_dir.join("tmp");
        if !root.exists() {
            return None;
        }
        let files = walk_files(&root)
            .into_iter()
            .filter(|path| {
                path.file_name().and_then(|name| name.to_str()) == Some("logs.json")
                    || (path.extension().is_some_and(|ext| ext == "json")
                        && path
                            .parent()
                            .and_then(|parent| parent.file_name())
                            .and_then(|name| name.to_str())
                            == Some("chats"))
            })
            .collect::<Vec<_>>();
        let projects = files
            .iter()
            .filter_map(|path| {
                path.strip_prefix(&root)
                    .ok()?
                    .components()
                    .next()
                    .map(|component| component.as_os_str().to_owned())
            })
            .collect::<std::collections::BTreeSet<_>>()
            .len();
        let last_use = files
            .iter()
            .filter_map(|path| modified_at(path))
            .max()
            .map(|date| {
                let age = (Local::now().date_naive() - date.date_naive())
                    .num_days()
                    .max(0);
                format!("hace {age} días")
            })
            .unwrap_or_else(|| "sin uso registrado".into());
        let mut daily = day_buckets();
        let mut messages = 0u64;
        let mut tokens = 0u64;
        for path in &files {
            let Ok(value) = read_json(path) else { continue };
            let (message_count, token_count, message_daily) = count_conversation(&value);
            messages = messages.saturating_add(message_count);
            tokens = tokens.saturating_add(token_count);
            for (day, value) in daily.iter_mut().zip(message_daily) {
                *day = day.saturating_add(value);
            }
        }
        let mut metrics = vec![
            Metric {
                label: "Proyectos".into(),
                value: projects.to_string(),
            },
            Metric {
                label: "Último uso".into(),
                value: last_use,
            },
        ];
        if messages > 0 {
            metrics.push(Metric {
                label: "Mensajes registrados".into(),
                value: messages.to_string(),
            });
        }
        if tokens > 0 {
            metrics.push(Metric {
                label: "Tokens registrados".into(),
                value: tokens.to_string(),
            });
        }
        Some(agent(
            "gemini",
            "Gemini CLI",
            "suscripción",
            format!("{}; logs.json/telemetría", display_path(&root)),
            Vec::new(),
            metrics,
            daily,
            if tokens > 0 { "tokens" } else { "msgs" },
            "Uso local medido en chats y logs; no se infieren cuotas ni tokens ausentes.".into(),
        ))
    }
}

fn count_conversation(value: &Value) -> (u64, u64, Vec<u64>) {
    let mut daily = day_buckets();
    match value {
        Value::Object(object) => {
            let message_type = object
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_lowercase();
            let log_message = object.get("message").is_some_and(Value::is_string)
                && matches!(
                    message_type.as_str(),
                    "user" | "assistant" | "model" | "gemini"
                )
                && timestamp_from_object(value).is_some();
            let is_message =
                object.contains_key("role") || object.contains_key("speaker") || log_message;
            let mut messages = u64::from(is_message);
            let mut tokens = 0u64;
            for (key, child) in object {
                if key.to_lowercase().contains("token") && is_message {
                    tokens = tokens.saturating_add(child.as_u64().unwrap_or(0));
                }
                let (nested_messages, nested_tokens, nested_daily) = count_conversation(child);
                messages = messages.saturating_add(nested_messages);
                tokens = tokens.saturating_add(nested_tokens);
                for (day, value) in daily.iter_mut().zip(nested_daily) {
                    *day = day.saturating_add(value);
                }
            }
            if is_message {
                let amount = if tokens > 0 { tokens } else { 1 };
                add_to_day(&mut daily, timestamp_from_object(value), amount);
            }
            (messages, tokens, daily)
        }
        Value::Array(values) => {
            values
                .iter()
                .map(count_conversation)
                .fold((0, 0, daily), |mut total, item| {
                    total.0 = total.0.saturating_add(item.0);
                    total.1 = total.1.saturating_add(item.1);
                    for (day, value) in total.2.iter_mut().zip(item.2) {
                        *day = day.saturating_add(value);
                    }
                    total
                })
        }
        _ => (0, 0, daily),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_gemini_logs_json_fragment() {
        let value: Value = serde_json::from_str(
            r#"[{"sessionId":"anon","messageId":1,"type":"user","message":"[anonimizado]","timestamp":"2026-12-07T20:11:54Z"},{"sessionId":"anon","messageId":2,"type":"gemini","message":"[anonimizado]","timestamp":"2026-12-07T20:12:10Z"}]"#,
        ).unwrap();
        let parsed = count_conversation(&value);
        assert_eq!((parsed.0, parsed.1), (2, 0));
        assert_eq!(parsed.2.iter().sum::<u64>(), 2);
    }
}
