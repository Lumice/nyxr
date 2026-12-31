//! Settings and gateway events while a server page is open.
use super::*;

#[test]
fn a_late_refresh_cannot_discard_a_role_section_draft() {
    let mut d = desk();
    d.a.d.guilds.iter_mut().find(|g| g.id == TEA).unwrap().owner = ME;
    d.a.admin(TEA, Page::Sections);
    let response = || Ev::AdminRows {
        guild: TEA,
        page: Page::Sections,
        rows: Ok(Rows::Overview(Box::new(from(json!({"features":["SELF_ASSIGNABLE_ROLES"]}))))),
    };
    d.on(response());
    d.a.act(Act::Sections(crate::server::Edit::Section(0)));
    d.on(Ev::Done(Some((TEA, Page::Sections)), Ok("")));
    d.on(response());
    assert!(matches!(&d.a.popup, Some(Popup::Admin(a)) if a.editing_section()));
}

#[test]
fn deleted_roles_stop_granting_channel_access_and_cancel_their_confirmation() {
    let mut d = desk();
    let role = 77;
    let g = d.a.d.guilds.iter_mut().find(|g| g.id == TEA).unwrap();
    g.roles.insert(role, Role { id: role, ..Default::default() });
    g.members.insert(ME, Mem { roles: vec![role], ..Default::default() });
    d.a.d.channels.get_mut(&GENERAL).unwrap().permission_overwrites.push(Overwrite {
        id: role,
        allow: 1 << 55,
        deny: 0,
    });
    assert!(d.a.d.can_in(GENERAL, 55));
    d.a.admin(TEA, Page::CopyAccess(GENERAL, role));
    d.a.over(Popup::Menu { x: 0, y: 0, items: vec![] });
    d.on(Ev::RoleDel { guild: TEA, role });
    assert!(!d.a.d.can_in(GENERAL, 55));
    assert!(d.a.d.channels[&GENERAL].permission_overwrites.is_empty());
    assert!(matches!(d.a.popup, Some(Popup::Admin(Admin { page: Page::Access(GENERAL, 0), .. }))));
    assert!(d.a.under.is_none());
}

#[test]
fn an_open_age_prompt_repaints_when_account_access_changes() {
    use crate::age::Gate;
    let mut d = desk();
    d.a.d.me.nsfw_allowed = Some(true);
    d.a.d.channels.get_mut(&RANDOM).unwrap().nsfw_override = Some(true);
    d.a.act(Act::Open(RANDOM));
    d.paint();
    assert!(d.a.hits.iter().any(|h| matches!(h.act, Act::AcceptEntry)));
    let user = User { nsfw_allowed: Some(false), ..d.a.d.me.clone() };
    d.on(Ev::UserUp(Box::new(user)));
    assert!(matches!(d.a.popup, Some(Popup::Gate(RANDOM, Gate::Closed, _))));
    d.paint();
    assert!(!d.a.hits.iter().any(|h| matches!(h.act, Act::AcceptEntry)));
    let c = Channel { nsfw_override: None, ..d.a.d.channels[&RANDOM].clone() };
    d.on(Ev::ChannelUp(Box::new(c)));
    assert!(d.a.popup.is_none());
    assert_ne!(d.a.chan, RANDOM);
}

#[test]
fn losing_a_server_or_channel_closes_only_its_own_settings_and_dialog() {
    let mut d = desk();
    d.a.admin(TEA, Page::Access(RANDOM, TEA));
    d.a.over(Popup::Menu { x: 0, y: 0, items: vec![] });
    d.on(Ev::ChannelDel(GENERAL));
    assert!(d.a.under.is_some());
    d.on(Ev::ChannelDel(RANDOM));
    assert!(d.a.popup.is_none() && d.a.under.is_none());
    d.a.admin(TEA, Page::Roles);
    d.a.over(Popup::Menu { x: 0, y: 0, items: vec![] });
    d.on(Ev::GuildDel(ROCKS));
    assert!(d.a.under.is_some());
    d.on(Ev::GuildDel(TEA));
    assert!(d.a.popup.is_none() && d.a.under.is_none());
}

#[test]
fn losing_manage_roles_disables_the_open_page_and_an_unfinished_drag() {
    let mut d = desk();
    let g = d.a.d.guilds.iter_mut().find(|g| g.id == TEA).unwrap();
    g.members.insert(ME, Mem { roles: vec![42], ..Default::default() });
    for id in 40..=42 {
        g.roles
            .insert(id, Role { id, position: id as i32, permissions: 1 << crate::admin::ROLES, ..Default::default() });
    }
    d.a.act(Act::Admin(TEA, Page::Roles));
    d.paint();
    assert_eq!(d.a.my_roles(TEA), [41, 40]);
    d.on(Ev::RoleUp { guild: TEA, role: Role { id: 42, position: 42, ..Default::default() } });
    d.paint();
    assert!(d.a.my_roles(TEA).is_empty());
    assert!(!d.a.hits.iter().any(|h| matches!(h.act, Act::Ask(_))));
    d.a.move_role(TEA, 40, 0);
    assert_eq!(d.a.d.guild(TEA).unwrap().roles[&40].position, 40);
}

#[test]
fn roles_below_ours_can_be_taken_from_someone_who_is_above_us() {
    let mut d = desk();
    let g = d.a.d.guilds.iter_mut().find(|g| g.id == TEA).unwrap();
    g.owner = 0;
    for (id, permissions) in [(40, 0), (41, 1 << crate::admin::ROLES), (42, 0)] {
        g.roles.insert(id, Role { id, position: id as i32, permissions, ..Default::default() });
    }
    g.members.insert(ME, Mem { roles: vec![41], ..Default::default() });
    g.members.insert(MIRA, Mem { roles: vec![40, 42], ..Default::default() });
    let items = d.a.person_items(MIRA, TEA);
    assert!(items.iter().any(|(_, a)| matches!(a, Act::Admin(TEA, Page::Person(MIRA)))));
    // Their name is still out of reach, and so is the role above ours.
    assert!(!items.iter().any(|(s, _)| s == "Change nickname"));
    d.a.admin(TEA, Page::Person(MIRA));
    d.paint();
    let asks: Vec<&str> =
        d.a.hits.iter().filter_map(|h| if let Act::Sure(s, _) = &h.act { Some(s.as_str()) } else { None }).collect();
    assert_eq!(asks.len(), 1, "{asks:?}");
}

#[test]
fn a_departing_member_cannot_be_edited_from_a_pending_role_dialog() {
    let mut d = desk();
    let g = d.a.d.guilds.iter_mut().find(|g| g.id == TEA).unwrap();
    g.owner = ME;
    g.members.insert(MIRA, Mem::default());
    d.a.admin(TEA, Page::Person(MIRA));
    d.a.over(Popup::Menu { x: 0, y: 0, items: vec![] });
    d.on(Ev::MemberLeft(TEA, MIRA));
    assert!(!d.a.d.guild(TEA).unwrap().members.contains_key(&MIRA));
    assert!(matches!(d.a.popup, Some(Popup::Admin(Admin { page: Page::Roles, .. }))));
    assert!(d.a.under.is_none());
}

#[test]
fn a_delayed_emoji_picker_cannot_upload_into_another_server() {
    let mut d = desk();
    for g in &mut d.a.d.guilds {
        g.owner = ME;
    }
    d.a.admin(TEA, Page::Emoji);
    d.a.act(Act::PickEmoji);
    d.a.admin(ROCKS, Page::Emoji);
    d.a.act(Act::PickEmoji);
    let mut files = d.ev.try_iter().filter(|e| matches!(e, Ev::Expression(..)));
    d.a.on_ev(files.next().unwrap());
    assert!(matches!(d.a.popup, Some(Popup::Admin(Admin { guild: ROCKS, .. }))));
    d.a.on_ev(files.next().unwrap());
    assert!(matches!(&d.a.popup, Some(Popup::Ask(a)) if a.title == "Name this emoji"));
    assert!(matches!(d.a.under.as_deref(), Some(Popup::Admin(Admin { guild: ROCKS, .. }))));
}

#[test]
fn a_reply_from_another_page_cannot_make_a_permission_choice() {
    let mut d = desk();
    let page = Page::CopyAccess(GENERAL, TEA);
    d.a.admin(TEA, page);
    d.on(Ev::Done(Some((ROCKS, page)), Ok("")));
    d.on(Ev::Done(Some((TEA, Page::Role(TEA))), Ok("")));
    assert_eq!(d.a.admin_page(), Some((TEA, page)));
    d.on(Ev::Done(Some((TEA, page)), Ok("")));
    assert_eq!(d.a.admin_page(), Some((TEA, Page::Access(GENERAL, TEA))));
}

#[test]
fn a_menu_action_still_belongs_to_the_settings_page_underneath() {
    let mut d = desk();
    d.a.admin(TEA, Page::Sections);
    d.a.under = d.a.popup.take().map(Box::new);
    assert_eq!(d.a.admin_page(), Some((TEA, Page::Sections)));
}
