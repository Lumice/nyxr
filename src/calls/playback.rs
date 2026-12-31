//! Sound controls available without leaving the call.

use super::{App, Device, MIC, OUTPUT};
use crate::app::{Act, Popup};
use crate::me::Page;

impl App {
    pub fn call_sound(&mut self) {
        let mut items = vec![
            ("Call volume".into(), Act::Volume(OUTPUT)),
            ("Microphone volume".into(), Act::Volume(MIC)),
            ("Choose microphone".into(), Act::PickDevice(true)),
            ("Choose speakers".into(), Act::PickDevice(false)),
            ("Voice settings".into(), Act::Settings(Page::Voice)),
        ];
        if crate::os::route().is_some() {
            items.retain(|(_, act)| !matches!(act, Act::PickDevice(_)));
            items.insert(0, ("Audio device".into(), Act::PickDevice(false)));
        }
        self.popup = Some(Popup::Menu { x: self.mouse.0, y: self.mouse.1, items });
    }

    pub fn pick_device(&mut self, mic: bool) {
        let mic = mic && crate::os::route().is_none();
        self.find_devices();
        self.device_menu(mic, self.mouse);
    }

    fn device_menu(&mut self, mic: bool, (x, y): (i32, i32)) {
        let route = crate::os::route();
        let now = route.as_ref().unwrap_or(if mic { &self.cfg.mic } else { &self.cfg.out });
        let default = Device { mic, name: "System default".into(), ..Default::default() };
        let items = std::iter::once(&default)
            .chain(self.voice.devices.iter().filter(|d| d.mic == mic))
            .map(|d| {
                let name = if d.id == *now { format!("{} (selected)", d.name) } else { d.name.clone() };
                (name, Act::Device(Box::new(d.clone())))
            })
            .collect();
        self.popup = Some(Popup::Menu { x, y, items });
    }

    pub fn devices_found(&mut self, list: Vec<Device>) {
        self.voice.devices = list;
        // The user may already have picked a device or closed this menu.
        if let Some(Popup::Menu { x, y, items }) = &self.popup {
            if let Some((_, Act::Device(d))) = items.first() {
                self.device_menu(d.mic, (*x, *y));
            }
        }
        self.all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_device_list_only_updates_the_picker_that_is_open() {
        let (mut a, _) = super::super::tests::sharing();
        a.pick_device(false);
        let speaker = Device { mic: false, name: "Desk speakers".into(), id: "desk".into() };
        let mic = Device { mic: true, name: "Headset".into(), id: "usb".into() };
        a.devices_found(vec![speaker, mic]);
        let Some(Popup::Menu { items, .. }) = &a.popup else { panic!() };
        assert_eq!(items.len(), 2);
        assert!(items[0].0.contains("selected"));
        assert_eq!(items[1].0, "Desk speakers");
        a.act(items[1].1.clone());
        assert_eq!(a.cfg.out, "desk");
        assert!(a.cfg.mic.is_empty());
        a.devices_found(vec![]);
        assert!(a.popup.is_none());
        a.call_sound();
        a.slide = Some((OUTPUT, crate::canvas::Rect::new(0, 0, 200, 1)));
        a.slide_to(65);
        a.flip(crate::me::Flip::Lift);
        let choice = a.choice(1);
        assert_eq!(choice.output, 65);
        assert!(choice.lift);
        assert_eq!(choice.gain, 100);
    }
}
