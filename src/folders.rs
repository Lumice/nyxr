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
    /// Takes a folder apart.
    Apart(i64),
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

impl Top {
    fn is(&self, what: What) -> bool {
        match (self, what) {
            (Top::Server(a), What::Server(b)) => *a == b,
            (Top::Folder(f), What::Folder(k)) => key(f) == k,
            _ => false,
        }
    }
}

type Rest = serde_json::Map<String, Value>;

/// The list by what stands at the top level, and how a stand-alone list looks,
/// taken from one that is there.
fn split(servers: &[Id], folders: &[Folder]) -> (Vec<Top>, Rest) {
    let listed = |g: &Id| folders.iter().any(|f| f.guild_ids.contains(g));
    let mut top: Vec<Top> = servers.iter().filter(|g| !listed(g)).map(|g| Top::Server(*g)).collect();
    let loose = folders.iter().find(|f| key(f) == -1).map(|f| f.rest.clone());
    for f in folders {
        if key(f) == -1 {
            top.extend(f.guild_ids.iter().map(|g| Top::Server(*g)));
        } else {
            top.push(Top::Folder(f.clone()));
        }
    }
    (top, loose.unwrap_or_else(|| blank(-1)))
}

/// What a new folder holds besides its servers.
fn blank(id: i64) -> Rest {
    let v = json!({"id": id, "name": null, "color": 0, "flags": 0, "icon": "folder"});
    v.as_object().cloned().unwrap_or_default()
}

fn join((top, loose): (Vec<Top>, Rest)) -> Vec<Folder> {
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
                    out.push(Folder { guild_ids: Vec::new(), rest: loose.clone() });
                    open = true;
                }
                if let Some(f) = out.last_mut() {
                    f.guild_ids.push(g);
                }
            }
        }
    }
    out
}

/// Moves a server or folder one step up or down, among its neighbours on the
/// same level. Returns the new list, or nothing where there is no step to take.
pub fn shift(servers: &[Id], folders: &[Folder], what: What, up: bool) -> Option<Vec<Folder>> {
    let (mut top, loose) = split(servers, folders);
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
        let from = top.iter().position(|t| t.is(what))?;
        let to = step(&top, from, up, shown)?;
        top.swap(from, to);
    }
    Some(join((top, loose)))
}

/// Where something from the server list is put down.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum To {
    /// Before something, or after it.
    Beside(What, bool),
    /// Into a folder. A server becomes a folder with both.
    Into(What),
}

/// Puts a server or folder somewhere else. Nothing where that changes nothing.
pub fn put(servers: &[Id], folders: &[Folder], what: What, to: To) -> Option<Vec<Folder>> {
    let target = match to {
        To::Beside(w, _) | To::Into(w) => w,
    };
    let (mut top, loose) = split(servers, folders);
    let was = wire(&join(split(servers, folders)));
    let has = |t: &Top, g: Id| matches!(t, Top::Folder(f) if f.guild_ids.contains(&g));
    let home = match what {
        What::Server(g) => top.iter().position(|t| has(t, g)),
        What::Folder(_) => None,
    };
    if target == what || matches!((to, home), (To::Into(w), Some(i)) if top[i].is(w)) {
        return None;
    }
    let mut left = None;
    let item = match (home, what) {
        (Some(i), What::Server(g)) => {
            if let Top::Folder(f) = &mut top[i] {
                f.guild_ids.retain(|x| *x != g);
                left = f.guild_ids.is_empty().then(|| key(f));
            }
            Top::Server(g)
        }
        _ => top.remove(top.iter().position(|t| t.is(what))?),
    };
    let at = top.iter().position(|t| t.is(target) || matches!(target, What::Server(g) if has(t, g)))?;
    let next = top.iter().filter_map(|t| if let Top::Folder(f) = t { Some(key(f)) } else { None }).max();
    let after = !matches!(to, To::Beside(_, false));
    match (&mut top[at], item) {
        // Beside a server in a folder, or on it: into that folder.
        (Top::Folder(f), Top::Server(g)) if matches!(target, What::Server(_)) => {
            let i = f.guild_ids.iter().position(|x| What::Server(*x) == target)?;
            f.guild_ids.insert(i + usize::from(after), g);
        }
        (Top::Folder(f), Top::Server(g)) if matches!(to, To::Into(_)) => f.guild_ids.push(g),
        (t, Top::Server(g)) if matches!(to, To::Into(_)) => {
            let Top::Server(first) = *t else { return None };
            *t = Top::Folder(Folder { guild_ids: vec![first, g], rest: blank(next.unwrap_or(0).max(0) + 1) });
        }
        (_, _) if matches!(to, To::Into(_)) => return None,
        (_, item) => top.insert(at + usize::from(after), item),
    }
    top.retain(|t| left.is_none_or(|k| !t.is(What::Folder(k))));
    let new = join((top, loose));
    (wire(&new) != was).then_some(new)
}

/// Puts the servers of a folder where the folder was.
fn apart(servers: &[Id], folders: &[Folder], k: i64) -> Option<Vec<Folder>> {
    let (mut top, loose) = split(servers, folders);
    let i = top.iter().position(|t| t.is(What::Folder(k)))?;
    let Top::Folder(f) = top.remove(i) else { return None };
    top.splice(i..i, f.guild_ids.into_iter().map(Top::Server));
    Some(join((top, loose)))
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
                let name = self.folder_name(k);
                let r = crate::admin::req("", k.to_string(), Value::Null, "");
                let name = crate::admin::ask("Name of the folder".into(), &name, "Folder name", "folder", r);
                let mut items = vec![("Rename folder".into(), name)];
                items.extend(self.move_items(What::Folder(k)));
                items.push(("Take the folder apart".into(), Act::Folders(Do::Apart(k))));
                self.popup = Some(Popup::Menu { x: self.mouse.0, y: self.mouse.1, items });
            }
            Do::Move(what, up) => self.edit_folders(move |ids, f| shift(ids, f, what, up)),
            Do::Apart(k) => self.edit_folders(move |ids, f| apart(ids, f, k)),
        }
        self.all();
    }

    pub fn folder_name(&self, k: i64) -> String {
        let f = self.d.set.guild_folders.iter().find(|f| key(f) == k);
        f.and_then(|f| f.rest.get("name")?.as_str()).unwrap_or_default().to_string()
    }

    pub fn rename_folder(&mut self, k: i64, name: String) {
        self.edit_folders(move |_, f| {
            let mut v = f.to_vec();
            v.iter_mut().find(|f| key(f) == k)?.rest.insert("name".into(), name.as_str().into());
            Some(v)
        });
    }

    /// The folder a server is in.
    pub fn folder_with(&self, g: Id) -> Option<i64> {
        let f = self.d.set.guild_folders.iter().find(|f| f.guild_ids.contains(&g));
        f.map(key).filter(|k| *k != -1)
    }

    /// Whether putting something there would change anything.
    pub fn may_put(&self, what: What, to: To) -> bool {
        put(&self.server_ids(), &self.d.set.guild_folders, what, to).is_some()
    }

    /// Changes the list of servers here at once, and then on Fluxer.
    pub fn edit_folders(&mut self, f: impl Fn(&[Id], &[Folder]) -> Option<Vec<Folder>> + Send + 'static) {
        let ids = self.server_ids();
        let Some(new) = f(&ids, &self.d.set.guild_folders) else { return };
        let old = std::mem::replace(&mut self.d.set.guild_folders, new);
        self.order_guilds();
        self.net.job(move |h| {
            // Always change the newest copy; another client may have written.
            let r = h.get::<Settings>("/users/@me/settings").and_then(|s| {
                let v = f(&ids, &s.guild_folders).ok_or("The order has changed. Try again.")?;
                h.call("PATCH", "/users/@me/settings", Some(json!({"guild_folders": wire(&v)})))
            });
            match r.and_then(|b| serde_json::from_slice::<Settings>(&b).map_err(|e| e.to_string())) {
                Ok(s) => Some(Ev::Settings(Box::new(s))),
                Err(e) => Some(Ev::Misplaced(crate::haul::Old::Servers(old), e)),
            }
        });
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
    fn dropping_servers_makes_and_ends_folders() {
        use What::*;
        let v = [folder(-1, &[1, 6]), folder(5, &[2, 3]), folder(-1, &[4])];
        let here = [1, 6, 2, 3, 4];
        let to = |w, t| put(&here, &v, w, t).map(|v| lists(&v));
        assert_eq!(to(Server(4), To::Beside(Server(1), false)), Some(vec![(-1, vec![4, 1, 6]), (5, vec![2, 3])]));
        assert_eq!(
            to(Server(1), To::Beside(Server(2), true)),
            Some(vec![(-1, vec![6]), (5, vec![2, 1, 3]), (-1, vec![4])])
        );
        assert_eq!(to(Server(1), To::Into(Folder(5))), Some(vec![(-1, vec![6]), (5, vec![2, 3, 1]), (-1, vec![4])]));
        assert_eq!(
            to(Server(2), To::Beside(Folder(5), true)),
            Some(vec![(-1, vec![1, 6]), (5, vec![3]), (-1, vec![2, 4])])
        );
        // One server on another makes a folder.
        assert_eq!(to(Server(4), To::Into(Server(1))), Some(vec![(6, vec![1, 4]), (-1, vec![6]), (5, vec![2, 3])]));
        assert_eq!(to(Folder(5), To::Beside(Server(1), false)), Some(vec![(5, vec![2, 3]), (-1, vec![1, 6, 4])]));
        // Where nothing changes.
        assert_eq!(to(Server(1), To::Beside(Server(6), false)), None);
        assert_eq!(to(Server(2), To::Into(Folder(5))), None);
        assert_eq!(to(Folder(5), To::Into(Server(1))), None);
        assert_eq!(to(Folder(5), To::Beside(Server(3), true)), None);
        // A folder ends with its last server.
        let v = [folder(5, &[2]), folder(-1, &[1])];
        let out = put(&[2, 1], &v, Server(2), To::Beside(Folder(5), true)).unwrap();
        assert_eq!(lists(&out), [(-1, vec![2, 1])]);
        assert_eq!(
            lists(&apart(&[1, 2, 3], &[folder(-1, &[1]), folder(5, &[2, 3])], 5).unwrap()),
            [(-1, vec![1, 2, 3])]
        );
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
