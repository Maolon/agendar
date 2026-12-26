#![forbid(unsafe_code)]
#![allow(clippy::result_large_err)]

pub mod anchors;
pub mod commands;
pub mod error;
pub mod guard;
pub mod host;
pub mod media;
pub mod native;
pub mod notifications;
pub mod plugins;
pub mod preferences;
pub mod projection;
pub mod setup_locations;
pub mod theme_layout;
pub mod themes;
pub mod tray;
pub mod ui;
pub mod uploads;

use std::sync::Arc;
use std::sync::mpsc;
use std::time::Duration;

use tauri::menu::{MenuBuilder, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{Emitter, Manager, WindowEvent};
use tauri_plugin_positioner::{Position, WindowExt};

use agendar_core::runtime::LocalPaths;

use crate::host::{Host, Origin, SystemWallClock};
use crate::native::{NativeSink, TauriUi, action_of};

pub fn run() {
    let builder = tauri::Builder::default()
        .manage(plugins::serve::MountTable::default())
        .plugin(tauri_plugin_positioner::init())
        .register_asynchronous_uri_scheme_protocol("agendar-media", |ctx, request, responder| {
            match ctx.app_handle().try_state::<commands::HostHandle>() {
                Some(state) => media::serve(Arc::clone(&state.host), request, move |response| {
                    responder.respond(response)
                }),
                None => responder.respond(media::not_found()),
            }
        })
        .register_asynchronous_uri_scheme_protocol("agendar-plugin", |ctx, request, responder| {
            let response = match ctx.app_handle().try_state::<plugins::serve::MountTable>() {
                Some(table) => plugins::serve::respond(
                    &table,
                    &request,
                    plugins::serve::current_policy_platform(),
                ),
                None => plugins::serve::not_found(),
            };
            responder.respond(response);
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_snapshot,
            commands::get_project,
            commands::search,
            commands::prepare_answer,
            commands::answer_decision,
            commands::review_delivery,
            commands::resolve_rescue,
            commands::update_project,
            commands::update_feature,
            commands::drop_steps,
            commands::close_steps,
            commands::reopen_steps,
            commands::track_window,
            commands::set_policy,
            commands::set_rule,
            commands::read_report,
            commands::approve_check,
            commands::run_check,
            commands::set_preferences,
            commands::snooze_need,
            commands::dismiss_need,
            commands::configure_vault,
            commands::get_setup_locations,
            commands::get_local_config,
            commands::get_storage_usage,
            commands::test_notice,
            commands::open_report,
            commands::get_bindings,
            commands::set_binding,
            commands::skill,
            commands::unlink_repo,
            commands::install_local,
            commands::link_repo,
            commands::show_main,
            commands::hide_popover,
            commands::window_chrome,
            commands::set_glass_regions,
            commands::open_preview,
            commands::check_updates,
            commands::open_release,
            commands::open_url,
            commands::mail_file,
            commands::adjust_resource,
            commands::request_point,
            commands::mail_post,
            commands::mail_edit,
            commands::mail_react,
            commands::mail_set_status,
            commands::mail_archive,
            commands::mail_delete,
            commands::mail_mark_read,
            commands::mail_set_tags,
            commands::mail_merge_tags,
            commands::mail_handoff_action,
            commands::report_annotations,
            commands::request_wake,
            commands::get_wake_config,
            commands::list_theme_packs,
            commands::list_standalone_plugins,
            commands::set_plugin_attachment,
            commands::remove_standalone_plugin,
            plugins::mount::mount_theme_plugin,
            plugins::mount::dispose_plugin_mount,
            commands::set_wake_config,
            #[cfg(debug_assertions)]
            plugins::serve::mount_dev_plugin_fixture,
            #[cfg(debug_assertions)]
            plugins::serve::dispose_dev_plugin_fixture,
            #[cfg(debug_assertions)]
            plugins::serve::probe_dev_plugin_ipc,
            #[cfg(debug_assertions)]
            plugins::serve::read_dev_plugin_ipc,
            #[cfg(debug_assertions)]
            plugins::serve::write_dev_plugin_gate,
        ]);
    let application = builder
        .setup(|app| {
            let data_root = resolve_data_root()?;
            let (sender, receiver) = mpsc::channel();
            let native_sink = Arc::new(NativeSink::new(app.handle().clone(), sender));
            let ui = Arc::new(TauriUi::new(app.handle().clone(), Arc::clone(&native_sink)));
            let sink: Arc<dyn crate::notifications::NoticeSink> = native_sink;
            let host = Arc::new(
                Host::new(&data_root, Arc::new(SystemWallClock), ui, Arc::clone(&sink)).map_err(
                    |error| {
                        std::io::Error::other(format!(
                            "Cannot open the Agendar data directory: {}",
                            error.message
                        ))
                    },
                )?,
            );
            app.manage(commands::HostHandle {
                host: Arc::clone(&host),
            });
            install_tray(app)?;
            if let Some(window) = app.get_webview_window("main") {
                let _ = agendar_chrome::prefer_display_rate(&window);
            }
            #[cfg(target_os = "macos")]
            {
                let motion_host = Arc::clone(&host);
                tray::spawn_animator(app.handle().clone(), move || motion_host.motion());
            }
            spawn_watcher(Arc::clone(&host));
            spawn_publisher(Arc::clone(&host));
            spawn_steward(Arc::clone(&host));
            spawn_wake(Arc::clone(&host));
            spawn_peer_sync(Arc::clone(&host));
            #[cfg(target_os = "macos")]
            spawn_icloud_nudge(Arc::clone(&host));
            spawn_notifications(Arc::clone(&host), receiver);
            spawn_update_checker(Arc::clone(&host));
            if let (Ok(cli), Ok(home)) = (
                host::bundled_cli_path(),
                agendar_core::runtime::install::home_dir(),
            ) {
                let _ = agendar_core::runtime::install::refresh_path_copy(&cli, &home);
                let _ = agendar_core::runtime::install::repair_path_link(&cli, &home);
            }
            if host.uploads_supported() {
                spawn_uploads(Arc::clone(&host));
            }
            let early = Arc::clone(&host);
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs(1));
                early.watch_tick("time");
            });
            Ok(())
        })
        .on_window_event(|window, event| match event {
            WindowEvent::CloseRequested { api, .. } if window.label() == "main" => {
                api.prevent_close();
                if let Some(table) = window.try_state::<plugins::serve::MountTable>() {
                    table.clear();
                }
                let _ = window.emit("agendar:plugin-dispose", ());
                hide_main(window);
            }
            WindowEvent::Focused(false) if window.label() == "popover" => {
                let _ = window.hide();
            }
            _ => {}
        })
        .build(tauri::generate_context!())
        .expect("cannot build the Agendar application");

    application.run(|app_handle, event| match event {
        tauri::RunEvent::Exit => {
            if let Some(table) = app_handle.try_state::<plugins::serve::MountTable>() {
                table.clear();
            }
            if let Some(state) = app_handle.try_state::<commands::HostHandle>() {
                state.host.cancel();
            }
        }
        #[cfg(target_os = "macos")]
        tauri::RunEvent::Reopen { .. } => show_main(app_handle),
        _ => {}
    });
}

fn resolve_data_root() -> Result<std::path::PathBuf, Box<dyn std::error::Error>> {
    if let Some(value) = std::env::var_os("AGENDAR_DATA_DIR") {
        return Ok(std::path::PathBuf::from(value));
    }
    LocalPaths::default_data_root().map_err(|error| {
        std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!(
                "Cannot resolve the Agendar data directory: {}",
                error.message()
            ),
        )
        .into()
    })
}

fn install_tray(app: &tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    let open = MenuItem::with_id(app, "open", "Open Agendar", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
    let menu = MenuBuilder::new(app).item(&open).item(&quit).build()?;
    let mut builder = TrayIconBuilder::with_id(tray::TRAY_ID)
        .menu(&menu)
        .show_menu_on_left_click(false)
        .tooltip(tray::tooltip(0, 0));
    let first =
        tray::first_icon().or_else(|| app.default_window_icon().cloned().map(|icon| (icon, false)));
    if let Some((icon, template)) = first {
        builder = builder.icon(icon).icon_as_template(template);
    }
    let tray = builder
        .on_menu_event(|app, event| match event.id.as_ref() {
            "open" => show_main(app),
            "quit" => {
                if let Some(state) = app.try_state::<commands::HostHandle>() {
                    state.host.cancel();
                }
                app.exit(0);
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            let app = tray.app_handle();
            tauri_plugin_positioner::on_tray_event(app, &event);
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                toggle_popover(app);
            }
        })
        .build(app)?;
    app.manage(tray);
    Ok(())
}

pub(crate) fn show_main(app: &tauri::AppHandle) {
    #[cfg(target_os = "macos")]
    let _ = app.set_activation_policy(tauri::ActivationPolicy::Regular);
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
    crate::tray::sync_dock_badge(app);
}

fn hide_main(window: &tauri::Window) {
    let _ = window.hide();
    #[cfg(target_os = "macos")]
    let _ = window
        .app_handle()
        .set_activation_policy(tauri::ActivationPolicy::Accessory);
}

fn toggle_popover(app: &tauri::AppHandle) {
    let Some(popover) = app.get_webview_window("popover") else {
        return;
    };
    if popover.is_visible().unwrap_or(false) {
        let _ = popover.hide();
        return;
    }
    if popover.move_window(Position::TrayCenter).is_err() {
        show_main(app);
        return;
    }
    clamp_to_work_area(&popover);
    let _ = popover.show();
    let _ = popover.set_focus();
}

fn clamp_to_work_area(window: &tauri::WebviewWindow) {
    let Ok(Some(monitor)) = window.current_monitor() else {
        return;
    };
    let area = monitor.work_area();
    let Ok(position) = window.outer_position() else {
        return;
    };
    let Ok(size) = window.outer_size() else {
        return;
    };
    let min_x = area.position.x;
    let min_y = area.position.y;
    let max_x = (area.position.x + area.size.width as i32 - size.width as i32).max(min_x);
    let max_y = (area.position.y + area.size.height as i32 - size.height as i32).max(min_y);
    let clamped_x = position.x.clamp(min_x, max_x);
    let clamped_y = position.y.clamp(min_y, max_y);
    if clamped_x != position.x || clamped_y != position.y {
        let _ = window.set_position(tauri::PhysicalPosition::new(clamped_x, clamped_y));
    }
}

fn spawn_watcher(host: Arc<Host>) {
    std::thread::spawn(move || {
        let mut current: Option<(std::path::PathBuf, agendar_core::runtime::VaultWatch)> = None;
        let mut next_reconcile = std::time::Instant::now() + Duration::from_secs(60);
        while !host.is_shutdown() {
            let Some(root) = host.current_vault_root() else {
                current = None;
                std::thread::sleep(Duration::from_secs(1));
                continue;
            };
            if current.as_ref().map(|(path, _)| path) != Some(&root) {
                current = host.start_watch(&root).map(|watch| (root.clone(), watch));
            }
            let Some((_, watch)) = current.as_ref() else {
                std::thread::sleep(Duration::from_secs(1));
                continue;
            };
            let (outcome, changes) = watch.wait_changes(Duration::from_secs(5));
            match outcome {
                agendar_core::runtime::WaitOutcome::Changed => {
                    host.watch_changed(&changes);
                    next_reconcile = std::time::Instant::now() + Duration::from_secs(60);
                }
                agendar_core::runtime::WaitOutcome::TimedOut => {
                    if std::time::Instant::now() >= next_reconcile {
                        host.watch_tick("time");
                        next_reconcile = std::time::Instant::now() + Duration::from_secs(60);
                    }
                }
                agendar_core::runtime::WaitOutcome::Closed => current = None,
            }
        }
    });
}

fn spawn_publisher(host: Arc<Host>) {
    std::thread::spawn(move || {
        while !host.is_shutdown() {
            if !host.wait_for_publish(Duration::from_secs(5)) {
                continue;
            }
            if !host.publish_pending() {
                std::thread::sleep(Duration::from_millis(250));
            }
        }
    });
}

fn spawn_uploads(host: Arc<Host>) {
    std::thread::spawn(move || {
        while !host.is_shutdown() {
            host.wait_for_uploads(Duration::from_secs(5));
            host.uploads_tick();
        }
    });
}

fn spawn_steward(host: Arc<Host>) {
    std::thread::spawn(move || {
        while !host.is_shutdown() {
            host.steward_tick();
            std::thread::sleep(Duration::from_secs(30));
        }
    });
}

fn spawn_wake(host: Arc<Host>) {
    std::thread::spawn(move || {
        while !host.is_shutdown() {
            host.wake_tick();
            std::thread::sleep(Duration::from_secs(5));
        }
    });
}

const PEER_RETRY_AFTER_FAILURE: Duration = Duration::from_secs(60);

fn spawn_peer_sync(host: Arc<Host>) {
    std::thread::spawn(move || {
        let mut active: Option<(String, agendar_peer::daemon::PeerDaemon)> = None;
        let mut retry_after: Option<std::time::Instant> = None;
        while !host.is_shutdown() {
            if let Some(service) = host.service_snapshot() {
                let vault_id = service.vault().id().as_str().to_owned();
                let should_run = agendar_peer::config::PeerConfig::load(service.local())
                    .map(|cfg| cfg.enabled)
                    .unwrap_or(false)
                    && agendar_peer::config::PeerStore::load(service.local())
                        .map(|store| !store.is_empty())
                        .unwrap_or(false);
                let waiting = retry_after.is_some_and(|at| std::time::Instant::now() < at);
                if !should_run {
                    active = None;
                    retry_after = None;
                } else if !waiting
                    && active.as_ref().map(|(id, _)| id.as_str()) != Some(vault_id.as_str())
                {
                    active = None;
                    match agendar_peer::daemon::PeerDaemon::start_if_enabled(
                        service.local(),
                        service.vault().clone(),
                        service.host().clone(),
                    ) {
                        Ok(Some(daemon)) => {
                            active = Some((vault_id, daemon));
                            retry_after = None;
                        }
                        Ok(None) => {}
                        Err(_) => {
                            retry_after =
                                Some(std::time::Instant::now() + PEER_RETRY_AFTER_FAILURE);
                        }
                    }
                }
            } else {
                active = None;
            }
            host.set_peer_dirty(active.as_ref().map(|(_, daemon)| daemon.dirty_handle()));
            std::thread::sleep(Duration::from_secs(5));
        }
        host.set_peer_dirty(None);
        drop(active);
    });
}

#[cfg(target_os = "macos")]
fn spawn_icloud_nudge(host: Arc<Host>) {
    std::thread::spawn(move || {
        let mut next = std::time::Instant::now() + crate::host::icloud::NUDGE_INTERVAL;
        while !host.is_shutdown() {
            std::thread::sleep(Duration::from_secs(1));
            if std::time::Instant::now() < next {
                continue;
            }
            let _ = host.icloud_nudge_tick();
            next = std::time::Instant::now() + crate::host::icloud::NUDGE_INTERVAL;
        }
    });
}

fn spawn_update_checker(host: Arc<Host>) {
    std::thread::spawn(move || {
        let mut next = std::time::Instant::now() + Duration::from_secs(15);
        while !host.is_shutdown() {
            if std::time::Instant::now() >= next {
                host.background_update_check();
                host.background_price_refresh();
                next = std::time::Instant::now() + agendar_core::update::CHECK_INTERVAL;
            }
            std::thread::sleep(Duration::from_secs(5));
        }
    });
}

fn spawn_notifications(host: Arc<Host>, receiver: mpsc::Receiver<agendar_notify::NoticeEvent>) {
    std::thread::spawn(move || {
        while let Ok(event) = receiver.recv() {
            if host.is_shutdown() {
                break;
            }
            host.handle_notice(event.id.as_str(), action_of(event.action), Origin::Live);
        }
    });
}

pub fn emit_health(app: &tauri::AppHandle, health: &str, diagnostics: serde_json::Value) {
    let _ = app.emit(
        "agendar://health",
        serde_json::json!({"v": 1, "health": health, "diagnostics": diagnostics}),
    );
}
