//! Edit a single section locally. Fluxer takes the complete ordered list,
//! so compare with a fresh server snapshot before replacing it.

use super::*;

const MOST: usize = 25;
const SECTIONS: usize = 10;
const POWERFUL: [u8; 9] = [KICK, BAN, ADMIN, CHANNELS, GUILD, ROLES, MESSAGES, THREADS, TIMEOUT];

#[derive(Clone, Copy, Debug)]
pub enum Edit {
    Section(Id),
    Cancel,
    Toggle(Id),
    Require(Id),
    Earlier(Id),
    Save,
    Delete(Id),
    Confirm(Id),
}

fn edit(d: Edit) -> Act {
    Act::Sections(d)
}

fn powerful(r: &Role) -> bool {
    POWERFUL.iter().any(|bit| r.permissions & (1u64 << bit) != 0)
}

impl Section {
    fn wire(&self) -> Value {
        let roles: Vec<_> =
            self.roles.iter().map(|r| json!({"id":r.id.to_string(),"description":r.description})).collect();
        let need: Vec<_> = self.required_role_ids.iter().map(Id::to_string).collect();
        let mut v = json!({"content":self.content,"roles":roles,"required_role_ids":need,
            "max_roles":(self.max_roles!=0).then_some(self.max_roles)});
        if self.id != 0 {
            v["id"] = json!(self.id.to_string());
        }
        v
    }

    fn title(&self, n: usize) -> String {
        self.content
            .lines()
            .find(|line| !line.trim().is_empty())
            .map_or_else(|| format!("Section {}", n + 1), |s| s.to_string())
    }

    fn widens(&self, old: &Section) -> bool {
        !old.required_role_ids.is_empty()
            && (self.required_role_ids.is_empty()
                || self.required_role_ids.iter().any(|id| !old.required_role_ids.contains(id)))
    }
}

impl Admin {
    pub(crate) fn editing_section(&self) -> bool {
        self.page == Page::Sections && matches!(&self.rows, Some(Ok(Rows::Overview(o))) if o.draft.is_some())
    }
}

impl Overview {
    pub(crate) fn sections_allowed(&self, d: &Data, g: Id) -> bool {
        d.can(g, GUILD) && d.can(g, ROLES) && self.features.iter().any(|f| f == "SELF_ASSIGNABLE_ROLES")
    }

    fn elsewhere(&self, s: &Section, id: Id) -> bool {
        self.self_assignable_role_sections
            .iter()
            .any(|other| other.id != s.id && other.roles.iter().any(|r| r.id == id))
    }

    fn next_sections(&self, delete: Id, g: &Guild, rank: Rank) -> Result<Vec<Section>, &'static str> {
        let mut all = self.self_assignable_role_sections.clone();
        if delete != 0 {
            all.retain(|s| s.id != delete);
        } else {
            let s = self.draft.as_ref().ok_or("Open a section first.")?;
            if s.roles.is_empty() || s.roles.len() > MOST || s.required_role_ids.len() > MOST {
                return Err("Choose 1 to 25 roles and up to 25 prerequisites.");
            }
            let old = all.iter().find(|old| old.id == s.id);
            for item in &s.roles {
                let r = g.roles.get(&item.id).ok_or("A role was deleted. Reopen role sections.")?;
                if r.managed || r.id == g.id || self.elsewhere(s, r.id) {
                    return Err("Choose an unmanaged role outside the other sections.");
                }
                let opens = old.is_none_or(|o| s.widens(o) || !o.roles.iter().any(|x| x.id == item.id));
                if opens && r.rank() >= rank {
                    return Err("You can only offer roles below your own.");
                }
            }
            if s.id == 0 {
                all.push(s.clone());
            } else if let Some(old) = all.iter_mut().find(|old| old.id == s.id) {
                *old = s.clone();
            }
        }
        if all.len() > SECTIONS {
            return Err("Only 10 sections fit. Edit an existing section.");
        }
        if all.iter().any(|s| s.roles.is_empty()) {
            return Err("Give empty sections a role or delete them first.");
        }
        if all == self.self_assignable_role_sections {
            return Err("There are no changes to save.");
        }
        Ok(all)
    }
}

impl App {
    pub(crate) fn section_lines(&self, a: &Admin, g: &Guild) -> Listing {
        let top = vec![("Back", Act::Admin(g.id, Page::Overview))];
        let o = match &a.rows {
            Some(Ok(Rows::Overview(o))) => o,
            Some(Err(e)) => return (e.clone(), vec![("Retry", Act::Admin(g.id, Page::Sections))], vec![]),
            _ => return ("Loading".into(), top, vec![]),
        };
        if !o.sections_allowed(&self.d, g.id) {
            return ("You cannot manage these sections.".into(), vec![], vec![]);
        }
        if let Some(s) = &o.draft {
            let (title, top, mut rows) = self.edit_lines(g, o, s);
            if !o.problem.is_empty() {
                rows.insert(
                    0,
                    Line { text: o.problem.clone(), col: Some(self.theme.colors.danger), ..Default::default() },
                );
            }
            return (title, top, rows);
        }
        let mut top = top;
        let mut rows = vec![];
        if o.self_assignable_role_sections.len() < SECTIONS {
            top.push(("New section", edit(Edit::Section(0))));
        }
        if o.offers() {
            top.push(("Preview", Act::Admin(g.id, Page::Choices)));
        }
        rows.push(o.feature_line(
            g.id,
            "Let members choose their roles",
            ENABLED,
            "Enable role selection for members?",
            "Turn off role selection for members?",
        ));
        for (i, s) in o.self_assignable_role_sections.iter().enumerate() {
            let mut acts = vec![("Edit", edit(Edit::Section(s.id)))];
            if s.id != 0 {
                acts.push(("Delete", edit(Edit::Delete(s.id))));
            }
            let names: Vec<_> = s.roles.iter().filter_map(|r| g.roles.get(&r.id)).map(|r| r.name.as_str()).collect();
            rows.push(Line { text: s.title(i), sub: names.join(", "), acts, ..Default::default() });
        }
        if !o.problem.is_empty() {
            rows.insert(0, Line { text: o.problem.clone(), col: Some(self.theme.colors.danger), ..Default::default() });
        }
        ("Role sections".into(), top, rows)
    }

    fn edit_lines(&self, g: &Guild, o: &Overview, s: &Section) -> Listing {
        let top = vec![("Cancel", edit(Edit::Cancel)), ("Save", edit(Edit::Save))];
        let field = |title: &str, value: &str, hint, id: Id, field| {
            ask(title.into(), value, hint, field, req("", id.to_string(), Value::Null, ""))
        };
        let mut rows = vec![];
        let content = field("Section text", &s.content, "Shown above the roles", 0, "section_text");
        rows.push(Line {
            text: "Section text".into(),
            sub: s.content.clone(),
            acts: vec![("Edit", content)],
            ..Default::default()
        });
        let limit = if s.max_roles == 0 { String::new() } else { s.max_roles.to_string() };
        let set = field("Maximum roles", &limit, "1 to 25, empty for no limit", 0, "section_limit");
        rows.push(Line {
            text: "Maximum roles".into(),
            sub: if limit.is_empty() { "No limit".into() } else { limit },
            acts: vec![("Change", set)],
            ..Default::default()
        });
        let rank = self.d.rank(g.id, self.d.me.id);
        let mut roles: Vec<_> = g.roles.values().filter(|r| r.id != g.id).collect();
        roles.sort_by_key(|r| (std::cmp::Reverse(r.position), r.id));
        let menu = |need: bool| {
            let items: Vec<_> = roles
                .iter()
                .filter_map(|r| {
                    if need {
                        return (!s.required_role_ids.contains(&r.id))
                            .then(|| (r.name.clone(), edit(Edit::Require(r.id))));
                    }
                    if r.managed || r.rank() >= rank || o.elsewhere(s, r.id) || s.roles.iter().any(|a| a.id == r.id) {
                        return None;
                    }
                    let label = if powerful(r) { format!("{} (moderation powers)", r.name) } else { r.name.clone() };
                    Some((label, edit(Edit::Toggle(r.id))))
                })
                .collect();
            if items.is_empty() {
                vec![]
            } else {
                vec![("Add", Act::More(items))]
            }
        };
        let open = s.required_role_ids.is_empty();
        rows.push(Line {
            text: "Who can choose".into(),
            sub: if open { "Everyone" } else { "Members with any of these roles" }.into(),
            acts: if s.required_role_ids.len() < MOST { menu(true) } else { vec![] },
            ..Default::default()
        });
        for id in &s.required_role_ids {
            let name = g.roles.get(id).map_or_else(|| "Deleted role".into(), |r| r.name.clone());
            rows.push(Line { text: name, acts: vec![("Remove", edit(Edit::Require(*id)))], ..Default::default() });
        }
        rows.push(Line {
            text: "Roles to offer".into(),
            acts: if s.roles.len() < MOST { menu(false) } else { vec![] },
            ..Default::default()
        });
        for (i, item) in s.roles.iter().enumerate() {
            let role = g.roles.get(&item.id);
            let name = role.map_or_else(|| "Deleted role".into(), |r| r.name.clone());
            let describe = field(
                &format!("Describe {name}"),
                &item.description,
                "Up to 100 characters",
                item.id,
                "section_description",
            );
            let mut acts = vec![("Describe", describe)];
            if i > 0 {
                acts.push(("Move up", edit(Edit::Earlier(item.id))));
            }
            acts.push(("Remove", edit(Edit::Toggle(item.id))));
            rows.push(Line { text: name, sub: item.description.clone(), acts, ..Default::default() });
            if role.is_some_and(powerful) {
                rows.push(Line {
                    text: "This role gives moderation powers.".into(),
                    col: Some(self.theme.colors.danger),
                    ..Default::default()
                });
            }
        }
        ("Edit role section".into(), top, rows)
    }

    pub(crate) fn section_answer(&mut self, field: &str, id: Id, q: String) {
        let Some(Popup::Admin(a)) = self.under.as_deref_mut() else { return };
        let Some(Ok(Rows::Overview(o))) = &mut a.rows else { return };
        let Some(s) = &mut o.draft else { return };
        match field {
            "section_limit" if q.is_empty() => s.max_roles = 0,
            "section_limit" => match q.parse().ok().filter(|v| (1..=25).contains(v)) {
                Some(n) => s.max_roles = n,
                None => return self.say("Use 1 to 25 or clear the field for no limit."),
            },
            "section_text" if q.encode_utf16().count() <= 1000 => s.content = q,
            "section_text" => return self.say("Shorten the section text to 1000 characters."),
            "section_description" if q.encode_utf16().count() <= 100 => {
                if let Some(c) = s.roles.iter_mut().find(|c| c.id == id) {
                    c.description = q;
                }
            }
            _ => return self.say("Shorten the description to 100 characters."),
        }
        self.popup = self.under.take().map(|p| *p);
        self.all();
    }

    pub(crate) fn edit_sections(&mut self, action: Edit) {
        if self.popup.is_none() {
            self.popup = self.under.take().map(|p| *p);
        }
        let Some(Popup::Admin(a)) = &mut self.popup else { return };
        let Some(Ok(Rows::Overview(o))) = &mut a.rows else { return };
        let guild = a.guild;
        let Some(g) = self.d.guild(guild) else { return };
        if a.page != Page::Sections || !o.sections_allowed(&self.d, guild) {
            return;
        }
        let sections = &o.self_assignable_role_sections;
        match action {
            Edit::Section(id) => {
                o.draft =
                    if id == 0 { Some(Section::default()) } else { sections.iter().find(|s| s.id == id).cloned() };
                a.scroll = 0.0;
            }
            Edit::Cancel => {
                o.draft = None;
                a.scroll = 0.0;
            }
            Edit::Toggle(id) | Edit::Require(id) | Edit::Earlier(id) => {
                let Some(s) = &mut o.draft else { return };
                if matches!(action, Edit::Require(_)) {
                    if s.required_role_ids.contains(&id) {
                        s.required_role_ids.retain(|r| *r != id);
                    } else {
                        s.required_role_ids.push(id);
                    }
                } else if let Some(i) = s.roles.iter().position(|r| r.id == id) {
                    if matches!(action, Edit::Earlier(_)) {
                        s.roles.swap(i, i.saturating_sub(1));
                    } else {
                        s.roles.remove(i);
                    }
                } else {
                    s.roles.push(Choice { id, ..Default::default() });
                }
            }
            Edit::Delete(_) | Edit::Save | Edit::Confirm(_) => {
                let delete = match action {
                    Edit::Delete(id) | Edit::Confirm(id) => id,
                    _ => 0,
                };
                let next = match o.next_sections(delete, g, self.d.rank(guild, self.d.me.id)) {
                    Ok(v) => v,
                    Err(e) => return self.say(e),
                };
                if !matches!(action, Edit::Confirm(_)) {
                    let what = if let Some(i) = sections.iter().position(|s| s.id == delete) {
                        format!("Delete {}? Members keep their roles.", sections[i].title(i))
                    } else {
                        let Some(s) = &o.draft else { return };
                        let who = if s.required_role_ids.is_empty() { "everyone" } else { "eligible members" };
                        let warning = s.roles.iter().filter_map(|r| g.roles.get(&r.id)).any(powerful);
                        if warning {
                            format!("Offer roles with moderation powers to {who}?")
                        } else {
                            format!("Save these choices for {who}?")
                        }
                    };
                    let items = vec![(what, edit(Edit::Confirm(delete))), ("Cancel".into(), Act::Close)];
                    return self.over(Popup::Menu { x: self.mouse.0, y: self.mouse.1, items });
                }
                let before = sections.clone();
                let body = json!({"sections":next.iter().map(Section::wire).collect::<Vec<_>>()});
                let old = a.rows.take();
                a.scroll = 0.0;
                self.net.side(move |h| {
                    let update = || -> Result<Rows, String> {
                        let path = format!("/guilds/{guild}");
                        let mut fresh = h.get::<Overview>(&path)?;
                        if fresh.self_assignable_role_sections != before {
                            return Err("Sections changed elsewhere. Reopen them before saving.".into());
                        }
                        let bytes = h.call("PUT", &format!("{path}/self-assignable-roles"), Some(body))?;
                        fresh.self_assignable_role_sections =
                            serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
                        Ok(Rows::Overview(Box::new(fresh)))
                    };
                    let rows = match update() {
                        Ok(rows) => Ok(rows),
                        Err(e) => {
                            let mut rows = old?;
                            if let Ok(Rows::Overview(o)) = &mut rows {
                                o.problem = e;
                            }
                            rows
                        }
                    };
                    Some(Ev::AdminRows { guild, page: Page::Sections, rows })
                });
            }
        }
        self.all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn saving_one_section_preserves_the_rest_and_checks_access() {
        let mut g = Guild { id: 9, ..Default::default() };
        g.roles.insert(2, Role { id: 2, position: 5, ..Default::default() });
        let mut o:Overview=serde_json::from_value(json!({"self_assignable_role_sections":[
            {"id":"10","content":"one","roles":[{"id":"2","description":"hi"}],"required_role_ids":["3"],"max_roles":"1"},
            {"id":"11","content":"two","roles":[{"id":"4"}]}]})).unwrap();
        let mut s = o.self_assignable_role_sections[0].clone();
        s.content = "new".into();
        o.draft = Some(s.clone());
        let next = o.next_sections(0, &g, (4, std::cmp::Reverse(1))).unwrap();
        assert_eq!(next[1].wire(), o.self_assignable_role_sections[1].wire());
        assert_eq!(next[0].wire()["max_roles"], 1);
        assert_eq!(next[0].wire()["required_role_ids"], json!(["3"]));
        s.required_role_ids.clear();
        o.draft = Some(s);
        assert!(o.next_sections(0, &g, (4, std::cmp::Reverse(1))).is_err());
        assert!(o.next_sections(0, &g, (6, std::cmp::Reverse(1))).is_ok());
        assert!(Section::default().wire().get("id").is_none());
    }
}
