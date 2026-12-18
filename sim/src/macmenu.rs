//! Menus in the macOS menu bar, made with AppKit directly. minifb 0.27's `add_menu` makes every menu it adds the
//! app's Window menu (`setWindowsMenu:`), and macOS then fills each with Fill, Center, Move & Resize and the window
//! list. Here only the Window menu gets those. An item chosen still reaches minifb's `is_menu_pressed`: its action
//! is minifb's `onMenuPress:` (on its window, through the responder chain) and its tag the id.

use std::ffi::{c_char, c_void, CStr, CString};

type Id = *mut c_void;

#[link(name = "objc")]
extern "C" {
    fn objc_getClass(name: *const c_char) -> Id;
    fn sel_registerName(name: *const c_char) -> *const c_void;
    fn objc_msgSend();
}

#[link(name = "AppKit", kind = "framework")]
extern "C" {}

// The calls below are AppKit messages on the main thread, where minifb made the app and its window. objc_msgSend
// is called as each method's own C signature (arguments and results here are pointers, NSInteger or BOOL, none a
// struct, so the plain objc_msgSend on both arm64 and x86_64).

unsafe fn sel(name: &CStr) -> *const c_void {
    sel_registerName(name.as_ptr())
}

unsafe fn msg0(obj: Id, s: &CStr) -> Id {
    let f: unsafe extern "C" fn(Id, *const c_void) -> Id = std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
    f(obj, sel(s))
}

unsafe fn msg1(obj: Id, s: &CStr, a: *const c_void) -> Id {
    let f: unsafe extern "C" fn(Id, *const c_void, *const c_void) -> Id = std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
    f(obj, sel(s), a)
}

unsafe fn msg_int(obj: Id, s: &CStr, a: isize) {
    let f: unsafe extern "C" fn(Id, *const c_void, isize) = std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
    f(obj, sel(s), a)
}

unsafe fn msg_bool(obj: Id, s: &CStr, a: bool) {
    let f: unsafe extern "C" fn(Id, *const c_void, bool) = std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
    f(obj, sel(s), a)
}

/// An NSString (autoreleased), or nil.
unsafe fn ns(text: &str) -> Id {
    let Ok(c) = CString::new(text) else { return std::ptr::null_mut() };
    msg1(objc_getClass(c"NSString".as_ptr()), c"stringWithUTF8String:", c.as_ptr().cast())
}

/// `[[NSMenuItem alloc] initWithTitle:action:keyEquivalent:]`.
unsafe fn new_item(title: &str, action: Option<&CStr>, key: &str) -> Id {
    let f: unsafe extern "C" fn(Id, *const c_void, Id, *const c_void, Id) -> Id = std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
    let alloc = msg0(objc_getClass(c"NSMenuItem".as_ptr()), c"alloc");
    f(alloc, sel(c"initWithTitle:action:keyEquivalent:"), ns(title), action.map_or(std::ptr::null(), |a| sel(a)), ns(key))
}

/// A menu item, to rename later.
#[derive(Clone, Copy)]
pub struct Item(Id);

impl Item {
    pub fn set_title(self, title: &str) {
        // SAFETY: see the note above; the item lives as long as the app (its menu is never released).
        unsafe {
            let s = ns(title);
            if !s.is_null() {
                msg1(self.0, c"setTitle:", s);
            }
        }
    }
}

/// A menu for the menu bar; added by [`MacMenu::add_to_bar`].
pub struct MacMenu(Id);

impl MacMenu {
    pub fn new(title: &str) -> MacMenu {
        // SAFETY: see the note above.
        unsafe {
            let m = msg1(msg0(objc_getClass(c"NSMenu".as_ptr()), c"alloc"), c"initWithTitle:", ns(title));
            msg_bool(m, c"setAutoenablesItems:", false);
            MacMenu(m)
        }
    }

    /// An item that reports `id` through minifb's `is_menu_pressed`.
    pub fn item(&mut self, title: &str, id: usize, enabled: bool) -> Item {
        // SAFETY: see the note above.
        unsafe {
            let it = new_item(title, Some(c"onMenuPress:"), "");
            msg_int(it, c"setTag:", id as isize);
            msg_bool(it, c"setEnabled:", enabled);
            msg1(self.0, c"addItem:", it);
            Item(it)
        }
    }

    /// An item that sends a standard AppKit action (`performMiniaturize:` and the like) to the window.
    fn standard(&mut self, title: &str, action: &CStr, key: &str) {
        // SAFETY: see the note above.
        unsafe {
            let it = new_item(title, Some(action), key);
            msg1(self.0, c"addItem:", it);
        }
    }

    pub fn separator(&mut self) {
        // SAFETY: see the note above.
        unsafe {
            let sep = msg0(objc_getClass(c"NSMenuItem".as_ptr()), c"separatorItem");
            msg1(self.0, c"addItem:", sep);
        }
    }

    /// Puts the menu at the end of the menu bar.
    pub fn add_to_bar(self) {
        // SAFETY: see the note above.
        unsafe {
            let bar = msg0(msg0(objc_getClass(c"NSApplication".as_ptr()), c"sharedApplication"), c"mainMenu");
            let holder = new_item("", None, "");
            msg1(holder, c"setSubmenu:", self.0);
            msg1(bar, c"addItem:", holder);
        }
    }
}

/// The Window menu, last in the bar: Minimize (⌘M), Zoom and Bring All to Front, then what macOS adds to the app's
/// Window menu (Fill, Center, Move & Resize, the window list).
pub fn add_window_menu() {
    let mut m = MacMenu::new("Window");
    m.standard("Minimize", c"performMiniaturize:", "m");
    m.standard("Zoom", c"performZoom:", "");
    m.separator();
    m.standard("Bring All to Front", c"arrangeInFront:", "");
    let menu = m.0;
    m.add_to_bar();
    // SAFETY: see the note above.
    unsafe {
        let app = msg0(objc_getClass(c"NSApplication".as_ptr()), c"sharedApplication");
        msg1(app, c"setWindowsMenu:", menu);
    }
}
