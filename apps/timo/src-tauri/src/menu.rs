//! The macOS menu bar. Cmd+Q runs the same quit flow as the tray's 「완전히 종료」
//! (zm-docs DEC-0290 2). The edit items make Cmd+C and Cmd+V work in the web view.
//! Built on every OS so it is compiled everywhere; installed only on macOS.

use tauri::AppHandle;
use tauri::menu::{MenuBuilder, MenuItemBuilder, SubmenuBuilder};

use crate::quit;

const QUIT: &str = "app-quit";

pub fn install(app: &AppHandle) -> tauri::Result<()> {
    let quit_item = MenuItemBuilder::with_id(QUIT, "티모 종료")
        .accelerator("CmdOrCtrl+Q")
        .build(app)?;
    let app_menu = SubmenuBuilder::new(app, "티모").item(&quit_item).build()?;
    let edit = SubmenuBuilder::new(app, "편집")
        .undo()
        .redo()
        .separator()
        .cut()
        .copy()
        .paste()
        .select_all()
        .build()?;
    let menu = MenuBuilder::new(app).items(&[&app_menu, &edit]).build()?;
    app.set_menu(menu)?;
    app.on_menu_event(|app, event| {
        if event.id() == QUIT {
            quit::start(app);
        }
    });
    Ok(())
}
