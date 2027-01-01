//! Window sizes in physical pixels, as in the script runner.

use super::*;
use crate::forward::Dest;

fn many_channels() -> Desk {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    for id in 300..315 {
        let c = Channel { id, guild_id: TEA, name: format!("room{id}"), ..Channel::default() };
        d.a.d.channels.insert(id, c);
    }
    d.a.resize(420, 500, 2.0);
    d
}

fn on_screen(d: &Desk) {
    for h in d.a.hits.iter().filter(|h| !h.r.empty()) {
        let r = h.r;
        assert!(r.x >= 0 && r.y >= 0 && r.right() <= d.a.size.0 && r.bottom() <= d.a.size.1, "{:?} at {r:?}", h.act);
    }
}

#[test]
fn the_selected_channel_is_visible_even_at_the_end() {
    let mut d = many_channels();
    let items = crate::switcher::choices(&d.a.d, [], d.a.chan, "");
    assert_eq!(items.len(), 12);
    for (sel, &item) in items.iter().enumerate() {
        let crate::switcher::Choice::Channel(id) = item else { panic!("expected channel") };
        d.a.popup = Some(Popup::Switcher { q: String::new(), sel, items: items.clone() });
        d.a.all();
        d.paint();
        on_screen(&d);
        assert!(d.a.hits.iter().any(|h| matches!(h.act, Act::Open(i) if i == id)));
    }
}

#[test]
fn forwarding_keeps_the_send_button_below_the_results_and_in_reach() {
    let mut d = many_channels();
    d.a.start_forward(999);
    d.a.forward_pick(Dest::Channel(RANDOM));
    d.paint();
    on_screen(&d);
    let send = d.a.hits.iter().find(|h| matches!(h.act, Act::ForwardSend)).unwrap();
    let last = d.a.hits.iter().rev().find(|h| matches!(h.act, Act::ForwardPick(_))).unwrap();
    assert!(last.r.bottom() < send.r.y);
}

#[test]
fn the_composer_leaves_room_to_write_and_read() {
    let mut d = many_channels();
    d.a.cfg.sizes[Sz::Text as usize] = 170;
    d.a.set_editor(&"a long draft ".repeat(20));
    for scale in [1.0, 1.25, 1.5, 2.0] {
        d.a.resize(420, 500, scale);
        d.paint();
        let ed = d.a.hits.iter().find(|h| matches!(h.act, Act::Editor(..))).unwrap().r;
        assert!(ed.w >= d.a.px(40.0) && d.a.area_msgs.h >= d.a.px(32.0), "{ed:?} {:?}", d.a.area_msgs);
        for h in &d.a.hits {
            if matches!(h.act, Act::Picker(_, None) | Act::Attach | Act::Poll(_)) {
                assert!(h.r.intersect(&ed).empty(), "{ed:?} {:?}", h.r);
            }
        }
    }
}

#[test]
fn the_channel_tools_stay_in_the_chat() {
    let mut d = many_channels();
    d.a.cfg.icons = false;
    d.a.d.channels.get_mut(&GENERAL).unwrap().name = "long".repeat(40);
    d.paint();
    // The title ends clear of the menu at the right edge.
    let x = d.a.size.0 - d.a.px(20.0);
    let y = d.a.px(24.0);
    let tool = d.a.hit(x, y).unwrap();
    assert!(tool.r.x >= d.a.area_msgs.x + d.a.px(64.0));
    d.a.pointer(x, y);
    d.a.click(false);
    d.paint();
    on_screen(&d);
    assert!(d.a.hits.iter().any(|h| matches!(h.act, Act::Search)));
    assert!(d.a.hits.iter().any(|h| matches!(h.act, Act::Pins)));
    assert!(d.a.hits.iter().any(|h| matches!(h.act, Act::People)));
}

#[test]
fn a_long_menu_fits_between_the_edges() {
    let mut d = many_channels();
    d.a.popup = Some(Popup::Menu { x: 415, y: 499, items: vec![("answer".repeat(30), Act::Open(GENERAL))] });
    d.paint();
    on_screen(&d);
}

#[test]
fn the_profile_buttons_are_inside_the_window() {
    let mut d = many_channels();
    for full in [false, true] {
        d.a.popup = Some(Popup::Profile(Sheet {
            user: MIRA,
            at: Rect::new(400, 490, 0, 0),
            full,
            tab: 0,
            scroll: 0.0,
            data: None,
            quick: None,
        }));
        d.a.all();
        d.paint();
        on_screen(&d);
    }
}

#[test]
fn a_long_name_leaves_the_bot_tag_visible() {
    let mut d = desk();
    d.open(GENERAL, 1000..1001);
    d.a.d.users.get_mut(&MIRA).unwrap().global_name = "long".repeat(40);
    d.a.log().msgs[0].author.bot = true;
    d.a.resize(420, 500, 1.0);
    d.paint();
    let name =
        d.a.hits
            .iter()
            .find(|h| matches!(h.act, Act::Profile(MIRA)) && h.r.x >= d.a.area_msgs.x + d.a.px(crate::view::TEXT))
            .unwrap()
            .r;
    let tag = d.a.tw("BOT", crate::view::Face::MsgTag) + d.a.px(10.0);
    assert!(name.right() + tag <= d.a.area_msgs.right() - d.a.px(crate::view::EDGE));
}

#[test]
fn text_scrolled_behind_the_title_does_not_change_the_pointer() {
    let mut d = desk();
    d.open(GENERAL, 1000..1001);
    d.a.log().msgs[0].content = "a".repeat(4000);
    d.a.resize(420, 500, 1.0);
    d.paint();
    let x = d.a.area_msgs.x + d.a.px(crate::view::TEXT) + 1;
    d.a.pointer(x, d.a.area_msgs.y + 1);
    assert!(d.a.over_text());
    d.a.pointer(x, d.a.px(24.0));
    assert!(!d.a.over_text());
}

#[test]
fn message_buttons_do_not_take_clicks_on_the_server_list() {
    let mut d = many_channels();
    d.a.cfg.icons = false;
    d.paint();
    let r = d.a.area_msgs;
    d.a.pointer(r.x + 5, r.bottom() - d.a.px(22.0));
    d.paint();
    let bar = d.a.bar.unwrap().2;
    assert_eq!(bar.intersect(&r), bar);
}

#[test]
fn short_settings_keep_the_pages_and_their_contents_in_reach() {
    let mut d = many_channels();
    for (w, h, scale) in [(420, 500, 2.0), (1180, 500, 1.5)] {
        d.a.resize(w, h, scale);
        d.a.open_settings(crate::me::Page::Look);
        d.paint();
        on_screen(&d);
        // What doesn't fit is in a menu.
        let holds = |a: &Act, f: fn(&Act) -> bool| matches!(a, Act::More(v) if v.iter().any(|(_, a)| f(a)));
        let new = |a: &Act| matches!(a, Act::Make(crate::maker::Do::New));
        assert!(d.a.hits.iter().any(|h| new(&h.act) || holds(&h.act, new)));
        let status = |a: &Act| matches!(a, Act::Settings(crate::me::Page::Status));
        if let Some(menu) = d.a.hits.iter().find(|h| holds(&h.act, status)) {
            d.a.act(menu.act.clone());
            d.paint();
            on_screen(&d);
        }
        let status = d.a.hits.iter().find(|h| matches!(h.act, Act::Settings(crate::me::Page::Status))).unwrap();
        d.a.act(status.act.clone());
        assert!(matches!(d.a.popup, Some(Popup::Settings { page: crate::me::Page::Status, .. })));
    }
}

#[test]
fn narrow_inbox_filters_remain_reachable() {
    let mut d = many_channels();
    d.a.resize(700, 600, 2.0);
    d.a.inbox_act(crate::inbox::Do::Open);
    d.paint();
    on_screen(&d);
    let menu = d.a.hits.iter().find(|h| matches!(h.act, Act::More(_))).unwrap();
    d.a.act(menu.act.clone());
    d.paint();
    on_screen(&d);
    assert_eq!(d.a.hits.iter().filter(|h| matches!(h.act, Act::Inbox(crate::inbox::Do::Filter(_)))).count(), 3);
}

#[test]
fn a_long_menu_scrolls_without_squeezing_its_rows_together() {
    let mut d = many_channels();
    let items = (0..40).map(|id| (format!("Save file {id}"), Act::Open(id))).collect();
    d.a.popup = Some(Popup::Menu { x: 400, y: 450, items });
    d.paint();
    let first = d.a.hits.iter().find(|h| matches!(h.act, Act::Open(0))).unwrap();
    assert!(first.r.h >= d.a.px(20.0));
    assert!(!d.a.hits.iter().any(|h| matches!(h.act, Act::Open(39))));
    d.a.wheel(-5000.0);
    d.paint();
    on_screen(&d);
    assert!(!d.a.hits.iter().any(|h| matches!(h.act, Act::Open(0))));
    let last = d.a.hits.iter().find(|h| matches!(h.act, Act::Open(39))).unwrap();
    assert!(last.r.h >= d.a.px(20.0));
}

#[test]
fn empty_picker_explains_the_blank_grid() {
    let mut d = desk();
    d.a.resize(800, 600, 1.0);
    for tab in [Tab::Emoji, Tab::Stickers, Tab::Gifs, Tab::Favs] {
        d.a.popup = Some(Popup::Picker { tab, q: "nothingmatches".into(), react: None, scroll: 0.0 });
        d.a.all();
        d.paint();
        // The middle of the grid should have text even when there are no cells.
        let middle = &d.px.as_chunks::<800>().0[260..360];
        assert!(middle.iter().any(|row| row[440..660].iter().any(|&p| p != row[400])));
    }
}

#[test]
fn profile_picture_actions_line_up_even_when_only_one_can_be_removed() {
    let mut d = desk();
    d.a.popup = Some(Popup::Settings { page: me::Page::Profile, scroll: 0.0, q: String::new() });
    let mut account = Account::default();
    account.user.avatar = "picture".into();
    d.a.edits = Some(d.a.form_for(account));
    for (width, scale) in [(1180, 1.0), (800, 1.5), (420, 2.0)] {
        d.a.resize(width, 740, scale);
        d.paint();
        on_screen(&d);
        let changes: Vec<_> = d.a.hits.iter().filter(|h| matches!(h.act, Act::Picture(_))).collect();
        assert_eq!(changes.len(), 2);
        assert_eq!(changes[0].r.x, changes[1].r.x);
    }
}

#[test]
fn profile_message_has_room_for_both_lines_and_a_send_button() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    d.a.set_theme("page");
    for full in [false, true] {
        d.a.popup = Some(Popup::Profile(Sheet {
            user: MIRA,
            at: Rect::new(400, 490, 0, 0),
            full,
            tab: 0,
            scroll: 0.0,
            data: None,
            quick: None,
        }));
        for scale in [1.0, 1.5] {
            d.a.resize(800, 600, scale);
            d.paint();
            if scale == 1.0 {
                d.a.typed("first\nsecond");
                d.paint();
            }
            let field = d.a.hits.iter().find(|h| matches!(h.act, Act::CardField)).unwrap().r;
            let send = d.a.hits.iter().find(|h| matches!(h.act, Act::CardSend)).unwrap().r;
            assert!(field.h - 2 * d.a.px(8.0) >= (2.5 * d.a.theme.fonts.size * scale).ceil() as i32);
            assert!(send.h >= d.a.px(30.0) && send.x > field.right());
            on_screen(&d);
        }
    }
}

#[test]
fn editing_a_profile_makes_room_for_save_without_hiding_the_field() {
    let mut d = desk();
    d.a.resize(800, 600, 1.5);
    d.a.popup = Some(Popup::Settings { page: me::Page::Profile, scroll: 10000.0, q: String::new() });
    d.a.edits = Some(d.a.form_for(Account::default()));
    d.paint();
    let bio = |d: &Desk| d.a.hits.iter().find(|h| matches!(h.act, Act::Field(3))).unwrap().r;
    let before = bio(&d);
    assert!(d.a.size.1 - before.bottom() < d.a.px(40.0));
    d.a.pointer(before.x + 10, before.y + 10);
    d.a.click(false);
    d.a.typed("Hello");
    d.paint();
    let save = d.a.hits.iter().find(|h| matches!(h.act, Act::SaveProfile)).unwrap().r;
    assert!(bio(&d).bottom() < save.y);
    assert_eq!(before.h, bio(&d).h);
}

#[test]
fn unread_banner_has_its_own_space_above_tall_posts() {
    let mut d = desk();
    d.a.resize(800, 600, 1.5);
    d.open(GENERAL, 960..1001);
    let log = d.a.log();
    log.mark = 965;
    log.told = false;
    log.msgs.last_mut().unwrap().content = "a full line\n".repeat(17);
    d.paint();
    let banner = d.a.hits.iter().find(|h| matches!(h.act, Act::ToNew(_))).unwrap();
    let row = d.a.hits.iter().find(|h| matches!(h.alt, Some(Act::MsgMenu(1000)))).unwrap();
    assert!(row.r.y >= banner.r.bottom(), "{:?} {:?}", row.r, banner.r);
    d.a.act(banner.act.clone());
    d.paint();
    assert!(!d.a.hits.iter().any(|h| matches!(h.act, Act::ToNew(_))));
}

#[test]
fn devices_with_the_same_long_prefix_look_different_in_settings_and_menus() {
    let mut d = desk();
    d.a.resize(800, 600, 1.5);
    for menu in [false, true] {
        let mut picture = |port: &str| {
            let name = format!("alsa_output.usb-Example_Studio_Audio_Adapter_Serial_Number_0123456789.{port}");
            let device = crate::calls::Device { name: name.clone(), id: name.clone(), mic: false };
            if menu {
                let items = vec![(name, Act::Device(Box::new(device)))];
                d.a.popup = Some(Popup::Menu { x: 10, y: 10, items });
            } else {
                d.a.voice.devices = vec![device];
                d.a.popup = Some(Popup::Settings { page: me::Page::Voice, scroll: 10000.0, q: String::new() });
            }
            d.a.all();
            d.paint();
            assert!(d.a.hits.iter().any(|h| matches!(&h.act, Act::Device(v) if !v.id.is_empty() && !h.r.empty())));
            d.px.clone()
        };
        assert!(picture("analog-stereo") != picture("digital-hdmi"), "menu: {menu}");
    }
}

#[test]
fn picture_shape_is_one_choice_like_the_other_appearance_choices() {
    let mut d = desk();
    d.a.popup = Some(Popup::Settings { page: me::Page::Interface, scroll: 10000.0, q: String::new() });
    d.paint();
    let shapes: Vec<_> = d.a.hits.iter().filter(|h| matches!(h.act, Act::Faces(_))).collect();
    assert_eq!(shapes.len(), 3);
    assert!(shapes.iter().all(|h| h.r.y == shapes[0].r.y && h.r.h == d.a.px(30.0)));
}

#[test]
fn controls_in_the_settings_never_cover_each_other() {
    let mut d = desk();
    for (w, h, scale) in [(1360, 900, 1.0), (900, 460, 1.0), (470, 760, 1.0), (800, 600, 1.5)] {
        d.a.resize(w, h, scale);
        for (name, page) in me::PAGES {
            for scroll in [0.0, 10000.0] {
                d.a.popup = Some(Popup::Settings { page, scroll, q: String::new() });
                d.a.all();
                d.paint();
                on_screen(&d);
                let high = d.a.px(30.0);
                let all: Vec<_> = d.a.hits.iter().map(|h| h.r).filter(|r| r.h == high).collect();
                for (i, r) in all.iter().enumerate() {
                    let other = all[..i].iter().find(|o| !o.intersect(r).empty());
                    assert!(other.is_none(), "{name} at {w} x {h}: {r:?} covers {other:?}");
                }
            }
        }
    }
}

#[test]
fn the_chosen_option_stands_out_in_every_theme() {
    use crate::{theme::Rule, tint::contrast};
    let mut d = desk();
    for name in crate::theme::builtin() {
        d.a.set_theme(&name);
        let ink = d.a.ink();
        let c = &d.a.theme.colors;
        let back = if d.a.theme.shape.rule == Rule::Double { c.bg } else { c.raised };
        assert!(contrast(ink.chosen, back) >= 3.0 && contrast(ink.quiet, back) >= 3.0, "{name}");
        assert!(contrast(c.text, back) >= 4.5, "{name}");
    }
}

#[test]
fn sliders_and_buttons_of_the_settings_end_on_one_line() {
    let mut d = desk();
    for (w, h, scale) in [(1360, 900, 1.0), (900, 760, 1.0), (470, 760, 1.0), (1000, 900, 1.5)] {
        d.a.resize(w, h, scale);
        d.a.act(Act::Settings(me::Page::Voice));
        d.paint();
        let ends = |f: &dyn Fn(&Act) -> bool| -> Vec<i32> {
            d.a.hits.iter().filter(|h| f(&h.act)).map(|h| h.r.right()).collect()
        };
        let button = ends(&|a| matches!(a, Act::TryMic));
        // What can be dragged goes a little past the line.
        let past = d.a.px(10.0) - d.a.px(6.0);
        let sliders = ends(&|a| matches!(a, Act::Volume(_)));
        assert!(!sliders.is_empty() && sliders.iter().all(|x| x - past == button[0]), "{sliders:?} {button:?}");
    }
}

#[test]
fn the_keyboard_moves_a_slider_of_the_settings() {
    use crate::view::display::SATURATION;
    let mut d = desk();
    d.a.act(Act::Settings(me::Page::Chat));
    d.paint();
    d.a.keyboard_at(&Act::Volume(SATURATION));
    d.paint();
    d.press_key(K::Left, false);
    d.press_key(K::Left, false);
    assert_eq!(d.a.cfg.display.saturation, 90);
    d.press_key(K::Right, false);
    assert_eq!(d.a.cfg.display.saturation, 95);
    assert!(matches!(d.a.keyboard_hit().map(|h| &h.act), Some(Act::Volume(SATURATION))));
    d.press_key(K::Tab, false);
    assert!(!matches!(d.a.keyboard_hit().map(|h| &h.act), Some(Act::Volume(SATURATION))));
}

#[test]
fn settings_are_found_by_their_words_their_group_and_their_page() {
    let mut d = desk();
    let mut found = |q: &str| {
        d.a.popup = Some(Popup::Settings { page: me::Page::Find, scroll: 0.0, q: q.into() });
        d.a.all();
        d.paint();
        let has = |f: &dyn Fn(&Act) -> bool| {
            d.a.hits.iter().skip_while(|h| !matches!(h.act, Act::Settings(me::Page::About))).skip(1).any(|h| f(&h.act))
        };
        [
            has(&|a| matches!(a, Act::Flip(me::Flip::Clean))),
            has(&|a| matches!(a, Act::Faces(_))),
            has(&|a| matches!(a, Act::Settings(me::Page::Profile))),
        ]
    };
    assert_eq!(found(""), [false; 3]);
    assert_eq!(found("background NOISE"), [true, false, false]);
    assert_eq!(found("interface pictures"), [false, true, false]);
    assert_eq!(found("pronouns"), [false, false, true]);
}

#[test]
fn a_long_confirmation_leaves_its_date_visible_above_cancel() {
    let mut d = desk();
    d.a.resize(800, 600, 1.5);
    let question = "Let members without history permission read messages after 25 December 2026, 00:00?";
    let items = vec![(question.into(), Act::Delete(1)), ("Cancel".into(), Act::Close)];
    d.a.popup = Some(Popup::Menu { x: 700, y: 450, items });
    d.paint();
    let yes = d.a.hits.iter().find(|h| matches!(h.act, Act::Delete(1))).unwrap();
    let cancel = d.a.hits.iter().rev().find(|h| matches!(h.act, Act::Close)).unwrap();
    assert_eq!(yes.r.h, 2 * cancel.r.h);
    assert_eq!(yes.r.bottom(), cancel.r.y);
    on_screen(&d);
}

#[test]
fn the_microphone_label_fits_beside_its_percentage_in_print() {
    let mut d = desk();
    d.a.resize(800, 600, 1.5);
    d.a.set_theme("print");
    d.a.call_sound();
    d.paint();
    let mic = d.a.hits.iter().find(|h| matches!(h.act, Act::Volume(crate::talk::MIC))).unwrap();
    let track = d.a.track(&mic.r);
    let label = d.a.tw("Microphone volume", crate::view::Face::Ui);
    let percent = d.a.tw("100%", crate::view::Face::Small);
    assert!(label + percent + d.a.px(8.0) <= track.w);
}

#[test]
fn old_settings_keep_the_nyxr_layout_and_custom_widths() {
    use crate::view::Layout;
    let mut d = desk();
    let a = &mut d.a;
    a.cfg = Config::from_table("lists = [232, 180]".parse().unwrap());
    assert_eq!(a.cfg.layout, Layout::Nyxr);
    let m = a.metrics();
    assert_eq!(m.lists, [232, 224]);
    assert_eq!([m.rail, m.server, m.pitch, m.header, m.channel, m.user], [60., 40., 48., 48., 28., 44.]);
    assert_eq!([m.text, m.member, m.composer, m.reaction, m.divider], [64., 40., 36., 26., 28.]);
    a.act(Act::Layout(Layout::Fluxer));
    let saved = Config::from_table(a.cfg.table());
    assert_eq!(saved.layout, Layout::Fluxer);
    assert_eq!(saved.lists, [320, 180]);
    assert_eq!(saved.theme, "wired");
    a.cfg = saved;
    a.act(Act::Layout(Layout::Nyxr));
    assert_eq!(a.cfg.lists, [232, 180]);
}

#[test]
fn layout_hits_follow_the_drawn_rows_and_panels() {
    use crate::view::Layout;
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    for layout in [Layout::Nyxr, Layout::Fluxer] {
        d.a.act(Act::Layout(layout));
        for (w, h, scale) in [(1320, 800, 1.), (1000, 680, 1.5), (420, 500, 2.)] {
            d.a.resize(w, h, scale);
            d.paint();
            on_screen(&d);
            let a = &d.a;
            let m = a.metrics();
            let panels = [a.area_rail, a.area_side, a.area_msgs, a.area_box, a.area_right];
            for (i, r) in panels.iter().enumerate() {
                assert!(panels[..i].iter().all(|other| r.intersect(other).empty()), "{panels:?}");
            }
            assert_eq!(a.area_rail.w, a.px(m.rail));
            assert_eq!(a.area_ed.x, a.area_msgs.x + a.px(m.text));
            assert!(!a.area_msgs.empty());
            let text = a.find_text("words 1000").unwrap();
            assert_eq!(text.x, a.area_msgs.x + a.px(m.text));
            let hit = a.hit(text.x, text.y + text.h / 2).unwrap();
            assert!(matches!(hit.alt, Some(Act::MsgMenu(1000))));
            if !a.area_side.empty() {
                let x = a.area_side.x + a.px(50.);
                let y = a.area_side.y + a.px(if a.fluxer() { 4. } else { 7. });
                let row = a.hit(x, y + a.px(m.channel) / 2).unwrap();
                assert_eq!(row.r.y, y);
                assert_eq!(row.r.h, a.px(m.channel) - a.px(1.));
                assert!(matches!(row.act, Act::Open(GENERAL)));
                let settings = a.hits.iter().find(|h| matches!(h.act, Act::Settings(me::Page::Profile))).unwrap();
                assert!(settings.r.y >= a.area_side.bottom());
            }
            if !a.area_right.empty() {
                assert_eq!(a.area_right.w, a.px(m.lists[1] as f32));
                if a.fluxer() {
                    let r = a.hits.iter().find(|h| matches!(h.act, Act::Search)).unwrap().r;
                    assert_eq!(r.h, a.px(36.));
                    assert!(r.bottom() <= a.area_right.y);
                }
            }
        }
    }
}

#[test]
fn changing_layout_preserves_the_reading_position() {
    use crate::view::Layout;
    let mut d = desk();
    d.open(GENERAL, 910..1001);
    d.a.resize(1200, 550, 1.);
    d.a.log().scroll = 330.;
    d.paint();
    let (id, offset, _) = d.a.log().anchor.unwrap();
    for layout in [Layout::Fluxer, Layout::Nyxr] {
        d.a.act(Act::Layout(layout));
        d.paint();
        let (now, y, _) = d.a.log().anchor.unwrap();
        assert_eq!((now, y), (id, offset));
    }
}

#[test]
fn desktop_server_actions_scroll_after_servers_and_never_become_drag_targets() {
    use crate::join::Do;
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    for flux in [false, true] {
        d.a.act(Act::Layout(if flux { crate::view::Layout::Fluxer } else { crate::view::Layout::Nyxr }));
        d.paint();
        let order: Vec<_> =
            d.a.hits
                .iter()
                .filter_map(|h| match h.act {
                    Act::View(p) => Some(p),
                    _ => None,
                })
                .collect();
        assert_eq!(&order[..2], &[Place::Dms, Place::Favs]);
    }
    d.a.resize(900, 245, 1.);
    d.a.rail_scroll = 10000.;
    d.paint();
    let action =
        |want: fn(&Do) -> bool| d.a.hits.iter().find(|h| matches!(&h.act, Act::Servers(s) if want(s))).unwrap().r;
    let add = action(|a| matches!(a, Do::Open));
    let explore = action(|a| matches!(a, Do::Explore));
    assert!(add.y > explore.bottom());
    assert_eq!(add.intersect(&d.a.haul.rail), add);
    for spot in &d.a.haul.spots {
        assert!(spot.seen.intersect(&add).empty() && spot.seen.intersect(&explore).empty());
    }
}

#[test]
fn desktop_direct_navigation_counts_notes_once_when_revealing_a_chat() {
    let mut d = desk();
    for id in 300..320 {
        let kind = if id == 300 { 999 } else { 1 };
        d.a.d.channels.insert(id, Channel { id, kind, last_message_id: id + 1000, ..Default::default() });
    }
    d.a.act(Act::Layout(crate::view::Layout::Fluxer));
    d.a.resize(940, 400, 1.);
    d.open(301, 990..1001);
    d.paint();
    assert!(d.a.side_scroll > 0.);
    assert!(d.a.hits.iter().any(|h| matches!(h.act, Act::Open(301)) && h.r.h > 30));
    d.a.step_channel(false, false);
    d.paint();
    assert_eq!(d.a.chan, 300);
    assert_eq!(d.a.side_scroll, 0.);
    assert_eq!(d.a.hits.iter().filter(|h| matches!(h.act, Act::Open(300))).count(), 1);
    assert!(d.a.hits.iter().any(|h| matches!(h.act, Act::Friends(_))));
    assert!(d.a.hits.iter().any(|h| matches!(h.act, Act::Group(crate::group::Do::Pick(0)))));
}

#[test]
fn theme_undo_survives_page_changes_and_stops_at_the_settings_window() {
    use crate::maker::Do;
    let mut d = desk();
    d.a.open_settings(me::Page::Look);
    d.a.act(Act::Theme("dusk".into()));
    assert_eq!(d.a.cfg.theme, "dusk");
    d.a.open_settings(me::Page::Chat);
    d.paint();
    d.a.open_settings(me::Page::Look);
    d.a.act(Act::Theme("page".into()));
    d.paint();
    assert!(d.a.hits.iter().any(|h| matches!(h.act, Act::Make(Do::Undo))));
    d.a.key(KeyIn { k: K::Char, text: "z".into(), ctrl: true, shift: false, alt: false });
    assert_eq!(d.a.cfg.theme, "wired");
    assert!(!d.a.can_undo_theme());
    d.a.act(Act::Theme("dusk".into()));
    d.a.act(Act::Close);
    d.paint();
    d.a.open_settings(me::Page::Look);
    assert_eq!(d.a.cfg.theme, "dusk");
    assert!(!d.a.can_undo_theme());
}

#[test]
fn theme_changes_follow_the_active_slot_and_undo_restores_both_slots() {
    use crate::maker::Do;
    let mut d = desk();
    d.a.cfg.follow_system = true;
    d.a.system_scheme(Some(false));
    d.a.open_settings(me::Page::Look);
    d.a.act(Act::Theme("porcelain".into()));
    d.a.act(Act::Make(Do::Pair(true, "dusk".into())));
    assert_eq!(d.a.cfg.theme, "porcelain");
    d.a.system_scheme(Some(true));
    assert_eq!(d.a.cfg.theme, "dusk");
    d.a.act(Act::Make(Do::Undo));
    assert_eq!(d.a.cfg.theme, "wired");
    assert_eq!(d.a.cfg.themes, ["page", "wired"]);
    assert!(!d.a.can_undo_theme());
}

#[test]
fn desktop_banner_collapses_and_leaves_with_its_server() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    d.a.act(Act::Layout(crate::view::Layout::Fluxer));
    d.a.d.guilds.iter_mut().find(|g| g.id == TEA).unwrap().banner = Some("skyline".into());
    d.a.resize(1040, 360, 1.);
    for id in 300..315 {
        d.a.d.channels.insert(id, Channel { id, guild_id: TEA, ..Default::default() });
    }
    d.paint();
    let top = |d: &Desk| d.a.hits.iter().find(|h| matches!(h.act, Act::Open(GENERAL))).unwrap().r.y;
    let y = top(&d);
    let key = d.a.lay.banner.unwrap();
    d.a.wheel_at(-40., (155, 175));
    d.paint();
    assert_eq!(d.a.lay.banner, Some(key));
    assert_eq!(top(&d), y - 40);
    d.a.act(Act::View(Place::Dms));
    d.paint();
    assert!(d.a.lay.banner.is_none());
}

#[test]
fn locks_describe_everyone_and_the_highest_role_supplies_the_picture() {
    let d = desk();
    let mut c = d.a.d.channels[&GENERAL].clone();
    c.permission_overwrites = vec![Overwrite { id: TEA, deny: 1 << 20, ..Default::default() }];
    assert!(!d.a.channel_lock(&c));
    c.kind = 2;
    assert!(d.a.channel_lock(&c));
    c.kind = 0;
    c.permission_overwrites[0].deny = 1 << 10;
    assert!(d.a.channel_lock(&c));
    c.permission_overwrites[0].id = MIRA;
    assert!(!d.a.channel_lock(&c));
    let mut g = Guild::default();
    g.members.insert(MIRA, Mem { roles: vec![3, 4, 5], ..Default::default() });
    for (id, position) in [(3, 1), (4, 2), (5, 2)] {
        g.roles.insert(id, Role { id, position, icon: Some("example".into()), ..Default::default() });
    }
    assert_eq!(g.icon_role(MIRA).unwrap().id, 4);
}

#[test]
fn large_reply_text_has_its_own_line_and_click_target() {
    let mut d = desk();
    d.open(GENERAL, 1000..1001);
    let reply = &mut d.a.log().msgs[0];
    reply.kind = 19;
    reply.referenced_message = Some(Box::new(msg(999, GENERAL, ME)));
    d.a.cfg.sizes[Sz::Text as usize] = 200;
    d.a.restyle();
    d.paint();
    let preview = d.a.hits.iter().find(|h| matches!(h.act, Act::Jump(999))).unwrap().r;
    let author =
        d.a.hits.iter().find(|h| matches!(h.act, Act::Profile(MIRA)) && h.r.x >= d.a.area_msgs.x + 64).unwrap().r;
    assert!(preview.h >= 40 && preview.bottom() <= author.y, "{preview:?} {author:?}");
}

#[test]
fn a_long_channel_name_leaves_the_topic_clickable() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    let ch = d.a.d.channels.get_mut(&GENERAL).unwrap();
    ch.name = "long-channel-name".repeat(12);
    ch.topic = "Guidelines and links".into();
    d.a.resize(600, 500, 1.);
    d.paint();
    let topic = d.a.hits.iter().find(|h| matches!(h.act, Act::Topic)).unwrap().r;
    assert!(topic.w > 40);
    assert!(matches!(d.a.hit(topic.right() - 1, topic.h / 2).unwrap().act, Act::Topic));
}

#[test]
fn private_signs_stay_in_the_icon_column_at_fractional_zoom() {
    use crate::icons::Sign;
    use crate::view::Layout;
    let mut d = desk();
    let mut ch = d.a.d.channels[&GENERAL].clone();
    ch.permission_overwrites = vec![Overwrite { id: TEA, deny: 1 << 10, ..Default::default() }];
    for layout in [Layout::Nyxr, Layout::Fluxer] {
        d.a.act(Act::Layout(layout));
        for scale in [1., 1.25, 1.5, 2.] {
            d.a.resize(1200, 800, scale);
            let metrics = d.a.metrics();
            let slot = Rect::new(4, 4, d.a.px(metrics.icon), d.a.px(metrics.channel));
            assert!(slot.w < d.a.px(metrics.step));
            for (kind, sign) in [(0, Sign::LockedText), (2, Sign::LockedVoice), (5, Sign::LockedAnnouncement)] {
                ch.kind = kind;
                assert_eq!(d.a.channel_sign(&ch), Some(sign));
                let mut pixels = vec![0; 96 * 96];
                let mut cv = Canvas { buf: &mut pixels, w: 96, clip: Rect::new(0, 0, 96, 96) };
                d.a.chan_mark(&mut cv, &ch, slot, 0xffff_ffff);
                assert!(pixels.iter().any(|&v| v != 0));
                for (i, &v) in pixels.iter().enumerate() {
                    assert!(v == 0 || slot.contains(i as i32 % 96, i as i32 / 96));
                }
            }
        }
    }
    d.a.cfg.icons = false;
    assert!(d.a.channel_sign(&ch).is_none());
}

#[test]
fn switching_servers_resets_an_unrelated_scroll_but_reveals_a_distant_channel() {
    let mut d = desk();
    d.a.act(Act::Layout(crate::view::Layout::Fluxer));
    d.a.d.guilds.iter_mut().find(|g| g.id == TEA).unwrap().banner = Some("skyline".into());
    for id in 300..340 {
        d.a.d.channels.insert(id, Channel { id, guild_id: TEA, ..Default::default() });
    }
    d.open(QUARTZ, 990..1001);
    d.a.side_scroll = 800.;
    d.open(GENERAL, 990..1001);
    d.paint();
    assert_eq!(d.a.side_scroll, 0.);
    let list = d.a.area_side;
    let top = d.a.hits.iter().find(|h| matches!(h.act, Act::Open(GENERAL))).unwrap().r.y;
    assert!(top > list.y + 100);
    d.open(339, 990..1001);
    d.paint();
    let row = d.a.hits.iter().find(|h| matches!(h.act, Act::Open(339))).unwrap().r;
    assert_eq!(row.h, d.a.px(d.a.metrics().channel) - 1);
    assert!(row.bottom() <= list.bottom());
}

#[test]
fn a_category_stands_apart_from_what_is_above_it() {
    let mut d = desk();
    d.a.d.channels.insert(55, Channel { id: 55, guild_id: TEA, kind: 4, position: 9, ..Default::default() });
    d.a.d.channels.insert(56, Channel { id: 56, guild_id: TEA, parent_id: 55, ..Default::default() });
    d.open(GENERAL, 990..1001);
    d.paint();
    let row = |act: fn(&Act) -> bool| d.a.hits.iter().find(|h| act(&h.act)).unwrap().r;
    let category = row(|a| matches!(a, Act::Collapse(55)));
    let above = d.a.hits.iter().filter(|h| matches!(h.act, Act::Open(_)) && h.r.x == category.x && h.r.y < category.y);
    let above = above.map(|h| h.r.bottom()).max().unwrap();
    let below = row(|a| matches!(a, Act::Open(56))).y;
    assert!(category.y - above >= d.a.px(12.), "{above} {category:?}");
    assert_eq!(below - category.bottom(), 1);
}

#[test]
fn desktop_reaction_button_wraps_and_disappears_during_a_timeout() {
    let mut d = desk();
    d.a.act(Act::Layout(crate::view::Layout::Fluxer));
    d.a.resize(350, 600, 1.);
    d.open(GENERAL, 1000..1001);
    d.a.log().msgs[0].reactions = (1..=3)
        .map(|count| Reaction { emoji: Emoji { name: count.to_string(), ..Default::default() }, count, me: false })
        .collect();
    d.paint();
    let add = |d: &Desk| d.a.hits.iter().find(|h| matches!(h.act, Act::Picker(Tab::Emoji, Some(1000)))).map(|h| h.r);
    let r = add(&d).unwrap();
    let last = d.a.hits.iter().rev().find(|h| matches!(h.act, Act::React(1000, _))).unwrap().r;
    assert!(r.y >= last.bottom());
    assert_eq!(r.intersect(&d.a.area_msgs), r);
    let bottom = d.a.area_msgs.bottom();
    let guild = d.a.d.guilds.iter_mut().find(|g| g.id == TEA).unwrap();
    guild.members.insert(ME, Mem { quiet: crate::now() + 600, ..Default::default() });
    d.a.all();
    d.paint();
    assert!(add(&d).is_none());
    assert!(d.a.area_ed.empty());
    assert_eq!(d.a.area_msgs.bottom(), bottom);
    assert!(d.a.hush.is_some());
}

#[test]
fn desktop_long_messages_only_fold_at_the_safety_limit() {
    let mut d = desk();
    d.a.act(Act::Layout(crate::view::Layout::Fluxer));
    d.open(GENERAL, 1000..1001);
    for code in [false, true] {
        for (lines, folded) in [(44, false), (160, true)] {
            let body = "one line\n".repeat(lines);
            d.a.log().msgs[0].content = if code { format!("```\n{body}```") } else { body };
            d.a.lay.clear();
            d.a.all();
            d.paint();
            let more = d.a.hits.iter().find(|h| matches!(h.act, Act::ShowMore(1000)));
            assert_eq!(more.is_some(), folded, "code {code}, lines {lines}");
            if let Some(hit) = more {
                assert_eq!(hit.r.x, d.a.area_msgs.x + d.a.px(d.a.metrics().text));
            }
        }
    }
}

#[test]
fn emoji_being_written_have_the_colour_font_and_what_follows_does_not() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    let fonts = |a: &App| -> Vec<(String, bool)> {
        let line = a.ed.with_buffer(|b| {
            let l = &b.lines[0];
            let list = l.attrs_list();
            let is = |i| list.get_span(i).family == cosmic_text::Family::Name(text::EMOJI_FONT);
            l.text().char_indices().map(|(i, c)| (c.to_string(), is(i))).collect::<Vec<_>>()
        });
        line
    };
    for c in ["a", "\u{1f389}", "b"] {
        d.a.typed(c);
    }
    let want = [("a", false), ("\u{1f389}", true), ("b", false)].map(|(s, on)| (s.to_string(), on));
    assert_eq!(fonts(&d.a), want);
    d.a.restyle();
    assert_eq!(fonts(&d.a), want);
    d.a.set_editor("\u{1f389}");
    d.press_key(K::Back, false);
    d.a.typed("x");
    assert_eq!(fonts(&d.a), [("x".to_string(), false)]);
}

#[test]
fn escape_marks_the_channel_read_once_nothing_else_is_open() {
    let mut d = desk();
    d.open(GENERAL, 960..1001);
    let news = |d: &Desk| d.a.d.fresh(GENERAL) && d.a.logs[&GENERAL].mark == 965;
    d.a.d.channels.get_mut(&GENERAL).unwrap().last_message_id = 1000;
    d.a.d.reads.insert(GENERAL, (965, 2));
    (d.a.log().mark, d.a.log().told) = (965, false);
    d.a.act(Act::MsgMenu(990));
    d.press_key(K::Esc, false);
    assert!(d.a.popup.is_none() && news(&d));
    d.a.act(Act::Reply(990));
    d.press_key(K::Esc, false);
    assert!(d.a.reply.is_none() && news(&d));
    d.press_key(K::Esc, false);
    assert!(!d.a.d.fresh(GENERAL));
    assert_eq!(d.a.d.reads[&GENERAL], (1000, 0));
    assert_eq!(d.a.logs[&GENERAL].mark, 0);
    d.paint();
    assert!(!d.a.hits.iter().any(|h| matches!(h.act, Act::ToNew(_))));
}

#[test]
fn the_inbox_opens_beside_its_button_with_the_last_tab() {
    use crate::inbox::{Do, Tab};
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    let button = |d: &Desk, left: bool| {
        let is = |a: &Act| matches!((a, left), (Act::Inbox(Do::OpenLeft), true) | (Act::Inbox(Do::Open), false));
        d.a.hits.iter().any(|h| is(&h.act))
    };
    let tab = |d: &Desk| d.a.hits.iter().find(|h| matches!(h.act, Act::Inbox(Do::Tab(false)))).unwrap().r;
    d.paint();
    assert!(button(&d, true) && button(&d, false));
    d.a.inbox_act(Do::OpenLeft);
    d.paint();
    on_screen(&d);
    let left = tab(&d);
    assert!(left.x > d.a.area_rail.right() && left.x < d.a.size.0 / 3);
    d.a.inbox_act(Do::Tab(false));
    // The other button moves it over, and the same one closes it.
    d.a.inbox_act(Do::Open);
    d.paint();
    assert!(tab(&d).x > d.a.size.0 / 3);
    assert!(!d.a.inbox().unwrap().mentions);
    d.a.inbox_act(Do::Open);
    assert!(d.a.popup.is_none());
    d.a.inbox_act(Do::Open);
    d.a.bookmark_act(crate::bookmarks::Action::Open);
    assert_eq!(Config::from_table(d.a.cfg.table()).inbox_tab, Tab::Bookmarks);
    d.a.inbox_act(Do::Open);
    d.a.inbox_act(Do::OpenLeft);
    assert!(d.a.inbox().unwrap().bookmarks.is_some());
    d.a.popup = None;
    d.a.act(Act::Flip(me::Flip::InboxLeft));
    d.paint();
    assert!(!button(&d, true) && button(&d, false));
    d.a.act(Act::Flip(me::Flip::InboxRight));
    d.paint();
    assert!(!button(&d, true) && !button(&d, false));
    assert_eq!(Config::from_table(d.a.cfg.table()).inbox_buttons, [false, false]);
    assert_eq!(Config::from_table(toml::Table::new()).inbox_buttons, [true, true]);
}

#[test]
fn cards_show_role_icons_like_the_chat() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    let g = &mut d.a.d.guilds[0];
    g.members.insert(MIRA, Mem { roles: vec![77], ..Default::default() });
    g.roles.insert(77, Role { id: 77, unicode_emoji: Some("\u{1f389}".into()), ..Default::default() });
    let m = msg(990, GENERAL, MIRA);
    let guild = d.a.guild_of(GENERAL);
    assert!(d.a.role_icon(&m, guild, 18).is_some());
    d.a.cfg.display.role_icons = false;
    assert!(d.a.role_icon(&m, guild, 18).is_none());
}
