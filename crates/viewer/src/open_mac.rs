//! macOS does not name the file or link that was clicked on the command line, but calls the program, even one that runs already.

use objc2::{ffi::class_addMethod, runtime::{AnyObject, Imp, Sel}, sel, MainThreadMarker};
use objc2_app_kit::NSApplication;
use objc2_foundation::{NSArray, NSURL};
use std::cell::OnceCell;

thread_local! {
    static TOLD: OnceCell<Box<dyn Fn(String)>> = const { OnceCell::new() };
}

extern "C-unwind" fn open(_: &AnyObject, _: Sel, _: &NSApplication, urls: &NSArray<NSURL>) {
    for text in urls.iter().filter_map(|u| u.absoluteString()) {
        TOLD.with(|t| {
            if let Some(f) = t.get() {
                f(text.to_string());
            }
        });
    }
}

/// Calls `f` with each link, those of files too. Only works once winit's event loop is there. That has a delegate of its
/// own and stops the program if it is replaced, so that one learns to open links.
pub fn on_open(f: impl Fn(String) + 'static) {
    let Some(main) = MainThreadMarker::new() else { return };
    let app = NSApplication::sharedApplication(main);
    let Some(delegate) = app.delegate() else { return };
    let _ = TOLD.with(|t| t.set(Box::new(f)));
    let class = std::ptr::from_ref(AsRef::<AnyObject>::as_ref(&*delegate).class()).cast_mut();
    let open: extern "C-unwind" fn(&AnyObject, Sel, &NSApplication, &NSArray<NSURL>) = open;
    // SAFETY: the function takes what the type string says: itself, the selector, and two objects. It returns nothing.
    unsafe {
        let open = std::mem::transmute::<extern "C-unwind" fn(&AnyObject, Sel, &NSApplication, &NSArray<NSURL>), Imp>(open);
        class_addMethod(class, sel!(application:openURLs:), open, c"v@:@@".as_ptr());
    }
    // AppKit looks only now at what a delegate can do.
    app.setDelegate(None);
    app.setDelegate(Some(&delegate));
}
