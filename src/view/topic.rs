//! The full topic uses the same wrapping, emoji and links as a message.
use super::*;

impl App {
    pub(super) fn topic_view(&mut self, cv: &mut Canvas, scroll: &mut f32) {
        let Some(ch) = self.d.channels.get(&self.chan) else { return };
        let about = self.d.stages.get(&ch.id).and_then(|s| s.topic.as_ref()).unwrap_or(&ch.topic).clone();
        let (name, guild) = (ch.name.clone(), ch.guild_id);
        let pad = self.px(18.0);
        let head = self.px(52.0);
        let (sw, sh) = self.size;
        let w = self.px(540.0).min(sw - 2 * pad);
        let mut parts = Vec::new();
        let height = self.markup(&mut parts, &about, 0, 0, w - 2 * pad, guild, None);
        let h = (head + height + pad).min(sh - 2 * pad);
        let r = Rect::new((sw - w) / 2, (sh - h) / 2, w, h);
        self.panel(cv, r);
        let body = Rect::new(r.x + pad, r.y + head, w - 2 * pad, h - head - pad);
        self.txt(cv, &name, body.x, r.y + head / 2, body.w - head, Face::Name, self.theme.colors.bright);
        let side = self.px(28.0);
        self.cross(cv, Rect::new(body.right() - side, r.y + (head - side) / 2, side, side), Act::Close);
        *scroll = scroll.clamp(0.0, (height - body.h).max(0) as f32);
        let old = cv.push_clip(body);
        self.parts_view(cv, &parts, (body.x, body.y - *scroll as i32), body, 0, guild);
        cv.clip = old;
    }
}
