// No extra console window next to the terminal on Windows.
#![cfg_attr(windows, windows_subsystem = "windows")]

mod app;
mod blocks;
mod clipboard;
mod config;
mod draw;
mod font;
mod git;
mod graphics;
mod input;
mod layout;
mod links;
mod pane;
mod platform;
mod renderer;
mod scanner;
mod shortcuts;
mod sidebar;
mod ui;

use winit::event_loop::EventLoop;

use crate::pane::UserEvent;

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn,alphaterm=info")).init();

    let mut args = std::env::args().skip(1);
    let mut script = None;
    let mut profile: Option<String> = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--print-config" => {
                print!("{}", config::DEFAULT_CONFIG);
                return;
            },
            "--version" | "-V" => {
                println!("alphaterm {}", env!("CARGO_PKG_VERSION"));
                return;
            },
            "--help" | "-h" => {
                println!(
                    "alphaterm {}\n\nUsage: alphaterm [--profile NAME] [SCRIPT]\n       alphaterm --print-config | --list-profiles | --version\n\nSCRIPT is run in a new window, in its own folder.\n--profile starts this window with a [profiles.NAME] section of the config.\nConfig: {}",
                    env!("CARGO_PKG_VERSION"),
                    config::config_path().display()
                );
                return;
            },
            "--list-profiles" => {
                let cfg = config::load(None);
                for name in &cfg.profile_names {
                    let mark = if *name == cfg.profile { "*" } else { " " };
                    println!("{mark} {name}");
                }
                return;
            },
            "--profile" => match args.next() {
                Some(name) => profile = Some(name),
                None => {
                    eprintln!("--profile needs a name");
                    std::process::exit(2);
                },
            },
            other if other.starts_with("--profile=") => profile = Some(other["--profile=".len()..].to_string()),
            other if !other.starts_with('-') && script.is_none() => {
                let path = std::path::Path::new(other);
                match path.canonicalize() {
                    Ok(path) if path.is_file() => script = Some(path),
                    _ => {
                        eprintln!("Not a file: {other}");
                        std::process::exit(2);
                    },
                }
            },
            other => {
                eprintln!("Unknown argument: {other}");
                std::process::exit(2);
            },
        }
    }

    let mut config = config::load(profile.as_deref());
    if let Some(name) = profile.as_deref().filter(|n| !n.is_empty() && config.profile.is_empty()) {
        let known = if config.profile_names.is_empty() { "none".to_string() } else { config.profile_names.join(", ") };
        eprintln!("Unknown profile {name:?} (profiles: {known})");
        std::process::exit(2);
    }
    // Keep the canonical spelling, e.g. for --profile work matching [profiles.Work].
    let profile = profile.map(|_| config.profile.clone());
    if let Ok(backend) = std::env::var("ALPHATERM_GPU_BACKEND") {
        config.gpu_backend = backend;
    }
    let event_loop = match EventLoop::<UserEvent>::with_user_event().build() {
        Ok(el) => el,
        Err(err) => {
            eprintln!("Failed to open a window: {err}");
            std::process::exit(1);
        },
    };
    let mut app = app::App::new(config, event_loop.create_proxy(), script, profile);
    if let Err(err) = event_loop.run_app(&mut app) {
        eprintln!("Event loop error: {err}");
        std::process::exit(1);
    }
}
