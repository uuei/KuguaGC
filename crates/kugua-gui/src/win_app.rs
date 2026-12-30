//! Native Windows 11 WebView2 host (`tao` + `wry` + `rfd` + `kugua-tray`).
//! Zero `unsafe` code: custom protocol `http://kuguagc.localhost/` serves embedded `ui/dist`,
//! frameless titlebar controls route cleanly through `tao::window::Window`, and closing hides
//! silently to the Windows system tray while background EcoQoS/Auto-Trim stays active.

use crate::assets::resolve_asset;
use crate::controller::{BackendBridge, GuiController, HostCallbacks};
use anyhow::Context;
use kugua_domain::config::AppPaths;
use kugua_domain::types::MemoryTrimMode;
use kugua_ipc::{IpcCommand, IpcResult};
use kugua_tray::{NativeTray, TrayAction};
use serde::Deserialize;
use serde_json::{json, Value};
use std::borrow::Cow;
use std::path::PathBuf;
use std::sync::Arc;
use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy};
use tao::window::{Icon, Window, WindowBuilder};
use wry::http::header::CONTENT_TYPE;
use wry::http::Response;
use wry::{WebContext, WebView, WebViewBuilder};

enum UserEvent {
    EvalJs(String),
    WindowAction(String),
    TrayWake,
    ActivateWindow,
}

#[derive(Deserialize)]
struct RpcRequest {
    id: u64,
    method: String,
    #[serde(default)]
    params: Value,
}

struct WinHostCallbacks {
    proxy: EventLoopProxy<UserEvent>,
}

impl HostCallbacks for WinHostCallbacks {
    fn emit_event(&self, event: &str, payload: Value) {
        let envelope = json!({
            "event": event,
            "payload": payload,
        });
        if let Ok(serialized) = serde_json::to_string(&envelope) {
            let js = format!("window.__kuguaEvent && window.__kuguaEvent({serialized});");
            let _ = self.proxy.send_event(UserEvent::EvalJs(js));
        }
    }

    fn pick_folder(&self, title: Option<&str>) -> Option<String> {
        let mut dialog = rfd::FileDialog::new();
        if let Some(t) = title {
            dialog = dialog.set_title(t);
        }
        dialog
            .pick_folder()
            .map(|p| p.to_string_lossy().into_owned())
    }

    fn window_action(&self, action: &str) {
        let _ = self
            .proxy
            .send_event(UserEvent::WindowAction(action.to_string()));
    }
}

fn build_webview_with_context(
    window: &Window,
    data_dir: PathBuf,
    background: Option<(u8, u8, u8, u8)>,
    ipc_ctrl: Arc<GuiController>,
    ipc_proxy: EventLoopProxy<UserEvent>,
) -> anyhow::Result<(WebView, WebContext)> {
    let _ = std::fs::create_dir_all(&data_dir);
    let mut web_context = WebContext::new(Some(data_dir.clone()));

    let mut builder = WebViewBuilder::new_with_web_context(&mut web_context);
    if let Some(bg) = background {
        builder = builder.with_background_color(bg);
    }

    let webview = builder
        .with_custom_protocol("kuguagc".into(), |_webview_id, request| {
            let path = request.uri().path();
            match resolve_asset(path) {
                Some((bytes, mime)) => Response::builder()
                    .status(200)
                    .header(CONTENT_TYPE, mime)
                    .body(Cow::Owned(bytes))
                    .unwrap_or_else(|_| Response::new(Cow::Borrowed(&[] as &[u8]))),
                None => Response::builder()
                    .status(404)
                    .header(CONTENT_TYPE, "text/plain; charset=utf-8")
                    .body(Cow::Borrowed(b"Not Found" as &[u8]))
                    .unwrap_or_else(|_| Response::new(Cow::Borrowed(&[] as &[u8]))),
            }
        })
        .with_url("http://kuguagc.localhost/")
        .with_ipc_handler(move |req| {
            let body = req.body().clone();
            let ctrl = Arc::clone(&ipc_ctrl);
            let reply_proxy = ipc_proxy.clone();
            let _ = std::thread::Builder::new()
                .name("kugua-wv-rpc".to_string())
                .spawn(move || {
                    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
                        let parsed: Result<RpcRequest, _> = serde_json::from_str(&body);
                        let reply = match parsed {
                            Ok(rpc) => match ctrl.handle_rpc(&rpc.method, rpc.params) {
                                Ok(data) => json!({ "id": rpc.id, "ok": true, "data": data }),
                                Err(err) => json!({ "id": rpc.id, "ok": false, "error": err }),
                            },
                            Err(e) => {
                                tracing::warn!("Invalid WebView IPC payload: {e}");
                                return;
                            }
                        };
                        if let Ok(serialized) = serde_json::to_string(&reply) {
                            let js = format!(
                                "window.__kuguaReply && window.__kuguaReply({serialized});"
                            );
                            let _ = reply_proxy.send_event(UserEvent::EvalJs(js));
                        }
                    }));
                });
        })
        .build(window)
        .with_context(|| {
            format!(
                "WebView2 initialization failed (userDataFolder={})",
                data_dir.display()
            )
        })?;

    Ok((webview, web_context))
}

pub fn run(
    backend: BackendBridge,
    start_minimized: bool,
    instance_guard: kugua_sys::SingleInstanceGuard,
) -> anyhow::Result<()> {
    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();

    let host: Arc<dyn HostCallbacks> = Arc::new(WinHostCallbacks {
        proxy: proxy.clone(),
    });
    let controller = GuiController::new(backend, host);
    let initial_cfg = controller.current_config();

    let mut wb = WindowBuilder::new()
        .with_title("KuguaGC")
        .with_decorations(false)
        .with_inner_size(LogicalSize::new(1240.0, 800.0))
        .with_min_inner_size(LogicalSize::new(960.0, 620.0))
        // Keep hidden until WebView2 initializes cleanly so users never see a blank flash.
        .with_visible(false);

    if let Some((rgba, w, h)) = kugua_tray::decode_app_window_icon_rgba() {
        if let Ok(icon) = Icon::from_rgba(rgba, w, h) {
            wb = wb.with_window_icon(Some(icon));
        }
    }

    let window = wb
        .build(&event_loop)
        .context("Failed to create KuguaGC native desktop window")?;
    let initial_dark = initial_cfg.theme == kugua_domain::types::UiTheme::Dark;
    {
        use tao::platform::windows::WindowExtWindows;
        kugua_sys::apply_win11_frameless_dwm(window.hwnd(), initial_dark);
    }

    let tray_proxy = proxy.clone();
    let mut tray = NativeTray::new(
        initial_cfg.language,
        Some(Arc::new(move || {
            let _ = tray_proxy.send_event(UserEvent::TrayWake);
        })),
    )
    .ok();

    let initial_bg = match initial_cfg.theme {
        kugua_domain::types::UiTheme::Dark => (9, 9, 11, 255),
        kugua_domain::types::UiTheme::Jade => (240, 244, 240, 255),
        kugua_domain::types::UiTheme::Light => (247, 247, 249, 255),
    };

    let primary_wv_dir = AppPaths::webview_data_dir(kugua_sys::is_current_process_elevated());
    let (webview, _web_context) = match build_webview_with_context(
        &window,
        primary_wv_dir.clone(),
        Some(initial_bg),
        Arc::clone(&controller),
        proxy.clone(),
    ) {
        Ok(ok) => ok,
        Err(primary_err) => {
            tracing::warn!(
                "Primary WebView2 init failed ({primary_err:#}); retrying with isolated temp userDataFolder."
            );
            let fallback_dir =
                std::env::temp_dir().join(format!("KuguaGC-WebView2-{}", std::process::id()));
            build_webview_with_context(
                &window,
                fallback_dir,
                None,
                Arc::clone(&controller),
                proxy.clone(),
            )
            .map_err(|fallback_err| {
                anyhow::anyhow!(
                    "Primary WebView2 error: {primary_err:#}\nFallback WebView2 error: {fallback_err:#}"
                )
            })?
        }
    };

    let activate_proxy = proxy.clone();
    let replace_proxy = proxy.clone();
    instance_guard.start_watchers(
        Arc::new(move || {
            let _ = activate_proxy.send_event(UserEvent::ActivateWindow);
        }),
        Arc::new(move || {
            let _ =
                replace_proxy.send_event(UserEvent::WindowAction("exit_and_restore".to_string()));
        }),
    );
    let mut instance_guard_slot = Some(instance_guard);

    if !start_minimized {
        window.set_visible(true);
        window.set_focus();
    }

    let exit_app_cleanly = |window: &tao::window::Window,
                            tray: &mut Option<NativeTray>,
                            guard: &mut Option<kugua_sys::SingleInstanceGuard>,
                            controller: &Arc<GuiController>,
                            control_flow: &mut ControlFlow| {
        window.set_visible(false);
        // Drop the tray icon immediately so Windows removes it cleanly (no ghost tray icon).
        let _ = tray.take();
        // Release single-instance mutex before exit so elevated relaunch takes over instantaneously.
        let _ = guard.take();
        // Restore managed EcoQoS / suspended processes and cancel scans with a strict 1.2s bound.
        controller.shutdown_bounded(std::time::Duration::from_millis(1200));
        *control_flow = ControlFlow::Exit;
        // Explicitly terminate so WebView2 COM / detached worker threads can never pin KuguaGC.exe alive.
        std::process::exit(0);
    };

    event_loop.run(move |event, _, control_flow| {
        let _keep_context_alive = &_web_context;
        *control_flow = ControlFlow::Wait;

        match event {
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                // OS-level WM_CLOSE (e.g., taskbar right-click -> Close or Alt+F4) exits cleanly;
                // clicking the in-app close button still sends `close_to_tray` to stay resident.
                exit_app_cleanly(
                    &window,
                    &mut tray,
                    &mut instance_guard_slot,
                    &controller,
                    control_flow,
                );
            }
            Event::UserEvent(UserEvent::ActivateWindow) => {
                window.set_visible(true);
                window.set_minimized(false);
                window.set_focus();
                use tao::platform::windows::WindowExtWindows;
                kugua_sys::bring_window_to_foreground(window.hwnd());
            }
            Event::UserEvent(UserEvent::EvalJs(script)) => {
                let _ = webview.evaluate_script(&script);
            }
            Event::UserEvent(UserEvent::WindowAction(action)) => match action.as_str() {
                "drag" => {
                    let _ = window.drag_window();
                }
                "minimize" => {
                    window.set_minimized(true);
                }
                "toggle_maximize" => {
                    window.set_maximized(!window.is_maximized());
                }
                "theme_dark" => {
                    use tao::platform::windows::WindowExtWindows;
                    kugua_sys::apply_win11_frameless_dwm(window.hwnd(), true);
                }
                "theme_light" => {
                    use tao::platform::windows::WindowExtWindows;
                    kugua_sys::apply_win11_frameless_dwm(window.hwnd(), false);
                }
                "close_to_tray" => {
                    if tray.as_ref().is_some_and(NativeTray::is_real_tray) {
                        window.set_visible(false);
                    } else {
                        exit_app_cleanly(
                            &window,
                            &mut tray,
                            &mut instance_guard_slot,
                            &controller,
                            control_flow,
                        );
                    }
                }
                "exit_and_restore" => {
                    exit_app_cleanly(
                        &window,
                        &mut tray,
                        &mut instance_guard_slot,
                        &controller,
                        control_flow,
                    );
                }
                _ => {}
            },
            Event::UserEvent(UserEvent::TrayWake) => {
                let mut should_exit = false;
                if let Some(ref mut t) = tray {
                    while let Some(act) = t.poll_action() {
                        match act {
                            TrayAction::OpenGui => {
                                window.set_visible(true);
                                window.set_minimized(false);
                                window.set_focus();
                                use tao::platform::windows::WindowExtWindows;
                                kugua_sys::bring_window_to_foreground(window.hwnd());
                            }
                            TrayAction::QuickGentleTrim => {
                                let _ = controller.backend().dispatch(IpcCommand::TrimMemory {
                                    mode: MemoryTrimMode::Gentle,
                                    dry_run: false,
                                });
                            }
                            TrayAction::ToggleEcoQoS => {
                                let next =
                                    !controller.current_config().governor.auto_eco_qos_enabled;
                                let _ = controller
                                    .backend()
                                    .dispatch(IpcCommand::SetEcoQoSEnabled(next));
                            }
                            TrayAction::ExitAndRestore => {
                                should_exit = true;
                                break;
                            }
                        }
                    }
                    if !should_exit {
                        // Refresh tray tooltip & language dynamically
                        let cfg = controller.current_config();
                        t.set_language(cfg.language);
                        if let IpcResult::Status(st) =
                            controller.backend().dispatch(IpcCommand::GetStatus)
                        {
                            t.update_tooltip(
                                st.memory.memory_load_percent,
                                st.shadow_process_count,
                                cfg.language,
                            );
                        }
                    }
                }
                if should_exit {
                    exit_app_cleanly(
                        &window,
                        &mut tray,
                        &mut instance_guard_slot,
                        &controller,
                        control_flow,
                    );
                }
            }
            _ => {}
        }
    });
}
