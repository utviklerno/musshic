use anyhow::Result;
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, ModifierKeyCode};
use ratatui::buffer::Buffer;
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, Gauge, List, ListItem, ListState, Paragraph, Wrap};
use ratatui::Frame;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use crate::config::{self, PlaybackConfig, ResourceConfig, ServerConfig, UiConfig};
use crate::icons::{legacy_peak_glyphs_available, Icons};
use crate::library::{self, LibraryIndex};
use crate::likes::{LikedAlbum, LikedSong, Likes};
use crate::mpris::{MediaCommand, MediaControls, MediaSnapshot};
use crate::player::{Player, PlayerEvent};
use crate::playlist;
use crate::remote::{self, CompatState, RemoteCompat, RemoteSession};
use crate::search::{self, SearchIndex};
use crate::spectrum::{Bands, PeakStyle, StereoSpectrum};
use crate::theme::{self, Theme};
use crate::transport::{Entry, PathKind, TrackInfo, Transport};

type ListResult = (u64, String, Result<Vec<Entry>, String>);

const HOME_URI: &str = "musshic://home";
const LIKED_SONGS_URI: &str = "musshic://liked-songs";
const LIKED_ALBUMS_URI: &str = "musshic://liked-albums";
const PLAYLIST_URI: &str = "musshic://playlist";
const RESOURCE_URI: &str = "musshic://resource/";

#[derive(Clone)]
struct NavState {
    cwd: String,
    root: String,
    root_name: String,
    selected: usize,
    playlist: Option<PlaylistView>,
}

#[derive(Clone)]
struct PlaylistView {
    name: String,
    tracks: Vec<Track>,
}

enum LikeTarget {
    Song(LikedSong),
    Album(LikedAlbum),
}

fn is_virtual(cwd: &str) -> bool {
    cwd.starts_with("musshic://")
}

fn is_artwork_dir(name: &str) -> bool {
    matches!(
        name.trim().to_ascii_lowercase().as_str(),
        "covers" | "cover" | "scans" | "scan" | "artwork" | "art" | "images" | "pictures"
    )
}

struct Browser {
    cwd: String,
    root: String,
    root_name: String,
    entries: Vec<Entry>,
    selected: usize,
    loading: bool,
}

impl Browser {
    fn has_root(&self) -> bool {
        !self.root.is_empty()
    }
}

#[derive(Clone)]
struct Track {
    path: String,
    title: String,
}

impl Track {
    fn new(path: String) -> Self {
        Self {
            title: playlist::title_for(&path),
            path,
        }
    }
}

enum Output {
    Local(Player),
    Remote(RemoteSession),
}

impl Output {
    fn is_remote(&self) -> bool {
        matches!(self, Output::Remote(_))
    }

    fn load(&self, transport: &Transport, path: &str, seek: f64) -> Result<()> {
        match self {
            Output::Local(player) => {
                let command = transport.play_command(path, seek);
                player.pause(false);
                player.load(command, seek);
                Ok(())
            }
            Output::Remote(session) => session.load(path, seek),
        }
    }

    fn stop(&self) {
        match self {
            Output::Local(player) => player.stop(),
            Output::Remote(session) => session.stop(),
        }
    }

    fn toggle_pause(&self) {
        match self {
            Output::Local(player) => player.toggle_pause(),
            Output::Remote(session) => session.toggle_pause(),
        }
    }

    fn is_paused(&self) -> bool {
        match self {
            Output::Local(player) => player.is_paused(),
            Output::Remote(session) => session.is_paused(),
        }
    }

    fn set_volume(&self, volume: f32) {
        match self {
            Output::Local(player) => player.set_volume(volume),
            Output::Remote(session) => session.set_volume(volume),
        }
    }

    fn position_secs(&self) -> f64 {
        match self {
            Output::Local(player) => player.position_secs(),
            Output::Remote(session) => session.position_secs(),
        }
    }

    fn is_active(&self) -> bool {
        match self {
            Output::Local(player) => player.is_active(),
            Output::Remote(session) => session.is_active(),
        }
    }

    fn poll(&self) -> Option<PlayerEvent> {
        match self {
            Output::Local(player) => player.poll(),
            Output::Remote(session) => session.poll(),
        }
    }

    fn device_error(&self) -> Option<String> {
        match self {
            Output::Local(player) => player.device_error(),
            Output::Remote(_) => None,
        }
    }

    fn local_snapshot(&self) -> Bands {
        match self {
            Output::Local(player) => player.monitor_snapshot(),
            Output::Remote(_) => Bands::default(),
        }
    }

    fn remote_bars(&self) -> Option<(Bands, Bands)> {
        match self {
            Output::Remote(session) => Some((session.bars(), session.peaks())),
            Output::Local(_) => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MenuAction {
    ToggleRemote,
    Filter,
    Resources,
    Themes,
    Playlists,
    RefreshInventory,
    Help,
    Quit,
}

struct MenuEntry {
    label: String,
    hint: String,
    enabled: bool,
    action: MenuAction,
}

struct ThemeChoice {
    value: String,
    label: String,
    hint: String,
}

fn same_theme(a: &str, b: &str) -> bool {
    let canonical = |name: &str| match name.trim().to_ascii_lowercase().as_str() {
        "omarchy" | "system" => "auto".to_string(),
        "grayscale" | "gray" | "grey" => "greyscale".to_string(),
        "green" | "terminal green" => "terminal-green".to_string(),
        "pink" | "super pink" | "superpink" | "hot-pink" => "super-pink".to_string(),
        "lgbtq" | "lgbtq+" | "pride" | "rainbow" => "lgbt".to_string(),
        other => other.to_string(),
    };
    canonical(a) == canonical(b)
}

fn theme_choices() -> Vec<ThemeChoice> {
    let mut choices = vec![
        ThemeChoice {
            value: "auto".into(),
            label: "System".into(),
            hint: "follow Omarchy · greyscale when absent".into(),
        },
        ThemeChoice {
            value: "greyscale".into(),
            label: "Greyscale".into(),
            hint: "neutral monochrome".into(),
        },
        ThemeChoice {
            value: "terminal-green".into(),
            label: "Terminal Green".into(),
            hint: "green on black".into(),
        },
        ThemeChoice {
            value: "super-pink".into(),
            label: "Super Pink".into(),
            hint: "hot pink everywhere".into(),
        },
        ThemeChoice {
            value: "lgbt".into(),
            label: "LGBTQ+".into(),
            hint: "rainbow keys · pride palette".into(),
        },
    ];
    for name in theme::custom_themes() {
        if matches!(
            name.to_ascii_lowercase().as_str(),
            "auto"
                | "system"
                | "greyscale"
                | "grayscale"
                | "gray"
                | "grey"
                | "terminal-green"
                | "terminal green"
                | "green"
                | "super-pink"
                | "super pink"
                | "superpink"
                | "pink"
                | "hot-pink"
                | "lgbt"
                | "lgbtq"
                | "lgbtq+"
                | "pride"
                | "rainbow"
                | "dark"
                | "light"
        ) {
            continue;
        }
        choices.push(ThemeChoice {
            value: name.clone(),
            label: name,
            hint: "custom theme file".into(),
        });
    }
    choices
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FilterMode {
    LastAdded,
    Album,
    Artist,
}

impl FilterMode {
    fn label(self) -> &'static str {
        match self {
            FilterMode::LastAdded => "Last added",
            FilterMode::Album => "Album title",
            FilterMode::Artist => "Artist",
        }
    }

    fn index(self) -> usize {
        match self {
            FilterMode::LastAdded => 0,
            FilterMode::Album => 1,
            FilterMode::Artist => 2,
        }
    }

    fn from_index(index: usize) -> Self {
        match index {
            1 => FilterMode::Album,
            2 => FilterMode::Artist,
            _ => FilterMode::LastAdded,
        }
    }
}

#[derive(Clone)]
enum FilterLevel {
    Artists,
    Albums { artist: String },
    Tracks {
        artist: String,
        album: Option<String>,
        label: String,
    },
}

#[derive(Clone)]
struct FilterRow {
    label: String,
    artist: String,
    album: Option<String>,
    path: Option<String>,
}

#[derive(Clone)]
struct FilterSnapshot {
    level: FilterLevel,
    selected: usize,
}

struct FilterView {
    mode: FilterMode,
    level: FilterLevel,
    rows: Vec<FilterRow>,
    selected: usize,
    songs: Vec<Track>,
    stack: Vec<FilterSnapshot>,
}


type IndexResult = Result<(String, bool, LibraryIndex), String>;
type SearchResult = (String, Result<SearchIndex, String>);

#[derive(Clone)]
enum Popup {
    Playlists { selected: usize },
    Resources { selected: usize },
    Menu { selected: usize },
    Themes { selected: usize },
    Filter { selected: usize },
    Fuzzy { query: String },
    SaveAs { input: String },
    AddResource {
        name: String,
        path: String,
        field: AddField,
    },
    Help,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AddField {
    Name,
    Path,
}

struct Status {
    text: String,
    error: bool,
}

struct App {
    transport: Transport,
    cfg: ServerConfig,
    config_dirty: bool,
    theme: Theme,
    icons: Icons,
    detail_titles: bool,
    browser: Browser,
    queue: Vec<Track>,
    current: Option<usize>,
    output: Option<Output>,
    remote_compat: RemoteCompat,
    remote_checking: bool,
    remote_tx: mpsc::Sender<Result<remote::Activation, String>>,
    remote_rx: mpsc::Receiver<Result<remote::Activation, String>>,
    pending_switch: Option<Option<usize>>,
    remote_levels: Bands,
    remote_peaks: Bands,
    filter: Option<FilterView>,
    search_index: Option<SearchIndex>,
    search_root: String,
    search_root_name: String,
    search_loading: bool,
    search_progress: usize,
    search_tx: mpsc::Sender<SearchResult>,
    search_rx: mpsc::Receiver<SearchResult>,
    search_progress_tx: mpsc::Sender<usize>,
    search_progress_rx: mpsc::Receiver<usize>,
    fuzzy_query: String,
    fuzzy_results: Vec<usize>,
    fuzzy_selected: usize,
    pending_play: Option<String>,
    library_index: Option<LibraryIndex>,
    index_root: String,
    index_loading: bool,
    index_tx: mpsc::Sender<IndexResult>,
    index_rx: mpsc::Receiver<IndexResult>,
    index_progress: usize,
    index_progress_tx: mpsc::Sender<usize>,
    index_progress_rx: mpsc::Receiver<usize>,
    spinner: u64,
    spectrum: StereoSpectrum,
    peak_style: PeakStyle,
    visualizer: bool,
    volume: f32,
    status: Option<Status>,
    popup: Option<Popup>,
    playlists: Vec<String>,
    loaded_playlist: Option<String>,
    playlist_view: Option<PlaylistView>,
    likes: Likes,
    history: Vec<NavState>,
    forward: Vec<NavState>,
    pending_select: Option<usize>,
    filter_return: Option<NavState>,
    durations: HashMap<String, f64>,
    should_quit: bool,
    list_tx: mpsc::Sender<ListResult>,
    list_rx: mpsc::Receiver<ListResult>,
    list_gen: u64,
    dir_cache: HashMap<String, Vec<Entry>>,
    refresh_pending: bool,
    page_step: isize,
    duration_tx: mpsc::Sender<Vec<(String, Option<f64>)>>,
    duration_rx: mpsc::Receiver<Vec<(String, Option<f64>)>>,
    probing: HashSet<String>,
    info_tx: mpsc::Sender<(String, Result<TrackInfo, String>)>,
    info_rx: mpsc::Receiver<(String, Result<TrackInfo, String>)>,
    info_cache: HashMap<String, Result<TrackInfo, String>>,
    info_pending: Option<String>,
    last_device_error: Option<String>,
    shift_held: bool,
    shift_until: Option<Instant>,
    media: Option<MediaControls>,
}

pub fn run(host_arg: Option<String>, remote_requested: bool, mpris_enabled: bool) -> Result<()> {
    let local = config::load_local()?;
    let host = config::resolve_host(&local, host_arg.as_deref());

    if host.target.is_some() {
        eprintln!("musshic: connecting to {} ...", host.name);
    }
    let transport = Transport::connect(&host)?;
    let cfg = load_server_config(&transport)?;
    let theme = Theme::load(&cfg.ui.theme);
    let durations = load_durations();

    let mut compat = if transport.is_remote() {
        remote::precheck(&transport)
    } else {
        RemoteCompat::incompatible(vec![
            "the local host is already the playback machine".into(),
        ])
    };

    let mut initial_remote = None;
    if remote_requested {
        if transport.is_remote() {
            eprintln!("musshic: checking remote playback on {} ...", transport.label);
            if compat.is_incompatible() {
                eprintln!("musshic: Not compatible for remote play");
                for detail in &compat.details {
                    eprintln!("  - {detail}");
                }
                eprintln!("musshic: continuing with local playback");
            } else {
                match remote::activate(&transport) {
                    Ok(activation) => {
                        initial_remote = Some(activation.session);
                        compat = activation.compat;
                    }
                    Err(err) => {
                        eprintln!("musshic: Not compatible for remote play: {err:#}");
                        eprintln!("musshic: continuing with local playback");
                        compat = RemoteCompat::incompatible(vec![format!("{err:#}")]);
                    }
                }
            }
        } else {
            eprintln!(
                "musshic: Not compatible for remote play: the local host is already the playback machine"
            );
        }
    }

    let mut terminal = ratatui::init();
    let keyboard_enhanced = matches!(
        crossterm::terminal::supports_keyboard_enhancement(),
        Ok(true)
    );
    if keyboard_enhanced {
        use crossterm::event::{
            KeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
        };
        let _ = crossterm::execute!(
            std::io::stdout(),
            PushKeyboardEnhancementFlags(
                KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES
                    | KeyboardEnhancementFlags::REPORT_EVENT_TYPES
                    | KeyboardEnhancementFlags::REPORT_ALL_KEYS_AS_ESCAPE_CODES
            )
        );
    }

    let mut audio_debug = None;
    if let Err(err) = draw_boot_screen(
        &mut terminal,
        &theme,
        &transport.label,
        BootAudio::Starting,
        None,
    ) {
        ratatui::restore();
        return Err(err);
    }

    let output = if let Some(session) = initial_remote {
        if let Err(err) = draw_boot_screen(
            &mut terminal,
            &theme,
            &transport.label,
            BootAudio::Remote,
            None,
        ) {
            ratatui::restore();
            return Err(err);
        }
        thread::sleep(Duration::from_millis(450));
        Some(Output::Remote(session))
    } else {
        match Player::new(cfg.playback.volume) {
            Ok(player) => {
                if let Err(err) = draw_boot_screen(
                    &mut terminal,
                    &theme,
                    &transport.label,
                    BootAudio::Local,
                    None,
                ) {
                    ratatui::restore();
                    return Err(err);
                }
                thread::sleep(Duration::from_millis(450));
                Some(Output::Local(player))
            }
            Err(err) => {
                if std::env::var_os("MUSSHIC_DEBUG").is_some() {
                    audio_debug = Some(format!("{err:#}"));
                }
                let hint = if transport.is_remote() && !remote_requested {
                    format!(
                        "or start playback on {} with `musshic play {} --remote`",
                        transport.label, transport.label
                    )
                } else {
                    "start PipeWire/PulseAudio or check your sound output".to_string()
                };
                if let Err(err) = draw_boot_screen(
                    &mut terminal,
                    &theme,
                    &transport.label,
                    BootAudio::Unavailable,
                    Some(&hint),
                ) {
                    ratatui::restore();
                    return Err(err);
                }
                thread::sleep(Duration::from_millis(1800));
                None
            }
        }
    };

    let likes = match transport.read_likes() {
        Ok(Some(text)) => match Likes::from_toml(&text) {
            Ok(likes) => likes,
            Err(err) => {
                eprintln!("musshic: warning: {err:#}; starting with empty likes");
                Likes::default()
            }
        },
        Ok(None) => Likes::default(),
        Err(err) => {
            eprintln!("musshic: warning: could not read likes: {err:#}");
            Likes::default()
        }
    };

    let media = if mpris_enabled {
        MediaControls::start()
    } else {
        None
    };
    let mut app = App::new(
        transport, cfg, theme, output, durations, compat, media, likes,
    );
    app.go_home();
    if app.cfg.library.resources.is_empty() {
        app.popup = Some(Popup::Resources { selected: 0 });
    }
    if app.output.is_none() {
        let hint = if app.transport.is_remote() && !remote_requested {
            format!(
                "No local audio output. Use `musshic play {} --remote` to play on the host.",
                app.transport.label
            )
        } else {
            "No audio output found. Start PipeWire/PulseAudio or connect a device.".to_string()
        };
        app.set_error(hint);
    }

    let result = app.run(&mut terminal);
    if keyboard_enhanced {
        let _ = crossterm::execute!(
            std::io::stdout(),
            crossterm::event::PopKeyboardEnhancementFlags
        );
    }
    ratatui::restore();

    if let Some(err) = audio_debug {
        eprintln!("musshic: audio output unavailable: {err}");
    }
    if app.config_dirty {
        if let Ok(text) = app.cfg.to_toml() {
            if let Err(err) = app.transport.write_config(&text) {
                eprintln!("musshic: could not save config: {err:#}");
            }
        }
    }
    save_durations(&app.durations);
    result
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BootAudio {
    Starting,
    Local,
    Remote,
    Unavailable,
}

fn boot_step(theme: &Theme, mark: &str, label: &str, value: &str, color: Color) -> Line<'static> {
    Line::from(vec![
        Span::raw("  "),
        Span::styled(
            format!("[{mark}] "),
            Style::default().fg(color).add_modifier(Modifier::BOLD),
        ),
        Span::styled(format!("{label:<10}"), Style::default().fg(theme.dim)),
        Span::styled(value.to_string(), Style::default().fg(theme.fg)),
    ])
}

/// A small boot screen so slow device probing and failures have somewhere to
/// happen other than the user's shell.
fn draw_boot_screen(
    terminal: &mut ratatui::DefaultTerminal,
    theme: &Theme,
    host_label: &str,
    audio: BootAudio,
    hint: Option<&str>,
) -> Result<()> {
    let logo = [
        r"                       _     _       ",
        r" _ __ ___  _   _ ___ ___| |__ (_) ___ ",
        r"| '_ ` _ \| | | / __/ __| '_ \| |/ __|",
        r"| | | | | | |_| \__ \__ \ | | | | (__ ",
        r"|_| |_| |_|\__,_|___/___/_| |_|_|\___|",
    ];
    let mut lines: Vec<Line<'static>> = logo
        .iter()
        .map(|line| {
            Line::from(Span::styled(
                *line,
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            ))
        })
        .collect();
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        "SSH-native music player",
        Style::default().fg(theme.dim),
    )));
    lines.push(Line::from(""));
    lines.push(boot_step(
        theme,
        "ok",
        "transport",
        host_label,
        theme.good,
    ));
    let (mark, value, color) = match audio {
        BootAudio::Starting => ("..", "starting", theme.warn),
        BootAudio::Local => ("ok", "ready", theme.good),
        BootAudio::Remote => ("ok", "remote playback", theme.good),
        BootAudio::Unavailable => ("!!", "no output device", theme.error),
    };
    lines.push(boot_step(theme, mark, "audio", value, color));
    if audio == BootAudio::Unavailable {
        if let Some(hint) = hint {
            lines.push(Line::from(Span::styled(
                format!("                 {hint}"),
                Style::default().fg(theme.dim),
            )));
        }
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        format!("v{}", env!("CARGO_PKG_VERSION")),
        Style::default().fg(theme.dim),
    )));

    terminal.draw(|frame| {
        let area = frame.area();
        frame.render_widget(
            Block::default().style(Style::default().bg(theme.bg)),
            area,
        );
        let width = lines.iter().map(Line::width).max().unwrap_or(0) as u16;
        let height = lines.len() as u16;
        let box_width = width.saturating_add(4).min(area.width.max(1));
        let box_height = height.min(area.height.max(1));
        let rect = Rect {
            x: area.x + area.width.saturating_sub(box_width) / 2,
            y: area.y + area.height.saturating_sub(box_height) / 2,
            width: box_width,
            height: box_height,
        };
        frame.render_widget(Paragraph::new(lines), rect);
    })?;
    Ok(())
}

fn load_server_config(transport: &Transport) -> Result<ServerConfig> {
    let text = transport.read_config()?;
    match text {
        Some(text) => match ServerConfig::from_toml(&text) {
            Ok(cfg) => Ok(cfg),
            Err(err) => {
                eprintln!("musshic: warning: {err:#}; using defaults");
                Ok(default_config())
            }
        },
        None => {
            let cfg = default_config();
            transport.write_config(&cfg.to_toml()?)?;
            Ok(cfg)
        }
    }
}

pub fn default_config() -> ServerConfig {
    ServerConfig {
        version: 2,
        library: config::LibraryConfig::default(),
        ui: UiConfig::default(),
        playback: PlaybackConfig::default(),
    }
}

fn load_durations() -> HashMap<String, f64> {
    let mut map = HashMap::new();
    let path = match config::durations_path() {
        Ok(path) => path,
        Err(_) => return map,
    };
    if let Ok(text) = fs::read_to_string(path) {
        for line in text.lines() {
            if let Some((path, value)) = line.rsplit_once('\t') {
                if let Ok(seconds) = value.parse::<f64>() {
                    map.insert(path.to_string(), seconds);
                }
            }
        }
    }
    map
}

fn save_durations(durations: &HashMap<String, f64>) {
    let path = match config::durations_path() {
        Ok(path) => path,
        Err(_) => return,
    };
    if config::ensure_parent(&path).is_err() {
        return;
    }
    let mut lines: Vec<String> = durations
        .iter()
        .map(|(path, seconds)| format!("{path}\t{seconds:.3}"))
        .collect();
    lines.sort();
    let _ = fs::write(path, lines.join("\n"));
}

impl App {
    fn new(
        transport: Transport,
        cfg: ServerConfig,
        theme: Theme,
        output: Option<Output>,
        durations: HashMap<String, f64>,
        remote_compat: RemoteCompat,
        media: Option<MediaControls>,
        likes: Likes,
    ) -> Self {
        let volume = cfg.playback.volume;
        // The terminal font lives on the client, so a remote host's config
        // cannot describe it. Env and auto-detection still apply.
        let icon_preference = if transport.is_remote() {
            "auto"
        } else {
            cfg.ui.icons.as_str()
        };
        let icons = Icons::detect(icon_preference);
        // The spectrum is drawn by the client, so a remote host's config
        // cannot describe the client terminal's font either.
        let peak_preference = std::env::var("MUSSHIC_SPECTRUM_PEAKS").unwrap_or_else(|_| {
            if transport.is_remote() {
                "auto".to_string()
            } else {
                cfg.ui.spectrum_peaks.clone()
            }
        });
        let peak_style = PeakStyle::resolve(&peak_preference, legacy_peak_glyphs_available());
        if let Some(output) = &output {
            output.set_volume(volume);
        }
        let (list_tx, list_rx) = mpsc::channel();
        let (duration_tx, duration_rx) = mpsc::channel();
        let (info_tx, info_rx) = mpsc::channel();
        let (search_tx, search_rx) = mpsc::channel();
        let (search_progress_tx, search_progress_rx) = mpsc::channel();
        let (remote_tx, remote_rx) = mpsc::channel();
        let (index_tx, index_rx) = mpsc::channel();
        let (index_progress_tx, index_progress_rx) = mpsc::channel();
        let visualizer = cfg.ui.visualizer != "off";
        Self {
            transport,
            cfg,
            config_dirty: false,
            theme,
            icons,
            detail_titles: false,
            browser: Browser {
                cwd: String::new(),
                root: String::new(),
                root_name: String::new(),
                entries: Vec::new(),
                selected: 0,
                loading: false,
            },
            queue: Vec::new(),
            current: None,
            output,
            remote_compat,
            remote_checking: false,
            remote_tx,
            remote_rx,
            pending_switch: None,
            remote_levels: Bands::default(),
            remote_peaks: Bands::default(),
            filter: None,
            search_index: None,
            search_root: String::new(),
            search_root_name: String::new(),
            search_loading: false,
            search_progress: 0,
            search_tx,
            search_rx,
            search_progress_tx,
            search_progress_rx,
            fuzzy_query: String::new(),
            fuzzy_results: Vec::new(),
            fuzzy_selected: 0,
            pending_play: None,
            library_index: None,
            index_root: String::new(),
            index_loading: false,
            index_tx,
            index_rx,
            index_progress: 0,
            index_progress_tx,
            index_progress_rx,
            spinner: 0,
            spectrum: StereoSpectrum::new(64),
            peak_style,
            visualizer,
            volume,
            status: None,
            popup: None,
            playlists: Vec::new(),
            loaded_playlist: None,
            playlist_view: None,
            likes,
            history: Vec::new(),
            forward: Vec::new(),
            pending_select: None,
            filter_return: None,
            durations,
            should_quit: false,
            list_tx,
            list_rx,
            list_gen: 0,
            dir_cache: HashMap::new(),
            refresh_pending: false,
            page_step: 10,
            duration_tx,
            duration_rx,
            probing: HashSet::new(),
            info_tx,
            info_rx,
            info_cache: HashMap::new(),
            info_pending: None,
            last_device_error: None,
            shift_held: false,
            shift_until: None,
            media,
        }
    }

    fn run(&mut self, terminal: &mut ratatui::DefaultTerminal) -> Result<()> {
        while !self.should_quit {
            self.tick();
            terminal.draw(|frame| self.draw(frame))?;
            if event::poll(Duration::from_millis(50))? {
                if let Event::Key(key) = event::read()? {
                    match key.kind {
                        KeyEventKind::Press => self.on_key(key),
                        KeyEventKind::Release => self.on_key_release(key),
                        KeyEventKind::Repeat => {}
                    }
                }
            }
        }
        Ok(())
    }

    fn tick(&mut self) {
        self.spinner = self.spinner.wrapping_add(1);
        while let Ok(count) = self.index_progress_rx.try_recv() {
            self.index_progress = count;
        }
        if let Some(deadline) = self.shift_until {
            if Instant::now() >= deadline {
                self.shift_held = false;
                self.shift_until = None;
            }
        }
        self.handle_media_commands();
        while let Ok((generation, path, result)) = self.list_rx.try_recv() {
            if generation == self.list_gen {
                self.apply_listing(path, result);
            }
        }
        while let Ok(results) = self.duration_rx.try_recv() {
            for (path, duration) in results {
                self.probing.remove(&path);
                if let Some(seconds) = duration {
                    let key = self.duration_key(&path);
                    self.durations.insert(key, seconds);
                }
            }
        }
        while let Ok((path, result)) = self.info_rx.try_recv() {
            self.info_cache.insert(path, result);
            self.info_pending = None;
        }
        self.ensure_track_info();
        while let Ok(count) = self.search_progress_rx.try_recv() {
            self.search_progress = count;
        }
        while let Ok((root, result)) = self.search_rx.try_recv() {
            if root != self.search_root {
                continue;
            }
            self.search_loading = false;
            match result {
                Ok(index) => {
                    self.search_index = Some(index);
                    self.recompute_fuzzy();
                }
                Err(err) => self.set_error(err),
            }
        }
        while let Ok(result) = self.index_rx.try_recv() {
            self.index_loading = false;
            match result {
                Ok((root, cached, index)) => {
                    self.index_progress = 0;
                    let count = index.len();
                    self.index_root = root;
                    self.library_index = Some(index);
                    if self.filter.is_some() {
                        self.rebuild_filter();
                    }
                    if self.refresh_pending {
                        self.refresh_pending = false;
                        self.set_status("inventory refreshed");
                    } else {
                        self.set_status(format!(
                            "indexed {count} tracks{}",
                            if cached { " (cached)" } else { "" }
                        ));
                    }
                }
                Err(err) => {
                    self.refresh_pending = false;
                    self.index_progress = 0;
                    self.set_error(err);
                }
            }
        }

        while let Ok(result) = self.remote_rx.try_recv() {
            self.remote_checking = false;
            match result {
                Ok(activation) => {
                    self.remote_compat = activation.compat;
                    let index = self.pending_switch.take().flatten().or(self.current);
                    let position = self
                        .output
                        .as_ref()
                        .map(|output| output.position_secs())
                        .unwrap_or(0.0);
                    self.output = Some(Output::Remote(activation.session));
                    self.remote_levels = Bands::default();
                    self.remote_peaks = Bands::default();
                    self.set_status(format!(
                        "remote playback on {}",
                        self.transport.label
                    ));
                    if let Some(index) = index {
                        if index < self.queue.len() {
                            self.play_index(index, position);
                        }
                    }
                }
                Err(err) => {
                    self.pending_switch = None;
                    self.remote_compat =
                        RemoteCompat::incompatible(vec![err.clone()]);
                    self.set_error(format!("Not compatible for remote play: {err}"));
                }
            }
        }

        let mut events = Vec::new();
        let mut device_error = None;
        let mut snapshot = Bands::default();
        let mut remote_source = None;
        let mut active = false;
        let mut remote_output = false;
        if let Some(output) = &self.output {
            while let Some(event) = output.poll() {
                events.push(event);
            }
            device_error = output.device_error();
            active = output.is_active();
            remote_output = output.is_remote();
            if remote_output {
                remote_source = output.remote_bars();
            } else {
                snapshot = output.local_snapshot();
            }
        }

        if let Some(err) = device_error {
            if self.last_device_error.as_deref() != Some(err.as_str()) {
                self.last_device_error = Some(err.clone());
                self.set_error(err);
            }
        }

        if let Some((bars, peaks)) = remote_source {
            self.remote_levels = bars;
            self.remote_peaks = peaks;
        } else if remote_output {
            self.remote_levels = Bands::default();
            self.remote_peaks = Bands::default();
        } else if active {
            self.spectrum.update(&snapshot.left, &snapshot.right);
            self.spectrum.decay_peaks();
        } else {
            self.spectrum.decay();
            self.spectrum.decay_peaks();
        }

        for event in events {
            match event {
                PlayerEvent::Ended => self.next_track(true),
                PlayerEvent::Error(err) => self.set_error(err),
                PlayerEvent::Ready => {}
            }
        }

        self.publish_media();
        if let Some(error) = self.media.as_ref().and_then(|media| media.take_error()) {
            self.set_error(error);
        }
    }

    fn handle_media_commands(&mut self) {
        loop {
            let command = match self.media.as_ref().and_then(|media| media.poll()) {
                Some(command) => command,
                None => break,
            };
            match command {
                MediaCommand::PlayPause => {
                    if self.current.is_some() {
                        self.toggle_pause();
                    }
                }
                MediaCommand::Play => {
                    let paused = self
                        .output
                        .as_ref()
                        .map(|output| output.is_paused())
                        .unwrap_or(false);
                    let active = self
                        .output
                        .as_ref()
                        .map(|output| output.is_active())
                        .unwrap_or(false);
                    if paused {
                        self.toggle_pause();
                    } else if !active {
                        if let Some(index) = self.current.or_else(|| {
                            if self.queue.is_empty() {
                                None
                            } else {
                                Some(0)
                            }
                        }) {
                            self.play_index(index, 0.0);
                        }
                    }
                }
                MediaCommand::Pause => {
                    let paused = self
                        .output
                        .as_ref()
                        .map(|output| output.is_paused())
                        .unwrap_or(false);
                    let active = self
                        .output
                        .as_ref()
                        .map(|output| output.is_active())
                        .unwrap_or(true);
                    if active && !paused {
                        self.toggle_pause();
                    }
                }
                MediaCommand::Stop => {
                    if let Some(output) = &self.output {
                        output.stop();
                    }
                    self.set_status("stopped");
                }
                MediaCommand::Next => self.next_track(false),
                MediaCommand::Previous => self.previous_track(),
                MediaCommand::SeekBy(delta) => self.seek_by(delta),
                MediaCommand::SetPosition(position) => {
                    if let Some(index) = self.current {
                        self.play_index(index, position.max(0.0));
                    }
                }
                MediaCommand::SetVolume(volume) => {
                    self.volume = volume.clamp(0.0, 1.5);
                    if let Some(output) = &self.output {
                        output.set_volume(self.volume);
                    }
                    self.cfg.playback.volume = self.volume;
                    self.config_dirty = true;
                    self.set_status(format!("volume {:.0}%", self.volume * 100.0));
                }
            }
        }
    }

    fn publish_media(&self) {
        let media = match &self.media {
            Some(media) => media,
            None => return,
        };
        let track = match self.current_track() {
            Some(track) => track,
            None => {
                media.update(MediaSnapshot::default());
                return;
            }
        };
        let (artist, album) = if let Some(song) = self
            .likes
            .songs
            .iter()
            .find(|song| song.path == track.path)
        {
            (song.artist.clone(), song.album.clone())
        } else if let Some(index) = &self.library_index {
            match index.tracks.iter().find(|item| item.path == track.path) {
                Some(item) => (item.artist.clone(), item.album.clone()),
                None => library::derive_artist_album(&self.browser.root, &track.path),
            }
        } else {
            library::derive_artist_album(&self.browser.root, &track.path)
        };
        let position = self
            .output
            .as_ref()
            .map(|output| output.position_secs())
            .unwrap_or(0.0);
        let paused = self
            .output
            .as_ref()
            .map(|output| output.is_paused())
            .unwrap_or(false);
        let active = self
            .output
            .as_ref()
            .map(|output| output.is_active())
            .unwrap_or(false);
        let can_next = self
            .current
            .map(|index| index + 1 < self.queue.len())
            .unwrap_or(false);
        let can_prev = self
            .current
            .map(|index| index > 0 || self.queue.len() > 1)
            .unwrap_or(false);

        media.update(MediaSnapshot {
            track_path: track.path.clone(),
            title: track.title.clone(),
            artist,
            album,
            duration_secs: self.duration(),
            position_secs: position,
            paused,
            active,
            can_next,
            can_prev,
            volume: self.volume,
        });
    }

    fn go_home(&mut self) {
        self.filter = None;
        self.filter_return = None;
        self.playlist_view = None;
        self.browser.cwd = HOME_URI.into();
        self.browser.root.clear();
        self.browser.root_name = "Home".into();
        self.pending_select = self.cfg.library.default_index();
        self.browser.loading = false;
        self.load_virtual_list();
    }

    fn virtual_entries(&self) -> Vec<Entry> {
        let mut entries = Vec::new();
        match self.browser.cwd.as_str() {
            HOME_URI => {
                for resource in &self.cfg.library.resources {
                    entries.push(Entry {
                        name: resource.name.clone(),
                        is_dir: true,
                        size: 0,
                        mtime: 0,
                        path: format!("{RESOURCE_URI}{}", resource.name),
                    });
                }
                entries.push(Entry {
                    name: format!("Liked songs ({})", self.likes.songs.len()),
                    is_dir: true,
                    size: 0,
                    mtime: 0,
                    path: LIKED_SONGS_URI.into(),
                });
                entries.push(Entry {
                    name: format!("Liked albums ({})", self.likes.albums.len()),
                    is_dir: true,
                    size: 0,
                    mtime: 0,
                    path: LIKED_ALBUMS_URI.into(),
                });
            }
            LIKED_SONGS_URI => {
                for song in &self.likes.songs {
                    let name = if song.title.is_empty() {
                        playlist::title_for(&song.path)
                    } else {
                        song.title.clone()
                    };
                    entries.push(Entry {
                        name,
                        is_dir: false,
                        size: 0,
                        mtime: 0,
                        path: song.path.clone(),
                    });
                }
            }
            LIKED_ALBUMS_URI => {
                for album in &self.likes.albums {
                    let name = if album.artist.is_empty() || album.artist == "Unknown Artist" {
                        album.name.clone()
                    } else {
                        format!("{} · {}", album.name, album.artist)
                    };
                    entries.push(Entry {
                        name,
                        is_dir: true,
                        size: 0,
                        mtime: 0,
                        path: album.path.clone(),
                    });
                }
            }
            PLAYLIST_URI => {
                if let Some(view) = &self.playlist_view {
                    for track in &view.tracks {
                        entries.push(Entry {
                            name: track.title.clone(),
                            is_dir: false,
                            size: 0,
                            mtime: 0,
                            path: track.path.clone(),
                        });
                    }
                }
            }
            _ => {}
        }
        entries
    }

    fn load_virtual_list(&mut self) {
        let selected = self.pending_select.take().unwrap_or(0);
        self.browser.entries = self.virtual_entries();
        self.browser.selected = selected.min(self.browser.entries.len().saturating_sub(1));
        self.request_durations_for_entries();
    }

    fn navigate_virtual(&mut self, uri: &str, title: &str) {
        self.push_history();
        self.filter = None;
        self.filter_return = None;
        self.browser.cwd = uri.into();
        self.browser.root.clear();
        self.browser.root_name = title.into();
        self.pending_select = None;
        self.browser.loading = false;
        self.load_virtual_list();
    }

    fn snapshot_nav(&self) -> NavState {
        NavState {
            cwd: self.browser.cwd.clone(),
            root: self.browser.root.clone(),
            root_name: self.browser.root_name.clone(),
            selected: self.browser.selected,
            playlist: self.playlist_view.clone(),
        }
    }

    fn push_history(&mut self) {
        let snapshot = self.snapshot_nav();
        if !snapshot.cwd.is_empty() {
            self.history.push(snapshot);
        }
        self.forward.clear();
    }

    fn navigate_back(&mut self) {
        if self.filter.is_some() {
            self.filter_back();
            return;
        }
        match self.history.pop() {
            Some(previous) => {
                let current = self.snapshot_nav();
                self.forward.push(current);
                self.restore_nav(previous);
            }
            None => self.set_status("beginning of history"),
        }
    }

    fn navigate_forward(&mut self) {
        if self.filter.is_some() {
            self.set_status("use backspace to leave a filter level");
            return;
        }
        match self.forward.pop() {
            Some(next) => {
                let current = self.snapshot_nav();
                self.history.push(current);
                self.restore_nav(next);
            }
            None => self.set_status("end of history"),
        }
    }

    fn restore_nav(&mut self, nav: NavState) {
        self.filter = None;
        self.filter_return = None;
        self.playlist_view = nav.playlist;
        self.browser.root = nav.root;
        self.browser.root_name = nav.root_name;
        self.browser.cwd = nav.cwd.clone();
        self.pending_select = Some(nav.selected);
        if is_virtual(&nav.cwd) {
            self.browser.loading = false;
            self.load_virtual_list();
        } else {
            self.browser.entries.clear();
            self.browser.loading = true;
            self.request_listing(nav.cwd);
        }
    }

    fn resource_index_for_path(&self, path: &str) -> Option<usize> {
        self.cfg
            .library
            .resources
            .iter()
            .enumerate()
            .filter(|(_, resource)| {
                let root = self.transport.expand(&resource.path);
                let root = root.trim_end_matches('/');
                path == root || path.starts_with(&format!("{root}/"))
            })
            .max_by_key(|(_, resource)| self.transport.expand(&resource.path).len())
            .map(|(index, _)| index)
    }

    fn open_album_folder(&mut self, path: &str) {
        let index = match self.resource_index_for_path(path) {
            Some(index) => index,
            None => {
                self.set_error("that album is outside the configured resources");
                return;
            }
        };
        let resource = self.cfg.library.resources[index].clone();
        let root = match self.transport.canonical_dir(&self.transport.expand(&resource.path)) {
            Ok(root) => root,
            Err(err) => {
                self.set_error(format!("{err:#}"));
                return;
            }
        };
        let album = match self.transport.canonical_dir(path) {
            Ok(album) => album,
            Err(err) => {
                self.set_error(format!("{err:#}"));
                return;
            }
        };
        let root_trimmed = root.trim_end_matches('/');
        if album != root_trimmed && !album.starts_with(&format!("{root_trimmed}/")) {
            self.set_error("that album is outside the resource");
            return;
        }
        self.push_history();
        self.filter = None;
        self.filter_return = None;
        self.browser.root = root;
        self.browser.root_name = resource.name;
        self.browser.cwd = album.clone();
        self.pending_select = None;
        self.browser.entries.clear();
        self.browser.loading = true;
        self.request_listing(album);
    }

    fn request_durations_for_entries(&mut self) {
        let paths: Vec<String> = self
            .browser
            .entries
            .iter()
            .filter(|entry| !entry.is_dir)
            .map(|entry| entry.path.clone())
            .collect();
        self.request_durations(paths);
    }

    fn request_listing(&mut self, path: String) {
        self.request_listing_force(path, false);
    }

    fn request_listing_force(&mut self, path: String, force: bool) {
        if !self.browser.has_root() || is_virtual(&path) {
            return;
        }
        if !self.path_within_root(&path) {
            self.set_error("refusing to list outside the resource");
            return;
        }
        if !force {
            if let Some(entries) = self.dir_cache.get(&path).cloned() {
                self.apply_directory_entries(path, entries);
                return;
            }
        }
        self.list_gen = self.list_gen.wrapping_add(1);
        let generation = self.list_gen;
        self.browser.loading = true;
        let tx = self.list_tx.clone();
        let transport = self.transport.clone();
        thread::spawn(move || {
            let result = transport.list_dir(&path).map_err(|err| format!("{err:#}"));
            let _ = tx.send((generation, path, result));
        });
    }

    fn path_within_root(&self, path: &str) -> bool {
        if !self.browser.has_root() {
            return false;
        }
        let root = self.browser.root.trim_end_matches('/');
        if root.is_empty() {
            return path.starts_with('/');
        }
        path == root || path.starts_with(&format!("{root}/"))
    }

    fn open_resource(&mut self, index: usize) {
        let resource = match self.cfg.library.resources.get(index) {
            Some(resource) => resource.clone(),
            None => return,
        };
        let path = self.transport.expand(&resource.path);
        match self.transport.canonical_dir(&path) {
            Ok(real) => {
                self.browser.root = real.clone();
                self.browser.root_name = resource.name.clone();
                self.browser.cwd = real.clone();
                self.browser.entries.clear();
                self.browser.selected = 0;
                self.browser.loading = true;
                self.popup = None;
                self.filter = None;
                self.library_index = None;
                self.index_root.clear();
                self.request_listing(real);
            }
            Err(err) => self.set_error(format!("{err:#}")),
        }
    }

    fn enter_dir(&mut self, path: String) {
        match self.transport.canonical_dir(&path) {
            Ok(real) => {
                let root = self.browser.root.trim_end_matches('/').to_string();
                if real != root && !real.starts_with(&format!("{root}/")) {
                    self.set_error("that directory is outside the resource");
                    return;
                }
                self.browser.cwd = real.clone();
                self.request_listing(real);
            }
            Err(err) => self.set_error(format!("{err:#}")),
        }
    }

    fn reload(&mut self) {
        if is_virtual(&self.browser.cwd) {
            self.load_virtual_list();
            return;
        }
        if !self.browser.has_root() {
            return;
        }
        let cwd = self.browser.cwd.clone();
        self.refresh_pending = true;
        self.set_status("refreshing…");
        self.request_listing_force(cwd, true);
    }

    fn refresh_inventory(&mut self) {
        self.dir_cache.clear();
        self.library_index = None;
        self.index_root.clear();
        self.search_index = None;
        self.search_root.clear();
        self.fuzzy_results.clear();
        self.refresh_pending = true;
        if self.filter.is_some() {
            self.set_status("refreshing inventory…");
            self.request_index(true);
        } else if is_virtual(&self.browser.cwd) || !self.browser.has_root() {
            self.load_virtual_list();
            self.refresh_pending = false;
            self.set_status("inventory refreshed");
        } else {
            let cwd = self.browser.cwd.clone();
            self.set_status("refreshing inventory…");
            self.request_listing_force(cwd, true);
        }
    }

    fn apply_listing(&mut self, path: String, result: Result<Vec<Entry>, String>) {
        self.browser.loading = false;
        match result {
            Ok(entries) => {
                self.dir_cache.insert(path.clone(), entries.clone());
                self.apply_directory_entries(path, entries);
            }
            Err(err) => {
                self.pending_select = None;
                self.pending_play = None;
                self.refresh_pending = false;
                self.set_error(err);
            }
        }
    }

    fn apply_directory_entries(&mut self, path: String, mut entries: Vec<Entry>) {
        self.browser.loading = false;
        entries.retain(|entry| entry.is_dir || playlist::is_audio(&entry.name));
        entries.sort_by(|a, b| {
            b.is_dir
                .cmp(&a.is_dir)
                .then_with(|| folder_cmp(&a.name, &b.name))
        });
        if path != self.browser.root {
            entries.insert(
                0,
                Entry {
                    name: "..".into(),
                    is_dir: true,
                    size: 0,
                    mtime: 0,
                    path: parent_path(&path),
                },
            );
        }
        self.browser.cwd = path;
        self.browser.entries = entries;
        let default = self
            .browser
            .entries
            .iter()
            .position(|entry| entry.name != ".." && !is_artwork_dir(&entry.name))
            .or_else(|| {
                self.browser
                    .entries
                    .iter()
                    .position(|entry| entry.name != "..")
            })
            .unwrap_or(0);
        self.browser.selected = self
            .pending_select
            .take()
            .map(|selected| selected.min(self.browser.entries.len().saturating_sub(1)))
            .unwrap_or(default);
        if let Some(path) = self.pending_play.take() {
            if let Some(index) = self
                .browser
                .entries
                .iter()
                .position(|entry| !entry.is_dir && entry.path == path)
            {
                self.browser.selected = index;
                self.play_from_browser(&path);
            }
        }
        self.request_durations_for_entries();
        if self.refresh_pending {
            self.refresh_pending = false;
            self.set_status("inventory refreshed");
        }
    }

    fn on_key(&mut self, key: KeyEvent) {
        if matches!(
            key.code,
            KeyCode::Modifier(ModifierKeyCode::LeftShift)
                | KeyCode::Modifier(ModifierKeyCode::RightShift)
        ) {
            self.shift_held = true;
            self.shift_until = None;
            return;
        }
        if !key.modifiers.contains(KeyModifiers::SHIFT) {
            self.shift_held = false;
            self.shift_until = None;
        }
        if key.modifiers.contains(KeyModifiers::CONTROL)
            && matches!(key.code, KeyCode::Char('c'))
        {
            self.should_quit = true;
            return;
        }
        if self.popup.is_some() {
            self.on_popup_key(key);
            return;
        }

        // Enhanced keyboard protocols report Shift+letter as lowercase plus
        // SHIFT, which would otherwise trigger the plain binding.
        let code = match key.code {
            KeyCode::Char(c) if key.modifiers.contains(KeyModifiers::SHIFT) => {
                KeyCode::Char(shifted_char(c))
            }
            code => code,
        };

        match code {
            KeyCode::Char('q') => self.should_quit = true,
            KeyCode::Esc => {
                if self.filter.is_some() {
                    self.exit_filter();
                } else {
                    self.status = None;
                }
            }
            KeyCode::PageDown => {
                if self.filter.is_some() {
                    self.move_filter(self.page_step);
                } else {
                    self.move_selection(self.page_step);
                }
            }
            KeyCode::PageUp => {
                if self.filter.is_some() {
                    self.move_filter(-self.page_step);
                } else {
                    self.move_selection(-self.page_step);
                }
            }
            KeyCode::Char('j') | KeyCode::Down => {
                if self.filter.is_some() {
                    self.move_filter(1);
                } else {
                    self.move_selection(1);
                }
            }
            KeyCode::Char('k') | KeyCode::Up => {
                if self.filter.is_some() {
                    self.move_filter(-1);
                } else {
                    self.move_selection(-1);
                }
            }
            KeyCode::Char('g') => {
                if self.filter.is_some() {
                    self.select_filter_edge(false);
                } else {
                    self.select_edge(false);
                }
            }
            KeyCode::Char('G') => {
                if self.filter.is_some() {
                    self.select_filter_edge(true);
                } else {
                    self.select_edge(true);
                }
            }
            KeyCode::Enter | KeyCode::Char('l') => {
                if self.filter.is_some() {
                    self.activate_filter();
                } else {
                    self.activate();
                }
            }
            KeyCode::Backspace | KeyCode::Char('\u{7f}') | KeyCode::Char('h') => self.go_up(),
            KeyCode::Char(' ') => self.toggle_pause(),
            KeyCode::Right if key.modifiers.contains(KeyModifiers::SHIFT) => {
                self.shift_held = true;
                self.shift_until = Some(Instant::now() + Duration::from_millis(1200));
                self.seek_by_label(10.0, "Skip 10 seconds right");
            }
            KeyCode::Left if key.modifiers.contains(KeyModifiers::SHIFT) => {
                self.shift_held = true;
                self.shift_until = Some(Instant::now() + Duration::from_millis(1200));
                self.seek_by_label(-10.0, "Skip 10 seconds left");
            }
            KeyCode::Right => {
                if self.filter.is_some() {
                    self.set_status("use backspace to leave a filter level");
                } else {
                    self.navigate_forward();
                }
            }
            KeyCode::Left => {
                if self.filter.is_some() {
                    self.filter_back();
                } else {
                    self.navigate_back();
                }
            }
            KeyCode::Char(']') => self.seek_by(5.0),
            KeyCode::Char('[') => self.seek_by(-5.0),
            KeyCode::Char('n') | KeyCode::Char('.') => self.next_track(false),
            KeyCode::Char('p') | KeyCode::Char(',') => self.previous_track(),
            KeyCode::Char('+') | KeyCode::Char('=') => self.change_volume(0.05),
            KeyCode::Char('-') | KeyCode::Char('_') => self.change_volume(-0.05),
            KeyCode::Insert => self.like_selected(),
            KeyCode::Char('R') => self.unlike_selected(),
            KeyCode::Char('f') | KeyCode::Char('F') => self.open_filter_modal(),
            KeyCode::Char('r') => {
                if self.filter.is_some() {
                    self.refresh_pending = true;
                    self.set_status("refreshing…");
                    self.request_index(true);
                } else {
                    self.reload();
                }
            }
            KeyCode::Char('m') => self.open_menu(),
            KeyCode::Char('t') => self.open_themes(),
            KeyCode::Char('v') => {
                self.visualizer = !self.visualizer;
                self.cfg.ui.visualizer = if self.visualizer {
                    "bars".into()
                } else {
                    "off".into()
                };
                self.config_dirty = true;
                self.set_status(if self.visualizer {
                    "visualizer on"
                } else {
                    "visualizer off"
                });
            }
            KeyCode::Char('P') => self.open_playlists(),
            KeyCode::Char('s') => self.save_current_playlist(),
            KeyCode::Char('S') => {
                self.popup = Some(Popup::SaveAs {
                    input: String::new(),
                })
            }
            KeyCode::Char('?') | KeyCode::F(1) => self.open_fuzzy_search(),
            KeyCode::F(2) => self.open_liked_songs(),
            KeyCode::F(3) => self.open_liked_albums(),
            KeyCode::F(9) => self.toggle_detail_titles(),
            KeyCode::F(10) => self.popup = Some(Popup::Help),
            _ => {}
        }
    }

    fn on_key_release(&mut self, key: KeyEvent) {
        if matches!(
            key.code,
            KeyCode::Modifier(ModifierKeyCode::LeftShift)
                | KeyCode::Modifier(ModifierKeyCode::RightShift)
        ) {
            self.shift_held = false;
            self.shift_until = None;
        }
    }

    fn on_popup_key(&mut self, key: KeyEvent) {
        let popup = match self.popup.take() {
            Some(popup) => popup,
            None => return,
        };
        match popup {
            Popup::Fuzzy { mut query } => match key.code {
                KeyCode::Esc => {
                    self.popup = None;
                }
                KeyCode::Insert => {
                    self.like_fuzzy_result();
                    self.popup = Some(Popup::Fuzzy { query });
                }
                KeyCode::Enter => self.activate_fuzzy(),
                KeyCode::Up => {
                    self.fuzzy_selected = self.fuzzy_selected.saturating_sub(1);
                    self.popup = Some(Popup::Fuzzy { query });
                }
                KeyCode::Down => {
                    if !self.fuzzy_results.is_empty() {
                        self.fuzzy_selected =
                            (self.fuzzy_selected + 1).min(self.fuzzy_results.len() - 1);
                    }
                    self.popup = Some(Popup::Fuzzy { query });
                }
                KeyCode::PageUp => {
                    self.fuzzy_selected = self.fuzzy_selected.saturating_sub(10);
                    self.popup = Some(Popup::Fuzzy { query });
                }
                KeyCode::PageDown => {
                    if !self.fuzzy_results.is_empty() {
                        self.fuzzy_selected = (self.fuzzy_selected + 10)
                            .min(self.fuzzy_results.len() - 1);
                    }
                    self.popup = Some(Popup::Fuzzy { query });
                }
                KeyCode::Char('r') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    if !self.search_loading {
                        let root = self.search_root.clone();
                        let name = self.search_root_name.clone();
                        self.start_search_index(root, name, true);
                    }
                    self.popup = Some(Popup::Fuzzy { query });
                }
                KeyCode::Backspace | KeyCode::Char('\u{7f}') => {
                    query.pop();
                    self.fuzzy_query = query.clone();
                    self.recompute_fuzzy();
                    self.popup = Some(Popup::Fuzzy { query });
                }
                KeyCode::Char(c) if !c.is_control() => {
                    query.push(if key.modifiers.contains(KeyModifiers::SHIFT) {
                        shifted_char(c)
                    } else {
                        c
                    });
                    self.fuzzy_query = query.clone();
                    self.recompute_fuzzy();
                    self.popup = Some(Popup::Fuzzy { query });
                }
                _ => self.popup = Some(Popup::Fuzzy { query }),
            },
            Popup::Filter { mut selected } => match key.code {
                KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('f') => {}
                KeyCode::PageDown => {
                if self.filter.is_some() {
                    self.move_filter(self.page_step);
                } else {
                    self.move_selection(self.page_step);
                }
            }
            KeyCode::PageUp => {
                if self.filter.is_some() {
                    self.move_filter(-self.page_step);
                } else {
                    self.move_selection(-self.page_step);
                }
            }
            KeyCode::Char('j') | KeyCode::Down => {
                    selected = (selected + 1).min(2);
                    self.popup = Some(Popup::Filter { selected });
                }
                KeyCode::Char('k') | KeyCode::Up => {
                    selected = selected.saturating_sub(1);
                    self.popup = Some(Popup::Filter { selected });
                }
                KeyCode::Char('g') => {
                    self.popup = Some(Popup::Filter { selected: 0 });
                }
                KeyCode::Char('G') => {
                    self.popup = Some(Popup::Filter { selected: 2 });
                }
                KeyCode::Char('R') | KeyCode::Char('r') => {
                    if !self.index_loading {
                        self.refresh_pending = true;
                        self.request_index(true);
                    }
                    self.popup = Some(Popup::Filter { selected });
                }
                KeyCode::Enter => {
                    self.apply_filter_mode(FilterMode::from_index(selected));
                }
                _ => self.popup = Some(Popup::Filter { selected }),
            },
            Popup::Menu { mut selected } => match key.code {
                KeyCode::Esc | KeyCode::Char('m') | KeyCode::Char('q') => {}
                KeyCode::PageDown => {
                if self.filter.is_some() {
                    self.move_filter(self.page_step);
                } else {
                    self.move_selection(self.page_step);
                }
            }
            KeyCode::PageUp => {
                if self.filter.is_some() {
                    self.move_filter(-self.page_step);
                } else {
                    self.move_selection(-self.page_step);
                }
            }
            KeyCode::Char('j') | KeyCode::Down => {
                    let count = self.menu_entries().len();
                    if count > 0 {
                        selected = (selected + 1).min(count - 1);
                    }
                    self.popup = Some(Popup::Menu { selected });
                }
                KeyCode::Char('k') | KeyCode::Up => {
                    selected = selected.saturating_sub(1);
                    self.popup = Some(Popup::Menu { selected });
                }
                KeyCode::Char('g') => {
                    self.popup = Some(Popup::Menu { selected: 0 });
                }
                KeyCode::Char('G') => {
                    let selected = self.menu_entries().len().saturating_sub(1);
                    self.popup = Some(Popup::Menu { selected });
                }
                KeyCode::Enter => {
                    let entries = self.menu_entries();
                    if let Some(entry) = entries.get(selected) {
                        if !entry.enabled {
                            let mut message = entry.hint.clone();
                            if entry.action == MenuAction::ToggleRemote {
                                if !self.remote_compat.details.is_empty() {
                                    message = format!(
                                        "Not compatible for remote play: {}",
                                        self.remote_compat.details.join("; ")
                                    );
                                }
                            }
                            self.set_error(message);
                            self.popup = Some(Popup::Menu { selected });
                        } else {
                            match entry.action {
                                MenuAction::ToggleRemote => {
                                    self.popup = None;
                                    self.toggle_remote();
                                }
                                MenuAction::Filter => self.open_filter_modal(),
                                MenuAction::Resources => self.open_resources(),
                                MenuAction::Themes => self.open_themes(),
                                MenuAction::Playlists => self.open_playlists(),
                                MenuAction::RefreshInventory => {
                                    self.popup = None;
                                    self.refresh_inventory();
                                }
                                MenuAction::Help => self.popup = Some(Popup::Help),
                                MenuAction::Quit => self.should_quit = true,
                            }
                        }
                    }
                }
                _ => self.popup = Some(Popup::Menu { selected }),
            },
            Popup::Themes { mut selected } => {
                let count = theme_choices().len();
                match key.code {
                    KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('t') => {}
                    KeyCode::Char('j') | KeyCode::Down => {
                        if count > 0 {
                            selected = (selected + 1).min(count - 1);
                        }
                        self.popup = Some(Popup::Themes { selected });
                    }
                    KeyCode::Char('k') | KeyCode::Up => {
                        selected = selected.saturating_sub(1);
                        self.popup = Some(Popup::Themes { selected });
                    }
                    KeyCode::Char(c @ '1'..='9') => {
                        let index = c as usize - '1' as usize;
                        match theme_choices().get(index) {
                            Some(choice) => {
                                let value = choice.value.clone();
                                self.apply_theme(&value);
                            }
                            None => self.popup = Some(Popup::Themes { selected }),
                        }
                    }
                    KeyCode::Enter => match theme_choices().get(selected) {
                        Some(choice) => {
                            let value = choice.value.clone();
                            self.apply_theme(&value);
                        }
                        None => self.popup = Some(Popup::Themes { selected }),
                    },
                    _ => self.popup = Some(Popup::Themes { selected }),
                }
            }
            Popup::Playlists { mut selected } => match key.code {
                KeyCode::Esc | KeyCode::Char('q') => {}
                KeyCode::PageDown => {
                if self.filter.is_some() {
                    self.move_filter(self.page_step);
                } else {
                    self.move_selection(self.page_step);
                }
            }
            KeyCode::PageUp => {
                if self.filter.is_some() {
                    self.move_filter(-self.page_step);
                } else {
                    self.move_selection(-self.page_step);
                }
            }
            KeyCode::Char('j') | KeyCode::Down => {
                    if !self.playlists.is_empty() {
                        selected = (selected + 1).min(self.playlists.len() - 1);
                    }
                    self.popup = Some(Popup::Playlists { selected });
                }
                KeyCode::Char('k') | KeyCode::Up => {
                    selected = selected.saturating_sub(1);
                    self.popup = Some(Popup::Playlists { selected });
                }
                KeyCode::Enter => {
                    if let Some(name) = self.playlists.get(selected).cloned() {
                        self.load_playlist(&name);
                    }
                }
                _ => self.popup = Some(Popup::Playlists { selected }),
            },
            Popup::Resources { mut selected } => match key.code {
                KeyCode::Esc | KeyCode::Char('q') => {}
                KeyCode::PageDown => {
                if self.filter.is_some() {
                    self.move_filter(self.page_step);
                } else {
                    self.move_selection(self.page_step);
                }
            }
            KeyCode::PageUp => {
                if self.filter.is_some() {
                    self.move_filter(-self.page_step);
                } else {
                    self.move_selection(-self.page_step);
                }
            }
            KeyCode::Char('j') | KeyCode::Down => {
                    if !self.cfg.library.resources.is_empty() {
                        selected = (selected + 1).min(self.cfg.library.resources.len() - 1);
                    }
                    self.popup = Some(Popup::Resources { selected });
                }
                KeyCode::Char('k') | KeyCode::Up => {
                    selected = selected.saturating_sub(1);
                    self.popup = Some(Popup::Resources { selected });
                }
                KeyCode::Char('g') => {
                    self.popup = Some(Popup::Resources { selected: 0 });
                }
                KeyCode::Char('G') => {
                    let selected = self.cfg.library.resources.len().saturating_sub(1);
                    self.popup = Some(Popup::Resources { selected });
                }
                KeyCode::Enter => {
                    if selected < self.cfg.library.resources.len() {
                        self.open_resource(selected);
                    } else {
                        self.popup = Some(Popup::Resources { selected });
                    }
                }
                KeyCode::Char('D') => {
                    if let Some(resource) = self.cfg.library.resources.get(selected).cloned() {
                        self.cfg.library.default = Some(resource.name.clone());
                        self.persist_config();
                        self.set_status(format!("{} is now the default resource", resource.name));
                    }
                    self.popup = Some(Popup::Resources { selected });
                }
                KeyCode::Char('a') => {
                    if self.browser.has_root() {
                        let path = self.browser.cwd.clone();
                        let name = path
                            .rsplit('/')
                            .find(|part| !part.is_empty())
                            .unwrap_or("music")
                            .to_string();
                        self.popup = Some(Popup::AddResource {
                            name,
                            path,
                            field: AddField::Name,
                        });
                    } else {
                        self.set_status("nothing to add yet — press n to enter a path");
                        self.popup = Some(Popup::Resources { selected });
                    }
                }
                KeyCode::Char('n') => {
                    self.popup = Some(Popup::AddResource {
                        name: String::new(),
                        path: String::new(),
                        field: AddField::Name,
                    });
                }
                KeyCode::Char('d') | KeyCode::Char('x') => {
                    if selected < self.cfg.library.resources.len() {
                        self.remove_resource(selected);
                    }
                    let selected =
                        selected.min(self.cfg.library.resources.len().saturating_sub(1));
                    self.popup = Some(Popup::Resources { selected });
                }
                _ => self.popup = Some(Popup::Resources { selected }),
            },
            Popup::AddResource {
                mut name,
                mut path,
                mut field,
            } => match key.code {
                KeyCode::Esc => {}
                KeyCode::Tab => {
                    match field {
                        AddField::Name => {
                            field = AddField::Path;
                            self.popup = Some(Popup::AddResource { name, path, field });
                        }
                        AddField::Path => {
                            self.popup = Some(Popup::AddResource { name, path, field });
                            self.tab_complete_path();
                        }
                    }
                }
                KeyCode::BackTab => {
                    field = AddField::Name;
                    self.popup = Some(Popup::AddResource { name, path, field });
                }
                KeyCode::Enter => {
                    let trimmed_name = name.trim().to_string();
                    let trimmed_path = path.trim().to_string();
                    if trimmed_name.is_empty() {
                        field = AddField::Name;
                        self.popup = Some(Popup::AddResource { name, path, field });
                    } else if trimmed_path.is_empty() {
                        field = AddField::Path;
                        self.popup = Some(Popup::AddResource { name, path, field });
                    } else if !self.add_resource(&trimmed_name, &trimmed_path) {
                        self.popup = Some(Popup::AddResource { name, path, field });
                    }
                }
                KeyCode::Backspace | KeyCode::Char('\u{7f}') => {
                    match field {
                        AddField::Name => {
                            name.pop();
                        }
                        AddField::Path => {
                            path.pop();
                        }
                    }
                    self.popup = Some(Popup::AddResource { name, path, field });
                }
                KeyCode::Char(c) if !c.is_control() => {
                    let c = if key.modifiers.contains(KeyModifiers::SHIFT) {
                        shifted_char(c)
                    } else {
                        c
                    };
                    match field {
                        AddField::Name => name.push(c),
                        AddField::Path => path.push(c),
                    }
                    self.popup = Some(Popup::AddResource { name, path, field });
                }
                _ => self.popup = Some(Popup::AddResource { name, path, field }),
            },
            Popup::SaveAs { mut input } => match key.code {
                KeyCode::Esc => {}
                KeyCode::Enter => {
                    let name = input.trim().to_string();
                    if name.is_empty() {
                        self.popup = Some(Popup::SaveAs { input });
                    } else {
                        self.save_playlist(&name);
                    }
                }
                KeyCode::Backspace | KeyCode::Char('\u{7f}') => {
                    input.pop();
                    self.popup = Some(Popup::SaveAs { input });
                }
                KeyCode::Char(c) if !c.is_control() => {
                    input.push(if key.modifiers.contains(KeyModifiers::SHIFT) {
                        shifted_char(c)
                    } else {
                        c
                    });
                    self.popup = Some(Popup::SaveAs { input });
                }
                _ => self.popup = Some(Popup::SaveAs { input }),
            },
            Popup::Help => {
                if !matches!(key.code, KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('?')) {
                    self.popup = Some(Popup::Help);
                }
            }
        }
    }

    fn move_selection(&mut self, delta: isize) {
        if !self.browser.entries.is_empty() {
            let max = self.browser.entries.len() as isize - 1;
            self.browser.selected =
                (self.browser.selected as isize + delta).clamp(0, max) as usize;
        }
    }

    fn select_edge(&mut self, end: bool) {
        if !self.browser.entries.is_empty() {
            self.browser.selected = if end {
                self.browser.entries.len() - 1
            } else {
                0
            };
        }
    }

    fn activate(&mut self) {
        let entry = match self.browser.entries.get(self.browser.selected) {
            Some(entry) => entry.clone(),
            None => return,
        };
        if entry.name == ".." {
            self.navigate_back();
            return;
        }
        if self.browser.cwd == HOME_URI {
            if entry.path == LIKED_SONGS_URI {
                self.navigate_virtual(LIKED_SONGS_URI, "Liked songs");
            } else if entry.path == LIKED_ALBUMS_URI {
                self.navigate_virtual(LIKED_ALBUMS_URI, "Liked albums");
            } else if let Some(name) = entry.path.strip_prefix(RESOURCE_URI) {
                if let Some(index) = self
                    .cfg
                    .library
                    .resources
                    .iter()
                    .position(|resource| resource.name == name)
                {
                    self.push_history();
                    self.open_resource(index);
                }
            }
            return;
        }
        if self.browser.cwd == LIKED_ALBUMS_URI {
            if entry.is_dir {
                self.open_album_folder(&entry.path);
            }
            return;
        }
        if self.browser.cwd == LIKED_SONGS_URI || self.browser.cwd == PLAYLIST_URI {
            if !entry.is_dir {
                self.play_from_browser(&entry.path);
            }
            return;
        }
        if entry.is_dir {
            self.push_history();
            self.enter_dir(entry.path);
        } else {
            self.play_from_browser(&entry.path);
        }
    }

    fn go_up(&mut self) {
        self.navigate_back();
    }

    fn play_from_browser(&mut self, path: &str) {
        let files: Vec<Entry> = self
            .browser
            .entries
            .iter()
            .filter(|entry| !entry.is_dir && playlist::is_audio(&entry.path))
            .cloned()
            .collect();
        let start = files
            .iter()
            .position(|entry| entry.path == path)
            .unwrap_or(0);
        self.queue = files
            .into_iter()
            .map(|entry| Track::new(entry.path))
            .collect();
        self.loaded_playlist = if self.browser.cwd == PLAYLIST_URI {
            self.playlist_view.as_ref().map(|view| view.name.clone())
        } else {
            None
        };
        self.current = None;
        self.play_index(start, 0.0);
    }

    fn play_index(&mut self, index: usize, seek: f64) {
        let track = match self.queue.get(index) {
            Some(track) => track.clone(),
            None => return,
        };
        self.current = Some(index);
        self.status = None;
        self.spectrum.reset();
        self.remote_levels = Bands::default();
        self.remote_peaks = Bands::default();
        if !self.durations.contains_key(&self.duration_key(&track.path)) {
            self.request_durations(vec![track.path.clone()]);
        }

        match &self.output {
            Some(output) => {
                output.set_volume(self.volume);
                if let Err(err) = output.load(&self.transport, &track.path, seek) {
                    self.set_error(format!("{err:#}"));
                }
            }
            None => self.set_error("no audio output device is available"),
        }
        self.follow_playing_track();
    }

    fn follow_playing_track(&mut self) {
        let path = match self.current_track() {
            Some(track) => track.path.clone(),
            None => return,
        };
        if let Some(filter) = &mut self.filter {
            if matches!(filter.level, FilterLevel::Tracks { .. }) {
                if let Some(index) = filter
                    .songs
                    .iter()
                    .position(|track| track.path == path)
                {
                    filter.selected = index;
                }
            }
            return;
        }
        if let Some(index) = self
            .browser
            .entries
            .iter()
            .position(|entry| !entry.is_dir && entry.path == path)
        {
            self.browser.selected = index;
        }
    }

    fn next_track(&mut self, automatic: bool) {
        if self.queue.is_empty() {
            return;
        }
        let index = match self.current {
            Some(index) if index + 1 < self.queue.len() => index + 1,
            _ => {
                if automatic {
                    self.set_status("end of queue");
                    return;
                }
                0
            }
        };
        self.play_index(index, 0.0);
    }

    fn previous_track(&mut self) {
        if self.queue.is_empty() {
            return;
        }
        let position = self
            .output
            .as_ref()
            .map(|output| output.position_secs())
            .unwrap_or(0.0);
        let index = match self.current {
            Some(index) if position > 3.0 || index == 0 => index,
            Some(index) => index - 1,
            None => 0,
        };
        self.play_index(index, 0.0);
    }

    fn toggle_pause(&mut self) {
        if let Some(output) = &self.output {
            output.toggle_pause();
            let paused = output.is_paused();
            self.set_status(if paused { "paused" } else { "playing" });
        } else {
            self.set_error("no audio output device is available");
        }
    }

    fn seek_by(&mut self, delta: f64) {
        self.seek_by_label(delta, "seek");
    }

    fn seek_by_label(&mut self, delta: f64, label: &str) {
        if self.current.is_none() {
            return;
        }
        let current = self
            .output
            .as_ref()
            .map(|output| output.position_secs())
            .unwrap_or(0.0);
        let mut target = (current + delta).max(0.0);
        if let Some(duration) = self.duration() {
            target = target.min((duration - 0.5).max(0.0));
        }
        if let Some(index) = self.current {
            self.play_index(index, target);
            self.set_status(format!("{label} — {}", format_time(target)));
        }
    }

    fn change_volume(&mut self, delta: f32) {
        self.volume = (self.volume + delta).clamp(0.0, 1.5);
        if let Some(output) = &self.output {
            output.set_volume(self.volume);
        }
        self.cfg.playback.volume = self.volume;
        self.config_dirty = true;
        self.set_status(format!("volume {:.0}%", self.volume * 100.0));
    }

    fn search_target(&self) -> Option<(String, String)> {
        if self.browser.has_root() {
            return Some((self.browser.root.clone(), self.browser.root_name.clone()));
        }
        let index = self.cfg.library.default_index()?;
        let resource = self.cfg.library.resources.get(index)?;
        Some((
            self.transport.expand(&resource.path),
            resource.name.clone(),
        ))
    }

    fn toggle_detail_titles(&mut self) {
        self.detail_titles = !self.detail_titles;
        if self.detail_titles {
            self.set_status("showing detail titles");
        } else {
            self.set_status("showing clean titles");
        }
    }

    fn title(&self, value: &str) -> String {
        if self.detail_titles {
            display_title(value)
        } else {
            clean_title(value)
        }
    }

    fn rel_title(&self, value: &str) -> String {
        if self.detail_titles {
            return value.to_string();
        }
        value
            .split('/')
            .map(clean_title)
            .collect::<Vec<_>>()
            .join("/")
    }

    fn open_liked_songs(&mut self) {
        if self.browser.cwd == LIKED_SONGS_URI {
            return;
        }
        self.navigate_virtual(LIKED_SONGS_URI, "Liked songs");
    }

    fn open_liked_albums(&mut self) {
        if self.browser.cwd == LIKED_ALBUMS_URI {
            return;
        }
        self.navigate_virtual(LIKED_ALBUMS_URI, "Liked albums");
    }

    fn open_fuzzy_search(&mut self) {
        if self.popup.is_some() {
            return;
        }
        let (root, name) = match self.search_target() {
            Some(target) => target,
            None => {
                self.set_error("add a library resource before searching");
                return;
            }
        };

        let mut revalidate = false;
        if !self
            .search_index
            .as_ref()
            .map(|index| index.root == root)
            .unwrap_or(false)
        {
            if let Some(index) = search::load_cache(&self.transport.label, &root) {
                self.search_root = root.clone();
                self.search_root_name = name.clone();
                self.search_index = Some(index);
                revalidate = true;
            } else {
                self.start_search_index(root.clone(), name.clone(), false);
            }
        }
        if revalidate {
            // Show cached results immediately, then silently walk the tree so
            // albums added since the last scan appear without a manual rescan.
            self.revalidate_search_index(root, name);
        }

        self.fuzzy_query.clear();
        self.fuzzy_selected = 0;
        self.recompute_fuzzy();
        self.popup = Some(Popup::Fuzzy {
            query: String::new(),
        });
    }

    fn start_search_index(&mut self, root: String, name: String, force: bool) {
        if self.search_loading {
            return;
        }
        if force {
            self.search_index = None;
            self.fuzzy_results.clear();
        }
        self.spawn_search_scan(root, name, !force);
    }

    /// Refresh a cached index in the background while keeping its results
    /// visible, so new folders show up without an explicit Ctrl+R.
    fn revalidate_search_index(&mut self, root: String, name: String) {
        if self.search_loading {
            return;
        }
        self.spawn_search_scan(root, name, false);
    }

    fn spawn_search_scan(&mut self, root: String, name: String, use_cache: bool) {
        self.search_root = root.clone();
        self.search_root_name = name;
        self.search_loading = true;
        self.search_progress = 0;

        let tx = self.search_tx.clone();
        let progress_tx = self.search_progress_tx.clone();
        let transport = self.transport.clone();
        let label = self.transport.label.clone();
        thread::spawn(move || {
            if use_cache {
                if let Some(index) = search::load_cache(&label, &root) {
                    let _ = tx.send((root, Ok(index)));
                    return;
                }
            }
            let tree = match transport.walk_tree_with_progress(&root, |count| {
                let _ = progress_tx.send(count);
            }) {
                Ok(tree) => tree,
                Err(err) => {
                    let _ = tx.send((root, Err(format!("{err:#}"))));
                    return;
                }
            };
            let index = SearchIndex::build(&root, tree);
            search::save_cache(&label, &index);
            let _ = tx.send((root, Ok(index)));
        });
    }

    fn recompute_fuzzy(&mut self) {
        self.fuzzy_selected = 0;
        self.fuzzy_results = match &self.search_index {
            Some(index) => search::search(index, &self.fuzzy_query, 250),
            None => Vec::new(),
        };
    }

    fn like_fuzzy_result(&mut self) {
        let (entry, root) = match (&self.search_index, self.fuzzy_results.get(self.fuzzy_selected))
        {
            (Some(index), Some(position)) => match index.entries.get(*position) {
                Some(entry) => (entry.clone(), index.root.clone()),
                None => return,
            },
            _ => return,
        };
        if entry.is_dir {
            let artist = std::path::Path::new(&entry.path)
                .parent()
                .map(|parent| {
                    if parent.to_string_lossy() == root {
                        String::new()
                    } else {
                        parent
                            .file_name()
                            .map(|name| display_title(&name.to_string_lossy()))
                            .unwrap_or_default()
                    }
                })
                .unwrap_or_default();
            let name = display_title(&entry.name);
            if self.likes.add_album(crate::likes::LikedAlbum {
                path: entry.path,
                name: name.clone(),
                artist,
            }) {
                self.persist_likes();
                self.set_status(format!("liked album {name}"));
            } else {
                self.set_status(format!("already liked: {name}"));
            }
        } else {
            let (artist, album) = library::derive_artist_album(&root, &entry.path);
            let title = playlist::title_for(&entry.path);
            if self.likes.add_song(crate::likes::LikedSong {
                path: entry.path,
                title: title.clone(),
                artist,
                album,
            }) {
                self.persist_likes();
                self.set_status(format!("liked {title}"));
            } else {
                self.set_status(format!("already liked: {title}"));
            }
        }
    }

    fn activate_fuzzy(&mut self) {
        let entry = match (&self.search_index, self.fuzzy_results.get(self.fuzzy_selected)) {
            (Some(index), Some(position)) => match index.entries.get(*position) {
                Some(entry) => entry.clone(),
                None => return,
            },
            _ => return,
        };
        self.popup = None;
        self.fuzzy_results.clear();
        if entry.is_dir {
            self.open_album_folder(&entry.path);
        } else {
            let parent = std::path::Path::new(&entry.path)
                .parent()
                .map(|parent| parent.to_string_lossy().to_string())
                .unwrap_or_else(|| entry.path.clone());
            self.pending_play = Some(entry.path.clone());
            self.open_album_folder(&parent);
        }
    }

    fn open_playlists(&mut self) {
        match self.transport.list_playlists() {
            Ok(playlists) => {
                self.playlists = playlists;
                self.popup = Some(Popup::Playlists { selected: 0 });
            }
            Err(err) => self.set_error(format!("{err:#}")),
        }
    }

    fn open_resources(&mut self) {
        self.popup = Some(Popup::Resources { selected: 0 });
    }

    fn open_menu(&mut self) {
        self.popup = Some(Popup::Menu { selected: 0 });
    }

    fn open_themes(&mut self) {
        let choices = theme_choices();
        let selected = choices
            .iter()
            .position(|choice| same_theme(&choice.value, &self.cfg.ui.theme))
            .unwrap_or(0);
        self.popup = Some(Popup::Themes { selected });
    }

    fn apply_theme(&mut self, value: &str) {
        self.cfg.ui.theme = value.to_string();
        self.theme = Theme::load(value);
        self.config_dirty = true;
        self.popup = None;
        self.set_status(format!("theme: {}", self.theme.name));
    }

    fn open_filter_modal(&mut self) {
        if !self.browser.has_root() {
            self.set_error("add a resource before filtering");
            return;
        }
        let selected = self
            .filter
            .as_ref()
            .map(|filter| filter.mode.index())
            .unwrap_or(0);
        self.popup = Some(Popup::Filter { selected });
    }

    fn apply_filter_mode(&mut self, mode: FilterMode) {
        let root = self.browser.root.clone();
        if root.is_empty() {
            self.set_error("open a library before filtering");
            return;
        }
        self.popup = None;
        if self.index_root != root {
            self.library_index = None;
        }
        self.index_root = root;
        if self.filter.is_none() {
            self.filter_return = Some(self.snapshot_nav());
        }
        let level = if mode == FilterMode::Artist {
            FilterLevel::Artists
        } else {
            FilterLevel::Albums {
                artist: String::new(),
            }
        };
        self.filter = Some(FilterView {
            mode,
            level,
            rows: Vec::new(),
            selected: 0,
            songs: Vec::new(),
            stack: Vec::new(),
        });
        if self.library_index.is_some() {
            self.rebuild_filter();
        } else {
            self.request_index(false);
        }
    }

    fn request_index(&mut self, refresh: bool) {
        if self.index_loading {
            return;
        }
        let root = self.browser.root.clone();
        if root.is_empty() {
            return;
        }
        self.index_loading = true;
        self.index_progress = 0;
        self.index_root = root.clone();
        self.set_status(if refresh {
            "rescanning library…"
        } else {
            "indexing library…"
        });
        let tx = self.index_tx.clone();
        let progress_tx = self.index_progress_tx.clone();
        let transport = self.transport.clone();
        let label = self.transport.label.clone();
        thread::spawn(move || {
            let walk = |transport: &Transport, root: &str| {
                transport.walk_files_with_progress(root, |count| {
                    let _ = progress_tx.send(count);
                })
            };
            let (files, cached) = if !refresh {
                match library::load_cache(&label, &root) {
                    Some(files) => (files, true),
                    None => match walk(&transport, &root) {
                        Ok(files) => (files, false),
                        Err(err) => {
                            let _ = tx.send(Err(format!("{err:#}")));
                            return;
                        }
                    },
                }
            } else {
                match walk(&transport, &root) {
                    Ok(files) => (files, false),
                    Err(err) => {
                        let _ = tx.send(Err(format!("{err:#}")));
                        return;
                    }
                }
            };
            if !cached {
                library::save_cache(&label, &root, &files);
            }
            let index = LibraryIndex::build(&root, files);
            let _ = tx.send(Ok((root, cached, index)));
        });
    }

    fn rebuild_filter(&mut self) {
        let (mode, level) = match &self.filter {
            Some(filter) => (filter.mode, filter.level.clone()),
            None => return,
        };
        let index = match &self.library_index {
            Some(index) => index,
            None => return,
        };

        let mut rows: Vec<FilterRow> = Vec::new();
        let mut songs: Vec<Track> = Vec::new();

        match &level {
            FilterLevel::Artists => {
                let mut artists: BTreeMap<String, f64> = BTreeMap::new();
                for track in &index.tracks {
                    let newest = artists.entry(track.artist.clone()).or_insert(0.0);
                    if track.mtime > *newest {
                        *newest = track.mtime;
                    }
                }
                for (artist, _) in artists {
                    rows.push(FilterRow {
                        label: artist.clone(),
                        artist,
                        album: None,
                        path: None,
                    });
                }
            }
            FilterLevel::Albums { artist } => {
                let mut albums: BTreeMap<(String, String), (f64, String)> = BTreeMap::new();
                for track in &index.tracks {
                    if mode == FilterMode::Artist && !artist.is_empty() && track.artist != *artist
                    {
                        continue;
                    }
                    let key = (track.artist.clone(), track.album.clone());
                    let entry = albums
                        .entry(key)
                        .or_insert_with(|| (0.0, library::album_dir(&track.path)));
                    if track.mtime > entry.0 {
                        entry.0 = track.mtime;
                    }
                }
                let mut list: Vec<((String, String), (f64, String))> =
                    albums.into_iter().collect();
                if mode == FilterMode::LastAdded {
                    list.sort_by(|a, b| {
                        b.1 .0
                            .partial_cmp(&a.1 .0)
                            .unwrap_or(std::cmp::Ordering::Equal)
                    });
                } else {
                    list.sort_by(|a, b| {
                        a.0 .1
                            .to_lowercase()
                            .cmp(&b.0 .1.to_lowercase())
                            .then_with(|| a.0 .0.to_lowercase().cmp(&b.0 .0.to_lowercase()))
                    });
                }
                for ((artist, album), (_, path)) in list {
                    let label = if mode == FilterMode::Artist && !level_artist(&level).is_empty() {
                        album.clone()
                    } else {
                        format!("{album} · {artist}")
                    };
                    rows.push(FilterRow {
                        label,
                        artist,
                        album: Some(album),
                        path: Some(path),
                    });
                }
            }
            FilterLevel::Tracks {
                artist, album, ..
            } => {
                let mut tracks: Vec<&crate::library::IndexedTrack> = index
                    .tracks
                    .iter()
                    .filter(|track| {
                        track.artist == *artist
                            && album
                                .as_ref()
                                .map(|album| &track.album == album)
                                .unwrap_or(true)
                    })
                    .collect();
                tracks.sort_by(|a, b| natural_cmp(&a.title, &b.title));
                songs = tracks
                    .into_iter()
                    .map(|track| Track {
                        path: track.path.clone(),
                        title: track.title.clone(),
                    })
                    .collect();
            }
        }

        let mut paths = Vec::new();
        if let Some(filter) = &mut self.filter {
            filter.rows = rows;
            filter.songs = songs;
            let length = if matches!(filter.level, FilterLevel::Tracks { .. }) {
                filter.songs.len()
            } else {
                filter.rows.len()
            };
            filter.selected = filter.selected.min(length.saturating_sub(1));
            paths = filter
                .songs
                .iter()
                .map(|track| track.path.clone())
                .collect();
        }
        self.request_durations(paths);
    }

    fn filter_enter(&mut self) {
        let (level, selected) = match &self.filter {
            Some(filter) => (filter.level.clone(), filter.selected),
            None => return,
        };
        if !matches!(level, FilterLevel::Tracks { .. }) {
            }
        match level.clone() {
            FilterLevel::Tracks { .. } => self.play_filter_song(),
            FilterLevel::Artists => {
                let row = match self.filter.as_ref().and_then(|f| f.rows.get(selected)) {
                    Some(row) => row.clone(),
                    None => return,
                };
                if let Some(filter) = &mut self.filter {
                    filter.stack.push(FilterSnapshot {
                        level,
                        selected,
                    });
                    filter.level = FilterLevel::Albums {
                        artist: row.artist,
                    };
                    filter.selected = 0;
                    filter.songs.clear();
                }
                self.rebuild_filter();
            }
            FilterLevel::Albums { .. } => {
                let row = match self.filter.as_ref().and_then(|f| f.rows.get(selected)) {
                    Some(row) => row.clone(),
                    None => return,
                };
                if let Some(filter) = &mut self.filter {
                    filter.stack.push(FilterSnapshot {
                        level,
                        selected,
                    });
                    filter.level = FilterLevel::Tracks {
                        artist: row.artist,
                        album: row.album.clone(),
                        label: row.label,
                    };
                    filter.selected = 0;
                    filter.rows.clear();
                }
                self.rebuild_filter();
            }
        }
    }

    fn filter_back(&mut self) {
        let snapshot = self.filter.as_mut().and_then(|filter| filter.stack.pop());
        match snapshot {
            Some(snapshot) => {
                if let Some(filter) = &mut self.filter {
                    filter.level = snapshot.level;
                    filter.selected = snapshot.selected;
                    filter.songs.clear();
                }
                self.rebuild_filter();
            }
            None => self.exit_filter(),
        }
    }

    fn move_filter(&mut self, delta: isize) {
        if let Some(filter) = &mut self.filter {
            let length = if matches!(filter.level, FilterLevel::Tracks { .. }) {
                filter.songs.len()
            } else {
                filter.rows.len()
            };
            if length > 0 {
                filter.selected =
                    (filter.selected as isize + delta).clamp(0, length as isize - 1) as usize;
            }
        }
    }

    fn select_filter_edge(&mut self, end: bool) {
        if let Some(filter) = &mut self.filter {
            let length = if matches!(filter.level, FilterLevel::Tracks { .. }) {
                filter.songs.len()
            } else {
                filter.rows.len()
            };
            if length > 0 {
                filter.selected = if end { length - 1 } else { 0 };
            }
        }
    }

    fn activate_filter(&mut self) {
        self.filter_enter();
    }

    fn play_filter_song(&mut self) {
        let (songs, selected) = match &self.filter {
            Some(filter) if matches!(filter.level, FilterLevel::Tracks { .. }) && !filter.songs.is_empty() => (
                filter.songs.clone(),
                filter.selected.min(filter.songs.len() - 1),
            ),
            _ => return,
        };
        self.queue = songs;
        self.loaded_playlist = None;
        self.current = None;
        self.play_index(selected, 0.0);
    }

    fn exit_filter(&mut self) {
        self.filter = None;
        let previous = self.filter_return.take();
        match previous {
            Some(nav) => self.restore_nav(nav),
            None => self.set_status("browser"),
        }
    }

    fn filter_title(&self) -> String {
        let filter = match &self.filter {
            Some(filter) => filter,
            None => return String::new(),
        };
        match &filter.level {
            FilterLevel::Artists => format!(" filter · {} · artists ", filter.mode.label()),
            FilterLevel::Albums { artist } => {
                if filter.mode == FilterMode::Artist && !artist.is_empty() {
                    format!(" filter · {artist} ")
                } else {
                    format!(" filter · {} ", filter.mode.label())
                }
            }
            FilterLevel::Tracks { label, .. } => format!(" filter · {label} "),
        }
    }

    fn menu_entries(&self) -> Vec<MenuEntry> {
        let mut entries = Vec::new();
        if self.transport.is_remote() {
            let remote_active = self
                .output
                .as_ref()
                .map(|output| output.is_remote())
                .unwrap_or(false);
            if remote_active {
                entries.push(MenuEntry {
                    label: "Play on this machine".into(),
                    hint: "switch output back to the local device".into(),
                    enabled: true,
                    action: MenuAction::ToggleRemote,
                });
            } else {
                let (enabled, hint) = if self.remote_checking {
                    (false, "checking remote audio…".to_string())
                } else {
                    match self.remote_compat.state {
                        CompatState::Compatible => (
                            true,
                            format!("play on {}'s speakers", self.transport.label),
                        ),
                        CompatState::Incompatible => {
                            (false, "Not compatible for remote play".to_string())
                        }
                        CompatState::Unknown => {
                            (true, "check and play on the server".to_string())
                        }
                    }
                };
                entries.push(MenuEntry {
                    label: "Remote play".into(),
                    hint,
                    enabled,
                    action: MenuAction::ToggleRemote,
                });
            }
        }
        entries.push(MenuEntry {
            label: "Filter library".into(),
            hint: "order by last added, album or artist".into(),
            enabled: true,
            action: MenuAction::Filter,
        });
        entries.push(MenuEntry {
            label: "Resources".into(),
            hint: "add, open or remove music folders".into(),
            enabled: true,
            action: MenuAction::Resources,
        });
        entries.push(MenuEntry {
            label: "Theme".into(),
            hint: "system, greyscale, terminal green or custom".into(),
            enabled: true,
            action: MenuAction::Themes,
        });
        entries.push(MenuEntry {
            label: "Playlists".into(),
            hint: "load a playlist from the server".into(),
            enabled: true,
            action: MenuAction::Playlists,
        });
        entries.push(MenuEntry {
            label: "Refresh inventory".into(),
            hint: "clear folder cache · rebuild index".into(),
            enabled: true,
            action: MenuAction::RefreshInventory,
        });
        entries.push(MenuEntry {
            label: "Help".into(),
            hint: "keys and concepts".into(),
            enabled: true,
            action: MenuAction::Help,
        });
        entries.push(MenuEntry {
            label: "Quit".into(),
            hint: "stop playback and exit".into(),
            enabled: true,
            action: MenuAction::Quit,
        });
        entries
    }

    fn toggle_remote(&mut self) {
        let remote_active = self
            .output
            .as_ref()
            .map(|output| output.is_remote())
            .unwrap_or(false);
        if remote_active {
            self.switch_to_local();
        } else {
            self.start_remote_activation();
        }
    }

    fn start_remote_activation(&mut self) {
        if self.remote_checking {
            return;
        }
        self.remote_checking = true;
        self.pending_switch = Some(self.current);
        let tx = self.remote_tx.clone();
        let transport = self.transport.clone();
        let label = self.transport.label.clone();
        self.set_status(format!("checking remote playback on {label}…"));
        thread::spawn(move || {
            let result = remote::activate(&transport).map_err(|err| format!("{err:#}"));
            let _ = tx.send(result);
        });
    }

    fn switch_to_local(&mut self) {
        let index = self.current;
        let position = self
            .output
            .as_ref()
            .map(|output| output.position_secs())
            .unwrap_or(0.0);
        match Player::new(self.volume) {
            Ok(player) => {
                self.output = Some(Output::Local(player));
                self.remote_levels = Bands::default();
                self.remote_peaks = Bands::default();
                if let Some(index) = index {
                    if index < self.queue.len() {
                        self.play_index(index, position);
                    }
                }
                self.set_status("playing locally");
            }
            Err(err) => self.set_error(format!("local audio unavailable: {err:#}")),
        }
    }

    fn add_resource(&mut self, raw_name: &str, raw_path: &str) -> bool {        let name = raw_name.trim();
        if name.is_empty() {
            self.set_error("resource needs a name");
            return false;
        }
        if name.chars().count() > 60 || name.chars().any(|c| c.is_control()) {
            self.set_error("resource name must be 1–60 printable characters");
            return false;
        }
        if self
            .cfg
            .library
            .resources
            .iter()
            .any(|resource| resource.name.eq_ignore_ascii_case(name))
        {
            self.set_error(format!("a resource named {name:?} already exists"));
            return false;
        }

        let path = config::normalize_path(&self.transport.expand(raw_path));
        if path.is_empty() {
            self.set_error("resource path is empty");
            return false;
        }
        match self.transport.path_kind(&path) {
            Ok(PathKind::Dir) => {}
            Ok(PathKind::File) => {
                self.set_error(format!("not a directory: {path}"));
                return false;
            }
            Ok(PathKind::Missing) => {
                let hint = self
                    .closest_existing_dir(&path)
                    .map(|existing| format!(" — closest existing folder: {existing}"))
                    .unwrap_or_default();
                let local_tip = if self.transport.is_remote() {
                    ""
                } else {
                    " (if the folder is on a remote host, start musshic with --host NAME)"
                };
                self.set_error(format!(
                    "not found on {}: {path}{hint}{local_tip}",
                    self.transport.label
                ));
                return false;
            }
            Err(err) => {
                self.set_error(format!("{err:#}"));
                return false;
            }
        }

        let transport = self.transport.clone();
        let duplicate_path = self.cfg.library.resources.iter().any(|resource| {
            config::normalize_path(&transport.expand(&resource.path)) == path
        });
        if duplicate_path {
            self.set_error(format!("that folder is already a resource: {path}"));
            return false;
        }

        self.cfg.library.resources.push(ResourceConfig {
            name: name.to_string(),
            path: path.clone(),
        });
        self.cfg.library.default = Some(name.to_string());
        self.cfg.library.repair_default();
        self.persist_config();

        let index = self.cfg.library.resources.len() - 1;
        self.push_history();
        self.open_resource(index);
        self.set_status(format!("added {name} · {path}"));
        true
    }

    /// Tab completion for the resource path field. Completes directories only,
    /// since a resource must be a directory. The result is always absolute.
    fn tab_complete_path(&mut self) {
        let (name, path) = match &self.popup {
            Some(Popup::AddResource { name, path, .. }) => (name.clone(), path.clone()),
            _ => return,
        };
        let (completion, message) = self.path_completion(&path);
        let new_path = completion.unwrap_or(path);
        self.popup = Some(Popup::AddResource {
            name,
            path: new_path,
            field: AddField::Path,
        });
        if let Some(message) = message {
            self.set_status(message);
        }
    }

    fn path_completion(&self, input: &str) -> (Option<String>, Option<String>) {
        let expanded = self.transport.expand(input);
        let (dir, prefix) = split_path(&expanded);
        let entries = match self.transport.list_dir(&dir) {
            Ok(entries) => entries,
            Err(err) => return (None, Some(format!("completion failed: {err:#}"))),
        };

        let prefix_lower = prefix.to_lowercase();
        let mut names: Vec<String> = entries
            .into_iter()
            .filter(|entry| entry.is_dir && entry.name.to_lowercase().starts_with(&prefix_lower))
            .map(|entry| entry.name)
            .collect();
        names.sort();
        names.dedup();

        if names.is_empty() {
            return (None, Some("no matching folders".into()));
        }
        if names.len() == 1 {
            let completed = join_path(&dir, &names[0]);
            return (Some(format!("{completed}/")), None);
        }

        let common = longest_common_prefix(&names);
        let preview: Vec<String> = names.iter().take(6).cloned().collect();
        let mut message = format!("{} matches: {}", names.len(), preview.join(", "));
        if names.len() > preview.len() {
            message.push_str(&format!(", +{} more", names.len() - preview.len()));
        }

        if common.chars().count() > prefix.chars().count() {
            (Some(format!("{}/", join_path(&dir, &common))), Some(message))
        } else {
            (None, Some(message))
        }
    }

    fn closest_existing_dir(&self, path: &str) -> Option<String> {        let mut current = config::normalize_path(path);
        for _ in 0..64 {
            if matches!(self.transport.path_kind(&current), Ok(PathKind::Dir)) {
                return Some(current);
            }
            let parent = parent_path(&current);
            if parent == current {
                return None;
            }
            current = parent;
        }
        None
    }

    fn remove_resource(&mut self, index: usize) {
        if index >= self.cfg.library.resources.len() {
            return;
        }
        let removed = self.cfg.library.resources.remove(index);
        self.cfg.library.repair_default();
        self.persist_config();

        if self.browser.has_root() && self.browser.root_name == removed.name {
            self.go_home();
        } else if self.browser.cwd == HOME_URI {
            self.load_virtual_list();
        }
        self.set_status(format!("removed resource {}", removed.name));
    }

    fn persist_config(&mut self) {
        let result = self
            .cfg
            .to_toml()
            .and_then(|text| self.transport.write_config(&text));
        match result {
            Ok(()) => self.config_dirty = false,
            Err(err) => self.set_error(format!("could not save config: {err:#}")),
        }
    }

    fn load_playlist(&mut self, name: &str) {
        match self.transport.read_playlist(name) {
            Ok(text) => {
                let tracks: Vec<Track> = playlist::parse(&text)
                    .into_iter()
                    .map(|path| Track::new(self.transport.expand(&path)))
                    .collect();
                let count = tracks.len();
                self.playlist_view = Some(PlaylistView {
                    name: name.to_string(),
                    tracks: tracks.clone(),
                });
                self.push_history();
                self.filter = None;
                self.filter_return = None;
                self.browser.cwd = PLAYLIST_URI.into();
                self.browser.root.clear();
                self.browser.root_name = format!("Playlist · {name}");
                self.pending_select = None;
                self.browser.loading = false;
                self.load_virtual_list();
                self.queue = tracks.clone();
                self.current = None;
                self.loaded_playlist = Some(name.to_string());
                if count == 0 {
                    self.set_status(format!("playlist {name} is empty"));
                } else {
                    self.play_index(0, 0.0);
                    self.set_status(format!("loaded {name} ({count} tracks)"));
                }
            }
            Err(err) => self.set_error(format!("{err:#}")),
        }
    }

    fn visible_track_paths(&self) -> Vec<String> {
        if let Some(filter) = &self.filter {
            if matches!(filter.level, FilterLevel::Tracks { .. }) {
                return filter
                    .songs
                    .iter()
                    .map(|track| track.path.clone())
                    .collect();
            }
            return Vec::new();
        }
        match self.browser.cwd.as_str() {
            HOME_URI | LIKED_ALBUMS_URI => Vec::new(),
            LIKED_SONGS_URI => self
                .likes
                .songs
                .iter()
                .map(|song| song.path.clone())
                .collect(),
            PLAYLIST_URI => self
                .playlist_view
                .as_ref()
                .map(|view| {
                    view.tracks
                        .iter()
                        .map(|track| track.path.clone())
                        .collect()
                })
                .unwrap_or_default(),
            _ => self
                .browser
                .entries
                .iter()
                .filter(|entry| !entry.is_dir && playlist::is_audio(&entry.path))
                .map(|entry| entry.path.clone())
                .collect(),
        }
    }

    fn save_current_playlist(&mut self) {
        let paths = self.visible_track_paths();
        if paths.is_empty() {
            self.set_error("no tracks in this view to save");
            return;
        }
        if self.browser.cwd == PLAYLIST_URI {
            if let Some(name) = self.loaded_playlist.clone() {
                self.save_playlist(&name);
                return;
            }
        }
        self.popup = Some(Popup::SaveAs {
            input: String::new(),
        });
    }

    fn save_playlist(&mut self, name: &str) {
        let paths = self.visible_track_paths();
        if paths.is_empty() {
            self.set_error("no tracks in this view to save");
            return;
        }
        let text = playlist::render(&paths);
        match self.transport.write_playlist(name, &text) {
            Ok(()) => {
                self.loaded_playlist = Some(name.to_string());
                self.playlists = self.transport.list_playlists().unwrap_or_default();
                self.set_status(format!("saved playlist {name} ({} tracks)", paths.len()));
            }
            Err(err) => self.set_error(format!("{err:#}")),
        }
    }

    fn request_durations(&mut self, paths: Vec<String>) {
        let mut needed = Vec::new();
        for path in paths {
            if path.is_empty() || self.probing.contains(&path) {
                continue;
            }
            if self.durations.contains_key(&self.duration_key(&path)) {
                continue;
            }
            self.probing.insert(path.clone());
            needed.push(path);
        }
        if needed.is_empty() {
            return;
        }
        let tx = self.duration_tx.clone();
        let transport = self.transport.clone();
        thread::spawn(move || {
            let result = transport.probe_durations(&needed).unwrap_or_default();
            let payload = needed
                .into_iter()
                .map(|path| {
                    let duration = result.get(&path).copied();
                    (path, duration)
                })
                .collect();
            let _ = tx.send(payload);
        });
    }

    fn selected_like_target(&self) -> Option<LikeTarget> {
        if let Some(filter) = &self.filter {
            return match &filter.level {
                FilterLevel::Artists => None,
                FilterLevel::Tracks { artist, album, .. } => {
                    let track = filter.songs.get(filter.selected)?;
                    Some(LikeTarget::Song(LikedSong {
                        path: track.path.clone(),
                        title: track.title.clone(),
                        artist: artist.clone(),
                        album: album.clone().unwrap_or_default(),
                    }))
                }
                FilterLevel::Albums { .. } => {
                    let row = filter.rows.get(filter.selected)?;
                    Some(LikeTarget::Album(LikedAlbum {
                        path: row.path.clone()?,
                        name: row.album.clone().unwrap_or_else(|| row.label.clone()),
                        artist: row.artist.clone(),
                    }))
                }
            };
        }
        if self.browser.cwd == HOME_URI {
            return None;
        }
        let entry = self.browser.entries.get(self.browser.selected)?;
        if entry.name == ".." || is_artwork_dir(&entry.name) {
            return None;
        }
        let song = if self.browser.cwd == LIKED_SONGS_URI
            || self.browser.cwd == PLAYLIST_URI
            || !entry.is_dir
        {
            true
        } else {
            false
        };
        if song {
            let (artist, album) = if let Some(index) = &self.library_index {
                index
                    .tracks
                    .iter()
                    .find(|track| track.path == entry.path)
                    .map(|track| (track.artist.clone(), track.album.clone()))
                    .unwrap_or_else(|| {
                        library::derive_artist_album(&self.browser.root, &entry.path)
                    })
            } else {
                library::derive_artist_album(&self.browser.root, &entry.path)
            };
            Some(LikeTarget::Song(LikedSong {
                path: entry.path.clone(),
                title: playlist::title_for(&entry.path),
                artist,
                album,
            }))
        } else {
            let name = display_title(&entry.name);
            let artist = if let Some(index) = &self.library_index {
                index
                    .tracks
                    .iter()
                    .find(|track| {
                        track.path.starts_with(&format!("{}/", entry.path.trim_end_matches('/')))
                    })
                    .map(|track| track.artist.clone())
                    .unwrap_or_default()
            } else {
                std::path::Path::new(&entry.path)
                    .parent()
                    .map(|parent| {
                        if parent.to_string_lossy() == self.browser.root {
                            String::new()
                        } else {
                            parent
                                .file_name()
                                .map(|name| display_title(&name.to_string_lossy()))
                                .unwrap_or_default()
                        }
                    })
                    .unwrap_or_default()
            };
            Some(LikeTarget::Album(LikedAlbum {
                path: entry.path.clone(),
                name,
                artist,
            }))
        }
    }

    fn like_selected(&mut self) {
        let target = match self.selected_like_target() {
            Some(target) => target,
            None => {
                self.set_status("select a track or album to like");
                return;
            }
        };
        match target {
            LikeTarget::Song(song) => {
                let title = song.title.clone();
                if self.likes.add_song(song) {
                    self.persist_likes();
                    self.set_status(format!("liked {title}"));
                } else {
                    self.set_status(format!("already liked: {title}"));
                }
            }
            LikeTarget::Album(album) => {
                let name = album.name.clone();
                if self.likes.add_album(album) {
                    self.persist_likes();
                    self.set_status(format!("liked album {name}"));
                } else {
                    self.set_status(format!("already liked: {name}"));
                }
            }
        }
        self.refresh_likes_view();
    }

    fn unlike_selected(&mut self) {
        let target = match self.selected_like_target() {
            Some(target) => target,
            None => {
                self.set_status("select a liked track or album to remove");
                return;
            }
        };
        match target {
            LikeTarget::Song(song) => {
                if self.likes.remove_song(&song.path) {
                    self.persist_likes();
                    self.set_status(format!("removed {} from liked songs", song.title));
                } else {
                    self.set_status("not in liked songs");
                }
            }
            LikeTarget::Album(album) => {
                if self.likes.remove_album(&album.path) {
                    self.persist_likes();
                    self.set_status(format!("removed {} from liked albums", album.name));
                } else {
                    self.set_status("not in liked albums");
                }
            }
        }
        self.refresh_likes_view();
    }

    fn persist_likes(&mut self) {
        let result = self
            .likes
            .to_toml()
            .and_then(|text| self.transport.write_likes(&text));
        if let Err(err) = result {
            self.set_error(format!("could not save likes: {err:#}"));
        }
    }

    fn refresh_likes_view(&mut self) {
        if self.browser.cwd == HOME_URI
            || self.browser.cwd == LIKED_SONGS_URI
            || self.browser.cwd == LIKED_ALBUMS_URI
        {
            let selected = self.browser.selected;
            self.pending_select = Some(selected);
            self.load_virtual_list();
        }
    }

    fn duration_key(&self, path: &str) -> String {
        format!("{}|{}", self.transport.label, path)
    }

    fn duration(&self) -> Option<f64> {
        let path = self.current_track().map(|track| track.path.as_str())?;
        let key = self.duration_key(path);
        self.durations.get(&key).copied()
    }

    fn current_track(&self) -> Option<&Track> {
        self.current.and_then(|index| self.queue.get(index))
    }

    fn set_status(&mut self, text: impl Into<String>) {
        self.status = Some(Status {
            text: text.into(),
            error: false,
        });
    }

    fn set_error(&mut self, text: impl Into<String>) {
        self.status = Some(Status {
            text: text.into(),
            error: true,
        });
    }

    fn draw(&mut self, frame: &mut Frame) {
        let area = frame.area();
        frame.render_widget(
            Block::default().style(Style::default().bg(self.theme.bg).fg(self.theme.fg)),
            area,
        );

        let spectrum_height = (area.height / 4).clamp(3, 9);
        let layout = Layout::default()
            .direction(Direction::Vertical)
            .constraints(vec![
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Min(5),
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Length(spectrum_height),
                Constraint::Length(1),
            ])
            .split(area);

        self.page_step = layout[4].height.saturating_sub(2).max(1) as isize;
        self.draw_help(frame, layout[0]);
        self.draw_header(frame, layout[2]);
        let list_width = layout[4].width;
        let info_width = ((list_width as u32 * 3 / 10) + 10)
            .min(list_width.saturating_sub(10) as u32) as u16;
        let columns = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Min(1), Constraint::Length(info_width)])
            .split(layout[4]);
        if self.filter.is_some() {
            self.draw_filter(frame, columns[0]);
        } else {
            self.draw_browser(frame, columns[0]);
        }
        self.draw_info_panel(frame, columns[1]);
        self.draw_now_playing(frame, layout[5]);
        self.draw_spectrum(frame, layout[7]);
        self.draw_footer(frame, layout[8]);

        self.draw_popup(frame, area);
    }

    fn heart_color(&self, liked: bool) -> ratatui::style::Color {
        if liked {
            if self.theme.name == "Terminal Green" {
                self.theme.accent
            } else {
                HEART_LIKED
            }
        } else {
            self.theme.dim
        }
    }

    fn track_color(&self, path: &str) -> ratatui::style::Color {
        if self
            .current_track()
            .map(|track| track.path == path)
            .unwrap_or(false)
        {
            self.theme.track_playing()
        } else {
            self.theme.track_text()
        }
    }

    fn draw_help(&self, frame: &mut Frame, area: Rect) {
        if self.shift_held {
            render_hints_with_quit(
                frame,
                area,
                &[
                    ("←", "Skip 10 Seconds Left"),
                    ("→", "Skip 10 Seconds Right"),
                ],
                &self.theme,
            );
        } else if self.filter.is_some() {
            render_hints_with_quit(
                frame,
                area,
                &[
                    ("Bksp", "Back"),
                    ("Ent", "Open/Play"),
                    ("F1", "Search"),
                    ("Ins", "Like"),
                    ("F9", "Detail"),
                    ("F10", "Help"),
                ],
                &self.theme,
            );
        } else {
            render_hints_with_quit(
                frame,
                area,
                &[
                    ("Spc", "Pause"),
                    ("Ent", "Open/Play"),
                    ("F1", "Search"),
                    ("F2", "Liked"),
                    ("F3", "Albums"),
                    ("Ins", "Like"),
                    ("F9", "Detail"),
                    ("F10", "Help"),
                ],
                &self.theme,
            );
        }
    }

    fn draw_header(&self, frame: &mut Frame, area: Rect) {
        let header_bg = self.theme.header_bg();
        let header_fg = self.theme.header_fg();
        let spans = vec![
            Span::styled(
                " Musshic ",
                Style::default()
                    .bg(self.theme.accent)
                    .fg(self.theme.bg)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!(" {} ", self.transport.label),
                Style::default()
                    .bg(header_bg)
                    .fg(header_fg)
                    .add_modifier(Modifier::BOLD),
            ),
        ];
        frame.render_widget(
            Paragraph::new(Line::from(spans)).style(Style::default().bg(header_bg)),
            area,
        );
    }

    fn draw_now_playing(&self, frame: &mut Frame, area: Rect) {
        let mut spans = Vec::new();
        if let Some(track) = self.current_track() {
            let (icon, color) = match self.output.as_ref() {
                Some(output) if output.is_paused() => (self.icons.pause, self.theme.warn),
                Some(output) if output.is_active() => (self.icons.play, self.theme.accent),
                Some(_) => (self.icons.stop, self.theme.dim),
                None => (self.icons.close, self.theme.error),
            };
            spans.push(Span::styled(" ", Style::default()));
            spans.push(Span::styled(icon, Style::default().fg(color)));
            spans.extend(name_spans(
                self.title(&track.title),
                Style::default()
                    .fg(self.theme.track_playing())
                    .add_modifier(Modifier::BOLD),
                self.theme.paren_color(),
            ));
        } else {
            spans.push(Span::styled(
                " nothing playing",
                Style::default().fg(self.theme.dim),
            ));
        }

        let mut right = Vec::new();
        if self
            .output
            .as_ref()
            .map(|output| output.is_remote())
            .unwrap_or(false)
        {
            right.push(Span::styled("remote  ", Style::default().fg(self.theme.good)));
        }
        right.push(Span::styled(
            format!("vol {:.0}% ", self.volume * 100.0),
            Style::default().fg(self.theme.dim),
        ));
        let right_width: usize = right.iter().map(|span| span.width()).sum();
        let chunks = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Min(1),
                Constraint::Length(right_width as u16),
            ])
            .split(area);
        frame.render_widget(Paragraph::new(Line::from(spans)), chunks[0]);
        frame.render_widget(Paragraph::new(Line::from(right)), chunks[1]);
    }

    fn browser_summary(&self) -> Option<String> {
        if self.browser.cwd == HOME_URI {
            return None;
        }
        let mut folders = 0;
        let mut tracks = 0;
        for entry in &self.browser.entries {
            if entry.name == ".." {
                continue;
            }
            if entry.is_dir {
                folders += 1;
            } else if playlist::is_audio(&entry.path) {
                tracks += 1;
            }
        }
        if tracks > folders {
            count_label(tracks, "track", "tracks")
        } else {
            count_label(folders, "Folder", "Folders")
        }
    }

    fn filter_summary(&self, filter: &FilterView) -> Option<String> {
        match &filter.level {
            FilterLevel::Tracks { .. } => count_label(filter.songs.len(), "track", "tracks"),
            FilterLevel::Albums { .. } => count_label(filter.rows.len(), "Folder", "Folders"),
            FilterLevel::Artists => count_label(filter.rows.len(), "artist", "artists"),
        }
    }

    fn draw_browser(&self, frame: &mut Frame, area: Rect) {
        let summary = self.browser_summary();
        let reserve = summary
            .as_ref()
            .map(|summary| summary.chars().count() + 2)
            .unwrap_or(0);
        let title = if self.browser.cwd == HOME_URI {
            " Home ".to_string()
        } else if self.browser.cwd == LIKED_SONGS_URI {
            format!(" Liked songs ({}) ", self.likes.songs.len())
        } else if self.browser.cwd == LIKED_ALBUMS_URI {
            format!(" Liked albums ({}) ", self.likes.albums.len())
        } else if self.browser.cwd == PLAYLIST_URI {
            format!(
                " Playlist · {} ",
                self.playlist_view
                    .as_ref()
                    .map(|view| view.name.clone())
                    .unwrap_or_default()
            )
        } else if self.browser.has_root() {
            let relative = self
                .browser
                .cwd
                .strip_prefix(&self.browser.root)
                .unwrap_or("")
                .trim_start_matches('/');
            let display = if relative.is_empty() {
                self.browser.root_name.clone()
            } else {
                format!(
                    "{} / {}",
                    self.browser.root_name,
                    self.title(relative)
                )
            };
            format!(
                " {}{} ",
                if self.browser.loading { "… " } else { "" },
                short_path(
                    &display,
                    area.width.saturating_sub(6 + reserve as u16) as usize,
                )
            )
        } else {
            " no resource ".to_string()
        };
        let mut block = Block::default()
            .borders(ratatui::widgets::Borders::ALL)
            .border_style(Style::default().fg(self.theme.accent))
            .title(Line::from(name_spans(
                title,
                Style::default().fg(self.theme.accent),
                self.theme.paren_color(),
            )))
            .style(Style::default().bg(self.theme.bg));
        if let Some(summary) = &summary {
            block = block.title_top(
                Line::from(Span::styled(
                    format!(" {summary} "),
                    Style::default().fg(self.theme.dim),
                ))
                .alignment(Alignment::Right),
            );
        }

        if self.browser.entries.is_empty() {
            let message = if self.browser.cwd == HOME_URI {
                "no libraries yet — add a resource from the menu"
            } else if self.browser.cwd == LIKED_SONGS_URI {
                "no liked songs — press Insert on a track"
            } else if self.browser.cwd == LIKED_ALBUMS_URI {
                "no liked albums — press Insert on an album"
            } else if self.browser.cwd == PLAYLIST_URI {
                "this playlist is empty"
            } else if !self.browser.has_root() {
                "no resources yet — press m → Resources"
            } else if self.browser.loading {
                "loading…"
            } else {
                "empty directory"
            };
            frame.render_widget(
                Paragraph::new(message)
                    .block(block)
                    .style(Style::default().fg(self.theme.dim).bg(self.theme.bg)),
                area,
            );
            return;
        }

        let row_width = area.width.saturating_sub(2) as usize;
        let items: Vec<ListItem> = self
            .browser
            .entries
            .iter()
            .map(|entry| {
                let liked = entry.name != ".."
                    && if entry.is_dir {
                        self.likes.is_album_liked(&entry.path)
                    } else {
                        self.likes.is_song_liked(&entry.path)
                    };
                if entry.is_dir {
                    let name = if is_virtual(&entry.path)
                        || self.browser.cwd == LIKED_ALBUMS_URI
                    {
                        self.title(&entry.name)
                    } else {
                        format!("{}/", self.title(&entry.name))
                    };
                    if is_virtual(&entry.path) || entry.name == ".." {
                        let mut spans = vec![
                            Span::raw(" "),
                            Span::styled(
                                self.icons.folder_cell,
                                Style::default().fg(self.theme.dim),
                            ),
                        ];
                        spans.extend(name_spans(
                            name,
                            Style::default().fg(self.theme.accent),
                            self.theme.paren_color(),
                        ));
                        spans.push(Span::raw(" "));
                        ListItem::new(Line::from(spans))
                    } else {
                        let left_width = 1 + self.icons.cell_width;
                        let right_width = 3;
                        let name = fit_name(
                            &name,
                            row_width.saturating_sub(left_width + right_width + 1),
                        );
                        let used = left_width + name.chars().count();
                        let gap = row_width
                            .saturating_sub(used + right_width)
                            .max(1);
                        let heart = if liked { self.icons.heart } else { " " };
                        let mut spans = vec![
                            Span::raw(" "),
                            Span::styled(
                                self.icons.folder_cell,
                                Style::default().fg(self.theme.dim),
                            ),
                        ];
                        spans.extend(name_spans(
                            name,
                            Style::default().fg(self.theme.accent),
                            self.theme.paren_color(),
                        ));
                        spans.push(Span::raw(" ".repeat(gap)));
                        spans.push(Span::styled(
                            heart,
                            Style::default().fg(self.heart_color(liked)),
                        ));
                        spans.push(Span::raw("  "));
                        ListItem::new(Line::from(spans))
                    }
                } else {
                    let duration = self
                        .durations
                        .get(&self.duration_key(&entry.path))
                        .map(|seconds| format_time(*seconds))
                        .unwrap_or_else(|| "--:--".into());
                    let heart_glyph = if liked { self.icons.heart } else { " " };
                    let left_width = 1 + self.icons.cell_width;
                    // duration + one space + heart + two blank cells to clear
                    // the heart glyph's right-side overhang.
                    let right_width = 11;
                    let name = fit_name(
                        &self.title(&entry.name),
                        row_width.saturating_sub(left_width + right_width + 1),
                    );
                    let used = left_width + name.chars().count();
                    let gap = row_width
                        .saturating_sub(used + right_width)
                        .max(1);
                    let mut spans = vec![
                        Span::raw(" "),
                        Span::styled(
                            self.icons.track_cell,
                            Style::default().fg(self.theme.dim),
                        ),
                    ];
                    spans.extend(name_spans(
                        name,
                        Style::default().fg(self.track_color(&entry.path)),
                        self.theme.paren_color(),
                    ));
                    spans.push(Span::raw(" ".repeat(gap)));
                    spans.push(Span::styled(
                        format!("{duration:>7}"),
                        Style::default().fg(self.theme.dim),
                    ));
                    spans.push(Span::raw(" "));
                    spans.push(Span::styled(
                        heart_glyph,
                        Style::default().fg(self.heart_color(liked)),
                    ));
                    spans.push(Span::raw("  "));
                    ListItem::new(Line::from(spans))
                }
            })
            .collect();

        let list = List::new(items)
            .block(block)
            .highlight_style(
                Style::default()
                    .bg(self.theme.selection)
                    .add_modifier(Modifier::BOLD),
            )
            .highlight_symbol("")
            .highlight_spacing(ratatui::widgets::HighlightSpacing::Always);
        let visible = area.height.saturating_sub(2) as usize;
        let mut state = ListState::default();
        state.select(Some(self.browser.selected));
        *state.offset_mut() = centered_offset(
            self.browser.selected,
            self.browser.entries.len(),
            visible,
        );
        frame.render_stateful_widget(list, area, &mut state);
    }

    fn draw_filter(&self, frame: &mut Frame, area: Rect) {
        let filter = match &self.filter {
            Some(filter) => filter,
            None => return,
        };
        let summary = self.filter_summary(filter);
        let title = format!(
            "{}{} ",
            self.filter_title(),
            if self.index_loading { "…" } else { "" }
        );
        let mut block = Block::default()
            .borders(ratatui::widgets::Borders::ALL)
            .border_style(Style::default().fg(self.theme.accent))
            .title(Span::styled(title, Style::default().fg(self.theme.accent)))
            .style(Style::default().bg(self.theme.bg));
        if let Some(summary) = &summary {
            block = block.title_top(
                Line::from(Span::styled(
                    format!(" {summary} "),
                    Style::default().fg(self.theme.dim),
                ))
                .alignment(Alignment::Right),
            );
        }

        if matches!(filter.level, FilterLevel::Tracks { .. }) {
            if filter.songs.is_empty() {
                let message = if self.index_loading {
                    "indexing library…"
                } else {
                    "no tracks in this album"
                };
                frame.render_widget(
                    Paragraph::new(message)
                        .block(block)
                        .style(Style::default().fg(self.theme.dim).bg(self.theme.bg)),
                    area,
                );
                return;
            }
            let row_width = area.width.saturating_sub(2) as usize;
            let items: Vec<ListItem> = filter
                .songs
                .iter()
                .enumerate()
                .map(|(index, track)| {
                    let playing = self
                        .current_track()
                        .map(|current| current.path == track.path)
                        .unwrap_or(false);
                    let liked = self.likes.is_song_liked(&track.path);
                    let heart = if liked { self.icons.heart } else { " " };
                    let duration = self
                        .durations
                        .get(&self.duration_key(&track.path))
                        .map(|seconds| format_time(*seconds))
                        .unwrap_or_else(|| "--:--".into());
                    let left_width = 1 + 4 + 2;
                    let right_width = 11;
                    let name = fit_name(
                        &self.title(&track.title),
                        row_width.saturating_sub(left_width + right_width + 1),
                    );
                    let used = left_width + name.chars().count();
                    let gap = row_width
                        .saturating_sub(used + right_width)
                        .max(1);
                    let mut spans = vec![
                        Span::raw(" "),
                        Span::styled(
                            format!("{:>3} ", index + 1),
                            Style::default().fg(self.theme.dim),
                        ),
                        Span::styled(
                            if playing { self.icons.play } else { "  " },
                            Style::default().fg(self.theme.accent),
                        ),
                    ];
                    spans.extend(name_spans(
                        name,
                        Style::default().fg(if playing {
                            self.theme.track_playing()
                        } else {
                            self.theme.track_text()
                        }),
                        self.theme.paren_color(),
                    ));
                    spans.push(Span::raw(" ".repeat(gap)));
                    spans.push(Span::styled(
                        format!("{duration:>7}"),
                        Style::default().fg(self.theme.dim),
                    ));
                    spans.push(Span::raw(" "));
                    spans.push(Span::styled(
                        heart,
                        Style::default().fg(self.heart_color(liked)),
                    ));
                    spans.push(Span::raw("  "));
                    ListItem::new(Line::from(spans))
                })
                .collect();
            let list = List::new(items)
                .block(block)
                .highlight_style(
                    Style::default()
                        .bg(self.theme.selection)
                        .add_modifier(Modifier::BOLD),
                )
                .highlight_symbol("");
            let visible = area.height.saturating_sub(2) as usize;
            let mut state = ListState::default();
            state.select(Some(filter.selected.min(filter.songs.len() - 1)));
            *state.offset_mut() =
                centered_offset(filter.selected, filter.songs.len(), visible);
            frame.render_stateful_widget(list, area, &mut state);
            return;
        }

        if filter.rows.is_empty() {
            let message = if self.index_loading {
                "indexing library…"
            } else if self.library_index.is_none() {
                "library not indexed"
            } else {
                "no matching albums or artists"
            };
            frame.render_widget(
                Paragraph::new(message)
                    .block(block)
                    .style(Style::default().fg(self.theme.dim).bg(self.theme.bg)),
                area,
            );
            return;
        }

        let row_width = area.width.saturating_sub(2) as usize;
        let items: Vec<ListItem> = filter
            .rows
            .iter()
            .map(|row| {
                let label = self.title(&row.label);
                let Some(path) = &row.path else {
                    let mut spans = vec![
                        Span::raw(" "),
                        Span::styled(
                            self.icons.folder_cell,
                            Style::default().fg(self.theme.dim),
                        ),
                    ];
                    spans.extend(name_spans(
                        label,
                        Style::default().fg(self.theme.fg),
                        self.theme.paren_color(),
                    ));
                    spans.push(Span::raw(" "));
                    return ListItem::new(Line::from(spans));
                };
                let liked = self.likes.is_album_liked(path);
                let left_width = 1 + self.icons.cell_width;
                let right_width = 3;
                let label = fit_name(
                    &label,
                    row_width.saturating_sub(left_width + right_width + 1),
                );
                let used = left_width + label.chars().count();
                let gap = row_width
                    .saturating_sub(used + right_width)
                    .max(1);
                let heart = if liked { self.icons.heart } else { " " };
                let mut spans = vec![
                    Span::raw(" "),
                    Span::styled(
                        self.icons.folder_cell,
                        Style::default().fg(self.theme.dim),
                    ),
                ];
                spans.extend(name_spans(
                    label,
                    Style::default().fg(self.theme.fg),
                    self.theme.paren_color(),
                ));
                spans.push(Span::raw(" ".repeat(gap)));
                spans.push(Span::styled(
                    heart,
                    Style::default().fg(self.heart_color(liked)),
                ));
                spans.push(Span::raw("  "));
                ListItem::new(Line::from(spans))
            })
            .collect();
        let list = List::new(items)
            .block(block)
            .highlight_style(
                Style::default()
                    .bg(self.theme.selection)
                    .add_modifier(Modifier::BOLD),
            )
            .highlight_symbol("");
        let visible = area.height.saturating_sub(2) as usize;
        let mut state = ListState::default();
        state.select(Some(filter.selected.min(filter.rows.len() - 1)));
        *state.offset_mut() = centered_offset(filter.selected, filter.rows.len(), visible);
        frame.render_stateful_widget(list, area, &mut state);
    }

    fn draw_spectrum(&mut self, frame: &mut Frame, area: Rect) {
        let inner = area;
        if inner.width == 0 || inner.height == 0 {
            return;
        }
        if !self.visualizer {
            frame.render_widget(
                Paragraph::new("visualizer off — press v")
                    .alignment(ratatui::layout::Alignment::Center)
                    .style(Style::default().fg(self.theme.dim)),
                inner,
            );
            return;
        }

        // Left and right get half the width each, with a blank column in
        // between. Very narrow terminals fall back to the left channel only.
        let width = inner.width as usize;
        let stereo = width >= 4;
        let channel_bars = if stereo { (width - 1) / 2 } else { width };
        let right_bars = if stereo { channel_bars } else { 0 };
        let remote = self
            .output
            .as_ref()
            .map(|output| output.is_remote())
            .unwrap_or(false);
        let (levels, peaks) = if remote && !self.remote_levels.left.is_empty() {
            (
                Bands {
                    left: remote::resample(&self.remote_levels.left, channel_bars),
                    right: remote::resample(&self.remote_levels.right, right_bars),
                },
                Bands {
                    left: remote::resample(&self.remote_peaks.left, channel_bars),
                    right: remote::resample(&self.remote_peaks.right, right_bars),
                },
            )
        } else {
            self.spectrum.resize(channel_bars);
            (self.spectrum.bars(), self.spectrum.peaks())
        };
        let height = inner.height as f32;
        let eighth_cells = inner.height as u32 * 8;
        let buffer = frame.buffer_mut();

        // Unicode block elements: 1/8 → 8/8 of a cell.
        const EIGHTHS: [&str; 8] = ["▁", "▂", "▃", "▄", "▅", "▆", "▇", "█"];

        let channels = [
            (inner.x, channel_bars, levels.left.as_slice(), peaks.left.as_slice()),
            (
                inner.x + channel_bars as u16 + 1,
                right_bars,
                levels.right.as_slice(),
                peaks.right.as_slice(),
            ),
        ];
        for (x0, count, levels, peaks) in channels {
            for index in 0..count {
                let x = x0 + index as u16;
                let level = levels[index].clamp(0.0, 1.0);
                let filled = ((level * height * 8.0).round() as u32).min(eighth_cells);
                if filled > 0 {
                    let full = filled / 8;
                    let remainder = filled % 8;
                    for row in 0..full {
                        let y = inner.bottom() - 1 - row as u16;
                        let t = (row as f32 + 1.0) / height;
                        buffer[(x, y)].set_symbol("█").set_fg(spectrum_color(t));
                    }
                    if remainder > 0 {
                        let row = full as u16;
                        if row < inner.height {
                            let y = inner.bottom() - 1 - row;
                            let t = (filled as f32 / 8.0) / height;
                            buffer[(x, y)]
                                .set_symbol(EIGHTHS[(remainder - 1) as usize])
                                .set_fg(spectrum_color(t));
                        }
                    }
                }

                draw_peak_marker(buffer, x, inner, level, peaks[index], self.peak_style);
            }
        }
    }

    fn info_path(&self) -> Option<String> {
        if let Some(filter) = &self.filter {
            if matches!(filter.level, FilterLevel::Tracks { .. }) {
                if let Some(track) = filter.songs.get(filter.selected) {
                    return Some(track.path.clone());
                }
            }
        } else if let Some(entry) = self.browser.entries.get(self.browser.selected) {
            if !entry.is_dir {
                return Some(entry.path.clone());
            }
        }
        self.current_track().map(|track| track.path.clone())
    }

    fn ensure_track_info(&mut self) {
        if self.info_pending.is_some() {
            return;
        }
        let Some(path) = self.info_path() else {
            return;
        };
        if self.info_cache.contains_key(&path) {
            return;
        }
        self.info_pending = Some(path.clone());
        let tx = self.info_tx.clone();
        let transport = self.transport.clone();
        thread::spawn(move || {
            let result = transport
                .probe_track_info(&path)
                .map_err(|err| format!("{err:#}"));
            let _ = tx.send((path, result));
        });
    }

    fn draw_info_panel(&self, frame: &mut Frame, area: Rect) {
        let block = Block::default()
            .borders(ratatui::widgets::Borders::ALL)
            .border_style(Style::default().fg(self.theme.border))
            .title(Span::styled(
                " Track info ",
                Style::default().fg(self.theme.accent),
            ))
            .style(Style::default().bg(self.theme.bg));
        let inner = block.inner(area);
        frame.render_widget(block, area);
        if inner.width == 0 || inner.height == 0 {
            return;
        }
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Min(1), Constraint::Length(1)])
            .split(inner);
        let lines = self.track_info_lines();
        frame.render_widget(
            Paragraph::new(lines).wrap(Wrap { trim: false }),
            chunks[0],
        );
        self.draw_progress(frame, chunks[1]);
    }

    fn track_info_lines(&self) -> Vec<Line<'static>> {
        let dim = Style::default().fg(self.theme.dim);
        let fg = Style::default().fg(self.theme.fg);
        let accent = Style::default()
            .fg(self.theme.accent)
            .add_modifier(Modifier::BOLD);
        let Some(path) = self.info_path() else {
            return vec![Line::from(Span::styled("No track selected", dim))];
        };
        let Some(result) = self.info_cache.get(&path) else {
            return vec![Line::from(Span::styled("Loading track info…", dim))];
        };
        let info = match result {
            Ok(info) => info,
            Err(err) => {
                let name = std::path::Path::new(&path)
                    .file_name()
                    .map(|name| name.to_string_lossy().to_string())
                    .unwrap_or_else(|| path.clone());
                return vec![
                    Line::from(Span::styled(name, accent)),
                    Line::from(Span::styled("No metadata", dim)),
                    Line::from(Span::styled(err.clone(), dim)),
                ];
            }
        };

        let tag_value = |aliases: &[&str]| -> Option<String> {
            info.tags.iter().find_map(|(key, value)| {
                if aliases.iter().any(|alias| key.eq_ignore_ascii_case(alias))
                    && !value.trim().is_empty()
                {
                    Some(value.clone())
                } else {
                    None
                }
            })
        };
        let fallback_title = std::path::Path::new(&info.path)
            .file_stem()
            .map(|stem| self.title(&stem.to_string_lossy()))
            .unwrap_or_default();
        let title = tag_value(&["title"]).unwrap_or(fallback_title);
        let mut lines = vec![Line::from(Span::styled(title, accent))];
        let mut used: HashSet<String> = HashSet::new();
        used.insert("title".into());

        let mut groups: Vec<(&str, Vec<&str>, usize)> = vec![
            ("Artist", vec!["artist"], 0),
            ("Album", vec!["album"], 1),
            ("Album Artist", vec!["album_artist", "albumartist"], 2),
            ("Date", vec!["date", "year"], 3),
            ("Genre", vec!["genre"], 4),
            ("Track", vec!["track", "tracknumber"], 5),
            ("Disc", vec!["disc", "discnumber"], 6),
        ];
        let mut main_lines = Vec::new();
        for (label, aliases, rank) in groups.drain(..) {
            let _ = rank;
            if let Some(value) = tag_value(&aliases) {
                for alias in &aliases {
                    used.insert(alias.to_ascii_lowercase());
                }
                main_lines.push(info_line(label.to_string(), value, dim, fg));
            }
        }
        lines.extend(main_lines);

        let mut format_parts = Vec::new();
        if !info.format.is_empty() {
            format_parts.push(info.format.clone());
        }
        if !info.codec.is_empty() && info.codec != info.format {
            format_parts.push(format!("({})", info.codec));
        }
        if let Some(bits) = info.bit_depth.filter(|bits| *bits > 0) {
            format_parts.push(format!("{bits}-bit"));
        }
        if let Some(rate) = info.sample_rate.filter(|rate| *rate > 0) {
            let value = if rate % 1000 == 0 {
                format!("{} kHz", rate / 1000)
            } else if rate >= 1000 {
                format!("{:.1} kHz", rate as f64 / 1000.0)
            } else {
                format!("{rate} Hz")
            };
            format_parts.push(value);
        }
        if !format_parts.is_empty() {
            lines.push(info_line("Format".into(), format_parts.join(" · "), dim, fg));
        }

        let mut audio_parts = Vec::new();
        if let Some(rate) = info.bit_rate.filter(|rate| *rate > 0) {
            audio_parts.push(format!("{} kbps", (rate + 500) / 1000));
        }
        if let Some(channels) = info.channels {
            let value = if info.channel_layout.is_empty() {
                format!("{channels} ch")
            } else {
                format!("{channels} ch ({})", info.channel_layout)
            };
            audio_parts.push(value);
        }
        if !audio_parts.is_empty() {
            lines.push(info_line("Audio".into(), audio_parts.join(" · "), dim, fg));
        }

        if let Some(duration) = info.duration.filter(|d| *d > 0.0) {
            let value = match info.size {
                Some(size) => format!("{} · {}", format_time(duration), human_size(size)),
                None => format_time(duration),
            };
            lines.push(info_line("Duration".into(), value, dim, fg));
        } else if let Some(size) = info.size {
            lines.push(info_line("Size".into(), human_size(size), dim, fg));
        }
        if info.has_cover {
            lines.push(info_line("Cover".into(), "embedded".into(), dim, fg));
        }

        let mut extra: Vec<(String, String)> = info
            .tags
            .iter()
            .filter(|(key, value)| {
                let lower = key.to_ascii_lowercase();
                !value.trim().is_empty()
                    && !used.contains(&lower)
                    && !lower.ends_with("sort")
                    && !lower.starts_with("replaygain")
                    && !matches!(lower.as_str(), "encoded_by" | "encoder" | "lyrics")
            })
            .cloned()
            .collect();
        extra.sort_by(|a, b| {
            tag_rank(&a.0)
                .cmp(&tag_rank(&b.0))
                .then_with(|| a.0.to_ascii_lowercase().cmp(&b.0.to_ascii_lowercase()))
        });
        for (key, value) in extra {
            lines.push(info_line(tag_label(&key), value, dim, fg));
        }

        let file = std::path::Path::new(&info.path)
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_default();
        if !file.is_empty() {
            lines.push(info_line("File".into(), file, dim, fg));
        }
        lines.push(Line::from(Span::styled(info.path.clone(), dim)));
        lines
    }

    fn draw_progress(&self, frame: &mut Frame, area: Rect) {
        let position = if self.current.is_some() {
            self.output
                .as_ref()
                .map(|output| output.position_secs())
                .unwrap_or(0.0)
                .max(0.0)
        } else {
            0.0
        };
        let duration = self.duration();
        let (ratio, label) = match duration {
            Some(duration) if duration > 0.0 => (
                (position / duration).clamp(0.0, 1.0),
                format!("{} / {}", format_time(position), format_time(duration)),
            ),
            _ => (0.0, format_time(position)),
        };
        let gauge = Gauge::default()
            .gauge_style(
                Style::default()
                    .fg(self.theme.accent)
                    .bg(self.theme.panel),
            )
            .ratio(ratio)
            .label(Span::styled(label, Style::default().fg(self.theme.fg)));
        frame.render_widget(gauge, area);
    }

    fn draw_footer(&self, frame: &mut Frame, area: Rect) {
        if let Some(status) = &self.status {
            let color = if status.error {
                self.theme.error
            } else {
                self.theme.good
            };
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    format!(" {}", status.text),
                    Style::default().fg(color),
                )))
                .style(Style::default().bg(self.theme.bg)),
                area,
            );
        }
    }

    fn draw_popup(&self, frame: &mut Frame, area: Rect) {
        let popup = match &self.popup {
            Some(popup) => popup.clone(),
            None => return,
        };
        if let Some(Popup::Fuzzy { query }) = &self.popup {
            let width = (area.width * 85 / 100)
                .clamp(40, 120)
                .min(area.width.saturating_sub(2));
            let height = (area.height * 70 / 100)
                .clamp(8, area.height.saturating_sub(2));
            let rect = Rect {
                x: area.x + area.width.saturating_sub(width) / 2,
                y: area.y + area.height.saturating_sub(height) / 2,
                width,
                height,
            };
            frame.render_widget(Clear, rect);
            let block = Block::default()
                .borders(ratatui::widgets::Borders::ALL)
                .border_style(Style::default().fg(self.theme.accent))
                .title(Span::styled(
                    format!(" search · {} ", self.fuzzy_results.len()),
                    Style::default().fg(self.theme.accent),
                ))
                .style(Style::default().bg(self.theme.panel));
            let inner = block.inner(rect);
            frame.render_widget(block, rect);
            let layout = Layout::default()
                .direction(Direction::Vertical)
                .constraints(vec![
                    Constraint::Length(1),
                    Constraint::Min(1),
                    Constraint::Length(1),
                ])
                .split(inner);
            frame.render_widget(
                Paragraph::new(Line::from(vec![
                    Span::styled(self.icons.search, Style::default().fg(self.theme.accent)),
                    Span::styled(query.clone(), Style::default().fg(self.theme.fg)),
                    Span::styled("▌", Style::default().fg(self.theme.accent)),
                ]))
                .style(Style::default().bg(self.theme.panel)),
                layout[0],
            );
            if let Some(index) = &self.search_index {
                let items: Vec<ListItem> = self
                    .fuzzy_results
                    .iter()
                    .filter_map(|position| index.entries.get(*position))
                    .map(|entry| {
                        let (icon, color, label) = if entry.is_dir {
                            (
                                self.icons.folder_cell,
                                self.theme.accent,
                                format!("{}/", self.rel_title(&entry.rel)),
                            )
                        } else {
                            (self.icons.track_cell, self.theme.fg, self.rel_title(&entry.rel))
                        };
                        let mut spans = vec![
                            Span::raw(" "),
                            Span::styled(icon, Style::default().fg(self.theme.dim)),
                        ];
                        spans.extend(name_spans(
                            label,
                            Style::default().fg(color),
                            self.theme.paren_color(),
                        ));
                        spans.push(Span::raw(" "));
                        ListItem::new(Line::from(spans))
                    })
                    .collect();
                if items.is_empty() {
                    frame.render_widget(
                        Paragraph::new(if self.search_loading {
                            format!("scanning… {} entries", self.search_progress)
                        } else {
                            "no matches".to_string()
                        })
                        .style(Style::default().fg(self.theme.dim)),
                        layout[1],
                    );
                } else {
                    let list = List::new(items).highlight_style(
                        Style::default()
                            .bg(self.theme.selection)
                            .fg(self.theme.fg)
                            .add_modifier(Modifier::BOLD),
                    );
                    let mut state = ListState::default();
                    state.select(Some(
                        self.fuzzy_selected
                            .min(self.fuzzy_results.len().saturating_sub(1)),
                    ));
                    *state.offset_mut() = centered_offset(
                        self.fuzzy_selected,
                        self.fuzzy_results.len(),
                        layout[1].height as usize,
                    );
                    frame.render_stateful_widget(list, layout[1], &mut state);
                }
            } else {
                let spinner = ["|", "/", "-", "\\"][(self.spinner as usize / 4) % 4];
                frame.render_widget(
                    Paragraph::new(format!(
                        " {spinner} scanning library… {} entries",
                        self.search_progress
                    ))
                    .style(Style::default().fg(self.theme.accent)),
                    layout[1],
                );
            }
            let footer = if self.search_loading {
                format!(" scanning… {} entries · Ctrl+R rescan", self.search_progress)
            } else {
                " enter open · Ins like · ↑/↓ move · esc close · Ctrl+R rescan".to_string()
            };
            frame.render_widget(
                Paragraph::new(Span::styled(footer, Style::default().fg(self.theme.dim))),
                layout[2],
            );
            return;
        }
        let rect = centered_rect(68, 62, area);
        frame.render_widget(Clear, rect);
        let block = Block::default()
            .borders(ratatui::widgets::Borders::ALL)
            .border_style(Style::default().fg(self.theme.accent))
            .style(Style::default().bg(self.theme.panel))
            .title(Span::styled(
                " musshic ",
                Style::default()
                    .fg(self.theme.accent)
                    .add_modifier(Modifier::BOLD),
            ));
        let inner = block.inner(rect);
        frame.render_widget(block, rect);

        match popup {
            Popup::Fuzzy { .. } => {}
            Popup::Filter { selected } => {
                let current = self
                    .filter
                    .as_ref()
                    .map(|filter| filter.mode.index());
                let options = [
                    ("Last added", "albums ordered by newest track"),
                    ("Album title", "albums A–Z"),
                    ("Artist", "artists with albums nested beneath"),
                ];
                let mut constraints = vec![Constraint::Min(1)];
                if self.index_loading {
                    constraints.push(Constraint::Length(1));
                }
                constraints.push(Constraint::Length(1));
                let layout = Layout::default()
                    .direction(Direction::Vertical)
                    .constraints(constraints)
                    .split(inner);
                let items: Vec<ListItem> = options
                    .iter()
                    .enumerate()
                    .map(|(index, (label, hint))| {
                        let marker = if current == Some(index) { "* " } else { "  " };
                        ListItem::new(Line::from(vec![
                            Span::styled(marker, Style::default().fg(self.theme.accent)),
                            Span::styled(
                                format!("{:<14}", label),
                                Style::default().fg(self.theme.fg),
                            ),
                            Span::styled(*hint, Style::default().fg(self.theme.dim)),
                        ]))
                    })
                    .collect();
                let list = List::new(items).highlight_style(
                    Style::default()
                        .bg(self.theme.selection)
                        .fg(self.theme.accent)
                        .add_modifier(Modifier::BOLD),
                );
                let visible = layout[0].height as usize;
                let selected = selected.min(options.len() - 1);
                let mut state = ListState::default();
                state.select(Some(selected));
                *state.offset_mut() = centered_offset(selected, options.len(), visible);
                frame.render_stateful_widget(list, layout[0], &mut state);
                let mut footer_index = 1;
                if self.index_loading {
                    let spinner = ["|", "/", "-", "\\"]
                        [(self.spinner as usize / 4) % 4];
                    frame.render_widget(
                        Paragraph::new(Span::styled(
                            format!(
                                " {spinner} rescanning inventory… {} files",
                                self.index_progress
                            ),
                            Style::default().fg(self.theme.accent),
                        )),
                        layout[1],
                    );
                    footer_index = 2;
                }
                frame.render_widget(
                    Paragraph::new(Span::styled(
                        " enter apply · R rescan · j/k move · esc close",
                        Style::default().fg(self.theme.dim),
                    )),
                    layout[footer_index],
                );
            }
            Popup::Menu { selected } => {
                let layout = Layout::default()
                    .direction(Direction::Vertical)
                    .constraints(vec![Constraint::Min(1), Constraint::Length(1)])
                    .split(inner);
                let entries = self.menu_entries();
                let items: Vec<ListItem> = entries
                    .iter()
                    .map(|entry| {
                        let (marker, label_style) = if entry.enabled {
                            (self.icons.caret, Style::default().fg(self.theme.fg))
                        } else {
                            (self.icons.close, Style::default().fg(self.theme.dim))
                        };
                        ListItem::new(Line::from(vec![
                            Span::styled(marker, Style::default().fg(self.theme.accent)),
                            Span::styled(
                                format!("{:<22}", entry.label),
                                label_style.add_modifier(Modifier::BOLD),
                            ),
                            Span::styled(
                                entry.hint.clone(),
                                Style::default().fg(self.theme.dim),
                            ),
                        ]))
                    })
                    .collect();
                let list = List::new(items).highlight_style(
                    Style::default()
                        .bg(self.theme.selection)
                        .fg(self.theme.accent)
                        .add_modifier(Modifier::BOLD),
                );
                let visible = layout[0].height as usize;
                let mut state = ListState::default();
                if !entries.is_empty() {
                    let selected = selected.min(entries.len() - 1);
                    state.select(Some(selected));
                    *state.offset_mut() = centered_offset(selected, entries.len(), visible);
                }
                frame.render_stateful_widget(list, layout[0], &mut state);
                frame.render_widget(
                    Paragraph::new(Span::styled(
                        " enter select · j/k move · m/esc close",
                        Style::default().fg(self.theme.dim),
                    )),
                    layout[1],
                );
            }
            Popup::Themes { selected } => {
                let layout = Layout::default()
                    .direction(Direction::Vertical)
                    .constraints(vec![Constraint::Min(1), Constraint::Length(1)])
                    .split(inner);
                let choices = theme_choices();
                let items: Vec<ListItem> = choices
                    .iter()
                    .enumerate()
                    .map(|(index, choice)| {
                        let marker = if same_theme(&choice.value, &self.cfg.ui.theme) {
                            "* "
                        } else {
                            "  "
                        };
                        ListItem::new(Line::from(vec![
                            Span::styled(marker, Style::default().fg(self.theme.accent)),
                            Span::styled(
                                format!("{}. ", index + 1),
                                Style::default().fg(self.theme.dim),
                            ),
                            Span::styled(
                                format!("{:<18}", choice.label),
                                Style::default()
                                    .fg(self.theme.fg)
                                    .add_modifier(Modifier::BOLD),
                            ),
                            Span::styled(
                                choice.hint.clone(),
                                Style::default().fg(self.theme.dim),
                            ),
                        ]))
                    })
                    .collect();
                let list = List::new(items).highlight_style(
                    Style::default()
                        .bg(self.theme.selection)
                        .fg(self.theme.accent)
                        .add_modifier(Modifier::BOLD),
                );
                let visible = layout[0].height as usize;
                let mut state = ListState::default();
                if !choices.is_empty() {
                    let selected = selected.min(choices.len() - 1);
                    state.select(Some(selected));
                    *state.offset_mut() = centered_offset(selected, choices.len(), visible);
                }
                frame.render_stateful_widget(list, layout[0], &mut state);
                frame.render_widget(
                    Paragraph::new(Span::styled(
                        " 1-9 apply · enter apply · j/k move · esc close",
                        Style::default().fg(self.theme.dim),
                    )),
                    layout[1],
                );
            }
            Popup::Playlists { selected } => {
                let layout = Layout::default()
                    .direction(Direction::Vertical)
                    .constraints(vec![Constraint::Min(1), Constraint::Length(1)])
                    .split(inner);
                let items: Vec<ListItem> = if self.playlists.is_empty() {
                    vec![ListItem::new(Span::styled(
                        "no playlists yet — press s in the main view to create one",
                        Style::default().fg(self.theme.dim),
                    ))]
                } else {
                    self.playlists
                        .iter()
                        .map(|name| {
                            ListItem::new(Span::styled(
                                format!("  {name}"),
                                Style::default().fg(self.theme.fg),
                            ))
                        })
                        .collect()
                };
                let list = List::new(items).highlight_style(
                    Style::default()
                        .bg(self.theme.selection)
                        .fg(self.theme.accent)
                        .add_modifier(Modifier::BOLD),
                );
                let visible = layout[0].height as usize;
                let mut state = ListState::default();
                if !self.playlists.is_empty() {
                    let selected = selected.min(self.playlists.len() - 1);
                    state.select(Some(selected));
                    *state.offset_mut() =
                        centered_offset(selected, self.playlists.len(), visible);
                }
                frame.render_stateful_widget(list, layout[0], &mut state);
                frame.render_widget(
                    Paragraph::new(Span::styled(
                        " enter load · j/k move · esc close",
                        Style::default().fg(self.theme.dim),
                    )),
                    layout[1],
                );
            }
            Popup::Resources { selected } => {
                let layout = Layout::default()
                    .direction(Direction::Vertical)
                    .constraints(vec![Constraint::Min(1), Constraint::Length(1)])
                    .split(inner);
                let default_name = self.cfg.library.default.clone();
                let items: Vec<ListItem> = if self.cfg.library.resources.is_empty() {
                    vec![ListItem::new(Span::styled(
                        "no resources yet — press n to add one",
                        Style::default().fg(self.theme.dim),
                    ))]
                } else {
                    self.cfg
                        .library
                        .resources
                        .iter()
                        .map(|resource| {
                            let is_default = default_name
                                .as_ref()
                                .map(|name| name.eq_ignore_ascii_case(&resource.name))
                                .unwrap_or(false);
                            ListItem::new(Line::from(vec![
                                Span::styled(
                                    if is_default { "* " } else { "  " },
                                    Style::default().fg(self.theme.accent),
                                ),
                                Span::styled(
                                    format!("{:<16}", resource.name),
                                    Style::default().fg(self.theme.fg),
                                ),
                                Span::styled(
                                    format!(" {}", resource.path),
                                    Style::default().fg(self.theme.dim),
                                ),
                            ]))
                        })
                        .collect()
                };
                let list = List::new(items).highlight_style(
                    Style::default()
                        .bg(self.theme.selection)
                        .fg(self.theme.accent)
                        .add_modifier(Modifier::BOLD),
                );
                let visible = layout[0].height as usize;
                let mut state = ListState::default();
                if !self.cfg.library.resources.is_empty() {
                    let selected = selected.min(self.cfg.library.resources.len() - 1);
                    state.select(Some(selected));
                    *state.offset_mut() = centered_offset(
                        selected,
                        self.cfg.library.resources.len(),
                        visible,
                    );
                }
                frame.render_stateful_widget(list, layout[0], &mut state);
                frame.render_widget(
                    Paragraph::new(Span::styled(
                        " enter open · a add current · n new · D default · x remove",
                        Style::default().fg(self.theme.dim),
                    )),
                    layout[1],
                );
            }
            Popup::AddResource { name, path, field } => {
                let name_marker = if field == AddField::Name { self.icons.caret } else { "  " };
                let path_marker = if field == AddField::Path { self.icons.caret } else { "  " };
                let cursor = |active: bool| {
                    if active { "▌" } else { "" }
                };
                let text = vec![
                    Line::from(Span::styled(
                        format!("add a named resource on {}", self.transport.label),
                        Style::default().fg(self.theme.dim),
                    )),
                    Line::from(""),
                    Line::from(vec![
                        Span::styled(name_marker, Style::default().fg(self.theme.accent)),
                        Span::styled("name: ", Style::default().fg(self.theme.dim)),
                        Span::styled(name.clone(), Style::default().fg(self.theme.fg)),
                        Span::styled(
                            cursor(field == AddField::Name),
                            Style::default().fg(self.theme.accent),
                        ),
                    ]),
                    Line::from(vec![
                        Span::styled(path_marker, Style::default().fg(self.theme.accent)),
                        Span::styled("path: ", Style::default().fg(self.theme.dim)),
                        Span::styled(path.clone(), Style::default().fg(self.theme.fg)),
                        Span::styled(
                            cursor(field == AddField::Path),
                            Style::default().fg(self.theme.accent),
                        ),
                    ]),
                    Line::from(Span::styled(
                        "        tip: press Tab to autocomplete folders",
                        Style::default()
                            .fg(self.theme.accent)
                            .add_modifier(Modifier::ITALIC),
                    )),
                    Line::from(""),
                    Line::from(Span::styled(
                        format!(
                            "the directory must exist on {} and be readable",
                            self.transport.label
                        ),
                        Style::default().fg(self.theme.dim),
                    )),
                    Line::from(Span::styled(
                        "example: /srv/music",
                        Style::default().fg(self.theme.dim),
                    )),
                    Line::from(""),
                    Line::from(Span::styled(
                        "tab complete / next field · shift+tab name · enter add · esc",
                        Style::default().fg(self.theme.dim),
                    )),
                ];
                frame.render_widget(
                    Paragraph::new(text)
                        .block(Block::default().style(Style::default().bg(self.theme.panel)))
                        .wrap(Wrap { trim: false }),
                    inner,
                );
            }
            Popup::SaveAs { input } => {
                let text = vec![
                    Line::from(Span::styled(
                        format!("save queue to {} · {}", self.transport.label, self.transport.playlists_dir()),
                        Style::default().fg(self.theme.dim),
                    )),
                    Line::from(""),
                    Line::from(vec![
                        Span::styled("name: ", Style::default().fg(self.theme.dim)),
                        Span::styled(input.clone(), Style::default().fg(self.theme.fg)),
                        Span::styled("▌", Style::default().fg(self.theme.accent)),
                    ]),
                    Line::from(Span::styled(
                        format!("      queue-{}", self.queue.len()),
                        Style::default().fg(self.theme.dim),
                    )),
                    Line::from(""),
                    Line::from(Span::styled(
                        "enter save · esc cancel",
                        Style::default().fg(self.theme.dim),
                    )),
                ];
                frame.render_widget(
                    Paragraph::new(text)
                        .block(Block::default().style(Style::default().bg(self.theme.panel)))
                        .wrap(Wrap { trim: false }),
                    inner,
                );
            }
            Popup::Help => {
                let lines = vec![
                    Line::from(Span::styled("keys", Style::default().fg(self.theme.accent).add_modifier(Modifier::BOLD))),
                    Line::from(""),
                    Line::from("j / k, ↑ / ↓     move"),
                    Line::from("pgup / pgdn      move one page"),
                    Line::from("enter / l        open folder or play track"),
                    Line::from("backspace / h    previous view"),
                    Line::from("← / →            back / forward"),
                    Line::from("esc              clear search, leave filter, or clear status"),
                    Line::from("space            pause / resume"),
                    Line::from("[ / ]            seek -5 / +5 seconds"),
                    Line::from("Shift+← / Shift+→  seek -10 / +10 seconds"),
                    Line::from("hold Shift      show skip hints in the footer"),
                    Line::from("n / p            next / previous track"),
                    Line::from("+ / -            volume"),
                    Line::from("Insert           like track / album"),
                    Line::from("Shift+R          unlike track / album"),
                    Line::from("F1               fuzzy search the library"),
                    Line::from("F2               liked songs"),
                    Line::from("F3               liked albums"),
                    Line::from("F9               toggle clean / detail titles"),
                    Line::from("F10              in-app help"),
                    Line::from("?                search alias"),
                    Line::from("f / F            filter the library (artist/album/last added)"),
                    Line::from("R (in filter)    rescan library index (shows progress)"),
                    Line::from("P                playlists"),
                    Line::from("m                menu (remote play, resources, playlists)"),
                    Line::from("s / S            save current list / save as"),
                    Line::from("r                refresh listing / reindex filter"),
                    Line::from("v                toggle spectrum"),
                    Line::from("t                theme picker (system, greyscale, green, pink, lgbt, custom)"),
                    Line::from("q                quit"),
                    Line::from(Span::styled(
                        "playlists and config live in ~/.musshic on the connected host",
                        Style::default().fg(self.theme.dim),
                    )),
                ];
                frame.render_widget(
                    Paragraph::new(lines)
                        .style(Style::default().bg(self.theme.panel).fg(self.theme.fg))
                        .wrap(Wrap { trim: false }),
                    inner,
                );
            }
        }
    }
}

fn parent_path(path: &str) -> String {
    let trimmed = path.trim_end_matches('/');
    match trimmed.rfind('/') {
        Some(0) => "/".into(),
        Some(index) => trimmed[..index].to_string(),
        None => "/".into(),
    }
}

/// Split an absolute path into (directory, last component). A trailing slash
/// means the prefix is empty, so completion lists the directory contents.
fn split_path(path: &str) -> (String, String) {
    if path.ends_with('/') {
        let dir = if path.len() > 1 {
            path.trim_end_matches('/').to_string()
        } else {
            "/".to_string()
        };
        return (dir, String::new());
    }
    match path.rfind('/') {
        Some(0) => ("/".to_string(), path[1..].to_string()),
        Some(index) => (path[..index].to_string(), path[index + 1..].to_string()),
        None => ("/".to_string(), path.to_string()),
    }
}

fn join_path(dir: &str, name: &str) -> String {
    if dir.ends_with('/') {
        format!("{dir}{name}")
    } else {
        format!("{dir}/{name}")
    }
}

fn longest_common_prefix(names: &[String]) -> String {
    let first = match names.first() {
        Some(first) => first,
        None => return String::new(),
    };
    let mut length = first.chars().count();
    for name in &names[1..] {
        let shared = first
            .chars()
            .zip(name.chars())
            .take_while(|(a, b)| a == b)
            .count();
        length = length.min(shared);
        if length == 0 {
            break;
        }
    }
    first.chars().take(length).collect()
}

fn short_path(path: &str, max: usize) -> String {
    let count = path.chars().count();
    if count <= max {
        return path.to_string();
    }
    let tail: String = path
        .chars()
        .skip(count.saturating_sub(max.saturating_sub(1)))
        .collect();
    format!("…{tail}")
}

fn level_artist(level: &FilterLevel) -> String {
    match level {
        FilterLevel::Albums { artist } => artist.clone(),
        _ => String::new(),
    }
}

const HEART_LIKED: ratatui::style::Color = ratatui::style::Color::Rgb(0xE0, 0x30, 0x30);
const HINT_DESC_BG: ratatui::style::Color = ratatui::style::Color::Rgb(0x11, 0x11, 0x11);

fn hint_width(key: &str, description: &str) -> usize {
    key.chars().count() + description.chars().count() + 4
}

fn hint_spans(
    key: &str,
    description: &str,
    theme: &Theme,
    badge_index: usize,
) -> Vec<Span<'static>> {
    let key_bg = theme.badge_color(badge_index);
    let label_bg = if theme.is_green() {
        theme.header_bg()
    } else {
        crate::theme::blend(key_bg, HINT_DESC_BG, 0.70)
    };
    vec![
        Span::styled(
            format!(" {key} "),
            Style::default()
                .bg(key_bg)
                .fg(theme.bg)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!(" {description} "),
            Style::default().bg(label_bg).fg(theme.hint_text()),
        ),
    ]
}

fn render_hints_with_quit(
    frame: &mut Frame,
    area: Rect,
    pairs: &[(&str, &str)],
    theme: &Theme,
) {
    let quit_width = hint_width("q", "Quit") + 1;
    if area.width as usize > quit_width + 10 {
        let chunks = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Min(1),
                Constraint::Length(quit_width as u16),
            ])
            .split(area);
        render_hints(frame, chunks[0], pairs, theme);
        let mut spans = vec![Span::raw(" ")];
        spans.extend(hint_spans("q", "Quit", theme, pairs.len()));
        frame.render_widget(Paragraph::new(Line::from(spans)), chunks[1]);
    } else {
        render_hints(frame, area, pairs, theme);
    }
}

fn render_hints(frame: &mut Frame, area: Rect, pairs: &[(&str, &str)], theme: &Theme) {
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut width = 0;
    for (index, (key, description)) in pairs.iter().enumerate() {
        let separator = usize::from(index > 0);
        let needed = hint_width(key, description) + separator;
        if width + needed > area.width as usize && !spans.is_empty() {
            break;
        }
        if separator == 1 {
            spans.push(Span::raw(" "));
        }
        spans.extend(hint_spans(key, description, theme, index));
        width += needed;
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

// Narrow quarter-height peak stems, 1/4 → 4/4 of a cell.
const PEAK_STEMS: [&str; 4] = ["\u{1CE49}", "\u{1CE4A}", "\u{1CE4B}", "\u{1CE4C}"];

fn draw_peak_marker(
    buffer: &mut Buffer,
    x: u16,
    area: Rect,
    level: f32,
    peak: f32,
    style: PeakStyle,
) {
    let peak = peak.clamp(0.0, 1.0);
    if peak < crate::spectrum::PEAK_THRESHOLD || area.height == 0 {
        return;
    }
    let height = area.height as f32;
    let level = level.clamp(0.0, 1.0);
    match style {
        PeakStyle::Off => {}
        PeakStyle::Legacy => {
            let peak_units = ((peak * height * 4.0).round() as u32).min(area.height as u32 * 4);
            let filled_units = ((level * height * 4.0).round() as u32).min(area.height as u32 * 4);
            if peak_units > filled_units {
                let cell = (peak_units - 1) / 4;
                let remainder = peak_units - cell * 4;
                if cell < area.height as u32 {
                    let y = area.bottom() - 1 - cell as u16;
                    buffer[(x, y)]
                        .set_symbol(PEAK_STEMS[(remainder - 1) as usize])
                        .set_fg(spectrum_color(peak));
                }
            }
        }
        PeakStyle::Blocks => {
            // U+2594 upper-eighth block: in the Block Elements range the bars
            // already use, so any font has it.
            let peak_units = ((peak * height * 8.0).round() as u32).min(area.height as u32 * 8);
            let filled_units = ((level * height * 8.0).round() as u32).min(area.height as u32 * 8);
            if peak_units > filled_units {
                let cell = (peak_units - 1) / 8;
                if cell < area.height as u32 {
                    let y = area.bottom() - 1 - cell as u16;
                    buffer[(x, y)]
                        .set_symbol("\u{2594}")
                        .set_fg(spectrum_color(peak));
                }
            }
        }
    }
}

fn spectrum_color(level: f32) -> ratatui::style::Color {
    use ratatui::style::Color;
    const STOPS: [(u8, u8, u8); 4] = [
        (80, 200, 80),
        (230, 220, 60),
        (255, 150, 40),
        (230, 50, 50),
    ];
    let level = level.clamp(0.0, 1.0);
    let scaled = level * (STOPS.len() - 1) as f32;
    let index = scaled.floor() as usize;
    let fraction = scaled - index as f32;
    if index + 1 >= STOPS.len() {
        let (r, g, b) = STOPS[STOPS.len() - 1];
        return Color::Rgb(r, g, b);
    }
    let (r1, g1, b1) = STOPS[index];
    let (r2, g2, b2) = STOPS[index + 1];
    Color::Rgb(
        (r1 as f32 + (r2 as f32 - r1 as f32) * fraction).round() as u8,
        (g1 as f32 + (g2 as f32 - g1 as f32) * fraction).round() as u8,
        (b1 as f32 + (b2 as f32 - b1 as f32) * fraction).round() as u8,
    )
}

fn count_label(count: usize, singular: &str, plural: &str) -> Option<String> {
    if count == 0 {
        None
    } else {
        Some(format!(
            "{count} {}",
            if count == 1 { singular } else { plural }
        ))
    }
}

/// Apply the US-layout Shift mapping when terminals report the base key plus
/// SHIFT instead of the shifted character.
fn shifted_char(c: char) -> char {
    match c {
        'a'..='z' => c.to_ascii_uppercase(),
        '1' => '!',
        '2' => '@',
        '3' => '#',
        '4' => '$',
        '5' => '%',
        '6' => '^',
        '7' => '&',
        '8' => '*',
        '9' => '(',
        '0' => ')',
        '-' => '_',
        '=' => '+',
        '[' => '{',
        ']' => '}',
        '\\' => '|',
        ';' => ':',
        '\'' => '"',
        ',' => '<',
        '.' => '>',
        '/' => '?',
        '`' => '~',
        other => other,
    }
}

/// Case-insensitive, numeric-aware comparison (`track 2` before `track 10`).
/// Music libraries usually ignore a leading article when sorting folders, so
/// "The Beatles" files under B rather than T.
fn folder_sort_key(value: &str) -> String {
    let lower = value.trim_start().to_lowercase();
    for article in ["the ", "an ", "a "] {
        if let Some(rest) = lower.strip_prefix(article) {
            return rest.to_string();
        }
    }
    lower
}

fn folder_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    natural_cmp(&folder_sort_key(a), &folder_sort_key(b))
        .then_with(|| natural_cmp(a, b))
}

fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let a = a.to_lowercase();
    let b = b.to_lowercase();
    let mut ai = 0;
    let mut bi = 0;
    while ai < a.len() && bi < b.len() {
        let ac = a[ai..].chars().next().unwrap();
        let bc = b[bi..].chars().next().unwrap();
        if ac.is_ascii_digit() && bc.is_ascii_digit() {
            let a_start = ai;
            while ai < a.len() && a.as_bytes()[ai].is_ascii_digit() {
                ai += 1;
            }
            let b_start = bi;
            while bi < b.len() && b.as_bytes()[bi].is_ascii_digit() {
                bi += 1;
            }
            let a_num = a[a_start..ai].trim_start_matches('0');
            let b_num = b[b_start..bi].trim_start_matches('0');
            let a_num = if a_num.is_empty() { "0" } else { a_num };
            let b_num = if b_num.is_empty() { "0" } else { b_num };
            match a_num.len().cmp(&b_num.len()) {
                std::cmp::Ordering::Equal => match a_num.cmp(b_num) {
                    std::cmp::Ordering::Equal => continue,
                    other => return other,
                },
                other => return other,
            }
        } else {
            if ac != bc {
                return ac.cmp(&bc);
            }
            ai += ac.len_utf8();
            bi += bc.len_utf8();
        }
    }
    (a.len() - ai).cmp(&(b.len() - bi))
}

fn fit_name(value: &str, max: usize) -> String {
    let count = value.chars().count();
    if count <= max {
        value.to_string()
    } else if max <= 1 {
        "…".to_string()
    } else {
        let mut text: String = value.chars().take(max - 1).collect();
        text.push('…');
        text
    }
}

/// Split a title so balanced `( ... )` groups, including the parentheses,
/// render in grey while the rest keeps the caller's style.
fn name_spans(text: String, base: Style, paren: Color) -> Vec<Span<'static>> {
    let chars: Vec<char> = text.chars().collect();
    let mut spans = Vec::new();
    let mut plain = String::new();
    let mut index = 0;
    while index < chars.len() {
        if chars[index] == '(' {
            if let Some(offset) = chars[index + 1..].iter().position(|&c| c == ')') {
                if !plain.is_empty() {
                    spans.push(Span::styled(std::mem::take(&mut plain), base));
                }
                let group: String = chars[index..=index + offset + 1].iter().collect();
                spans.push(Span::styled(group, base.fg(paren)));
                index += offset + 2;
                continue;
            }
        }
        plain.push(chars[index]);
        index += 1;
    }
    if !plain.is_empty() {
        spans.push(Span::styled(plain, base));
    }
    spans
}

fn display_title(value: &str) -> String {
    value.replace('_', " ")
}

fn info_line(label: String, value: String, label_style: Style, value_style: Style) -> Line<'static> {
    Line::from(vec![
        Span::styled(format!("{label}: "), label_style),
        Span::styled(value, value_style),
    ])
}

fn tag_rank(key: &str) -> usize {
    match key.to_ascii_lowercase().as_str() {
        "artist" => 0,
        "album" => 1,
        "album_artist" | "albumartist" => 2,
        "date" | "year" => 3,
        "genre" => 4,
        "track" | "tracknumber" => 5,
        "disc" | "discnumber" => 6,
        "composer" => 7,
        "comment" => 8,
        "publisher" | "label" => 9,
        "copyright" => 10,
        "encoder" => 20,
        _ => 50,
    }
}

fn tag_label(key: &str) -> String {
    let known = match key.to_ascii_lowercase().as_str() {
        "artist" => Some("Artist"),
        "album" => Some("Album"),
        "album_artist" | "albumartist" => Some("Album Artist"),
        "track" | "tracknumber" => Some("Track"),
        "disc" | "discnumber" => Some("Disc"),
        "date" | "year" => Some("Date"),
        "genre" => Some("Genre"),
        "composer" => Some("Composer"),
        "comment" => Some("Comment"),
        "publisher" | "label" => Some("Label"),
        "copyright" => Some("Copyright"),
        "encoder" => Some("Encoder"),
        _ => None,
    };
    if let Some(label) = known {
        return label.to_string();
    }
    key.split(|c: char| c == '_' || c == '-' || c == ' ')
        .filter(|word| !word.is_empty())
        .map(|word| {
            let mut chars = word.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().collect::<String>() + &chars.as_str().to_lowercase(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// Strip common release noise such as file extensions, years, bitrates and
/// format tags from a track or album name.
fn clean_title(value: &str) -> String {
    let base = value.replace('_', " ");
    let base = strip_audio_extension(&base);
    let stripped = strip_metadata_groups(&base);
    let cleaned = tidy_title(&stripped);
    if cleaned.is_empty() {
        base.trim().to_string()
    } else {
        cleaned
    }
}

fn strip_audio_extension(value: &str) -> String {
    if !crate::playlist::is_audio(value) {
        return value.to_string();
    }
    let Some(ext) = std::path::Path::new(value).extension() else {
        return value.to_string();
    };
    let suffix = format!(".{}", ext.to_string_lossy());
    let keep = value.len().saturating_sub(suffix.len());
    value[..keep].to_string()
}

fn strip_metadata_groups(value: &str) -> String {
    let chars: Vec<char> = value.chars().collect();
    let mut out = String::new();
    let mut index = 0;
    while index < chars.len() {
        let close = match chars[index] {
            '(' => Some(')'),
            '[' => Some(']'),
            '{' => Some('}'),
            _ => None,
        };
        if let Some(close) = close {
            if let Some(offset) = chars[index + 1..].iter().position(|&c| c == close) {
                let inner: String = chars[index + 1..index + 1 + offset].iter().collect();
                if group_is_junk(&inner) {
                    index += offset + 2;
                    continue;
                }
            }
        }
        out.push(chars[index]);
        index += 1;
    }
    out
}

fn group_is_junk(inner: &str) -> bool {
    let lower = inner.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return true;
    }
    lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|token| !token.is_empty())
        .any(is_metadata_token)
}

fn is_metadata_token(token: &str) -> bool {
    const TAGS: &[&str] = &[
        "flac", "mp3", "wav", "aac", "m4a", "ogg", "oga", "opus", "alac", "ape",
        "wma", "aiff", "aif", "mpc", "wv", "web", "webrip", "cd", "vinyl", "lp",
        "sacd", "hdcd", "kbps", "khz", "bit", "hz", "official", "lyrics",
        "lyric", "video", "audio", "hq", "hd",
    ];
    if TAGS.contains(&token) {
        return true;
    }
    if token.chars().all(|c| c.is_ascii_digit()) {
        return true;
    }
    if token.len() == 4
        && (token.starts_with("19") || token.starts_with("20"))
        && token.chars().all(|c| c.is_ascii_digit())
    {
        return true;
    }
    if token.chars().next().is_some_and(|c| c.is_ascii_digit()) {
        return ["kb", "kbps", "kbit", "hz", "khz", "bit"]
            .iter()
            .any(|suffix| token.ends_with(suffix));
    }
    // LAME VBR presets such as v0 or v2.
    token.len() == 2
        && token.starts_with('v')
        && token[1..].chars().all(|c| c.is_ascii_digit())
}

fn tidy_title(value: &str) -> String {
    let mut out = String::new();
    let mut space = false;
    for c in value.chars() {
        if c.is_whitespace() {
            if !space {
                out.push(' ');
                space = true;
            }
        } else {
            out.push(c);
            space = false;
        }
    }
    let mut trimmed = out.trim().to_string();
    loop {
        let next = trimmed
            .trim_matches(|c: char| {
                c.is_whitespace() || matches!(c, '-' | '–' | '—' | '_' | ',' | ';' | ':')
            })
            .to_string();
        if next == trimmed {
            break;
        }
        trimmed = next;
    }
    trimmed
}

fn format_time(seconds: f64) -> String {
    if !seconds.is_finite() || seconds < 0.0 {
        return "--:--".into();
    }
    let total = seconds.round() as u64;
    let hours = total / 3600;
    let minutes = (total % 3600) / 60;
    let seconds = total % 60;
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

fn centered_offset(selected: usize, len: usize, visible: usize) -> usize {
    if visible == 0 {
        return 0;
    }
    let max_offset = len.saturating_sub(visible);
    selected.saturating_sub(visible / 2).min(max_offset)
}

fn centered_rect(percent_x: u16, percent_y: u16, area: Rect) -> Rect {
    let vertical = Layout::default()
        .direction(Direction::Vertical)
        .constraints(vec![
            Constraint::Percentage((100 - percent_y) / 2),
            Constraint::Percentage(percent_y),
            Constraint::Percentage((100 - percent_y) / 2),
        ])
        .split(area);
    let horizontal = Layout::default()
        .direction(Direction::Horizontal)
        .constraints(vec![
            Constraint::Percentage((100 - percent_x) / 2),
            Constraint::Percentage(percent_x),
            Constraint::Percentage((100 - percent_x) / 2),
        ])
        .split(vertical[1]);
    horizontal[1]
}


#[cfg(test)]
mod tests {
    use super::{clean_title, draw_peak_marker, folder_cmp, name_spans, natural_cmp, PeakStyle};
    use ratatui::buffer::Buffer;
    use ratatui::layout::Rect;
    use ratatui::style::{Color, Style};

    const PAREN_GREY: Color = Color::Rgb(0x77, 0x77, 0x77);

    #[test]
    fn clean_titles_strip_release_noise() {
        assert_eq!(clean_title("Song.flac"), "Song");
        assert_eq!(clean_title("Song (2005).flac"), "Song");
        assert_eq!(clean_title("Song [256kb].flac"), "Song");
        assert_eq!(clean_title("Album (2005) [FLAC]"), "Album");
        assert_eq!(clean_title("01 - Song [320 kbps]"), "01 - Song");
        assert_eq!(clean_title("Song (24bit/96kHz)"), "Song");
        assert_eq!(clean_title("Song (Official Audio)"), "Song");
        assert_eq!(clean_title("Song (Live)"), "Song (Live)");
        assert_eq!(clean_title("Song [feat. Artist]"), "Song [feat. Artist]");
        assert_eq!(clean_title("my_song_name"), "my song name");
    }

    #[test]
    fn parentheses_are_grey_including_the_brackets() {
        let spans = name_spans(
            "01 - Personal Jesus ( Pump mix )".to_string(),
            Style::default(),
            PAREN_GREY,
        );
        assert_eq!(spans.len(), 2);
        assert_eq!(spans[0].content, "01 - Personal Jesus ");
        assert_eq!(spans[1].content, "( Pump mix )");
        assert_eq!(spans[1].style.fg, Some(PAREN_GREY));

        let spans = name_spans("A (x) B (y)".to_string(), Style::default(), PAREN_GREY);
        assert_eq!(spans.len(), 4);
        assert_eq!(spans[1].style.fg, Some(PAREN_GREY));
        assert_eq!(spans[3].style.fg, Some(PAREN_GREY));

        let spans = name_spans("unclosed ( bracket".to_string(), Style::default(), PAREN_GREY);
        assert_eq!(spans.len(), 1);
        assert_eq!(spans[0].content, "unclosed ( bracket");
    }

    #[test]
    fn folder_sort_ignores_leading_articles() {
        assert_eq!(folder_cmp("a-ha", "The Very Best Of"), std::cmp::Ordering::Less);
        assert_eq!(folder_cmp("The Beatles", "Cream"), std::cmp::Ordering::Less);
        assert_eq!(folder_cmp("An Album", "Another"), std::cmp::Ordering::Less);
        assert_eq!(folder_cmp("Album 2", "Album 10"), std::cmp::Ordering::Less);
        assert_eq!(folder_cmp("The Album", "The Album"), std::cmp::Ordering::Equal);
    }

    #[test]
    fn natural_sort_orders_numbers() {
        assert_eq!(natural_cmp("track 2.mp3", "track 10.mp3"), std::cmp::Ordering::Less);
        assert_eq!(natural_cmp("Track 1", "track 2"), std::cmp::Ordering::Less);
        assert_eq!(natural_cmp("01 Intro", "02 Song"), std::cmp::Ordering::Less);
        assert_eq!(natural_cmp("10 - Track.mp3", "09 - Track.mp3"), std::cmp::Ordering::Greater);
        assert_eq!(natural_cmp("b", "A"), std::cmp::Ordering::Greater);
    }

    fn peak_symbols(style: PeakStyle) -> Vec<String> {
        let area = Rect::new(0, 0, 3, 10);
        let mut buffer = Buffer::empty(area);
        draw_peak_marker(&mut buffer, 1, area, 0.0, 1.0, style);
        buffer
            .content()
            .iter()
            .map(|cell| cell.symbol().to_string())
            .filter(|symbol| symbol != " ")
            .collect()
    }

    #[test]
    fn block_peaks_use_only_block_elements() {
        assert_eq!(peak_symbols(PeakStyle::Blocks), vec!["\u{2594}"]);
    }

    #[test]
    fn legacy_peaks_use_the_unicode_stems() {
        assert_eq!(peak_symbols(PeakStyle::Legacy), vec!["\u{1CE4C}"]);
    }

    #[test]
    fn peaks_can_be_switched_off() {
        assert!(peak_symbols(PeakStyle::Off).is_empty());
    }
}
