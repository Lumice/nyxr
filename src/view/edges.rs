//! Rows beyond the ends of the channel and server lists. A click reveals a
//! row without opening it or marking anything as read.

use super::*;

#[derive(Clone, Copy, Default)]
pub(super) struct Edges {
    above: Option<Target>,
    below: Option<Target>,
}

#[derive(Clone, Copy)]
struct Target {
    dy: i32,
    mention: bool,
}

impl Edges {
    pub(super) fn note(&mut self, list: Rect, row: Rect, (count, unread): (u32, bool)) {
        if count == 0 && !unread {
            return;
        }
        let dy = row.y + row.h / 2 - (list.y + list.h / 2);
        let edge = if dy < 0 { &mut self.above } else { &mut self.below };
        let mention = count > 0;
        // The nearest mention wins, then the nearest unread conversation.
        if edge.is_none_or(|old| (mention, old.dy.abs()) > (old.mention, dy.abs())) {
            *edge = Some(Target { dy, mention });
        }
    }

    pub(super) fn rail_mark(
        a: &App,
        p: Place,
        id: Id,
        tile: Option<&Tile>,
        pings: &HashMap<Id, (u32, bool)>,
    ) -> (u32, bool) {
        let badges = |id| pings.get(&id).copied().unwrap_or_default();
        match p {
            Place::Guild(g) => badges(g),
            Place::Dms if id != 0 => (a.d.badge_mentions(id), a.d.lit(id)),
            Place::Dms => badges(0),
            Place::Favs => {
                let Some(tile) = tile.filter(|t| !t.open) else { return (0, false) };
                tile.servers
                    .iter()
                    .copied()
                    .map(badges)
                    .fold((0, false), |(n, new), (m, fresh)| (n.max(m), new || fresh))
            }
        }
    }

    pub(super) fn draw(self, a: &mut App, cv: &mut Canvas, list: Rect, rail: bool) {
        let h = a.px(20.0);
        if list.h < 3 * h {
            return;
        }
        for target in [self.above, self.below].into_iter().flatten() {
            let up = target.dy < 0;
            let arrow = if up { "↑" } else { "↓" };
            let label = match (rail, target.mention) {
                (true, true) => "@",
                (true, false) => "New",
                (false, true) => "Mentions",
                (false, false) => "Unread",
            };
            let s = format!("{arrow} {label}");
            let w = (a.tw(&s, Face::Small) + a.px(18.0)).min(list.w - a.px(6.0));
            let y = if up { list.y } else { list.bottom() - h };
            let r = Rect::new(list.x + (list.w - w) / 2, y, w, h);
            let c = &a.theme.colors;
            let (bg, fg) = if target.mention { (c.danger, c.on_danger) } else { (c.accent, c.on_accent) };
            let rad = a.px(a.theme.shape.radius as f32).min(h / 2);
            cv.rrect(r, rad, bg);
            if a.hot(&r) {
                a.glow(cv, r, rad, fg);
            }
            a.centre(cv, &s, r, Face::Small, fg);
            a.on(r, Act::Reveal(rail, target.dy));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edges_prefer_nearby_mentions_on_each_side() {
        let mut edges = Edges::default();
        let list = Rect::new(0, 0, 100, 100);
        for y in [-190, -150, -110, -30, 120, 180, 230] {
            edges.note(list, Rect::new(0, y, 100, 20), (u32::from(matches!(y, -150 | -110 | 180 | 230)), true));
        }
        assert_eq!(edges.above.unwrap().dy, -150);
        assert_eq!(edges.below.unwrap().dy, 140);
    }
}
