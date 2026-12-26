//! Fields and pictures in link previews and bot messages.

use super::*;

pub(super) fn usable(m: &Media) -> bool {
    !m.proxy_url.is_empty() && m.width > 0 && m.height > 0
}

/// Pictures from the same page share one card. Keep their original indices
/// so saving the second picture doesn't save the first.
pub(super) struct Gallery<'a> {
    pictures: Vec<(usize, &'a Media)>,
    embeds: &'a [Embed],
    at: Option<(Id, Id)>,
}

impl<'a> Gallery<'a> {
    pub(super) fn group(embeds: &'a [Embed], index: usize, at: Option<(Id, Id)>) -> Option<Self> {
        let mut group = Self { pictures: Vec::new(), embeds, at };
        let key = embeds[index].url.trim_end_matches('/');
        if key.is_empty() || embeds.len() == 1 || embeds[index].video.is_some() {
            return Some(group);
        }
        let same = |e: &Embed| e.video.is_none() && e.url.trim_end_matches('/') == key;
        if embeds[..index].iter().any(same) {
            return None;
        }
        if !embeds[index + 1..].iter().any(same) {
            return Some(group);
        }
        for (i, e) in embeds.iter().enumerate().skip(index).filter(|(_, e)| same(e)) {
            let Some(m) = e.image.iter().chain(&e.thumbnail).find(|m| usable(m)) else { continue };
            if !group.pictures.iter().any(|(_, p)| p.proxy_url == m.proxy_url || !m.url.is_empty() && m.url == p.url) {
                group.pictures.push((i, m));
                if group.pictures.len() == 20 {
                    break;
                }
            }
        }
        Some(group)
    }

    pub(super) fn active(&self) -> bool {
        !self.pictures.is_empty()
    }
}

impl App {
    pub(super) fn gallery(&mut self, out: &mut Vec<Part>, group: &Gallery, x: i32, mut y: i32, w: i32) -> i32 {
        let gap = self.px(5.0);
        let columns = if group.pictures.len() > 4 { 3 } else { 2 };
        let columns = columns.min((w / self.px(110.0)).max(1) as usize);
        for row in group.pictures.chunks(columns) {
            let width = (w + gap) / row.len() as i32 - gap;
            let mut bottom = y;
            for (j, &(index, picture)) in row.iter().enumerate() {
                let left = x + j as i32 * (width + gap);
                let from = out.len();
                let open = if picture.url.is_empty() { &group.embeds[index].url } else { &picture.url };
                let (mw, _) = fit(picture.width, picture.height, width, self.px(220.0), self.scale);
                let end = self.media(out, picture, left + (width - mw) / 2, y, mw, open, false, false);
                bottom = bottom.max(end);
                self.star(out, from, || match group.at {
                    Some((chan, msg)) => Keep::embed(chan, msg, index, &group.embeds[index]),
                    None => Keep::url(open),
                });
            }
            y = bottom;
        }
        y
    }

    pub(super) fn embed_fields(&mut self, out: &mut Vec<Part>, mut fields: &[Field], at: Rect, guild: Id) -> i32 {
        let mut y = at.y;
        let gap = self.px(8.0);
        let limit = (at.w / self.px(115.0 * self.cfg.size(Sz::Text))).clamp(1, 3) as usize;
        while !fields.is_empty() {
            let count = fields.iter().take(limit).take_while(|f| f.inline).count().max(1);
            let width = (at.w + gap) / count as i32 - gap;
            let mut end = y;
            for (i, f) in fields[..count].iter().enumerate() {
                let x = at.x + i as i32 * (width + gap);
                let mut top = y;
                if !f.name.is_empty() {
                    top = self.markup(out, &format!("**{}**", f.name), x, top, width, guild, None);
                }
                end = end.max(self.markup(out, &f.value, x, top, width, guild, None));
            }
            fields = &fields[count..];
            y = end + gap;
        }
        y
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_share_a_card_but_keep_their_own_numbers() {
        let embeds: Vec<Embed> = serde_json::from_str(
            r#"[
            {"url":"https://a.b/", "color":"22", "fields":[{"inline":true,"value":null},{"name":null,"inline":null}]},
            {"url":"https://a.b", "image":{"proxy_url":"p1","width":300,"height":200}},
            {"url":"https://c.d", "author":{"name":"A","url":"https://c.d/author"}},
            {"url":"https://a.b", "image":{"proxy_url":"p1","width":300,"height":200}},
            {"url":"https://a.b", "thumbnail":{"proxy_url":"p2","width":200,"height":300}}
        ]"#,
        )
        .unwrap();
        assert_eq!(embeds[0].color, Some(22));
        assert!(embeds[0].fields[0].inline);
        assert!(!embeds[0].fields[1].inline);
        let group = Gallery::group(&embeds, 0, None).unwrap();
        assert_eq!(group.pictures.iter().map(|p| p.0).collect::<Vec<_>>(), [1, 4]);
        assert!(Gallery::group(&embeds, 1, None).is_none());
        assert!(!Gallery::group(&embeds, 2, None).unwrap().active());
    }
}
