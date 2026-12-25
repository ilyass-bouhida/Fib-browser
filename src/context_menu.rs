//! The engine's own context menu, with one change: its "Import passwords"
//! item opens an engine settings page (`edge://settings/autofill/passwords`)
//! in a window of its own, and a WebView2 view has no such page. The window
//! said "Hmmm... can't reach this page". Nea's own import takes its place,
//! at the same position: it keeps the passwords in Credential Manager. In
//! a private tab, which keeps no passwords, the item is removed.
//!
//! What the engine gives (WebView2 158, `tests/probes/context_menu_probe.rs`):
//! on each editable field, the item is `name="other"`, `label="Import
//! passwords"`, command 52999, whether the engine's password manager is on
//! or off.

use webview2_com::{
    ContextMenuRequestedEventHandler, CustomItemSelectedEventHandler,
    Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_COMMAND, ICoreWebView2, ICoreWebView2_2, ICoreWebView2_11,
        ICoreWebView2ContextMenuItem, ICoreWebView2ContextMenuItemCollection, ICoreWebView2Environment9,
    },
    take_pwstr,
};
use windows::core::{HSTRING, Interface, PWSTR, Result};

use crate::web::{self, Event};

/// The engine's command for its "Import passwords" item.
const ENGINE_IMPORT_PASSWORDS: i32 = 52999;

/// The labels of that item, with the access key ("&") removed. The command
/// number can change with the engine; the label is the second check.
const IMPORT_LABELS: [&str; 2] = ["import passwords", "importar contraseñas"];

/// True for the engine's item that opens its password settings page.
pub fn is_engine_import(name: &str, command: i32, label: &str) -> bool {
    if name != "other" {
        return false;
    }
    let label = label.replace('&', "").trim().to_lowercase();
    command == ENGINE_IMPORT_PASSWORDS || IMPORT_LABELS.contains(&label.as_str())
}

fn read(f: impl FnOnce(*mut PWSTR) -> Result<()>) -> String {
    let mut value = PWSTR::null();
    if f(&mut value).is_ok() { take_pwstr(value) } else { String::new() }
}

/// The index of the engine's import item at the top level of the menu.
fn find_import(items: &ICoreWebView2ContextMenuItemCollection) -> Option<u32> {
    let mut count = 0u32;
    unsafe {
        items.Count(&mut count).ok()?;
        (0..count).find(|&i| {
            let Ok(item) = items.GetValueAtIndex(i) else { return false };
            let mut command = 0i32;
            let _ = item.CommandId(&mut command);
            is_engine_import(&read(|p| item.Name(p)), command, &read(|p| item.Label(p)))
        })
    }
}

/// Nea's item, which starts Nea's import.
fn nea_item(webview: &ICoreWebView2) -> Result<ICoreWebView2ContextMenuItem> {
    unsafe {
        let environment = webview.cast::<ICoreWebView2_2>()?.Environment()?.cast::<ICoreWebView2Environment9>()?;
        let item = environment.CreateContextMenuItem(
            &HSTRING::from("Import passwords"),
            None,
            COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_COMMAND,
        )?;
        let mut token = 0i64;
        item.add_CustomItemSelected(
            &CustomItemSelectedEventHandler::create(Box::new(|_, _| {
                web::push(Event::ImportPasswords);
                Ok(())
            })),
            &mut token,
        )?;
        Ok(item)
    }
}

/// Changes the engine's menu of a view. `passwords`: the tab keeps
/// passwords (not a private tab).
pub fn watch(webview: &ICoreWebView2, passwords: bool) -> Result<()> {
    let view = webview.clone();
    let mut token = 0i64;
    unsafe {
        webview.cast::<ICoreWebView2_11>()?.add_ContextMenuRequested(
            &ContextMenuRequestedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let items = args.MenuItems()?;
                let Some(at) = find_import(&items) else { return Ok(()) };
                items.RemoveValueAtIndex(at)?;
                if passwords && let Ok(item) = nea_item(&view) {
                    items.InsertValueAtIndex(at, &item)?;
                }
                Ok(())
            })),
            &mut token,
        )?;
    }
    Ok(())
}

#[cfg(all(test, nea_tests))]
#[path = "../tests/unit/context_menu.rs"]
#[rustfmt::skip]
mod tests;
