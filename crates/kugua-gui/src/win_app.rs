//! Native Windows 11 WebView2 host (`tao` + `wry` + `rfd` + `kugua-tray`).
//! Zero `unsafe` code: custom protocol `http://kuguagc.localhost/` serves embedded `ui/dist`,
//! frameless titlebar controls route cleanly through `tao::window::Window`, and closing hides
//! silently to the Windows system tray while background EcoQoS/Auto-Trim stays active.

use crate::assets::resolve_asset;
use crate::controller::{BackendBridge, GuiController, HostCallbacks};
use kugua_domain::types::MemoryTrimMode;
use kugua_ipc::{IpcCommand, IpcResult};
use kugua_tray::{NativeTray, TrayAction};
use serde::Deserialize;
use serde_json::{json, Value};
use std::borrow::Cow;
use std::sync::Arc;
use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy};
use tao::window::{Icon, WindowBuilder};
use wry::http::header::CONTENT_TYPE;
use wry::http::Response;
use wry::WebViewBuilder;

enum UserEvent {
    EvalJs(String),
    WindowAction(String),
    TrayWake,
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

pub fn run(backend: BackendBridge, start_minimized: bool) -> anyhow::Result<()> {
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
        .with_visible(!start_minimized);

    if let Some((rgba, w, h)) = kugua_tray::decode_app_window_icon_rgba() {
        if let Ok(icon) = Icon::from_rgba(rgba, w, h) {
            wb = wb.with_window_icon(Some(icon));
        }
    }

    let window = wb.build(&event_loop)?;

    let tray_proxy = proxy.clone();
    let mut tray = NativeTray::new(
        initial_cfg.language,
        Some(Arc::new(move || {
            let _ = tray_proxy.send_event(UserEvent::TrayWake);
        })),
    )
    .ok();

    let ipc_ctrl = Arc::clone(&controller);
    let ipc_proxy = proxy.clone();

    let webview = WebViewBuilder::new()
        .with_background_color((235, 242, 252, 255))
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
                        let js =
                            format!("window.__kuguaReply && window.__kuguaReply({serialized});");
                        let _ = reply_proxy.send_event(UserEvent::EvalJs(js));
                    }
                });
        })
        .build(&window)?;

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;

        match event {
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                if tray.as_ref().is_some_and(NativeTray::is_real_tray) {
                    window.set_visible(false);
                } else {
                    controller.shutdown();
                    *control_flow = ControlFlow::Exit;
                }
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
                "close_to_tray" => {
                    if tray.as_ref().is_some_and(NativeTray::is_real_tray) {
                        window.set_visible(false);
                    } else {
                        controller.shutdown();
                        *control_flow = ControlFlow::Exit;
                    }
                }
                "exit_and_restore" => {
                    controller.shutdown();
                    *control_flow = ControlFlow::Exit;
                }
                _ => {}
            },
            Event::UserEvent(UserEvent::TrayWake) => {
                if let Some(ref mut t) = tray {
                    while let Some(act) = t.poll_action() {
                        match act {
                            TrayAction::OpenGui => {
                                window.set_visible(true);
                                window.set_minimized(false);
                                window.set_focus();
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
                                controller.shutdown();
                                *control_flow = ControlFlow::Exit;
                            }
                        }
                    }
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
            _ => {}
        }
    });
}
