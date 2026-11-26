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
    if let Some(arg) = args.next() {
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
                    "alphaterm {}\n\nUsage: alphaterm [SCRIPT | --print-config | --version]\n\nSCRIPT is run in a new window, in its own folder.\nConfig: {}",
                    env!("CARGO_PKG_VERSION"),
                    config::config_path().display()
                );
                return;
            },
            other if !other.starts_with('-') => {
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

    let mut config = config::load();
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
    let mut app = app::App::new(config, event_loop.create_proxy(), script);
    if let Err(err) = event_loop.run_app(&mut app) {
        eprintln!("Event loop error: {err}");
        std::process::exit(1);
    }
}
