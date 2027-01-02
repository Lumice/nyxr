use super::{CallSign, State, Tx};
use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{Bool, NSObject, NSObjectProtocol};
use objc2::{define_class, msg_send, sel, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{NSImage, NSMenu, NSMenuItem, NSStatusBar, NSStatusItem, NSVariableStatusItemLength};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};
use std::cell::Cell;

define_class!(
    // SAFETY: AppKit targets live on the main thread.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "NyxrTray"]
    #[ivars = Tx]
    struct Target;
    unsafe impl NSObjectProtocol for Target {}
    impl Target {
        #[unsafe(method(choose:))]
        fn choose(&self, item: &NSMenuItem) {
            State::click(item.tag() as i32, self.ivars());
        }
    }
);

pub(super) struct Item {
    item: Retained<NSStatusItem>,
    target: Retained<Target>,
    state: Cell<Option<State>>,
}

fn image(state: State, tip: &NSString) -> Option<Retained<NSImage>> {
    let symbol =
        |name| NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str(name), Some(tip));
    let moon = symbol(if state.unread { "moon.fill" } else { "moon" })?;
    let Some(sign) = state.call_sign() else { return Some(moon) };
    let sign = match sign {
        CallSign::Waveform => symbol("waveform"),
        CallSign::Muted => symbol("mic.slash.fill"),
        CallSign::Deafened => symbol("headphones.slash").or_else(|| symbol("speaker.slash.fill")),
    }?;
    let gap = 3.0;
    let moon_size = moon.size();
    let sign_size = sign.size();
    let height = moon_size.height.max(sign_size.height);
    let box_size = NSSize::new(moon_size.width + gap + sign_size.width, height);
    let draw = RcBlock::new(move |_: NSRect| {
        moon.drawInRect(NSRect::new(NSPoint::new(0.0, (height - moon_size.height) / 2.0), moon_size));
        sign.drawInRect(NSRect::new(NSPoint::new(moon_size.width + gap, (height - sign_size.height) / 2.0), sign_size));
        Bool::YES
    });
    let image = NSImage::imageWithSize_flipped_drawingHandler(box_size, false, &draw);
    image.setTemplate(true);
    image.setAccessibilityDescription(Some(tip));
    Some(image)
}

impl Item {
    pub fn new(state: State, tx: Tx) -> Option<Self> {
        let mtm = MainThreadMarker::new()?;
        let obj = Target::alloc(mtm).set_ivars(tx);
        // SAFETY: inherited NSObject initializer.
        let target = unsafe { msg_send![super(obj), init] };
        let item = NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
        let tray = Self { item, target, state: Cell::new(None) };
        tray.item.button(mtm)?;
        tray.update(state);
        Some(tray)
    }

    pub fn ready(&self) -> bool {
        self.item.isVisible()
    }

    pub fn update(&self, state: State) {
        let mtm = self.target.mtm();
        let old = self.state.replace(Some(state));
        if old.is_none_or(|s| !s.menu().eq(state.menu())) {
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
        }
        if let Some(button) = self.item.button(mtm) {
            let tip = state.tooltip();
            let tip_changed = old.is_none_or(|s| s.tooltip() != tip);
            let tip = NSString::from_str(&tip);
            if tip_changed {
                button.setToolTip(Some(&tip));
            }
            if old.is_none_or(|s| s.unread != state.unread || s.call_sign() != state.call_sign()) {
                let image = image(state, &tip);
                button.setImage(image.as_deref());
                let title = if image.is_none() { tip } else { NSString::from_str("") };
                button.setTitle(&title);
            } else if tip_changed {
                if let Some(image) = button.image() {
                    image.setAccessibilityDescription(Some(&tip));
                } else {
                    button.setTitle(&tip);
                }
            }
        }
    }
}

impl Drop for Item {
    fn drop(&mut self) {
        self.item.setMenu(None);
        NSStatusBar::systemStatusBar().removeStatusItem(&self.item);
    }
}
