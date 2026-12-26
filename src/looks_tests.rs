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
            at: (400, 490),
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
        assert!(d.a.hits.iter().any(|h| matches!(h.act, Act::Make(crate::maker::Do::New))));
        if let Some(menu) = d.a.hits.iter().find(|h| matches!(h.act, Act::More(_))) {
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
            at: (400, 490),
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
    d.a.popup = Some(Popup::Settings { page: me::Page::Look, scroll: 10000.0, q: String::new() });
    d.paint();
    let shapes: Vec<_> = d.a.hits.iter().filter(|h| matches!(h.act, Act::Faces(_))).collect();
    assert_eq!(shapes.len(), 3);
    assert!(shapes.iter().all(|h| h.r.y == shapes[0].r.y && h.r.h == d.a.px(30.0)));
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
