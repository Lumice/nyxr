//! Private notes about people, which only this account sees. Fluxer keeps them,
//! so every client of the account shows the same.

use crate::admin::{ask, req};
use crate::app::{Act, App};
use crate::model::*;
use serde::Deserialize;
use serde_json::json;

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Note {
    #[serde(deserialize_with = "oid")]
    id: Id,
    #[serde(deserialize_with = "nul")]
    note: String,
}

impl App {
    /// A note was written or removed, here or on another device.
    pub fn note_came(&mut self, n: Note) {
        if n.note.is_empty() {
            self.d.notes.remove(&n.id);
        } else {
            self.d.notes.insert(n.id, n.note);
        }
        self.all();
    }

    /// The question that changes the note about someone.
    pub fn note_ask(&self, user: Id) -> Act {
        // The box has one line.
        let was = self.d.notes.get(&user).map(|n| n.replace('\n', " ")).unwrap_or_default();
        let name = self.d.user_name(user, 0);
        let r = req("PUT", format!("/users/@me/notes/{user}"), json!({}), "");
        ask(format!("Note about {name}"), &was, "Empty for none", "note", r)
    }
}
