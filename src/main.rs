#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(windows)]
#[macro_use]
mod i18n;
#[cfg(windows)]
#[macro_use]
mod error_log;
#[cfg(windows)]
mod art;
#[cfg(windows)]
mod battle;
#[cfg(windows)]
mod card_hover;
#[cfg(windows)]
mod companion;
#[cfg(windows)]
mod compositions;
#[cfg(windows)]
mod hero_advice;
#[cfg(windows)]
mod hero_log;
#[cfg(windows)]
mod hero_stats;
#[cfg(windows)]
mod history;
#[cfg(windows)]
mod hud;
#[cfg(windows)]
mod knowledge;
#[cfg(windows)]
mod library;
#[cfg(windows)]
mod log_config;
#[cfg(windows)]
mod manacost;
#[cfg(windows)]
mod meta_ui;
#[cfg(windows)]
mod minion_meta;
#[cfg(windows)]
mod native_markers;
#[cfg(windows)]
mod ocr;
#[cfg(windows)]
mod overlay;
#[cfg(windows)]
mod planner;
#[cfg(windows)]
mod purchase;
#[cfg(windows)]
mod recruit;
#[cfg(windows)]
mod settings;
#[cfg(windows)]
mod shortcut;
#[cfg(windows)]
mod spatial;
#[cfg(windows)]
mod stats_http;
#[cfg(windows)]
mod strength;
#[cfg(windows)]
mod tavern;
#[cfg(windows)]
mod tavern_compass;
#[cfg(windows)]
mod timewarp;
#[cfg(windows)]
mod tray;
#[cfg(windows)]
mod tribes;
#[cfg(windows)]
mod updates;
#[cfg(windows)]
mod widgets;
#[cfg(windows)]
mod windows;

#[cfg(windows)]
fn main() -> eframe::Result {
    // Older installers use this command to enable logging without launching the HUD.
    if std::env::args_os().skip(1).eq(["--enable-power-log"]) {
        std::process::exit(match log_config::enable_power_log() {
            Ok(false) => 0,
            Ok(true) => 10, // Setup can suggest restarting an already running game.
            Err(_) => 1,
        });
    }
    error_log::init();
    shortcut::on_startup();
    overlay::run().inspect_err(|error| log_error!("Could not start the overlay: {error}"))
}

#[cfg(not(windows))]
fn main() {
    eprintln!("Rollbert requires Windows.");
    std::process::exit(1);
}
