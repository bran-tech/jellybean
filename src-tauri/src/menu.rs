//! The native menu bar. Its layout is data ([`MENUS`]) so tests can check it; a click on
//! one of our items becomes a [`MenuAction`] event for the window that should handle it
//! ([`target_window`]). VM items are enabled for the VM of the focused window
//! ([`set_vm_menu`]).

use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::menu::{
    AboutMetadata, IsMenuItem, Menu, MenuItem, MenuItemBuilder, PredefinedMenuItem, Submenu,
};
use tauri::{AppHandle, Manager, Wry};
use tauri_specta::Event;

use jellybean_core::{Error, Result};

use crate::windows::{CONSOLE_PREFIX, MAIN_LABEL};

/// Sent to one window: run the menu item `action` (an [`Entry::Item`] id).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, Event)]
pub struct MenuAction {
    pub action: String,
}

/// Which VM menu items the focused window's VM allows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct VmMenuState {
    pub start: bool,
    pub stop: bool,
    pub pause: bool,
    pub resume: bool,
    pub console: bool,
    pub settings: bool,
}

/// A menu entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Entry {
    /// One of ours: `id`, label and an optional accelerator.
    Item(&'static str, &'static str, Option<&'static str>),
    Separator,
    /// A standard item (some exist on macOS only: [`Standard::mac_only`]).
    Standard(Standard),
    /// One of ours that only Linux and Windows get (macOS has a standard item instead).
    OffMac(&'static str, &'static str, Option<&'static str>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standard {
    About,
    Services,
    Hide,
    HideOthers,
    ShowAll,
    Quit,
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    SelectAll,
    Fullscreen,
    Minimize,
    Zoom,
    CloseWindow,
    BringAllToFront,
}

impl Standard {
    /// Items of the macOS menu bar that GTK and Windows menus don't have (or that do
    /// nothing there).
    pub fn mac_only(self) -> bool {
        matches!(
            self,
            Standard::Services
                | Standard::Hide
                | Standard::HideOthers
                | Standard::ShowAll
                | Standard::Zoom
                | Standard::BringAllToFront
                | Standard::Fullscreen
        )
    }
}

/// Shortcuts that differ off macOS: ⌃⌘S has no Ctrl-only twin (Ctrl+Ctrl+S would be
/// Ctrl+S, which saves in Settings).
const OFF_MAC_ACCELERATORS: &[(&str, &str)] = &[("view.sidebar", "Ctrl+B")];

/// What the menu bar shows on macOS (`mac`) or elsewhere: our items with their
/// platform's shortcut, and the standard items that platform has.
pub fn entries(mac: bool) -> Vec<(&'static str, Vec<Entry>)> {
    MENUS
        .iter()
        .map(|(title, list)| {
            let shown = list
                .iter()
                .filter_map(|e| match *e {
                    Std(s) if mac || !s.mac_only() => Some(*e),
                    Std(_) => None,
                    OffMac(..) if mac => None,
                    OffMac(id, label, accel) => Some(Item(id, label, accel)),
                    Item(id, label, accel) if !mac => {
                        let off_mac = OFF_MAC_ACCELERATORS.iter().find(|(i, _)| *i == id);
                        Some(Item(id, label, off_mac.map(|(_, a)| *a).or(accel)))
                    }
                    other => Some(other),
                })
                .collect::<Vec<_>>();
            (*title, without_stray_separators(shown))
        })
        .collect()
}

/// Drops separators at either end and doubled ones (left by removed items).
fn without_stray_separators(list: Vec<Entry>) -> Vec<Entry> {
    let mut out: Vec<Entry> = Vec::new();
    for e in list {
        if e == Sep && out.last().is_none_or(|l| *l == Sep) {
            continue;
        }
        out.push(e);
    }
    if out.last() == Some(&Sep) {
        out.pop();
    }
    out
}

use Entry::{Item, OffMac, Separator as Sep, Standard as Std};

/// The menu bar, menu by menu. The first menu is the app menu on macOS.
pub const MENUS: &[(&str, &[Entry])] = &[
    (
        "Jellybean",
        &[
            Std(Standard::About),
            Sep,
            Item("app.preferences", "Preferences…", Some("CmdOrCtrl+,")),
            Sep,
            Std(Standard::Services),
            Sep,
            Std(Standard::Hide),
            Std(Standard::HideOthers),
            Std(Standard::ShowAll),
            Sep,
            Std(Standard::Quit),
        ],
    ),
    (
        "File",
        &[
            Item("file.new", "New VM…", Some("CmdOrCtrl+N")),
            Item("file.import", "Import Exported VM…", Some("CmdOrCtrl+O")),
            Item(
                "file.addExisting",
                "Add Existing VM…",
                Some("CmdOrCtrl+Shift+O"),
            ),
            Sep,
            Std(Standard::CloseWindow),
        ],
    ),
    (
        "Edit",
        &[
            Std(Standard::Undo),
            Std(Standard::Redo),
            Sep,
            Std(Standard::Cut),
            Std(Standard::Copy),
            Std(Standard::Paste),
            Std(Standard::SelectAll),
        ],
    ),
    (
        "VM",
        &[
            Item("vm.start", "Start", Some("CmdOrCtrl+R")),
            Item("vm.stop", "Shut Down", Some("CmdOrCtrl+Shift+R")),
            Item("vm.pause", "Pause", Some("CmdOrCtrl+Alt+P")),
            Item("vm.resume", "Resume", Some("CmdOrCtrl+Alt+R")),
            Sep,
            Item("vm.console", "Open Console", Some("CmdOrCtrl+Shift+E")),
            Item("vm.settings", "Settings…", Some("CmdOrCtrl+I")),
        ],
    ),
    (
        "View",
        &[
            Item("view.palette", "Command Palette…", Some("CmdOrCtrl+K")),
            Item("view.sidebar", "Toggle Sidebar", Some("CmdOrCtrl+Ctrl+S")),
            Sep,
            Std(Standard::Fullscreen),
            OffMac("view.fullscreen", "Full Screen", Some("F11")),
        ],
    ),
    (
        "Window",
        &[
            Std(Standard::Minimize),
            Std(Standard::Zoom),
            Sep,
            Std(Standard::BringAllToFront),
        ],
    ),
    (
        "Help",
        &[
            Item("help.shortcuts", "Keyboard Shortcuts", Some("CmdOrCtrl+/")),
            Item("help.host", "About this Host", None),
        ],
    ),
];

/// The window a menu action goes to: VM actions go to the focused console window, so they
/// act on its VM; Full Screen to the focused window; everything else to the main window.
pub fn target_window(action: &str, focused: Option<&str>) -> String {
    match focused {
        Some(label) if action.starts_with("vm.") && label.starts_with(CONSOLE_PREFIX) => {
            label.to_string()
        }
        Some(label) if action == "view.fullscreen" => label.to_string(),
        _ => MAIN_LABEL.to_string(),
    }
}

/// The VM items, kept to enable and disable them.
#[derive(Clone)]
pub struct VmItems(Vec<(&'static str, MenuItem<Wry>)>);

fn standard(app: &AppHandle, s: Standard) -> tauri::Result<PredefinedMenuItem<Wry>> {
    match s {
        Standard::About => {
            let info = app.package_info();
            PredefinedMenuItem::about(
                app,
                Some("About Jellybean"),
                Some(AboutMetadata {
                    name: Some("Jellybean".into()),
                    version: Some(info.version.to_string()),
                    comments: Some("Virtual machines on QEMU".into()),
                    ..Default::default()
                }),
            )
        }
        Standard::Services => PredefinedMenuItem::services(app, None),
        Standard::Hide => PredefinedMenuItem::hide(app, Some("Hide Jellybean")),
        Standard::HideOthers => PredefinedMenuItem::hide_others(app, None),
        Standard::ShowAll => PredefinedMenuItem::show_all(app, None),
        Standard::Quit => PredefinedMenuItem::quit(app, Some("Quit Jellybean")),
        Standard::Undo => PredefinedMenuItem::undo(app, None),
        Standard::Redo => PredefinedMenuItem::redo(app, None),
        Standard::Cut => PredefinedMenuItem::cut(app, None),
        Standard::Copy => PredefinedMenuItem::copy(app, None),
        Standard::Paste => PredefinedMenuItem::paste(app, None),
        Standard::SelectAll => PredefinedMenuItem::select_all(app, None),
        Standard::Fullscreen => PredefinedMenuItem::fullscreen(app, None),
        Standard::Minimize => PredefinedMenuItem::minimize(app, None),
        Standard::Zoom => PredefinedMenuItem::maximize(app, Some("Zoom")),
        Standard::CloseWindow => PredefinedMenuItem::close_window(app, None),
        Standard::BringAllToFront => PredefinedMenuItem::bring_all_to_front(app, None),
    }
}

/// Builds [`MENUS`], sets it as the app menu and routes its clicks.
pub fn install(app: &AppHandle) -> tauri::Result<()> {
    let mut vm_items = Vec::new();
    let mut submenus = Vec::new();
    let layout = entries(cfg!(target_os = "macos"));
    for (title, list) in &layout {
        let mut items: Vec<Box<dyn IsMenuItem<Wry>>> = Vec::new();
        for entry in list {
            match *entry {
                Item(id, label, accel) => {
                    let mut b = MenuItemBuilder::with_id(id, label);
                    if let Some(a) = accel {
                        b = b.accelerator(a);
                    }
                    // VM items wait for a window to say what its VM allows.
                    let item = b.enabled(!id.starts_with("vm.")).build(app)?;
                    if id.starts_with("vm.") {
                        vm_items.push((id, item.clone()));
                    }
                    items.push(Box::new(item));
                }
                Sep => items.push(Box::new(PredefinedMenuItem::separator(app)?)),
                Std(s) => items.push(Box::new(standard(app, s)?)),
                OffMac(..) => unreachable!("entries() turns these into items"),
            }
        }
        let refs: Vec<&dyn IsMenuItem<Wry>> = items.iter().map(|i| i.as_ref()).collect();
        submenus.push(Submenu::with_items(app, *title, true, &refs)?);
    }
    let refs: Vec<&dyn IsMenuItem<Wry>> =
        submenus.iter().map(|s| s as &dyn IsMenuItem<Wry>).collect();
    let menu = Menu::with_items(app, &refs)?;
    app.set_menu(menu)?;
    app.manage(VmItems(vm_items));
    app.on_menu_event(|app, event| {
        let action = event.id().as_ref().to_string();
        if !MENUS
            .iter()
            .flat_map(|(_, e)| e.iter())
            .any(|e| matches!(e, Item(id, ..) | OffMac(id, ..) if *id == action))
        {
            return; // A standard item: the system handled it.
        }
        let focused = app
            .webview_windows()
            .into_iter()
            .find(|(_, w)| w.is_focused().unwrap_or(false))
            .map(|(label, _)| label);
        let target = target_window(&action, focused.as_deref());
        if target == MAIN_LABEL {
            if let Some(w) = app.get_webview_window(MAIN_LABEL) {
                let _ = w.unminimize();
                let _ = w.show();
                let _ = w.set_focus();
            }
        }
        let _ = MenuAction { action }.emit_to(app, &target);
    });
    Ok(())
}

/// Enables the VM menu items the focused window's VM allows. Called by a window when it
/// gains focus and when its VM changes state.
#[tauri::command]
pub fn set_vm_menu(app: AppHandle, window: tauri::Window, state: VmMenuState) -> Result<()> {
    if !window.is_focused().unwrap_or(true) {
        return Ok(());
    }
    let Some(items) = app.try_state::<VmItems>() else {
        return Ok(()); // No menu (tests).
    };
    for (id, item) in &items.0 {
        let on = match *id {
            "vm.start" => state.start,
            "vm.stop" => state.stop,
            "vm.pause" => state.pause,
            "vm.resume" => state.resume,
            "vm.console" => state.console,
            "vm.settings" => state.settings,
            _ => true,
        };
        item.set_enabled(on)
            .map_err(|e| Error::Busy(format!("Could not update the menu: {e}")))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn items(mac: bool) -> Vec<(&'static str, &'static str, Option<&'static str>)> {
        entries(mac)
            .into_iter()
            .flat_map(|(_, e)| e)
            .filter_map(|e| match e {
                Item(id, label, accel) => Some((id, label, accel)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn ids_and_shortcuts_are_unique() {
        for mac in [true, false] {
            let mut ids = HashSet::new();
            let mut accels = HashSet::new();
            for (id, _, accel) in items(mac) {
                assert!(ids.insert(id), "duplicate id {id}");
                if let Some(a) = accel {
                    // CmdOrCtrl is Ctrl off macOS: compare what the keyboard sees.
                    let a = if mac {
                        a.to_owned()
                    } else {
                        a.replace("CmdOrCtrl", "Ctrl")
                    };
                    assert!(mac || !a.contains("Ctrl+Ctrl"), "{id}: {a}");
                    assert!(
                        accels.insert(a.clone()),
                        "duplicate shortcut {a} (mac: {mac})"
                    );
                }
            }
            // The plan's menus are there.
            for want in ["file.new", "file.import", "vm.start", "vm.stop", "vm.pause"] {
                assert!(ids.contains(want), "{want}");
            }
            let titles: Vec<_> = entries(mac).iter().map(|(t, _)| *t).collect();
            assert_eq!(
                titles,
                ["Jellybean", "File", "Edit", "VM", "View", "Window", "Help"]
            );
        }
    }

    #[test]
    fn off_macos_the_menus_have_no_mac_only_items() {
        let linux = entries(false);
        for (title, list) in &linux {
            assert!(!list.is_empty(), "{title} is empty");
            assert_ne!(list.first(), Some(&Sep), "{title}");
            assert_ne!(list.last(), Some(&Sep), "{title}");
            for e in list {
                assert!(!matches!(e, Std(s) if s.mac_only()), "{title}: {e:?}");
                assert!(!matches!(e, OffMac(..)), "{title}: {e:?}");
            }
        }
        let linux_items = items(false);
        assert!(linux_items.contains(&("view.fullscreen", "Full Screen", Some("F11"))));
        assert!(linux_items.contains(&("view.sidebar", "Toggle Sidebar", Some("Ctrl+B"))));
        // macOS keeps its own.
        assert!(!items(true).iter().any(|(id, ..)| *id == "view.fullscreen"));
        let mac_view = &entries(true)[4].1;
        assert!(mac_view.contains(&Std(Standard::Fullscreen)));
    }

    #[test]
    fn vm_actions_go_to_the_focused_console() {
        let console = format!("{CONSOLE_PREFIX}abc");
        assert_eq!(target_window("vm.start", Some(&console)), console);
        assert_eq!(target_window("file.new", Some(&console)), MAIN_LABEL);
        assert_eq!(target_window("vm.start", Some(MAIN_LABEL)), MAIN_LABEL);
        assert_eq!(target_window("vm.start", None), MAIN_LABEL);
        assert_eq!(target_window("view.fullscreen", Some(&console)), console);
        assert_eq!(target_window("view.fullscreen", None), MAIN_LABEL);
    }
}
