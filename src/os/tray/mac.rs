use super::{State, Tx};
use objc2::rc::Retained;
use objc2::runtime::{NSObject, NSObjectProtocol};
use objc2::{define_class, msg_send, sel, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{NSImage, NSMenu, NSMenuItem, NSStatusBar, NSStatusItem, NSVariableStatusItemLength};
use objc2_foundation::NSString;
use std::cell::Cell;

define_class!(
    // SAFETY: AppKit targets live on the main thread.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "NyxrTray"]
    #[ivars = (Tx, Cell<State>)]
    struct Target;
    unsafe impl NSObjectProtocol for Target {}
    impl Target {
        #[unsafe(method(choose:))]
        fn choose(&self, item: &NSMenuItem) {
            let (tx, state) = self.ivars();
            state.get().click(item.tag() as i32, tx);
        }
    }
);

pub(super) struct Item {
    item: Retained<NSStatusItem>,
    target: Retained<Target>,
}

impl Item {
    pub fn new(state: State, tx: Tx) -> Option<Self> {
        let mtm = MainThreadMarker::new()?;
        let obj = Target::alloc(mtm).set_ivars((tx, Cell::new(state)));
        // SAFETY: inherited NSObject initializer.
        let target = unsafe { msg_send![super(obj), init] };
        let item = NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
        let tray = Self { item, target };
        tray.item.button(mtm)?;
        tray.update(state);
        Some(tray)
    }

    pub fn ready(&self) -> bool {
        self.item.isVisible()
    }

    pub fn update(&self, state: State) {
        let mtm = self.target.mtm();
        self.target.ivars().1.set(state);
        let menu = NSMenu::new(mtm);
        for (id, label) in state.menu() {
            let item = NSMenuItem::new(mtm);
            item.setTitle(&NSString::from_str(label));
            item.setTag(id as isize);
            // SAFETY: target lives as long as this menu and takes one menu item.
            unsafe {
                item.setTarget(Some(&self.target));
                item.setAction(Some(sel!(choose:)));
            }
            menu.addItem(&item);
        }
        self.item.setMenu(Some(&menu));
        if let Some(button) = self.item.button(mtm) {
            let name = if state.unread { "moon.fill" } else { "moon" };
            let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(
                &NSString::from_str(name),
                Some(&NSString::from_str("nyxr")),
            );
            button.setImage(image.as_deref());
            button.setTitle(&NSString::from_str(if image.is_none() { "nyxr" } else { "" }));
        }
    }
}

impl Drop for Item {
    fn drop(&mut self) {
        self.item.setMenu(None);
        NSStatusBar::systemStatusBar().removeStatusItem(&self.item);
    }
}
