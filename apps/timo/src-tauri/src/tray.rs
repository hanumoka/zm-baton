//! The tray icon and its two items (zm-docs DEC-0289 2-5).

use tauri::AppHandle;
use tauri::menu::{MenuBuilder, MenuItemBuilder};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};

use crate::{quit, window};

pub fn create(app: &AppHandle) -> tauri::Result<()> {
    let open = MenuItemBuilder::with_id("open", "창 열기").build(app)?;
    let quit_item = MenuItemBuilder::with_id("quit", "완전히 종료").build(app)?;
    let menu = MenuBuilder::new(app).items(&[&open, &quit_item]).build()?;

    let mut tray = TrayIconBuilder::with_id("timo")
        .tooltip("티모")
        .menu(&menu)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "open" => window::open(app),
            "quit" => quit::start(app),
            _ => {}
        });
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    if cfg!(windows) {
        // Windows: a left click opens the window; the menu is on the right click.
        tray = tray
            .show_menu_on_left_click(false)
            .on_tray_icon_event(|tray, event| {
                if let TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } = event
                {
                    window::open(tray.app_handle());
                }
            });
    }
    tray.build(app)?;
    Ok(())
}
