//! Browse image attachments in the loaded part of a conversation. Only the
//! open picture is requested, even when there are hundreds of neighbours.
use crate::app::{Act, App, Popup, Zoom};
use crate::canvas::{Canvas, Rect};
use crate::model::{Attachment, Id, Media};
use crate::view::Face;

impl Zoom {
    pub fn picture(m: &Media, open: &str, gif: bool) -> Self {
        Self {
            proxy: m.proxy_url.clone(),
            open: open.into(),
            w: m.width,
            h: m.height,
            anim: gif || crate::view::is_anim(m),
            ..Default::default()
        }
    }
}

pub(super) fn visible(file: &Attachment, revealed: bool) -> bool {
    let m = &file.media;
    m.width > 0
        && m.height > 0
        && !m.proxy_url.is_empty()
        && m.content_type.starts_with("image/")
        && m.content_type != "image/svg+xml"
        && (revealed || u64::from(m.flags) & crate::attach::SPOILER == 0)
}

impl App {
    pub fn hide_downloads(&self, channel: Id) -> bool {
        self.d
            .channels
            .get(&channel)
            .filter(|c| c.is_thread())
            .and_then(|c| self.d.channels.get(&c.parent_id))
            .is_some_and(|p| p.kind == 16 && p.flags & (1 << 15) != 0)
    }

    fn pictures(&self) -> impl Iterator<Item = &Attachment> {
        self.logs.get(&self.chan).into_iter().flat_map(|log| &log.msgs).filter(|m| !m.attachments.is_empty()).flat_map(
            |m| {
                let shown = self.revealed.contains(&m.id);
                let hidden = !shown && m.webhook_id == 0 && self.d.blocked(m.author.id);
                m.attachments.iter().filter(move |a| !hidden && visible(a, shown))
            },
        )
    }

    fn picture_index(&self, id: Id) -> Option<(usize, usize)> {
        if id == 0 {
            return None;
        }
        let mut files = self.pictures();
        let i = files.position(|a| a.id == id)?;
        Some((i, i + 1 + files.count()))
    }

    pub(crate) fn beside_picture(&self, id: Id, step: i32) -> Option<Zoom> {
        let (i, _) = self.picture_index(id)?;
        let next = i.checked_add_signed(step as isize)?;
        let a = self.pictures().nth(next)?;
        let mut z = Zoom::picture(&a.media, &a.media.url, false);
        z.attachment = a.id;
        Some(z)
    }

    pub fn step_picture(&mut self, step: i32) {
        let Some(Popup::Zoom(z)) = &self.popup else { return };
        let Some(z) = self.beside_picture(z.attachment, step) else { return };
        self.popup = Some(Popup::Zoom(z));
        self.all();
    }

    pub fn picture_head(&mut self, cv: &mut Canvas, z: &Zoom) {
        let Some((i, count)) = self.picture_index(z.attachment) else { return };
        let Some(a) = self.pictures().nth(i) else { return };
        let title = if a.description.is_empty() { a.filename.clone() } else { a.description.replace('\n', " ") };
        let (pad, side) = (self.px(6.), self.px(32.));
        let r = Rect::new(pad, pad, self.size.0 - 2 * pad, side + 2 * pad);
        self.panel(cv, r);
        let c = self.theme.colors.clone();
        let y = r.y + pad;
        let mut x = r.x + pad;
        let mut right = r.right() - pad - side;
        self.cross(cv, Rect::new(right, y, side, side), Act::Close);
        if count > 1 {
            let label = format!("{} / {count}", i + 1);
            let w = self.tw(&label, Face::Small) + 2 * pad;
            if i > 0 {
                self.button(cv, Rect::new(x, y, side, side), "<", Act::StepPicture(-1), false);
            }
            x += side;
            self.centre(cv, &label, Rect::new(x, y, w, side), Face::Small, c.text);
            x += w;
            if i + 1 < count {
                self.button(cv, Rect::new(x, y, side, side), ">", Act::StepPicture(1), false);
            }
            x += side + pad;
        }
        let copy = self.tw("Copy link", Face::Ui) + 4 * pad;
        if !self.hide_downloads(self.chan) && !z.open.is_empty() && right - x > copy + 2 * pad {
            right -= copy + pad;
            self.button(cv, Rect::new(right, y, copy, side), "Copy link", Act::CopyText(z.open.clone()), false);
        }
        self.txt(cv, &title, x + pad, y + side / 2, (right - x - 2 * pad).max(0), Face::Ui, c.bright);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_revealed_spoilers_join_the_gallery() {
        let mut a = Attachment {
            media: Media {
                width: 10,
                height: 20,
                proxy_url: "pic".into(),
                content_type: "image/png".into(),
                flags: crate::attach::SPOILER as u32,
                ..Default::default()
            },
            ..Default::default()
        };
        assert!(!visible(&a, false));
        assert!(visible(&a, true));
        a.media.content_type = "image/svg+xml".into();
        assert!(!visible(&a, true));
        a.media.content_type = "image/jpeg".into();
        a.media.proxy_url.clear();
        assert!(!visible(&a, true));
    }
}
