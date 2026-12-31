//! Android has no tray.
use super::State;
use crate::net::Tx;

pub struct Item;

impl Item {
    pub fn new(_: State, _: Tx) -> Option<Self> {
        None
    }
    pub fn ready(&self) -> bool {
        false
    }
    pub fn update(&self, _: State) {}
}
