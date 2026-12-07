mod collect;
mod config;
mod fixture;
mod history;
mod model;
mod pace;
mod procs;
mod ui;

use crate::model::{Agent, Health};
use crate::pace::{Pace, PaceState};
use chrono::{Datelike, Local};
use std::collections::BTreeMap;
use std::io::{self, IsTerminal};
use std::path::PathBuf;

fn main() {
    if let Err(error) = run() {
        eprintln!("agentop: {error}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let mut demo = false;
    let mut once = false;
    let mut json = false;
    let mut dump = false;
    let mut procs_only = false;
    let mut frames_dir = None;
    let mut frame_size = (140, 45);
    let mut frame_size_set = false;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--demo" => demo = true,
            "--once" => once = true,
            "--json" => json = true,
            "--dump" => dump = true,
            "--procs" => procs_only = true,
            "--frames" => {
                let path = args
                    .next()
                    .filter(|value| !value.starts_with("--"))
                    .ok_or_else(|| "--frames requiere un directorio de salida".to_owned())?;
                frames_dir = Some(PathBuf::from(path));
            }
            "--size" => {
                let size = args
                    .next()
                    .filter(|value| !value.starts_with("--"))
                    .ok_or_else(|| "--size requiere dimensiones WxH".to_owned())?;
                frame_size = parse_frame_size(&size)?;
                frame_size_set = true;
            }
            "--help" | "-h" => {
                println!(
                    "agentop [--demo] [--once|--json|--dump|--procs]\n\n\
                           --demo  Usar agentes de ejemplo\n\
                           --once  Mostrar una tabla y salir\n\
                           --json  Emitir agentes y recomendación en JSON\n\
                           --dump  Emitir los datos de los recolectores en JSON\n\
                           --procs Mostrar procesos de agentes y salir\n\
                           --help  Mostrar esta ayuda"
                );
                return Ok(());
            }
            other => return Err(format!("opción desconocida: {other}")),
        }
    }
    if frames_dir.is_some() && !demo {
        return Err("--frames solo se puede usar junto con --demo".into());
    }
    if frame_size_set && frames_dir.is_none() {
        return Err("--size solo se puede usar junto con --frames".into());
    }
    if let Some(directory) = frames_dir {
        if once || json || dump || procs_only {
            return Err("--frames no se puede combinar con modos de salida".into());
        }
        return ui::write_demo_frames(&directory, frame_size.0, frame_size.1);
    }
    if [once, json, dump, procs_only]
        .into_iter()
        .filter(|enabled| *enabled)
        .count()
        > 1
    {
        return Err("--once, --json, --dump y --procs son opciones excluyentes".into());
    }
    let config = config::Config::load()?;

    if procs_only {
        let mut monitor = procs::ProcMonitor::default();
        let _ = monitor.sample(&config.process_names, config.router_dir.as_deref());
        std::thread::sleep(std::time::Duration::from_millis(150));
        let snapshot = monitor.sample(&config.process_names, config.router_dir.as_deref());
        procs::print_text(&snapshot);
        return Ok(());
    }

    if !once && !json && !dump {
        ui::run(demo, config.clone())?;
        return Ok(());
    }

    let agents = if demo {
        fixture::agents()
    } else {
        collect::all(&config)
    };
    let paces = calculate_paces(&agents, demo)?;
    let recommendation = recommendation_with_paces(&agents, &paces);

    if json {
        let agent_values = agents_with_paces(&agents, &paces)?;
        let output = serde_json::json!({
            "agents": agent_values,
            "recommendation": recommendation
        });
        println!(
            "{}",
            serde_json::to_string_pretty(&output)
                .map_err(|error| format!("no se pudo serializar JSON: {error}"))?
        );
    } else if dump {
        println!(
            "{}",
            serde_json::to_string_pretty(&agents)
                .map_err(|error| format!("no se pudo serializar JSON: {error}"))?
        );
    } else if once {
        print_once(
            &agents,
            &paces,
            io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none(),
        );
    }
    Ok(())
}

fn parse_frame_size(value: &str) -> Result<(u16, u16), String> {
    let (width, height) = value
        .split_once('x')
        .ok_or_else(|| "--size requiere dimensiones WxH".to_owned())?;
    let width = width
        .parse::<u16>()
        .map_err(|_| "--size contiene un ancho inválido".to_owned())?;
    let height = height
        .parse::<u16>()
        .map_err(|_| "--size contiene una altura inválida".to_owned())?;
    if width == 0 || height == 0 {
        return Err("--size requiere dimensiones mayores que cero".into());
    }
    Ok((width, height))
}

pub(crate) struct RecommendationInfo {
    pub primary: String,
    pub primary_id: Option<String>,
    pub reason: String,
    pub backups: Vec<(String, String, String)>,
}

pub(crate) type PaceMap = BTreeMap<(String, String), Pace>;

pub(crate) fn calculate_paces(agents: &[Agent], demo: bool) -> Result<PaceMap, String> {
    let now = Local::now();
    let mut paces = PaceMap::new();
    for agent in agents {
        let records = if demo {
            fixture::history_records(&agent.id, now)
        } else {
            crate::history::read_agent(&agent.id)?
        };
        for window in &agent.windows {
            if let Some(pace) = crate::pace::calculate(window, &records, now) {
                paces.insert((agent.id.clone(), window.label.clone()), pace);
            }
        }
    }
    Ok(paces)
}

fn agents_with_paces(agents: &[Agent], paces: &PaceMap) -> Result<Vec<serde_json::Value>, String> {
    agents
        .iter()
        .map(|agent| {
            let mut value = serde_json::to_value(agent)
                .map_err(|error| format!("no se pudo serializar {}: {error}", agent.name))?;
            if let Some(windows) = value
                .get_mut("windows")
                .and_then(serde_json::Value::as_array_mut)
            {
                for (window, serialized) in agent.windows.iter().zip(windows) {
                    let pace = paces.get(&(agent.id.clone(), window.label.clone()));
                    serialized["pace"] = serde_json::to_value(pace)
                        .map_err(|error| format!("no se pudo serializar el ritmo: {error}"))?;
                }
            }
            Ok(value)
        })
        .collect()
}

pub(crate) fn recommendation_details_with_paces(
    agents: &[Agent],
    paces: &PaceMap,
) -> RecommendationInfo {
    // If every measured quota is burning too fast, still pick the best one by the
    // usual order instead of recommending nothing, and say so.
    if recommendation_with_paces(agents, paces) == "Ninguno disponible"
        && recommendation_with_paces(agents, &PaceMap::new()) != "Ninguno disponible"
    {
        let mut info = recommendation_details_inner(agents, &PaceMap::new());
        info.reason = format!("{} · todas van justas: reparte el trabajo", info.reason);
        return info;
    }
    recommendation_details_inner(agents, paces)
}

fn recommendation_details_inner(agents: &[Agent], paces: &PaceMap) -> RecommendationInfo {
    let primary = recommendation_with_paces(agents, paces);
    let mut primary_id = None;
    let mut reason = String::new();

    if let Some(agy) = agents.iter().find(|agent| {
        agent.id == "agy"
            && agent.name == primary
            && agent_is_usable(agent)
            && !agent_no_llega(agent, paces)
    }) {
        if let Some(win) = agy.windows.iter().find(|window| {
            let label = window.label.to_lowercase();
            label.starts_with("gemini")
                && (label.contains("semana") || label.contains("week"))
                && 100.0 - window.used_pct > 10.0
        }) {
            primary_id = Some(agy.id.clone());
            reason = format!("agy: {:.0} % semanal libre", 100.0 - win.used_pct);
        }
    }

    if primary_id.is_none() {
        if let Some(copilot) = agents.iter().find(|agent| {
            agent.id == "copilot"
                && agent.name == primary
                && agent_is_usable(agent)
                && !agent_no_llega(agent, paces)
        }) {
            if let Some((used, limit)) = copilot_credits(copilot) {
                if limit - used > 20.0 {
                    primary_id = Some(copilot.id.clone());
                    reason = format!("copilot: {:.0} créditos libres", limit - used);
                }
            }
        }
    }

    if primary_id.is_none() {
        if let Some(claude) = agents.iter().find(|agent| {
            agent.id.starts_with("claude")
                && agent.name == primary
                && agent_is_usable(agent)
                && has_measured_window(agent)
                && !agent_no_llega(agent, paces)
        }) {
            primary_id = Some(claude.id.clone());
            reason = claude
                .windows
                .first()
                .map(|w| {
                    format!(
                        "claude: {:.0} % {} libre",
                        (100.0 - w.used_pct).clamp(0.0, 100.0),
                        ui::short_window_label(&w.label)
                    )
                })
                .unwrap_or_else(|| "claude: suscripción disponible".into());
        }
    }

    if primary_id.is_none() {
        reason = "sin cuotas medidas disponibles".into();
    }

    // Construimos el orden de reserva (2º, 3º) excluyendo al elegido y a los agentes en fallo/cooldown.
    let priority_order = [
        "agy", "copilot", "claude", "codex", "gemini", "opencode", "router",
    ];
    let mut backups = Vec::new();
    for id in priority_order {
        if primary_id.as_deref() == Some(id) {
            continue;
        }
        let Some(agent) = agents.iter().find(|a| a.id == id) else {
            continue;
        };
        if !agent_is_usable(agent) || agent_no_llega(agent, paces) {
            continue;
        }
        if id == "agy" && !agy_has_weekly(agent) {
            continue;
        }
        if id == "copilot"
            && copilot_credits(agent).is_none_or(|(used, limit)| limit - used <= 20.0)
        {
            continue;
        }
        if id == "router" || (id != "agy" && id != "copilot" && !has_measured_window(agent)) {
            continue;
        }
        let summary =
            if id == "copilot" {
                copilot_credits(agent)
                    .map(|(u, l)| format!("{:.0} créd.", l - u))
                    .unwrap_or_default()
            } else if let Some(w) = agent.windows.iter().find(|window| {
                window.used_pct.is_finite() && (0.0..100.0).contains(&window.used_pct)
            }) {
                let rem = (100.0 - w.used_pct).clamp(0.0, 100.0);
                if rem <= 5.0 {
                    continue;
                }
                format!("{:.0}% {}", rem, ui::short_window_label(&w.label))
            } else {
                continue;
            };
        backups.push((agent.id.clone(), agent.name.clone(), summary));
        if backups.len() >= 2 {
            break;
        }
    }

    RecommendationInfo {
        primary,
        primary_id,
        reason,
        backups,
    }
}

fn agy_has_weekly(agent: &Agent) -> bool {
    agent.windows.iter().any(|window| {
        let label = window.label.to_lowercase();
        label.starts_with("gemini")
            && (label.contains("semana") || label.contains("week"))
            && 100.0 - window.used_pct > 10.0
    })
}

fn copilot_credits(agent: &Agent) -> Option<(f64, f64)> {
    agent
        .metrics
        .iter()
        .find(|metric| metric.label.to_lowercase().contains("crédito"))
        .and_then(|metric| {
            let (used, limit) = metric
                .value
                .split_once('/')
                .unwrap_or((metric.value.as_str(), "200"));
            Some((
                used.trim().parse::<f64>().ok()?,
                limit.trim().parse::<f64>().ok()?,
            ))
        })
}

fn agent_is_usable(agent: &Agent) -> bool {
    !matches!(agent.health, Health::Error | Health::Cooldown)
}

fn has_measured_window(agent: &Agent) -> bool {
    agent
        .windows
        .iter()
        .any(|window| window.used_pct.is_finite() && (0.0..100.0).contains(&window.used_pct))
}

pub(crate) fn pilot_advice(agents: &[Agent], paces: &PaceMap, primary: &str) -> String {
    if primary == "Ninguno disponible" {
        return String::new();
    }

    if let Some((agent, window, pace)) = agents.iter().find_map(|agent| {
        agent.windows.iter().find_map(|window| {
            let pace = paces.get(&(agent.id.clone(), window.label.clone()))?;
            (pace.estado == PaceState::NoLlega).then_some((agent, window, pace))
        })
    }) {
        let reset_day = window
            .resets_at
            .map(|reset| crate::pace::weekday_short(reset.weekday()))
            .unwrap_or_default();
        return format!(
            "{} {} va ×{:.1}: usa {} hasta el {reset_day}",
            agent.name.as_str(),
            ui::short_window_label(&window.label),
            pace.ritmo,
            primary
        );
    }

    if let Some(copilot) = agents.iter().find(|agent| agent.id == "copilot") {
        if copilot.windows.iter().any(|window| {
            paces
                .get(&(copilot.id.clone(), window.label.clone()))
                .is_some_and(|pace| pace.estado == PaceState::Holgado)
        }) {
            if let Some((used, limit)) = copilot_credits(copilot) {
                return format!(
                    "Copilot holgado: te sobran ~{:.0} créditos este mes",
                    limit - used
                );
            }
        }
    }

    String::new()
}

#[cfg(test)]
pub(crate) fn recommendation(agents: &[Agent]) -> String {
    recommendation_with_paces(agents, &PaceMap::new())
}

fn agent_no_llega(agent: &Agent, paces: &PaceMap) -> bool {
    agent.windows.iter().any(|window| {
        if agent.id == "agy" {
            let label = window.label.to_lowercase();
            if !label.starts_with("gemini") {
                return false;
            }
        }
        paces
            .get(&(agent.id.clone(), window.label.clone()))
            .is_some_and(|pace| pace.estado == PaceState::NoLlega)
    })
}

fn recommendation_with_paces(agents: &[Agent], paces: &PaceMap) -> String {
    if let Some(agy) = agents.iter().find(|agent| agent.id == "agy") {
        if agent_is_usable(agy) && agy_has_weekly(agy) && !agent_no_llega(agy, paces) {
            return agy.name.clone();
        }
    }

    if let Some(copilot) = agents.iter().find(|agent| agent.id == "copilot") {
        if agent_is_usable(copilot)
            && !agent_no_llega(copilot, paces)
            && copilot_credits(copilot).is_some_and(|(used, limit)| limit - used > 20.0)
        {
            return copilot.name.clone();
        }
    }

    if let Some(claude) = agents.iter().find(|agent| {
        agent.id.starts_with("claude")
            && agent_is_usable(agent)
            && has_measured_window(agent)
            && !agent_no_llega(agent, paces)
    }) {
        return claude.name.clone();
    }

    "Ninguno disponible".into()
}

fn ansi_fg(rgb: (u8, u8, u8), color: bool) -> String {
    if color {
        format!("\x1b[38;2;{};{};{}m", rgb.0, rgb.1, rgb.2)
    } else {
        String::new()
    }
}

fn horizontal_tank(used_pct: f64, ideal_pct: Option<f64>, width: usize) -> String {
    let used = (used_pct.clamp(0.0, 100.0) / 100.0 * width as f64).round() as usize;
    let ideal = ideal_pct.map(|pct| {
        ((pct.clamp(0.0, 100.0) / 100.0 * width as f64).round() as usize)
            .min(width.saturating_sub(1))
    });
    let mut out = String::with_capacity(width + 2);
    out.push('▕');
    for index in 0..width {
        out.push(if ideal == Some(index) {
            '┃'
        } else if index < used {
            '█'
        } else {
            '░'
        });
    }
    out.push('▏');
    out
}

fn colored_horizontal_tank(
    used_pct: f64,
    ideal_pct: Option<f64>,
    width: usize,
    state: Option<PaceState>,
    color: bool,
) -> String {
    if !color {
        return horizontal_tank(used_pct, ideal_pct, width);
    }
    let used = (used_pct.clamp(0.0, 100.0) / 100.0 * width as f64).round() as usize;
    let ideal = ideal_pct.map(|pct| {
        ((pct.clamp(0.0, 100.0) / 100.0 * width as f64).round() as usize)
            .min(width.saturating_sub(1))
    });
    let green = ansi_fg((78, 227, 154), true);
    let amber = ansi_fg((255, 200, 87), true);
    let red = ansi_fg((255, 92, 122), true);
    let muted = ansi_fg((138, 147, 166), true);
    let reset = "\x1b[0m";
    let over_color = if state == Some(PaceState::NoLlega) {
        &red
    } else {
        &amber
    };
    let mut out = String::new();
    out.push('▕');
    for index in 0..width {
        let (color, symbol) = if ideal == Some(index) {
            (over_color.as_str(), '┃')
        } else if index < used {
            if ideal.is_some_and(|ideal| index >= ideal) {
                (over_color.as_str(), '█')
            } else {
                (green.as_str(), '█')
            }
        } else {
            (muted.as_str(), '░')
        };
        out.push_str(color);
        out.push(symbol);
        out.push_str(reset);
    }
    out.push('▏');
    out
}

fn format_usage_summary(agent: &Agent) -> String {
    if agent.health == Health::Error {
        let clean = agent.note.trim_start_matches(": ").trim();
        return format!("✖ {}", clean);
    }
    let mut parts: Vec<String> = Vec::new();
    let total_7d: u64 = agent.daily.iter().sum();
    if total_7d > 0 && !agent.daily_unit.is_empty() {
        parts.push(format!(
            "{} {} (7d)",
            ui::format_compact_count(total_7d),
            agent.daily_unit
        ));
    }
    for m in agent.metrics.iter().take(3) {
        let label_l = m.label.to_lowercase();
        if label_l.contains("backends gratis") || label_l.contains("cooldown") {
            continue;
        }
        parts.push(format!("{}: {}", m.label, m.value));
        if parts.len() >= 3 {
            break;
        }
    }
    if parts.is_empty() {
        parts.push(agent.note.clone());
    }
    format!("▪ {}", parts.join(" · "))
}

fn print_once(agents: &[Agent], paces: &PaceMap, color: bool) {
    let out = render_once(agents, paces, color);
    print!("{out}");
}

fn render_once(agents: &[Agent], paces: &PaceMap, color: bool) -> String {
    const INNER_W: usize = 94;
    let reset = if color { "\x1b[0m" } else { "" };
    let bold = if color { "\x1b[1m" } else { "" };
    let border_c = ansi_fg((62, 74, 98), color);
    let muted_c = ansi_fg((138, 147, 166), color);
    let text_c = ansi_fg((230, 236, 245), color);
    let title_c = ansi_fg((92, 168, 255), color);
    let green_c = ansi_fg((78, 227, 154), color);
    let amber_c = ansi_fg((255, 200, 87), color);
    let red_c = ansi_fg((255, 92, 122), color);

    let mut buf = String::new();
    let title_plain = " agentop ";
    let dash_fill = INNER_W.saturating_sub(1 + title_plain.chars().count());
    buf.push_str(&format!(
        "{border_c}╭─{reset}{bold}{title_c}{title_plain}{reset}{border_c}{}╮{reset}\n",
        "─".repeat(dash_fill)
    ));

    for agent in agents {
        let agent_c = ansi_fg(ui::mission_control_agent_rgb(&agent.id), color);
        let (dot_c, dot) = if agent.health == Health::Error {
            (&red_c, "✖")
        } else {
            (&agent_c, "●")
        };
        let name = ui::truncate_chars(&agent.name, 19);

        if !agent.windows.is_empty() {
            for (index, window) in agent.windows.iter().enumerate() {
                let pace = paces.get(&(agent.id.clone(), window.label.clone()));
                let ideal = pace.map(|pace| pace.ideal_used_pct);
                let tank = horizontal_tank(window.used_pct, ideal, 14);
                let color_for_window = match pace.map(|pace| pace.estado) {
                    Some(PaceState::NoLlega) => &red_c,
                    Some(PaceState::Quemando) => &amber_c,
                    _ if window.used_pct > 85.0 => &red_c,
                    _ if window.used_pct > 50.0 => &amber_c,
                    _ => &green_c,
                };
                let badge = pace
                    .map(|pace| pace.estado.badge(pace, color))
                    .unwrap_or_else(|| "[--]".into());
                let reset_str = ui::format_reset_short(window.resets_at.as_ref());
                let prefix = if index == 0 {
                    format!(" {dot} {name:<19} ")
                } else {
                    format!("   {:<19} ", "")
                };
                let plain = format!(
                    "{prefix}{:<13} {tank} {:>3.0}% {badge} {reset_str}",
                    ui::truncate_chars(&window.label, 13),
                    window.used_pct.clamp(0.0, 100.0)
                );
                let colored_tank = colored_horizontal_tank(
                    window.used_pct,
                    ideal,
                    14,
                    pace.map(|pace| pace.estado),
                    color,
                );
                let colored = format!(
                    "{}{muted_c}{:<13}{reset} {colored_tank} {bold}{text_c}{:>3.0}%{reset} {color_for_window}{badge}{reset} {text_c}{reset_str}{reset}",
                    if index == 0 {
                        format!(" {dot_c}{dot}{reset} {text_c}{name:<19}{reset} ")
                    } else {
                        format!("   {:<19} ", "")
                    },
                    ui::truncate_chars(&window.label, 13),
                    window.used_pct.clamp(0.0, 100.0)
                );
                let clipped = ui::truncate_chars(&plain, INNER_W);
                buf.push_str(&format!(
                    "{border_c}│{reset}{colored}{}{border_c}│{reset}\n",
                    " ".repeat(INNER_W.saturating_sub(clipped.chars().count()))
                ));
                if let Some(pace) = pace.filter(|pace| pace.estado == PaceState::NoLlega) {
                    let exhausted = crate::pace::short_exhaustion(pace)
                        .unwrap_or_else(|| "próximamente".into());
                    let before_reset = crate::pace::time_before_reset(pace)
                        .unwrap_or_else(|| "antes del reinicio".into());
                    let line = format!(
                        "  ⛔ se agota ~{exhausted}, {before_reset} antes del reinicio · presupuesto {:.0} {}",
                        pace.presupuesto_por_dia,
                        pace.presupuesto_unidad
                    );
                    let line = ui::truncate_chars(&line, INNER_W);
                    buf.push_str(&format!(
                        "{border_c}│{reset}{red_c}{line}{reset}{}{border_c}│{reset}\n",
                        " ".repeat(INNER_W.saturating_sub(line.chars().count()))
                    ));
                }
            }
        } else {
            let max_summary = INNER_W.saturating_sub(24);
            let summary = ui::truncate_chars(&format_usage_summary(agent), max_summary);
            let sum_c = if agent.health == Health::Error {
                &red_c
            } else {
                &muted_c
            };
            let plain = format!(" {dot} {name:<19} {summary}");
            let colored =
                format!(" {dot_c}{dot}{reset} {text_c}{name:<19}{reset} {sum_c}{summary}{reset}");
            let pad = INNER_W.saturating_sub(plain.chars().count());
            buf.push_str(&format!(
                "{border_c}│{reset}{colored}{}{border_c}│{reset}\n",
                " ".repeat(pad)
            ));
        }
    }

    buf.push_str(&format!("{border_c}╰{}╯{reset}\n", "─".repeat(INNER_W)));

    let info = recommendation_details_with_paces(agents, paces);
    let rec_c = info
        .primary_id
        .as_deref()
        .map(|id| ansi_fg(ui::mission_control_agent_rgb(id), color))
        .unwrap_or_else(|| amber_c.clone());
    let ap_title = " Piloto automático ";
    let ap_fill = INNER_W.saturating_sub(1 + ap_title.chars().count());
    buf.push_str(&format!(
        "{border_c}╭─{reset}{bold}{title_c}{ap_title}{reset}{border_c}{}╮{reset}\n",
        "─".repeat(ap_fill)
    ));
    let ap_plain = format!(" ✦ Piloto automático → {} · {}", info.primary, info.reason);
    let ap_clipped = ui::truncate_chars(&ap_plain, INNER_W);
    let ap_pad = INNER_W.saturating_sub(ap_clipped.chars().count());
    let ap_colored = if ap_clipped.chars().count() == ap_plain.chars().count() {
        format!(
            " {title_c}✦{reset} {text_c}Piloto automático →{reset} {bold}{rec_c}{}{reset} {muted_c}· {}{reset}",
            info.primary, info.reason
        )
    } else {
        format!(" {rec_c}{ap_clipped}{reset}")
    };
    buf.push_str(&format!(
        "{border_c}│{reset}{ap_colored}{}{border_c}│{reset}\n",
        " ".repeat(ap_pad)
    ));
    let advice = pilot_advice(agents, paces, &info.primary);
    if !advice.is_empty() {
        let advice = ui::truncate_chars(&format!(" Consejo: {advice}"), INNER_W);
        buf.push_str(&format!(
            "{border_c}│{reset}{muted_c}{advice}{reset}{}{border_c}│{reset}\n",
            " ".repeat(INNER_W.saturating_sub(advice.chars().count()))
        ));
    }
    buf.push_str(&format!("{border_c}╰{}╯{reset}\n", "─".repeat(INNER_W)));

    buf
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Metric, Window};

    fn agent(id: &str, kind: &str, health: Health) -> Agent {
        Agent {
            id: id.into(),
            name: id.into(),
            kind: kind.into(),
            windows: Vec::new(),
            metrics: Vec::new(),
            daily: Vec::new(),
            daily_unit: String::new(),
            health,
            note: String::new(),
            source: String::new(),
            updated_at: chrono::Local::now(),
        }
    }

    #[test]
    fn recommends_agy_when_weekly_quota_has_more_than_ten_percent_left() {
        let mut agy = agent("agy", "gratis", Health::Ok);
        agy.windows.push(Window {
            label: "Gemini semana".into(),
            used_pct: 89.0,
            resets_at: None,
            window_minutes: None,
        });
        assert_eq!(recommendation(&[agy]), "agy");
    }

    #[test]
    fn recommends_copilot_when_more_than_twenty_credits_remain() {
        let mut copilot = agent("copilot", "estudiante", Health::Ok);
        copilot.metrics.push(Metric {
            label: "Créditos".into(),
            value: "179/200".into(),
        });
        assert_eq!(recommendation(&[copilot]), "copilot");
    }

    #[test]
    fn falls_back_to_claude_then_available_free_agent() {
        let mut claude = agent("claude", "suscripción", Health::Ok);
        claude.windows.push(Window {
            label: "5h".into(),
            used_pct: 45.0,
            resets_at: None,
            window_minutes: None,
        });
        assert_eq!(
            recommendation(&[agent("agy", "gratis", Health::Ok), claude,]),
            "claude"
        );
        assert_eq!(
            recommendation(&[
                agent("agy", "gratis", Health::Cooldown),
                agent("router", "gratis", Health::Ok),
            ]),
            "Ninguno disponible"
        );
    }

    #[test]
    fn skips_weekly_quota_at_exactly_ten_percent_remaining() {
        let mut agy = agent("agy", "gratis", Health::Ok);
        agy.windows.push(Window {
            label: "Gemini semana".into(),
            used_pct: 90.0,
            resets_at: None,
            window_minutes: None,
        });
        assert_eq!(
            recommendation(&[agy, agent("router", "gratis", Health::Ok)]),
            "Ninguno disponible"
        );
    }

    #[test]
    fn autopilot_prioritizes_measured_agy_then_copilot_then_personal_claude() {
        let mut agy = agent("agy", "gratis", Health::Ok);
        agy.windows.push(Window {
            label: "Gemini semana".into(),
            used_pct: 40.0,
            resets_at: None,
            window_minutes: None,
        });
        let mut copilot = agent("copilot", "estudiante", Health::Ok);
        copilot.metrics.push(Metric {
            label: "Créditos".into(),
            value: "100/200".into(),
        });
        let mut claude = agent("claude", "suscripción", Health::Ok);
        claude.windows.push(Window {
            label: "semana".into(),
            used_pct: 30.0,
            resets_at: None,
            window_minutes: None,
        });

        assert_eq!(
            recommendation(&[claude.clone(), copilot.clone(), agy.clone()]),
            "agy"
        );
        agy.health = Health::Cooldown;
        assert_eq!(
            recommendation(&[claude.clone(), agy, copilot.clone()]),
            "copilot"
        );
        copilot.metrics.clear();
        assert_eq!(recommendation(&[copilot, claude]), "claude");
    }

    #[test]
    fn claude_without_measured_quota_and_router_without_quota_are_not_recommended() {
        assert_eq!(
            recommendation(&[
                agent("claude", "suscripción", Health::Ok),
                agent("router", "gratis", Health::Ok),
            ]),
            "Ninguno disponible"
        );
    }

    #[test]
    fn no_quota_recommendation_does_not_create_router_advice() {
        let agents = [
            agent("agy", "gratis", Health::Ok),
            agent("router", "gratis", Health::Ok),
        ];
        let info = recommendation_details_with_paces(&agents, &PaceMap::new());

        assert_eq!(info.primary, "Ninguno disponible");
        assert_eq!(info.primary_id, None);
        assert_eq!(info.reason, "sin cuotas medidas disponibles");
        assert!(pilot_advice(&agents, &PaceMap::new(), &info.primary).is_empty());
    }

    #[test]
    fn third_party_claude_quota_does_not_make_antigravity_a_recommendation() {
        let mut agy = agent("agy", "gratis", Health::Ok);
        agy.windows.push(Window {
            label: "Claude (en agy)".into(),
            used_pct: 10.0,
            resets_at: None,
            window_minutes: None,
        });
        assert_eq!(recommendation(&[agy]), "Ninguno disponible");
    }

    #[test]
    fn does_not_recommend_copilot_at_exactly_twenty_credits() {
        let mut copilot = agent("copilot", "estudiante", Health::Ok);
        copilot.metrics.push(Metric {
            label: "Créditos".into(),
            value: "180/200".into(),
        });
        assert_eq!(
            recommendation(&[copilot, agent("router", "gratis", Health::Cooldown)]),
            "Ninguno disponible"
        );
    }

    #[test]
    fn renders_once_box_with_fractional_tank_and_usage_agent() {
        let mut agy = agent("agy", "gratis", Health::Ok);
        agy.name = "Antigravity".into();
        agy.windows.push(Window {
            label: "Gemini semana".into(),
            used_pct: 39.0,
            resets_at: Some(chrono::Local::now() + chrono::Duration::minutes(80)),
            window_minutes: None,
        });
        agy.windows.push(Window {
            label: "Claude (en agy)".into(),
            used_pct: 61.0,
            resets_at: Some(chrono::Local::now() + chrono::Duration::minutes(190)),
            window_minutes: None,
        });
        let mut gem = agent("gemini", "suscripción", Health::Ok);
        gem.name = "Gemini CLI".into();
        gem.daily = vec![10, 20, 30];
        gem.daily_unit = "msgs".into();
        gem.metrics.push(Metric {
            label: "Último uso".into(),
            value: "hoy".into(),
        });

        let plain = render_once(&[agy, gem], &PaceMap::new(), false);
        assert!(plain.contains("╭─ agentop"));
        assert!(plain.contains("61%"));
        assert!(plain.contains("Claude"));
        assert!(plain.contains("↻ en 1h 20m"));
        assert!(plain.contains("▪ 60 msgs (7d) · Último uso: hoy"));
        assert!(plain.contains("Piloto automático → Antigravity"));
        assert!(!plain.contains("\x1b["));

        let colored = render_once(&crate::fixture::agents(), &PaceMap::new(), true);
        assert!(colored.contains("\x1b[38;2;"));
    }

    #[test]
    fn demo_covers_each_pace_state_and_excludes_no_llega_backends() {
        let agents = fixture::agents();
        let paces = calculate_paces(&agents, true).unwrap();
        let states = paces.values().map(|pace| pace.estado).collect::<Vec<_>>();
        assert!(states.contains(&PaceState::Holgado));
        assert!(states.contains(&PaceState::AlRitmo));
        assert!(states.contains(&PaceState::Quemando));
        assert!(states.contains(&PaceState::NoLlega));
        assert_eq!(
            paces[&("claude".into(), "semana".into())].estado,
            PaceState::NoLlega
        );
        assert_eq!(recommendation_with_paces(&agents, &paces), "Antigravity");

        let serialized = agents_with_paces(&agents, &paces).unwrap();
        let claude = serialized
            .iter()
            .find(|agent| agent["id"] == "claude")
            .unwrap();
        assert_eq!(
            claude["windows"][1]["pace"]["estado"],
            serde_json::json!("NoLlega")
        );
        assert!(claude["windows"][1]["pace"]["ritmo"].is_number());
    }
}
