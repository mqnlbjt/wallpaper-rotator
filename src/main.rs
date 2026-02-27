use std::cell::RefCell;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

use dirs::{config_dir, data_local_dir};
use glib::{Continue, MainContext, Priority, Sender, SourceId};
use gtk::prelude::*;
use gtk::{Button, CheckButton, FileChooserAction, FileChooserButton, Grid, Label, Menu, MenuItem,
          ScrolledWindow, SpinButton, TextView, Window, WindowType};
use libappindicator::{AppIndicator, AppIndicatorStatus};
use percent_encoding::{utf8_percent_encode, AsciiSet, CONTROLS};
use rand::Rng;
use reqwest::blocking::Client;
use reqwest::header::CONTENT_TYPE;
use serde::{Deserialize, Serialize};

const FILE_URI_ENCODE_SET: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'<')
    .add(b'>')
    .add(b'`')
    .add(b'#')
    .add(b'?')
    .add(b'{')
    .add(b'}')
    .add(b'%');

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Config {
    #[serde(default)]
    sources: Vec<Source>,
    #[serde(default)]
    api_url: String,
    interval_minutes: u32,
    keep_n: usize,
    save_dir: PathBuf,
    #[serde(default)]
    favorites_dir: PathBuf,
    #[serde(default = "default_favorites_weight")]
    favorites_weight: u32,
    auto_start: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Source {
    url: String,
    weight: u32,
}

#[derive(Debug)]
struct AppState {
    config: Config,
    timer_id: Option<SourceId>,
    running: bool,
    toggle_item: Option<MenuItem>,
    last_wallpaper: Option<PathBuf>,
}

#[derive(Debug)]
enum UiMessage {
    TriggerNext,
    WallpaperUpdated(PathBuf),
    WallpaperFailed(String),
}

fn main() {
    if gtk::init().is_err() {
        eprintln!("Failed to initialize GTK");
        return;
    }

    let mut config = load_config().unwrap_or_else(|err| {
        eprintln!("Failed to load config, using defaults: {}", err);
        default_config()
    });

    if !has_any_source(&config) {
        config.auto_start = false;
    }

    let state = Rc::new(RefCell::new(AppState {
        config,
        timer_id: None,
        running: false,
        toggle_item: None,
        last_wallpaper: None,
    }));

    let (sender, receiver) = MainContext::channel::<UiMessage>(Priority::default());

    {
        let state = state.clone();
        let sender = sender.clone();
        receiver.attach(None, move |msg| {
            match msg {
                UiMessage::TriggerNext => trigger_next(state.clone(), sender.clone()),
                UiMessage::WallpaperUpdated(path) => {
                    let mut st = state.borrow_mut();
                    st.last_wallpaper = Some(path);
                }
                UiMessage::WallpaperFailed(err) => {
                    eprintln!("Wallpaper update failed: {}", err);
                    show_warning(&format!("Wallpaper update failed: {}", err));
                }
            }
            Continue(true)
        });
    }

    let mut indicator = AppIndicator::new("wallpaper-rotator", "preferences-desktop-wallpaper");
    indicator.set_status(AppIndicatorStatus::Active);

    let mut menu = build_menu(state.clone(), sender.clone());
    indicator.set_menu(&mut menu);

    {
        let mut st = state.borrow_mut();
        if st.config.auto_start && has_any_source(&st.config) {
            start_timer(&mut st, &sender);
        }
        update_toggle_label(&mut st);
    }

    gtk::main();
}

fn build_menu(state: Rc<RefCell<AppState>>, sender: Sender<UiMessage>) -> Menu {
    let menu = Menu::new();

    let item_next = MenuItem::with_label("Next");
    {
        let state = state.clone();
        let sender = sender.clone();
        item_next.connect_activate(move |_| {
            trigger_next(state.clone(), sender.clone());
        });
    }
    menu.append(&item_next);

    let item_fav = MenuItem::with_label("❤ Favorite");
    {
        let state = state.clone();
        item_fav.connect_activate(move |_| {
            favorite_current(state.clone());
        });
    }
    menu.append(&item_fav);

    let item_toggle = MenuItem::with_label("Pause");
    {
        let sender = sender.clone();
        let state = state.clone();
        let item_toggle = item_toggle.clone();
        item_toggle.connect_activate(move |_| {
            let mut st = state.borrow_mut();
            if st.running {
                stop_timer(&mut st);
            } else {
                if st.config.api_url.trim().is_empty() {
                    show_warning("API URL is empty. Please set it in Settings.");
                    update_toggle_label(&mut st);
                    return;
                }
                start_timer(&mut st, &sender);
            }
            update_toggle_label(&mut st);
        });
    }
    menu.append(&item_toggle);

    let item_settings = MenuItem::with_label("Settings");
    {
        let state = state.clone();
        let sender = sender.clone();
        item_settings.connect_activate(move |_| {
            open_settings_window(state.clone(), sender.clone());
        });
    }
    menu.append(&item_settings);

    let item_quit = MenuItem::with_label("Quit");
    item_quit.connect_activate(|_| {
        gtk::main_quit();
    });
    menu.append(&item_quit);

    menu.show_all();

    {
        let mut st = state.borrow_mut();
        st.toggle_item = Some(item_toggle);
    }

    menu
}

fn open_settings_window(state: Rc<RefCell<AppState>>, sender: Sender<UiMessage>) {
    let window = Window::new(WindowType::Toplevel);
    window.set_title("Wallpaper Rotator Settings");
    window.set_default_size(640, 360);

    let grid = Grid::new();
    grid.set_margin_top(12);
    grid.set_margin_bottom(12);
    grid.set_margin_start(12);
    grid.set_margin_end(12);
    grid.set_row_spacing(8);
    grid.set_column_spacing(12);

    let api_label = Label::new(Some("Sources (one per line: URL [weight])"));
    api_label.set_halign(gtk::Align::Start);
    let api_entry = TextView::new();
    api_entry.set_monospace(true);
    api_entry.set_wrap_mode(gtk::WrapMode::Char);
    api_entry.set_size_request(360, 120);
    let api_scroll = ScrolledWindow::new(None::<&gtk::Adjustment>, None::<&gtk::Adjustment>);
    api_scroll.set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::Automatic);
    api_scroll.add(&api_entry);

    let interval_label = Label::new(Some("Interval (minutes)"));
    interval_label.set_halign(gtk::Align::Start);
    let interval_spin = SpinButton::with_range(1.0, 1440.0, 1.0);

    let keep_label = Label::new(Some("Keep recent N"));
    keep_label.set_halign(gtk::Align::Start);
    let keep_spin = SpinButton::with_range(1.0, 1000.0, 1.0);

    let fav_weight_label = Label::new(Some("Favorites weight"));
    fav_weight_label.set_halign(gtk::Align::Start);
    let fav_weight_spin = SpinButton::with_range(0.0, 1000.0, 1.0);

    let dir_label = Label::new(Some("Save directory"));
    dir_label.set_halign(gtk::Align::Start);
    let dir_chooser = FileChooserButton::new("Select folder", FileChooserAction::SelectFolder);

    let fav_dir_label = Label::new(Some("Favorites directory"));
    fav_dir_label.set_halign(gtk::Align::Start);
    let fav_dir_chooser = FileChooserButton::new("Select folder", FileChooserAction::SelectFolder);

    let auto_check = CheckButton::with_label("Auto-start rotation");

    let button_save = Button::with_label("Save");
    let button_cancel = Button::with_label("Cancel");

    {
        let st = state.borrow();
        let sources_text = sources_to_text(&st.config);
        if let Some(buffer) = api_entry.buffer() {
            buffer.set_text(&sources_text);
        }
        interval_spin.set_value(st.config.interval_minutes as f64);
        keep_spin.set_value(st.config.keep_n as f64);
        fav_weight_spin.set_value(st.config.favorites_weight as f64);
        auto_check.set_active(st.config.auto_start);
        if st.config.save_dir.exists() {
            dir_chooser.set_filename(&st.config.save_dir);
        }
        if st.config.favorites_dir.exists() {
            fav_dir_chooser.set_filename(&st.config.favorites_dir);
        }
    }

    grid.attach(&api_label, 0, 0, 1, 1);
    grid.attach(&api_scroll, 1, 0, 1, 1);
    grid.attach(&interval_label, 0, 1, 1, 1);
    grid.attach(&interval_spin, 1, 1, 1, 1);
    grid.attach(&keep_label, 0, 2, 1, 1);
    grid.attach(&keep_spin, 1, 2, 1, 1);
    grid.attach(&fav_weight_label, 0, 3, 1, 1);
    grid.attach(&fav_weight_spin, 1, 3, 1, 1);
    grid.attach(&dir_label, 0, 4, 1, 1);
    grid.attach(&dir_chooser, 1, 4, 1, 1);
    grid.attach(&fav_dir_label, 0, 5, 1, 1);
    grid.attach(&fav_dir_chooser, 1, 5, 1, 1);
    grid.attach(&auto_check, 1, 6, 1, 1);

    grid.attach(&button_save, 0, 7, 1, 1);
    grid.attach(&button_cancel, 1, 7, 1, 1);

    window.add(&grid);

    {
        let window = window.clone();
        button_cancel.connect_clicked(move |_| {
            unsafe {
                window.destroy();
            }
        });
    }

    {
        let state = state.clone();
        let sender = sender.clone();
        let window = window.clone();
        button_save.connect_clicked(move |_| {
            let sources_text = if let Some(buffer) = api_entry.buffer() {
                buffer
                    .text(&buffer.start_iter(), &buffer.end_iter(), true)
                    .unwrap_or_else(|| glib::GString::from(""))
                    .to_string()
            } else {
                String::new()
            };
            let sources = parse_sources(&sources_text);
            let api_url = sources
                .first()
                .map(|s| s.url.clone())
                .unwrap_or_default();
            let interval_minutes = interval_spin.value_as_int().max(1) as u32;
            let keep_n = keep_spin.value_as_int().max(1) as usize;
            let favorites_weight = fav_weight_spin.value_as_int().max(0) as u32;
            let save_dir = dir_chooser
                .filename()
                .unwrap_or_else(|| default_save_dir());
            let favorites_dir = fav_dir_chooser
                .filename()
                .unwrap_or_else(|| default_favorites_dir(&save_dir));
            let auto_start = auto_check.is_active();

            let new_config = Config {
                sources,
                api_url,
                interval_minutes,
                keep_n,
                save_dir,
                favorites_dir,
                favorites_weight,
                auto_start,
            };

            if let Err(err) = save_config(&new_config) {
                show_warning(&format!("Failed to save config: {}", err));
                return;
            }

            {
                let mut st = state.borrow_mut();
                st.config = new_config;
                if st.running {
                    stop_timer(&mut st);
                }
                if st.config.auto_start && has_any_source(&st.config) {
                    start_timer(&mut st, &sender);
                }
                update_toggle_label(&mut st);
            }

            unsafe {
                window.destroy();
            }
        });
    }

    window.show_all();
}

fn trigger_next(state: Rc<RefCell<AppState>>, sender: Sender<UiMessage>) {
    let config = {
        let st = state.borrow();
        st.config.clone()
    };

    if !has_any_source(&config) {
        show_warning("Sources are empty. Please set them in Settings.");
        return;
    }

    thread::spawn(move || {
        if let Some(source) = pick_source(&config) {
            let result = match source {
                PickedSource::Remote(url) => fetch_and_set(&config, &url),
                PickedSource::Local(path) => set_local_wallpaper(&path),
            };

            match result {
                Ok(path) => {
                    let _ = sender.send(UiMessage::WallpaperUpdated(path));
                }
                Err(err) => {
                    let _ = sender.send(UiMessage::WallpaperFailed(err));
                }
            }
        }
    });
}

fn start_timer(state: &mut AppState, sender: &Sender<UiMessage>) {
    if state.timer_id.is_some() {
        state.running = true;
        return;
    }
    let interval = state.config.interval_minutes.max(1);
    let sender = sender.clone();
    let id = glib::timeout_add_seconds(interval * 60, move || {
        sender.send(UiMessage::TriggerNext).ok();
        Continue(true)
    });
    state.timer_id = Some(id);
    state.running = true;
}

fn stop_timer(state: &mut AppState) {
    if let Some(id) = state.timer_id.take() {
        glib::source::source_remove(id);
    }
    state.running = false;
}

fn update_toggle_label(state: &mut AppState) {
    if let Some(item) = state.toggle_item.as_ref() {
        if state.running {
            item.set_label("Pause");
        } else {
            item.set_label("Start");
        }
    }
}

fn fetch_and_set(config: &Config, url: &str) -> Result<PathBuf, String> {
    fs::create_dir_all(&config.save_dir).map_err(|e| e.to_string())?;

    let client = Client::new();
    let resp = client
        .get(url)
        .send()
        .map_err(|e| e.to_string())?;

    if !resp.status().is_success() {
        return Err(format!("HTTP error: {}", resp.status()));
    }

    let content_type = resp
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let ext = if content_type.contains("png") {
        "png"
    } else if content_type.contains("jpeg") || content_type.contains("jpg") {
        "jpg"
    } else if content_type.contains("bmp") {
        "bmp"
    } else if content_type.contains("webp") {
        "webp"
    } else {
        "jpg"
    };

    let bytes = resp.bytes().map_err(|e| e.to_string())?;
    let filename = format!("wallpaper-{}.{}", now_secs(), ext);
    let path = config.save_dir.join(filename);
    let mut file = fs::File::create(&path).map_err(|e| e.to_string())?;
    file.write_all(&bytes).map_err(|e| e.to_string())?;

    set_wallpaper(&path).map_err(|e| e.to_string())?;
    cleanup_cache(&config.save_dir, config.keep_n).map_err(|e| e.to_string())?;

    Ok(path)
}

fn set_local_wallpaper(path: &Path) -> Result<PathBuf, String> {
    if !path.exists() {
        return Err("Favorite file does not exist".to_string());
    }
    set_wallpaper(path).map_err(|e| e.to_string())?;
    Ok(path.to_path_buf())
}

fn set_wallpaper(path: &Path) -> io::Result<()> {
    let uri = file_uri(path);
    let status = Command::new("gsettings")
        .args([
            "set",
            "org.gnome.desktop.background",
            "picture-uri",
            &uri,
        ])
        .status()?;
    if !status.success() {
        return Err(io::Error::new(io::ErrorKind::Other, "gsettings failed"));
    }

    let _ = Command::new("gsettings")
        .args([
            "set",
            "org.gnome.desktop.background",
            "picture-uri-dark",
            &uri,
        ])
        .status();

    Ok(())
}

fn cleanup_cache(dir: &Path, keep_n: usize) -> io::Result<()> {
    if keep_n == 0 {
        return Ok(());
    }

    let mut entries: Vec<(PathBuf, SystemTime)> = fs::read_dir(dir)?
        .filter_map(|entry| entry.ok())
        .filter_map(|entry| {
            let path = entry.path();
            let meta = entry.metadata().ok()?;
            if !meta.is_file() {
                return None;
            }
            let modified = meta.modified().unwrap_or(UNIX_EPOCH);
            Some((path, modified))
        })
        .collect();

    entries.sort_by(|a, b| b.1.cmp(&a.1));

    for (idx, (path, _)) in entries.into_iter().enumerate() {
        if idx + 1 > keep_n {
            let _ = fs::remove_file(path);
        }
    }

    Ok(())
}

fn load_config() -> io::Result<Config> {
    let path = config_path();
    if !path.exists() {
        let cfg = default_config();
        save_config(&cfg)?;
        return Ok(cfg);
    }

    let content = fs::read_to_string(&path)?;
    let cfg: Config = toml::from_str(&content).map_err(|e| io::Error::new(io::ErrorKind::Other, e))?;
    Ok(normalize_config(cfg))
}

fn save_config(config: &Config) -> io::Result<()> {
    let path = config_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let content = toml::to_string_pretty(config)
        .map_err(|e| io::Error::new(io::ErrorKind::Other, e))?;
    fs::write(path, content)?;
    Ok(())
}

fn config_path() -> PathBuf {
    config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("wallpaper-rotator")
        .join("config.toml")
}

fn default_save_dir() -> PathBuf {
    data_local_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("wallpaper-rotator")
        .join("wallpapers")
}

fn default_favorites_dir(save_dir: &Path) -> PathBuf {
    save_dir.join("favorites")
}

fn default_favorites_weight() -> u32 {
    1
}

fn default_config() -> Config {
    let save_dir = default_save_dir();
    Config {
        sources: Vec::new(),
        api_url: String::new(),
        interval_minutes: 30,
        keep_n: 5,
        save_dir: save_dir.clone(),
        favorites_dir: default_favorites_dir(&save_dir),
        favorites_weight: default_favorites_weight(),
        auto_start: true,
    }
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn file_uri(path: &Path) -> String {
    let abs = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let path_str = abs.to_string_lossy();
    let encoded = utf8_percent_encode(&path_str, FILE_URI_ENCODE_SET).to_string();
    format!("file://{}", encoded)
}

fn show_warning(message: &str) {
    let dialog = gtk::MessageDialog::new(
        None::<&gtk::Window>,
        gtk::DialogFlags::MODAL,
        gtk::MessageType::Warning,
        gtk::ButtonsType::Ok,
        message,
    );
    dialog.run();
    unsafe {
        dialog.destroy();
    }
}

fn normalize_config(mut cfg: Config) -> Config {
    if cfg.save_dir.as_os_str().is_empty() {
        cfg.save_dir = default_save_dir();
    }
    if cfg.favorites_dir.as_os_str().is_empty() {
        cfg.favorites_dir = default_favorites_dir(&cfg.save_dir);
    }
    if cfg.keep_n == 0 {
        cfg.keep_n = 1;
    }
    if cfg.interval_minutes == 0 {
        cfg.interval_minutes = 1;
    }
    cfg
}

fn has_any_source(config: &Config) -> bool {
    if !config.sources.is_empty() {
        return config
            .sources
            .iter()
            .any(|s| !s.url.trim().is_empty() && s.weight > 0);
    }
    if !config.api_url.trim().is_empty() {
        return true;
    }

    has_favorites(config)
}

#[derive(Debug, Clone)]
enum PickedSource {
    Remote(String),
    Local(PathBuf),
}

fn pick_source(config: &Config) -> Option<PickedSource> {
    let mut choices: Vec<(PickedSource, u32)> = Vec::new();

    if !config.sources.is_empty() {
        for source in &config.sources {
            if source.weight == 0 || source.url.trim().is_empty() {
                continue;
            }
            choices.push((PickedSource::Remote(source.url.clone()), source.weight));
        }
    } else if !config.api_url.trim().is_empty() {
        choices.push((PickedSource::Remote(config.api_url.clone()), 1));
    }

    if config.favorites_weight > 0 {
        if let Some(path) = pick_favorite_file(&config.favorites_dir) {
            choices.push((PickedSource::Local(path), config.favorites_weight));
        }
    }

    if choices.is_empty() {
        return None;
    }

    let total: u32 = choices
        .iter()
        .map(|(_, weight)| *weight)
        .sum();
    if total == 0 {
        return None;
    }

    let mut rng = rand::thread_rng();
    let mut roll = rng.gen_range(0..total);
    for (choice, weight) in choices {
        if roll < weight {
            return Some(choice);
        }
        roll -= weight;
    }

    None
}

fn sources_to_text(config: &Config) -> String {
    if !config.sources.is_empty() {
        let mut lines = Vec::new();
        for source in &config.sources {
            if source.weight > 1 {
                lines.push(format!("{} {}", source.url, source.weight));
            } else {
                lines.push(source.url.clone());
            }
        }
        return lines.join("\n");
    }

    if !config.api_url.trim().is_empty() {
        return config.api_url.clone();
    }

    String::new()
}

fn parse_sources(text: &str) -> Vec<Source> {
    let mut sources = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }

        let (url, weight) = if let Some((left, right)) = line.rsplit_once(',') {
            let url = left.trim();
            let weight = right.trim().parse::<u32>().unwrap_or(1);
            (url, weight)
        } else {
            let mut parts = line.split_whitespace();
            let url = parts.next().unwrap_or("").trim();
            let weight = parts
                .next()
                .and_then(|v| v.trim().parse::<u32>().ok())
                .unwrap_or(1);
            (url, weight)
        };

        if url.is_empty() {
            continue;
        }

        sources.push(Source {
            url: url.to_string(),
            weight: weight.max(1),
        });
    }
    sources
}

fn has_favorites(config: &Config) -> bool {
    if config.favorites_weight == 0 {
        return false;
    }
    if !config.favorites_dir.exists() {
        return false;
    }
    match fs::read_dir(&config.favorites_dir) {
        Ok(mut iter) => iter.any(|entry| entry.ok().map(|e| e.path().is_file()).unwrap_or(false)),
        Err(_) => false,
    }
}

fn pick_favorite_file(dir: &Path) -> Option<PathBuf> {
    let mut files = Vec::new();
    let entries = fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_file() {
            files.push(path);
        }
    }
    if files.is_empty() {
        return None;
    }
    let mut rng = rand::thread_rng();
    let idx = rng.gen_range(0..files.len());
    files.into_iter().nth(idx)
}

fn favorite_current(state: Rc<RefCell<AppState>>) {
    let (current, config) = {
        let st = state.borrow();
        (st.last_wallpaper.clone(), st.config.clone())
    };

    let current = match current {
        Some(path) => path,
        None => {
            show_warning("No current wallpaper to favorite.");
            return;
        }
    };

    if current.starts_with(&config.favorites_dir) {
        show_warning("This wallpaper is already in Favorites.");
        return;
    }

    if let Err(err) = fs::create_dir_all(&config.favorites_dir) {
        show_warning(&format!("Failed to create favorites dir: {}", err));
        return;
    }

    let file_name = current
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("favorite-wallpaper");
    let dest = config.favorites_dir.join(file_name);

    if dest.exists() {
        show_warning("Favorite already exists.");
        return;
    }

    if let Err(err) = fs::copy(&current, &dest) {
        show_warning(&format!("Failed to favorite wallpaper: {}", err));
        return;
    }
}
