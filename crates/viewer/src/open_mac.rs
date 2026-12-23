//! macOS does not name the file or link that was clicked on the command line, but calls the program, even one that runs already.

use objc2::{define_class, msg_send, rc::Retained, runtime::ProtocolObject, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{NSApplication, NSApplicationDelegate};
use objc2_foundation::{NSArray, NSObject, NSObjectProtocol, NSURL};

pub struct Told(Box<dyn Fn(String)>);

define_class!(
    // SAFETY: NSObject asks nothing of its subclasses, and this one has no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Told]
    pub struct Delegate;

    unsafe impl NSObjectProtocol for Delegate {}

    unsafe impl NSApplicationDelegate for Delegate {
        #[unsafe(method(application:openURLs:))]
        fn open(&self, _: &NSApplication, urls: &NSArray<NSURL>) {
            for text in urls.iter().filter_map(|u| u.absoluteString()) {
                (self.ivars().0)(text.to_string());
            }
        }
    }
);

/// Calls `f` with each link, those of files too, for as long as the result is kept. Only works once winit's event loop is there.
pub fn on_open(f: impl Fn(String) + 'static) -> Option<Retained<Delegate>> {
    let main = MainThreadMarker::new()?;
    let new = Delegate::alloc(main).set_ivars(Told(Box::new(f)));
    // SAFETY: this is how an NSObject begins.
    let d: Retained<Delegate> = unsafe { msg_send![super(new), init] };
    NSApplication::sharedApplication(main).setDelegate(Some(ProtocolObject::from_ref(&*d)));
    Some(d)
}
