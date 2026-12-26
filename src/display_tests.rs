//! Settings applied to messages that were already measured and drawn.
use super::*;
use crate::view::display::Change;

fn chat(change: Change) -> Act {
    Act::Flip(me::Flip::Chat(change))
}

#[test]
fn compact_names_share_the_line_and_spacing_only_separates_groups() {
    let mut d = desk();
    d.open(GENERAL, 998..1001);
    d.a.log().msgs[0].author.id = ME;
    d.paint();
    let line = |d: &Desk, id| d.a.find_text(&format!("words {id}")).unwrap();
    let original = line(&d, 998);
    d.a.act(chat(Change::Compact(true)));
    d.paint();
    let a = line(&d, 998);
    let b = line(&d, 999);
    let c = line(&d, 1000);
    assert!(a.y > original.y);
    assert!(d.a.hits.iter().any(|h| matches!(h.act, Act::Profile(ME)) && h.r.right() <= a.x && h.r.y == a.y));
    d.a.act(chat(Change::Gap(Some(5))));
    d.paint();
    assert_eq!(line(&d, 998).y, a.y - d.a.px(24.0));
    assert_eq!(line(&d, 999), b);
    assert_eq!(line(&d, 1000), c);
    d.a.act(chat(Change::Compact(false)));
    d.paint();
    assert_eq!(line(&d, 998), original);
}

#[test]
fn hiding_media_keeps_links_files_and_spoilers_in_place() {
    let mut d = desk();
    d.open(GENERAL, 1000..1001);
    let gif = "https://example.org/animation";
    let m = &mut d.a.log().msgs[0];
    m.content = gif.into();
    m.embeds.push(Embed { kind: "gifv".into(), url: gif.into(), ..Default::default() });
    let image = |flags| Attachment {
        filename: "image.png".into(),
        media: Media {
            content_type: "image/png".into(),
            width: 120,
            height: 75,
            url: "file".into(),
            proxy_url: "picture".into(),
            flags,
        },
        ..Default::default()
    };
    m.attachments.push(image(0));
    m.attachments.push(image(crate::attach::SPOILER as u32));
    m.message_snapshots.push(Snapshot { content: m.content.clone(), embeds: m.embeds.clone(), ..Default::default() });
    d.a.act(chat(Change::Previews));
    d.a.act(chat(Change::Uploads));
    d.paint();
    let urls = |u: &str| d.a.hits.iter().filter(|h| matches!(&h.act, Act::Url(url) if url == u)).count();
    assert_eq!(urls(gif), 2);
    assert_eq!(urls("file"), 1);
    assert!(d.a.hits.iter().any(|h| matches!(h.act, Act::Spoiler(1000))));
    assert!(!d.a.hits.iter().any(|h| matches!(h.act, Act::Zoom(_))));
    assert_eq!(d.a.log().msgs[0].flags, 0);
}

#[test]
fn underlines_show_without_hover_and_role_dots_leave_the_name_clickable() {
    use crate::view::display::Roles;
    let mut d = desk();
    d.open(GENERAL, 1000..1001);
    let guild = d.a.d.guilds.iter_mut().find(|g| g.id == TEA).unwrap();
    guild.members.insert(MIRA, Mem { roles: vec![33], ..Default::default() });
    guild.roles.insert(33, Role { id: 33, color: 0xdd9933, ..Default::default() });
    d.a.log().msgs[0].content = "[garden](https://example.org)".into();
    d.paint();
    let name = |d: &Desk| {
        d.a.hits
            .iter()
            .find(|h| {
                matches!(h.act, Act::Profile(MIRA))
                    && h.r.x >= d.a.area_msgs.x + d.a.px(crate::view::TEXT)
                    && h.r.x < d.a.area_msgs.right()
            })
            .unwrap()
            .r
    };
    let initial = name(&d);
    let link = d.a.hits.iter().find(|h| matches!(h.act, Act::Out(_))).unwrap().r;
    let at = ((link.bottom() - d.a.px(3.0)) * d.a.size.0 + link.x) as usize;
    let ink =
        |d: &Desk| d.px[at..at + link.w as usize].iter().filter(|&&p| p == (d.a.theme.colors.link & 0xffffff)).count();
    let before = ink(&d);
    d.a.act(chat(Change::Underline));
    d.paint();
    assert!(ink(&d) > before);
    d.a.act(chat(Change::Colour(Roles::Dots)));
    d.paint();
    assert!(name(&d).x > initial.x);
    d.a.act(chat(Change::Colour(Roles::Off)));
    d.paint();
    assert_eq!(name(&d), initial);
}

#[test]
fn the_interface_font_survives_theme_changes_and_can_be_reset() {
    fn first_font(items: &[(String, Act)]) -> Option<String> {
        items.iter().find_map(|(_, act)| match act {
            Act::Font(s) if !s.is_empty() => Some(s.clone()),
            Act::More(items) => first_font(items),
            _ => None,
        })
    }

    let mut d = desk();
    d.a.open_settings(me::Page::Chat);
    d.a.act(Act::ChooseFont);
    let Some(Popup::Menu { items, .. }) = &d.a.popup else { panic!("font list") };
    let Some(name) = first_font(items) else {
        assert_eq!(d.a.fonts.families().filter(|n| *n != crate::text::EMOJI_FONT).count(), 0);
        return;
    };
    d.a.act(Act::Font(name.clone()));
    assert_eq!(d.a.theme.fonts.ui, name);
    assert!(matches!(d.a.popup, Some(Popup::Settings { page: me::Page::Chat, .. })));
    d.a.set_theme("page");
    assert_eq!(d.a.theme.fonts.ui, name);
    let mut t = toml::Table::new();
    d.a.cfg.display.save(&mut t);
    assert_eq!(crate::view::display::Display::load(&t).font, name);
    d.a.act(Act::Font(String::new()));
    let fonts = crate::theme::load("page").unwrap().fonts;
    assert_eq!(d.a.theme.fonts.ui, d.a.fonts.pick(&fonts.ui));
    assert_eq!(d.a.theme.fonts.code, d.a.fonts.pick(&fonts.code));
}

#[test]
fn reduced_motion_follows_the_desktop_and_stops_a_glide_immediately() {
    use crate::motion::Reduce;
    let mut d = desk();
    d.a.motion.test = true;
    assert!(d.a.moves());
    d.a.notch(240.0);
    assert!(d.a.motion.at.is_some());
    d.on(Ev::Reduced(Some(true)));
    assert!(!d.a.moves());
    assert!(d.a.motion.at.is_none());
    d.on(Ev::Reduced(None));
    assert!(!d.a.moves());
    d.a.act(Act::Flip(me::Flip::Reduce(Reduce::Off)));
    d.on(Ev::Reduced(Some(true)));
    assert!(d.a.moves());
    d.a.act(Act::Flip(me::Flip::Reduce(Reduce::On)));
    d.on(Ev::Reduced(Some(false)));
    assert!(!d.a.moves());
    d.a.act(Act::Flip(me::Flip::Reduce(Reduce::System)));
    assert!(d.a.moves());
    let mut t = toml::Table::new();
    t.insert("smooth".into(), false.into());
    assert_eq!(Reduce::load(&t), Reduce::On);
    for choice in [Reduce::Off, Reduce::On, Reduce::System] {
        t.insert("reduce_motion".into(), choice.name().into());
        assert_eq!(Reduce::load(&t), choice);
    }
}

#[test]
fn saturation_changes_live_without_tinting_the_theme_file_or_changing_volume() {
    use crate::view::display::SATURATION;
    let mut d = desk();
    d.open(GENERAL, 1000..1001);
    let a = &mut d.a;
    let original = a.theme.to_toml();
    let grey = |c: u32| c & 255 == (c >> 8) & 255 && c & 255 == (c >> 16) & 255;
    let raw = a.theme.colors.mention_bg;
    a.slide = Some((SATURATION, Rect::new(0, 0, 100, 4)));
    a.slide_to(37);
    let middle = a.theme.colors.accent;
    assert_eq!(a.cfg.display.saturation, 37);
    a.slide_to(0);
    assert!(grey(a.theme.colors.accent) && grey(a.theme.colors.link) && grey(a.theme.readable(0xef5500)));
    assert_eq!(a.theme.colors.mention_bg >> 24, raw >> 24);
    assert_eq!(a.theme.to_toml(), original);
    a.slide_to(37);
    assert_eq!(a.theme.colors.accent, middle);
    a.up();
    assert!(a.cfg.volumes.is_empty());
    a.act(chat(Change::Saturation(100)));
    assert_eq!(a.theme.to_toml(), original);
    a.act(chat(Change::Saturation(0)));
    a.set_theme("page");
    assert!(grey(a.theme.colors.accent));
    let mut t = toml::Table::new();
    a.cfg.display.save(&mut t);
    assert_eq!(crate::view::display::Display::load(&t).saturation, 0);
}
