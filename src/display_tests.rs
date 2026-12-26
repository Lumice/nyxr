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
    d.a.act(chat(Change::Gap(5)));
    d.paint();
    assert_eq!(line(&d, 998).y, a.y - d.a.px(24.0));
    assert_eq!(line(&d, 999), b);
    assert_eq!(line(&d, 1000), c);
    d.a.act(chat(Change::Compact(false)));
    d.paint();
    assert_eq!(line(&d, 998), original);
}
