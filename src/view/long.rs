//! A long message opens where the reader already is. Heights in the log
//! count from the bottom, so growing a row also increases the scroll offset.

use super::*;

pub(super) const LINES: i32 = 18;
const CODE_LINES: i32 = 12;

impl App {
    pub(crate) fn show_more(&mut self, id: Id) {
        self.lay.expanded.insert(id);
        self.resize_message(id);
    }

    /// Keep the start of the message in place as either its text or a file grows.
    pub(crate) fn resize_message(&mut self, id: Id) {
        let Some(&(_, old)) = self.lay.heights.get(&id) else { return };
        let Some(mut log) = self.logs.remove(&self.chan) else { return };
        if let Some(i) = log.msgs.iter().position(|m| m.id == id) {
            self.stop_wheel();
            self.lay.forget(id);
            let height = self.height(&log, i, self.area_msgs.w);
            log.scroll = (log.scroll + (height - old) as f32).max(0.0);
            self.bar = None;
            self.sel = None;
            self.all();
        }
        self.logs.insert(self.chan, log);
    }

    /// Cut on an actual wrap boundary, including in a single very long line.
    /// Drop the rest from the selectable buffer and its hit targets. Copy code
    /// uses the source runs, so it still copies the whole block.
    pub(super) fn fold_text(&mut self, text: &mut TextBlock, room: i32, code: bool) -> bool {
        let limit = if code { room.min(CODE_LINES) } else { room }.max(1) as usize;
        let mut lines = text.buf.layout_runs();
        let Some(last) = lines.nth(limit - 1) else { return false };
        if lines.next().is_none() {
            return false;
        }
        let line = last.line_i;
        let end = last.glyphs.iter().map(|g| g.end).max().unwrap_or(0);
        text.buf.lines.truncate(line + 1);
        if end < text.buf.lines[line].text().len() {
            text.buf.lines[line].split_off(end);
            text.buf.shape_until_scroll(&mut self.fonts.fs, false);
        }
        text.h = text.buf.layout_runs().last().map_or(0, |l| (l.line_top + l.line_height).ceil() as i32);
        true
    }

    pub(super) fn more_button(&mut self, out: &mut Vec<Part>, id: Id, x: i32, y: i32, w: i32) -> i32 {
        let gap = self.px(4.0);
        let width = self.tw("Show more", Face::Ui) + self.px(24.0);
        let r = Rect::new(x, y + gap, width.min(w), self.px(30.0));
        out.push(Part { r, k: Pk::Button("Show more".into(), false), act: Some(Act::ShowMore(id)) });
        r.bottom() + gap
    }
}
