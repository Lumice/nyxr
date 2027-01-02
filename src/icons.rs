//! The icons on buttons, drawn from lines and arcs in the colours of the theme,
//! and the box that says what an icon does. They can be turned into words.

mod glyphs;

use crate::app::App;
use crate::canvas::{Canvas, Color, Rect};
use crate::keys::Cmd;
use crate::view::Face;
pub use glyphs::Glyph;
use std::time::{Duration, Instant};

/// How long the pointer rests on an icon before its name shows.
const REST: Duration = Duration::from_millis(400);

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Sign {
    Back,
    Send,
    Translate,
    Untranslate,
    TranslateChannel,
    TranslateDraft,
    Notes,
    Dashed,
    Explore,
    Folder,
    TextChannel,
    LinkChannel,
    Link,
    Forward,
    Announcement,
    LockedText,
    LockedAnnouncement,
    LockedVoice,
    LockedForum,
    Notifications,
    Favourites,
    Messages,
    Add,
    Inbox,
    News,
    Find,
    Look,
    Settings,
    Trouble,
    Download,
    Search,
    Threads,
    Pins,
    PinnedChat,
    Message,
    People,
    Mods,
    Friends,
    Group,
    Follow,
    Call,
    Join,
    JoinCall,
    Answer,
    Leave,
    Ignore,
    Ring,
    Larger,
    Smaller,
    Float,
    PopOut,
    BringBack,
    Dock,
    Stop,
    CallSound,
    MuteStream,
    UnmuteStream,
    MutedHere,
    Record,
    PlayAudio,
    Pause,
    Sound,
    Silent,
    StopAudio,
    Camera,
    CameraOff,
    VideoOn,
    Cameras,
    Streams,
    ChooseStreams,
    CallGrid,
    Overview,
    Unwatch,
    ShareScreen,
    StopSharing,
    ScreenSound,
    Mute,
    Unmute,
    Deafen,
    Undeafen,
    Muted,
    Deaf,
    Computer,
    Mobile,
    Speak,
    Decline,
    RaiseHand,
    LowerHand,
    Attach,
    Plus,
    Emoji,
    Saved,
    Save,
    Unsave,
    React,
    Delete,
    Reply,
    CopyCode,
    CopyText,
    /// Opens and closes the card of a text file.
    Unfold,
    Fold,
    Language,
    Whole,
    Tick,
    More,
    Bold,
    Italic,
    Underline,
    Strike,
    Code,
    Spoiler,
    InboxUnread,
    InboxSaved,
    InboxMentions,
    InboxRead,
    InboxCollapse,
    InboxExpand,
    /// Beside the words of a menu.
    Menu(Glyph),
}

/// A stroke on a grid of 24 by 24.
enum S {
    Line(&'static [(f32, f32)]),
    /// Middle, radius, and from where to where in degrees, clockwise from the right.
    Arc(f32, f32, f32, f32, f32),
    /// A line of its own width, also for dots.
    Bold((f32, f32), (f32, f32), f32),
    /// Clears a gap around a line in what came before.
    Cut((f32, f32), (f32, f32)),
    /// Everything inside a closed line.
    Full(&'static [(f32, f32)]),
}
use S::*;

const SLASH: ((f32, f32), (f32, f32)) = ((4.0, 3.5), (20.0, 20.5));

const STAR_LINE: &[(f32, f32)] = &[
    (12.0, 3.0),
    (14.7, 8.7),
    (21.0, 9.5),
    (16.4, 13.8),
    (17.6, 20.0),
    (12.0, 17.0),
    (6.4, 20.0),
    (7.6, 13.8),
    (3.0, 9.5),
    (9.3, 8.7),
    (12.0, 3.0),
];
const STAR: &[S] = &[Line(STAR_LINE)];
const FULL_STAR: &[S] = &[Full(STAR_LINE), Line(STAR_LINE)];
const BUBBLE_LINE: &[(f32, f32)] = &[
    (8.0, 17.0),
    (5.0, 17.0),
    (3.5, 15.5),
    (3.5, 6.0),
    (5.0, 4.5),
    (19.0, 4.5),
    (20.5, 6.0),
    (20.5, 15.5),
    (19.0, 17.0),
    (12.5, 17.0),
    (8.0, 21.0),
    (8.0, 17.0),
];
const BUBBLE: &[S] = &[Line(BUBBLE_LINE)];
/// Someone with a heart.
const FRIEND: &[S] = &[
    Arc(9.5, 8.0, 3.7, 0.0, 360.0),
    Arc(9.5, 20.5, 6.5, 180.0, 360.0),
    Line(&[
        (18.0, 10.0),
        (15.4, 7.2),
        (15.4, 5.4),
        (16.8, 4.4),
        (18.0, 5.6),
        (19.2, 4.4),
        (20.6, 5.4),
        (20.6, 7.2),
        (18.0, 10.0),
    ]),
];
const GROUP: &[S] = &[Line(BUBBLE_LINE), Line(&[(12.0, 7.5), (12.0, 14.0)]), Line(&[(8.75, 10.75), (15.25, 10.75)])];
const FIND: &[S] = &[
    Line(&[(3.0, 5.5), (20.0, 5.5)]),
    Line(&[(3.0, 12.0), (7.5, 12.0)]),
    Line(&[(3.0, 18.5), (7.5, 18.5)]),
    Arc(14.5, 14.0, 4.0, 0.0, 360.0),
    Line(&[(17.5, 17.0), (21.0, 20.5)]),
];
const LENS: &[S] = &[Arc(10.5, 10.5, 6.5, 0.0, 360.0), Line(&[(15.3, 15.3), (20.5, 20.5)])];
const PALETTE: &[S] = &[
    Arc(12.0, 12.0, 9.0, 90.0, 390.0),
    Line(&[(19.8, 16.5), (16.5, 15.5), (14.0, 17.0), (14.0, 19.5), (12.0, 21.0)]),
    Bold((7.3, 12.5), (7.3, 12.5), 2.6),
    Bold((10.0, 7.7), (10.0, 7.7), 2.6),
    Bold((15.3, 8.3), (15.3, 8.3), 2.6),
];
const GEAR: &[S] = &[
    Arc(12.0, 12.0, 6.3, 0.0, 360.0),
    Arc(12.0, 12.0, 2.3, 0.0, 360.0),
    Bold((12.0, 3.5), (12.0, 5.0), 3.2),
    Bold((12.0, 19.0), (12.0, 20.5), 3.2),
    Bold((3.5, 12.0), (5.0, 12.0), 3.2),
    Bold((19.0, 12.0), (20.5, 12.0), 3.2),
    Bold((6.0, 6.0), (7.0, 7.0), 3.2),
    Bold((17.0, 17.0), (18.0, 18.0), 3.2),
    Bold((6.0, 18.0), (7.0, 17.0), 3.2),
    Bold((17.0, 7.0), (18.0, 6.0), 3.2),
];
const TREE: &[S] = &[
    Line(&[(4.0, 5.0), (20.0, 5.0)]),
    Line(&[(6.5, 5.0), (6.5, 19.0), (11.0, 19.0)]),
    Line(&[(6.5, 12.0), (11.0, 12.0)]),
    Line(&[(14.0, 12.0), (20.0, 12.0)]),
    Line(&[(14.0, 19.0), (20.0, 19.0)]),
];
const PIN: &[S] = &[
    Line(&[(7.5, 3.5), (16.5, 3.5)]),
    Line(&[(9.0, 3.5), (9.0, 10.0), (6.0, 14.5), (18.0, 14.5), (15.0, 10.0), (15.0, 3.5)]),
    Line(&[(12.0, 14.5), (12.0, 21.0)]),
];
const PEOPLE: &[S] = &[
    Arc(9.0, 8.0, 3.7, 0.0, 360.0),
    Arc(9.0, 20.5, 6.5, 180.0, 360.0),
    Arc(15.0, 8.0, 3.7, 285.0, 435.0),
    Arc(14.5, 20.5, 6.5, 295.0, 360.0),
];
const SHIELD: &[S] = &[
    Line(&[
        (12.0, 3.0),
        (19.5, 5.8),
        (19.5, 11.5),
        (17.8, 16.0),
        (12.0, 21.0),
        (6.2, 16.0),
        (4.5, 11.5),
        (4.5, 5.8),
        (12.0, 3.0),
    ]),
    Line(&[(8.8, 11.8), (11.2, 14.2), (15.4, 9.4)]),
];
const BELL: &[S] = &[
    Arc(12.0, 9.5, 5.5, 180.0, 360.0),
    Line(&[(6.5, 9.5), (6.5, 13.5), (4.5, 17.0), (19.5, 17.0), (17.5, 13.5), (17.5, 9.5)]),
    Arc(12.0, 18.0, 2.6, 25.0, 155.0),
];
const PHONE: &[S] =
    &[Arc(20.5, 3.5, 15.0, 100.0, 170.0), Bold((5.6, 5.2), (7.8, 8.6), 4.2), Bold((15.4, 16.2), (18.8, 18.4), 4.2)];
const HANG_UP: &[S] = &[
    Arc(12.0, 24.0, 15.0, 235.0, 305.0),
    Arc(12.0, 24.0, 14.0, 235.0, 305.0),
    Bold((4.7, 15.0), (6.8, 13.0), 4.4),
    Bold((17.2, 13.0), (19.3, 15.0), 4.4),
];
const OUTWARD: &[S] = &[
    Line(&[(9.5, 4.0), (4.0, 4.0), (4.0, 9.5)]),
    Line(&[(14.5, 4.0), (20.0, 4.0), (20.0, 9.5)]),
    Line(&[(9.5, 20.0), (4.0, 20.0), (4.0, 14.5)]),
    Line(&[(14.5, 20.0), (20.0, 20.0), (20.0, 14.5)]),
];
const COPY: &[S] = &[
    Line(&[(8., 8.), (20., 8.), (20., 21.), (8., 21.), (8., 8.)]),
    Line(&[(5., 16.), (3., 16.), (3., 3.), (15., 3.), (15., 5.)]),
];
const ANGLES: &[S] = &[
    Line(&[(7.5, 7.), (2.5, 12.), (7.5, 17.)]),
    Line(&[(16.5, 7.), (21.5, 12.), (16.5, 17.)]),
    Line(&[(14., 4.5), (10., 19.5)]),
];
const TICK: &[S] = &[Line(&[(4.5, 12.5), (9.5, 17.5), (19.5, 6.5)])];
const INWARD: &[S] = &[
    Line(&[(9.5, 4.0), (9.5, 9.5), (4.0, 9.5)]),
    Line(&[(14.5, 4.0), (14.5, 9.5), (20.0, 9.5)]),
    Line(&[(9.5, 20.0), (9.5, 14.5), (4.0, 14.5)]),
    Line(&[(14.5, 20.0), (14.5, 14.5), (20.0, 14.5)]),
];
const LENS_VIDEO: &[(f32, f32)] = &[(15., 10.), (21., 6.5), (21., 17.5), (15., 14.)];
const BODY: &[(f32, f32)] = &[(3., 6.), (15., 6.), (15., 18.), (3., 18.), (3., 6.)];
const CAMERA: &[S] = &[Line(BODY), Line(LENS_VIDEO)];
const OFF: &[S] = &[Line(BODY), Line(LENS_VIDEO), Line(&[(4., 3.), (20., 21.)])];
const GRID: &[S] = &[
    Line(&[(4., 4.), (10., 4.), (10., 10.), (4., 10.), (4., 4.)]),
    Line(&[(14., 4.), (20., 4.), (20., 10.), (14., 10.), (14., 4.)]),
    Line(&[(4., 14.), (10., 14.), (10., 20.), (4., 20.), (4., 14.)]),
    Line(&[(14., 14.), (20., 14.), (20., 20.), (14., 20.), (14., 14.)]),
];
const SLIDERS: &[S] = &[
    Line(&[(3.5, 7.), (12.5, 7.)]),
    Arc(15., 7., 2.5, 0., 360.),
    Line(&[(17.5, 7.), (20.5, 7.)]),
    Line(&[(3.5, 17.), (6.5, 17.)]),
    Arc(9., 17., 2.5, 0., 360.),
    Line(&[(11.5, 17.), (20.5, 17.)]),
];
const MONITOR: &[(f32, f32)] = &[(3., 4.), (21., 4.), (21., 17.), (3., 17.), (3., 4.)];
const FOOT: &[(f32, f32)] = &[(8., 20.), (16., 20.)];
const SHARE: &[S] =
    &[Line(MONITOR), Line(FOOT), Line(&[(8., 11.), (12., 7.), (16., 11.)]), Line(&[(12., 7.), (12., 14.)])];
const SCREEN: &[S] = &[Line(MONITOR), Line(FOOT), Line(&[(12., 17.), (12., 20.)])];
const SCREENS: &[S] =
    &[Line(&[(7., 3.), (22., 3.), (22., 14.), (7., 14.), (7., 3.)]), Line(&[(3., 8.), (3., 19.), (18., 19.)])];
const HANDSET: &[S] = &[Line(&[(7., 3.), (17., 3.), (17., 21.), (7., 21.), (7., 3.)]), Line(&[(11., 18.), (13., 18.)])];
// Keep the upper right of private channel signs clear for the shackle.
const SHACKLE: S = Arc(17.5, 6.5, 2.5, 180., 360.);
const LOCK: S = Full(&[(13.5, 6.5), (21.5, 6.5), (21.5, 12.), (13.5, 12.), (13.5, 6.5)]);
const HASH_LEFT: S = Line(&[(9., 3.5), (6.5, 20.5)]);
const HASH_BOTTOM: S = Line(&[(3., 15.5), (19., 15.5)]);
const HORN: S = Line(&[(6., 14.), (8., 20.), (11., 20.), (9., 14.)]);
const SPEAKER: &[S] = &[
    Line(&[(3., 9.), (7., 9.), (12., 5.), (12., 19.), (7., 15.), (3., 15.), (3., 9.)]),
    Arc(12., 12., 5., -40., 40.),
    Arc(12., 12., 9., -40., 40.),
];
const END_SHARE: &[S] =
    &[Line(MONITOR), Line(FOOT), Full(&[(9., 7.5), (15., 7.5), (15., 13.5), (9., 13.5), (9., 7.5)])];
const CROSS: &[S] = &[Line(&[(5.5, 5.5), (18.5, 18.5)]), Line(&[(18.5, 5.5), (5.5, 18.5)])];
const POP_OUT: &[S] = &[
    Line(&[(10., 5.), (4., 5.), (4., 20.), (19., 20.), (19., 14.)]),
    Line(&[(10., 14.), (20., 4.)]),
    Line(&[(13., 4.), (20., 4.), (20., 11.)]),
];
const BRING_BACK: &[S] = &[
    Line(&[(10., 5.), (4., 5.), (4., 20.), (19., 20.), (19., 14.)]),
    Line(&[(10., 14.), (20., 4.)]),
    Line(&[(10., 7.), (10., 14.), (17., 14.)]),
];
const FLOAT: &[S] = &[
    Line(&[(20.5, 10.5), (20.5, 5.0), (3.5, 5.0), (3.5, 19.0), (9.5, 19.0)]),
    Line(&[(12.5, 13.5), (20.5, 13.5), (20.5, 19.0), (12.5, 19.0), (12.5, 13.5)]),
];
const DOCK: &[S] =
    &[Line(&[(3.5, 5.0), (20.5, 5.0), (20.5, 19.0), (3.5, 19.0), (3.5, 5.0)]), Line(&[(3.5, 13.0), (20.5, 13.0)])];
const INBOX: &[S] = &[
    Line(&[(3.5, 13.5), (6.5, 5.0), (17.5, 5.0), (20.5, 13.5), (20.5, 19.0), (3.5, 19.0), (3.5, 13.5)]),
    Line(&[(3.5, 13.5), (8.5, 13.5)]),
    Line(&[(15.5, 13.5), (20.5, 13.5)]),
    Arc(12.0, 13.5, 3.5, 0.0, 180.0),
];
/// Two links of a chain.
const LINK: &[S] = &[
    Arc(8.2, 15.8, 4.6, 45.0, 225.0),
    Line(&[(11.45, 19.05), (14.6, 15.9)]),
    Line(&[(4.95, 12.55), (8.1, 9.4)]),
    Arc(15.8, 8.2, 4.6, -135.0, 45.0),
    Line(&[(12.55, 4.95), (9.4, 8.1)]),
    Line(&[(19.05, 11.45), (15.9, 14.6)]),
    Line(&[(9.2, 14.8), (14.8, 9.2)]),
];
const AT: &[S] = &[
    Arc(12., 12., 3.7, 0., 360.),
    Line(&[(15.7, 8.3), (15.7, 13.)]),
    Arc(18.2, 13., 2.5, 0., 180.),
    Arc(12., 12., 8.7, 55., 365.),
];
const PLUS: &[S] = &[Line(&[(12.0, 4.5), (12.0, 19.5)]), Line(&[(4.5, 12.0), (19.5, 12.0)])];
/// A microphone, a pair of headphones, and both struck through.
macro_rules! mic {
    ($($more:expr),*) => {
        &[
            Arc(12.0, 6.0, 3.2, 180.0, 360.0),
            Line(&[(8.8, 6.0), (8.8, 11.0)]),
            Line(&[(15.2, 6.0), (15.2, 11.0)]),
            Arc(12.0, 11.0, 3.2, 0.0, 180.0),
            Arc(12.0, 11.0, 6.7, 0.0, 180.0),
            Line(&[(12.0, 17.7), (12.0, 21.0)]),
            $($more),*
        ]
    };
}
macro_rules! phones {
    ($($more:expr),*) => {
        &[
            Arc(12.0, 12.5, 8.5, 180.0, 360.0),
            Line(&[(3.5, 12.5), (3.5, 16.0)]),
            Line(&[(20.5, 12.5), (20.5, 16.0)]),
            Bold((5.2, 15.8), (5.2, 18.6), 4.2),
            $($more,)*
            // The slash runs behind this one, or nothing would be left of it.
            Bold((18.8, 15.8), (18.8, 18.6), 4.2),
        ]
    };
}
macro_rules! hand {
    ($($more:expr),*) => {
        &[
            Bold((6.6, 7.5), (6.6, 14.0), 2.5),
            Bold((10.0, 4.8), (10.0, 14.0), 2.5),
            Bold((13.4, 4.8), (13.4, 14.0), 2.5),
            Bold((11.0, 15.5), (12.0, 15.5), 9.8),
            Bold((15.5, 16.0), (19.6, 11.2), 2.7),
            $($more),*
        ]
    };
}
const HAND: &[S] = hand!();
const NO_HAND: &[S] = hand!(Cut(SLASH.0, SLASH.1), Line(&[SLASH.0, SLASH.1]));
const MIC: &[S] = mic!();
const NO_MIC: &[S] = mic!(Cut(SLASH.0, SLASH.1), Line(&[SLASH.0, SLASH.1]));
const PHONES: &[S] = phones!();
const NO_PHONES: &[S] = phones!(Cut(SLASH.0, SLASH.1), Line(&[SLASH.0, (21.5, 22.1)]));
const SMILE: &[S] = &[
    Arc(12.0, 12.0, 9.0, 0.0, 360.0),
    Bold((8.8, 9.7), (8.8, 9.7), 2.6),
    Bold((15.2, 9.7), (15.2, 9.7), 2.6),
    Arc(12.0, 12.0, 4.8, 25.0, 155.0),
];
/// A letter B, as heavy as what it makes.
const HEAVY_B: &[S] = &[
    Bold((7.5, 5.0), (7.5, 19.0), 2.8),
    Bold((7.5, 5.0), (12.5, 5.0), 2.8),
    Bold((12.5, 5.0), (15.3, 6.6), 2.8),
    Bold((15.3, 6.6), (15.3, 9.8), 2.8),
    Bold((15.3, 9.8), (12.5, 11.6), 2.8),
    Bold((7.5, 11.6), (13.2, 11.6), 2.8),
    Bold((13.2, 11.6), (16.6, 13.6), 2.8),
    Bold((16.6, 13.6), (16.6, 17.0), 2.8),
    Bold((16.6, 17.0), (13.2, 19.0), 2.8),
    Bold((13.2, 19.0), (7.5, 19.0), 2.8),
];
const STRUCK_S: &[S] = &[
    Line(&[(16.8, 7.6), (15.7, 5.4), (13.3, 4.2), (10.6, 4.2), (8.3, 5.4), (7.4, 7.6), (8.1, 9.6)]),
    Line(&[(15.6, 14.2), (16.7, 16.3), (15.8, 18.6), (13.4, 19.8), (10.6, 19.8), (8.2, 18.6), (7.1, 16.4)]),
    Line(&[(4.0, 12.0), (20.0, 12.0)]),
];
/// An eye, struck out.
const NO_EYE: &[S] = &[
    Line(&[(2.5, 12.0), (5.0, 8.7), (8.3, 6.5), (12.0, 5.7), (15.7, 6.5), (19.0, 8.7), (21.5, 12.0)]),
    Line(&[(2.5, 12.0), (5.0, 15.3), (8.3, 17.5), (12.0, 18.3), (15.7, 17.5), (19.0, 15.3), (21.5, 12.0)]),
    Arc(12.0, 12.0, 3.0, 0.0, 360.0),
    Cut(SLASH.0, SLASH.1),
    Line(&[SLASH.0, SLASH.1]),
];
const REPLY: &[S] = &[
    Line(&[(9.0, 5.0), (3.5, 10.5), (9.0, 16.0)]),
    Line(&[(3.5, 10.5), (14.0, 10.5)]),
    Arc(14.0, 17.0, 6.5, 270.0, 360.0),
    Line(&[(20.5, 17.0), (20.5, 19.0)]),
];
const FORWARD: &[S] = &[
    Line(&[(15.0, 5.0), (20.5, 10.5), (15.0, 16.0)]),
    Line(&[(20.5, 10.5), (10.0, 10.5)]),
    Arc(10.0, 17.0, 6.5, 180.0, 270.0),
    Line(&[(3.5, 17.0), (3.5, 19.0)]),
];
/// A written character beside an A.
const TRANSLATE: &[S] = &[
    Line(&[(3.0, 6.0), (13.0, 6.0)]),
    Line(&[(8.0, 3.5), (8.0, 6.0)]),
    Line(&[(10.5, 6.0), (9.0, 10.0), (4.0, 14.5)]),
    Line(&[(5.5, 9.0), (11.0, 14.0)]),
    Line(&[(12.0, 20.5), (16.5, 10.0), (21.0, 20.5)]),
    Line(&[(13.6, 17.0), (19.4, 17.0)]),
];
const BIN: &[S] = &[
    Line(&[(4.0, 6.5), (20.0, 6.5)]),
    Line(&[(9.0, 6.5), (9.5, 3.5), (14.5, 3.5), (15.0, 6.5)]),
    Line(&[(6.0, 6.5), (7.0, 20.5), (17.0, 20.5), (18.0, 6.5)]),
    Line(&[(10.0, 10.5), (10.3, 16.5)]),
    Line(&[(14.0, 10.5), (13.7, 16.5)]),
];
/// A triangle with an exclamation mark.
const WARNING: &[S] = &[
    Line(&[(12.0, 4.0), (21.0, 19.5), (3.0, 19.5), (12.0, 4.0)]),
    Line(&[(12.0, 10.0), (12.0, 14.2)]),
    Bold((12.0, 16.9), (12.0, 16.9), 2.0),
];
const DOTS: &[S] = &[
    Bold((5.0, 12.0), (5.0, 12.0), 3.4),
    Bold((12.0, 12.0), (12.0, 12.0), 3.4),
    Bold((19.0, 12.0), (19.0, 12.0), 3.4),
];

impl Sign {
    /// The word for it, what it does, its key, and the drawing.
    /// What it does, in words.
    pub(crate) fn words(self) -> &'static str {
        self.row().1
    }

    pub(crate) fn overflow(self, act: crate::app::Act, on: bool) -> Vec<(String, crate::app::Act)> {
        if self == Sign::TranslateChannel {
            let label = if on { "Stop translating" } else { "Translate visible messages" };
            vec![(label.into(), act), ("Translation language".into(), crate::app::Act::TranslateMenu)]
        } else {
            vec![(self.words().into(), act)]
        }
    }

    fn row(self) -> (&'static str, &'static str, Option<Cmd>, &'static [S]) {
        match self {
            Sign::Notes => (
                "notes",
                "Personal notes",
                None,
                &[
                    Line(&[(13., 4.), (4., 4.), (4., 20.), (20., 20.), (20., 11.)]),
                    Line(&[(10., 14.), (11., 10.), (18., 3.), (21., 6.), (14., 13.), (10., 14.)]),
                ],
            ),
            Sign::Dashed => {
                const RING: [S; 16] = {
                    let mut arcs = [const { Arc(0., 0., 0., 0., 0.) }; 16];
                    let mut i = 0;
                    while i < 16 {
                        let at = i as f32 * 22.5;
                        arcs[i] = Arc(12., 12., 11., at, at + 10.);
                        i += 1;
                    }
                    arcs
                };
                ("", "", None, &RING)
            }
            Sign::Explore => (
                "public",
                "Explore public servers",
                None,
                &[Arc(12., 12., 9., 0., 360.), Full(&[(17., 7.), (14., 14.), (7., 17.), (10., 10.), (17., 7.)])],
            ),
            Sign::Folder => (
                "folder",
                "Folder",
                None,
                &[
                    Line(&[(3., 6.), (10., 6.), (12., 8.), (21., 8.), (21., 19.), (3., 19.), (3., 6.)]),
                    Line(&[(3., 11.), (21., 11.)]),
                ],
            ),
            Sign::TextChannel => (
                "#",
                "Text channel",
                None,
                &[HASH_LEFT, HASH_BOTTOM, Line(&[(16.5, 3.5), (14., 20.5)]), Line(&[(5., 8.5), (21., 8.5)])],
            ),
            Sign::LinkChannel => (">", "Link", None, LINK),
            Sign::Link => ("link", "Copy link", None, LINK),
            Sign::Forward => (">", "Forward", None, FORWARD),
            Sign::LockedText => (
                "#",
                "Private text channel",
                None,
                &[
                    HASH_LEFT,
                    HASH_BOTTOM,
                    Line(&[(15., 14.), (14., 20.5)]),
                    Line(&[(4., 8.5), (11., 8.5)]),
                    SHACKLE,
                    LOCK,
                ],
            ),
            Sign::Announcement => (
                "!",
                "Announcements",
                None,
                &[Line(&[(3., 9.), (9., 9.), (19., 4.), (19., 18.), (9., 14.), (3., 14.), (3., 9.)]), HORN],
            ),
            Sign::LockedAnnouncement => (
                "!",
                "Private announcements",
                None,
                &[
                    Line(&[
                        (3., 9.),
                        (8., 9.),
                        (11., 6.),
                        (11., 14.),
                        (17., 14.),
                        (17., 18.),
                        (9., 14.),
                        (3., 14.),
                        (3., 9.),
                    ]),
                    HORN,
                    SHACKLE,
                    LOCK,
                ],
            ),
            Sign::LockedVoice => (
                "~",
                "Private voice channel",
                None,
                &[
                    Line(&[(3., 10.), (6., 10.), (11., 6.), (11., 20.), (6., 16.), (3., 16.), (3., 10.)]),
                    Arc(11., 12., 5., 30., 57.),
                    Arc(11., 12., 9., 17., 52.),
                    SHACKLE,
                    LOCK,
                ],
            ),
            Sign::LockedForum => (
                "=",
                "Private forum",
                None,
                &[
                    Line(&[(10., 5.), (3., 5.), (3., 17.), (6., 17.), (6., 21.), (11., 17.), (20., 17.), (20., 15.)]),
                    SHACKLE,
                    LOCK,
                ],
            ),
            Sign::Notifications => (
                "alerts",
                "Notifications",
                None,
                &[
                    Arc(12., 10., 6., 180., 360.),
                    Line(&[(6., 10.), (6., 13.), (3.5, 17.), (20.5, 17.), (18., 13.), (18., 10.)]),
                    Arc(12., 18.5, 2., 10., 170.),
                ],
            ),
            Sign::Favourites => ("★", "Favourites", None, STAR),
            Sign::Messages => ("@", "Direct messages", None, BUBBLE),
            Sign::Add => ("add", "Join or create a server", None, PLUS),
            Sign::News => (
                "new",
                "What's new",
                None,
                &[
                    Line(&[(5.0, 3.5), (19.0, 3.5), (19.0, 20.5), (5.0, 20.5), (5.0, 3.5)]),
                    Line(&[(8.5, 8.0), (15.5, 8.0)]),
                    Line(&[(8.5, 12.0), (15.5, 12.0)]),
                    Line(&[(8.5, 16.0), (12.0, 16.0)]),
                ],
            ),
            Sign::Inbox => ("inbox", "Inbox", Some(Cmd::Inbox), INBOX),
            Sign::Find => ("find", "Find a channel or person", Some(Cmd::Find), FIND),
            Sign::Look => ("look", "Themes and layout", Some(Cmd::Themes), PALETTE),
            Sign::Settings => ("settings", "Settings", Some(Cmd::Settings), GEAR),
            Sign::Trouble => ("report", "Something's wrong", Some(Cmd::Trouble), WARNING),
            Sign::Search => ("search", "Search messages", Some(Cmd::Search), LENS),
            Sign::Threads => ("threads", "Threads", None, TREE),
            Sign::Pins => ("pins", "Pinned messages", None, PIN),
            Sign::PinnedChat => ("pin", "Pinned chat", None, PIN),
            Sign::Message => ("Message", "Send a direct message", None, BUBBLE),
            Sign::People => ("people", "Members", Some(Cmd::People), PEOPLE),
            Sign::Mods => ("mods", "Mod view", Some(Cmd::Mods), SHIELD),
            Sign::Friends => ("friends", "Friends", None, FRIEND),
            Sign::Group => ("new group", "New group", None, GROUP),
            Sign::Follow => ("follow", "Follow", None, BELL),
            Sign::Call => ("call", "Call", None, PHONE),
            Sign::Join => ("join", "Join", None, PHONE),
            Sign::JoinCall => ("join call", "Join the call", None, PHONE),
            Sign::Answer => ("answer", "Answer", None, PHONE),
            Sign::Leave => ("leave", "Leave the call", None, HANG_UP),
            Sign::Ignore => ("decline", "Decline call", None, CROSS),
            Sign::Ring => ("ring", "Ring or stop ringing people", None, BELL),
            Sign::Larger => ("full", "Fill the window", None, OUTWARD),
            Sign::Smaller => ("small", "Smaller", None, INWARD),
            Sign::PopOut => ("pop out", "Pop out", None, POP_OUT),
            Sign::BringBack => ("bring back", "Bring back", None, BRING_BACK),
            Sign::Float => ("float", "Let it float", None, FLOAT),
            Sign::Dock => ("dock", "Put it above the chat", None, DOCK),
            Sign::Camera => ("cam", "Turn on camera", None, CAMERA),
            Sign::VideoOn => ("cam", "Camera on", None, CAMERA),
            Sign::CameraOff => ("off", "Turn off camera", None, OFF),
            Sign::CallGrid => ("people", "Voice overview", None, PEOPLE),
            Sign::Overview => ("view", "Change the overview", None, SLIDERS),
            Sign::Unwatch => ("x", "Stop watching this stream", None, CROSS),
            Sign::Cameras => ("grid", "Watch cameras", None, GRID),
            Sign::Streams => ("grid", "Show all streams", None, GRID),
            Sign::ChooseStreams => ("streams", "Choose streams", None, SCREENS),
            Sign::ShareScreen => ("share", "Share screen", None, SHARE),
            Sign::ScreenSound => ("sound", "Stop sharing sound", None, SPEAKER),
            Sign::StopSharing => ("stop", "Stop sharing", None, END_SHARE),
            Sign::Record => ("mic", "Record a voice message", None, MIC),
            Sign::Pause => ("pause", "Pause", None, &[Bold((8., 5.), (8., 19.), 4.), Bold((16., 5.), (16., 19.), 4.)]),
            Sign::Sound => ("mute", "Mute video", None, SPEAKER),
            Sign::Silent => (
                "sound",
                "Unmute video",
                None,
                &[
                    Line(&[(3., 9.), (7., 9.), (12., 4.), (12., 20.), (7., 15.), (3., 15.), (3., 9.)]),
                    Line(&[(16., 9.), (22., 15.)]),
                    Line(&[(22., 9.), (16., 15.)]),
                ],
            ),
            Sign::PlayAudio => ("play", "Play audio", None, &[Full(&[(6., 3.), (21., 12.), (6., 21.), (6., 3.)])]),
            Sign::StopAudio => {
                ("stop", "Stop audio", None, &[Full(&[(5., 5.), (19., 5.), (19., 19.), (5., 19.), (5., 5.)])])
            }
            Sign::CallSound => ("audio", "Call volume and devices", None, SPEAKER),
            Sign::MuteStream => ("mute", "Mute stream", None, SPEAKER),
            Sign::UnmuteStream => ("sound", "Unmute stream", None, Sign::Silent.row().3),
            Sign::MutedHere => ("muted", "Muted for you", None, Sign::Silent.row().3),
            Sign::Stop => ("stop", "Stop watching", None, CROSS),
            Sign::Mute => ("mute", "Mute", Some(Cmd::Mute), MIC),
            Sign::Unmute => ("unmute", "Unmute", Some(Cmd::Mute), NO_MIC),
            Sign::Deafen => ("deafen", "Deafen", Some(Cmd::Deafen), PHONES),
            Sign::Undeafen => ("undeafen", "Undeafen", Some(Cmd::Deafen), NO_PHONES),
            Sign::Muted => ("muted", "Muted", None, NO_MIC),
            Sign::Deaf => ("deaf", "Deafened", None, NO_PHONES),
            Sign::Computer => ("pc", "Computer", None, SCREEN),
            Sign::Mobile => ("phone", "Phone", None, HANDSET),
            Sign::Speak => ("speak", "Speak", None, MIC),
            Sign::Decline => ("decline", "Decline", None, CROSS),
            Sign::RaiseHand => ("raise hand", "Ask to speak", None, HAND),
            Sign::LowerHand => ("lower hand", "Lower your hand", None, NO_HAND),
            Sign::Attach => ("+", "Attach a file", None, PLUS),
            Sign::Plus => ("+", "Attach a file or make a poll", None, PLUS),
            Sign::Emoji => (":)", "Emoji", Some(Cmd::Emoji), SMILE),
            Sign::Saved => ("★", "Saved media", Some(Cmd::Saved), STAR),
            Sign::Download => ("get", "Download", None, Glyph::Download.strokes()),
            Sign::Save => ("☆", "Add to favourites", None, STAR),
            Sign::Unsave => ("★", "Remove from favourites", None, FULL_STAR),
            Sign::React => (":)", "React", None, SMILE),
            Sign::Delete => ("delete", "Delete without asking", None, BIN),
            Sign::Reply => ("reply", "Reply", None, REPLY),
            Sign::Translate => ("translate", "Translate with Google", None, TRANSLATE),
            Sign::Untranslate => ("original", "Hide translation", None, TRANSLATE),
            Sign::TranslateDraft => {
                ("translate", "Translate draft with Google. Right-click for language", None, TRANSLATE)
            }
            Sign::TranslateChannel => {
                ("translate", "Translate visible messages with Google. Right-click for language", None, TRANSLATE)
            }
            Sign::CopyCode => ("copy", "Copy code", None, COPY),
            Sign::CopyText => ("copy", "Copy text", None, COPY),
            Sign::Unfold => ("+", "Expand", None, &[Line(&[(5., 9.), (12., 16.), (19., 9.)])]),
            Sign::Fold => ("-", "Collapse", None, &[Line(&[(5., 15.), (12., 8.), (19., 15.)])]),
            Sign::Language => ("lang", "Change language", None, ANGLES),
            Sign::Whole => ("whole", "View whole file", None, OUTWARD),
            Sign::Tick => ("ok", "Chosen", None, TICK),
            Sign::More => ("more", "More", None, DOTS),
            Sign::Back => {
                ("back", "Back", None, &[Line(&[(20., 12.), (4.5, 12.)]), Line(&[(11., 5.), (4., 12.), (11., 19.)])])
            }
            Sign::Send => (
                "send",
                "Send",
                None,
                &[Line(&[(3.5, 4.), (21., 12.), (3.5, 20.), (6.5, 12.), (3.5, 4.)]), Line(&[(6.5, 12.), (13., 12.)])],
            ),
            Sign::Bold => ("B", "Bold", Some(Cmd::Bold), HEAVY_B),
            Sign::Italic => (
                "I",
                "Italic",
                Some(Cmd::Italic),
                &[
                    Line(&[(10., 4.5), (17.5, 4.5)]),
                    Line(&[(6.5, 19.5), (14., 19.5)]),
                    Line(&[(14., 4.5), (10., 19.5)]),
                ],
            ),
            Sign::Underline => (
                "U",
                "Underline",
                Some(Cmd::Underline),
                &[
                    Line(&[(7., 3.5), (7., 11.)]),
                    Arc(12., 11., 5., 0., 180.),
                    Line(&[(17., 11.), (17., 3.5)]),
                    Line(&[(5.5, 20.), (18.5, 20.)]),
                ],
            ),
            Sign::Strike => ("S", "Strikethrough", Some(Cmd::Strike), STRUCK_S),
            Sign::Code => ("<>", "Code", Some(Cmd::Code), ANGLES),
            Sign::Spoiler => ("||", "Spoiler", Some(Cmd::Spoiler), NO_EYE),
            Sign::InboxUnread => ("unread", "Unread", None, BELL),
            Sign::InboxSaved => ("saved", "Bookmarks", None, Glyph::Bookmark.strokes()),
            Sign::InboxMentions => ("mentions", "Mentions", None, AT),
            Sign::InboxRead => ("read", "Mark as read", None, TICK),
            Sign::InboxCollapse => ("hide", "Hide its messages", None, &[Line(&[(5.5, 9.), (12., 15.5), (18.5, 9.)])]),
            Sign::InboxExpand => ("show", "Show its messages", None, Glyph::Right.strokes()),
            Sign::Menu(g) => ("", "", None, g.strokes()),
        }
    }
}

/// How much of each pixel a drawing covers, `size` pixels wide and high.
fn draw(strokes: &[S], size: i32) -> Vec<u8> {
    let k = size as f32 / 24.0;
    // Everything as straight pieces: the ends, half the width, and whether it clears.
    let mut lines = Vec::new();
    let mut full: &[(f32, f32)] = &[];
    // Thin lines get lost on small screens.
    let thin = (0.9 * k).max(0.65);
    let at = |p: (f32, f32)| (p.0 * k, p.1 * k);
    for s in strokes {
        match *s {
            Line(p) => lines.extend(p.windows(2).map(|p| (at(p[0]), at(p[1]), thin, false))),
            Full(p) => full = p,
            Bold(a, b, w) => lines.push((at(a), at(b), w / 2.0 * k, false)),
            Cut(a, b) => lines.push((at(a), at(b), thin + 1.6 * k, true)),
            Arc(x, y, r, from, to) => {
                let n = ((to - from) / 12.0).ceil().max(1.0);
                let p = |i: f32| {
                    let a = (from + (to - from) * i / n).to_radians();
                    at((x + r * a.cos(), y + r * a.sin()))
                };
                lines.extend((0..n as i32).map(|i| (p(i as f32), p(i as f32 + 1.0), thin, false)));
            }
        }
    }
    let mut out = Vec::with_capacity((size * size) as usize);
    for i in 0..size * size {
        let (x, y) = ((i % size) as f32 + 0.5, (i / size) as f32 + 0.5);
        // Inside when a line to the right crosses the edge an odd number of times.
        let crossed = full.windows(2).filter(|p| {
            let (a, b) = (at(p[0]), at(p[1]));
            (a.1 > y) != (b.1 > y) && x < a.0 + (y - a.1) / (b.1 - a.1) * (b.0 - a.0)
        });
        let mut cover = if crossed.count() % 2 == 1 { 1.0f32 } else { 0.0 };
        for &(a, b, half, clears) in &lines {
            let (dx, dy) = (b.0 - a.0, b.1 - a.1);
            let len = dx * dx + dy * dy;
            let t = if len > 0.0 { (((x - a.0) * dx + (y - a.1) * dy) / len).clamp(0.0, 1.0) } else { 0.0 };
            let off = (x - a.0 - t * dx).hypot(y - a.1 - t * dy);
            let on = (half - off + 0.5).clamp(0.0, 1.0);
            cover = if clears { cover.min(1.0 - on) } else { cover.max(on) };
        }
        out.push((cover * 255.0) as u8);
    }
    out
}

/// What says more about itself when the pointer rests on it.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Caption {
    Icon(Sign),
    /// A moment.
    Time(i64),
    /// A changed message, and when that was last.
    Edited(i64),
    /// A text file that is open or not, and how many lines it has.
    Fold(bool, usize),
    /// Where the link under the pointer leads.
    Link,
    /// Someone, and the voice channel they are in.
    Seat(crate::model::Id, crate::model::Id),
}

/// What the pointer rests on, until its name shows and after.
pub struct Hint {
    sign: Caption,
    r: Rect,
    /// When to show it. None once shown.
    pub at: Option<Instant>,
}

impl App {
    fn icon_size(&self) -> i32 {
        self.px(if self.touch.on { 22.0 } else { 18.0 })
    }

    /// How wide a button is: an icon, or its word with some room.
    pub fn sign_w(&mut self, s: Sign) -> i32 {
        if self.cfg.icons {
            self.px(if self.touch.on { 44.0 } else { 32.0 })
        } else {
            self.tw(s.row().0, Face::Small) + self.px(16.0)
        }
    }

    /// Leave space for the title. The last buttons share one menu when they don't fit.
    pub(crate) fn fit_tools(&mut self, tools: &mut Vec<(Sign, crate::app::Act, bool)>, room: i32) {
        self.fit_spaced(tools, room, 0)
    }

    pub(crate) fn fit_spaced(&mut self, tools: &mut Vec<(Sign, crate::app::Act, bool)>, room: i32, gap: i32) {
        let mut width: i32 = tools.iter().map(|t| self.sign_w(t.0) + gap).sum();
        if width - gap <= room {
            return;
        }
        let more = self.sign_w(Sign::More);
        let mut keep = tools.len();
        while keep > 0 && width + more > room {
            keep -= 1;
            width -= self.sign_w(tools[keep].0) + gap;
        }
        let items = tools.drain(keep..).flat_map(|(s, a, on)| s.overflow(a, on)).collect();
        tools.push((Sign::More, crate::app::Act::More(items), false));
    }

    /// An icon in the middle of a place, or its word.
    pub fn sign(&mut self, cv: &mut Canvas, s: Sign, r: Rect, face: Face, col: Color) {
        if !self.cfg.icons {
            return self.centre(cv, s.row().0, r, face, col);
        }
        self.signs.push((r, Caption::Icon(s)));
        self.drawing(cv, s, r, self.icon_size(), col);
    }

    /// The lock describes the everyone overwrite, even for an administrator.
    pub(crate) fn channel_lock(&self, ch: &crate::model::Channel) -> bool {
        const VIEW: u64 = 1 << 10;
        const CONNECT: u8 = 20;
        if ch.guild_id == 0 || !matches!(ch.kind, 0 | 2 | 5 | 13 | 15 | 16 | 998) {
            return false;
        }
        if ch.is_voice() && !self.d.can_in(ch.id, CONNECT) {
            return true;
        }
        let bits = if ch.is_voice() { VIEW | 1 << CONNECT } else { VIEW };
        ch.nsfw_override != Some(true)
            && ch.permission_overwrites.iter().any(|o| o.id == ch.guild_id && o.deny & bits != 0)
    }

    pub(crate) fn channel_sign(&self, ch: &crate::model::Channel) -> Option<Sign> {
        if !self.cfg.icons {
            return None;
        }
        match (ch.kind, self.channel_lock(ch)) {
            (0, false) => Some(Sign::TextChannel),
            (998, _) => Some(Sign::LinkChannel),
            (0, true) => Some(Sign::LockedText),
            (5, false) => Some(Sign::Announcement),
            (5, true) => Some(Sign::LockedAnnouncement),
            (2 | 13, false) => Some(Sign::Sound),
            (2 | 13, true) => Some(Sign::LockedVoice),
            (15 | 16, true) => Some(Sign::LockedForum),
            (15 | 16, false) if self.fluxer() => Some(Sign::Messages),
            (10..=12, _) if self.fluxer() => Some(Sign::Threads),
            _ => None,
        }
    }

    /// The lock and the channel share one mask, including at fractional scales.
    pub fn chan_mark(&mut self, cv: &mut Canvas, ch: &crate::model::Channel, r: Rect, col: Color) {
        if let Some(sign) = self.channel_sign(ch) {
            self.drawing(cv, sign, r, r.w.min(r.h), col);
        } else {
            self.mark_txt(cv, ch.mark(), r, col);
        }
    }

    /// An icon of any size in the middle of a place.
    pub(crate) fn drawing(&mut self, cv: &mut Canvas, s: Sign, r: Rect, n: i32, col: Color) {
        let (x, y) = (r.x + (r.w - n) / 2, r.y + (r.h - n) / 2);
        if cv.visible(&Rect::new(x, y, n, n)) {
            // Another zoom makes the old sizes useless.
            if self.drawn.len() > 120 {
                self.drawn.clear();
            }
            let mask = self.drawn.entry((s, n)).or_insert_with(|| draw(s.row().3, n));
            cv.mask(x, y, n, n, mask, col);
        }
    }

    /// Like `button`, with an icon.
    pub fn sign_button(&mut self, cv: &mut Canvas, r: Rect, s: Sign, act: crate::app::Act) {
        self.button(cv, r, "", act, false);
        let c = self.theme.colors.clone();
        let col = match (s, self.hot(&r)) {
            (Sign::Delete, _) => c.danger,
            (_, true) => c.bright,
            _ => c.muted,
        };
        self.sign(cv, s, r, Face::Ui, col);
    }

    /// A small button that closes or takes away. It needs no name.
    pub fn cross(&mut self, cv: &mut Canvas, r: Rect, act: crate::app::Act) {
        self.button(cv, r, "", act, false);
        let c = self.theme.colors.clone();
        let col = if self.hot(&r) { c.bright } else { c.muted };
        self.cross_mark(cv, r, col);
    }

    pub(crate) fn cross_mark(&mut self, cv: &mut Canvas, r: Rect, col: Color) {
        if !self.cfg.icons {
            return self.centre(cv, "x", r, Face::Ui, col);
        }
        let n = self.signs.len();
        self.sign(cv, Sign::Stop, r, Face::Ui, col);
        self.signs.truncate(n);
    }

    /// Follows the pointer: starts, keeps or drops the name of an icon.
    pub fn hint_follow(&mut self) {
        let (x, y) = self.mouse;
        let over = self.signs.iter().rev().find(|s| s.0.contains(x, y)).copied();
        if over == self.hint.as_ref().map(|h| (h.r, h.sign)) {
            return;
        }
        let shown = self.hint.take().is_some_and(|h| h.at.is_none());
        if shown {
            self.all();
        }
        // After one name the next comes at once.
        let wait = if shown { Duration::ZERO } else { REST };
        self.hint = over.map(|(r, sign)| Hint { sign, r, at: Some(Instant::now() + wait) });
    }

    pub fn hint_show(&mut self) {
        if let Some(h) = &mut self.hint {
            h.at = None;
            self.all();
        }
    }

    /// A press says that the name is no longer needed.
    pub fn hint_drop(&mut self) {
        if let Some(h) = &mut self.hint {
            // Far away, so that it stays gone until the pointer has left.
            if h.at.replace(Instant::now() + Duration::from_secs(86400)).is_none() {
                self.all();
            }
        }
    }

    /// What it says, and a second line that may be empty.
    fn caption(&self, s: Caption) -> (String, String) {
        let exact = |secs| self.cfg.display.exact_time(secs);
        match s {
            Caption::Icon(s) => (s.row().1.into(), String::new()),
            Caption::Edited(at) => (format!("Last edited {}", exact(at)), crate::judge::away(at)),
            Caption::Fold(open, n) => {
                (format!("{} ({n} lines)", if open { "Collapse" } else { "Expand" }), String::new())
            }
            Caption::Time(at) => (exact(at), crate::judge::away(at)),
            Caption::Seat(user, chan) => {
                let guild = self.d.channels.get(&chan).map_or(0, |c| c.guild_id);
                (self.d.user_name(user, guild), format!("in {}", self.d.chan_name(chan)))
            }
            Caption::Link => {
                let to = self.hit(self.mouse.0, self.mouse.1).and_then(|h| crate::links::address(&h.act));
                (to.map_or(String::new(), |u| self.veil(&u).into_owned()), String::new())
            }
        }
    }

    /// The name on show, for the tests.
    pub fn hint_words(&self) -> String {
        let Some(h) = self.hint.as_ref().filter(|h| h.at.is_none()) else { return "nothing".into() };
        let (name, more) = self.caption(h.sign);
        if more.is_empty() {
            name
        } else {
            format!("{name} / {more}")
        }
    }

    /// In a window only the addresses of links show. Its buttons say what they do.
    pub fn link_view(&mut self, cv: &mut Canvas) {
        if self.hint.as_ref().is_some_and(|h| h.sign == Caption::Link) {
            self.hint_view(cv);
        }
    }

    pub fn hint_view(&mut self, cv: &mut Canvas) {
        let Some(h) = self.hint.as_ref().filter(|h| h.at.is_none()) else { return };
        // The button may have moved or changed under a resting pointer.
        let r = h.r;
        let Some(&(_, sign)) = self.signs.iter().rev().find(|s| s.0 == r) else {
            return;
        };
        let t = self.theme.clone();
        let c = &t.colors;
        let (name, more) = &self.caption(sign);
        if name.is_empty() {
            return;
        }
        let cmd = if let Caption::Icon(s) = sign { s.row().2 } else { None };
        let key = cmd.and_then(|c| self.cfg.keys.of(c)).map_or(String::new(), |k| k.to_string());
        let (p, gap) = (self.px(9.0), self.px(5.0));
        let kw = if key.is_empty() { 0 } else { self.tw(&key, Face::Small) + p };
        // The beginning of a long address says where it leads.
        let most = self.px(560.0).min(self.size.0 - 2 * (gap + p) - kw).max(1);
        let nw = self.tw(name, Face::Small).min(most);
        let (mw, line) = (self.tw(more, Face::Small), self.px(18.0));
        let (w, h) = ((nw + kw).max(mw) + 2 * p, self.px(26.0) + if mw > 0 { line } else { 0 });
        let x = (r.x + (r.w - w) / 2).clamp(gap, (self.size.0 - w - gap).max(gap));
        // Below the button, or above where that has no room.
        let y = if r.bottom() + gap + h <= self.size.1 { r.bottom() + gap } else { r.y - gap - h };
        let b = Rect::new(x, y, w, h);
        cv.boxed(b, self.px(t.shape.radius as f32), self.px(1.0), c.border, c.raised);
        if mw > 0 {
            let first = Rect::new(b.x, b.y + self.px(4.0), w, line);
            self.centre(cv, name, first, Face::Small, c.bright);
            return self.centre(cv, more, Rect { y: first.bottom(), ..first }, Face::Small, c.muted);
        }
        self.txt(cv, name, b.x + p, b.y + h / 2, nw, Face::Small, c.text);
        self.txt(cv, &key, b.x + 2 * p + nw, b.y + h / 2, kw, Face::Small, c.muted);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [Sign; 108] = [
        Sign::Download,
        Sign::InboxUnread,
        Sign::InboxSaved,
        Sign::InboxMentions,
        Sign::InboxRead,
        Sign::InboxCollapse,
        Sign::InboxExpand,
        Sign::Notes,
        Sign::Explore,
        Sign::Folder,
        Sign::TextChannel,
        Sign::LinkChannel,
        Sign::Link,
        Sign::Forward,
        Sign::Announcement,
        Sign::LockedText,
        Sign::LockedAnnouncement,
        Sign::LockedVoice,
        Sign::LockedForum,
        Sign::Notifications,
        Sign::Favourites,
        Sign::Messages,
        Sign::Add,
        Sign::Inbox,
        Sign::News,
        Sign::Find,
        Sign::Look,
        Sign::Settings,
        Sign::Trouble,
        Sign::Search,
        Sign::Threads,
        Sign::Pins,
        Sign::PinnedChat,
        Sign::Message,
        Sign::People,
        Sign::Mods,
        Sign::Friends,
        Sign::Group,
        Sign::Follow,
        Sign::Call,
        Sign::Join,
        Sign::JoinCall,
        Sign::Answer,
        Sign::Leave,
        Sign::Ignore,
        Sign::Ring,
        Sign::Larger,
        Sign::Smaller,
        Sign::Float,
        Sign::PopOut,
        Sign::BringBack,
        Sign::Dock,
        Sign::Stop,
        Sign::CallSound,
        Sign::MuteStream,
        Sign::UnmuteStream,
        Sign::MutedHere,
        Sign::Record,
        Sign::PlayAudio,
        Sign::Pause,
        Sign::Sound,
        Sign::Silent,
        Sign::StopAudio,
        Sign::Camera,
        Sign::CameraOff,
        Sign::VideoOn,
        Sign::Cameras,
        Sign::Streams,
        Sign::ChooseStreams,
        Sign::CallGrid,
        Sign::Overview,
        Sign::Unwatch,
        Sign::ShareScreen,
        Sign::StopSharing,
        Sign::ScreenSound,
        Sign::Mute,
        Sign::Unmute,
        Sign::Deafen,
        Sign::Undeafen,
        Sign::Muted,
        Sign::Deaf,
        Sign::Computer,
        Sign::Mobile,
        Sign::Speak,
        Sign::Decline,
        Sign::RaiseHand,
        Sign::LowerHand,
        Sign::Attach,
        Sign::Plus,
        Sign::Emoji,
        Sign::Saved,
        Sign::Save,
        Sign::Unsave,
        Sign::React,
        Sign::Delete,
        Sign::Reply,
        Sign::Translate,
        Sign::Untranslate,
        Sign::TranslateChannel,
        Sign::TranslateDraft,
        Sign::CopyCode,
        Sign::CopyText,
        Sign::Unfold,
        Sign::Fold,
        Sign::Language,
        Sign::Whole,
        Sign::Tick,
        Sign::More,
    ];

    #[test]
    fn icons_are_visible_whole_and_named() {
        for s in ALL {
            let (word, name, _, strokes) = s.row();
            assert!(!word.is_empty() && !name.is_empty());
            for n in [12, 18, 27, 54] {
                let m = draw(strokes, n);
                assert_eq!(m.len(), (n * n) as usize);
                let ink = m.iter().map(|v| *v as f32 / 255.0).sum::<f32>() / (n * n) as f32;
                assert!((0.03..0.5).contains(&ink), "{s:?} at {n}: {ink}");
                // Nothing is cut off at the edge.
                let edge = (0..n * n).filter(|i| i % n == 0 || i % n == n - 1 || i / n == 0 || i / n == n - 1);
                assert!(edge.into_iter().all(|i| m[i as usize] < 200), "{s:?} at {n} leaves its box");
            }
        }
    }

    #[test]
    fn muted_and_open_look_different() {
        for (a, b) in [(MIC, NO_MIC), (PHONES, NO_PHONES)] {
            let (a, b) = (draw(a, 18), draw(b, 18));
            assert!(a.iter().zip(&b).filter(|(a, b)| a.abs_diff(**b) > 100).count() > 20);
        }
    }
}
