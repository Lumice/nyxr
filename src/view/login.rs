use super::*;
use crate::app::{KeyIn, K};

#[derive(Default)]
pub(crate) struct Login {
    pub(crate) view: Rect,
    pub(crate) at: f32,
    max: f32,
    first_hit: usize,
    // Keep the full rectangles for Tab and the arrows, even outside the clip.
    controls: Vec<Rect>,
}

impl Login {
    pub(super) fn clear_hits(&mut self) {
        self.controls.clear();
    }

    pub(crate) fn key_rect(&self, i: usize) -> Option<Rect> {
        self.controls.get(i.checked_sub(self.first_hit)?).copied()
    }
}

impl App {
    pub(crate) fn login_scroll(&mut self, at: f32) {
        let at = at.clamp(0., self.login.max);
        if std::mem::replace(&mut self.login.at, at) != at {
            self.all();
        }
    }

    pub(crate) fn login_reveal(&mut self, i: usize) {
        let Some(r) = self.login.key_rect(i) else { return };
        let view = self.login.view;
        let delta = if r.y < view.y || r.h > view.h { r.y - view.y } else { (r.bottom() - view.bottom()).max(0) };
        self.login_scroll(self.login.at + delta as f32);
    }

    pub(crate) fn login_key(&mut self, e: &KeyIn) -> bool {
        if self.popup.is_some() || e.ctrl || e.alt || e.shift || self.login.max == 0. {
            return false;
        }
        let jump = (self.login.view.h - self.px(24.)).max(1) as f32;
        let at = match e.k {
            K::PgUp => self.login.at - jump,
            K::PgDn => self.login.at + jump,
            K::Home => 0.,
            K::End => self.login.max,
            K::Up if self.keyboard_hit().is_none() => self.login.at - self.px(40.) as f32,
            K::Down if self.keyboard_hit().is_none() => self.login.at + self.px(40.) as f32,
            _ => return false,
        };
        self.keyboard_end();
        self.stop_wheel();
        self.login_scroll(at);
        true
    }

    fn login_fit(&mut self, height: i32, foot: i32) -> Rect {
        let (w, h) = self.size;
        let visible = height.min((h - foot).max(0));
        self.login.view = Rect::new(0, (h - visible - foot).max(0) / 2, w, visible);
        self.login.max = (height - visible) as f32;
        self.login.at = self.login.at.min(self.login.max);
        self.login.first_hit = self.hits.len();
        self.login.view.down(-(self.login.at.round() as i32))
    }

    pub(crate) fn login_hit(&mut self, r: Rect, act: Act) -> Rect {
        let hit = r.intersect(&self.login.view);
        self.login.controls.push(r);
        self.on(hit, act);
        hit
    }

    pub(crate) fn login_text(&mut self, cv: &mut Canvas, s: &str, r: Rect, f: Face, color: Color, centre: bool) {
        if cv.visible(&r) {
            let t = self.theme.clone();
            let (fam, size, bold) = f.get(&t, self.scale, self.cfg.size(Sz::Text));
            let ratio = r.w as f32 / self.tw(s, f).max(1) as f32;
            let size = size.min(size * ratio).min(r.h as f32);
            let low = self.fonts.cap(fam, size, bold) / 2;
            let spare = r.w - self.fonts.width(s, fam, size, bold);
            let x = r.x + if centre { spare.max(0) / 2 } else { 0 };
            self.fonts.text(cv, s, x, r.y + r.h / 2, low, r.right() - x, fam, size, bold, color, false);
        }
    }

    fn login_button(&mut self, cv: &mut Canvas, r: Rect, s: &str, act: Act, strong: bool) {
        let hit = self.login_hit(r, act);
        self.paint_login_button(cv, r, hit, s, strong);
    }

    fn paint_login_button(&mut self, cv: &mut Canvas, r: Rect, hit: Rect, label: &str, strong: bool) {
        let hot = !hit.empty() && self.hot(&hit);
        let col = self.button_ink(cv, r, hot, strong);
        self.login_text(cv, label, r.inset(self.px(4.)), Face::Ui, col, true);
    }

    pub(super) fn login_view(
        &mut self,
        cv: &mut Canvas,
        code: Option<(String, String)>,
        error: Option<String>,
        busy: bool,
    ) {
        let server = self.cfg.instance.strip_prefix("https://").unwrap_or(&self.cfg.instance).to_owned();
        if self.first_look.is_some() && code.is_none() && !busy {
            return self.first_look_view(cv, &server);
        }

        let c = self.theme.colors.clone();
        let pad = self.px(12.);
        let gap = self.px(8.);
        let line = self.px(if self.touch.on { 48. } else { 40. });
        let width = self.px(420.).min((self.size.0 - 2 * pad).max(1));
        let errors = self.wrap(error.as_deref().unwrap_or(""), width, Face::Ui);
        let accounts: Vec<_> = self.other_accounts().collect();
        let (rows, gaps) = if code.is_some() { (7, 2) } else { (4 + errors.len() as i32, 1) };
        let height = 2 * pad + rows * line + gaps * gap + (line + gap) * accounts.len() as i32;
        let area = self.login_fit(height, 0);
        let mut r = Rect::new((area.w - width) / 2, area.y + pad, width, line);
        let clip = cv.push_clip(self.login.view);
        self.login_text(cv, "nyxr", r, Face::Big, c.bright, true);
        r.y += line;
        self.centre(cv, &server, r, Face::Device, c.text);
        r.y += line;
        let bw = self.px(260.).min(width);
        let btn = |r: Rect| Rect::new((area.w - bw) / 2, r.y, bw, line);
        if let Some((code, url)) = code {
            self.login_text(cv, "Approve this code in your browser.", r, Face::Ui, c.muted, true);
            r.y += line;
            self.login_text(cv, &code, r, Face::Big, c.accent, true);
            r.y += line;
            self.login_button(cv, btn(r), "Open in browser", Act::Url(url), true);
            r.y += line + gap;
            self.login_button(cv, btn(r), "Copy code", Act::CopyText(code), false);
        } else if busy {
            self.login_text(cv, "Getting a sign-in code", r, Face::Ui, c.muted, true);
        } else {
            for message in errors.iter() {
                self.centre(cv, message, r, Face::Ui, c.danger);
                r.y += line;
            }
            self.login_button(cv, btn(r), "Sign in", Act::Login, true);
        }
        r.y += line + gap;
        self.login_button(cv, btn(r), "Change server", Act::ChangeServer, false);
        for i in accounts {
            r.y += line + gap;
            let name = format!("Switch to {}", self.cfg.accounts.label(i));
            self.login_button(cv, btn(r), &name, Act::Accounts(crate::accounts::Do::Use(i)), false);
        }
        cv.clip = clip;
        self.bar_beside(cv, Pane::Login, self.login.view, height, self.login.at);
    }

    fn first_look_view(&mut self, cv: &mut Canvas, server: &str) {
        let t = self.theme.clone();
        let c = &t.colors;
        let gap = self.px(8.);
        let pad = self.px(12.);
        let width = self.px(624.).min((self.size.0 - 2 * pad).max(1));
        let x = (self.size.0 - width) / 2;
        let count = self.first_look.as_ref().unwrap().theme_count();
        let columns = (width / self.px(146.).max(1)).clamp(1, 4) as usize;
        let layouts = if width >= self.px(208.) { 2 } else { 1 };
        let title = self.px(32.);
        let heading = self.px((self.metrics().channel - 4.).clamp(24., 30.));
        let card = self.px(64. + self.metrics().inset);
        let help_h = self.px(20.);
        let help = self.wrap("Change this later in Settings → Look.", width, Face::Small);
        let grid_h = |n: usize, cols: usize| n.div_ceil(cols) as i32 * (card + gap) - gap;
        let height = 2 * pad
            + title
            + help_h * help.len() as i32
            + 3 * gap
            + 2 * heading
            + grid_h(2, layouts)
            + grid_h(count, columns);

        let half = (width - gap) / 2;
        let both = half >= self.tw("Change server", Face::Ui) + 2 * gap;
        let actions = if both { 1 } else { 2 };
        let h = self.size.1.max(1);
        let line = self.px(if self.touch.on { 44. } else { 40. }).min(h / (actions + 2)).max(1);
        let server_h = help_h.min(h / 6);
        let space = gap.min(h / 16);
        let foot = server_h + line * actions + 2 * space + if both { 0 } else { space };
        let area = self.login_fit(height, foot);
        let clip = cv.push_clip(self.login.view);

        let mut r = Rect::new(x, area.y + pad, width, title);
        self.login_text(cv, "Choose a look", r, Face::Name, c.bright, false);
        r.y += title;
        for s in help.iter() {
            self.txt(cv, s, r.x, r.y + help_h / 2, r.w, Face::Small, c.muted);
            r.y += help_h;
        }
        r.y += gap;
        self.login_text(cv, "Layout", Rect { h: heading, ..r }, Face::Ui, c.text, false);
        r.y += heading;
        for (i, layout) in [Layout::Nyxr, Layout::Fluxer].into_iter().enumerate() {
            self.first_layout_card(cv, card_at(r, i, layouts, gap, card), layout);
        }
        r.y += grid_h(2, layouts) + 2 * gap;
        self.login_text(cv, "Theme", Rect { h: heading, ..r }, Face::Ui, c.text, false);
        r.y += heading;
        for i in 0..count {
            self.first_theme_card(cv, card_at(r, i, columns, gap, card), i);
        }
        cv.clip = clip;
        self.bar_beside(cv, Pane::Login, self.login.view, height, self.login.at);

        let y = self.login.view.bottom();
        cv.fill(Rect::new(x, y, width, self.px(1.).max(1)), c.border);
        self.centre(cv, server, Rect::new(x, y + space / 2, width, server_h), Face::Device, c.muted);
        let bw = if both { half.min(self.px(188.)) } else { width.min(self.px(260.)) };
        let span = if both { 2 * bw + gap } else { bw };
        let change = Rect::new((area.w - span) / 2, y + server_h + space, bw, line);
        let sign = if both { Rect { x: change.right() + gap, ..change } } else { change.down(line + space) };
        self.paint_login_button(cv, change, change, "Change server", false);
        self.on(change, Act::ChangeServer);
        self.paint_login_button(cv, sign, sign, "Sign in", true);
        self.on(sign, Act::Login);
    }
}

fn card_at(row: Rect, i: usize, columns: usize, gap: i32, height: i32) -> Rect {
    let col = (i % columns) as i32;
    let cols = columns as i32;
    let width = row.w + gap;
    let left = col * width / cols;
    let right = (col + 1) * width / cols - gap;
    Rect::new(row.x + left, row.y + (i / columns) as i32 * (height + gap), right - left, height)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::Arc;

    struct Settings(PathBuf);

    impl Drop for Settings {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn first(name: &str) -> (App, Settings) {
        let path = std::env::temp_dir().join(format!("nyxr-login-{name}-{}", std::process::id()));
        let settings = Settings(path);
        let mut a = App::new(crate::net::Net::opening(Arc::new(|_| {})), Config::load_in(&settings.0), 1.);
        a.first_look = Some(Box::default());
        a.sign_in();
        a.headless = true;
        (a, settings)
    }

    fn paint(a: &mut App) {
        let (w, h) = a.size;
        let mut px = vec![0; (w * h) as usize];
        a.paint(&mut Canvas { buf: &mut px, w, clip: Rect::new(0, 0, w, h) });
    }

    fn key(a: &mut App, k: K) {
        a.key(KeyIn { k, text: String::new(), ctrl: false, alt: false, shift: false });
    }

    #[test]
    fn layout_suggests_a_theme_until_one_is_picked() {
        let (mut a, settings) = first("choice");
        assert_eq!((a.cfg.layout, &*a.theme.name), (Layout::Nyxr, "wired"));
        a.system_scheme(Some(false));
        a.act(Act::FirstLook(Layout::Fluxer));
        assert_eq!(&a.theme.name, "familiar-light");
        a.system_scheme(Some(true));
        assert_eq!(&a.theme.name, "familiar-dark");

        // Explicitly choosing the suggested theme keeps it too.
        a.act(Act::FirstTheme("familiar-dark"));
        a.system_scheme(Some(false));
        a.act(Act::FirstLook(Layout::Nyxr));
        assert_eq!(&a.theme.name, "familiar-dark");
        a.act(Act::FirstTheme("page"));
        a.act(Act::FirstLook(Layout::Fluxer));
        assert_eq!(&a.theme.name, "page");

        let saved = Config::load_in(&settings.0);
        assert_eq!(saved.theme, "page");
        assert_eq!(saved.layout, Layout::Fluxer);
        assert_eq!(saved.lists, Layout::Fluxer.metrics().lists);
        assert!(!saved.follow_system);
    }

    #[test]
    fn enter_goes_on_with_the_marked_defaults() {
        let (mut a, settings) = first("defaults");
        key(&mut a, K::Enter);
        assert!(a.first_look.is_none());
        assert!(matches!(a.screen, Screen::Login { busy: true, .. }));
        let saved = Config::load_in(&settings.0);
        assert_eq!((saved.layout, saved.theme.as_str()), (Layout::Nyxr, "wired"));
    }

    #[test]
    fn tab_reveals_offscreen_choices_without_moving_sign_in() {
        let (mut a, _settings) = first("tab");
        a.resize(380, 300, 1.);
        paint(&mut a);
        let sign = a.hits.iter().find(|h| matches!(h.act, Act::Login)).unwrap().r;
        assert!(a.hits.iter().any(|h| matches!(h.act, Act::FirstTheme("print")) && h.r.empty()));

        for _ in 0..a.first_look.as_ref().unwrap().theme_count() + 2 {
            key(&mut a, K::Tab);
            paint(&mut a);
        }
        let h = a.keyboard_hit().unwrap();
        assert!(matches!(h.act, Act::FirstTheme("print")));
        assert!(!h.r.empty());
        assert!(h.r.bottom() <= a.login.view.bottom());
        assert_eq!(a.hits.iter().find(|h| matches!(h.act, Act::Login)).unwrap().r, sign);
        key(&mut a, K::Enter);
        assert_eq!(&a.theme.name, "print");
    }

    #[test]
    fn phone_scroll_never_puts_cards_over_the_sign_in_buttons() {
        let (mut a, _settings) = first("phone");
        a.touch.on = true;
        for (w, h, scale) in [(411, 760, 1.), (760, 390, 1.), (760, 390, 3.)] {
            a.resize(w, h, scale);
            a.covered(28, 24);
            paint(&mut a);
            key(&mut a, K::End);
            paint(&mut a);
            assert!(a.hits.iter().any(|h| matches!(h.act, Act::FirstTheme("print")) && !h.r.empty()));
            for act in [Act::Login, Act::ChangeServer] {
                let r =
                    a.hits.iter().find(|h| std::mem::discriminant(&h.act) == std::mem::discriminant(&act)).unwrap().r;
                assert!(!r.empty());
                assert!(r.y >= a.login.view.bottom());
                assert!(r.bottom() <= a.size.1);
            }
        }
    }
}
