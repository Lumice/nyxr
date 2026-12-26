//! Roles members may choose for themselves. Read sections with the server
//! information, so an unopened server needs no extra requests or state.

use super::*;

mod edit;
pub(crate) use edit::Edit;

const ENABLED: &str = "SELF_ASSIGNABLE_ROLES_ENABLED";

#[derive(Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub(super) struct Section {
    #[serde(deserialize_with = "oid")]
    id: Id,
    #[serde(deserialize_with = "nul")]
    content: String,
    #[serde(deserialize_with = "nul")]
    roles: Vec<Choice>,
    #[serde(deserialize_with = "oid")]
    max_roles: u64,
    #[serde(deserialize_with = "ids")]
    required_role_ids: Vec<Id>,
}

#[derive(Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
struct Choice {
    #[serde(deserialize_with = "id")]
    id: Id,
    #[serde(deserialize_with = "nul")]
    description: String,
}

impl Section {
    fn eligible(&self, held: &[Id]) -> bool {
        self.required_role_ids.is_empty() || self.required_role_ids.iter().any(|id| held.contains(id))
    }

    fn count(&self, held: &[Id]) -> usize {
        self.roles.iter().filter(|r| held.contains(&r.id)).count()
    }

    fn visible(&self, g: &Guild, held: &[Id], id: Id) -> bool {
        id != g.id && g.roles.get(&id).is_some_and(|r| !r.managed) && (self.eligible(held) || held.contains(&id))
    }

    fn toggle(&self, g: &Guild, m: &Mem, id: Id) -> Option<Act> {
        if !self.visible(g, &m.roles, id) || !self.roles.iter().any(|r| r.id == id) {
            return None;
        }
        let name = &g.roles[&id].name;
        let path = format!("/guilds/{}/members/@me/roles/{id}", g.id);
        // A member may still give a role back after losing the prerequisite.
        if m.roles.contains(&id) {
            return Some(sure(format!("Give up {name}?"), req("DELETE", path, Value::Null, "Role removed.")));
        }
        let count = self.count(&m.roles);
        if m.quiet > crate::now() || self.max_roles > 1 && count as u64 >= self.max_roles {
            return None;
        }
        let put = req("PUT", path, Value::Null, "Role added.");
        if self.max_roles == 1 && count > 0 {
            let other = self
                .roles
                .iter()
                .filter(|r| m.roles.contains(&r.id))
                .filter_map(|r| g.roles.get(&r.id))
                .map(|r| r.name.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            Some(sure(format!("Replace {other} with {name}?"), put))
        } else {
            Some(Act::Do(Box::new(put)))
        }
    }
}

impl Overview {
    fn offers(&self) -> bool {
        self.features.iter().any(|f| f == ENABLED)
    }

    pub(super) fn can_pick(&self, d: &Data, g: &Guild) -> bool {
        let Some(m) = g.members.get(&d.me.id) else { return false };
        self.offers()
            && self.self_assignable_role_sections.iter().any(|s| s.roles.iter().any(|r| s.visible(g, &m.roles, r.id)))
    }
}

impl App {
    pub(crate) fn choice_lines(&self, a: &Admin, g: &Guild) -> Listing {
        let mut top = vec![("Back", Act::Admin(g.id, Page::Info))];
        let o = match &a.rows {
            Some(Ok(Rows::Overview(o))) => o,
            Some(Err(e)) => return (e.clone(), vec![("Retry", Act::Admin(g.id, Page::Choices))], vec![]),
            _ => return ("Loading".into(), top, vec![]),
        };
        if o.sections_allowed(&self.d, g.id) {
            top.push(("Edit sections", Act::Admin(g.id, Page::Sections)));
        }
        let Some(m) = g.members.get(&self.d.me.id) else {
            return ("Your membership is unavailable.".into(), top, vec![]);
        };
        if !o.offers() {
            return ("Role selection is off.".into(), top, vec![]);
        }
        let mut rows = vec![];
        for s in &o.self_assignable_role_sections {
            let mut shown = s.roles.iter().filter(|r| s.visible(g, &m.roles, r.id)).peekable();
            if shown.peek().is_none() {
                continue;
            }
            if !s.content.trim().is_empty() {
                let plain =
                    crate::text::plain(&self.cfg.display, &self.veil(&s.content), &|span| self.d.mention(span, g.id).0);
                for line in plain.lines().filter(|l| !l.trim().is_empty()) {
                    rows.push(Line { text: line.into(), col: Some(self.theme.colors.bright), ..Default::default() });
                }
            }
            let hint = if !s.eligible(&m.roles) {
                "You can only remove roles here.".into()
            } else {
                match s.max_roles {
                    0 => "Choose any".into(),
                    1 => "Choose one".into(),
                    n => format!("Choose up to {n} ({} selected)", s.count(&m.roles)),
                }
            };
            rows.push(heading(&hint));
            for choice in shown {
                let r = &g.roles[&choice.id];
                let main = s.toggle(g, m, r.id);
                rows.push(Line {
                    text: r.name.clone(),
                    sub: choice.description.clone(),
                    on: Some(m.roles.contains(&r.id)),
                    col: (main.is_some() && r.color != 0).then(|| self.theme.readable(r.color)),
                    main,
                    ..Default::default()
                });
            }
        }
        let note = if rows.is_empty() {
            "No roles available."
        } else if m.quiet > crate::now() {
            "You can only remove roles during a timeout."
        } else {
            "Choose your roles"
        };
        (note.into(), top, rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requirements_limits_swaps_and_timeouts() {
        let mut g = Guild { id: 1, ..Default::default() };
        for id in 1..=4 {
            g.roles.insert(id, Role { id, ..Default::default() });
        }
        let mut s:Section=serde_json::from_value(json!({"id":"7","content":null,"max_roles":"2","roles":[{"id":"2","description":null},{"id":3},{"id":4}],"required_role_ids":["8",9]})).unwrap();
        let mut m = Mem { roles: vec![2], ..Default::default() };
        assert!(s.toggle(&g, &m, 3).is_none());
        assert!(matches!(s.toggle(&g, &m, 2), Some(Act::Sure(..))));
        m.roles.push(9);
        assert!(matches!(s.toggle(&g, &m, 3), Some(Act::Do(_))));
        m.roles.push(3);
        assert!(s.toggle(&g, &m, 4).is_none());
        s.max_roles = 1;
        assert!(matches!(s.toggle(&g, &m, 4), Some(Act::Sure(..))));
        m.quiet = crate::now() + 60;
        assert!(s.toggle(&g, &m, 4).is_none());
        assert!(s.toggle(&g, &m, 2).is_some());
        assert!(s.toggle(&g, &m, 1).is_none());
    }
}
