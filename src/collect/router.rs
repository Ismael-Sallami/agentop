use super::*;
use crate::model::{Collector, Health, Metric};
use chrono::{NaiveDateTime, TimeZone};
use std::collections::{BTreeMap, BTreeSet};

pub struct Router;

#[derive(Clone, Debug)]
pub struct RunningJob {
    pub backend: String,
    pub minutes: u64,
}

pub fn running_jobs(router_root: &Path) -> Vec<RunningJob> {
    let now = Local::now();
    walk_files(&router_root.join("jobs"))
        .into_iter()
        .filter(|path| path.file_name().and_then(|name| name.to_str()) == Some("backends.log"))
        .filter_map(|path| {
            let text = read_tail_text(&path, 64 * 1024).ok()?;
            if parse_job_status(&text).is_some() {
                return None;
            }
            let backend = text.lines().rev().find_map(|line| {
                parse_backend_status(&line.split_whitespace().collect::<Vec<_>>())
                    .map(|(_, backend)| backend.to_owned())
            })?;
            let started = job_time(&path).or_else(|| modified_at(&path))?;
            Some(RunningJob {
                backend,
                minutes: now.signed_duration_since(started).num_minutes().max(0) as u64,
            })
        })
        .collect()
}

impl Collector for Router {
    fn id(&self) -> &'static str {
        "router"
    }

    fn collect(&self, config: &crate::config::Config) -> Option<Agent> {
        let router_root = config.router_dir.as_ref()?;
        if !router_root.is_dir() {
            return None;
        }
        let jobs_root = router_root.join("jobs");
        let cooldown_root = router_root.join("cooldown");
        let now = Local::now();
        let month = now.format("%Y%m").to_string();
        let all_logs = walk_files(&jobs_root)
            .into_iter()
            .filter(|path| path.file_name().and_then(|name| name.to_str()) == Some("backends.log"))
            .collect::<Vec<_>>();
        let mut daily = day_buckets();
        let mut today = 0u64;
        let mut weekly = 0u64;
        let mut success = 0u64;
        let mut failed = 0u64;
        let mut jobs_this_month = 0u64;
        let mut backends = BTreeSet::new();
        for file in &all_logs {
            let Some(job_time) = job_time(file) else {
                continue;
            };
            if job_time.format("%Y%m").to_string() == month {
                jobs_this_month = jobs_this_month.saturating_add(1);
            }
            let age_days = (now.date_naive() - job_time.date_naive()).num_days();
            if !(0..7).contains(&age_days) && job_time.format("%Y%m").to_string() != month {
                continue;
            }
            if let Ok(text) = fs::read_to_string(file) {
                if (0..7).contains(&age_days) {
                    let index = 6 - age_days as usize;
                    daily[index] = daily[index].saturating_add(1);
                    weekly = weekly.saturating_add(1);
                    if age_days == 0 {
                        today = today.saturating_add(1);
                    }
                }
                if job_time.format("%Y%m").to_string() == month {
                    match parse_job_status(&text) {
                        Some(BackendStatus::Ok) => success = success.saturating_add(1),
                        Some(BackendStatus::Fail) => failed = failed.saturating_add(1),
                        None => {}
                    }
                }
                for line in text.lines() {
                    let fields = line.split_whitespace().collect::<Vec<_>>();
                    if let Some((_, backend)) = parse_backend_status(&fields) {
                        backends.insert(backend.to_owned());
                    }
                }
            }
        }

        let mut cooldowns = BTreeMap::<String, DateTime<Local>>::new();
        if let Ok(entries) = fs::read_dir(&cooldown_root) {
            for entry in entries.flatten() {
                let path = entry.path();
                if !path.is_file() {
                    continue;
                }
                let Some(modified) = modified_at(&path) else {
                    continue;
                };
                let until = modified + chrono::Duration::hours(12);
                if until > now {
                    let name = path
                        .file_name()
                        .and_then(|name| name.to_str())
                        .unwrap_or("backend");
                    cooldowns.insert(name.to_owned(), until);
                }
            }
        }

        if all_logs.is_empty() && cooldowns.is_empty() {
            return Some(error_agent_with_source(
                "router",
                "no hay backends.log ni backends en cooldown",
                "comprueba los directorios jobs y cooldown del router configurado",
                display_path(router_root),
            ));
        }
        let known_backends = backends
            .iter()
            .chain(cooldowns.keys())
            .collect::<BTreeSet<_>>();
        let all_cooling = !known_backends.is_empty()
            && known_backends
                .iter()
                .all(|backend| cooldowns.contains_key(*backend));
        let available = backends
            .iter()
            .filter(|backend| !cooldowns.contains_key(*backend))
            .cloned()
            .collect::<Vec<_>>();
        let cooldown_text = cooldowns
            .iter()
            .map(|(name, until)| format!("{name}: {}", until.format("%Y-%m-%d %H:%M")))
            .collect::<Vec<_>>()
            .join("; ");
        let mut metrics = vec![
            Metric {
                label: "Trabajos hoy".into(),
                value: today.to_string(),
            },
            Metric {
                label: "Trabajos 7 d".into(),
                value: weekly.to_string(),
            },
            Metric {
                label: "Trabajos mes".into(),
                value: jobs_this_month.to_string(),
            },
            Metric {
                label: "Trabajos OK (mes)".into(),
                value: success.to_string(),
            },
            Metric {
                label: "Trabajos FAIL (mes)".into(),
                value: failed.to_string(),
            },
            Metric {
                label: "Backends gratis disponibles".into(),
                value: available.join(", "),
            },
        ];
        if !cooldown_text.is_empty() {
            metrics.push(Metric {
                label: "Cooldown hasta".into(),
                value: cooldown_text,
            });
        }
        let mut result = agent(
            "router",
            "Router de agentes",
            "gratis",
            format!(
                "{}; {}",
                display_path(&jobs_root),
                display_path(&cooldown_root)
            ),
            Vec::new(),
            metrics,
            daily,
            "trabajos",
            format!(
                "Backends medidos: {}; enfriando: {}.",
                backends.len(),
                cooldowns.len()
            ),
        );
        if all_cooling {
            result.health = Health::Cooldown;
        }
        Some(result)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BackendStatus {
    Ok,
    Fail,
}

fn parse_backend_status<'a>(fields: &[&'a str]) -> Option<(BackendStatus, &'a str)> {
    match fields {
        [status, backend, ..] if status.eq_ignore_ascii_case("OK") => {
            Some((BackendStatus::Ok, backend))
        }
        [status, backend, ..] if status.eq_ignore_ascii_case("FAIL") => {
            Some((BackendStatus::Fail, backend))
        }
        _ => None,
    }
}

fn parse_job_status(text: &str) -> Option<BackendStatus> {
    let line = text.lines().rev().find(|line| !line.trim().is_empty())?;
    let fields = line.split_whitespace().collect::<Vec<_>>();
    if parse_backend_status(&fields).is_some() {
        return None;
    }
    let lower = line.to_ascii_lowercase();
    if let Some(index) = lower.find("status") {
        return parse_status_token(&line[index + "status".len()..]);
    }
    parse_status_token(line)
}

fn parse_status_token(value: &str) -> Option<BackendStatus> {
    value
        .split(|character: char| !character.is_ascii_alphanumeric())
        .find_map(|token| match token.to_ascii_uppercase().as_str() {
            "OK" => Some(BackendStatus::Ok),
            "FAIL" => Some(BackendStatus::Fail),
            _ => None,
        })
}

pub(super) fn job_time(path: &std::path::Path) -> Option<DateTime<Local>> {
    let dirname = path.parent()?.file_name()?.to_str()?;
    let prefix = dirname.get(..15)?;
    let timestamp = NaiveDateTime::parse_from_str(prefix, "%Y%m%d-%H%M%S").ok()?;
    Local.from_local_datetime(&timestamp).single()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_real_router_backend_log_lines() {
        let ok = parse_backend_status(&["OK", "gh-copilot", "450s"]).unwrap();
        assert!(matches!(ok.0, BackendStatus::Ok));
        assert_eq!(ok.1, "gh-copilot");
        let fail = parse_backend_status(&["FAIL", "gh-copilot", "rc=1", "30s"]).unwrap();
        assert!(matches!(fail.0, BackendStatus::Fail));
        assert_eq!(fail.1, "gh-copilot");
    }

    #[test]
    fn parses_job_time_from_directory_name() {
        let path = std::path::Path::new("/jobs/20261207-201150-code-87799/backends.log");
        assert_eq!(
            job_time(path).unwrap().format("%Y%m%d-%H%M%S").to_string(),
            "20261207-201150"
        );
    }

    #[test]
    fn counts_one_final_status_per_job() {
        assert!(matches!(
            parse_job_status("OK gh-copilot 450s\nFAIL gemini 30s\nStatus: OK"),
            Some(BackendStatus::Ok)
        ));
        assert!(matches!(
            parse_job_status("OK gh-copilot 450s\nFAIL gemini 30s\nFAIL"),
            Some(BackendStatus::Fail)
        ));
        assert_eq!(parse_job_status("OK gh-copilot 450s\nnotes"), None);
        assert_eq!(parse_job_status("FAIL gh-copilot 30s"), None);
        assert_eq!(parse_job_status("OK gh-copilot 450s"), None);
        assert!(matches!(
            parse_job_status("Task finished with status: OK"),
            Some(BackendStatus::Ok)
        ));
    }
}
