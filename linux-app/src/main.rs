mod ipc_client;
mod l10n;
mod launcher;
mod settings;
mod shortcut;
mod tray;
mod ui_prefs;

use crate::ipc_client::{DaemonClient, mcp_config_json};
use crate::l10n::{L10n, TierFilter, UiSearchMode};
use crate::launcher::LauncherWindow;
use crate::settings::{SettingsCallbacks, SettingsWindow};
use crate::tray::{BetterIndexTray, TrayCommand, spawn_tray};
use crate::ui_prefs::{AppLanguage, UiPrefs};
use betterindex::actions;
use betterindex::models::{ChangeEvent, IndexStatus};
use gtk4::gdk;
use gtk4::gio;
use gtk4::glib;
use gtk4::prelude::*;
use ksni::Handle;
use libadwaita as adw;
use std::cell::RefCell;
use std::rc::Rc;

const APP_ID: &str = "com.betterindex.app";

const APP_CSS: &str = r#"
.bi-launcher-window {
    background-color: transparent;
}
.bi-launcher-card {
    background-color: @window_bg_color;
    border-radius: 14px;
    border: 1px solid alpha(@window_fg_color, 0.16);
}
.bi-search-entry {
    font-size: 18px;
    background: transparent;
    box-shadow: none;
    outline: none;
    padding: 2px 0;
}
.bi-latency-pill {
    font-family: monospace;
    font-size: 11px;
    padding: 2px 8px;
    border-radius: 999px;
    background-color: alpha(@window_fg_color, 0.08);
    color: alpha(@window_fg_color, 0.72);
}
.bi-pill {
    padding: 2px 9px;
    min-height: 24px;
    border-radius: 999px;
    font-size: 11.5px;
}
.bi-pill-active {
    background-color: alpha(@accent_bg_color, 0.22);
    color: @accent_color;
    font-weight: 600;
}
.bi-tier-hot-active {
    background-color: rgba(249, 115, 22, 0.20);
    color: #f97316;
    font-weight: 700;
}
.bi-tier-warm-active {
    background-color: rgba(217, 119, 6, 0.20);
    color: #d97706;
    font-weight: 700;
}
.bi-tier-cold-active {
    background-color: rgba(59, 130, 246, 0.20);
    color: #3b82f6;
    font-weight: 700;
}
.bi-status-dot {
    border-radius: 999px;
    min-width: 8px;
    min-height: 8px;
}
.bi-dot-green { background-color: #22c55e; }
.bi-dot-blue  { background-color: #3b82f6; }
.bi-dot-red   { background-color: #ef4444; }
.bi-results-list {
    background: transparent;
}
.bi-hit-row {
    border-radius: 8px;
    margin-bottom: 2px;
}
.bi-row-name {
    font-weight: 600;
    font-size: 13px;
}
.bi-tier-badge {
    font-size: 9px;
    font-weight: 700;
    padding: 1px 6px;
    border-radius: 999px;
}
.bi-badge-hot  { background-color: rgba(249, 115, 22, 0.16); color: #f97316; }
.bi-badge-warm { background-color: rgba(217, 119, 6, 0.16);  color: #d97706; }
.bi-badge-cold { background-color: rgba(59, 130, 246, 0.16); color: #3b82f6; }
.bi-match-badge {
    font-size: 10px;
    padding: 1px 6px;
    border-radius: 999px;
    background-color: alpha(@window_fg_color, 0.08);
}
.bi-event-badge {
    font-size: 10px;
    font-weight: 700;
    padding: 2px 6px;
    border-radius: 5px;
    color: white;
}
.bi-ev-created  { background-color: #16a34a; }
.bi-ev-modified { background-color: #2563eb; }
.bi-ev-deleted  { background-color: #dc2626; }
.bi-ev-renamed  { background-color: #ea580c; }
.bi-snippet {
    opacity: 0.85;
}
.bi-action-btn {
    padding: 4px 10px;
    min-height: 26px;
    font-size: 11.5px;
}
.bi-preview-box {
    border-radius: 8px;
    border: 1px solid alpha(@window_fg_color, 0.12);
    background-color: alpha(@window_fg_color, 0.04);
}
.bi-preview-text {
    font-size: 11px;
    background: transparent;
}
.bi-keycap {
    font-family: monospace;
    font-size: 10px;
    font-weight: 700;
    padding: 1px 5px;
    border-radius: 4px;
    background-color: alpha(@window_fg_color, 0.09);
}
.bi-role-banner {
    padding: 9px 12px;
    border-radius: 8px;
    background-color: alpha(@accent_bg_color, 0.10);
}
.bi-tool-chip {
    padding: 8px 10px;
    border-radius: 8px;
    background-color: alpha(@window_fg_color, 0.05);
}
"#;

struct AppRuntime {
    launcher: LauncherWindow,
    settings: SettingsWindow,
    _tray_handle: Option<Handle<BetterIndexTray>>,
    _hold_guard: gio::ApplicationHoldGuard,
}

fn load_css() {
    let provider = gtk4::CssProvider::new();
    provider.load_from_data(APP_CSS);
    if let Some(display) = gdk::Display::default() {
        gtk4::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }
}

fn print_help() {
    println!(
        "BetterIndex Linux Desktop App (GTK4 + libadwaita)\n\n\
         Usage: betterindex-app [OPTIONS]\n\n\
         Options:\n\
           --toggle      Toggle the Quick Launcher window (bind to GNOME shortcut)\n\
           --settings    Open the Settings window\n\
           --recent      Open the Quick Launcher in Recent Changes mode\n\
           --background  Start minimized to system tray (for login autostart)\n\
           --quit        Quit the running BetterIndex app\n\
           -v, --version Print version\n\
           -h, --help    Print this help message"
    );
}

fn main() -> glib::ExitCode {
    let raw_args: Vec<String> = std::env::args().collect();
    if raw_args.iter().any(|a| a == "--help" || a == "-h") {
        print_help();
        return glib::ExitCode::SUCCESS;
    }
    if raw_args.iter().any(|a| a == "--version" || a == "-v") {
        println!("betterindex-app {}", env!("CARGO_PKG_VERSION"));
        return glib::ExitCode::SUCCESS;
    }

    let app = adw::Application::builder()
        .application_id(APP_ID)
        .flags(gio::ApplicationFlags::HANDLES_COMMAND_LINE)
        .build();

    let runtime: Rc<RefCell<Option<AppRuntime>>> = Rc::new(RefCell::new(None));

    {
        let runtime = Rc::clone(&runtime);
        app.connect_startup(move |app| {
            load_css();

            let prefs = Rc::new(RefCell::new(UiPrefs::load()));
            let client = DaemonClient::new();
            let hold_guard = app.hold();

            let (tray_tx, tray_rx) = async_channel::unbounded::<TrayCommand>();
            let tray_handle = spawn_tray(
                tray_tx,
                prefs.borrow().language,
                prefs.borrow().shortcut.clone(),
            );

            // Create Settings & Launcher windows
            let settings_cell: Rc<RefCell<Option<SettingsWindow>>> = Rc::new(RefCell::new(None));
            let launcher_cell: Rc<RefCell<Option<LauncherWindow>>> = Rc::new(RefCell::new(None));

            let on_open_settings: Rc<dyn Fn()> = {
                let settings_cell = Rc::clone(&settings_cell);
                Rc::new(move || {
                    if let Some(ref s) = *settings_cell.borrow() {
                        s.present();
                    }
                })
            };

            let launcher = LauncherWindow::new(
                app,
                client.clone(),
                prefs.borrow().language,
                on_open_settings,
            );
            *launcher_cell.borrow_mut() = Some(launcher.clone());

            let settings = SettingsWindow::new(
                app,
                client.clone(),
                Rc::clone(&prefs),
                SettingsCallbacks {
                    on_language_changed: {
                        let launcher_cell = Rc::clone(&launcher_cell);
                        let tray_handle = tray_handle.clone();
                        Rc::new(move |new_lang: AppLanguage| {
                            if let Some(ref l) = *launcher_cell.borrow() {
                                l.set_language(new_lang);
                            }
                            if let Some(ref th) = tray_handle {
                                th.update(|t| t.lang = new_lang);
                            }
                        })
                    },
                    on_shortcut_changed: {
                        let tray_handle = tray_handle.clone();
                        Rc::new(move |new_sc: String| {
                            if let Some(ref th) = tray_handle {
                                th.update(|t| t.shortcut = new_sc.clone());
                            }
                        })
                    },
                    on_status_updated: {
                        let launcher_cell = Rc::clone(&launcher_cell);
                        let tray_handle = tray_handle.clone();
                        Rc::new(move |st: IndexStatus| {
                            if let Some(ref l) = *launcher_cell.borrow() {
                                l.apply_status(Some(st.clone()), true);
                            }
                            if let Some(ref th) = tray_handle {
                                th.update(|t| {
                                    t.status = Some(st.clone());
                                    t.daemon_connected = true;
                                });
                            }
                        })
                    },
                },
            );
            *settings_cell.borrow_mut() = Some(settings.clone());

            // Bridge tray commands into the GTK main loop
            {
                let app_weak = app.downgrade();
                let launcher = launcher.clone();
                let settings = settings.clone();
                let client = client.clone();
                let prefs = Rc::clone(&prefs);
                glib::MainContext::default().spawn_local(async move {
                    while let Ok(cmd) = tray_rx.recv().await {
                        let l10n = L10n::from_pref(prefs.borrow().language);
                        match cmd {
                            TrayCommand::OpenLauncherAll => {
                                launcher.present_with_state(
                                    Some(UiSearchMode::All),
                                    Some(TierFilter::All),
                                );
                            }
                            TrayCommand::OpenLauncherTier(tier) => {
                                launcher.present_with_state(
                                    Some(UiSearchMode::All),
                                    Some(TierFilter::from_tier(tier)),
                                );
                            }
                            TrayCommand::OpenLauncherRecent => {
                                launcher.present_with_state(
                                    Some(UiSearchMode::Recent),
                                    Some(TierFilter::All),
                                );
                            }
                            TrayCommand::OpenSettings => {
                                settings.present();
                            }
                            TrayCommand::ReindexAll => {
                                let c = client.clone();
                                std::thread::spawn(move || {
                                    let _ = c.reindex(None, false);
                                });
                                launcher.show_toast(l10n.toast_reindex_all_started());
                            }
                            TrayCommand::CopyMcpConfig => {
                                if let Some(display) = gdk::Display::default() {
                                    display.clipboard().set_text(&mcp_config_json());
                                    launcher.show_toast(l10n.toast_mcp_copied());
                                }
                            }
                            TrayCommand::RevealPath(path) => {
                                let _ = actions::reveal_in_finder(&path);
                            }
                            TrayCommand::Quit => {
                                if let Some(app) = app_weak.upgrade() {
                                    app.quit();
                                }
                            }
                        }
                    }
                });
            }

            // Initial daemon bootstrap + periodic status/recent polling
            {
                let client_boot = client.clone();
                let launcher_boot = launcher.clone();
                let tray_boot = tray_handle.clone();
                let (tx, rx) =
                    async_channel::bounded::<(bool, Option<IndexStatus>, Vec<ChangeEvent>)>(1);
                std::thread::spawn(move || {
                    let connected = client_boot.ensure_daemon_running();
                    let status = if connected {
                        client_boot.status().ok()
                    } else {
                        None
                    };
                    let recent = if connected {
                        client_boot
                            .recent_changes(10, TierFilter::All)
                            .unwrap_or_default()
                    } else {
                        Vec::new()
                    };
                    let _ = tx.send_blocking((connected, status, recent));
                });

                glib::MainContext::default().spawn_local(async move {
                    if let Ok((connected, status, recent)) = rx.recv().await {
                        launcher_boot.apply_status(status.clone(), connected);
                        if let Some(ref th) = tray_boot {
                            th.update(|t| {
                                t.daemon_connected = connected;
                                t.status = status.clone();
                                t.recent = recent.clone();
                            });
                        }
                    }
                });
            }

            // Background status poll every 6 seconds
            {
                let client_poll = client.clone();
                let launcher_poll = launcher.clone();
                let tray_poll = tray_handle.clone();
                glib::timeout_add_seconds_local(6, move || {
                    let client = client_poll.clone();
                    let launcher = launcher_poll.clone();
                    let tray = tray_poll.clone();
                    let (tx, rx) =
                        async_channel::bounded::<(bool, Option<IndexStatus>, Vec<ChangeEvent>)>(1);
                    std::thread::spawn(move || {
                        match client.status() {
                            Ok(st) => {
                                let recent = client
                                    .recent_changes(10, TierFilter::All)
                                    .unwrap_or_default();
                                let _ = tx.send_blocking((true, Some(st), recent));
                            }
                            Err(_) => {
                                let _ = tx.send_blocking((false, None, Vec::new()));
                            }
                        }
                    });
                    glib::MainContext::default().spawn_local(async move {
                        if let Ok((connected, status, recent)) = rx.recv().await {
                            launcher.apply_status(status.clone(), connected);
                            if let Some(ref th) = tray {
                                th.update(|t| {
                                    t.daemon_connected = connected;
                                    t.status = status.clone();
                                    if !recent.is_empty() {
                                        t.recent = recent.clone();
                                    }
                                });
                            }
                        }
                    });
                    glib::ControlFlow::Continue
                });
            }

            *runtime.borrow_mut() = Some(AppRuntime {
                launcher,
                settings,
                _tray_handle: tray_handle,
                _hold_guard: hold_guard,
            });
        });
    }

    // Handle CLI arguments on primary OR remote instance (enables <10ms Wayland/X11 shortcut toggle!)
    {
        let runtime = Rc::clone(&runtime);
        app.connect_command_line(move |app, cmdline| {
            let args: Vec<String> = cmdline
                .arguments()
                .into_iter()
                .filter_map(|a| a.into_string().ok())
                .collect();

            let has = |flag: &str| args.iter().any(|a| a == flag);

            if has("--help") || has("-h") {
                print_help();
                return glib::ExitCode::SUCCESS.into();
            }

            if has("--quit") {
                app.quit();
                return glib::ExitCode::SUCCESS.into();
            }

            if let Some(ref rt) = *runtime.borrow() {
                if has("--settings") {
                    rt.settings.present();
                } else if has("--recent") {
                    rt.launcher
                        .present_with_state(Some(UiSearchMode::Recent), Some(TierFilter::All));
                } else if has("--toggle") {
                    rt.launcher.toggle();
                } else if has("--background") {
                    // Keep running silently in tray
                } else {
                    rt.launcher.present_with_state(None, None);
                }
            }

            glib::ExitCode::SUCCESS.into()
        });
    }

    app.run()
}
