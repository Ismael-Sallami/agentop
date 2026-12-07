use crate::collect::{running_jobs, RunningJob};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

const CLOCK_TICKS_PER_SECOND: f64 = 100.0;

#[derive(Clone, Debug)]
pub struct ProcessEntry {
    pub id: String,
    pub agent: String,
    pub pid: u32,
    pub cpu_pct: f64,
    pub rss_kib: u64,
    pub uptime_secs: u64,
    pub cwd: String,
    pub task: String,
    pub child_count: usize,
}

#[derive(Clone, Debug, Default)]
pub struct ProcessSnapshot {
    pub processes: Vec<ProcessEntry>,
    pub memory_total_kib: u64,
    pub cpu_capacity_pct: f64,
    pub router_jobs: Vec<RunningJob>,
    pub router_enabled: bool,
}

#[derive(Default)]
pub struct ProcMonitor {
    previous_process_ticks: HashMap<u32, u64>,
    previous_system_ticks: Option<u64>,
}

impl ProcMonitor {
    pub fn sample(&mut self, names: &[String], router_dir: Option<&Path>) -> ProcessSnapshot {
        let system_ticks = read_system_ticks();
        let cpu_count = read_cpu_count();
        let uptime = read_system_uptime();
        let memory_total_kib = read_memory_total();
        let processes = read_processes(names, uptime);
        let mut roots = processes
            .values()
            .filter(|process| process.agent_id.is_some())
            .map(|process| process.pid)
            .collect::<Vec<_>>();
        roots.sort_unstable();
        let root_set = roots.iter().copied().collect::<HashSet<_>>();
        let mut groups = HashMap::<u32, Vec<&RawProcess>>::new();
        for process in processes.values() {
            if let Some(root_pid) = root_ancestor(process, &processes, &root_set) {
                groups.entry(root_pid).or_default().push(process);
            }
        }

        let mut entries = Vec::new();
        for root_pid in roots {
            let Some(root) = processes.get(&root_pid) else {
                continue;
            };
            let group = groups.get(&root_pid).cloned().unwrap_or_default();
            let delta_process = group
                .iter()
                .filter_map(|process| {
                    self.previous_process_ticks
                        .get(&process.pid)
                        .map(|previous| process.cpu_ticks.saturating_sub(*previous))
                })
                .fold(0u64, u64::saturating_add);
            let cpu_pct = match (self.previous_system_ticks, system_ticks) {
                (Some(previous), Some(current)) if current > previous => {
                    delta_process as f64 / (current - previous) as f64 * cpu_count as f64 * 100.0
                }
                _ => 0.0,
            };
            let rss_kib = group
                .iter()
                .map(|process| process.rss_kib)
                .fold(0u64, u64::saturating_add);
            let agent_id = root.agent_id.as_deref().unwrap_or("agent");
            entries.push(ProcessEntry {
                id: agent_id.to_owned(),
                agent: display_agent(agent_id),
                pid: root.pid,
                cpu_pct,
                rss_kib,
                uptime_secs: root.uptime_secs,
                cwd: root.cwd.clone(),
                task: task_from_args(&root.args),
                child_count: group.len().saturating_sub(1),
            });
        }

        self.previous_process_ticks = processes
            .values()
            .map(|process| (process.pid, process.cpu_ticks))
            .collect();
        self.previous_system_ticks = system_ticks;
        ProcessSnapshot {
            processes: entries,
            memory_total_kib,
            cpu_capacity_pct: cpu_count as f64 * 100.0,
            router_jobs: router_dir.map(running_jobs).unwrap_or_default(),
            router_enabled: router_dir.is_some(),
        }
    }
}

#[derive(Debug)]
struct ParsedStat {
    ppid: u32,
    cpu_ticks: u64,
    start_ticks: u64,
}

#[derive(Debug)]
struct RawProcess {
    pid: u32,
    ppid: u32,
    cpu_ticks: u64,
    rss_kib: u64,
    uptime_secs: u64,
    args: Vec<String>,
    agent_id: Option<String>,
    cwd: String,
}

fn read_processes(names: &[String], system_uptime: f64) -> HashMap<u32, RawProcess> {
    let names = names
        .iter()
        .map(|name| normalize_name(name))
        .collect::<HashSet<_>>();
    let mut processes = HashMap::new();
    let Ok(entries) = fs::read_dir("/proc") else {
        return processes;
    };
    for entry in entries.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<u32>().ok())
        else {
            continue;
        };
        let process_dir = entry.path();
        let Ok(stat_line) = fs::read_to_string(process_dir.join("stat")) else {
            continue;
        };
        let Some(stat) = parse_stat_line(&stat_line) else {
            continue;
        };
        let args = fs::read(process_dir.join("cmdline"))
            .map(|bytes| {
                bytes
                    .split(|byte| *byte == 0)
                    .filter(|part| !part.is_empty())
                    .map(|part| String::from_utf8_lossy(part).into_owned())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let executable = fs::read_link(process_dir.join("exe"))
            .ok()
            .and_then(|path| {
                path.file_name()
                    .map(|name| name.to_string_lossy().into_owned())
            });
        let argv0 = args
            .first()
            .and_then(|arg| Path::new(arg).file_name())
            .map(|name| name.to_string_lossy().into_owned());
        let agent_id = [executable.as_deref(), argv0.as_deref()]
            .into_iter()
            .flatten()
            .map(normalize_name)
            .find(|name| names.contains(name));
        let uptime_secs =
            (system_uptime - stat.start_ticks as f64 / CLOCK_TICKS_PER_SECOND).max(0.0) as u64;
        let rss_kib = read_rss(&process_dir.join("status"));
        let cwd = fs::read_link(process_dir.join("cwd"))
            .map(|path| shorten_home(&path))
            .unwrap_or_else(|_| "?".into());
        processes.insert(
            pid,
            RawProcess {
                pid,
                ppid: stat.ppid,
                cpu_ticks: stat.cpu_ticks,
                rss_kib,
                uptime_secs,
                args,
                agent_id,
                cwd,
            },
        );
    }
    processes
}

fn root_ancestor<'a>(
    process: &'a RawProcess,
    processes: &'a HashMap<u32, RawProcess>,
    roots: &HashSet<u32>,
) -> Option<u32> {
    let mut current = process.pid;
    let mut seen = HashSet::new();
    while seen.insert(current) {
        if roots.contains(&current) {
            return Some(current);
        }
        let parent = processes.get(&current)?.ppid;
        if parent == current || parent == 0 {
            return None;
        }
        current = parent;
    }
    None
}

fn parse_stat_line(line: &str) -> Option<ParsedStat> {
    let open = line.find('(')?;
    let close = line.rfind(')')?;
    if close <= open {
        return None;
    }
    let values = line
        .get(close + 1..)?
        .split_whitespace()
        .collect::<Vec<_>>();
    Some(ParsedStat {
        ppid: values.get(1)?.parse().ok()?,
        cpu_ticks: values
            .get(11)?
            .parse::<u64>()
            .ok()?
            .saturating_add(values.get(12)?.parse().ok()?),
        start_ticks: values.get(19)?.parse().ok()?,
    })
}

fn task_from_args(args: &[String]) -> String {
    let prompt = args.iter().enumerate().find_map(|(index, arg)| {
        if matches!(arg.as_str(), "-p" | "--prompt" | "exec") {
            args.get(index + 1).cloned()
        } else {
            arg.strip_prefix("--prompt=").map(str::to_owned)
        }
    });
    prompt
        .map(|task| task.chars().take(60).collect())
        .filter(|task: &String| !task.trim().is_empty())
        .unwrap_or_else(|| "interactivo".into())
}

fn normalize_name(name: &str) -> String {
    Path::new(name)
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .trim_end_matches(".exe")
        .to_ascii_lowercase()
}

fn display_agent(id: &str) -> String {
    match id {
        "claude" => "Claude".into(),
        "copilot" => "Copilot".into(),
        "codex" => "Codex".into(),
        "agy" => "Antigravity".into(),
        "opencode" => "OpenCode".into(),
        "gemini" => "Gemini".into(),
        "aider" => "Aider".into(),
        other => other.to_owned(),
    }
}

fn read_rss(path: &Path) -> u64 {
    fs::read_to_string(path)
        .ok()
        .and_then(|text| {
            text.lines()
                .find(|line| line.starts_with("VmRSS:"))
                .and_then(|line| line.split_whitespace().nth(1))
                .and_then(|value| value.parse::<u64>().ok())
        })
        .unwrap_or(0)
}

fn read_system_ticks() -> Option<u64> {
    let text = fs::read_to_string("/proc/stat").ok()?;
    let line = text.lines().find(|line| line.starts_with("cpu "))?;
    Some(
        line.split_whitespace()
            .skip(1)
            .take(8)
            .filter_map(|value| value.parse::<u64>().ok())
            .fold(0u64, u64::saturating_add),
    )
}

fn read_cpu_count() -> usize {
    fs::read_to_string("/proc/stat")
        .map(|text| {
            text.lines()
                .filter(|line| {
                    line.strip_prefix("cpu").is_some_and(|suffix| {
                        suffix.chars().next().is_some_and(|ch| ch.is_ascii_digit())
                    })
                })
                .count()
                .max(1)
        })
        .unwrap_or(1)
}

fn read_system_uptime() -> f64 {
    fs::read_to_string("/proc/uptime")
        .ok()
        .and_then(|text| text.split_whitespace().next()?.parse().ok())
        .unwrap_or(0.0)
}

fn read_memory_total() -> u64 {
    fs::read_to_string("/proc/meminfo")
        .ok()
        .and_then(|text| {
            text.lines()
                .find(|line| line.starts_with("MemTotal:"))
                .and_then(|line| line.split_whitespace().nth(1))
                .and_then(|value| value.parse().ok())
        })
        .unwrap_or(0)
}

fn shorten_home(path: &Path) -> String {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    home.as_deref()
        .and_then(|home| path.strip_prefix(home).ok())
        .map(|relative| format!("~/{}", relative.display()))
        .unwrap_or_else(|| path.display().to_string())
}

pub fn print_text(snapshot: &ProcessSnapshot) {
    println!(
        "{:<18} {:>7} {:>7} {:>9} {:>10}  {:<24} TAREA",
        "AGENTE", "PID", "CPU %", "RAM MiB", "TIEMPO", "CWD"
    );
    for process in &snapshot.processes {
        println!(
            "{:<18} {:>7} {:>6.1}% {:>8.1} {:>10}  {:<24} {}",
            process.agent,
            process.pid,
            process.cpu_pct,
            process.rss_kib as f64 / 1024.0,
            format_duration(process.uptime_secs),
            process.cwd,
            process.task,
        );
    }
    if snapshot.router_enabled {
        println!("\nTrabajos del router en curso");
        if snapshot.router_jobs.is_empty() {
            println!("sin trabajos en curso");
        } else {
            for job in &snapshot.router_jobs {
                println!("{} · {} min", job.backend, job.minutes);
            }
        }
    }
}

pub fn format_duration(seconds: u64) -> String {
    let days = seconds / 86_400;
    let hours = (seconds % 86_400) / 3_600;
    let minutes = (seconds % 3_600) / 60;
    if days > 0 {
        format!("{days}d {hours}h")
    } else if hours > 0 {
        format!("{hours}h {minutes}m")
    } else {
        format!("{minutes}m")
    }
}

pub fn kilobytes_as_mib(value: u64) -> f64 {
    value as f64 / 1024.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_proc_stat_fields_with_parentheses_in_the_command_name() {
        let parsed = parse_stat_line(
            "4242 (claude (worker)) S 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20",
        )
        .unwrap();
        assert_eq!(parsed.ppid, 1);
        assert_eq!(parsed.cpu_ticks, 23);
        assert_eq!(parsed.start_ticks, 19);
    }

    #[test]
    fn extracts_prompt_after_supported_flags_and_truncates_to_sixty_characters() {
        let task = task_from_args(&["claude".into(), "--prompt".into(), "x".repeat(65)]);
        assert_eq!(task.chars().count(), 60);
        assert_eq!(
            task_from_args(&["opencode".into(), "exec".into(), "fix build".into()]),
            "fix build"
        );
        assert_eq!(task_from_args(&["claude".into()]), "interactivo");
    }
}
