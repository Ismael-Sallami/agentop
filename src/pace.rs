use crate::history::HistoryRecord;
use crate::model::Window;
use chrono::{DateTime, Datelike, Duration, Local, NaiveDate, Timelike, Weekday};
use serde::Serialize;

const MIN_ELAPSED_RATIO: f64 = 0.05;

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
pub enum PaceState {
    Holgado,
    AlRitmo,
    Quemando,
    NoLlega,
}

impl PaceState {
    pub fn badge(self, pace: &Pace, emoji: bool) -> String {
        match (self, emoji) {
            (Self::Holgado, true) => "🐢 holgado".into(),
            (Self::AlRitmo, true) => "⚖ al ritmo".into(),
            (Self::Quemando, true) => format!("🔥 quemando ×{:.1}", pace.ritmo),
            (Self::NoLlega, true) => "⛔ NO LLEGA".into(),
            (Self::Holgado, false) => "[ok]".into(),
            (Self::AlRitmo, false) => "[=]".into(),
            (Self::Quemando, false) => format!("[x{:.1}]", pace.ritmo),
            (Self::NoLlega, false) => "[!!]".into(),
        }
    }

    pub fn compact_badge(self, pace: &Pace, emoji: bool) -> String {
        match (self, emoji) {
            (Self::Holgado, true) => "🐢".into(),
            (Self::AlRitmo, true) => "⚖".into(),
            (Self::Quemando, true) => format!("🔥×{:.1}", pace.ritmo),
            (Self::NoLlega, true) => "⛔".into(),
            (Self::Holgado, false) => "[ok]".into(),
            (Self::AlRitmo, false) => "[=]".into(),
            (Self::Quemando, false) => format!("[x{:.1}]", pace.ritmo),
            (Self::NoLlega, false) => "[!!]".into(),
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Pace {
    pub estado: PaceState,
    pub ritmo: f64,
    pub proyeccion_agotado: Option<DateTime<Local>>,
    pub presupuesto_por_dia: f64,
    #[serde(skip)]
    pub ideal_used_pct: f64,
    #[serde(skip)]
    pub presupuesto_unidad: &'static str,
    #[serde(skip)]
    pub resets_at: DateTime<Local>,
}

pub fn short_exhaustion(pace: &Pace) -> Option<String> {
    let exhausted = pace.proyeccion_agotado?;
    let time = format!(
        "{} {:02}:{:02}",
        weekday_short(exhausted.weekday()),
        exhausted.hour(),
        exhausted.minute()
    );
    Some(time)
}

pub fn time_before_reset(pace: &Pace) -> Option<String> {
    let exhausted = pace.proyeccion_agotado?;
    let minutes = pace
        .resets_at
        .signed_duration_since(exhausted)
        .num_minutes();
    if minutes <= 0 {
        return None;
    }
    let days = minutes / 1440;
    let hours = (minutes % 1440) / 60;
    let remainder = minutes % 60;
    Some(if days > 0 {
        if hours > 0 {
            format!("{days}d {hours}h")
        } else {
            format!("{days}d")
        }
    } else if hours > 0 {
        format!("{hours}h {remainder}m")
    } else {
        format!("{remainder}m")
    })
}

pub fn weekday_short(day: Weekday) -> &'static str {
    match day {
        Weekday::Mon => "lun",
        Weekday::Tue => "mar",
        Weekday::Wed => "mié",
        Weekday::Thu => "jue",
        Weekday::Fri => "vie",
        Weekday::Sat => "sáb",
        Weekday::Sun => "dom",
    }
}

pub fn calculate(window: &Window, records: &[HistoryRecord], now: DateTime<Local>) -> Option<Pace> {
    let resets_at = window.resets_at?;
    let duration_minutes = duration_minutes(window, now)?;
    let duration_seconds = duration_minutes as f64 * 60.0;
    let remaining_seconds = resets_at.signed_duration_since(now).num_seconds() as f64;
    let elapsed_seconds = (duration_seconds - remaining_seconds).clamp(0.0, duration_seconds);
    let elapsed = elapsed_seconds / duration_seconds;
    if elapsed < MIN_ELAPSED_RATIO || remaining_seconds <= 0.0 {
        return None;
    }

    let used = window.used_pct.clamp(0.0, 100.0);
    let average_rate = used / elapsed_seconds;
    let rate_per_second = match recent_rate(window, records, now, duration_minutes) {
        Some(recent) if duration_minutes >= 1440 => {
            average_rate.max(0.5 * average_rate + 0.5 * recent)
        }
        Some(recent) => recent,
        None => average_rate,
    };
    let rhythm = (used / 100.0 / elapsed).max(0.0);
    let projection = if rate_per_second > 0.0 && used < 100.0 {
        Some(now + Duration::seconds(((100.0 - used) / rate_per_second).round() as i64))
    } else {
        None
    };
    let no_reaches = projection.is_some_and(|at| at < resets_at);
    let estado = if no_reaches {
        PaceState::NoLlega
    } else if rhythm < 0.8 {
        PaceState::Holgado
    } else if rhythm <= 1.1 {
        PaceState::AlRitmo
    } else {
        PaceState::Quemando
    };
    let remaining_pct = (100.0 - used).max(0.0);
    let remaining_minutes = (remaining_seconds / 60.0).max(0.0);
    let (period_minutes, unidad) = if duration_minutes == 300 {
        (60.0, "%/h")
    } else {
        (1440.0, "%/día")
    };
    let budget = if remaining_minutes > 0.0 {
        remaining_pct / (remaining_minutes / period_minutes)
    } else {
        0.0
    };

    Some(Pace {
        estado,
        ritmo: rhythm,
        proyeccion_agotado: projection,
        presupuesto_por_dia: budget,
        ideal_used_pct: elapsed * 100.0,
        presupuesto_unidad: unidad,
        resets_at,
    })
}

pub fn window_start(window: &Window, now: DateTime<Local>) -> Option<DateTime<Local>> {
    let minutes = duration_minutes(window, now)?;
    Some(window.resets_at? - Duration::minutes(minutes))
}

fn duration_minutes(window: &Window, now: DateTime<Local>) -> Option<i64> {
    if let Some(minutes) = window.window_minutes.filter(|minutes| *minutes > 0) {
        return Some(minutes);
    }
    let label = window.label.to_lowercase();
    if label.contains("5h") {
        Some(300)
    } else if label.contains("semana") || label.contains("week") {
        Some(10_080)
    } else if label == "día" || label == "dia" || label.contains("day") {
        Some(1440)
    } else if label.contains("mes") || label.contains("month") {
        let first = NaiveDate::from_ymd_opt(now.year(), now.month(), 1)?;
        let next_month = if now.month() == 12 {
            NaiveDate::from_ymd_opt(now.year() + 1, 1, 1)?
        } else {
            NaiveDate::from_ymd_opt(now.year(), now.month() + 1, 1)?
        };
        Some((next_month - first).num_days() * 1440)
    } else {
        None
    }
}

fn recent_rate(
    window: &Window,
    records: &[HistoryRecord],
    now: DateTime<Local>,
    duration_minutes: i64,
) -> Option<f64> {
    let start = window.resets_at? - Duration::minutes(duration_minutes);
    let min_coverage = if duration_minutes >= 1440 {
        Duration::seconds((duration_minutes * 60 / 4).max(6 * 60 * 60))
    } else {
        Duration::minutes(20)
    };
    let mut points = records
        .iter()
        .filter_map(|record| {
            let used = *record.used_pct.get(&window.label)?;
            (record.ts >= start && record.ts <= now).then_some((record.ts, used))
        })
        .collect::<Vec<_>>();
    points.sort_by_key(|(ts, _)| *ts);
    let (first_ts, first_used) = *points.first()?;
    let (last_ts, last_used) = *points.last()?;
    if points.len() < 2 {
        return None;
    }
    let seconds = last_ts.signed_duration_since(first_ts).num_seconds();
    if seconds <= 0 || seconds < min_coverage.num_seconds() {
        return None;
    }
    Some((last_used - first_used) / seconds as f64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use std::collections::BTreeMap;

    fn window(used_pct: f64, elapsed_minutes: i64) -> Window {
        let now = Local::now();
        Window {
            label: "5h".into(),
            used_pct,
            resets_at: Some(now + Duration::minutes(300 - elapsed_minutes)),
            window_minutes: Some(300),
        }
    }

    #[test]
    fn identifies_holgado_al_ritmo_quemando_and_no_llega() {
        let now = Local::now();
        assert_eq!(
            calculate(&window(10.0, 150), &[], now).unwrap().estado,
            PaceState::Holgado
        );
        assert_eq!(
            calculate(&window(45.0, 150), &[], now).unwrap().estado,
            PaceState::AlRitmo
        );
        assert_eq!(
            calculate(&window(65.0, 150), &[], now).unwrap().estado,
            PaceState::NoLlega
        );
        let mut first = BTreeMap::new();
        first.insert("5h".into(), 59.5);
        let mut second = BTreeMap::new();
        second.insert("5h".into(), 60.0);
        let history = vec![
            HistoryRecord {
                id: "agent".into(),
                ts: now - Duration::minutes(30),
                used_pct: first,
            },
            HistoryRecord {
                id: "agent".into(),
                ts: now,
                used_pct: second,
            },
        ];
        assert_eq!(
            calculate(&window(60.0, 150), &history, now).unwrap().estado,
            PaceState::Quemando
        );
    }

    #[test]
    fn ignores_windows_before_five_percent_elapsed_or_without_reset() {
        let now = Local::now();
        assert!(calculate(&window(20.0, 10), &[], now).is_none());
        let mut no_reset = window(20.0, 100);
        no_reset.resets_at = None;
        assert!(calculate(&no_reset, &[], now).is_none());
    }

    #[test]
    fn uses_recent_history_slope_when_two_recent_points_exist() {
        let now = Local::now();
        let mut first = BTreeMap::new();
        first.insert("5h".into(), 10.0);
        let mut second = BTreeMap::new();
        second.insert("5h".into(), 30.0);
        let records = vec![
            HistoryRecord {
                id: "agent".into(),
                ts: now - Duration::minutes(30),
                used_pct: first,
            },
            HistoryRecord {
                id: "agent".into(),
                ts: now,
                used_pct: second,
            },
        ];
        let pace = calculate(&window(30.0, 150), &records, now).unwrap();
        assert!((pace.ritmo - 0.6).abs() < 0.05);
        assert!(pace.proyeccion_agotado.unwrap() < pace.resets_at);
    }

    #[test]
    fn five_hour_window_requires_twenty_minutes_of_recent_history() {
        let now = Local::now();
        let mut first = BTreeMap::new();
        first.insert("5h".into(), 50.0);
        let mut second = BTreeMap::new();
        second.insert("5h".into(), 60.0);
        let records = vec![
            HistoryRecord {
                id: "agent".into(),
                ts: now - Duration::minutes(19),
                used_pct: first,
            },
            HistoryRecord {
                id: "agent".into(),
                ts: now,
                used_pct: second,
            },
        ];
        let pace = calculate(&window(60.0, 150), &records, now).unwrap();
        let average_rate = 60.0 / Duration::minutes(150).num_seconds() as f64;
        let expected = now + Duration::seconds(((100.0 - 60.0) / average_rate).round() as i64);

        assert_eq!(pace.proyeccion_agotado, Some(expected));
    }

    #[test]
    fn classifies_high_average_usage_as_quemando_when_recent_rate_recovers() {
        let now = Local::now();
        let mut first = BTreeMap::new();
        first.insert("5h".into(), 69.5);
        let mut second = BTreeMap::new();
        second.insert("5h".into(), 70.0);
        let records = vec![
            HistoryRecord {
                id: "agent".into(),
                ts: now - Duration::minutes(30),
                used_pct: first,
            },
            HistoryRecord {
                id: "agent".into(),
                ts: now,
                used_pct: second,
            },
        ];
        let pace = calculate(&window(70.0, 120), &records, now).unwrap();
        assert!(pace.ritmo > 1.1);
        assert_eq!(pace.estado, PaceState::Quemando);
    }

    #[test]
    fn a_flat_recent_slope_does_not_fall_back_to_the_lifetime_average() {
        let now = Local::now();
        let mut sample = BTreeMap::new();
        sample.insert("5h".into(), 70.0);
        let records = vec![
            HistoryRecord {
                id: "agent".into(),
                ts: now - Duration::minutes(30),
                used_pct: sample.clone(),
            },
            HistoryRecord {
                id: "agent".into(),
                ts: now,
                used_pct: sample,
            },
        ];
        let pace = calculate(&window(70.0, 120), &records, now).unwrap();
        assert_eq!(pace.proyeccion_agotado, None);
        assert_eq!(pace.estado, PaceState::Quemando);
    }

    #[test]
    fn month_duration_uses_the_current_month_length() {
        let now = Local::now();
        let month = Window {
            label: "mes".into(),
            used_pct: 10.0,
            resets_at: Some(now + Duration::days(20)),
            window_minutes: None,
        };
        assert!(calculate(&month, &[], now).is_some());
    }

    #[test]
    fn monthly_examples_use_average_pace_and_do_not_project_exhaustion_tomorrow() {
        let start = Local
            .with_ymd_and_hms(2026, 1, 1, 0, 0, 0)
            .single()
            .unwrap();
        let cases: [(f64, f64, f64, u32); 2] = [(36.0, 22.0, 1.6, 19), (24.0, 13.0, 1.8, 17)];

        for (used, elapsed_pct, expected_rhythm, expected_day) in cases {
            let elapsed_minutes = (43_200.0 * elapsed_pct / 100.0).round() as i64;
            let now = start + Duration::minutes(elapsed_minutes);
            let window = Window {
                label: "mes".into(),
                used_pct: used,
                resets_at: Some(start + Duration::minutes(43_200)),
                window_minutes: Some(43_200),
            };
            let pace = calculate(&window, &[], now).unwrap();

            assert!((pace.ritmo - expected_rhythm).abs() < 0.05);
            assert_eq!(pace.proyeccion_agotado.unwrap().day(), expected_day);
            assert_eq!(pace.estado, PaceState::NoLlega);
        }
    }

    #[test]
    fn long_windows_require_six_hours_and_a_quarter_window_of_history() {
        let start = Local
            .with_ymd_and_hms(2026, 1, 1, 0, 0, 0)
            .single()
            .unwrap();
        let now = start + Duration::days(18);
        let window = Window {
            label: "mes".into(),
            used_pct: 70.0,
            resets_at: Some(start + Duration::days(30)),
            window_minutes: Some(43_200),
        };
        let mut early = BTreeMap::new();
        early.insert("mes".into(), 5.0);
        let mut current = BTreeMap::new();
        current.insert("mes".into(), 70.0);
        let recent_records = vec![
            HistoryRecord {
                id: "agent".into(),
                ts: now - Duration::days(8),
                used_pct: early.clone(),
            },
            HistoryRecord {
                id: "agent".into(),
                ts: now,
                used_pct: current.clone(),
            },
        ];
        let short_records = vec![
            HistoryRecord {
                id: "agent".into(),
                ts: now - Duration::days(7),
                used_pct: early,
            },
            HistoryRecord {
                id: "agent".into(),
                ts: now,
                used_pct: current,
            },
        ];

        let with_recent = calculate(&window, &recent_records, now).unwrap();
        let with_short_history = calculate(&window, &short_records, now).unwrap();
        let average_rate = window.used_pct / Duration::days(18).num_seconds() as f64;
        let recent_rate = 65.0 / Duration::days(8).num_seconds() as f64;
        let expected_rate = 0.5 * average_rate + 0.5 * recent_rate;
        let projected_seconds = ((100.0 - window.used_pct) / expected_rate).round() as i64;

        assert_eq!(
            with_recent.proyeccion_agotado,
            Some(now + Duration::seconds(projected_seconds))
        );
        assert_eq!(
            with_short_history.proyeccion_agotado,
            Some(
                now + Duration::seconds(((100.0 - window.used_pct) / average_rate).round() as i64)
            )
        );
    }
}
