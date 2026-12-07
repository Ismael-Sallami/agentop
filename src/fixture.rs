use crate::history::HistoryRecord;
use crate::model::{Agent, Health, Metric, Window};
use chrono::{Datelike, Duration, Local, NaiveDate};

pub fn agents() -> Vec<Agent> {
    let now = Local::now();
    let month_minutes = current_month_minutes(now);
    vec![
        make_agent(
            "claude",
            "Claude",
            "suscripción",
            "naranja",
            &[("5h", 37.0, 300, 180), ("semana", 64.0, 10080, 4032)],
            &[("Tokens 7d", "2.9M"), ("Coste 7d", "$0.89")],
            &[12, 16, 21, 19, 28, 31, 24],
            "tokens",
            Health::Ok,
            "sesión activa",
            "~/.cache/claude-usage/latest.json",
            now,
        ),
        make_agent(
            "agy",
            "Antigravity",
            "gratis",
            "azul",
            &[
                ("Gemini 5h", 22.0, 300, 90),
                ("Gemini semana", 45.0, 10080, 5040),
                ("Claude (en agy)", 61.0, 10080, 5040),
            ],
            &[("Trabajos 7d", "48"), ("Modelos", "3")],
            &[3, 5, 6, 8, 7, 10, 9],
            "trabajos",
            Health::Ok,
            "cuota semanal disponible",
            "agy --output-format json -p /usage",
            now,
        ),
        make_agent(
            "copilot",
            "GitHub Copilot CLI",
            "estudiante",
            "morado",
            &[("mes", 45.0, month_minutes, month_minutes * 4 / 5)],
            &[("Créditos", "37/200"), ("Solicitudes 7d", "84")],
            &[8, 10, 9, 14, 16, 13, 14],
            "msgs",
            Health::Ok,
            "37 créditos usados en la muestra",
            "~/.cache/agy-delegate/jobs/*/backends.log; ~/.copilot/session-state",
            now,
        ),
        make_agent(
            "opencode",
            "OpenCode",
            "local",
            "verde",
            &[("día", 12.0, 1440, 288)],
            &[("Tokens 7d", "840K"), ("Coste 7d", "$0.31")],
            &[5, 7, 4, 8, 11, 9, 12],
            "tokens",
            Health::Ok,
            "actividad local",
            "opencode stats --days N --models",
            now,
        ),
        make_agent(
            "codex",
            "Codex",
            "suscripción",
            "blanco",
            &[("5h", 56.0, 300, 120), ("semana", 70.0, 10080, 4032)],
            &[("Tokens 7d", "1.1M"), ("Sesiones 7d", "26")],
            &[10, 12, 15, 11, 18, 19, 16],
            "tokens",
            Health::Warn,
            "uso moderado",
            "~/.codex/sessions",
            now,
        ),
        make_agent(
            "gemini",
            "Gemini CLI",
            "suscripción",
            "cian",
            &[
                ("día", 8.0, 1440, 288),
                ("mes", 28.0, month_minutes, month_minutes / 2),
            ],
            &[("Tokens 7d", "670K"), ("Solicitudes 7d", "39")],
            &[4, 8, 5, 10, 7, 9, 6],
            "tokens",
            Health::Ok,
            "cuota disponible",
            "~/.gemini/tmp",
            now,
        ),
        make_agent(
            "router",
            "Router de agentes",
            "gratis",
            "gris",
            &[("5h", 10.0, 300, 60)],
            &[("Enrutamientos 7d", "31"), ("Proveedores", "2")],
            &[3, 4, 3, 5, 6, 4, 6],
            "trabajos",
            Health::Ok,
            "sin cooldown",
            "~/.cache/agy-delegate",
            now,
        ),
    ]
}

fn current_month_minutes(now: chrono::DateTime<Local>) -> i64 {
    let first = NaiveDate::from_ymd_opt(now.year(), now.month(), 1).expect("valid current month");
    let next = if now.month() == 12 {
        NaiveDate::from_ymd_opt(now.year() + 1, 1, 1).expect("valid next year")
    } else {
        NaiveDate::from_ymd_opt(now.year(), now.month() + 1, 1).expect("valid next month")
    };
    (next - first).num_days() * 1440
}

pub fn history_records(agent_id: &str, now: chrono::DateTime<Local>) -> Vec<HistoryRecord> {
    if agent_id != "codex" {
        return Vec::new();
    }
    vec![
        HistoryRecord {
            id: agent_id.into(),
            ts: now - Duration::minutes(30),
            used_pct: [("semana".into(), 69.9), ("5h".into(), 56.0)].into(),
        },
        HistoryRecord {
            id: agent_id.into(),
            ts: now,
            used_pct: [("semana".into(), 70.0), ("5h".into(), 56.0)].into(),
        },
    ]
}

#[allow(clippy::too_many_arguments)]
fn make_agent(
    id: &str,
    name: &str,
    kind: &str,
    _palette: &str,
    windows: &[(&str, f64, i64, i64)],
    metrics: &[(&str, &str)],
    daily: &[u64],
    daily_unit: &str,
    health: Health,
    note: &str,
    source: &str,
    now: chrono::DateTime<Local>,
) -> Agent {
    Agent {
        id: id.into(),
        name: name.into(),
        kind: kind.into(),
        windows: windows
            .iter()
            .map(
                |(label, used_pct, duration_minutes, elapsed_minutes)| Window {
                    label: (*label).into(),
                    used_pct: *used_pct,
                    resets_at: Some(now + Duration::minutes(*duration_minutes - *elapsed_minutes)),
                    window_minutes: Some(*duration_minutes),
                },
            )
            .collect(),
        metrics: metrics
            .iter()
            .map(|(label, value)| Metric {
                label: (*label).into(),
                value: (*value).into(),
            })
            .collect(),
        daily: daily.to_vec(),
        daily_unit: daily_unit.into(),
        health,
        note: note.into(),
        source: source.into(),
        updated_at: now,
    }
}
