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
    d.on(Ev::Done(Ok("")));
    d.on(response());
    assert!(matches!(&d.a.popup, Some(Popup::Admin(a)) if a.editing_section()));
}
