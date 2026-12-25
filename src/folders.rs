//! Server folders and the order of servers, as the synced settings have them.
//!
//! The settings hold a list of folders. The one with ID -1 is not a folder on
//! screen: its servers stand alone, so it can come more than once, between the
//! real ones.

use crate::app::{Act, App, Popup};
use crate::canvas::{with_alpha, Canvas, Color, Rect};
use crate::model::*;
use crate::net::Ev;
use crate::view::Face;
use serde_json::{json, Value};
use std::cmp::Reverse;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum What {
    Server(Id),
    Folder(i64),
}

#[derive(Clone, Copy, Debug)]
pub enum Do {
    Toggle(i64),
    Menu(i64),
    Move(What, bool),
}

/// One entry of the server list.
pub enum Item {
    Server(Id),
    Folder { key: i64, name: String, color: Option<Color>, servers: Vec<Id> },
}

fn key(f: &Folder) -> i64 {
    f.rest.get("id").and_then(Value::as_i64).unwrap_or(-1)
}

/// What to show for `folders`, given the servers this account is in, in the
/// order they stand. Servers no folder mentions come first.
pub fn arrange(servers: &[Id], folders: &[Folder]) -> Vec<Item> {
    let mut placed: Vec<Id> = Vec::new();
    let mut seen = Vec::new();
    let mut out = Vec::new();
    for f in folders {
        let k = key(f);
        if k != -1 && seen.contains(&k) {
            continue;
        }
        let mut here = Vec::new();
        for g in &f.guild_ids {
            if servers.contains(g) && !placed.contains(g) {
                placed.push(*g);
                here.push(*g);
            }
        }
        if here.is_empty() {
            continue;
        }
        seen.push(k);
        if k == -1 {
            out.extend(here.into_iter().map(Item::Server));
        } else {
            let name = f.rest.get("name").and_then(Value::as_str).unwrap_or_default().to_string();
            let color = f.rest.get("color").and_then(Value::as_u64).filter(|c| *c != 0);
            let color = color.map(|c| 0xff00_0000 | c as u32);
            out.push(Item::Folder { key: k, name, color, servers: here });
        }
    }
    let mut all: Vec<Item> = servers.iter().filter(|g| !placed.contains(g)).map(|g| Item::Server(*g)).collect();
    all.extend(out);
    all
}

/// One entry at the top level, keeping everything a folder came with.
enum Top {
    Server(Id),
    Folder(Folder),
}

/// Moves a server or folder one step up or down, among its neighbours on the
/// same level. Returns the new list, or nothing where there is no step to take.
pub fn shift(servers: &[Id], folders: &[Folder], what: What, up: bool) -> Option<Vec<Folder>> {
    let listed = |g: &Id| folders.iter().any(|f| f.guild_ids.contains(g));
    let mut top: Vec<Top> = servers.iter().filter(|g| !listed(g)).map(|g| Top::Server(*g)).collect();
    // How a stand-alone list looks, taken from one that is there.
    let loose = folders.iter().find(|f| key(f) == -1).map(|f| f.rest.clone());
    for f in folders {
        if key(f) == -1 {
            top.extend(f.guild_ids.iter().map(|g| Top::Server(*g)));
        } else {
            top.push(Top::Folder(f.clone()));
        }
    }
    let shown = |t: &Top| match t {
        Top::Server(g) => servers.contains(g),
        Top::Folder(f) => f.guild_ids.iter().any(|g| servers.contains(g)),
    };
    // The next one on screen in that direction.
    fn step<T>(v: &[T], from: usize, up: bool, ok: impl Fn(&T) -> bool) -> Option<usize> {
        if up {
            v[..from].iter().rposition(ok)
        } else {
            v[from + 1..].iter().position(ok).map(|i| i + from + 1)
        }
    }
    let inside = top.iter_mut().find_map(|t| match (t, what) {
        (Top::Folder(f), What::Server(g)) if f.guild_ids.contains(&g) => Some((f, g)),
        _ => None,
    });
    if let Some((f, g)) = inside {
        let from = f.guild_ids.iter().position(|x| *x == g)?;
        let to = step(&f.guild_ids, from, up, |x| servers.contains(x))?;
        f.guild_ids.swap(from, to);
    } else {
        let from = top.iter().position(|t| match (t, what) {
            (Top::Server(a), What::Server(b)) => *a == b,
            (Top::Folder(f), What::Folder(k)) => key(f) == k,
            _ => false,
        })?;
        let to = step(&top, from, up, shown)?;
        top.swap(from, to);
    }
    let mut out: Vec<Folder> = Vec::new();
    // Whether the last entry written is a list of stand-alone servers.
    let mut open = false;
    for t in top {
        match t {
            Top::Folder(f) => {
                out.push(f);
                open = false;
            }
            Top::Server(g) => {
                if !open {
                    let rest = loose.clone().unwrap_or_else(|| {
                        let v = json!({"id": -1, "name": null, "color": 0, "flags": 0, "icon": "folder"});
                        v.as_object().cloned().unwrap_or_default()
                    });
                    out.push(Folder { guild_ids: Vec::new(), rest });
                    open = true;
                }
                if let Some(f) = out.last_mut() {
                    f.guild_ids.push(g);
                }
            }
        }
    }
    Some(out)
}

/// The list as Fluxer takes it.
fn wire(folders: &[Folder]) -> Value {
    let one = |f: &Folder| {
        let mut v = f.rest.clone();
        let ids: Vec<String> = f.guild_ids.iter().map(Id::to_string).collect();
        v.insert("guild_ids".into(), ids.into());
        Value::Object(v)
    };
    folders.iter().map(one).collect()
}

impl App {
    fn server_ids(&self) -> Vec<Id> {
        self.d.guilds.iter().map(|g| g.id).collect()
    }

    /// Puts the servers in the order of the settings. Those no folder mentions
    /// come first, as in Fluxer's own client.
    pub fn order_guilds(&mut self) {
        let order: Vec<Id> = self.d.set.guild_folders.iter().flat_map(|f| f.guild_ids.iter().copied()).collect();
        if order.is_empty() {
            return;
        }
        self.d.guilds.sort_by_cached_key(|g| match order.iter().position(|o| *o == g.id) {
            Some(i) => (i + 1, Reverse(String::new())),
            None => (0, Reverse(g.name.clone())),
        });
    }

    pub fn arranged(&self) -> Vec<Item> {
        arrange(&self.server_ids(), &self.d.set.guild_folders)
    }

    /// "Move up" and "Move down", where there is somewhere to go.
    pub fn move_items(&self, what: What) -> Vec<(String, Act)> {
        let ids = self.server_ids();
        [("Move up", true), ("Move down", false)]
            .into_iter()
            .filter(|(_, up)| shift(&ids, &self.d.set.guild_folders, what, *up).is_some())
            .map(|(label, up)| (label.to_string(), Act::Folders(Do::Move(what, up))))
            .collect()
    }

    pub fn folder_act(&mut self, d: Do) {
        match d {
            Do::Toggle(k) => {
                if !self.cfg.folders.remove(&k) {
                    self.cfg.folders.insert(k);
                }
                self.cfg.save();
            }
            Do::Menu(k) => {
                let items = self.move_items(What::Folder(k));
                if !items.is_empty() {
                    self.popup = Some(Popup::Menu { x: self.mouse.0, y: self.mouse.1, items });
                }
            }
            Do::Move(what, up) => {
                let ids = self.server_ids();
                self.net.job(move |h| {
                    // Always change the newest copy; another client may have written.
                    let r = h.get::<Settings>("/users/@me/settings").and_then(|s| {
                        let v = shift(&ids, &s.guild_folders, what, up).ok_or("The order has changed. Try again.")?;
                        h.call("PATCH", "/users/@me/settings", Some(json!({"guild_folders": wire(&v)})))
                    });
                    match r.and_then(|b| serde_json::from_slice::<Settings>(&b).map_err(|e| e.to_string())) {
                        Ok(s) => Some(Ev::Settings(Box::new(s))),
                        Err(e) => Some(Ev::Failed(e)),
                    }
                });
            }
        }
        self.all();
    }

    /// The square for a folder: its servers in small while closed, and its
    /// first letter while open.
    pub fn folder_tile(
        &mut self,
        cv: &mut Canvas,
        r: Rect,
        name: &str,
        color: Option<Color>,
        servers: &[Id],
        open: bool,
    ) {
        let t = self.theme.clone();
        let c = &t.colors;
        let tint = color.unwrap_or(c.accent);
        let rad = self.px((t.shape.radius * 3 / 2) as f32);
        cv.rrect(r, rad, c.raised);
        cv.rrect(r, rad, with_alpha(tint, if self.hot(&r) { 90 } else { 50 }));
        if open {
            let s: String = name.chars().next().map_or_else(|| "-".into(), |c| c.to_uppercase().collect());
            self.centre(cv, &s, r, Face::Name, tint);
            return;
        }
        let gap = self.px(3.0);
        let side = (r.w - 3 * gap) / 2;
        for (i, id) in servers.iter().take(4).enumerate() {
            let at = Rect::new(
                r.x + gap + (i as i32 % 2) * (side + gap),
                r.y + gap + (i as i32 / 2) * (side + gap),
                side,
                side,
            );
            let Some(g) = self.d.guild(*id) else { continue };
            let (name, url) = (g.name.clone(), self.guild_picture(g));
            self.icon(cv, at, url, &name, *id, rad / 2);
        }
    }

    pub fn guild_picture(&self, g: &Guild) -> Option<String> {
        (!g.icon.is_empty())
            .then(|| format!("{}/icons/{}/{}.webp?size=128&animated=false", self.net.http.media, g.id, g.icon))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(id: i64, ids: &[Id]) -> Folder {
        let v = json!({"id": id, "name": if id == -1 { Value::Null } else { json!("Work") }, "color": 255, "flags": 1, "icon": "star", "later": [1]});
        Folder { guild_ids: ids.to_vec(), rest: v.as_object().cloned().unwrap() }
    }

    fn lists(v: &[Folder]) -> Vec<(i64, Vec<Id>)> {
        v.iter().map(|f| (key(f), f.guild_ids.clone())).collect()
    }

    #[test]
    fn moving_keeps_every_field_and_every_server() {
        // 9 is in no folder, 7 is in one but not loaded here.
        let v = [folder(-1, &[1]), folder(5, &[2, 7, 3]), folder(-1, &[4])];
        let here = [9, 1, 2, 3, 4];
        let down = shift(&here, &v, What::Folder(5), false).unwrap();
        assert_eq!(lists(&down), [(-1, vec![9, 1, 4]), (5, vec![2, 7, 3])]);
        let up = shift(&here, &v, What::Server(4), true).unwrap();
        assert_eq!(lists(&up), [(-1, vec![9, 1, 4]), (5, vec![2, 7, 3])]);
        // Inside a folder a server steps over the one nobody can see.
        let swapped = shift(&here, &v, What::Server(3), true).unwrap();
        assert_eq!(lists(&swapped)[1], (5, vec![3, 7, 2]));
        assert!(shift(&here, &v, What::Server(2), true).is_none());
        assert!(shift(&here, &v, What::Server(9), true).is_none());
        assert!(shift(&here, &v, What::Server(4), false).is_none());
        // Everything a folder came with goes back.
        let w = wire(&swapped);
        assert_eq!(w[1]["later"], json!([1]));
        assert_eq!((&w[1]["icon"], &w[1]["flags"], &w[1]["name"]), (&json!("star"), &json!(1), &json!("Work")));
        assert_eq!(w[1]["guild_ids"], json!(["3", "7", "2"]));
    }

    #[test]
    fn folders_show_what_is_there() {
        let v = [folder(5, &[2, 7]), folder(6, &[8]), folder(-1, &[2, 1])];
        let shown: Vec<(i64, Vec<Id>)> = arrange(&[9, 1, 2], &v)
            .into_iter()
            .map(|i| match i {
                Item::Server(g) => (-1, vec![g]),
                Item::Folder { key, servers, .. } => (key, servers),
            })
            .collect();
        assert_eq!(shown, [(-1, vec![9]), (5, vec![2]), (-1, vec![1])]);
    }
}
