//! Interfaz TUI "Mission Control" para `agentop` basada en ratatui 0.29 y crossterm 0.28.
//!
//! Diseña un centro de control espacial donde cada agente se representa como un
//! tanque vertical de combustible con animación de llenado, ola superficial,
//! línea temporal de reinicios a 7 días, panel de piloto automático y mapa de
//! calor semanal.

use crate::history::{self, HistoryRecord};
use crate::model::{Agent, Health};
use crate::procs::{self, ProcMonitor, ProcessEntry, ProcessSnapshot};
use chrono::{DateTime, Datelike, Duration as ChronoDuration, Local, Timelike};
use crossterm::event::{self, Event, KeyCode};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use ratatui::backend::{Backend, CrosstermBackend};
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::symbols;
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{
    Axis, Block, BorderType, Borders, Cell, Chart, Clear, Dataset, Gauge, GraphType, Paragraph,
    Row, Table, Tabs, Wrap,
};
use ratatui::Terminal;
use std::cmp::Reverse;
use std::fs::{self, File};
use std::io;
use std::path::Path;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

/// Number of fill animation steps.
const FILL_ANIMATION_STEPS: usize = 40;
/// Duración de cada tick de refresco visual (50 ms -> 20 FPS).
const TICK_MS: u64 = 50;
/// Caracteres fraccionarios verticales de abajo arriba (1/8 a 8/8).
const VERT_BLOCKS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
/// Spinner braille para estados de carga.
const BRAILLE_SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

/// Logo artesanal de 3 líneas en bloques `▄█▀` para la cabecera.
const LOGO_LINES: [&str; 3] = [
    "▄▀▀▄ ▄▀▀▀ █▀▀▀ █▄ █ ▀█▀ ▄▀▀▄ █▀▀▄",
    "█▄▄█ █ ▀█ █▀▀  █ ▀█  █  █  █ █▄▄▀",
    "█  █ ▀▄▄▀ █▄▄▄ █  █  █  ▀▄▄▀ █   ",
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum SortMode {
    Original,
    Name,
    MostUsed,
    NearestReset,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DashboardTab {
    Hangar,
    Flight,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ProcessSort {
    Cpu,
    Memory,
    Uptime,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ThemeId {
    MissionControl,
    Synthwave,
    Nord,
}

impl ThemeId {
    fn next(self) -> Self {
        match self {
            Self::MissionControl => Self::Synthwave,
            Self::Synthwave => Self::Nord,
            Self::Nord => Self::MissionControl,
        }
    }

    fn palette(self) -> Theme {
        match self {
            Self::MissionControl => Theme {
                name: "Mission Control",
                bg: Color::Rgb(11, 14, 20),
                surface: Color::Rgb(17, 22, 33),
                border: Color::Rgb(42, 52, 74),
                text: Color::Rgb(230, 236, 245),
                muted: Color::Rgb(138, 147, 166),
                accent: Color::Rgb(92, 168, 255),
                green: Color::Rgb(78, 227, 154),
                amber: Color::Rgb(255, 200, 87),
                red: Color::Rgb(255, 92, 122),
                logo_stops: [(255, 157, 92), (185, 140, 255), (92, 168, 255)],
                surface_rgb: (17, 22, 33),
                id: self,
            },
            Self::Synthwave => Theme {
                name: "Synthwave",
                bg: Color::Rgb(26, 16, 51),
                surface: Color::Rgb(36, 22, 70),
                border: Color::Rgb(88, 56, 148),
                text: Color::Rgb(245, 232, 255),
                muted: Color::Rgb(166, 142, 212),
                accent: Color::Rgb(61, 242, 255),
                green: Color::Rgb(78, 255, 184),
                amber: Color::Rgb(255, 209, 102),
                red: Color::Rgb(255, 71, 126),
                logo_stops: [(255, 94, 196), (185, 140, 255), (61, 242, 255)],
                surface_rgb: (36, 22, 70),
                id: self,
            },
            Self::Nord => Theme {
                name: "Nord",
                bg: Color::Rgb(46, 52, 64),
                surface: Color::Rgb(59, 66, 82),
                border: Color::Rgb(76, 86, 106),
                text: Color::Rgb(236, 239, 244),
                muted: Color::Rgb(163, 174, 194),
                accent: Color::Rgb(136, 192, 208),
                green: Color::Rgb(163, 190, 140),
                amber: Color::Rgb(235, 203, 139),
                red: Color::Rgb(191, 97, 106),
                logo_stops: [(208, 135, 112), (180, 142, 173), (136, 192, 208)],
                surface_rgb: (59, 66, 82),
                id: self,
            },
        }
    }
}

struct Theme {
    name: &'static str,
    bg: Color,
    surface: Color,
    border: Color,
    text: Color,
    muted: Color,
    accent: Color,
    green: Color,
    amber: Color,
    red: Color,
    logo_stops: [(u8, u8, u8); 3],
    surface_rgb: (u8, u8, u8),
    id: ThemeId,
}

impl Theme {
    fn agent_rgb(&self, id: &str) -> (u8, u8, u8) {
        if id.starts_with("claude-") {
            return match self.id {
                ThemeId::MissionControl => (255, 179, 138),
                ThemeId::Synthwave => (255, 174, 218),
                ThemeId::Nord => (235, 203, 139),
            };
        }
        match self.id {
            ThemeId::MissionControl => mission_control_agent_rgb(id),
            ThemeId::Synthwave => match id {
                "claude" => (255, 132, 196),
                "agy" => (61, 242, 255),
                "copilot" => (201, 130, 255),
                "opencode" => (78, 255, 184),
                "codex" => (240, 234, 255),
                "gemini" => (104, 210, 255),
                _ => (154, 136, 196),
            },
            ThemeId::Nord => match id {
                "claude" => (208, 135, 112),
                "agy" => (136, 192, 208),
                "copilot" => (180, 142, 173),
                "opencode" => (163, 190, 140),
                "codex" => (236, 239, 244),
                "gemini" => (143, 188, 187),
                _ => (129, 161, 193),
            },
        }
    }

    fn agent_color(&self, id: &str) -> Color {
        let (r, g, b) = self.agent_rgb(id);
        Color::Rgb(r, g, b)
    }

    fn health_color(&self, health: Health) -> Color {
        match health {
            Health::Ok => self.green,
            Health::Warn | Health::Cooldown => self.amber,
            Health::Crit | Health::Error => self.red,
        }
    }
}

/// Paleta neón canónica "Mission Control" compartida con `--once`.
pub(crate) fn mission_control_agent_rgb(id: &str) -> (u8, u8, u8) {
    if id.starts_with("claude-") {
        return (255, 179, 138);
    }
    match id {
        "claude" => (255, 157, 92),   // #ff9d5c
        "agy" => (92, 168, 255),      // #5ca8ff
        "copilot" => (185, 140, 255), // #b98cff
        "opencode" => (78, 227, 154), // #4ee39a
        "codex" => (230, 230, 230),   // #e6e6e6
        "gemini" => (79, 214, 232),   // #4fd6e8
        _ => (138, 147, 166),         // #8a93a6 (router y otros)
    }
}

struct App {
    raw_agents: Vec<Agent>,
    agents: Vec<Agent>,
    selected: usize,
    detail: bool,
    show_help: bool,
    loading: bool,
    tick: usize,
    fill_step: usize,
    theme: ThemeId,
    sort: SortMode,
    tab: DashboardTab,
    process_sort: ProcessSort,
    selected_process: usize,
    process_monitor: ProcMonitor,
    process_snapshot: ProcessSnapshot,
    process_last_sample: Option<Instant>,
    history: Vec<HistoryRecord>,
    history_error: Option<String>,
    paces: crate::PaceMap,
}

impl App {
    fn new() -> Self {
        Self {
            raw_agents: Vec::new(),
            agents: Vec::new(),
            selected: 0,
            detail: false,
            show_help: false,
            loading: true,
            tick: 0,
            fill_step: 0,
            theme: ThemeId::MissionControl,
            sort: SortMode::Original,
            tab: DashboardTab::Hangar,
            process_sort: ProcessSort::Cpu,
            selected_process: 0,
            process_monitor: ProcMonitor::default(),
            process_snapshot: ProcessSnapshot::default(),
            process_last_sample: None,
            history: Vec::new(),
            history_error: None,
            paces: crate::PaceMap::new(),
        }
    }

    fn selected_agent(&self) -> Option<&Agent> {
        self.agents.get(self.selected)
    }

    fn apply_sort(&mut self) {
        self.agents = self.raw_agents.clone();
        match self.sort {
            SortMode::Original => {}
            SortMode::Name => self.agents.sort_by_key(|agent| agent.name.to_lowercase()),
            SortMode::MostUsed => self.agents.sort_by(|a, b| {
                max_used(b)
                    .total_cmp(&max_used(a))
                    .then_with(|| a.name.cmp(&b.name))
            }),
            SortMode::NearestReset => self.agents.sort_by(|a, b| {
                nearest_reset(a)
                    .cmp(&nearest_reset(b))
                    .then_with(|| a.name.cmp(&b.name))
            }),
        }
        self.selected = self.selected.min(self.agents.len().saturating_sub(1));
    }

    fn apply_process_sort(&mut self) {
        match self.process_sort {
            ProcessSort::Cpu => self
                .process_snapshot
                .processes
                .sort_by(|a, b| b.cpu_pct.total_cmp(&a.cpu_pct)),
            ProcessSort::Memory => self
                .process_snapshot
                .processes
                .sort_by_key(|process| Reverse(process.rss_kib)),
            ProcessSort::Uptime => self
                .process_snapshot
                .processes
                .sort_by_key(|process| Reverse(process.uptime_secs)),
        }
        self.selected_process = self
            .selected_process
            .min(self.process_snapshot.processes.len().saturating_sub(1));
    }

    /// Factor de llenado animado [0.0, 1.0] con curva suave ease-out cuadrática.
    fn fill_ratio(&self) -> f64 {
        let t = (self.fill_step.min(FILL_ANIMATION_STEPS) as f64) / (FILL_ANIMATION_STEPS as f64);
        1.0 - (1.0 - t) * (1.0 - t)
    }
}

pub fn run(demo: bool, config: crate::config::Config) -> Result<(), String> {
    let (sender, receiver) = mpsc::channel();
    let (refresh_sender, refresh_receiver) = mpsc::channel();
    let collector_config = config.clone();
    drop(thread::spawn(move || loop {
        let agents = if demo {
            crate::fixture::agents()
        } else {
            crate::collect::all(&collector_config)
        };
        if sender.send(agents).is_err() {
            break;
        }
        match refresh_receiver.recv_timeout(Duration::from_secs(60)) {
            Ok(()) | Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }));

    let backend = CrosstermBackend::new(io::stdout());
    let mut terminal = Terminal::new(backend)
        .map_err(|error| format!("no se pudo iniciar la terminal TUI: {error}"))?;
    enable_raw_mode()
        .map_err(|error| format!("no se pudo activar el modo de terminal: {error}"))?;
    if let Err(error) = execute!(terminal.backend_mut(), EnterAlternateScreen) {
        let _ = disable_raw_mode();
        return Err(format!("no se pudo abrir la pantalla TUI: {error}"));
    }
    let result = run_loop(&mut terminal, &receiver, &refresh_sender, &config, demo);
    let restore_mode = disable_raw_mode();
    let restore_screen = execute!(terminal.backend_mut(), LeaveAlternateScreen);
    if let Err(error) = restore_mode {
        return Err(format!("no se pudo restaurar el modo de terminal: {error}"));
    }
    if let Err(error) = restore_screen {
        return Err(format!(
            "no se pudo restaurar la pantalla de terminal: {error}"
        ));
    }
    result
}

fn run_loop<B: Backend>(
    terminal: &mut Terminal<B>,
    receiver: &Receiver<Vec<Agent>>,
    refresh_sender: &mpsc::Sender<()>,
    config: &crate::config::Config,
    demo: bool,
) -> Result<(), String> {
    let mut app = App::new();
    loop {
        if app.tab == DashboardTab::Flight
            && app
                .process_last_sample
                .is_none_or(|last| last.elapsed() >= Duration::from_secs(2))
        {
            app.process_snapshot = app
                .process_monitor
                .sample(&config.process_names, config.router_dir.as_deref());
            app.process_last_sample = Some(Instant::now());
            app.apply_process_sort();
        }
        loop {
            match receiver.try_recv() {
                Ok(agents) => {
                    app.raw_agents = agents;
                    app.apply_sort();
                    app.loading = false;
                    app.fill_step = 0;
                    app.history_error = None;
                    let snapshot_error = history::append_snapshot(&app.agents).err();
                    refresh_detail_history(&mut app);
                    match crate::calculate_paces(&app.agents, demo) {
                        Ok(paces) => app.paces = paces,
                        Err(error) => app.history_error = Some(error),
                    }
                    if app.history_error.is_none() {
                        app.history_error = snapshot_error;
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    return Err("el hilo de recolección terminó inesperadamente".into())
                }
            }
        }

        app.tick = app.tick.wrapping_add(1);
        if !app.loading && app.fill_step < FILL_ANIMATION_STEPS {
            app.fill_step += 1;
        }

        terminal
            .draw(|frame| render(frame, &app))
            .map_err(|error| format!("no se pudo renderizar la TUI: {error}"))?;

        if event::poll(Duration::from_millis(TICK_MS))
            .map_err(|error| format!("no se pudo leer el teclado: {error}"))?
        {
            if let Event::Key(key) =
                event::read().map_err(|error| format!("no se pudo leer el teclado: {error}"))?
            {
                if app.show_help {
                    match key.code {
                        KeyCode::Char('?') | KeyCode::Esc | KeyCode::Enter | KeyCode::Char('q') => {
                            app.show_help = false;
                        }
                        _ => {}
                    }
                    continue;
                }

                match key.code {
                    KeyCode::Char('q') => return Ok(()),
                    KeyCode::Esc => {
                        if app.tab == DashboardTab::Flight {
                            app.tab = DashboardTab::Hangar;
                            app.process_last_sample = None;
                        } else if app.detail {
                            app.detail = false;
                        } else {
                            return Ok(());
                        }
                    }
                    KeyCode::Char('r') => {
                        if app.tab == DashboardTab::Flight {
                            app.process_last_sample = None;
                        } else {
                            app.loading = true;
                            if refresh_sender.send(()).is_err() {
                                return Err("el hilo de refresco terminó inesperadamente".into());
                            }
                        }
                    }
                    KeyCode::Tab => {
                        app.tab = match app.tab {
                            DashboardTab::Hangar => DashboardTab::Flight,
                            DashboardTab::Flight => DashboardTab::Hangar,
                        };
                        app.detail = false;
                        app.process_last_sample = None;
                    }
                    KeyCode::Char('t') => {
                        app.theme = app.theme.next();
                    }
                    KeyCode::Char('?') => {
                        app.show_help = true;
                    }
                    KeyCode::Char('s') => {
                        if app.tab == DashboardTab::Flight {
                            app.process_sort = match app.process_sort {
                                ProcessSort::Cpu => ProcessSort::Memory,
                                ProcessSort::Memory => ProcessSort::Uptime,
                                ProcessSort::Uptime => ProcessSort::Cpu,
                            };
                            app.apply_process_sort();
                        } else {
                            app.sort = match app.sort {
                                SortMode::Original => SortMode::Name,
                                SortMode::Name => SortMode::MostUsed,
                                SortMode::MostUsed => SortMode::NearestReset,
                                SortMode::NearestReset => SortMode::Original,
                            };
                            app.apply_sort();
                        }
                    }
                    KeyCode::Left | KeyCode::Up | KeyCode::Char('h') | KeyCode::Char('k') => {
                        if app.tab == DashboardTab::Flight {
                            app.selected_process = app.selected_process.saturating_sub(1);
                        } else {
                            app.selected = app.selected.saturating_sub(1);
                            refresh_detail_history(&mut app);
                        }
                    }
                    KeyCode::Right | KeyCode::Down | KeyCode::Char('l') | KeyCode::Char('j') => {
                        if app.tab == DashboardTab::Flight {
                            if !app.process_snapshot.processes.is_empty() {
                                app.selected_process = (app.selected_process + 1)
                                    .min(app.process_snapshot.processes.len() - 1);
                            }
                        } else {
                            if !app.agents.is_empty() {
                                app.selected = (app.selected + 1).min(app.agents.len() - 1);
                            }
                            refresh_detail_history(&mut app);
                        }
                    }
                    KeyCode::Enter if app.tab == DashboardTab::Hangar => {
                        app.detail = !app.detail;
                        refresh_detail_history(&mut app);
                    }
                    KeyCode::Enter => {}
                    KeyCode::Char(number @ '1'..='9') => {
                        let index = number.to_digit(10).unwrap_or(1) as usize - 1;
                        if app.tab == DashboardTab::Hangar && index < app.agents.len() {
                            app.selected = index;
                            refresh_detail_history(&mut app);
                        }
                    }
                    _ => {}
                }
            }
        }
    }
}

fn refresh_detail_history(app: &mut App) {
    if let Some(agent) = app.selected_agent() {
        match history::read_agent(&agent.id) {
            Ok(records) => {
                app.history = records;
                app.history_error = None;
            }
            Err(error) => app.history_error = Some(error),
        }
    }
}

fn render(frame: &mut ratatui::Frame<'_>, app: &App) {
    let theme = app.theme.palette();
    let area = frame.area();
    // Pintamos todo el lienzo con el fondo del tema para mantener contraste uniforme.
    frame.render_widget(
        Block::default().style(Style::default().bg(theme.bg).fg(theme.text)),
        area,
    );

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(4),
            Constraint::Length(1),
            Constraint::Min(6),
            Constraint::Length(1),
        ])
        .split(area);
    render_header(frame, chunks[0], app, &theme);
    render_tabs(frame, chunks[1], app, &theme);
    if app.tab == DashboardTab::Flight {
        render_flight(frame, chunks[2], app, &theme);
    } else if app.detail {
        render_detail(frame, chunks[2], app, &theme);
    } else {
        render_hangar_dashboard(frame, chunks[2], app, &theme);
    }
    render_footer(frame, chunks[3], app, &theme);

    if app.show_help {
        render_help_overlay(frame, area, &theme);
    }
}

pub fn write_demo_frames(directory: &Path, width: u16, height: u16) -> Result<(), String> {
    fs::create_dir_all(directory)
        .map_err(|error| format!("no se pudo crear {}: {error}", directory.display()))?;
    let backend = ratatui::backend::TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend)
        .map_err(|error| format!("no se pudo crear el backend de prueba: {error}"))?;
    let mut app = App::new();
    app.agents = crate::fixture::agents();
    app.raw_agents = app.agents.clone();
    app.paces = crate::calculate_paces(&app.agents, true)?;
    app.loading = false;
    app.fill_step = FILL_ANIMATION_STEPS;

    let mut frame_index = 0;
    for step in 0..FILL_ANIMATION_STEPS {
        app.fill_step = step;
        app.tick = step;
        write_demo_frame(
            &mut terminal,
            &app,
            directory,
            frame_index,
            "startup",
            width,
            height,
        )?;
        frame_index += 1;
    }

    let themes = [ThemeId::MissionControl, ThemeId::Synthwave, ThemeId::Nord];
    for (theme_index, theme) in themes.into_iter().enumerate() {
        app.theme = theme;
        for step in 0..10 {
            app.tick = step + theme_index * 10;
            write_demo_frame(
                &mut terminal,
                &app,
                directory,
                frame_index,
                "themes",
                width,
                height,
            )?;
            frame_index += 1;
        }
    }

    app.theme = ThemeId::MissionControl;
    app.selected = app
        .agents
        .iter()
        .position(|agent| agent.id == "codex")
        .unwrap_or(0);
    app.detail = true;
    let now = Local::now();
    app.history = vec![
        HistoryRecord {
            id: "codex".into(),
            ts: now - ChronoDuration::minutes(30),
            used_pct: [("5h".into(), 36.0)].into(),
        },
        HistoryRecord {
            id: "codex".into(),
            ts: now,
            used_pct: [("5h".into(), 56.0)].into(),
        },
    ];
    if let Some(agent) = app.selected_agent() {
        if let Some(window) = agent.windows.iter().find(|window| window.label == "5h") {
            if let Some(pace) = crate::pace::calculate(window, &app.history, now) {
                app.paces
                    .insert((agent.id.clone(), window.label.clone()), pace);
            }
        }
    }
    for step in 0..25 {
        app.tick = step;
        write_demo_frame(
            &mut terminal,
            &app,
            directory,
            frame_index,
            "pace",
            width,
            height,
        )?;
        frame_index += 1;
    }

    app.detail = false;
    app.tab = DashboardTab::Flight;
    app.process_snapshot = ProcessSnapshot {
        processes: vec![
            ProcessEntry {
                id: "claude".into(),
                agent: "Claude".into(),
                pid: 4242,
                cpu_pct: 18.4,
                rss_kib: 768 * 1024,
                uptime_secs: 3_600,
                cwd: "~/agentop".into(),
                task: "implementar una función".into(),
                child_count: 2,
            },
            ProcessEntry {
                id: "copilot".into(),
                agent: "Copilot CLI".into(),
                pid: 4243,
                cpu_pct: 6.2,
                rss_kib: 384 * 1024,
                uptime_secs: 1_200,
                cwd: "~/agentop".into(),
                task: "ejecutar pruebas".into(),
                child_count: 1,
            },
            ProcessEntry {
                id: "codex".into(),
                agent: "Codex".into(),
                pid: 4244,
                cpu_pct: 3.1,
                rss_kib: 512 * 1024,
                uptime_secs: 600,
                cwd: "~/agentop".into(),
                task: "revisar cambios".into(),
                child_count: 0,
            },
        ],
        memory_total_kib: 16 * 1024 * 1024,
        cpu_capacity_pct: 800.0,
        router_jobs: vec![crate::collect::RunningJob {
            backend: "gh-copilot".into(),
            minutes: 3,
        }],
        router_enabled: true,
    };
    for step in 0..20 {
        app.tick = step;
        write_demo_frame(
            &mut terminal,
            &app,
            directory,
            frame_index,
            "flight",
            width,
            height,
        )?;
        frame_index += 1;
    }

    app.tab = DashboardTab::Hangar;
    app.show_help = true;
    for step in 0..10 {
        app.tick = step;
        write_demo_frame(
            &mut terminal,
            &app,
            directory,
            frame_index,
            "help",
            width,
            height,
        )?;
        frame_index += 1;
    }

    Ok(())
}

fn write_demo_frame(
    terminal: &mut Terminal<ratatui::backend::TestBackend>,
    app: &App,
    directory: &Path,
    index: usize,
    scene: &'static str,
    width: u16,
    height: u16,
) -> Result<(), String> {
    terminal
        .draw(|frame| render(frame, app))
        .map_err(|error| format!("no se pudo renderizar frame {index}: {error}"))?;
    let theme_background = color_rgb(app.theme.palette().bg, [11, 14, 20]);
    let cells = (0..height)
        .flat_map(|y| (0..width).map(move |x| (x, y)))
        .map(|(x, y)| {
            let cell = &terminal.backend().buffer()[(x, y)];
            DemoCell {
                symbol: cell.symbol(),
                fg: color_rgb(cell.fg, [230, 236, 245]),
                bg: color_rgb(cell.bg, theme_background),
                bold: cell.modifier.contains(Modifier::BOLD),
            }
        })
        .collect::<Vec<_>>();
    let path = directory.join(format!("{index:04}.json"));
    let file = File::create(&path)
        .map_err(|error| format!("no se pudo crear {}: {error}", path.display()))?;
    serde_json::to_writer(
        file,
        &DemoFrame {
            scene,
            index,
            width,
            height,
            cells,
        },
    )
    .map_err(|error| format!("no se pudo serializar {}: {error}", path.display()))
}

#[derive(serde::Serialize)]
struct DemoFrame<'a> {
    scene: &'a str,
    index: usize,
    width: u16,
    height: u16,
    cells: Vec<DemoCell<'a>>,
}

#[derive(serde::Serialize)]
struct DemoCell<'a> {
    symbol: &'a str,
    fg: [u8; 3],
    bg: [u8; 3],
    bold: bool,
}

fn color_rgb(color: Color, fallback: [u8; 3]) -> [u8; 3] {
    match color {
        Color::Reset => fallback,
        Color::Black => [0, 0, 0],
        Color::Red => [205, 49, 49],
        Color::Green => [13, 188, 121],
        Color::Yellow => [229, 229, 16],
        Color::Blue => [36, 114, 200],
        Color::Magenta => [188, 63, 188],
        Color::Cyan => [17, 168, 205],
        Color::Gray => [229, 229, 229],
        Color::DarkGray => [102, 102, 102],
        Color::LightRed => [241, 76, 76],
        Color::LightGreen => [35, 209, 139],
        Color::LightYellow => [245, 245, 67],
        Color::LightBlue => [59, 142, 234],
        Color::LightMagenta => [214, 112, 214],
        Color::LightCyan => [41, 184, 219],
        Color::White => [255, 255, 255],
        Color::Rgb(red, green, blue) => [red, green, blue],
        Color::Indexed(index) => indexed_rgb(index),
    }
}

fn indexed_rgb(index: u8) -> [u8; 3] {
    const ANSI: [[u8; 3]; 16] = [
        [0, 0, 0],
        [128, 0, 0],
        [0, 128, 0],
        [128, 128, 0],
        [0, 0, 128],
        [128, 0, 128],
        [0, 128, 128],
        [192, 192, 192],
        [128, 128, 128],
        [255, 0, 0],
        [0, 255, 0],
        [255, 255, 0],
        [0, 0, 255],
        [255, 0, 255],
        [0, 255, 255],
        [255, 255, 255],
    ];
    if index < 16 {
        return ANSI[index as usize];
    }
    if index >= 232 {
        let level = 8 + (index - 232) * 10;
        return [level, level, level];
    }
    let cube = index - 16;
    let levels = [0, 95, 135, 175, 215, 255];
    [
        levels[(cube / 36) as usize],
        levels[((cube / 6) % 6) as usize],
        levels[(cube % 6) as usize],
    ]
}

fn render_tabs(frame: &mut ratatui::Frame<'_>, area: Rect, app: &App, theme: &Theme) {
    let tabs = Tabs::new(vec![Line::raw("Hangar"), Line::raw("En vuelo")])
        .select(usize::from(app.tab == DashboardTab::Flight))
        .divider("│")
        .style(Style::default().fg(theme.muted))
        .highlight_style(
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
        );
    frame.render_widget(tabs, area);
}

fn render_hangar_dashboard(frame: &mut ratatui::Frame<'_>, area: Rect, app: &App, theme: &Theme) {
    let agent_rows = app.agents.len().max(1) as u16;
    let compact = area.height < 34;
    let heatmap_height = if compact {
        (agent_rows + 2).min(area.height / 3).max(4)
    } else {
        (agent_rows + 3).clamp(5, 13)
    };
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Min(8),
            Constraint::Length(5),
            Constraint::Length(heatmap_height),
        ])
        .split(area);
    let autopilot_width = if area.width >= 125 { 32 } else { 25 };
    let center = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Min(60), Constraint::Length(autopilot_width)])
        .split(chunks[0]);
    render_hangar(frame, center[0], app, theme);
    render_autopilot(frame, center[1], app, theme);
    render_timeline(frame, chunks[1], app, theme);
    render_heatmap(frame, chunks[2], app, theme, compact);
}

fn render_flight(frame: &mut ratatui::Frame<'_>, area: Rect, app: &App, theme: &Theme) {
    let has_router = app.process_snapshot.router_enabled;
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(2),
            Constraint::Length(3),
            Constraint::Min(5),
            Constraint::Length(if has_router { 5 } else { 0 }),
        ])
        .split(area);

    let mut counts = std::collections::BTreeMap::<String, (String, usize)>::new();
    for process in &app.process_snapshot.processes {
        let entry = counts
            .entry(process.id.clone())
            .or_insert_with(|| (process.agent.clone(), 0));
        entry.1 += 1;
    }
    let chips = if counts.is_empty() {
        vec![Span::styled(
            "Sin agentes en vuelo",
            Style::default().fg(theme.muted),
        )]
    } else {
        counts
            .iter()
            .flat_map(|(id, (name, count))| {
                [
                    Span::styled(" ● ", Style::default().fg(theme.agent_color(id))),
                    Span::styled(
                        format!("{name} {count}  "),
                        Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
                    ),
                ]
            })
            .collect()
    };
    frame.render_widget(Paragraph::new(Line::from(chips)), chunks[0]);

    let total_rss = app
        .process_snapshot
        .processes
        .iter()
        .map(|process| process.rss_kib)
        .fold(0u64, u64::saturating_add);
    let total_cpu = app
        .process_snapshot
        .processes
        .iter()
        .map(|process| process.cpu_pct)
        .sum::<f64>();
    let gauges = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Ratio(1, 2), Constraint::Ratio(1, 2)])
        .split(chunks[1]);
    let memory_ratio = if app.process_snapshot.memory_total_kib == 0 {
        0.0
    } else {
        total_rss as f64 / app.process_snapshot.memory_total_kib as f64
    };
    let memory = Gauge::default()
        .block(Block::default().title(" RAM de agentes / sistema "))
        .ratio(memory_ratio.clamp(0.0, 1.0))
        .label(format!(
            "{:.0} / {:.0} MiB",
            procs::kilobytes_as_mib(total_rss),
            procs::kilobytes_as_mib(app.process_snapshot.memory_total_kib)
        ))
        .gauge_style(Style::default().fg(theme.accent).bg(theme.surface));
    let cpu_ratio = if app.process_snapshot.cpu_capacity_pct <= 0.0 {
        0.0
    } else {
        total_cpu / app.process_snapshot.cpu_capacity_pct
    };
    let cpu = Gauge::default()
        .block(Block::default().title(" CPU de agentes / capacidad "))
        .ratio(cpu_ratio.clamp(0.0, 1.0))
        .label(format!(
            "{total_cpu:.1} / {:.0}%",
            app.process_snapshot.cpu_capacity_pct
        ))
        .gauge_style(Style::default().fg(theme.green).bg(theme.surface));
    frame.render_widget(memory, gauges[0]);
    frame.render_widget(cpu, gauges[1]);

    let rows = app
        .process_snapshot
        .processes
        .iter()
        .enumerate()
        .map(|(index, process)| {
            let style = if index == app.selected_process {
                Style::default()
                    .bg(theme.surface)
                    .fg(Color::White)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme.text)
            };
            Row::new(vec![
                Cell::from(process.agent.as_str())
                    .style(Style::default().fg(theme.agent_color(&process.id))),
                Cell::from(if process.child_count > 0 {
                    format!("{} (+{})", process.pid, process.child_count)
                } else {
                    process.pid.to_string()
                }),
                Cell::from(format!("{:.1}%", process.cpu_pct)),
                Cell::from(format!(
                    "{:.1} MiB",
                    procs::kilobytes_as_mib(process.rss_kib)
                )),
                Cell::from(procs::format_duration(process.uptime_secs)),
                Cell::from(truncate_chars(&process.cwd, 24)),
                Cell::from(truncate_chars(&process.task, 60)),
            ])
            .style(style)
        });
    let sort_label = match app.process_sort {
        ProcessSort::Cpu => "CPU",
        ProcessSort::Memory => "RAM",
        ProcessSort::Uptime => "tiempo",
    };
    let table = Table::new(
        rows,
        [
            Constraint::Length(18),
            Constraint::Length(10),
            Constraint::Length(8),
            Constraint::Length(12),
            Constraint::Length(10),
            Constraint::Length(24),
            Constraint::Min(20),
        ],
    )
    .header(
        Row::new(vec![
            "Agente", "PID", "CPU", "RAM", "Tiempo", "CWD", "Tarea",
        ])
        .style(
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        ),
    )
    .block(
        Block::default()
            .title(format!(" PROCESOS · orden por {sort_label} "))
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(theme.border))
            .style(Style::default().bg(theme.bg)),
    );
    frame.render_widget(table, chunks[2]);

    if has_router {
        let lines = if app.process_snapshot.router_jobs.is_empty() {
            vec![Line::raw("Sin trabajos en curso")]
        } else {
            app.process_snapshot
                .router_jobs
                .iter()
                .map(|job| Line::raw(format!("{} · {} min", job.backend, job.minutes)))
                .collect()
        };
        frame.render_widget(
            Paragraph::new(Text::from(lines)).block(
                Block::default()
                    .title(" Trabajos del router en curso ")
                    .borders(Borders::ALL)
                    .border_type(BorderType::Rounded)
                    .border_style(Style::default().fg(theme.border)),
            ),
            chunks[3],
        );
    }
}

fn render_header(frame: &mut ratatui::Frame<'_>, area: Rect, app: &App, theme: &Theme) {
    let block = Block::default()
        .borders(Borders::BOTTOM)
        .border_style(Style::default().fg(theme.border))
        .style(Style::default().bg(theme.bg));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Min(35),
            Constraint::Length(42.min(inner.width / 2)),
        ])
        .split(inner);

    // Logo de 3 líneas con degradado carácter a carácter.
    let logo_lines: Vec<Line<'_>> = LOGO_LINES
        .iter()
        .map(|row| {
            let total = row.chars().count().max(1);
            let spans: Vec<Span<'_>> = row
                .chars()
                .enumerate()
                .map(|(i, ch)| {
                    let t = i as f64 / (total.saturating_sub(1).max(1)) as f64;
                    let color = gradient_3_stops(theme.logo_stops, t);
                    Span::styled(
                        ch.to_string(),
                        Style::default().fg(color).add_modifier(Modifier::BOLD),
                    )
                })
                .collect();
            Line::from(spans)
        })
        .collect();
    frame.render_widget(Paragraph::new(Text::from(logo_lines)), cols[0]);

    // Panel derecho de telemetría de cabecera.
    let now_str = Local::now().format("%H:%M:%S").to_string();
    let spinner_str = if app.loading {
        format!(" {} ", BRAILLE_SPINNER[app.tick % BRAILLE_SPINNER.len()])
    } else {
        " ".into()
    };
    let line0 = Line::from(vec![
        Span::styled(
            format!(" {} ", theme.name.to_uppercase()),
            Style::default()
                .bg(theme.surface)
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(spinner_str, Style::default().fg(theme.accent)),
        Span::styled(
            now_str,
            Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
        ),
    ])
    .alignment(Alignment::Right);

    let avg_rem = global_avg_remaining(&app.agents) * app.fill_ratio();
    let bar_w = 12usize;
    let filled = ((avg_rem / 100.0) * bar_w as f64).round() as usize;
    let bar_color = if avg_rem > 50.0 {
        theme.green
    } else if avg_rem >= 15.0 {
        theme.amber
    } else {
        theme.red
    };
    let line1 = Line::from(vec![
        Span::styled("COMBUSTIBLE ", Style::default().fg(theme.muted)),
        Span::styled(
            "█".repeat(filled.min(bar_w)),
            Style::default().fg(bar_color),
        ),
        Span::styled(
            "░".repeat(bar_w.saturating_sub(filled)),
            Style::default().fg(theme.border),
        ),
        Span::styled(
            format!(" {:>3.0}%", avg_rem),
            Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
        ),
    ])
    .alignment(Alignment::Right);

    let (status_color, status_text) = global_status(&app.agents, app.loading, theme);
    let line2 = Line::from(vec![Span::styled(
        status_text,
        Style::default()
            .fg(status_color)
            .add_modifier(Modifier::BOLD),
    )])
    .alignment(Alignment::Right);

    frame.render_widget(
        Paragraph::new(Text::from(vec![line0, line1, line2])),
        cols[1],
    );
}

fn render_hangar(frame: &mut ratatui::Frame<'_>, area: Rect, app: &App, theme: &Theme) {
    let outer = Block::default()
        .title(Span::styled(
            " HANGAR DE TANQUES ",
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme.border))
        .style(Style::default().bg(theme.bg));
    let inner = outer.inner(area);
    frame.render_widget(outer, area);

    if app.agents.is_empty() {
        let msg = if app.loading {
            format!(
                "{} Inicializando telemetría de propulsión…",
                BRAILLE_SPINNER[app.tick % BRAILLE_SPINNER.len()]
            )
        } else {
            "No hay agentes disponibles".into()
        };
        frame.render_widget(
            Paragraph::new(msg)
                .alignment(Alignment::Center)
                .style(Style::default().fg(theme.muted)),
            inner,
        );
        return;
    }

    let n = app.agents.len() as u32;
    let bay_areas = Layout::default()
        .direction(Direction::Horizontal)
        .constraints(vec![Constraint::Ratio(1, n); app.agents.len()])
        .split(inner);

    for (idx, (agent, bay_area)) in app.agents.iter().zip(bay_areas.iter()).enumerate() {
        render_tank_bay(frame, *bay_area, agent, idx == app.selected, app, theme);
    }
}

/// Dibuja la bahía individual de un agente con tanque principal vertical,
/// mini-tanques secundarios o medidor de actividad punteado para agentes sin cuota.
fn render_tank_bay(
    frame: &mut ratatui::Frame<'_>,
    area: Rect,
    agent: &Agent,
    selected: bool,
    app: &App,
    theme: &Theme,
) {
    if area.width < 5 || area.height < 5 {
        return;
    }

    let is_usage_only = agent.windows.is_empty();
    let is_error = agent.health == Health::Error;
    let base_color = theme.agent_color(&agent.id);
    let primary_used = agent.windows.first().map(|w| w.used_pct).unwrap_or(0.0);
    let is_critical = !is_usage_only && primary_used > 85.0;
    let no_llega = agent.windows.iter().any(|window| {
        app.paces
            .get(&(agent.id.clone(), window.label.clone()))
            .is_some_and(|pace| pace.estado == crate::pace::PaceState::NoLlega)
    });
    let quemando = agent.windows.iter().any(|window| {
        app.paces
            .get(&(agent.id.clone(), window.label.clone()))
            .is_some_and(|pace| pace.estado == crate::pace::PaceState::Quemando)
    });

    // Parpadeo suave cada 500 ms (10 ticks de 50 ms) cuando está en crítico (>85 % usado).
    let blink_dim = (is_critical || no_llega) && ((app.tick / 10) % 2 == 1);
    let tank_color = if is_error {
        theme.red
    } else if blink_dim {
        blend_rgb(theme.agent_rgb(&agent.id), theme.surface_rgb, 0.55)
    } else if is_critical || no_llega {
        theme.red
    } else if quemando {
        theme.amber
    } else {
        base_color
    };

    let border_style = if no_llega && !blink_dim {
        Style::default().fg(theme.red).add_modifier(Modifier::BOLD)
    } else if quemando {
        Style::default().fg(theme.amber)
    } else if selected {
        Style::default()
            .fg(Color::White)
            .add_modifier(Modifier::BOLD)
    } else if is_error || (is_critical && !blink_dim) {
        Style::default().fg(theme.red)
    } else {
        Style::default().fg(theme.border)
    };

    let mut block = Block::default()
        .borders(Borders::ALL)
        .border_style(border_style)
        .style(Style::default().bg(theme.surface));

    if no_llega || selected {
        block = block.border_type(BorderType::Double);
    } else if is_usage_only && !is_error {
        block = block.border_set(symbols::border::Set {
            top_left: "┌",
            top_right: "┐",
            bottom_left: "└",
            bottom_right: "┘",
            vertical_left: "┆",
            vertical_right: "┆",
            horizontal_top: "┄",
            horizontal_bottom: "┄",
        });
    } else {
        block = block.border_type(BorderType::Rounded);
    }

    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.width < 3 || inner.height < 3 {
        return;
    }

    let spin = if app.loading {
        Some(BRAILLE_SPINNER[app.tick % BRAILLE_SPINNER.len()])
    } else {
        None
    };

    // Fila superior: porcentaje grande / "uso" / "ERR" + spinner si aplica.
    let top_label = if is_error && is_usage_only {
        "ERR".to_string()
    } else if is_usage_only {
        "uso".to_string()
    } else if no_llega {
        format!("{:.0}% NO LLEGA", primary_used.clamp(0.0, 100.0))
    } else {
        format!("{:.0}%", primary_used.clamp(0.0, 100.0))
    };
    let top_text = match spin {
        Some(s) if inner.width as usize >= top_label.chars().count() + 2 => {
            format!("{top_label} {s}")
        }
        _ => top_label,
    };
    let top_color = if is_error {
        theme.red
    } else if is_usage_only {
        base_color
    } else if is_critical {
        theme.red
    } else {
        theme.text
    };
    frame.render_widget(
        Paragraph::new(top_text)
            .alignment(Alignment::Center)
            .style(Style::default().fg(top_color).add_modifier(Modifier::BOLD)),
        Rect::new(inner.x, inner.y, inner.width, 1),
    );

    // Fila inferior: nombre corto + icono de salud.
    let health_icon = health_symbol(agent.health);
    let max_name_len = (inner.width as usize).saturating_sub(2);
    let short_name = truncate_chars(&short_agent_name(&agent.id, &agent.name), max_name_len);
    let name_line = Line::from(vec![
        Span::styled(
            short_name,
            Style::default()
                .fg(if selected { Color::White } else { base_color })
                .add_modifier(if selected {
                    Modifier::BOLD
                } else {
                    Modifier::empty()
                }),
        ),
        Span::raw(" "),
        Span::styled(
            health_icon,
            Style::default().fg(theme.health_color(agent.health)),
        ),
    ])
    .alignment(Alignment::Center);
    frame.render_widget(
        Paragraph::new(name_line),
        Rect::new(inner.x, inner.bottom() - 1, inner.width, 1),
    );

    // Sub-etiqueta de ventana(s) justo encima del nombre si hay altura suficiente.
    let mut tank_bottom = inner.bottom() - 1;
    if inner.height >= 6 {
        let window_text = agent
            .windows
            .iter()
            .map(|window| {
                format!(
                    "{}{:.0}%",
                    short_window_label(&window.label),
                    window.used_pct.clamp(0.0, 100.0)
                )
            })
            .collect::<Vec<_>>()
            .join(" ");
        let status_spans = agent
            .windows
            .iter()
            .flat_map(|window| {
                let pace = app.paces.get(&(agent.id.clone(), window.label.clone()));
                let status = pace
                    .map(|pace| pace.estado.compact_badge(pace, true))
                    .unwrap_or_else(|| "·".into());
                let color = match pace.map(|pace| pace.estado) {
                    Some(crate::pace::PaceState::NoLlega) => theme.red,
                    Some(crate::pace::PaceState::Quemando) => theme.amber,
                    Some(crate::pace::PaceState::Holgado) => theme.green,
                    Some(crate::pace::PaceState::AlRitmo) => theme.accent,
                    None => theme.muted,
                };
                [
                    Span::styled(status, Style::default().fg(color)),
                    Span::raw(" "),
                ]
            })
            .collect::<Vec<_>>();
        let (first_label, second_label) = if is_error && is_usage_only {
            ("fallo".into(), None)
        } else if is_usage_only {
            ("hoy/7d".into(), None)
        } else if inner.height >= 7 && !agent.windows.is_empty() {
            (window_text, Some(Line::from(status_spans)))
        } else if !agent.windows.is_empty() {
            (
                agent
                    .windows
                    .iter()
                    .map(|window| {
                        format!(
                            "{} {:.0}% {}",
                            short_window_label(&window.label),
                            window.used_pct.clamp(0.0, 100.0),
                            app.paces
                                .get(&(agent.id.clone(), window.label.clone()))
                                .map(|pace| pace.estado.compact_badge(pace, true))
                                .unwrap_or_default()
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("·"),
                None,
            )
        } else {
            (String::new(), None)
        };
        let rows = if second_label.is_some() { 2 } else { 1 };
        tank_bottom -= rows;
        frame.render_widget(
            Paragraph::new(truncate_chars(&first_label, inner.width as usize))
                .alignment(Alignment::Center)
                .style(Style::default().fg(theme.muted)),
            Rect::new(inner.x, tank_bottom, inner.width, 1),
        );
        if let Some(statuses) = second_label {
            frame.render_widget(
                Paragraph::new(statuses).alignment(Alignment::Center),
                Rect::new(inner.x, tank_bottom + 1, inner.width, 1),
            );
        }
    }

    let tank_top = inner.y + 1;
    let tank_height = tank_bottom.saturating_sub(tank_top);
    if tank_height == 0 {
        return;
    }

    let tank_rect = Rect::new(inner.x, tank_top, inner.width, tank_height);

    if is_error && is_usage_only {
        let msg_y = tank_rect.y + tank_rect.height / 2;
        frame.render_widget(
            Paragraph::new("✖")
                .alignment(Alignment::Center)
                .style(Style::default().fg(theme.red).add_modifier(Modifier::BOLD)),
            Rect::new(tank_rect.x, msg_y, tank_rect.width, 1),
        );
        return;
    }

    if is_usage_only {
        // Medidor de actividad (tokens hoy vs máximo de 7 días) con borde punteado.
        let today = agent.daily.last().copied().unwrap_or(0);
        let max_7d = agent.daily.iter().copied().max().unwrap_or(0);
        let pct = if max_7d > 0 {
            (today as f64 / max_7d as f64) * 100.0
        } else {
            0.0
        } * app.fill_ratio();
        let draw_w = tank_rect.width.min(6);
        let start_x = tank_rect.x + (tank_rect.width.saturating_sub(draw_w)) / 2;
        draw_vertical_tank(
            frame,
            Rect::new(start_x, tank_rect.y, draw_w, tank_rect.height),
            pct,
            base_color,
            theme,
            app.tick,
            true,
        );
        return;
    }

    // Agente con cuota: tanque principal + hasta 2 mini-tanques secundarios a la derecha.
    let sec_count = agent.windows.len().saturating_sub(1);
    let max_sec = if tank_rect.width >= 7 {
        sec_count.min(tank_rect.width.saturating_sub(5) as usize / 2)
    } else {
        0
    };

    let sec_cols = if max_sec > 0 { max_sec as u16 * 2 } else { 0 };
    let main_w = tank_rect.width.saturating_sub(sec_cols).clamp(2, 6);
    let total_used_w = main_w + sec_cols;
    let start_x = tank_rect.x + (tank_rect.width.saturating_sub(total_used_w)) / 2;

    let rem_primary = (100.0 - primary_used).clamp(0.0, 100.0) * app.fill_ratio();
    draw_vertical_tank(
        frame,
        Rect::new(start_x, tank_rect.y, main_w, tank_rect.height),
        rem_primary,
        tank_color,
        theme,
        app.tick,
        false,
    );
    if let Some(window) = agent.windows.first() {
        if let Some(pace) = app.paces.get(&(agent.id.clone(), window.label.clone())) {
            draw_vertical_ideal_marker(
                frame,
                Rect::new(start_x, tank_rect.y, main_w, tank_rect.height),
                pace.ideal_used_pct,
                window.used_pct,
                pace.estado,
                theme,
            );
        }
    }

    for (idx, sec_win) in agent.windows.iter().skip(1).take(max_sec).enumerate() {
        let sx = start_x + main_w + 1 + (idx as u16 * 2);
        if sx >= tank_rect.right() {
            break;
        }
        let sec_rem = (100.0 - sec_win.used_pct).clamp(0.0, 100.0) * app.fill_ratio();
        let sec_color = if sec_win.used_pct > 85.0 {
            theme.red
        } else {
            blend_rgb(theme.agent_rgb(&agent.id), theme.surface_rgb, 0.22)
        };
        draw_vertical_tank_column(
            frame,
            Rect::new(sx, tank_rect.y, 1, tank_rect.height),
            sec_rem,
            sec_color,
            theme,
            app.tick,
        );
        if let Some(pace) = app.paces.get(&(agent.id.clone(), sec_win.label.clone())) {
            draw_vertical_ideal_marker(
                frame,
                Rect::new(sx, tank_rect.y, 1, tank_rect.height),
                pace.ideal_used_pct,
                sec_win.used_pct,
                pace.estado,
                theme,
            );
        }
    }
}

fn draw_vertical_ideal_marker(
    frame: &mut ratatui::Frame<'_>,
    area: Rect,
    ideal_used_pct: f64,
    used_pct: f64,
    state: crate::pace::PaceState,
    theme: &Theme,
) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let ideal_offset =
        (ideal_used_pct.clamp(0.0, 100.0) / 100.0 * area.height as f64).round() as u16;
    let ideal_y = area.y + ideal_offset.min(area.height - 1);
    let color = match state {
        crate::pace::PaceState::NoLlega => theme.red,
        crate::pace::PaceState::Quemando => theme.amber,
        _ if used_pct > ideal_used_pct => theme.amber,
        _ => theme.muted,
    };
    if used_pct > ideal_used_pct {
        let actual_offset =
            (used_pct.clamp(0.0, 100.0) / 100.0 * area.height as f64).round() as u16;
        let actual_y = area.y + actual_offset.min(area.height - 1);
        for y in ideal_y..actual_y {
            for x in area.x..area.right() {
                if let Some(cell) = frame.buffer_mut().cell_mut((x, y)) {
                    cell.set_fg(color).set_bg(theme.surface);
                }
            }
        }
    }
    if let Some(cell) = frame
        .buffer_mut()
        .cell_mut((area.x + area.width / 2, ideal_y))
    {
        cell.set_symbol("┃").set_fg(color).set_bg(theme.surface);
    }
}

/// Dibuja un tanque vertical con pared izquierda/derecha (sólida o punteada) y relleno fraccionario.
fn draw_vertical_tank(
    frame: &mut ratatui::Frame<'_>,
    area: Rect,
    pct: f64,
    fill_color: Color,
    theme: &Theme,
    tick: usize,
    dotted: bool,
) {
    if area.width < 2 || area.height == 0 {
        return;
    }
    let wall = if dotted { "┆" } else { "│" };
    let has_walls = area.width >= 4;
    let fill_x = if has_walls { area.x + 1 } else { area.x };
    let fill_w = if has_walls {
        area.width - 2
    } else {
        area.width
    };

    if has_walls {
        let buf = frame.buffer_mut();
        for y in area.y..area.bottom() {
            if let Some(cell) = buf.cell_mut((area.x, y)) {
                cell.set_symbol(wall)
                    .set_fg(theme.border)
                    .set_bg(theme.surface);
            }
            if let Some(cell) = buf.cell_mut((area.right() - 1, y)) {
                cell.set_symbol(wall)
                    .set_fg(theme.border)
                    .set_bg(theme.surface);
            }
        }
    }

    draw_vertical_tank_column(
        frame,
        Rect::new(fill_x, area.y, fill_w, area.height),
        pct,
        fill_color,
        theme,
        tick,
    );
}

/// Rellena un área rectangular de abajo arriba con bloques fraccionarios y ola animada `▆▇`.
fn draw_vertical_tank_column(
    frame: &mut ratatui::Frame<'_>,
    area: Rect,
    pct: f64,
    fill_color: Color,
    theme: &Theme,
    tick: usize,
) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let clamped = pct.clamp(0.0, 100.0);
    let total_eighths = area.height as usize * 8;
    let filled_eighths = ((clamped / 100.0) * total_eighths as f64).round() as usize;
    let top_filled_row = if filled_eighths == 0 {
        None
    } else {
        Some((filled_eighths - 1) / 8)
    };

    let buf = frame.buffer_mut();
    for row_from_bottom in 0..area.height as usize {
        let y = area.bottom() - 1 - row_from_bottom as u16;
        let row_start = row_from_bottom * 8;
        let row_end = row_start + 8;

        for col in 0..area.width as usize {
            let x = area.x + col as u16;
            let Some(cell) = buf.cell_mut((x, y)) else {
                continue;
            };
            if filled_eighths >= row_end {
                if top_filled_row == Some(row_from_bottom) {
                    // En el borde superior lleno alternamos ▆ y ▇ cada tick para simular la ola.
                    let wave = if (col + tick).is_multiple_of(2) {
                        "▇"
                    } else {
                        "▆"
                    };
                    cell.set_symbol(wave).set_fg(fill_color).set_bg(theme.bg);
                } else {
                    cell.set_symbol("█").set_fg(fill_color).set_bg(theme.bg);
                }
            } else if filled_eighths > row_start {
                let rem = filled_eighths - row_start; // 1..=7
                let ch = if top_filled_row == Some(row_from_bottom) && rem >= 6 {
                    if (col + tick).is_multiple_of(2) {
                        '▇'
                    } else {
                        '▆'
                    }
                } else {
                    let wave_offset = if area.width > 1 && (col + tick).is_multiple_of(2) {
                        1usize
                    } else {
                        0usize
                    };
                    let idx = (rem.saturating_sub(1) + wave_offset).min(7);
                    VERT_BLOCKS[idx]
                };
                let mut tmp = [0u8; 4];
                cell.set_symbol(ch.encode_utf8(&mut tmp))
                    .set_fg(fill_color)
                    .set_bg(theme.bg);
            } else {
                cell.set_symbol(" ").set_bg(theme.bg);
            }
        }
    }
}

/// Panel derecho "Piloto automático" con la recomendación en grande, razón y orden de reserva.
fn render_autopilot(frame: &mut ratatui::Frame<'_>, area: Rect, app: &App, theme: &Theme) {
    let block = Block::default()
        .title(Span::styled(
            " PILOTO AUTOMÁTICO ",
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme.border))
        .style(Style::default().bg(theme.surface));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.width < 10 || inner.height < 5 {
        return;
    }

    let info = crate::recommendation_details_with_paces(&app.agents, &app.paces);
    let rec_color = info
        .primary_id
        .as_deref()
        .map(|id| theme.agent_color(id))
        .unwrap_or(theme.amber);

    let mut lines: Vec<Line<'_>> = Vec::new();
    lines.push(Line::from(Span::styled(
        "RECOMENDACIÓN",
        Style::default().fg(theme.muted),
    )));

    // Destacado del backend recomendado.
    let badge = format!(" ▸ {} ", info.primary.to_uppercase());
    lines.push(Line::from(Span::styled(
        truncate_chars(&badge, inner.width as usize),
        Style::default()
            .bg(rec_color)
            .fg(theme.bg)
            .add_modifier(Modifier::BOLD),
    )));

    lines.push(Line::from(Span::styled(
        truncate_chars(&info.reason, inner.width as usize),
        Style::default().fg(rec_color).add_modifier(Modifier::BOLD),
    )));
    let advice = crate::pilot_advice(&app.agents, &app.paces, &info.primary);
    if !advice.is_empty() {
        lines.push(Line::raw(""));
        lines.push(Line::from(Span::styled(
            truncate_chars(&format!("Consejo: {advice}"), inner.width as usize),
            Style::default().fg(theme.amber),
        )));
    }

    if inner.height >= 7 {
        lines.push(Line::raw(""));
        lines.push(Line::from(Span::styled(
            "ORDEN DE RESERVA",
            Style::default().fg(theme.muted),
        )));
        if info.backups.is_empty() {
            lines.push(Line::from(Span::styled(
                "sin reserva activa",
                Style::default().fg(theme.muted),
            )));
        } else {
            for (rank, (id, name, summary)) in info.backups.iter().take(2).enumerate() {
                let rank_lbl = format!("{}º", rank + 2);
                let short = short_agent_name(id, name);
                let text = if summary.is_empty() {
                    format!(" {rank_lbl} ● {short}")
                } else {
                    format!(" {rank_lbl} ● {short} · {summary}")
                };
                lines.push(Line::from(vec![
                    Span::styled(
                        format!("{rank_lbl} "),
                        Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
                    ),
                    Span::styled("● ", Style::default().fg(theme.agent_color(id))),
                    Span::styled(
                        truncate_chars(
                            text.trim_start_matches(&format!(" {rank_lbl} ● ")),
                            inner.width.saturating_sub(5) as usize,
                        ),
                        Style::default().fg(theme.text),
                    ),
                ]));
            }
        }
    }

    if inner.height >= 12 && !app.agents.is_empty() {
        let mut ok_n = 0usize;
        let mut warn_n = 0usize;
        let mut crit_n = 0usize;
        for agent in &app.agents {
            match agent.health {
                Health::Ok => ok_n += 1,
                Health::Warn | Health::Cooldown => warn_n += 1,
                Health::Crit | Health::Error => crit_n += 1,
            }
        }
        lines.push(Line::raw(""));
        lines.push(Line::from(Span::styled(
            "ESTADO DE FLOTA",
            Style::default().fg(theme.muted),
        )));
        lines.push(Line::from(vec![
            Span::styled(format!("● {ok_n} "), Style::default().fg(theme.green)),
            Span::styled(format!("▲ {warn_n} "), Style::default().fg(theme.amber)),
            Span::styled(format!("✖ {crit_n}"), Style::default().fg(theme.red)),
        ]));
    }

    if inner.height >= 16 {
        // Próximo reinicio inminente en toda la flota.
        let now = Local::now();
        let next_reset = app
            .agents
            .iter()
            .flat_map(|a| {
                a.windows.iter().filter_map(move |w| {
                    w.resets_at.and_then(|dt| {
                        let secs = dt.signed_duration_since(now).num_seconds();
                        (secs >= 0).then_some((secs, a, w))
                    })
                })
            })
            .min_by_key(|(secs, _, _)| *secs);
        if let Some((_, a, w)) = next_reset {
            lines.push(Line::raw(""));
            lines.push(Line::from(Span::styled(
                "PRÓXIMO REINICIO",
                Style::default().fg(theme.muted),
            )));
            let txt = format!(
                "{} {} · {}",
                short_agent_name(&a.id, &a.name),
                short_window_label(&w.label),
                format_reset_short(w.resets_at.as_ref())
            );
            lines.push(Line::from(Span::styled(
                truncate_chars(&txt, inner.width as usize),
                Style::default().fg(theme.agent_color(&a.id)),
            )));
        }

        if let Some(sel) = app.selected_agent() {
            lines.push(Line::raw(""));
            lines.push(Line::from(Span::styled(
                "TANQUE ACTIVO",
                Style::default().fg(theme.muted),
            )));
            lines.push(Line::from(Span::styled(
                truncate_chars(
                    &format!("{} ({})", sel.name, sel.kind),
                    inner.width as usize,
                ),
                Style::default()
                    .fg(theme.agent_color(&sel.id))
                    .add_modifier(Modifier::BOLD),
            )));
            if let Some(m) = sel.metrics.first() {
                lines.push(Line::from(Span::styled(
                    truncate_chars(&format!("{}: {}", m.label, m.value), inner.width as usize),
                    Style::default().fg(theme.text),
                )));
            }
        }
    }

    frame.render_widget(Paragraph::new(Text::from(lines)), inner);
}

/// Línea temporal de 5 líneas (1 borde superior + 4 filas útiles) desde AHORA hasta +7 días.
fn render_timeline(frame: &mut ratatui::Frame<'_>, area: Rect, app: &App, theme: &Theme) {
    let block = Block::default()
        .title(Span::styled(
            " REINICIOS DE CUOTA (AHORA → +7 DÍAS) ",
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::TOP)
        .border_style(Style::default().fg(theme.border))
        .style(Style::default().bg(theme.bg));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.width < 20 || inner.height < 3 {
        return;
    }

    let now = Local::now();
    let horizon = ChronoDuration::days(7);
    let total_secs = horizon.num_seconds() as f64;
    let w = inner.width as usize;

    // 4 filas disponibles cuando area.height == 5:
    // y0: etiquetas arriba, y1: eje + ◆, y2: etiquetas abajo (si height >= 4), y_ticks: AHORA + días.
    let label_top_y = inner.y;
    let axis_y = inner.y + 1;
    let has_bottom_lane = inner.height >= 4;
    let label_bot_y = inner.y + 2;
    let days_y = if has_bottom_lane {
        inner.y + 3
    } else {
        inner.y + 2
    };

    // Dibujamos primero la línea base del eje temporal y marcas de medianoche para cada día.
    let buf = frame.buffer_mut();
    for x in inner.x..inner.right() {
        if let Some(cell) = buf.cell_mut((x, axis_y)) {
            cell.set_symbol("─").set_fg(theme.border).set_bg(theme.bg);
        }
    }
    if let Some(cell) = buf.cell_mut((inner.x, axis_y)) {
        cell.set_symbol("▏").set_fg(theme.accent).set_bg(theme.bg);
    }

    // Escribimos "AHORA" en el cursor izquierdo y los nombres de día en las medianoches.
    let mut day_occupied = vec![false; w];
    write_str_clipped(
        buf,
        inner.x,
        days_y,
        inner.right(),
        "AHORA",
        Style::default()
            .fg(theme.accent)
            .add_modifier(Modifier::BOLD),
        theme.bg,
    );
    for occ in day_occupied.iter_mut().take(6.min(w)) {
        *occ = true;
    }

    if let Some(today_midnight) = now.date_naive().and_hms_opt(0, 0, 0) {
        let base_local = today_midnight
            .and_local_timezone(Local)
            .single()
            .unwrap_or(now);
        for d in 1..=7 {
            let tick_dt = base_local + ChronoDuration::days(d);
            let secs = tick_dt.signed_duration_since(now).num_seconds();
            if secs <= 0 || secs >= horizon.num_seconds() {
                continue;
            }
            let x_off =
                ((secs as f64 / total_secs) * (w.saturating_sub(1) as f64)).round() as usize;
            if x_off == 0 || x_off >= w {
                continue;
            }
            if let Some(cell) = buf.cell_mut((inner.x + x_off as u16, axis_y)) {
                cell.set_symbol("┼").set_fg(theme.border).set_bg(theme.bg);
            }
            let day_name = spanish_weekday(tick_dt.weekday());
            let end_occ = (x_off + day_name.chars().count()).min(w);
            if x_off + 3 < w && !day_occupied[x_off..end_occ].iter().any(|&v| v) {
                write_str_clipped(
                    buf,
                    inner.x + x_off as u16,
                    days_y,
                    inner.right(),
                    day_name,
                    Style::default().fg(theme.muted),
                    theme.bg,
                );
                for occ in &mut day_occupied[x_off..end_occ] {
                    *occ = true;
                }
            }
        }
    }

    // Recopilamos todos los reinicios dentro de +7 días y los ordenamos cronológicamente.
    struct ResetMarker {
        x_off: usize,
        secs: i64,
        color: Color,
        label: String,
    }
    let mut markers = Vec::new();
    let mut beyond_7d = 0usize;

    for agent in &app.agents {
        let color = theme.agent_color(&agent.id);
        let short = match agent.id.as_str() {
            id if id.starts_with("claude") => "Claude".to_string(),
            "agy" => "agy".to_string(),
            "copilot" => "copilot".to_string(),
            "opencode" => "opencode".to_string(),
            _ => short_agent_name(&agent.id, &agent.name)
                .split_whitespace()
                .next()
                .unwrap_or(&agent.id)
                .to_lowercase(),
        };
        for win in &agent.windows {
            let Some(reset) = win.resets_at else {
                continue;
            };
            let secs = reset.signed_duration_since(now).num_seconds();
            if secs < 0 {
                continue;
            }
            if secs > horizon.num_seconds() {
                beyond_7d += 1;
                continue;
            }
            let x_off =
                ((secs as f64 / total_secs) * (w.saturating_sub(2) as f64)).round() as usize;
            let win_short = short_window_label(&win.label);
            let time_str = if secs < 86_400 {
                format!("{:02}:{:02}", reset.hour(), reset.minute())
            } else {
                format!("{} {:02}h", spanish_weekday(reset.weekday()), reset.hour())
            };
            markers.push(ResetMarker {
                x_off: x_off.clamp(1, w.saturating_sub(2)),
                secs,
                color,
                label: format!("{short} {win_short} {time_str}"),
            });
        }
    }

    markers.sort_by_key(|m| m.secs);

    // Pintamos todos los rombos ◆ primero para que ningún marcador desaparezca.
    for m in &markers {
        if let Some(cell) = buf.cell_mut((inner.x + m.x_off as u16, axis_y)) {
            cell.set_symbol("◆").set_fg(m.color).set_bg(theme.bg);
        }
    }

    for agent in &app.agents {
        for window in &agent.windows {
            let Some(pace) = app.paces.get(&(agent.id.clone(), window.label.clone())) else {
                continue;
            };
            if pace.estado != crate::pace::PaceState::NoLlega {
                continue;
            }
            let Some(exhausted) = pace.proyeccion_agotado else {
                continue;
            };
            let exhaust_seconds = exhausted.signed_duration_since(now).num_seconds();
            let reset_seconds = pace.resets_at.signed_duration_since(now).num_seconds();
            if exhaust_seconds < 0
                || reset_seconds > horizon.num_seconds()
                || exhaust_seconds >= reset_seconds
            {
                continue;
            }
            let to_x = |seconds: i64| {
                ((seconds as f64 / total_secs) * (w.saturating_sub(2) as f64))
                    .round()
                    .clamp(1.0, w.saturating_sub(2) as f64) as usize
            };
            let exhaust_x = to_x(exhaust_seconds);
            let reset_x = to_x(reset_seconds);
            for x_off in exhaust_x..reset_x {
                if let Some(cell) = buf.cell_mut((inner.x + x_off as u16, axis_y)) {
                    cell.set_symbol("┄").set_fg(theme.red).set_bg(theme.bg);
                }
            }
            if let Some(cell) = buf.cell_mut((inner.x + exhaust_x as u16, axis_y)) {
                cell.set_symbol("✕").set_fg(theme.red).set_bg(theme.bg);
            }
        }
    }

    if beyond_7d > 0 && w > 8 {
        let tag = format!("▸+{beyond_7d} >7d");
        let start = inner.right().saturating_sub(tag.chars().count() as u16);
        write_str_clipped(
            buf,
            start,
            axis_y,
            inner.right(),
            &tag,
            Style::default().fg(theme.muted),
            theme.bg,
        );
    }

    // Colocación sin solapes en dos carriles (arriba y abajo del eje).
    let mut occ_top = vec![false; w];
    let mut occ_bot = vec![false; w];
    for (idx, m) in markers.iter().enumerate() {
        let len = m.label.chars().count();
        if len + 1 >= w {
            continue;
        }
        let ideal_start = m.x_off.saturating_sub(1).min(w.saturating_sub(len));
        let prefer_top = idx.is_multiple_of(2);

        let placed = if prefer_top {
            try_place_label(&mut occ_top, ideal_start, len, w)
                .map(|pos| (label_top_y, pos))
                .or_else(|| {
                    has_bottom_lane
                        .then(|| try_place_label(&mut occ_bot, ideal_start, len, w))
                        .flatten()
                        .map(|pos| (label_bot_y, pos))
                })
        } else {
            has_bottom_lane
                .then(|| try_place_label(&mut occ_bot, ideal_start, len, w))
                .flatten()
                .map(|pos| (label_bot_y, pos))
                .or_else(|| {
                    try_place_label(&mut occ_top, ideal_start, len, w).map(|pos| (label_top_y, pos))
                })
        };

        if let Some((ly, lx)) = placed {
            write_str_clipped(
                buf,
                inner.x + lx as u16,
                ly,
                inner.right(),
                &m.label,
                Style::default().fg(m.color),
                theme.bg,
            );
        }
    }
}

fn try_place_label(occupied: &mut [bool], ideal: usize, len: usize, width: usize) -> Option<usize> {
    if len > width {
        return None;
    }
    let max_start = width - len;
    let center = ideal.min(max_start);
    // Buscamos la posición libre más cercana hacia la derecha o izquierda sin cruzar demasiado lejos.
    for delta in 0..=width {
        let candidates = [
            center.checked_add(delta).filter(|&p| p <= max_start),
            if delta > 0 {
                center.checked_sub(delta)
            } else {
                None
            },
        ];
        for cand in candidates.into_iter().flatten() {
            let guard_start = cand.saturating_sub(1);
            let guard_end = (cand + len + 1).min(width);
            if !occupied[guard_start..guard_end].iter().any(|&v| v) {
                for slot in &mut occupied[cand..(cand + len)] {
                    *slot = true;
                }
                return Some(cand);
            }
        }
    }
    None
}

/// Mapa de calor inferior: filas = agentes, columnas = 7 días acabando en "hoy", celdas ██ de 4 niveles.
fn render_heatmap(
    frame: &mut ratatui::Frame<'_>,
    area: Rect,
    app: &App,
    theme: &Theme,
    compact: bool,
) {
    let block = if compact {
        Block::default()
            .title(Span::styled(
                " MAPA DE ACTIVIDAD (7 DÍAS) ",
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            ))
            .borders(Borders::TOP)
            .border_style(Style::default().fg(theme.border))
            .style(Style::default().bg(theme.bg))
    } else {
        Block::default()
            .title(Span::styled(
                " MAPA DE ACTIVIDAD (7 DÍAS) ",
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            ))
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(theme.border))
            .style(Style::default().bg(theme.bg))
    };
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.width < 40 || inner.height < 2 {
        return;
    }

    let today = Local::now().date_naive();
    let day_headers: Vec<String> = (0..7)
        .map(|i| {
            if i == 6 {
                "hoy".to_string()
            } else {
                let d = today - ChronoDuration::days((6 - i) as i64);
                spanish_weekday_2(d.weekday()).to_string()
            }
        })
        .collect();

    let mut lines: Vec<Line<'_>> = Vec::new();
    let name_w = 19usize;

    // Cabecera de columnas (solo si cabe además de los agentes).
    let show_header = inner.height as usize > app.agents.len();
    if show_header {
        let mut h_spans = vec![Span::styled(
            format!("{:<name_w$} ", "AGENTE"),
            Style::default()
                .fg(theme.muted)
                .add_modifier(Modifier::BOLD),
        )];
        for (i, dh) in day_headers.iter().enumerate() {
            let cell = if i == 6 {
                format!("{dh:<3}")
            } else {
                format!("{dh:<2} ")
            };
            h_spans.push(Span::styled(
                cell,
                Style::default()
                    .fg(if i == 6 { theme.accent } else { theme.muted })
                    .add_modifier(if i == 6 {
                        Modifier::BOLD
                    } else {
                        Modifier::empty()
                    }),
            ));
        }
        h_spans.push(Span::styled(
            "  TOTAL 7D",
            Style::default()
                .fg(theme.muted)
                .add_modifier(Modifier::BOLD),
        ));
        if inner.width >= 90 {
            h_spans.push(Span::styled(
                "              ACTIVIDAD / ESTADO",
                Style::default().fg(theme.muted),
            ));
        }
        lines.push(Line::from(h_spans));
    }

    let max_rows = inner.height.saturating_sub(if show_header { 1 } else { 0 }) as usize;

    for (idx, agent) in app.agents.iter().take(max_rows).enumerate() {
        let rgb = theme.agent_rgb(&agent.id);
        let agent_c = Color::Rgb(rgb.0, rgb.1, rgb.2);
        let is_sel = idx == app.selected;

        let mut spans = vec![
            Span::styled("● ", Style::default().fg(agent_c)),
            Span::styled(
                format!(
                    "{:<width$}",
                    truncate_chars(&agent.name, name_w - 2),
                    width = name_w - 2
                ),
                Style::default()
                    .fg(if is_sel { Color::White } else { theme.text })
                    .add_modifier(if is_sel {
                        Modifier::BOLD
                    } else {
                        Modifier::empty()
                    }),
            ),
            Span::raw(" "),
        ];

        let max_val = agent.daily.iter().copied().max().unwrap_or(0);
        for day_idx in 0..7 {
            let val = if agent.daily.len() >= 7 {
                agent.daily[agent.daily.len() - 7 + day_idx]
            } else {
                let offset = 7usize.saturating_sub(agent.daily.len());
                if day_idx >= offset {
                    agent.daily[day_idx - offset]
                } else {
                    0
                }
            };
            if val == 0 || max_val == 0 {
                spans.push(Span::styled("░░", Style::default().fg(theme.border)));
            } else {
                let ratio = val as f64 / max_val as f64;
                // 4 niveles de intensidad interpolando sobre la superficie oscura del tema.
                let factor = if ratio <= 0.25 {
                    0.70
                } else if ratio <= 0.55 {
                    0.45
                } else if ratio <= 0.85 {
                    0.20
                } else {
                    0.0
                };
                let c = blend_rgb(rgb, theme.surface_rgb, factor);
                spans.push(Span::styled("██", Style::default().fg(c)));
            }
            spans.push(Span::raw(" "));
        }

        let total_7d: u64 = agent.daily.iter().sum();
        let unit = if agent.daily_unit.is_empty() {
            "uds"
        } else {
            agent.daily_unit.as_str()
        };
        let total_txt = format!(
            " {:>6} {:<12}",
            format_compact_count(total_7d),
            truncate_chars(unit, 12)
        );
        spans.push(Span::styled(total_txt, Style::default().fg(theme.text)));

        if inner.width >= 90 {
            let summary = if agent.health == Health::Error {
                truncate_chars(agent.note.trim_start_matches(": "), 42)
            } else if let Some(m) = agent.metrics.first() {
                format!("{}: {}", m.label, m.value)
            } else {
                agent.note.clone()
            };
            let col = if agent.health == Health::Error {
                theme.red
            } else {
                theme.muted
            };
            spans.push(Span::styled(
                format!("  {}", truncate_chars(&summary, inner.width as usize - 64)),
                Style::default().fg(col),
            ));
        }

        lines.push(Line::from(spans));
    }

    frame.render_widget(Paragraph::new(Text::from(lines)), inner);
}

/// Pie con atajos en "chips" invertidos.
fn render_footer(frame: &mut ratatui::Frame<'_>, area: Rect, app: &App, theme: &Theme) {
    let items: &[(&str, &str)] = if app.tab == DashboardTab::Flight {
        &[
            ("q", "salir"),
            ("Tab", "Hangar"),
            ("j/k", "proceso"),
            ("s", "orden"),
            ("r", "refrescar"),
            ("t", "tema"),
            ("?", "ayuda"),
        ]
    } else if app.detail {
        &[
            ("Tab", "En vuelo"),
            ("enter", "volver"),
            ("←→", "agente"),
            ("t", "tema"),
            ("?", "ayuda"),
            ("q", "salir"),
        ]
    } else {
        &[
            ("q", "salir"),
            ("Tab", "En vuelo"),
            ("r", "refrescar"),
            ("←→", "agente"),
            ("enter", "detalle"),
            ("t", "tema"),
            ("?", "ayuda"),
        ]
    };

    let mut spans = Vec::new();
    for (key, label) in items {
        spans.push(Span::styled(
            format!(" {key} "),
            Style::default()
                .bg(theme.accent)
                .fg(theme.bg)
                .add_modifier(Modifier::BOLD),
        ));
        spans.push(Span::styled(
            format!(" {label}  "),
            Style::default().fg(theme.muted),
        ));
    }

    let sort_lbl = if app.tab == DashboardTab::Flight {
        match app.process_sort {
            ProcessSort::Cpu => "CPU",
            ProcessSort::Memory => "RAM",
            ProcessSort::Uptime => "tiempo",
        }
    } else {
        match app.sort {
            SortMode::Original => "flota",
            SortMode::Name => "nombre",
            SortMode::MostUsed => "uso",
            SortMode::NearestReset => "reinicio",
        }
    };
    spans.push(Span::styled(
        format!("· s:{sort_lbl}"),
        Style::default().fg(theme.border),
    ));

    frame.render_widget(
        Paragraph::new(Line::from(spans)).style(Style::default().bg(theme.bg)),
        area,
    );
}

fn draw_horizontal_ideal_marker(
    frame: &mut ratatui::Frame<'_>,
    area: Rect,
    ideal_used_pct: f64,
    color: Color,
) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let offset = (ideal_used_pct.clamp(0.0, 100.0) / 100.0 * area.width as f64).round() as u16;
    let x = area.x + offset.min(area.width - 1);
    if let Some(cell) = frame.buffer_mut().cell_mut((x, area.y)) {
        cell.set_symbol("┃").set_fg(color);
    }
}

/// Vista detalle a pantalla completa: ventanas con Gauge, tabla de métricas, Chart de historial, source y note.
fn render_detail(frame: &mut ratatui::Frame<'_>, area: Rect, app: &App, theme: &Theme) {
    let Some(agent) = app.selected_agent() else {
        return;
    };
    let agent_c = theme.agent_color(&agent.id);
    let has_no_llega = agent.windows.iter().any(|window| {
        app.paces
            .get(&(agent.id.clone(), window.label.clone()))
            .is_some_and(|pace| pace.estado == crate::pace::PaceState::NoLlega)
    });
    let detail_border = if has_no_llega { theme.red } else { agent_c };

    let sections = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(5),
            Constraint::Length(10.min(area.height / 3).max(6)),
            Constraint::Min(6),
        ])
        .split(area);

    // Cabecera de identidad del agente: source, note y salud.
    let info_lines = vec![
        Line::from(vec![
            Span::styled(
                format!(" {} {} ", health_symbol(agent.health), agent.name),
                Style::default().fg(agent_c).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!(" · {} · {:?} ", agent.kind, agent.health),
                Style::default().fg(theme.health_color(agent.health)),
            ),
        ]),
        Line::from(vec![
            Span::styled(" Origen: ", Style::default().fg(theme.muted)),
            Span::styled(agent.source.as_str(), Style::default().fg(theme.text)),
        ]),
        Line::from(vec![
            Span::styled(" Nota:   ", Style::default().fg(theme.muted)),
            Span::styled(
                agent.note.trim_start_matches(": "),
                Style::default().fg(if agent.health == Health::Error {
                    theme.red
                } else {
                    theme.text
                }),
            ),
        ]),
    ];
    frame.render_widget(
        Paragraph::new(Text::from(info_lines))
            .wrap(Wrap { trim: true })
            .block(
                Block::default()
                    .title(Span::styled(
                        " FICHA TÉCNICA DEL AGENTE ",
                        Style::default().fg(agent_c).add_modifier(Modifier::BOLD),
                    ))
                    .borders(Borders::ALL)
                    .border_type(if has_no_llega {
                        BorderType::Double
                    } else {
                        BorderType::Rounded
                    })
                    .border_style(Style::default().fg(detail_border))
                    .style(Style::default().bg(theme.surface)),
            ),
        sections[0],
    );

    // Mitad: izquierda = Gauges de ventanas; derecha = Tabla de métricas.
    let mid_cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(55), Constraint::Percentage(45)])
        .split(sections[1]);

    let win_block = Block::default()
        .title(Span::styled(
            " VENTANAS DE CUOTA ",
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme.border))
        .style(Style::default().bg(theme.surface));
    let win_inner = win_block.inner(mid_cols[0]);
    frame.render_widget(win_block, mid_cols[0]);

    if agent.windows.is_empty() {
        frame.render_widget(
            Paragraph::new("Agente sin cuotas por ventana (solo medición de uso).")
                .style(Style::default().fg(theme.muted)),
            win_inner,
        );
    } else {
        for (i, window) in agent.windows.iter().enumerate() {
            let y = win_inner.y + (i as u16 * 2);
            if y >= win_inner.bottom() {
                break;
            }
            let used = window.used_pct.clamp(0.0, 100.0);
            let pace = app.paces.get(&(agent.id.clone(), window.label.clone()));
            let gauge_color = match pace.map(|pace| pace.estado) {
                Some(crate::pace::PaceState::NoLlega) => theme.red,
                Some(crate::pace::PaceState::Quemando) => theme.amber,
                _ if used < 50.0 => theme.green,
                _ if used <= 85.0 => theme.amber,
                _ => theme.red,
            };
            let badge = pace
                .map(|pace| {
                    if pace.estado == crate::pace::PaceState::NoLlega {
                        format!(
                            " · ⛔ NO LLEGA · se agota {}",
                            crate::pace::short_exhaustion(pace).unwrap_or_default()
                        )
                    } else {
                        format!(" · {}", pace.estado.badge(pace, true))
                    }
                })
                .unwrap_or_default();
            let label = format!(
                "{} · {:.0}% usado ({:.0}% libre){} · {}",
                window.label,
                used,
                100.0 - used,
                badge,
                format_reset(window.resets_at.as_ref())
            );
            let gauge_area = Rect::new(win_inner.x, y, win_inner.width, 1);
            frame.render_widget(
                Gauge::default()
                    .ratio(used / 100.0)
                    .label(label)
                    .gauge_style(Style::default().fg(gauge_color).bg(theme.bg)),
                gauge_area,
            );
            if let Some(pace) = pace {
                draw_horizontal_ideal_marker(frame, gauge_area, pace.ideal_used_pct, gauge_color);
            }
        }
    }

    let metric_rows: Vec<Row<'_>> = if agent.metrics.is_empty() {
        vec![Row::new(vec![
            Cell::from("Sin métricas registradas").style(Style::default().fg(theme.muted)),
            Cell::from("-").style(Style::default().fg(theme.muted)),
        ])]
    } else {
        agent
            .metrics
            .iter()
            .map(|m| {
                Row::new(vec![
                    Cell::from(m.label.as_str()).style(Style::default().fg(theme.muted)),
                    Cell::from(m.value.as_str())
                        .style(Style::default().fg(theme.text).add_modifier(Modifier::BOLD)),
                ])
            })
            .collect()
    };

    let table = Table::new(
        metric_rows,
        [Constraint::Percentage(52), Constraint::Percentage(48)],
    )
    .header(
        Row::new(vec!["Métrica", "Valor"]).style(
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        ),
    )
    .block(
        Block::default()
            .title(Span::styled(
                " MÉTRICAS ",
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            ))
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(theme.border))
            .style(Style::default().bg(theme.surface)),
    );
    frame.render_widget(table, mid_cols[1]);

    // Gráfica inferior de historial (history.rs).
    if let Some(error) = &app.history_error {
        frame.render_widget(
            Paragraph::new(format!("Error al leer historial: {error}"))
                .style(Style::default().fg(theme.red))
                .block(
                    Block::default()
                        .title(" HISTORIAL ")
                        .borders(Borders::ALL)
                        .border_type(BorderType::Rounded)
                        .border_style(Style::default().fg(theme.border)),
                ),
            sections[2],
        );
    } else if let Some(window) = agent.windows.first() {
        let all_points = history::primary_window_history(&app.history, &window.label);
        let now = Local::now();
        let start = crate::pace::window_start(window, now)
            .map(|date| date.timestamp() as f64)
            .or_else(|| all_points.first().map(|(x, _)| *x))
            .unwrap_or_else(|| now.timestamp() as f64 - 1.0);
        let reset = window
            .resets_at
            .map(|date| date.timestamp() as f64)
            .unwrap_or_else(|| now.timestamp() as f64 + 1.0);
        let pace = app.paces.get(&(agent.id.clone(), window.label.clone()));
        let projection_end = pace
            .and_then(|pace| pace.proyeccion_agotado)
            .map(|date| date.timestamp() as f64);
        let upper = projection_end.unwrap_or(reset).max(reset).max(start + 1.0);
        let points = all_points
            .into_iter()
            .filter(|(timestamp, _)| *timestamp >= start && *timestamp <= now.timestamp() as f64)
            .collect::<Vec<_>>();
        let ideal = vec![(start, 0.0), (reset, 100.0)];
        let projection = pace
            .and_then(|pace| pace.proyeccion_agotado)
            .map(|end| {
                let begin_x = now.timestamp() as f64;
                let end_x = end.timestamp() as f64;
                (0..=12)
                    .map(|index| {
                        let fraction = index as f64 / 12.0;
                        (
                            begin_x + (end_x - begin_x) * fraction,
                            window.used_pct.clamp(0.0, 100.0)
                                + (100.0 - window.used_pct.clamp(0.0, 100.0)) * fraction,
                        )
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let actual_dataset = Dataset::default()
            .name(window.label.as_str())
            .marker(symbols::Marker::Braille)
            .graph_type(GraphType::Line)
            .style(Style::default().fg(agent_c))
            .data(&points);
        let ideal_dataset = Dataset::default()
            .name("Ritmo ideal")
            .marker(symbols::Marker::Braille)
            .graph_type(GraphType::Line)
            .style(Style::default().fg(theme.muted))
            .data(&ideal);
        let projection_dataset = Dataset::default()
            .name("Proyección")
            .marker(symbols::Marker::Braille)
            .graph_type(GraphType::Scatter)
            .style(Style::default().fg(
                if pace.is_some_and(|p| p.estado == crate::pace::PaceState::NoLlega) {
                    theme.red
                } else {
                    theme.amber
                },
            ))
            .data(&projection);
        let chart = Chart::new(vec![actual_dataset, ideal_dataset, projection_dataset])
            .block(
                Block::default()
                    .title(Span::styled(
                        format!(
                            " USO REAL · IDEAL · PROYECCIÓN · {} ({} muestras) ",
                            window.label,
                            points.len()
                        ),
                        Style::default()
                            .fg(theme.accent)
                            .add_modifier(Modifier::BOLD),
                    ))
                    .borders(Borders::ALL)
                    .border_type(BorderType::Rounded)
                    .border_style(Style::default().fg(theme.border))
                    .style(Style::default().bg(theme.surface)),
            )
            .x_axis(
                Axis::default()
                    .title("tiempo")
                    .bounds([start.min(upper - 1.0), upper])
                    .labels(vec![Span::raw("anterior"), Span::raw("actual")]),
            )
            .y_axis(
                Axis::default()
                    .title("% usado")
                    .bounds([0.0, 100.0])
                    .labels(vec![Span::raw("0"), Span::raw("50"), Span::raw("100")]),
            );
        frame.render_widget(chart, sections[2]);
    } else {
        let daily_text = if agent.daily.is_empty() {
            "Sin ventanas de cuota ni serie diaria para graficar.".to_string()
        } else {
            format!(
                "Sin ventanas de cuota. Actividad últimos 7 días ({}): {:?}",
                agent.daily_unit, agent.daily
            )
        };
        frame.render_widget(
            Paragraph::new(daily_text)
                .style(Style::default().fg(theme.muted))
                .block(
                    Block::default()
                        .title(" HISTORIAL ")
                        .borders(Borders::ALL)
                        .border_type(BorderType::Rounded)
                        .border_style(Style::default().fg(theme.border))
                        .style(Style::default().bg(theme.surface)),
                ),
            sections[2],
        );
    }
}

/// Overlay centrado de ayuda usando `Clear` + `Block` redondeado.
fn render_help_overlay(frame: &mut ratatui::Frame<'_>, area: Rect, theme: &Theme) {
    let w = 64.min(area.width.saturating_sub(4));
    let h = 21.min(area.height.saturating_sub(2));
    let x = area.x + (area.width.saturating_sub(w)) / 2;
    let y = area.y + (area.height.saturating_sub(h)) / 2;
    let popup = Rect::new(x, y, w, h);

    frame.render_widget(Clear, popup);
    let help_lines = vec![
        Line::from(Span::styled(
            "NAVEGACIÓN Y CONTROLES",
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        )),
        Line::raw("  ← / →  o  h / l / j / k   Seleccionar tanque de agente"),
        Line::raw("  Tab                       Alternar Hangar / En vuelo"),
        Line::raw("  j / k en En vuelo         Seleccionar proceso"),
        Line::raw("  1..9                      Saltar directo a un agente"),
        Line::raw("  Enter                     Vista detalle (gauges, tabla, chart)"),
        Line::raw("  r                         Forzar refresco en segundo plano"),
        Line::raw("  s                         Cambiar orden (agentes o CPU / RAM / tiempo)"),
        Line::raw("  t                         Rotar tema (Mission Control / Synthwave / Nord)"),
        Line::raw("  ?                         Mostrar / cerrar esta ayuda"),
        Line::raw("  q / Esc                   Salir (o volver desde detalle)"),
        Line::raw(""),
        Line::from(Span::styled(
            "LEYENDA VISUAL",
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        )),
        Line::raw("  Tanque sólido             % RESTANTE de cuota (+ mini-tanque 2ª ventana)"),
        Line::raw("  Tanque punteado (uso)     Agente sin cuota: actividad hoy vs máx. 7d"),
        Line::raw("  Parpadeo en rojo          Ventana en crítico (>85 % usado)"),
        Line::raw("  ◆ en línea temporal       Momento de reinicio de cuota (0 a +7 días)"),
        Line::raw(""),
        Line::from(Span::styled(
            "Pulsa ? o Esc para cerrar",
            Style::default().fg(theme.muted),
        ))
        .alignment(Alignment::Center),
    ];

    frame.render_widget(
        Paragraph::new(Text::from(help_lines))
            .wrap(Wrap { trim: false })
            .block(
                Block::default()
                    .title(Span::styled(
                        " AYUDA · MISSION CONTROL ",
                        Style::default()
                            .fg(theme.accent)
                            .add_modifier(Modifier::BOLD),
                    ))
                    .borders(Borders::ALL)
                    .border_type(BorderType::Rounded)
                    .border_style(Style::default().fg(theme.accent))
                    .style(Style::default().bg(theme.surface).fg(theme.text)),
            ),
        popup,
    );
}

fn global_avg_remaining(agents: &[Agent]) -> f64 {
    let mut sum = 0.0;
    let mut count = 0usize;
    for agent in agents {
        if let Some(first) = agent.windows.first() {
            sum += (100.0 - first.used_pct).clamp(0.0, 100.0);
            count += 1;
        }
    }
    if count == 0 {
        100.0
    } else {
        sum / count as f64
    }
}

fn global_status(agents: &[Agent], loading: bool, theme: &Theme) -> (Color, &'static str) {
    if agents.is_empty() && loading {
        (theme.accent, "● SINCRONIZANDO")
    } else if agents
        .iter()
        .any(|a| matches!(a.health, Health::Crit | Health::Error))
    {
        (theme.red, "✖ CRÍTICO")
    } else if agents
        .iter()
        .any(|a| matches!(a.health, Health::Warn | Health::Cooldown))
    {
        (theme.amber, "▲ PRECAUCIÓN")
    } else {
        (theme.green, "● NOMINAL")
    }
}

fn health_symbol(health: Health) -> &'static str {
    match health {
        Health::Ok => "●",
        Health::Warn => "▲",
        Health::Crit => "✖",
        Health::Cooldown => "◷",
        Health::Error => "✖",
    }
}

fn short_agent_name(id: &str, name: &str) -> String {
    match id {
        id if id.starts_with("claude") => "Claude".into(),
        "agy" => "Antigrav.".into(),
        "copilot" => "Copilot".into(),
        "gemini" => "Gemini".into(),
        "router" => "Router".into(),
        _ => name.to_string(),
    }
}

pub(crate) fn short_window_label(label: &str) -> String {
    let lower = label.to_lowercase();
    if lower.contains("claude") && lower.contains("agy") {
        "Claude".into()
    } else if lower == "5h" || lower.ends_with("5h") {
        "5h".into()
    } else if lower.contains("semana") || lower.contains("week") {
        "sem".into()
    } else if lower == "día" || lower == "dia" {
        "día".into()
    } else if lower == "mes" {
        "mes".into()
    } else if lower.contains("43200") {
        "30d".into()
    } else {
        truncate_chars(label, 5)
    }
}

fn spanish_weekday(w: chrono::Weekday) -> &'static str {
    match w {
        chrono::Weekday::Mon => "lun",
        chrono::Weekday::Tue => "mar",
        chrono::Weekday::Wed => "mié",
        chrono::Weekday::Thu => "jue",
        chrono::Weekday::Fri => "vie",
        chrono::Weekday::Sat => "sáb",
        chrono::Weekday::Sun => "dom",
    }
}

fn spanish_weekday_2(w: chrono::Weekday) -> &'static str {
    match w {
        chrono::Weekday::Mon => "lu",
        chrono::Weekday::Tue => "ma",
        chrono::Weekday::Wed => "mi",
        chrono::Weekday::Thu => "ju",
        chrono::Weekday::Fri => "vi",
        chrono::Weekday::Sat => "sá",
        chrono::Weekday::Sun => "do",
    }
}

fn gradient_3_stops(stops: [(u8, u8, u8); 3], t: f64) -> Color {
    let t = t.clamp(0.0, 1.0);
    if t < 0.5 {
        blend_rgb(stops[1], stops[0], t * 2.0)
    } else {
        blend_rgb(stops[2], stops[1], (t - 0.5) * 2.0)
    }
}

fn blend_rgb(a: (u8, u8, u8), b: (u8, u8, u8), b_weight: f64) -> Color {
    let w = b_weight.clamp(0.0, 1.0);
    let r = (a.0 as f64 * (1.0 - w) + b.0 as f64 * w).round() as u8;
    let g = (a.1 as f64 * (1.0 - w) + b.1 as f64 * w).round() as u8;
    let bl = (a.2 as f64 * (1.0 - w) + b.2 as f64 * w).round() as u8;
    Color::Rgb(r, g, bl)
}

fn write_str_clipped(
    buf: &mut ratatui::buffer::Buffer,
    x: u16,
    y: u16,
    max_x: u16,
    text: &str,
    style: Style,
    bg: Color,
) {
    let mut tmp = [0u8; 4];
    for (i, ch) in text.chars().enumerate() {
        let cx = x + i as u16;
        if cx >= max_x {
            break;
        }
        if let Some(cell) = buf.cell_mut((cx, y)) {
            cell.set_symbol(ch.encode_utf8(&mut tmp))
                .set_style(style)
                .set_bg(bg);
        }
    }
}

pub(crate) fn truncate_chars(text: &str, max_chars: usize) -> String {
    let count = text.chars().count();
    if count <= max_chars {
        text.to_string()
    } else if max_chars <= 1 {
        text.chars().take(max_chars).collect()
    } else {
        let mut s: String = text.chars().take(max_chars - 1).collect();
        s.push('…');
        s
    }
}

pub(crate) fn format_compact_count(value: u64) -> String {
    if value >= 1_000_000 {
        format!("{:.1}M", value as f64 / 1_000_000.0)
    } else if value >= 10_000 {
        format!("{:.1}K", value as f64 / 1_000.0)
    } else {
        value.to_string()
    }
}

fn max_used(agent: &Agent) -> f64 {
    agent
        .windows
        .iter()
        .map(|window| window.used_pct)
        .fold(0.0, f64::max)
}

fn nearest_reset(agent: &Agent) -> i64 {
    agent
        .windows
        .iter()
        .filter_map(|window| window.resets_at.as_ref())
        .map(|reset| reset.timestamp())
        .min()
        .unwrap_or(i64::MAX)
}

pub fn format_reset(reset: Option<&DateTime<Local>>) -> String {
    let Some(reset) = reset else {
        return "sin reinicio".into();
    };
    let remaining_seconds = reset
        .signed_duration_since(Local::now())
        .num_seconds()
        .max(0);
    let remaining = (remaining_seconds + 59) / 60;
    if remaining == 0 {
        "reinicia en 0m".into()
    } else if remaining >= 60 {
        format!("reinicia en {}h {}m", remaining / 60, remaining % 60)
    } else {
        format!("reinicia en {remaining}m")
    }
}

pub(crate) fn format_reset_short(reset: Option<&DateTime<Local>>) -> String {
    let Some(reset) = reset else {
        return "sin reinicio".into();
    };
    let remaining_seconds = reset
        .signed_duration_since(Local::now())
        .num_seconds()
        .max(0);
    let remaining = (remaining_seconds + 59) / 60;
    if remaining == 0 {
        "↻ en 0m".into()
    } else if remaining >= 24 * 60 {
        let days = remaining / (24 * 60);
        let hours = (remaining % (24 * 60)) / 60;
        if hours > 0 {
            format!("↻ en {days}d {hours}h")
        } else {
            format!("↻ en {days}d")
        }
    } else if remaining >= 60 {
        format!("↻ en {}h {}m", remaining / 60, remaining % 60)
    } else {
        format!("↻ en {remaining}m")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::backend::TestBackend;

    fn render_buffer_text(width: u16, height: u16, configure: impl FnOnce(&mut App)) -> String {
        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).expect("TestBackend should initialize");
        let mut app = App::new();
        app.agents = crate::fixture::agents();
        app.raw_agents = app.agents.clone();
        app.paces =
            crate::calculate_paces(&app.agents, true).expect("fixture paces should be calculable");
        app.loading = false;
        app.fill_step = FILL_ANIMATION_STEPS;
        configure(&mut app);
        terminal
            .draw(|frame| render(frame, &app))
            .expect("frame should render");
        let buffer = terminal.backend().buffer();
        (0..height)
            .map(|y| {
                (0..width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<Vec<_>>()
                    .join("")
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn formats_reset_duration_in_hours_and_minutes() {
        let reset = Local::now() + chrono::Duration::minutes(80);
        assert_eq!(format_reset(Some(&reset)), "reinicia en 1h 20m");
        assert_eq!(format_reset(None), "sin reinicio");
        assert_eq!(format_reset_short(Some(&reset)), "↻ en 1h 20m");
        assert_eq!(format_reset_short(None), "sin reinicio");
    }

    #[test]
    fn renders_a_140_by_45_frame() {
        let frame = render_buffer_text(140, 45, |_| {});
        assert!(frame.contains("HANGAR DE TANQUES"));
        assert!(frame.contains("PILOTO AUTOMÁTICO"));
        assert!(frame.contains("REINICIOS DE CUOTA"));
        assert!(frame.contains("MAPA DE ACTIVIDAD"));
        assert!(frame.contains("NO LLEGA"));
        assert!(frame.contains("🔥"));
        assert!(frame.contains("┃"));
        println!("--- FRAME 140x45 ---\n{frame}\n--- END FRAME 140x45 ---");
    }

    #[test]
    fn renders_a_100_by_30_frame() {
        let frame = render_buffer_text(100, 30, |_| {});
        assert!(frame.contains("HANGAR DE TANQUES"));
        assert!(frame.contains("PILOTO AUTOMÁTICO"));
        assert!(frame.contains("MAPA DE ACTIVIDAD"));
        println!("--- FRAME 100x30 ---\n{frame}\n--- END FRAME 100x30 ---");
    }

    #[test]
    fn renders_the_flight_tab_with_process_and_router_sections() {
        let frame = render_buffer_text(140, 45, |app| {
            app.tab = DashboardTab::Flight;
            app.process_snapshot = ProcessSnapshot {
                processes: vec![procs::ProcessEntry {
                    id: "claude".into(),
                    agent: "Claude".into(),
                    pid: 4242,
                    cpu_pct: 12.5,
                    rss_kib: 1024 * 512,
                    uptime_secs: 3_600,
                    cwd: "~/project".into(),
                    task: "revisar panel".into(),
                    child_count: 2,
                }],
                memory_total_kib: 1024 * 1024,
                cpu_capacity_pct: 800.0,
                router_jobs: vec![crate::collect::RunningJob {
                    backend: "gh-copilot".into(),
                    minutes: 3,
                }],
                router_enabled: true,
            };
        });
        assert!(frame.contains("En vuelo"));
        assert!(frame.contains("Claude"));
        assert!(frame.contains("revisar panel"));
        assert!(frame.contains("Trabajos del router en curso"));
        assert!(frame.contains("gh-copilot · 3 min"));
    }

    #[test]
    fn renders_detail_help_and_themes_without_panicking() {
        let detail = render_buffer_text(120, 36, |app| {
            app.detail = true;
            app.theme = ThemeId::Synthwave;
        });
        assert!(detail.contains("FICHA TÉCNICA DEL AGENTE"));
        assert!(detail.contains("VENTANAS DE CUOTA"));
        assert!(detail.contains("MÉTRICAS"));
        assert!(detail.contains("USO REAL"));
        assert!(detail.contains("NO LLEGA"));

        let help = render_buffer_text(120, 36, |app| {
            app.show_help = true;
            app.theme = ThemeId::Nord;
        });
        assert!(help.contains("AYUDA · MISSION CONTROL"));
        assert!(help.contains("NORD"));
    }
}
