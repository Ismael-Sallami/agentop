use super::*;
use crate::model::{Collector, Metric};
use std::cmp::Reverse;

pub struct OpenCode;

#[derive(Clone, Default)]
struct Stats {
    input: u64,
    output: u64,
    input_display: String,
    output_display: String,
    messages: u64,
    cost: Option<String>,
    models: Vec<(String, u64)>,
}

impl Collector for OpenCode {
    fn id(&self) -> &'static str {
        "opencode"
    }

    fn collect(&self, config: &crate::config::Config) -> Option<Agent> {
        let program = config.opencode_bin.to_str().unwrap_or("opencode");
        let output = match run(program, &["stats", "--days", "7", "--models"], 10) {
            Ok(output) => output,
            Err(error) => {
                return Some(error_agent(
                    "opencode",
                    &error,
                    "revisa que opencode esté instalado y en PATH",
                ))
            }
        };
        if command_missing(&output) {
            return None;
        }
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let cause = if stderr.trim().is_empty() {
                format!("opencode stats terminó con código {}", output.status)
            } else {
                stderr.trim().to_owned()
            };
            return Some(error_agent(
                "opencode",
                &cause,
                "ejecuta `opencode stats --days 7 --models` y revisa el almacenamiento local",
            ));
        }
        let latest = parse_stats(&String::from_utf8_lossy(&output.stdout));
        if latest.input == 0
            && latest.output == 0
            && latest.messages == 0
            && latest.models.is_empty()
            && latest.cost.is_none()
        {
            return Some(error_agent(
                "opencode",
                "no se pudieron interpretar tokens de la tabla stats",
                "revisa el formato de `opencode stats --days 7 --models`",
            ));
        }
        let mut metrics = vec![
            Metric {
                label: "Tokens entrada (7 d)".into(),
                value: if latest.input_display.is_empty() {
                    latest.input.to_string()
                } else {
                    latest.input_display.clone()
                },
            },
            Metric {
                label: "Tokens salida (7 d)".into(),
                value: if latest.output_display.is_empty() {
                    latest.output.to_string()
                } else {
                    latest.output_display.clone()
                },
            },
            Metric {
                label: "Mensajes (7 d)".into(),
                value: latest.messages.to_string(),
            },
        ];
        if let Some(cost) = &latest.cost {
            metrics.push(Metric {
                label: "Coste (7 d)".into(),
                value: cost.clone(),
            });
        }
        let top = latest
            .models
            .iter()
            .take(3)
            .map(|(name, _)| name.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        if !top.is_empty() {
            metrics.push(Metric {
                label: "Modelos principales".into(),
                value: top,
            });
        }
        Some(agent(
            "opencode",
            "OpenCode",
            "local",
            format!("{} stats --days 7 --models", config.opencode_bin.display()),
            Vec::new(),
            metrics,
            Vec::new(),
            "tokens",
            "El comando de estadísticas no ofrece desglose diario; se muestra uso medido de 7 días.".into(),
        ))
    }
}

fn parse_stats(text: &str) -> Stats {
    let mut stats = Stats::default();
    let mut in_models = false;
    let mut current_model: Option<String> = None;
    let mut model_messages = 0u64;
    let mut model_tokens = 0u64;
    for line in text.lines() {
        let content = line
            .split('│')
            .map(str::trim)
            .filter(|cell| !cell.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        if content.is_empty() {
            continue;
        }
        let lower = content.to_lowercase();
        if lower.contains("model usage") {
            in_models = true;
            continue;
        }
        if !in_models {
            if content
                .split_whitespace()
                .next()
                .is_some_and(|first| first.contains('/'))
            {
                in_models = true;
                current_model = Some(content);
                continue;
            }
            if let Some(value) = value_after(&content, "Total Cost") {
                stats.cost = Some(value.to_owned());
            } else if let Some(value) = value_after(&content, "Messages") {
                stats.messages = parse_count(value);
            } else if let Some(value) = value_after(&content, "Input") {
                stats.input = parse_count(value);
                stats.input_display = value.split_whitespace().next().unwrap_or(value).to_owned();
            } else if let Some(value) = value_after(&content, "Output") {
                stats.output = parse_count(value);
                stats.output_display = value.split_whitespace().next().unwrap_or(value).to_owned();
            }
            continue;
        }

        if content.contains('/')
            && !lower.starts_with("input")
            && !lower.starts_with("output")
            && !lower.starts_with("messages")
            && !lower.starts_with("cache")
            && !lower.starts_with("cost")
        {
            if let Some(name) = current_model.take() {
                stats.models.push((name, model_messages.max(model_tokens)));
            }
            current_model = Some(content);
            model_messages = 0;
            model_tokens = 0;
        } else if let Some(value) = value_after(&content, "Messages") {
            model_messages = parse_count(value);
        } else if let Some(value) = value_after(&content, "Input Tokens") {
            model_tokens = model_tokens.saturating_add(parse_count(value));
        } else if let Some(value) = value_after(&content, "Output Tokens") {
            model_tokens = model_tokens.saturating_add(parse_count(value));
        }
    }
    if let Some(name) = current_model {
        stats.models.push((name, model_messages.max(model_tokens)));
    }
    stats.models.sort_by_key(|model| Reverse(model.1));
    stats
}

fn value_after<'a>(line: &'a str, label: &str) -> Option<&'a str> {
    let value = line.get(..label.len())?;
    if !value.eq_ignore_ascii_case(label) {
        return None;
    }
    let rest = line[label.len()..].trim();
    (!rest.is_empty()).then_some(rest)
}

fn parse_count(value: &str) -> u64 {
    let compact = value
        .split_whitespace()
        .next()
        .unwrap_or("")
        .replace([',', ' '], "")
        .to_lowercase();
    let (number, multiplier) = if let Some(value) = compact.strip_suffix('k') {
        (value, 1_000.0)
    } else if let Some(value) = compact.strip_suffix('m') {
        (value, 1_000_000.0)
    } else if let Some(value) = compact.strip_suffix('b') {
        (value, 1_000_000_000.0)
    } else {
        (compact.as_str(), 1.0)
    };
    number
        .parse::<f64>()
        .map(|number| (number * multiplier) as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_real_opencode_stats_table_output() {
        assert_eq!(parse_count("6.9M"), 6_900_000);
        let source = "┌────────────────────────────────────────────────────────┐\n\
│                       OVERVIEW                         │\n\
├────────────────────────────────────────────────────────┤\n\
│Sessions                                             77 │\n\
│Messages                                          1,178 │\n\
│Days                                                  7 │\n\
└────────────────────────────────────────────────────────┘\n\
\n\
┌────────────────────────────────────────────────────────┐\n\
│                    COST & TOKENS                       │\n\
├────────────────────────────────────────────────────────┤\n\
│Total Cost                                        $0.89 │\n\
│Avg Cost/Day                                      $0.13 │\n\
│Avg Tokens/Session                                 1.3M │\n\
│Median Tokens/Session                             65.0K │\n\
│Input                                              6.9M │\n\
│Output                                           390.3K │\n\
│Cache Read                                        92.0M │\n\
│Cache Write                                           0 │\n\
└────────────────────────────────────────────────────────┘\n\
\n\
┌────────────────────────────────────────────────────────┐\n\
│                      MODEL USAGE                       │\n\
├────────────────────────────────────────────────────────┤\n\
│ nvidia/nvidia/nemotron-3-ultra-550b-a55b               │\n\
│  Messages                                          487 │\n\
│  Input Tokens                                     2.4M │\n\
│  Output Tokens                                  234.4K │\n\
│  Cache Read                                      67.6M │";
        let parsed = parse_stats(source);
        assert_eq!(parsed.input, 6_900_000);
        assert_eq!(parsed.output, 390_300);
        assert_eq!(parsed.input_display, "6.9M");
        assert_eq!(parsed.output_display, "390.3K");
        assert_eq!(parsed.messages, 1_178);
        assert_eq!(parsed.cost.as_deref(), Some("$0.89"));
        assert_eq!(
            parsed.models[0].0,
            "nvidia/nvidia/nemotron-3-ultra-550b-a55b"
        );
        assert_eq!(parsed.models[0].1, 2_634_400);
    }
}
