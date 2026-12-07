use super::*;
use crate::model::Collector;

pub struct Agy;

impl Collector for Agy {
    fn id(&self) -> &'static str {
        "agy"
    }

    fn collect(&self, _config: &crate::config::Config) -> Option<Agent> {
        let output = match run("agy", &["--output-format", "json", "-p", "/usage"], 20) {
            Ok(output) => output,
            Err(error) => {
                return Some(error_agent(
                    "agy",
                    &error,
                    "instala Antigravity o revisa que agy esté en PATH",
                ))
            }
        };
        if command_missing(&output) {
            return None;
        }
        let data = match json_stdout(&output, "agy /usage") {
            Ok(value) => value,
            Err(error) => {
                return Some(error_agent(
                    "agy",
                    &error,
                    "ejecuta agy --output-format json -p /usage y revisa la sesión",
                ))
            }
        };
        let mut windows = Vec::new();
        if let Some(groups) = data
            .pointer("/command/data/groups")
            .and_then(Value::as_array)
        {
            for group in groups {
                if let Some(buckets) = group.get("buckets").and_then(Value::as_array) {
                    for bucket in buckets {
                        if bucket.get("disabled").and_then(Value::as_bool) == Some(true) {
                            continue;
                        }
                        let Some(remaining) =
                            bucket.get("remaining_fraction").and_then(Value::as_f64)
                        else {
                            continue;
                        };
                        let label = agy_label(bucket, group);
                        windows.push(window(
                            label,
                            (1.0 - remaining) * 100.0,
                            bucket.get("reset_time").and_then(parse_datetime),
                        ));
                    }
                }
            }
        }
        if windows.is_empty() {
            return Some(error_agent(
                "agy",
                "la respuesta no contiene cuotas utilizables",
                "revisa el JSON devuelto por agy /usage",
            ));
        }
        let mut result = agent(
            "agy",
            "Antigravity",
            "gratis",
            "agy --output-format json -p /usage".into(),
            windows,
            Vec::new(),
            Vec::new(),
            "",
            "Cuotas leídas de /usage.".into(),
        );
        apply_gemini_health(&mut result);
        Some(result)
    }
}

fn apply_gemini_health(agent: &mut Agent) {
    agent
        .windows
        .sort_by_key(|window| !window.label.starts_with("Gemini"));
    let gemini_windows = agent
        .windows
        .iter()
        .filter(|window| window.label.starts_with("Gemini"))
        .cloned()
        .collect::<Vec<_>>();
    agent.health = health(&gemini_windows);
}

fn agy_label(bucket: &Value, _group: &Value) -> String {
    let id = bucket
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or("ventana");
    if id.to_ascii_lowercase().contains("3p") {
        return "Claude (en agy)".into();
    }
    match id {
        "gemini-5h" => "Gemini 5h".into(),
        "gemini-weekly" => "Gemini semana".into(),
        "gemini-argon-wtu-weekly" => "Argon semana".into(),
        label => label.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_actual_usage_bucket_shape() {
        let source = r#"{"command":{"data":{"groups":[{"name":"Gemini Models","buckets":[{"id":"gemini-weekly","remaining_fraction":0.6039791703,"reset_time":"2026-12-13T09:05:09Z"},{"id":"gemini-5h","remaining_fraction":0.8021796942,"reset_time":"2026-12-07T20:22:36Z"}]}]}}}"#;
        let parsed: Value = serde_json::from_str(source).unwrap();
        let buckets = parsed
            .pointer("/command/data/groups/0/buckets")
            .unwrap()
            .as_array()
            .unwrap();
        let used = (1.0 - buckets[0]["remaining_fraction"].as_f64().unwrap()) * 100.0;
        assert!((used - 39.602).abs() < 0.01);
        let group = &parsed["command"]["data"]["groups"][0];
        assert_eq!(agy_label(&buckets[0], group), "Gemini semana");
        assert_eq!(agy_label(&buckets[1], group), "Gemini 5h");
        assert_eq!(
            agy_label(&serde_json::json!({"id":"gemini-argon-wtu-weekly"}), group),
            "Argon semana"
        );
        assert_eq!(
            agy_label(&serde_json::json!({"id":"3p-weekly"}), group),
            "Claude (en agy)"
        );
        assert_eq!(
            agy_label(
                &serde_json::json!({"id":"provider-3p-weekly"}),
                &serde_json::json!({})
            ),
            "Claude (en agy)"
        );
    }

    #[test]
    fn third_party_claude_bucket_does_not_make_antigravity_critical() {
        let mut result = agent(
            "agy",
            "Antigravity",
            "gratis",
            "agy".into(),
            vec![
                window("Claude (en agy)".into(), 98.0, None),
                window("Gemini semana".into(), 42.0, None),
            ],
            Vec::new(),
            Vec::new(),
            "",
            "test".into(),
        );
        apply_gemini_health(&mut result);
        assert_eq!(result.health, Health::Ok);
        assert_eq!(result.windows[0].label, "Gemini semana");
        assert_eq!(result.windows[1].label, "Claude (en agy)");
    }
}
