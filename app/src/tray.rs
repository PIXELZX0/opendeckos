//! macOS menu bar icon: OpenDeck OS keeps driving the decks after its window is closed.
//! Closing the window hides the app (and its Dock icon); the menu bar item brings it back or quits.
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject};
use objc2::{define_class, msg_send, sel, AllocAnyThread, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy, NSImage, NSMenu, NSMenuItem, NSStatusBar, NSVariableStatusItemLength};
use objc2_foundation::{NSData, NSSize, NSString};

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "OpenDeckOSTrayTarget"]
    struct Target;

    impl Target {
        #[unsafe(method(open:))]
        fn open(&self, _sender: Option<&AnyObject>) {
            show(MainThreadMarker::from(self));
        }
    }
);

/// Window back on screen, with its Dock icon.
pub fn show(mtm: MainThreadMarker) {
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
    app.unhide(None);
    #[allow(deprecated)]
    app.activateIgnoringOtherApps(true);
}

/// Window and Dock icon away; the decks keep working from the menu bar.
pub fn hide(mtm: MainThreadMarker) {
    let app = NSApplication::sharedApplication(mtm);
    app.hide(None);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
}

pub fn install() {
    let Some(mtm) = MainThreadMarker::new() else { return };
    let item = NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
    if let Some(button) = item.button(mtm) {
        let data = NSData::with_bytes(include_bytes!("../assets/icon.png"));
        if let Some(img) = NSImage::initWithData(NSImage::alloc(), &data) {
            img.setSize(NSSize::new(18., 18.));
            button.setImage(Some(&img));
        } else {
            button.setTitle(&NSString::from_str("OD"));
        }
        button.setToolTip(Some(&NSString::from_str("OpenDeck OS")));
    }
    let target: Retained<Target> = unsafe { msg_send![Target::alloc(mtm), init] };
    let menu = NSMenu::new(mtm);
    let add = |title: &str, action, key: &str, target: Option<&AnyObject>| {
        let mi = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(NSMenuItem::alloc(mtm), &NSString::from_str(title), Some(action), &NSString::from_str(key))
        };
        unsafe { mi.setTarget(target) };
        menu.addItem(&mi);
    };
    add("Open OpenDeck OS", sel!(open:), "", Some(&target));
    menu.addItem(&NSMenuItem::separatorItem(mtm));
    // No target: goes to NSApplication's terminate:.
    add("Quit OpenDeck OS", sel!(terminate:), "q", None);
    item.setMenu(Some(&menu));
    // Menu items hold their target weakly, and the status item must outlive this function.
    std::mem::forget(target);
    std::mem::forget(item);
}
