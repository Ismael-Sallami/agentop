use std::env;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct Config {
    pub claude_dirs: Vec<PathBuf>,
    pub claude_snapshot: PathBuf,
    pub codex_dir: PathBuf,
    pub gemini_dir: PathBuf,
    pub opencode_bin: PathBuf,
    pub copilot_dir: PathBuf,
    pub router_dir: Option<PathBuf>,
    pub copilot_monthly_credits: u32,
    pub process_names: Vec<String>,
}

impl Config {
    pub fn load() -> Result<Self, String> {
        let home = home_dir();
        let mut config = Self::defaults(&home);
        let path = env::var_os("AGENTOP_CONFIG")
            .map(PathBuf::from)
            .map(|path| expand_path(path, &home))
            .unwrap_or_else(|| home.join(".config/agentop/config.toml"));
        if path.exists() {
            let contents = fs::read_to_string(&path)
                .map_err(|error| format!("no se pudo leer {}: {error}", path.display()))?;
            config.apply(&contents, &home)?;
        }
        config.router_dir = config.router_dir.filter(|path| path.is_dir());
        Ok(config)
    }

    fn defaults(home: &Path) -> Self {
        let router = home.join(".cache/agy-delegate");
        Self {
            claude_dirs: vec![home.join(".claude")],
            claude_snapshot: home.join(".cache/claude-usage/latest.json"),
            codex_dir: home.join(".codex"),
            gemini_dir: home.join(".gemini"),
            opencode_bin: PathBuf::from("opencode"),
            copilot_dir: home.join(".copilot"),
            router_dir: router.is_dir().then_some(router),
            copilot_monthly_credits: 200,
            process_names: [
                "claude", "copilot", "codex", "agy", "opencode", "gemini", "aider",
            ]
            .into_iter()
            .map(str::to_owned)
            .collect(),
        }
    }

    fn apply(&mut self, source: &str, home: &Path) -> Result<(), String> {
        for (index, line) in source.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((key, raw)) = line.split_once('=') else {
                return Err(format!("config inválida en línea {}: falta '='", index + 1));
            };
            let key = key.trim();
            let raw = raw.trim();
            match key {
                "claude_dirs" => {
                    self.claude_dirs = parse_array(raw, key, index)?
                        .into_iter()
                        .map(|value| expand_path(PathBuf::from(value), home))
                        .collect();
                }
                "claude_snapshot" => self.claude_snapshot = parse_path(raw, key, index, home)?,
                "codex_dir" => self.codex_dir = parse_path(raw, key, index, home)?,
                "gemini_dir" => self.gemini_dir = parse_path(raw, key, index, home)?,
                "opencode_bin" => self.opencode_bin = parse_path(raw, key, index, home)?,
                "copilot_dir" => self.copilot_dir = parse_path(raw, key, index, home)?,
                "router_dir" => {
                    self.router_dir = Some(parse_path(raw, key, index, home)?);
                }
                "copilot_monthly_credits" => {
                    self.copilot_monthly_credits = raw.parse().map_err(|_| {
                        format!(
                            "config inválida en línea {}: {key} debe ser un entero",
                            index + 1
                        )
                    })?;
                }
                "process_names" => {
                    self.process_names = parse_array(raw, key, index)?
                        .into_iter()
                        .map(|name| name.to_ascii_lowercase())
                        .filter(|name| !name.is_empty())
                        .collect();
                }
                _ => return Err(format!("clave desconocida en línea {}: {key}", index + 1)),
            }
        }
        Ok(())
    }
}

fn home_dir() -> PathBuf {
    env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

fn expand_path(path: PathBuf, home: &Path) -> PathBuf {
    match path.to_str() {
        Some("~") => home.to_path_buf(),
        Some(value) if value.starts_with("~/") => home.join(&value[2..]),
        _ => path,
    }
}

fn parse_path(raw: &str, key: &str, index: usize, home: &Path) -> Result<PathBuf, String> {
    let value = parse_string(raw, key, index)?;
    Ok(expand_path(PathBuf::from(value), home))
}

fn parse_string(raw: &str, key: &str, index: usize) -> Result<String, String> {
    raw.strip_prefix('"')
        .and_then(|value| value.strip_suffix('"'))
        .map(str::to_owned)
        .ok_or_else(|| {
            format!(
                "config inválida en línea {}: {key} debe ser una cadena entre comillas",
                index + 1
            )
        })
}

fn parse_array(raw: &str, key: &str, index: usize) -> Result<Vec<String>, String> {
    let Some(inner) = raw
        .strip_prefix('[')
        .and_then(|value| value.strip_suffix(']'))
    else {
        return Err(format!(
            "config inválida en línea {}: {key} debe ser una lista",
            index + 1
        ));
    };
    inner
        .split(',')
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| parse_string(value, key, index))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_paths_lists_and_monthly_credit_limit() {
        let home = Path::new("/tmp/config-home");
        let mut config = Config::defaults(home);
        config
            .apply(
                "claude_dirs = [\"~/.claude\", \"~/sessions\"]\nclaude_snapshot = \"~/usage.json\"\ncopilot_monthly_credits = 450\nprocess_names = [\"claude\", \"custom-agent\"]",
                home,
            )
            .unwrap();

        assert_eq!(
            config.claude_dirs,
            [home.join(".claude"), home.join("sessions")]
        );
        assert_eq!(config.claude_snapshot, home.join("usage.json"));
        assert_eq!(config.copilot_monthly_credits, 450);
        assert_eq!(config.process_names, ["claude", "custom-agent"]);
    }

    #[test]
    fn rejects_unknown_keys_instead_of_silently_ignoring_typos() {
        let home = Path::new("/tmp/config-home");
        let mut config = Config::defaults(home);
        assert!(config.apply("copilot_monthy_credits = 400", home).is_err());
    }
}
