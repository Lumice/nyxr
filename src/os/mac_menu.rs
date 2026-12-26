//! Add to winit's application menu after AppKit has finished launching.
use crate::net::{Ev, Tx};
use objc2::rc::Retained;
use objc2::runtime::{NSObject, NSObjectProtocol};
use objc2::{define_class, msg_send, sel, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{NSApplication, NSMenu, NSMenuItem};
use objc2_foundation::NSString;

const EDIT: [(&str, &str); 4] = [("Cut", "x"), ("Copy", "c"), ("Paste", "v"), ("Select All", "a")];

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "NyxrMenu"]
    #[ivars = Tx]
    struct Target;
    unsafe impl NSObjectProtocol for Target {}

    impl Target {
        #[unsafe(method(nyxrEdit:))]
        fn edit(&self, item: &NSMenuItem) {
            let i = item.tag() as usize;
            let Some((_, key)) = EDIT.get(i) else { return };
            let app = NSApplication::sharedApplication(MainThreadMarker::from(self));
            let Some(window) = app.keyWindow() else { return };
            if window.isMainWindow() {
                (self.ivars())(Ev::MacEdit(key));
            } else {
                // In a file panel, send the command to the native text field.
                let action = [sel!(cut:), sel!(copy:), sel!(paste:), sel!(selectAll:)][i];
                // SAFETY: standard one-argument NSResponder actions, sent by a menu item.
                unsafe { app.sendAction_to_from(action, None, Some(item)) };
            }
        }
    }
);

// NSMenuItem holds a weak reference to its target.
pub struct Menu {
    _target: Retained<Target>,
}

pub fn install(tx: Tx) -> Option<Menu> {
    let mtm = MainThreadMarker::new()?;
    let app = NSApplication::sharedApplication(mtm);
    let bar = app.mainMenu()?;
    let submenu = |title: &str| {
        let title = NSString::from_str(title);
        let item = NSMenuItem::new(mtm);
        item.setTitle(&title);
        let menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &title);
        item.setSubmenu(Some(&menu));
        bar.addItem(&item);
        menu
    };
    let edit = submenu("Edit");
    let window = submenu("Window");
    // SAFETY: NSObject init, then our own selector on Target and standard
    // window actions on the responder chain. All objects stay on the main thread.
    unsafe {
        let target: Retained<Target> = msg_send![super(Target::alloc(mtm).set_ivars(tx)), init];
        for (i, (name, key)) in EDIT.into_iter().enumerate() {
            if i == 3 {
                edit.addItem(&NSMenuItem::separatorItem(mtm));
            }
            let item = edit.addItemWithTitle_action_keyEquivalent(
                &NSString::from_str(name),
                Some(sel!(nyxrEdit:)),
                &NSString::from_str(key),
            );
            item.setTag(i as isize);
            item.setTarget(Some(&target));
        }
        for (name, action, key) in [
            ("Close Window", sel!(performClose:), "w"),
            ("Minimize", sel!(performMiniaturize:), "m"),
            ("Zoom", sel!(performZoom:), ""),
            ("Bring All to Front", sel!(arrangeInFront:), ""),
        ] {
            window.addItemWithTitle_action_keyEquivalent(
                &NSString::from_str(name),
                Some(action),
                &NSString::from_str(key),
            );
        }
        app.setWindowsMenu(Some(&window));
        Some(Menu { _target: target })
    }
}
