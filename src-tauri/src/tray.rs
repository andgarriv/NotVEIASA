//! Icono de la bandeja del sistema: menú (Abrir, Pausar/Reanudar, Comprobar ahora, Salir) e
//! icono con un punto de color según el estado (verde activo, gris en pausa, rojo error).

use tauri::image::Image;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, UserAttentionType, Wry};

use crate::commands::AppState;
use crate::worker::{WatcherState, WatcherStatus, WorkerCommand};

pub const TRAY_ID: &str = "main";
pub const MAIN_WINDOW: &str = "main";
const BASE_ICON: &[u8] = include_bytes!("../icons/32x32.png");

/// Elementos del menú que cambian con el estado.
pub struct TrayMenu {
    toggle: MenuItem<Wry>,
}

pub fn show_main_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window(MAIN_WINDOW) {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

/// Pone la ventana delante y hace parpadear su icono en la barra de tareas.
pub fn call_attention(app: &AppHandle) {
    show_main_window(app);
    if let Some(window) = app.get_webview_window(MAIN_WINDOW) {
        let _ = window.request_user_attention(Some(UserAttentionType::Critical));
    }
}

fn send(app: &AppHandle, command: WorkerCommand) {
    let state = app.state::<AppState>();
    if let Err(e) = state.worker.try_send(command) {
        tracing::error!("No se pudo enviar la orden al vigilante: {e}");
    }
}

fn toggle(app: &AppHandle) {
    let state = app.state::<AppState>();
    match state.current_status().state {
        WatcherState::Active | WatcherState::Error => send(app, WorkerCommand::Pause),
        WatcherState::Paused => send(app, WorkerCommand::Start),
        WatcherState::Unconfigured => show_main_window(app),
    }
}

pub fn create(app: &AppHandle) -> tauri::Result<()> {
    let open = MenuItem::with_id(app, "open", "Abrir NotVEIASA", true, None::<&str>)?;
    let toggle_item = MenuItem::with_id(app, "toggle", "Iniciar", true, None::<&str>)?;
    let check = MenuItem::with_id(app, "check", "Comprobar ahora", true, None::<&str>)?;
    let separator = PredefinedMenuItem::separator(app)?;
    let quit = MenuItem::with_id(app, "quit", "Salir", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open, &toggle_item, &check, &separator, &quit])?;

    TrayIconBuilder::with_id(TRAY_ID)
        .icon(status_icon(WatcherState::Unconfigured)?)
        .tooltip("NotVEIASA")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "open" => show_main_window(app),
            "toggle" => toggle(app),
            "check" => send(app, WorkerCommand::CheckNow),
            "quit" => {
                tracing::info!("Saliendo de NotVEIASA");
                app.exit(0);
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
                show_main_window(tray.app_handle());
            }
        })
        .build(app)?;
    app.manage(TrayMenu { toggle: toggle_item });
    Ok(())
}

/// Actualiza icono, texto emergente y menú según el estado del vigilante.
pub fn update(app: &AppHandle, status: &WatcherStatus) {
    let (label, tooltip) = match status.state {
        WatcherState::Active => ("Pausar", "NotVEIASA: vigilando"),
        WatcherState::Paused => ("Reanudar", "NotVEIASA: en pausa"),
        WatcherState::Error => ("Pausar", "NotVEIASA: hay un problema"),
        WatcherState::Unconfigured => ("Configurar…", "NotVEIASA: falta configurar"),
    };
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        match status_icon(status.state) {
            Ok(icon) => {
                let _ = tray.set_icon(Some(icon));
            }
            Err(e) => tracing::error!("No se pudo crear el icono de la bandeja: {e}"),
        }
        let tooltip = if status.checking { format!("{tooltip} (comprobando…)") } else { tooltip.to_string() };
        let _ = tray.set_tooltip(Some(tooltip));
    }
    if let Some(menu) = app.try_state::<TrayMenu>() {
        let _ = menu.toggle.set_text(label);
    }
}

/// Icono de la app con un punto de estado en la esquina inferior derecha.
pub fn status_icon(state: WatcherState) -> tauri::Result<Image<'static>> {
    let base = Image::from_bytes(BASE_ICON)?;
    let (width, height) = (base.width(), base.height());
    let mut rgba = base.rgba().to_vec();
    let color: [u8; 3] = match state {
        WatcherState::Active => [0x1f, 0xa8, 0x55],
        WatcherState::Error => [0xe0, 0x2f, 0x3a],
        WatcherState::Paused | WatcherState::Unconfigured => [0x8a, 0x90, 0x99],
    };
    draw_dot(&mut rgba, width, height, color);
    Ok(Image::new_owned(rgba, width, height))
}

fn draw_dot(rgba: &mut [u8], width: u32, height: u32, color: [u8; 3]) {
    let size = width.min(height) as f32;
    let radius = size * 0.24;
    let border = (size * 0.06).max(1.0);
    let cx = width as f32 - radius - border - 0.5;
    let cy = height as f32 - radius - border - 0.5;
    for y in 0..height {
        for x in 0..width {
            let distance = ((x as f32 - cx).powi(2) + (y as f32 - cy).powi(2)).sqrt();
            let pixel = if distance <= radius {
                [color[0], color[1], color[2], 255]
            } else if distance <= radius + border {
                [255, 255, 255, 255]
            } else {
                continue;
            };
            let index = ((y * width + x) * 4) as usize;
            if let Some(target) = rgba.get_mut(index..index + 4) {
                target.copy_from_slice(&pixel);
            }
        }
    }
}
