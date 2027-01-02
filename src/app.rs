//! State and behaviour. Nothing here knows about the window system, so the
//! whole client can also be driven and drawn without a display.

use crate::admin::{Admin, Ask, Page, Req, Rows};
use crate::ask::Asker;
use crate::canvas::Rect;
use crate::compose::Means;
use crate::compose::{Aside, Draft, Pending};
use crate::friends::Circle;
use crate::images::Store;
use crate::keep::{Keep, Kept};
use crate::maker::{self, Maker};
use crate::mark::Mark;
use crate::me;
use crate::mention::Item;
use crate::model::*;
use crate::net::{enc, At, Clip, Ev, Net};
use crate::prefs::{self, Prefs};
use crate::text::{self, Fonts, Span};
use crate::theme::{self, Theme};
use crate::threads::{self, Forum, Threads};
use crate::view::display::Font;
use crate::view::fonts::FontList;
use cosmic_text::{
    Action, Attrs, Buffer, Cursor, Edit, Editor, Family, FontSystem, Metrics, Motion, Selection, Shaping, Wrap,
};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Place {
    Favs,
    Dms,
    Guild(Id),
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Tab {
    Favs,
    Gifs,
    Emoji,
    Stickers,
}

/// A picture opened large.
#[derive(Clone, Debug, Default)]
pub struct Zoom {
    pub attachment: Id,
    pub proxy: String,
    pub open: String,
    pub w: u32,
    pub h: u32,
    pub anim: bool,
    /// The file is a film that plays like a GIF.
    pub film: bool,
    /// The picture already shown in chat.
    pub preview: Option<u64>,
    /// How much larger than fitting the window. 0 and 1 both mean fitted.
    pub k: f32,
    /// How far its middle has been moved from the middle of the window.
    pub off: (f32, f32),
}
impl Zoom {
    /// The address of a picture of it, also when it is a film.
    pub fn still(&self) -> String {
        if self.film {
            crate::view::sized(&self.proxy, self.w, false)
        } else {
            self.proxy.clone()
        }
    }

    /// The size at which it fits the window.
    pub fn fitted(&self, size: (i32, i32), scale: f32) -> (i32, i32) {
        let px = |v: f32| (v * scale) as i32;
        crate::view::fit(self.w, self.h, size.0 - px(40.0), size.1 - px(104.0), scale)
    }

    pub fn rect(&self, size: (i32, i32), scale: f32) -> Rect {
        let (w, h) = self.fitted(size, scale);
        let k = self.k.max(1.0);
        let (w, h) = (w as f32 * k, h as f32 * k);
        let mid = |all: i32, len: f32, off: f32| ((all as f32 - len) / 2.0 + off) as i32;
        Rect::new(mid(size.0, w, self.off.0), mid(size.1, h, self.off.1), w as i32, h as i32)
    }

    /// Zooms by a factor, keeping what is under `at` in place.
    pub fn by(&mut self, f: f32, at: (i32, i32), size: (i32, i32), scale: f32) {
        let (w, _) = self.fitted(size, scale);
        // Four screen pixels for each of its own is as close as it gets.
        let most = (self.w as f32 * 4.0 / w as f32).max(4.0);
        let old = self.k.max(1.0);
        self.k = (old * f).clamp(1.0, most);
        let r = self.k / old;
        let to = |p: i32, all: i32, off: f32| {
            let p = p as f32 - all as f32 / 2.0;
            p - (p - off) * r
        };
        self.off = (to(at.0, size.0, self.off.0), to(at.1, size.1, self.off.1));
        self.hold(size, scale);
    }

    /// How much larger than fitted to ask for it: at most twice too large, never
    /// larger than it is, and within what is reasonable to hold in memory.
    pub fn sharp(&self, fitted: i32) -> f32 {
        if self.anim || self.k <= 1.0 {
            return 1.0;
        }
        let own = self.w as f32 / fitted as f32;
        let area = self.w as f32 * self.h as f32;
        let room = (12e6 / area.max(1.0)).sqrt().min(1.0) * own;
        2f32.powf(self.k.log2().ceil()).min(room).max(1.0)
    }

    /// Keeps it from being moved out of sight.
    pub fn hold(&mut self, size: (i32, i32), scale: f32) {
        let (w, h) = self.fitted(size, scale);
        let lim = |len: i32, all: i32, off: f32| {
            let m = ((len as f32 * self.k.max(1.0) - all as f32) / 2.0).max(0.0);
            off.clamp(-m, m)
        };
        self.off = (lim(w, size.0, self.off.0), lim(h, size.1, self.off.1));
    }
}

/// The shape of the pictures of people.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum Faces {
    #[default]
    Theme,
    Round,
    Square,
}

/// What a click on a region does.
#[derive(Clone, Debug)]
pub enum Act {
    /// Another page of a small screen.
    Turn(crate::touch::Page),
    /// What Enter does in the box for messages.
    SendIt,
    #[cfg(target_os = "android")]
    SelectText(String),
    /// Takes the pointer without doing anything, such as a popup's background.
    Block,
    /// Only highlights, such as a message row.
    Row,
    View(Place),
    Open(Id),
    Travel(isize),
    Collapse(Id),
    /// Every category of a server.
    CollapseAll(Id, bool),
    /// Lists the devices someone is in a voice channel with, or no longer.
    Devices(Id, Id),
    Tab(crate::tabs::Action),
    /// Scroll the server or channel list to an unread row.
    Reveal(bool, i32),
    Url(String),
    Play(String),
    /// A film that is shown like a GIF. It opens large, or in the player if it can't move.
    Clip(Box<Zoom>),
    Film(String, String),
    Movie(crate::film::Control),
    Audio(String, Option<(i32, i32)>),
    AudioSpeed,
    Record(crate::audio::Record),
    /// Says where a link leads before it opens, and then opens it, always or once.
    Out(crate::links::Way),
    Go(crate::links::Way, bool),
    Zoom(Box<Zoom>),
    Spoiler(Id),
    ShowMore(Id),
    React(Id, Emoji),
    Quick(Id, Emoji),
    Reply(Id),
    ReplyMention(bool),
    Edit(Id),
    AskDelete(Id),
    Delete(Id),
    CopyText(String),
    CopyEmojiLicence,
    /// Translates a message, or hides its translation.
    Translate(Id),
    TranslateBrowser(Id),
    Untranslate(Id),
    /// Translates what is on screen in a channel, new messages too, or stops.
    TranslateChannel(Id),
    StartTranslating(Id),
    /// Picks the language to read in.
    TranslateMenu,
    TranslateTo(String),
    /// Translates what is being written, or picks the language for it.
    TranslateDraft,
    DraftLangMenu,
    DraftLang(Option<String>),
    CopyCode(Rc<str>),
    CopyPicture(String),
    ExpandText(Id, Id),
    /// What the other buttons of a text file in a message do.
    TextFile(crate::snippet::Do, Id, Box<Attachment>),
    /// Saves something or removes it, from a menu and from the star on it.
    Keep(Box<Keep>),
    Star(Box<Keep>),
    MsgMenu(Id),
    Express(crate::express::Do),
    /// A row of emoji to react with, in the menu of a message.
    Quicks(Id),
    Found(crate::view::found::Do),
    ChanMenu(Id),
    More(Vec<(String, Act)>),
    PickSticker,
    /// Waits for new keys for a command.
    Rebind(crate::keys::Cmd),
    Bind(crate::keys::Cmd, Option<crate::keys::Combo>),
    ResetKeys(Option<crate::keys::Cmd>),
    /// Copies a webhook's address.
    HookCopy(Id),
    /// A webhook's picture: offer what can be done, or choose one.
    HookPicture(Id, bool),
    FavChan(Id),
    MarkRead(Id),
    /// Makes a message and those after it new again.
    MarkUnread(Id),
    /// Leads to the first new message.
    ToNew(Id),
    /// Marks the open channel as read.
    ReadHere,
    /// Closes a strip above the channel.
    ShutStrip(String),
    TextMenu,
    /// An entry of that menu, and whether there is anything for it to do.
    Text(crate::textmenu::Do, bool),
    /// Zooms the open picture by this many steps. 0 fits it to the window.
    ZoomBy(i32),
    StepPicture(i32),
    /// The open picture itself, which can be dragged.
    Grab,
    /// A scroll bar, which can be dragged.
    Bar(crate::bars::Pane),
    Picker(Tab, Option<Id>),
    Gif(Box<Gif>),
    GifMenu(String),
    FavGif(Box<Gif>),
    Fav(Box<Favorite>),
    FavMenu(Id),
    UnFav(Id),
    AskUnFav(Id),
    FavEmoji(Emoji),
    SkinTone(usize),
    FavSticker(Id),
    Faces(Faces),
    Layout(crate::view::Layout),
    FirstLook(crate::view::Layout),
    FirstTheme(&'static str),
    Emoji(Emoji),
    Sticker(Id),
    Theme(String),
    ChooseFont(Font),
    Font(Font, String),
    /// Own themes: making, changing and sharing them.
    Make(maker::Do),
    /// The settings window, at one of its pages.
    Settings(me::Page),
    /// A field of the profile form.
    Field(usize),
    SaveProfile,
    UndoProfile,
    /// Chooses a new `avatar` or `banner`.
    Picture(&'static str),
    Crop(crate::crop::Do),
    /// Takes it away; false asks first.
    NoPicture(&'static str, bool),
    Flip(me::Flip),
    /// What a right click on the own name offers.
    MeMenu,
    StatusTime(Option<&'static str>),
    StatusEmoji,
    AskLogout,
    Switcher,
    Command(crate::keys::Cmd),
    Drafts,
    Close,
    Attach,
    Unattach(usize),
    /// Opens a picture that is waiting to be sent.
    ShowFile(u64),
    /// What can be done with a file that waits to be sent.
    /// A received file to put on disk: its address and name.
    Save(String, String),
    #[cfg(target_os = "android")]
    ShareFile(String, String),
    #[cfg(target_os = "android")]
    PickFile(i32),
    FileMenu(u64),
    FileSpoiler(u64),
    AttachText,
    FileAbout(u64),
    FileRename(u64),
    FileMove(u64, isize),
    /// Opens the list of places to forward a message to.
    Forward(Id),
    ForwardPick(crate::forward::Dest),
    ForwardFocus(bool),
    ForwardSend,
    /// Tries a message that did not go out again.
    Resend(String),
    CancelUpload(String),
    /// Puts it back into the composer.
    Rework(String),
    /// Gives it up.
    Unsend(String),
    RetryHistory,
    CancelCtx,
    Login,
    Accounts(crate::accounts::Do),
    ChangeServer,
    CheckServer,
    AllowHttp,
    HomeServer,
    BackServer,
    Logout,
    Jump(Id),
    Complete(usize),
    Bottom,
    Editor(i32, i32),
    /// Puts marks such as `**` around what is selected in the message box.
    Wrap(&'static str),
    /// The small card, and the whole page.
    Profile(Id),
    FullProfile(Id),
    ProfileTab(u8),
    /// Opens or creates the direct message with someone.
    Message(Id),
    Activity(Id, Id),
    CardField,
    CardSend,
    Size(Sz, i32),
    /// Shows or hides who is in this channel.
    People,
    Search,
    SearchField,
    SearchTool(crate::find::Tool),
    /// Takes a line of the list under the search field.
    Offer(usize),
    CloseSearch,
    Pins,
    /// Sends a change to Fluxer.
    Do(Box<Req>),
    /// Asks before doing it, saying what it is.
    Sure(String, Box<Req>),
    RevokeApp(Id, bool),
    ShowBadge(usize),
    LinkAccount(me::connections::Action),
    EndDevice(crate::devices::Action),
    /// Deletes what the account wrote in a channel, or in all of a server.
    Erase(Id, bool),
    Zone(me::zone::Action),
    GuildDms {
        guild: Id,
        bots: bool,
        allow: bool,
    },
    Ask(Box<Ask>),
    Answer,
    EditNote(Id),
    NoteClick,
    SaveNote,
    Trouble(crate::trouble::Do),
    Judge(crate::judge::Do),
    Mod(crate::modview::Do),
    Report(crate::report::Do),
    Admin(Id, Page),
    /// Someone, and the server that is meant: what is listed can be from another than the open one.
    PersonMenu(Id, Id),
    Invite(Id),
    Invitation(crate::admin::invite::Do),
    PickEmoji,
    PickManyEmoji,
    /// More pins, or the page of a search that didn't arrive once more.
    MoreFound,
    FoundPage(u32),
    /// Opens a channel at one message.
    Goto(Id, Id),
    GuildMenu(Id),
    MarkGuild(Id),
    MarkCategory(Id),
    /// Changes how a guild notifies.
    /// A change to the notifications of a server (channel 0) or a channel.
    Notify(Id, Id, crate::notify::Change),
    /// How long to mute it for.
    Silence(Id, Id),
    /// Which messages of a channel or category notify.
    Levels(Id),
    BadgeMenu(Id, Id),
    ServerAlerts(Id),
    /// The threads of a channel, or tags.
    Threads(Id, threads::Tab),
    MoreThreads,
    /// Shows posts with this tag, or puts it on the new one.
    Tag(Id, bool),
    SortPosts,
    PostLayout,
    MorePosts,
    /// Starts a post, or puts it aside.
    WritePost(bool),
    CancelPost,
    PostTitle,
    Friends(Circle),
    OlderLog(Id),
    /// Opens a voice channel and joins it.
    Voice(Id),
    /// Joins a voice channel or a call that is going on.
    Join(Id),
    Audience(Id),
    Topic,
    AcceptEntry,
    AgeMenu(Id),
    /// Calls the people of a direct message.
    Call(Id),
    RingMenu(Id),
    RingPerson(Id, Id, bool),
    Leave,
    Mute,
    Deafen,
    /// Declines the call that rings.
    Ignore,
    Camera,
    UseCamera(Id, u64, String),
    CameraOff,
    Cameras,
    CallGrid,
    /// What the overview of the call shows, and one change to that.
    OverviewMenu,
    Overview(crate::watch::Choice),
    Tile(usize),
    PageOfCameras(usize),
    ShareScreen,
    ShareHeight(u64, u32),
    ShareRate(u64, u32),
    StartShare(bool, Id, u64),
    StopScreenSound,
    StopSharing,
    /// Shows the screen that a connection shares.
    Watch(String),
    /// The same, next to those already on show.
    WatchToo(String),
    WatchAll,
    /// Opens the list of who shares.
    ChooseStreams,
    /// Starts or stops watching one of them. The list stays open.
    PickStream(String),
    /// All of them again, after one was enlarged.
    WatchGrid,
    Unwatch(String),
    StreamMenu(String),
    StopWatching,
    /// Whether it fills the window.
    WatchFull(bool),
    /// Whether the screen floats over the chat.
    WatchFloat(bool),
    WatchPop(bool),
    /// Shows all of the screen again.
    WatchFit,
    WatchMenu,
    WatchVolume,
    LocalMute(Id),
    CallSound,
    Viewers,
    Viewer(Id),
    PickDevice(bool),
    /// How loud someone is, as a row to drag in.
    Volume(Id),
    Device(Box<crate::calls::Device>),
    Bookmark(crate::bookmarks::Action),
    Inbox(crate::inbox::Do),
    CheckUpdates,
    News(bool),
    Restart,
    Servers(crate::join::Do),
    Group(crate::group::Do),
    Folders(crate::folders::Do),
    /// Where channels and roles stand.
    Order(crate::order::Do),
    Sections(crate::server::Edit),
    /// Something in the settings of a server, most of it not sent before it is saved.
    Desk(crate::admin::desk::Do),
    NewChan(crate::admin::make::Do),
    CopyChannel(Id),
    /// Asks for proof of who this is, then deletes a server, gives it to someone, or
    /// changes whether its moderators need two-factor authentication.
    EraseServer(Id),
    GiveServer(Id, Id),
    Guard(Id, bool),
    GuildFeature(Id, &'static str, bool),
    /// Starts or stops trying the microphone.
    TryMic,
    /// The next key becomes the one to hold for talking.
    TalkKey,
    Poll(crate::polls::PollAct),
}

/// What a size setting changes.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Sz {
    Zoom,
    Text,
    Emoji,
    Reactions,
}
pub const SIZES: [(Sz, &str); 4] =
    [(Sz::Zoom, "zoom"), (Sz::Text, "text"), (Sz::Emoji, "emoji"), (Sz::Reactions, "reactions")];

pub struct Hit {
    pub r: Rect,
    pub act: Act,
    pub alt: Option<Act>,
}

/// How long a notice stays.
pub const TOAST: Duration = Duration::from_secs(6);

pub enum Popup {
    Picker {
        tab: Tab,
        q: String,
        react: Option<Id>,
        scroll: f32,
    },
    Switcher {
        q: String,
        sel: usize,
        items: Vec<crate::switcher::Choice>,
    },
    /// The accounts that are signed in here. The number after the last one adds another.
    Accounts {
        sel: usize,
    },
    Forward(Box<crate::forward::Forward>),
    Audience {
        scroll: f32,
    },
    Topic {
        scroll: f32,
    },
    Gate(Id, crate::age::Gate, Box<Act>),
    Ask(Ask),
    Verify(Box<crate::devices::Confirm>),
    Zone(me::zone::Panel),
    Fonts(FontList),
    /// A text file from a message, and what it can be coloured as.
    File(Box<crate::snippet::Whole>),
    Languages(crate::snippet::Languages),
    Note(Box<crate::notes::Form>),
    /// Asks about a problem that was just saved.
    Bug(Box<crate::trouble::Form>),
    Way(crate::links::Way),
    Admin(Admin),
    /// A new channel or category.
    Make(Box<crate::admin::make::Make>),
    Case(Box<crate::judge::Case>),
    Report(Box<crate::report::Report>),
    Threads(Threads),
    Friends {
        circle: Circle,
        q: String,
        scroll: f32,
    },
    Menu {
        x: i32,
        y: i32,
        items: Vec<(String, Act)>,
    },
    Zoom(Zoom),
    Crop(Box<crate::crop::Editor>),
    Movie,
    Profile(Sheet),
    Settings {
        page: me::Page,
        scroll: f32,
        q: String,
    },
    Maker(Box<Maker>),
    Inbox(crate::inbox::Inbox),
    News {
        all: bool,
        scroll: f32,
    },
    Places(crate::join::Panel),
    Group(crate::group::Pick),
    Invite(crate::admin::invite::Form),
    Polls(crate::polls::Panel),
    Pins(Search),
    /// Who reacted to a message.
    Who(crate::express::Who),
    /// What an emoji or a sticker is.
    Piece(Box<crate::express::Card>),
}
impl Popup {
    /// How far its list is scrolled, if it has one that isn't kept elsewhere.
    pub(crate) fn scroll(&mut self) -> Option<&mut f32> {
        Some(match self {
            Popup::Picker { scroll, .. }
            | Popup::Profile(Sheet { scroll, .. })
            | Popup::Zone(me::zone::Panel { scroll, .. })
            | Popup::Fonts(FontList { scroll, .. })
            | Popup::Settings { scroll, .. }
            | Popup::Threads(Threads { scroll, .. })
            | Popup::Friends { scroll, .. }
            | Popup::Inbox(crate::inbox::Inbox { scroll, .. })
            | Popup::Pins(Search { scroll, .. })
            | Popup::Who(crate::express::Who { scroll, .. })
            | Popup::News { scroll, .. }
            | Popup::Audience { scroll }
            | Popup::Topic { scroll }
            | Popup::Places(crate::join::Panel { scroll, .. })
            | Popup::Group(crate::group::Pick { scroll, .. })
            | Popup::Invite(crate::admin::invite::Form { scroll, .. })
            | Popup::Admin(Admin { scroll, .. }) => scroll,
            Popup::Maker(m) => &mut m.scroll,
            Popup::Make(m) => &mut m.scroll,
            Popup::File(w) => &mut w.at.1,
            Popup::Languages(l) => &mut l.scroll,
            _ => return None,
        })
    }

    pub(crate) fn private_form(&self) -> bool {
        matches!(self, Popup::Note(_)) || matches!(self, Popup::Ask(a) if a.private())
    }

    /// Whether it is still there after a menu or question on top of it.
    pub fn stays(&self) -> bool {
        matches!(
            self,
            Popup::Admin(_)
                | Popup::File(_)
                | Popup::Report(_)
                | Popup::Threads(_)
                | Popup::Friends { .. }
                | Popup::Settings { .. }
                | Popup::Maker(_)
                | Popup::Inbox(_)
                | Popup::News { .. }
                | Popup::Places(_)
                | Popup::Group(crate::group::Pick { links: None, .. })
                | Popup::Pins(_)
                | Popup::Who(_)
                | Popup::Profile(Sheet { full: true, .. })
        )
    }
}

/// Someone's profile, as a card where it was asked for or as a page.
pub struct Sheet {
    pub user: Id,
    /// What it stands beside, without covering it.
    pub at: Rect,
    pub full: bool,
    /// About them, servers in common, friends in common.
    pub tab: u8,
    pub scroll: f32,
    pub data: Option<Result<Box<Profile>, String>>,
    pub quick: Option<Box<crate::direct::card::Quick>>,
}

/// How long the loaded history gets by messages that arrive while someone
/// reads further up.
const MOST: usize = 500;

/// The loaded part of one channel's history, oldest first.
#[derive(Default)]
pub struct Log {
    pub msgs: Vec<Message>,
    pub more: bool,
    /// Set after jumping back in time: there are newer messages not loaded.
    pub newer: bool,
    /// The newest message that came meanwhile and wasn't kept.
    missed: Id,
    pub loading: bool,
    /// The last request; answers to older ones are dropped.
    want: Option<u64>,
    pub loaded: bool,
    pub error: Option<At>,
    pub scroll: f32,
    /// A visible message, its distance from the top and the scroll at that point.
    pub anchor: Option<(Id, i32, f32)>,
    /// Arrived while scrolled up; their height is added to `scroll` next frame.
    pub grew: Vec<Id>,
    /// Where the "new" line goes: the last message read before opening.
    pub mark: Id,
    /// The "new" line has been on screen, so nothing has to point at it.
    pub told: bool,
    pub used: u64,
    /// Set while something may be missing: the newest message when that began.
    pub old: Option<Id>,
}

impl Log {
    /// Drops the answer that is on its way.
    pub fn halt(&mut self) {
        (self.loading, self.want, self.error, self.missed) = (false, None, None, 0);
    }
}

/// The member list of the open channel, as far as it has been scrolled.
pub struct People {
    pub guild: Id,
    pub chan: Id,
    /// A thread sends all of its members at once.
    thread: bool,
    pub rows: HashMap<usize, MemberRow>,
    pub total: usize,
    pub scroll: f32,
    /// The first rows of the blocks of 100 the server keeps up to date.
    asked: Vec<usize>,
    /// Everyone in a thread, which the server doesn't sort into groups.
    all: Vec<(Id, Mark, String)>,
}

#[derive(Default)]
pub struct Search {
    pub order: crate::find::Sort,
    pub q: String,
    /// Whether typing goes here instead of to the composer.
    pub focus: bool,
    pub busy: bool,
    /// What the shown results answer.
    pub done: Option<String>,
    /// All that was asked for, and whether the results shown are from an earlier time.
    pub key: String,
    pub again: bool,
    pub hits: Vec<Message>,
    pub total: u32,
    pub before: Option<String>,
    pub pin_request: Option<Instant>,
    pub page: u32,
    /// Another page was asked for, which is read from its top.
    pub turned: bool,
    pub error: Option<String>,
    pub scroll: f32,
    pub history: Option<Box<crate::recent::History>>,
    /// What could stand for the last word, and which line is chosen.
    pub offers: Vec<crate::find::Offer>,
    pub pick: Option<usize>,
}

/// The lists of messages on show: what was searched for, and the pins, even below something.
fn lists<'a>(
    search: &'a mut Option<Search>,
    popup: &'a mut Option<Popup>,
    under: &'a mut Option<Box<Popup>>,
) -> impl Iterator<Item = (&'a mut Search, bool)> {
    let pins = popup.as_mut().into_iter().chain(under.as_deref_mut()).filter_map(|p| match p {
        Popup::Pins(s) => Some((s, true)),
        _ => None,
    });
    search.as_mut().map(|s| (s, false)).into_iter().chain(pins)
}

/// A place in the text of a message.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Spot {
    pub msg: Id,
    pub part: usize,
    pub cur: cosmic_text::Cursor,
}
impl Spot {
    pub fn key(&self) -> (Id, usize, usize, usize) {
        (self.msg, self.part, self.cur.line, self.cur.index)
    }
}

#[derive(Default)]
pub struct Data {
    pub me: User,
    pub guilds: Vec<Guild>,
    pub channels: HashMap<Id, Channel>,
    pub users: HashMap<Id, User>,
    /// The largest file this account may send here, or 0 while not known.
    pub max_file: u64,
    pub picture_limit: Option<usize>,
    pub max_message: u64,
    pub max_group: usize,
    pub dms_disabled: bool,
    /// Whether emoji work outside the server they belong to.
    pub global_emoji: bool,
    pub reads: HashMap<Id, (Id, u32)>,
    pub gset: HashMap<Id, GuildSettings>,
    /// Hide private nicknames and activity in labels built without the view.
    pub streamer: bool,
    /// Friends, open requests and blocked people.
    pub friends: HashMap<Id, Relationship>,
    pub pinned_dms: HashMap<Id, usize>,
    /// Which of them are here.
    pub here: HashMap<Id, Presence>,
    /// Whom looking up by ID didn't find.
    pub nobody: HashSet<Id>,
    /// Everyone in voice, by connection.
    pub voices: HashMap<String, VoiceState>,
    /// The stages where something is going on, by channel.
    pub stages: HashMap<Id, crate::stage::Stage>,
    pub audience: Option<Box<crate::audience::List>>,
    pub prefs: Prefs,
    pub recent_emoji: Vec<String>,
    pub accepted: Vec<crate::age::Gate>,
    pub prefs_raw: String,
    pub set: Settings,
    /// Private notes about people.
    pub notes: HashMap<Id, String>,
    /// Where links into the instance can point.
    pub hosts: Vec<String>,
}

impl Data {
    pub fn guild(&self, id: Id) -> Option<&Guild> {
        self.guilds.iter().find(|g| g.id == id)
    }

    pub fn user_name(&self, u: Id, guild: Id) -> String {
        if let Some(m) = self.guild(guild).and_then(|g| g.members.get(&u)).filter(|m| !m.nick.is_empty()) {
            return m.nick.clone();
        }
        if let Some(n) = self.friend_nick(u).filter(|_| guild == 0) {
            return n.into();
        }
        self.users.get(&u).map_or_else(|| "unknown user".into(), |u| u.display().to_string())
    }

    pub fn chan_name(&self, id: Id) -> String {
        let Some(c) = self.channels.get(&id) else { return "unknown channel".into() };
        if c.kind == 999 {
            return "Personal notes".into();
        }
        if c.kind == 1 {
            if let Some(u) = c.recipients.first() {
                return self.direct_name(self.users.get(&u.id).unwrap_or(u)).into();
            }
        }
        if !c.name.is_empty() {
            return c.name.clone();
        }
        let v: Vec<_> = c.recipients.iter().map(|u| self.direct_name(self.users.get(&u.id).unwrap_or(u))).collect();
        if v.is_empty() {
            "Empty group".into()
        } else {
            v.join(", ")
        }
    }

    /// Text and colour for a mention.
    pub fn mention(&self, s: &Span, guild: Id) -> (String, Option<u32>) {
        match s {
            // Who it is comes in a moment.
            Span::User(u) if !self.users.contains_key(u) && !self.nobody.contains(u) => ("@…".into(), None),
            Span::User(u) => (format!("@{}", self.user_name(*u, guild)), None),
            Span::Channel(c) => (format!("#{}", self.chan_name(*c)), None),
            Span::Role(r) => match self.guild(guild).and_then(|g| g.roles.get(r)) {
                Some(r) => (format!("@{}", r.name), (r.color != 0).then_some(0xff00_0000 | r.color)),
                None => ("@unknown role".into(), None),
            },
            Span::Link(u) => (self.link_label(u).unwrap_or_default(), None),
            _ => (String::new(), None),
        }
    }

    fn over(&self, c: &Channel) -> Option<&Override> {
        self.gset.get(&c.guild_id)?.channel_overrides.get(&c.id.to_string())
    }

    pub fn muted(&self, id: Id) -> bool {
        let Some(c) = self.channels.get(&id) else { return false };
        if c.is_thread() {
            return c.member.is_some_and(|m| m.muted) || self.muted(c.parent_id);
        }
        let quiet = |c: &Channel| self.over(c).is_some_and(|o| o.muted && !o.mute_config.over());
        let guild = c.guild_id != 0 && self.gset.get(&c.guild_id).is_some_and(|g| g.muted && !g.mute_config.over());
        guild || self.channels.get(&c.parent_id).is_some_and(quiet) || quiet(c)
    }

    /// Whether a channel itself is muted. In a muted server or category the
    /// others still show what is new in them, they just don't call for it.
    pub fn hushed(&self, id: Id) -> bool {
        let Some(c) = self.channels.get(&id) else { return false };
        if c.is_thread() {
            return c.member.is_some_and(|m| m.muted) || self.hushed(c.parent_id);
        }
        self.over(c).is_some_and(|o| o.muted && !o.mute_config.over())
    }

    /// Whether the name of a channel lights up in the sidebar.
    pub fn lit(&self, id: Id) -> bool {
        self.unread(id) && !self.hushed(id) && self.badge_allows(id, self.mentions(id))
    }

    pub fn unread(&self, id: Id) -> bool {
        // Threads only matter to those who follow them.
        self.fresh(id) && !self.channels.get(&id).is_some_and(|c| c.is_thread() && c.member.is_none())
    }

    /// Whether something in a channel has not been read here.
    pub fn fresh(&self, id: Id) -> bool {
        let Some(c) = self.channels.get(&id) else { return false };
        (c.has_text() || c.is_forum()) && c.last_message_id > self.read_to(id)
    }

    /// The last message read in a channel. One never opened counts as read up
    /// to when this account could first see it.
    pub fn read_to(&self, id: Id) -> Id {
        if let Some(r) = self.reads.get(&id).filter(|r| r.0 != 0) {
            return r.0;
        }
        match self.channels.get(&id) {
            Some(c) if c.is_thread() => 0,
            Some(c) if c.guild_id != 0 => self.guild(c.guild_id).map_or(Id::MAX, |g| g.joined.max(id)),
            _ => id,
        }
    }

    pub fn mentions(&self, id: Id) -> u32 {
        self.reads.get(&id).map_or(0, |r| r.1)
    }

    /// Whether a message names this account, one of its roles, or everyone.
    pub fn calls_me(&self, m: &Message) -> bool {
        // Messages of the history don't say which server they are from.
        let guild = self.channels.get(&m.channel_id).map_or(m.guild_id, |c| c.guild_id);
        let mine = self.guild(guild).and_then(|g| g.members.get(&self.me.id));
        m.mentions.iter().any(|u| u.id == self.me.id)
            || m.mention_everyone
            || m.mention_here
            || mine.is_some_and(|me| m.mention_roles.iter().any(|r| me.roles.contains(r)))
    }

    pub(crate) fn pings_me(&self, m: &Message) -> bool {
        let s = self.gset.get(&m.guild_id);
        if m.mentions.iter().any(|u| u.id == self.me.id) {
            return true;
        }
        if (m.mention_everyone || m.mention_here) && !s.is_some_and(|s| s.suppress_everyone) {
            return true;
        }
        if m.mention_roles.is_empty() || s.is_some_and(|s| s.suppress_roles) {
            return false;
        }
        let mine = self.guild(m.guild_id).and_then(|g| g.members.get(&self.me.id));
        mine.is_some_and(|me| m.mention_roles.iter().any(|x| me.roles.contains(x)))
    }

    /// Counts a new message as read if it is one's own, and otherwise as one that waits if
    /// it `pings`. Gives how many of those there are now.
    pub(crate) fn tally(&mut self, id: Id, chan: Id, mine: bool, pings: bool) -> u32 {
        let read = self.reads.entry(chan).or_insert((0, 0));
        if mine {
            if id > read.0 {
                *read = (id, 0);
            }
        } else if id > read.0 && pings {
            read.1 += 1;
        }
        read.1
    }

    /// Whether a new message is worth a notification, going by the account's own settings.
    pub(crate) fn calls_for(&self, m: &Message, c: &Channel, ping: bool) -> bool {
        // Besides followed threads, new posts of a forum are worth telling.
        let near = !c.is_thread() || c.member.is_some() || m.id == c.id || ping;
        let loud = c.is_dm()
            || near
                && match self.level(c) {
                    0 => true,
                    1 => ping,
                    _ => false,
                };
        loud && self.set.status != "dnd"
            && m.author.id != self.me.id
            && !self.blocked(m.author.id)
            && !self.muted(c.id)
            && m.flags & (1 << 12) == 0
            && self.gate(c.id).is_none()
    }

    /// 0 all messages, 1 only mentions, 2 nothing.
    pub(crate) fn level(&self, c: &Channel) -> i32 {
        if c.is_thread() {
            return match (c.member.map_or(0, |m| m.flags), self.channels.get(&c.parent_id)) {
                (f, _) if f & 2 != 0 => 0,
                (f, _) if f & 4 != 0 => 1,
                (f, _) if f & 8 != 0 => 2,
                (_, Some(p)) => self.level(p),
                _ => 1,
            };
        }
        let pick = |v: Option<i32>| v.filter(|l| (0..=2).contains(l));
        let parent = self.channels.get(&c.parent_id).and_then(|p| self.over(p));
        pick(self.over(c).and_then(|o| o.message_notifications))
            .or_else(|| pick(parent.and_then(|o| o.message_notifications)))
            .unwrap_or_else(|| self.server_level(c.guild_id))
    }
}

#[derive(Default)]
pub struct Config {
    pub display: crate::view::display::Display,
    pub theme: String,
    pub follow_system: bool,
    /// Light, then dark.
    pub themes: [String; 2],
    pub instance: String,
    pub allow_http: bool,
    pub(crate) settings_unreadable: bool,
    pub follow_zone: String,
    pub last: Id,
    /// The channel last open in each server.
    pub been: HashMap<Id, Id>,
    pub collapsed: HashSet<Id>,
    /// Percentages, in the order of `SIZES`.
    pub sizes: [i32; 4],
    pub people: bool,
    /// Whether servers that this account moderates show the mod view.
    pub mod_view: bool,
    /// Whose actions it leaves out, by server.
    pub mod_hidden: HashMap<Id, Vec<Id>>,
    pub animate: bool,
    pub auto_update: bool,
    /// The language messages are translated into, such as "en".
    pub translate_to: String,
    /// Channels translated as messages come on screen, until turned off.
    pub translate_channels: HashSet<Id>,
    pub(crate) translate_revision: i64,
    pub notify: bool,
    pub app_badge: bool,
    /// Whether the accounts that aren't in use stay connected.
    pub background: bool,
    /// Whether several accounts have tabs at the top.
    pub account_tabs: bool,
    pub tray: bool,
    pub close_to_tray: bool,
    #[cfg(target_os = "linux")]
    pub flatpak_background: bool,
    pub autostart: bool,
    pub start_hidden: bool,
    /// Whether notifications show the message itself.
    pub preview: bool,
    /// The microphone and speakers for calls. Empty for the system's own choice.
    pub mic: String,
    pub out: String,
    /// Whether noise is taken out of the microphone, and how much of it, in percent.
    pub clean: bool,
    pub strength: i32,
    pub echo: bool,
    /// Whether buttons have icons instead of words.
    pub icons: bool,
    pub quick_reactions: bool,
    pub faces: Faces,
    pub reduce: crate::motion::Reduce,
    /// How loud the own voice is sent, in percent.
    pub gain: i32,
    pub output: i32,
    pub lift: bool,
    pub quality: crate::voice::Quality,
    /// Whether a key has to be held to be heard, and which.
    pub push: bool,
    /// How the microphone and the speakers were left.
    pub muted: bool,
    pub deaf: bool,
    pub talk_key: String,
    /// Sounds about calls and about messages, and how loud both are, in percent.
    pub call_sounds: bool,
    /// Whether they are those of the official app.
    pub fluxer_sounds: bool,
    pub message_sounds: bool,
    pub movie_volume: i32,
    pub video_place: crate::film::Placement,
    pub overview: crate::watch::Overview,
    pub sound_volume: i32,
    /// How loud people are, in percent, where that isn't 100.
    pub volumes: HashMap<Id, i32>,
    pub local_mutes: HashSet<Id>,
    /// The kinds of mention the inbox leaves out, as bits.
    pub inbox_off: u8,
    /// The tab of the inbox that was open last.
    pub inbox_tab: crate::inbox::Tab,
    /// Whether the button at the bottom left and the one at the top right are there.
    pub inbox_buttons: [bool; 2],
    /// Reactions given here, and when. Fluxer only counts those of its own app.
    pub reacted: Vec<(String, i64)>,
    /// Strips above a channel that were closed.
    pub shut: HashSet<String>,
    /// The reasons a moderator gave last.
    pub reasons: Vec<String>,
    /// What everyone may and may not do in channels that were closed for writing here,
    /// from before that.
    pub closed: HashMap<Id, (u64, u64)>,
    /// Server folders that are open, by ID.
    pub folders: HashSet<i64>,
    /// How wide the channel list and the member list are.
    pub lists: [i32; 2],
    pub resized: [bool; 2],
    /// How wide the mod view is.
    pub mod_width: i32,
    pub layout: crate::view::Layout,
    pub keys: crate::keys::Keys,
    pub tabs: Option<Box<crate::tabs::Tabs>>,
    pub tab_bar: bool,
    /// Hides personal details and invite links, and keeps quiet.
    pub streamer: bool,
    /// Whether there is a button to report a problem, and the last minutes are remembered for it.
    pub trouble: bool,
    pub accounts: crate::accounts::Accounts,
}

impl Config {
    pub fn background_allowed(&self) -> bool {
        #[cfg(target_os = "linux")]
        if crate::os::flatpak() {
            return self.flatpak_background;
        }
        true
    }

    pub fn closes_to_tray(&self) -> bool {
        self.close_to_tray && self.background_allowed()
    }

    pub fn size(&self, s: Sz) -> f32 {
        self.sizes[s as usize] as f32 / 100.0
    }

    pub(crate) fn from_table(t: toml::Table) -> Config {
        let s = |k: &str| t.get(k).and_then(|v| v.as_str()).map(str::to_string);
        let ids = t.get("collapsed").and_then(|v| v.as_array());
        let been = t.get("been").and_then(|v| v.as_table()).into_iter().flatten();
        let hidden = t.get("mod_hidden").and_then(|v| v.as_table()).into_iter().flatten();
        let people = |v: &toml::Value| -> Vec<Id> {
            v.as_array().into_iter().flatten().filter_map(|u| u.as_str()?.parse().ok()).collect()
        };
        let sizes = t.get("sizes").and_then(|v| v.as_table());
        let size = |k: &str| {
            let v = sizes.and_then(|t| t.get(k)).and_then(|v| v.as_integer()).unwrap_or(100);
            (v.clamp(50, 300) as i32 + 5) / 10 * 10
        };
        let on = |k: &str| t.get(k).and_then(|v| v.as_bool()).unwrap_or(true);
        let loud = |k: &str| t.get(k).and_then(|v| v.as_integer()).unwrap_or(100).clamp(0, 200) as i32;
        let raw = s("instance").unwrap_or_else(|| crate::instance::HOME.into());
        let instance = crate::instance::origin(&raw).unwrap_or(raw);
        use crate::view::Layout;
        let layout = if s("layout").as_deref() == Some("fluxer") { Layout::Fluxer } else { Layout::Nyxr };
        let defaults = layout.metrics().lists;
        let lists = [0, 1].map(|i| {
            let v = t.get("lists").and_then(|v| v.get(i)).and_then(|v| v.as_integer());
            v.map_or(defaults[i], |v| v.clamp(150, 440) as i32)
        });
        let display = crate::view::display::Display::load(&t);
        let number = |key| t.get(key).and_then(|v| v.as_integer());
        let translate_revision = number("translate_revision").unwrap_or(i64::from(!display.translate));
        let consent = number("translate_consent").unwrap_or(0);
        Config {
            settings_unreadable: false,
            allow_http: s("allow_http").as_ref() == Some(&instance),
            follow_zone: s("follow_zone").unwrap_or_default(),
            sizes: SIZES.map(|s| size(s.1)),
            people: on("people"),
            mod_view: t.get("mod_view").and_then(|v| v.as_bool()).unwrap_or(false),
            mod_hidden: hidden.filter_map(|(g, v)| Some((g.parse().ok()?, people(v)))).collect(),
            animate: on("animate"),
            auto_update: on("auto_update"),
            translate_to: crate::translate::target(&t),
            translate_channels: if display.translate && consent == translate_revision {
                crate::translate::channels(&t)
            } else {
                HashSet::new()
            },
            translate_revision,
            display,
            notify: on("notify"),
            app_badge: on("app_badge"),
            background: on("background_accounts"),
            account_tabs: on("account_tabs"),
            tray: t.get("tray").and_then(|v| v.as_bool()).unwrap_or(!cfg!(target_os = "android")),
            close_to_tray: t.get("close_to_tray").and_then(|v| v.as_bool()).unwrap_or(false),
            #[cfg(target_os = "linux")]
            flatpak_background: t.get("flatpak_background").and_then(|v| v.as_bool()).unwrap_or(false),
            autostart: t.get("autostart").and_then(|v| v.as_bool()).unwrap_or(false),
            start_hidden: t.get("start_hidden").and_then(|v| v.as_bool()).unwrap_or(false),
            preview: on("notify_text"),
            mic: s("microphone").unwrap_or_default(),
            out: s("speakers").unwrap_or_default(),
            clean: t.get("noise_removal").and_then(|v| v.as_bool()).unwrap_or(!crate::os::SYSTEM_ECHO),
            strength: loud("noise_strength").min(100),
            echo: on("echo_removal"),
            icons: on("icons"),
            quick_reactions: on("quick_reactions"),
            faces: match t.get("faces").and_then(|v| v.as_str()) {
                Some("round") => Faces::Round,
                Some("square") => Faces::Square,
                _ => Faces::Theme,
            },
            reduce: crate::motion::Reduce::load(&t),
            gain: loud("microphone_volume"),
            quality: crate::calls::quality::load(&t),
            output: loud("call_volume"),
            lift: t.get("lift_quiet_voices").and_then(|v| v.as_bool()).unwrap_or(false),
            push: t.get("push_to_talk").and_then(|v| v.as_bool()).unwrap_or(false),
            muted: t.get("muted").and_then(|v| v.as_bool()).unwrap_or(false),
            deaf: t.get("deafened").and_then(|v| v.as_bool()).unwrap_or(false),
            talk_key: s("talk_key").unwrap_or_else(|| "ControlRight".into()),
            call_sounds: on("call_sounds"),
            fluxer_sounds: t.get("fluxer_sounds").and_then(|v| v.as_bool()).unwrap_or(false),
            message_sounds: on("message_sounds"),
            movie_volume: loud("video_volume").min(100),
            video_place: crate::film::Placement::load(&t),
            overview: crate::watch::Overview::load(&t),
            sound_volume: loud("sound_volume"),
            local_mutes: (t.get("local_mutes").and_then(|v| v.as_array()).into_iter().flatten())
                .filter_map(|v| v.as_str()?.parse().ok())
                .collect(),
            volumes: (t.get("volumes").and_then(|v| v.as_table()).into_iter().flatten())
                .filter_map(|(u, v)| Some((u.parse().ok()?, v.as_integer()?.clamp(0, 200) as i32)))
                .collect(),
            inbox_tab: crate::inbox::Tab::named(&s("inbox_tab").unwrap_or_default()),
            inbox_buttons: ["hide_inbox_left", "hide_inbox_right"]
                .map(|k| t.get(k).and_then(|v| v.as_bool()) != Some(true)),
            shut: (t.get("strips_closed").and_then(|v| v.as_array()).into_iter().flatten())
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect(),
            reacted: (t.get("reacted").and_then(|v| v.as_array()).into_iter().flatten())
                .filter_map(|v| Some((v.get(0)?.as_str()?.to_owned(), v.get(1)?.as_integer()?)))
                .collect(),
            inbox_off: t.get("inbox_off").and_then(|v| v.as_integer()).unwrap_or(0) as u8,
            folders: (t.get("folders").and_then(|v| v.as_array()).into_iter().flatten())
                .filter_map(|v| v.as_integer())
                .collect(),
            layout,
            lists,
            mod_width: t.get("mod_width").and_then(|v| v.as_integer()).map_or(crate::modview::WIDE, |v| {
                v.clamp(crate::modview::WIDTHS.0.into(), crate::modview::WIDTHS.1.into()) as i32
            }),
            resized: [0, 1].map(|i| {
                t.get("resized").and_then(|v| v.get(i)).and_then(|v| v.as_bool()).unwrap_or(lists[i] != defaults[i])
            }),
            reasons: (t.get("reasons").and_then(|v| v.as_array()).into_iter().flatten())
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect(),
            keys: crate::keys::Keys::load(t.get("keys").and_then(|v| v.as_table())),
            closed: (t.get("closed").and_then(|v| v.as_table()).into_iter().flatten())
                .filter_map(|(c, v)| {
                    let bits = |i: usize| v.get(i)?.as_str()?.parse().ok();
                    Some((c.parse().ok()?, (bits(0)?, bits(1)?)))
                })
                .collect(),
            trouble: t.get("trouble_button").and_then(|v| v.as_bool()).unwrap_or(false),
            accounts: Default::default(),
            tabs: crate::tabs::Tabs::load(&t),
            tab_bar: t.get("tab_bar").and_then(|v| v.as_bool()).unwrap_or_default(),
            streamer: t.get("streamer").and_then(|v| v.as_bool()).unwrap_or(false),
            follow_system: t.get("follow_system").and_then(|v| v.as_bool()).unwrap_or(false),
            themes: [
                s("theme_light").unwrap_or_else(|| "page".into()),
                s("theme_dark").unwrap_or_else(|| "wired".into()),
            ],
            theme: s("theme").unwrap_or_else(|| "wired".into()),
            instance,
            last: s("last_channel").and_then(|s| s.parse().ok()).unwrap_or(0),
            been: been.filter_map(|(g, c)| Some((g.parse().ok()?, c.as_str()?.parse().ok()?))).collect(),
            collapsed: ids.into_iter().flatten().filter_map(|v| v.as_str()?.parse().ok()).collect(),
        }
    }

    pub(crate) fn table(&self) -> toml::Table {
        let mut t = toml::Table::new();
        self.display.save(&mut t);
        if !self.follow_zone.is_empty() {
            t.insert("follow_zone".into(), self.follow_zone.clone().into());
        }
        t.insert("theme".into(), self.theme.clone().into());
        t.insert("follow_system".into(), self.follow_system.into());
        t.insert("theme_light".into(), self.themes[0].clone().into());
        t.insert("theme_dark".into(), self.themes[1].clone().into());
        t.insert("instance".into(), self.instance.clone().into());
        if self.allow_http {
            t.insert("allow_http".into(), self.instance.clone().into());
        }
        t.insert("last_channel".into(), self.last.to_string().into());
        let mut c: Vec<String> = self.collapsed.iter().map(|i| i.to_string()).collect();
        c.sort();
        t.insert("collapsed".into(), c.into());
        let sizes: toml::Table = SIZES.iter().zip(self.sizes).map(|(s, n)| (s.1.into(), (n as i64).into())).collect();
        t.insert("sizes".into(), sizes.into());
        let been: toml::Table = self.been.iter().map(|(g, c)| (g.to_string(), c.to_string().into())).collect();
        t.insert("been".into(), been.into());
        let volumes: toml::Table = self.volumes.iter().map(|(u, v)| (u.to_string(), i64::from(*v).into())).collect();
        t.insert("volumes".into(), volumes.into());
        let mut muted: Vec<_> = self.local_mutes.iter().map(Id::to_string).collect();
        muted.sort();
        t.insert("local_mutes".into(), muted.into());
        t.insert("keys".into(), self.keys.save().into());
        if let Some(tabs) = &self.tabs {
            tabs.save(&mut t);
        }
        if self.tab_bar {
            t.insert("tab_bar".into(), true.into());
        }
        for (k, v) in [("microphone", &self.mic), ("speakers", &self.out)] {
            t.insert(k.into(), v.clone().into());
        }
        t.insert("inbox_off".into(), i64::from(self.inbox_off).into());
        t.insert("inbox_tab".into(), self.inbox_tab.name().into());
        for (k, on) in ["hide_inbox_left", "hide_inbox_right"].into_iter().zip(self.inbox_buttons) {
            t.insert(k.into(), (!on).into());
        }
        let reacted = self.reacted.iter().map(|(k, at)| toml::Value::Array(vec![k.clone().into(), (*at).into()]));
        t.insert("reacted".into(), reacted.collect::<Vec<_>>().into());
        t.insert("strips_closed".into(), self.shut.iter().cloned().collect::<Vec<_>>().into());
        t.insert("folders".into(), self.folders.iter().copied().collect::<Vec<i64>>().into());
        if self.layout == crate::view::Layout::Fluxer {
            t.insert("layout".into(), "fluxer".into());
        }
        t.insert("resized".into(), self.resized.to_vec().into());
        t.insert("mod_width".into(), self.mod_width.into());
        t.insert("lists".into(), self.lists.iter().map(|w| i64::from(*w)).collect::<Vec<i64>>().into());
        t.insert("reasons".into(), self.reasons.clone().into());
        t.insert("mod_view".into(), self.mod_view.into());
        let hidden = self.mod_hidden.iter().map(|(g, v)| {
            let ids: Vec<String> = v.iter().map(|u| u.to_string()).collect();
            (g.to_string(), ids.into())
        });
        t.insert("mod_hidden".into(), hidden.collect::<toml::Table>().into());
        t.insert("noise_removal".into(), self.clean.into());
        t.insert("noise_strength".into(), i64::from(self.strength).into());
        t.insert("streamer".into(), self.streamer.into());
        t.insert("trouble_button".into(), self.trouble.into());
        let closed = self.closed.iter().map(|(c, b)| (c.to_string(), vec![b.0.to_string(), b.1.to_string()].into()));
        t.insert("closed".into(), closed.collect::<toml::Table>().into());
        t.insert("app_badge".into(), self.app_badge.into());
        t.insert("background_accounts".into(), self.background.into());
        t.insert("account_tabs".into(), self.account_tabs.into());
        t.insert("tray".into(), self.tray.into());
        t.insert("close_to_tray".into(), self.close_to_tray.into());
        #[cfg(target_os = "linux")]
        if crate::os::flatpak() {
            t.insert("flatpak_background".into(), self.flatpak_background.into());
        }
        t.insert("autostart".into(), self.autostart.into());
        t.insert("start_hidden".into(), self.start_hidden.into());
        t.insert("echo_removal".into(), self.echo.into());
        t.insert("icons".into(), self.icons.into());
        t.insert("quick_reactions".into(), self.quick_reactions.into());
        match self.faces {
            Faces::Theme => {}
            Faces::Round => drop(t.insert("faces".into(), "round".into())),
            Faces::Square => drop(t.insert("faces".into(), "square".into())),
        }
        t.insert("reduce_motion".into(), self.reduce.name().into());
        t.insert("auto_update".into(), self.auto_update.into());
        t.insert("translate_to".into(), self.translate_to.clone().into());
        crate::translate::save_channels(&self.translate_channels, &mut t);
        t.insert("translate_consent".into(), self.translate_revision.into());
        t.insert("translate_revision".into(), self.translate_revision.into());
        t.insert("microphone_volume".into(), i64::from(self.gain).into());
        t.insert("share_height".into(), i64::from(self.quality.height).into());
        t.insert("share_fps".into(), i64::from(self.quality.fps).into());
        t.insert("call_volume".into(), i64::from(self.output).into());
        t.insert("lift_quiet_voices".into(), self.lift.into());
        t.insert("push_to_talk".into(), self.push.into());
        t.insert("muted".into(), self.muted.into());
        t.insert("deafened".into(), self.deaf.into());
        t.insert("talk_key".into(), self.talk_key.clone().into());
        t.insert("call_sounds".into(), self.call_sounds.into());
        t.insert("fluxer_sounds".into(), self.fluxer_sounds.into());
        t.insert("message_sounds".into(), self.message_sounds.into());
        t.insert("video_volume".into(), i64::from(self.movie_volume).into());
        self.video_place.save(&mut t);
        self.overview.save(&mut t);
        t.insert("sound_volume".into(), i64::from(self.sound_volume).into());
        let on = [("people", self.people), ("animate", self.animate), ("notify", self.notify)];
        t.extend(on.into_iter().chain([("notify_text", self.preview)]).map(|(k, v)| (k.into(), v.into())));
        t
    }
}

/// One of the few notifications that may wait for a click.
struct Waits;
static WAITING: AtomicU32 = AtomicU32::new(0);

impl Waits {
    fn new() -> Option<Waits> {
        let w = Waits;
        (WAITING.fetch_add(1, Relaxed) < 8).then_some(w)
    }
}

impl Drop for Waits {
    fn drop(&mut self) {
        WAITING.fetch_sub(1, Relaxed);
    }
}

#[derive(Clone, PartialEq)]
pub enum Screen {
    Leaving,
    Server { address: String, error: Option<String>, warn: bool, busy: bool },
    Login { code: Option<(String, String)>, error: Option<String>, busy: bool },
    Connecting,
    Incompatible,
    Main,
}

#[derive(Default)]
pub struct Complete {
    /// Byte offset of the trigger character in the cursor's line.
    pub start: usize,
    pub items: Vec<Item>,
    pub stickers: bool,
    /// People come first here, then everyone, here and roles.
    pub mentions: bool,
    pub sel: usize,
    /// How far a long list is scrolled, for which line that was, and where the list is.
    pub scroll: f32,
    pub seen: Option<usize>,
    pub area: Rect,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum K {
    Char,
    Enter,
    Esc,
    Back,
    Del,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PgUp,
    PgDn,
    Tab,
}

pub struct KeyIn {
    pub k: K,
    pub text: String,
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

struct Visit {
    chan: Id,
    /// Top visible message and its offset from the top of the conversation.
    reading: Option<(Id, i32)>,
}

pub struct App {
    pub net: Net,
    pub polls: crate::polls::Polls,
    pub d: Data,
    pub fonts: Fonts,
    pub theme: Rc<Theme>,
    pub cfg: Config,
    #[cfg(target_os = "linux")]
    pub(crate) background_request: Option<(crate::me::Flip, bool)>,
    pub updates: crate::updates::Updates,
    pub translations: crate::translate::Translations,
    pub sendtr: crate::sendtr::SendTr,
    pub imgs: Store,
    pub screen: Screen,
    pub place: Place,
    pub chan: Id,
    pub logs: HashMap<Id, Log>,
    pub popup: Option<Popup>,
    /// The window that a menu or question lies over.
    pub under: Option<Box<Popup>>,
    /// A report that asks what went wrong once nothing else is open.
    pub bug: Option<Box<crate::trouble::Form>>,
    /// Invites looked up this run, by code.
    pub invites: HashMap<String, crate::join::Info>,
    pub gifts: HashMap<String, crate::gift::State>,
    /// The server and channel to open once they are there; server 0 is a group.
    pub arriving: Option<(Id, Id)>,
    /// Which picker may still open a crop.
    pub crop_pending: Option<(u64, crate::crop::Target)>,
    /// The profile being edited. It outlives its window, so nothing typed is lost.
    pub edits: Option<me::Form>,
    /// The command whose new keys are being waited for.
    pub binding: Option<crate::keys::Cmd>,
    /// Where the account is signed in, as last asked.
    pub devices: Option<Result<Vec<crate::devices::Device>, String>>,
    pub confirmed: Option<crate::net::verify::Pass>,
    pub zone_pending: Option<Instant>,
    pub grants: Option<Result<Vec<me::apps::Grant>, String>>,
    pub profile_badges: Option<Result<me::badges::List, String>>,
    pub connections: Option<Result<Vec<me::connections::Link>, String>>,
    pub people: Option<People>,
    pub search: Option<Search>,
    /// The cursor in the one-line field that takes keys.
    pub line: crate::line::Line,
    /// What the mod view shows, while it is open.
    pub modview: Option<crate::modview::ModView>,
    /// Whether keys go to it. Unlike the keyboard focus, moving the pointer doesn't end that.
    pub mod_keyed: bool,
    /// The open forum, kept while one of its posts is open.
    pub forum: Option<Forum>,
    /// Those that were open before it, the latest last.
    pub forums: Vec<Forum>,
    pub posting: HashMap<Id, threads::Sending>,
    pub file_text: crate::snippet::Files,
    /// Explanations broken into lines.
    pub(crate) wraps: crate::admin::kit::Wraps,
    /// Selected message text, from where the drag began to where it is.
    pub sel: Option<(Spot, Spot)>,
    /// The text on screen, for finding what the pointer is on.
    pub texts: Vec<(Rect, Id, usize)>,
    /// The message just jumped to, marked for a moment.
    pub flash: Option<(Id, Instant)>,
    pub(crate) press: Option<(i32, i32)>,
    dragged: bool,
    /// Whose volume is being dragged, and the line it moves along.
    pub slide: Option<(Id, Rect)>,
    /// The part of the colour picker being dragged.
    pub grip: Option<maker::Grip>,
    /// The window shows a theme that isn't saved yet.
    pub trying: bool,
    pub gallery: Option<Box<maker::Gallery>>,
    pub first_look: Option<Box<maker::FirstLook>>,
    pub(crate) login: crate::view::Login,
    pub before_theme: Option<Box<maker::Before>>,
    pub system_dark: Option<bool>,
    /// The last click on a message: when, where, and which in a row.
    pub clicked: Option<(Instant, (i32, i32), u8)>,
    /// When a selection held at the edge scrolls on.
    pub pull_at: Option<Instant>,
    pub ed: Editor<'static>,
    pub ed_text: String,
    pub ed_count: Option<u64>,
    pub history: crate::compose::History,
    pub drafts: HashMap<Id, Draft>,
    pub drafts_read: bool,
    /// What the drafts file holds, so that it is only written when that changes.
    pub drafts_written: String,
    /// The new message put aside while an old one is edited.
    pub aside: Option<Aside>,
    /// Until when slow mode keeps us from writing in a channel.
    pub cool: HashMap<Id, Instant>,
    /// The time left as it is on screen, and where.
    pub slow_shown: String,
    pub slow_at: Rect,
    /// The mentions and emoji in the composer.
    pub picked: Vec<crate::compose::Chip>,
    /// What was typed for someone who isn't known yet.
    pub awaited: Vec<String>,
    /// Names that were turned back into text and stay so.
    pub spurned: Vec<String>,
    /// The next edit leaves everything as it was typed.
    pub plainly: bool,
    pub comp: Option<Complete>,
    awaiting_names: bool,
    pub reply: Option<crate::reply::Reply>,
    pub editing: Option<Id>,
    pub files: Vec<crate::attach::Waiting>,
    /// Something that can be attached is being dragged over the window.
    pub dragging: bool,
    /// Where saved files go without asking. Only scripts set it.
    pub save_to: Option<std::path::PathBuf>,
    /// The waiting picture that is open large.
    pub large: Option<crate::canvas::Img>,
    pub pending: Vec<Pending>,
    pub voice: crate::calls::Voices,
    pub film: Option<Box<crate::film::Film>>,
    pub player: Option<Box<crate::audio::Player>>,
    pub listening: crate::audio::Listening,
    pub recorder: Option<Box<crate::audio::Recorder>>,
    pub max_recording: u64,
    pub talk: crate::talk::Talk,
    pub watch: Option<crate::watch::Watch>,
    /// Where the screen floats, and what it covers.
    pub floats: Option<crate::watch::Float>,
    pub cover: Rect,
    pub haul: crate::haul::Haul,
    /// Room beside the cross of a settings window, until something is drawn there.
    pub strip: Rect,
    pub sounds: crate::sounds::Sounds,
    pub toast: Option<(String, Instant)>,
    /// How long it is shown, and what its button takes back.
    pub toast_for: Duration,
    pub undo: Vec<Req>,
    /// The messages that are selected, while they are.
    pub picks: Option<crate::judge::Picks>,
    /// Whether Shift is down.
    pub shift: bool,
    /// The account to go back to while another is added.
    pub back: Option<crate::accounts::Key>,
    /// Whether the server that is chosen is for another account, even if one is signed in there.
    pub adding: bool,
    /// The other accounts that are signed in here.
    pub beside: crate::beside::Beside,
    /// What was on show in accounts that were in use before.
    pub parked: crate::parked::Lot,
    pub band: crate::band::Band,
    pub touch: crate::touch::Touch,
    /// The notification that was clicked for another account, until that is there.
    pub bound: Option<crate::notify::Notice>,
    /// The account to change to as soon as nothing else is going on.
    pub next: Option<crate::accounts::Next>,
    pub offline: Option<String>,
    /// What is known about one's own account only.
    pub standing: crate::notices::Own,
    /// Strips that stay closed until the next start, and when one of them comes or goes.
    pub shut: HashSet<String>,
    pub notice_at: Option<Instant>,
    /// Keeps the computer from sleeping in calls.
    pub awake: crate::os::Keeper,
    pub typing: Vec<(Id, Id, Instant)>,
    /// The moving dots on screen, which one is lit, and when the next one is.
    pub dots: Vec<Rect>,
    pub dot: usize,
    dot_at: Instant,
    typed_at: Option<Instant>,
    ack_at: Option<Instant>,
    /// When to hand back memory that opening a channel left behind.
    tidy_at: Option<Instant>,
    /// When "today" turns into "yesterday".
    pub midnight: Option<Instant>,
    /// When a clock on the screen shows the next minute.
    pub minute: Option<Instant>,
    /// What Fluxer said about who is here, for profiles.
    pub told: crate::mark::Told,
    pub search_at: Option<Instant>,
    pub tip: Option<crate::tips::Tip>,
    pub glimpse: Option<crate::watch::Glimpse>,
    /// Where icons are, their drawings by size, and the one whose name shows.
    pub signs: Vec<(Rect, crate::icons::Caption)>,
    pub drawn: HashMap<(crate::icons::Sign, i32), Vec<u8>>,
    pub hint: Option<crate::icons::Hint>,
    pub motion: crate::motion::Motion,
    /// Pictures of people drawn now may move: they are pointed at, or on their profile.
    pub lively: bool,
    /// What a right click on a message opens that is drawn in a list of what was found.
    pub listed: Option<Act>,
    /// The buttons over a message: whose they are, how far the page was scrolled, and
    /// where. They stick out over the message above, which must not take the pointer.
    pub bar: Option<(Id, f32, Rect)>,
    /// A channel marked unread by hand, which stays so until it is opened again.
    kept: Id,
    /// When a timeout here ends and writing is possible again.
    pub hush: Option<Instant>,
    pub status_at: Option<Instant>,
    pub gifs: Vec<Gif>,
    pub favs: Vec<Favorite>,
    pub fav_next: Option<String>,
    pub stars: Kept,
    pub grid_busy: bool,
    /// Beginnings of names that suggestions were asked for.
    asked: HashSet<(Id, Id)>,
    /// The server whose people were last counted, and when.
    pub counted: Option<(Id, Instant)>,
    /// The server under the pointer, and when each was last counted for that.
    pub peek: Option<crate::view::server::Peek>,
    pub peeked: HashMap<Id, Instant>,
    /// What was found, looked at and linked to lately.
    pub shelf: crate::shelf::Shelf,
    pub ask: Asker,
    pub strangers: crate::named::Strangers,
    pub revealed: HashSet<Id>,
    pub size: (i32, i32),
    /// Pixels per design unit: the display's scale times the zoom setting.
    pub scale: f32,
    pub base: f32,
    /// Channels visited, and where in them we are, for back and forward.
    trail: Vec<Visit>,
    at: usize,
    pub mouse: (i32, i32),
    pub focused: bool,
    pub hits: Vec<Hit>,
    pub keyboard: Option<Box<crate::keyboard::Keyboard>>,
    /// Everything on screen that lights up under the pointer.
    pub glows: std::cell::RefCell<Vec<Rect>>,
    pub bars: crate::bars::Bars,
    /// Text files on screen, and how far each can scroll.
    pub panes: Vec<(Rect, Id, Id, (i32, i32))>,
    pub side_scroll: f32,
    pub reveal_channel: bool,
    pub group_scroll: f32,
    pub rail_scroll: f32,
    pub menu_scroll: f32,
    pub anims: Vec<(u64, Rect)>,
    pub dirty: Rect,
    /// Heights and layouts, kept by the view.
    pub lay: crate::view::Cache,
    pub area_msgs: Rect,
    pub area_side: Rect,
    /// The member list or search results.
    pub area_right: Rect,
    pub area_rail: Rect,
    #[cfg(any(windows, target_os = "macos", test))]
    pub ime: crate::os::ime::Composition,
    /// All the text being written, also what is scrolled out of the box.
    pub area_ed: Rect,
    /// The part of the message box that shows it.
    pub area_box: Rect,
    /// How far that is scrolled, and what the cursor was last seen in.
    pub ed_scroll: f32,
    pub ed_seen: (cosmic_text::Cursor, usize, i32, i32),
    /// The mouse is selecting text in the box.
    pub marking: bool,
    /// The buttons over selected text.
    pub format_at: Rect,
    theme_time: Option<std::time::SystemTime>,
    pub nonce: u64,
    pub quit: bool,
    pub headless: bool,
}

const PAGE: usize = 50;

impl People {
    /// What the list says about someone in it.
    pub fn mark(&self, u: Id) -> Option<Mark> {
        self.rows.values().find_map(|r| match r {
            MemberRow::Person(id, m, _) if *id == u => *m,
            _ => None,
        })
    }
}

impl App {
    pub fn new(net: Net, cfg: Config, scale: f32) -> App {
        net.want_live(cfg.mod_view);
        crate::trace::set(cfg.trouble);
        let (theme, err) = match theme::load(&cfg.theme) {
            Ok(t) => (t, None),
            Err(e) => (theme::load("dusk").expect("built-in theme"), Some(format!("Theme problem: {e}"))),
        };
        let mut fonts = Fonts::new();
        let zoom = cfg.size(Sz::Zoom);
        let ed = Editor::new(Buffer::new(&mut fonts.fs, Metrics::new(14.0, 20.0)));
        let voice = crate::calls::Voices::left(&cfg);
        let mut a = App {
            net,
            polls: Default::default(),
            d: Data::default(),
            fonts,
            theme: Rc::new(theme),
            updates: Default::default(),
            translations: Default::default(),
            sendtr: Default::default(),
            cfg,
            #[cfg(target_os = "linux")]
            background_request: None,
            imgs: Store::default(),
            screen: Screen::Connecting,
            place: Place::Dms,
            chan: 0,
            logs: HashMap::new(),
            popup: None,
            ed,
            ed_text: String::new(),
            ed_count: None,
            history: Default::default(),
            drafts: HashMap::new(),
            drafts_read: false,
            drafts_written: String::new(),
            aside: None,
            cool: HashMap::new(),
            slow_shown: String::new(),
            slow_at: Rect::default(),
            picked: Vec::new(),
            awaited: Vec::new(),
            spurned: Vec::new(),
            plainly: false,
            comp: None,
            awaiting_names: false,
            reply: None,
            editing: None,
            files: Vec::new(),
            dragging: false,
            save_to: None,
            large: None,
            pending: Vec::new(),
            voice,
            film: None,
            player: None,
            listening: Default::default(),
            recorder: None,
            max_recording: 0,
            talk: Default::default(),
            watch: None,
            floats: None,
            cover: Rect::default(),
            haul: Default::default(),
            strip: Rect::default(),
            sounds: Default::default(),
            toast: None,
            toast_for: TOAST,
            undo: Vec::new(),
            picks: None,
            shift: false,
            back: None,
            adding: false,
            beside: Default::default(),
            parked: Default::default(),
            band: Default::default(),
            touch: Default::default(),
            bound: None,
            next: None,
            offline: None,
            standing: Default::default(),
            shut: Default::default(),
            notice_at: None,
            awake: Default::default(),
            typing: Vec::new(),
            dots: Vec::new(),
            dot: 0,
            dot_at: Instant::now(),
            typed_at: None,
            ack_at: None,
            tidy_at: None,
            midnight: None,
            minute: None,
            told: Default::default(),
            search_at: None,
            tip: None,
            glimpse: None,
            signs: vec![],
            drawn: HashMap::new(),
            hint: None,
            motion: Default::default(),
            lively: false,
            listed: None,
            bar: None,
            kept: 0,
            gifs: Vec::new(),
            favs: Vec::new(),
            fav_next: None,
            stars: Kept::default(),
            grid_busy: false,
            asked: HashSet::new(),
            counted: None,
            peek: None,
            peeked: HashMap::new(),
            shelf: Default::default(),
            ask: Asker::default(),
            strangers: Default::default(),
            revealed: HashSet::new(),
            size: (1000, 700),
            scale: scale * zoom,
            base: scale,
            trail: Vec::new(),
            at: 0,
            mouse: (-1, -1),
            focused: true,
            hits: Vec::new(),
            keyboard: None,
            glows: Default::default(),
            bars: Default::default(),
            panes: Vec::new(),
            people: None,
            binding: None,
            devices: None,
            confirmed: None,
            zone_pending: None,
            grants: None,
            profile_badges: None,
            connections: None,
            search: None,
            line: Default::default(),
            modview: None,
            mod_keyed: false,
            forum: None,
            forums: Vec::new(),
            posting: HashMap::new(),
            file_text: Default::default(),
            wraps: Default::default(),
            sel: None,
            texts: Vec::new(),
            under: None,
            bug: None,
            invites: HashMap::new(),
            gifts: HashMap::new(),
            arriving: None,
            crop_pending: None,
            edits: None,
            hush: None,
            status_at: None,
            flash: None,
            press: None,
            dragged: false,
            slide: None,
            grip: None,
            trying: false,
            gallery: None,
            first_look: None,
            login: Default::default(),
            before_theme: None,
            system_dark: None,
            clicked: None,
            pull_at: None,
            area_right: Rect::default(),
            side_scroll: 0.0,
            reveal_channel: false,
            group_scroll: 0.0,
            rail_scroll: 0.0,
            menu_scroll: 0.0,
            anims: Vec::new(),
            dirty: Rect::default(),
            lay: Default::default(),
            area_msgs: Rect::default(),
            area_side: Rect::default(),
            area_rail: Rect::default(),
            #[cfg(any(windows, target_os = "macos", test))]
            ime: Default::default(),
            area_ed: Rect::default(),
            area_box: Rect::default(),
            ed_scroll: 0.0,
            ed_seen: Default::default(),
            marking: false,
            format_at: Rect::default(),
            theme_time: None,
            nonce: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_micros() as u64),
            quit: false,
            headless: false,
        };
        if let Some(e) = err {
            a.say(e);
        }
        a.theme = Rc::new(a.dress((*a.theme).clone()));
        a.restyle();
        if !a.net.http.api.is_empty() {
            a.sign_in();
        }
        a
    }

    /// Starts over with another connection. Only what belongs to the window and the
    /// program goes on, so that nothing of one account can reach another.
    pub fn succeed(&mut self, net: Net, cfg: Config) {
        let (w, h) = self.whole();
        let mut a = App::new(net, cfg, self.base);
        a.updates = std::mem::take(&mut self.updates);
        #[cfg(target_os = "linux")]
        {
            a.background_request = self.background_request;
        }
        a.motion = self.motion.like();
        a.touch.on = self.touch.on;
        a.save_to = self.save_to.take();
        a.beside = std::mem::take(&mut self.beside);
        a.parked = std::mem::take(&mut self.parked);
        a.bound = self.bound.take();
        a.band = std::mem::take(&mut self.band);
        a.touch.on = self.touch.on;
        a.voice.hidden = self.voice.hidden;
        (a.headless, a.focused, a.mouse, a.shift) = (self.headless, self.focused, self.mouse, self.shift);
        a.system_dark = self.system_dark;
        a.resize(w, h, self.base);
        a.imgs.carry(&mut self.imgs, &a.band.faces);
        *self = a;
    }

    pub(crate) fn sign_in(&mut self) {
        self.offline = None;
        self.screen = Screen::Connecting;
        match self.cfg.accounts.token(&self.cfg.instance) {
            Some(t) => {
                self.end_first_look();
                self.net.connect(t);
            }
            None => {
                if self.first_look.is_some() {
                    // Leaving sign-in unanswered keeps the defaults on the next launch.
                    self.cfg.save();
                }
                let a = &self.cfg.accounts;
                let ended = a.list.iter().find(|k| k.ended && Some(&k.key) == a.active.as_ref());
                let error = ended.map(|k| format!("The session of {} ended. Sign in again.", k.name));
                self.screen = Screen::Login { code: None, error, busy: false };
            }
        }
    }

    pub fn px(&self, n: f32) -> i32 {
        (n * self.scale).round() as i32
    }

    /// Draws everything again, with the tabs above it.
    pub fn all(&mut self) {
        let (w, h) = self.whole();
        self.dirty = Rect::new(0, -self.band.h, w, h);
    }

    pub fn say(&mut self, s: impl Into<String>) {
        self.toast = Some((s.into(), Instant::now() + TOAST));
        (self.toast_for, self.undo) = (TOAST, Vec::new());
        self.toast_moves();
        self.all();
    }

    pub fn guild_of(&self, chan: Id) -> Id {
        self.d.channels.get(&chan).map_or(0, |c| c.guild_id)
    }

    // ---- looks ----

    /// Rebuilds everything that depends on fonts, colours or scale.
    pub(crate) fn restyle(&mut self) {
        self.pop_redraw();
        self.lay.clear();
        self.fonts.trim();
        let th = self.theme.clone();
        let text = self.ed_string();
        let size = th.fonts.size * self.scale * self.cfg.size(Sz::Text);
        self.ed.with_buffer_mut(|b| {
            b.set_metrics(Metrics::new(size, (size * 1.45).round()));
            b.set_wrap(Wrap::WordOrGlyph);
        });
        let (cursor, selection) = (self.ed.cursor(), self.ed.selection());
        self.replace_editor(&text);
        self.ed.set_selection(selection);
        self.ed.set_cursor(cursor);
        self.theme_time = theme_mtime(&self.cfg.theme);
        self.all();
    }

    pub(crate) fn install_theme(&mut self, t: Theme) {
        self.cfg.theme.clone_from(&t.name);
        self.theme = Rc::new(self.dress(t));
        self.cfg.save();
        self.restyle();
    }

    pub fn set_theme(&mut self, name: &str) {
        match theme::load(name) {
            Ok(t) => self.install_theme(t),
            Err(e) => {
                self.theme_time = theme_mtime(name);
                self.say(format!("Theme {name}: {e}"));
            }
        }
    }

    /// To this size of the whole window.
    pub fn resize(&mut self, w: i32, h: i32, scale: f32) {
        if self.touch.on && (self.whole().0 > self.whole().1) != (w > h) {
            self.watch_size(w > h);
        }
        self.motion.slide = None;
        self.band.h = 0;
        self.size = (w, h - self.band.foot);
        self.base = scale;
        self.rescale();
        self.band_fit();
        self.all();
    }

    fn rescale(&mut self) {
        let scale = self.base * self.cfg.size(Sz::Zoom);
        if scale != self.scale {
            self.scale = scale;
            self.imgs.clear();
            self.restyle();
        }
    }

    /// Steps a size setting by `by` tenths; 0 puts it back to normal.
    pub fn set_size(&mut self, what: Sz, by: i32) {
        let n = &mut self.cfg.sizes[what as usize];
        *n = if by == 0 { 100 } else { (*n + by * 10).clamp(50, 300) };
        self.cfg.save();
        if what == Sz::Zoom {
            self.rescale();
        } else {
            self.restyle();
        }
        self.all();
    }

    pub fn remember_reading(&mut self, top: Option<(Id, i32)>) {
        if let Some(v) = self.trail.get_mut(self.at).filter(|v| v.chan == self.chan) {
            v.reading = top;
        }
    }

    /// Goes back (-1) or forward (1) through the channels visited.
    pub fn travel(&mut self, by: isize) {
        if self.screen != Screen::Main {
            return;
        }
        if self.popup.is_some() && by < 0 {
            return self.close();
        }
        if self.desk_stays() {
            return;
        }
        let mut i = self.at;
        while let Some(n) = i.checked_add_signed(by).filter(|n| *n < self.trail.len()) {
            i = n;
            let c = self.trail[i].chan;
            if c != self.chan && self.d.sees(c) {
                if !self.ask_entry(c, Act::Travel(by)) {
                    self.at = i;
                    self.open(c);
                }
                return;
            }
        }
    }

    pub fn focus(&mut self, on: bool) {
        if !on {
            self.crop_up();
        }
        self.focused = on;
        if !on {
            self.translate_shown(Default::default());
        }
        if !on {
            self.tab_interrupt();
        }
        self.steer_end();
        if on {
            self.sync_zone();
            self.ask_motion();
            self.gallery = None;
            if !self.trying && theme_mtime(&self.cfg.theme) != self.theme_time {
                let n = self.cfg.theme.clone();
                self.set_theme(&n);
            }
            self.want_ack();
        } else {
            self.let_go();
            self.pause_own();
            if self.recorder.is_some() {
                self.record_click(crate::audio::Record::Stop);
            }
            self.save_drafts();
            // Nothing animates in the background, so its memory can go too.
            self.imgs.only(&[]);
            self.fonts.trim();
            crate::give_back_memory();
        }
        self.all();
    }

    // ---- composer ----

    pub fn ed_string(&self) -> String {
        self.ed.with_buffer(|b| b.lines.iter().map(|l| l.text()).collect::<Vec<_>>().join("\n"))
    }

    pub fn set_editor(&mut self, s: &str) {
        self.history = Default::default();
        (self.awaited, self.spurned, self.plainly) = (vec![], vec![], false);
        self.replace_editor(s);
    }

    pub(crate) fn replace_editor(&mut self, s: &str) {
        let th = self.theme.clone();
        let a = Attrs::new().family(Family::Name(&th.fonts.ui));
        self.ed.with_buffer_mut(|b| b.set_text(s, &a, Shaping::Advanced, None));
        self.ed.set_selection(Selection::None);
        self.ed.action(&mut self.fonts.fs, Action::Motion(Motion::BufferEnd));
        self.sendtr.cancel();
        self.ed_text = s.into();
        self.dress_chips();
        self.ed_count = self.message_count();
        self.awaiting_names = false;
        self.comp = None;
    }

    fn insert(&mut self, s: &str) {
        self.checkpoint();
        self.ed.insert_string(s, None);
        self.edited();
        self.all();
    }

    pub(crate) fn edited(&mut self) {
        self.sendtr.cancel();
        self.chips_edited();
        self.dress_chips();
        self.ed_count = self.message_count();
        self.complete();
        if !self.ed_text.trim().is_empty() && self.editing.is_none() && self.chan != 0 && !self.in_forum() {
            let now = Instant::now();
            if self.typed_at.is_none_or(|t| now > t + Duration::from_secs(8)) {
                self.typed_at = Some(now);
                let path = format!("/channels/{}/typing", self.chan);
                // Whether others see the dots is not worth an error message.
                self.net.job(move |h| {
                    // Held up for longer, they would come after the message.
                    let late = now.elapsed() > Duration::from_secs(3);
                    (!late).then(|| h.call("POST", &path, None)).and(None)
                });
            }
        }
    }

    pub(crate) fn complete(&mut self) {
        self.comp = None;
        self.awaiting_names = false;
        if self.ed.selection() != Selection::None {
            return;
        }
        let c = self.ed.cursor();
        let line = self.ed.with_buffer(|b| b.lines.get(c.line).map(|l| l.text().to_string()).unwrap_or_default());
        let Some(before) = line.get(..c.index) else { return };
        if c.line == 0 && before.trim_start().starts_with('/') {
            let query = before.trim_start().strip_prefix("/sticker").filter(|q| q.starts_with(' '));
            self.comp = match query {
                Some(q) if before.len() == self.ed_text.len() => self.suggest_stickers(q),
                _ => self.slash_complete(before),
            };
            if self.comp.is_some() {
                return;
            }
        }
        let Some(start) = before.rfind([':', '@', '#']) else { return };
        let word = before[start + 1..].to_lowercase();
        let glued = before[..start].chars().next_back().is_some_and(|c| c.is_alphanumeric() || c == ':');
        if glued || word.contains(char::is_whitespace) || word.len() > 32 {
            return;
        }
        // What is a button already needs no list.
        let at = self.offset(c);
        if self.picked.iter().any(|p| p.at < at && at <= p.at + p.text.len()) {
            return;
        }
        let guild = self.guild_of(self.chan);
        let mut items = Vec::new();
        let mut mentions = false;
        if before[start..].starts_with(':') {
            if word.len() < 2 {
                return;
            }
            let mut seen = HashSet::new();
            let here = self.d.guild(guild).into_iter();
            let other = |g: &&Guild| g.id != guild && self.d.may_use_emoji(self.chan, g.id);
            for e in here.chain(self.d.guilds.iter().filter(other)).flat_map(|g| &g.emojis) {
                if e.name.to_lowercase().contains(&word) && seen.insert(e.name.clone()) {
                    items.push(Item {
                        label: e.name.clone(),
                        put: format!(":{}: ", e.name),
                        emoji: Some(e.clone()),
                        means: Some(Means::Emoji(e.id, e.animated)),
                        ..Default::default()
                    });
                }
            }
            for e in emojis::iter().filter(|e| text::has_picture(e)) {
                if let Some(s) =
                    e.shortcodes().filter(|s| s.contains(&word)).min_by_key(|s| crate::mention::rank(s, &word))
                {
                    items.push(Item::glyph(e.as_str(), s));
                }
            }
            for (s, e) in text::emoji_names().filter(|n| n.0.contains(&word)) {
                // Another name of it may be in the list already.
                if !items.iter().any(|i| i.emoji.is_none() && i.put.trim_end() == e) {
                    items.push(Item::glyph(e, s));
                }
            }
            items.sort_by_cached_key(|i| {
                let n = i.label.rsplit(' ').next().unwrap_or(&i.label).to_lowercase();
                crate::mention::rank(&n, &word)
            });
            for i in items.iter_mut().take(8).filter(|i| i.emoji.is_none()) {
                let glyph = i.put.trim_end();
                let toned = self.d.prefs.toned(glyph);
                if toned != glyph {
                    i.label = i.label.replacen(glyph, toned, 1);
                    i.put = format!("{toned} ");
                }
            }
        } else if before[start..].starts_with('#') {
            items = self.d.channel_mentions(self.chan, &word);
        } else {
            (self.awaiting_names, mentions) = (true, true);
            items = self.mentions(guild, &word);
            if c.line == 0
                && before[..start].trim().is_empty()
                && word.len() >= 2
                && "silent".starts_with(&word)
                && self.editing.is_none()
                && !self.in_forum()
            {
                items.insert(0, Item::plain("@silent    Send without notifications", "@silent "));
            }
        }
        if !mentions {
            items.truncate(8);
        }
        if !items.is_empty() {
            self.comp = Some(Complete { start, items, mentions, ..Default::default() });
        }
    }

    /// Asks a server once for people whose names begin like this.
    pub fn ask_for_names(&mut self, guild: Id, word: &str) {
        let new = guild != 0 && !word.is_empty() && !self.asked.contains(&(guild, text_key(word)));
        if new && self.offline.is_none() && self.ask.spare(Instant::now()) {
            self.asked.insert((guild, text_key(word)));
            self.net.gateway(8, json!({"guild_id": guild.to_string(), "query": word, "limit": 8}));
        }
    }

    fn accept(&mut self, i: usize) {
        self.awaiting_names = false;
        let Some(c) = self.comp.take() else { return };
        let Some(item) = c.items.into_iter().nth(i) else { return };
        if c.stickers {
            if let Some(sticker) = item.emoji {
                self.pick_suggestion(sticker.id);
            }
            return;
        }
        if self.complete_reaction(&item.put, item.emoji.as_ref()) {
            return;
        }
        let end = self.ed.cursor();
        if let Some(means) = item.means {
            self.put_chip(end.index - c.start, item.put.trim_end(), means);
        } else {
            self.checkpoint();
            let mut start = end;
            start.index = c.start;
            self.ed.delete_range(start, end);
            self.ed.set_cursor(start);
            self.ed.insert_string(&item.put, None);
            self.plainly = true;
            self.edited();
        }
        self.all();
        // After the sticker command come the stickers themselves.
        self.comp.take_if(|c| !c.stickers);
    }

    pub fn clear_editor(&mut self) {
        self.set_editor("");
        self.picked.clear();
    }

    pub fn drop_draft(&mut self, chan: Id) {
        self.drafts.remove(&chan);
    }

    fn send(&mut self) {
        if self.in_forum() {
            return self.submit_post();
        }
        if self.d.silenced(self.chan).is_some() {
            return;
        }
        let typed = self.ed_string();
        if self.shorthand(&typed) {
            return;
        }
        let content = self.encode(&typed);
        if let Some(id) = self.editing {
            if self.too_long(&content) {
                return;
            }
            if content.is_empty() {
                self.act(Act::AskDelete(id));
                return;
            }
            self.nonce += 1;
            let p = Pending {
                nonce: self.nonce.to_string(),
                channel: self.chan,
                text: typed,
                picked: self.picked.clone(),
                reply: None,
                edit: Some(id),
                body: json!({"content": content}),
                files: Default::default(),
                cancel: None,
                gone: 0,
                error: None,
            };
            // A second try at the same message replaces the first.
            self.pending.retain(|p| p.edit != Some(id));
            self.act(Act::CancelCtx);
            return self.queue(p);
        }
        let quiet = crate::compose::silent_content(&content);
        let content = quiet.unwrap_or(&content);
        // Never post the arguments of a private command to this channel.
        if quiet.is_some() && content.starts_with('/') {
            return self.say("Remove @silent before using a slash command.");
        }
        // Kept in the composer until the wait is over; the time left stands under it.
        if content.is_empty() && self.files.is_empty() || self.slow_left(self.chan) > 0 {
            return;
        }
        let mut body = if content.starts_with('/') {
            let Some(body) = self.slash_body(content) else { return };
            body
        } else {
            json!({"content":content})
        };
        if self.too_long(body["content"].as_str().unwrap_or_default()) {
            return;
        }
        if quiet.is_some() {
            body["flags"] = crate::compose::SUPPRESS_NOTIFICATIONS.into();
        }
        if !self.files.is_empty() {
            body["attachments"] = crate::attach::listed(&self.files).into();
        }
        let files = std::mem::take(&mut self.files).into_iter().map(crate::attach::Waiting::part).collect();
        self.post(body, files, typed);
        self.sent_text();
    }

    pub fn sent_text(&mut self) {
        self.clear_editor();
        self.typed_at = None;
        self.save_drafts();
    }

    pub(crate) fn post(&mut self, mut body: Value, files: Vec<(String, crate::upload::Source)>, shown: String) {
        if self.chan == 0 {
            return;
        }
        if self.in_forum() {
            // In a post being written, a GIF is just its link.
            match body["content"].as_str() {
                Some(s) => self.insert(&format!("{s} ")),
                None => self.say("Stickers can be sent once the post is there."),
            }
            return;
        }
        if let Some(why) = self.why_silenced(self.chan) {
            return self.say(why);
        }
        let wait = self.slow_left(self.chan);
        if wait > 0 {
            return self.say(format!("Slow mode: wait {}.", crate::compose::wait_text(wait)));
        }
        self.nonce += 1;
        let nonce = self.nonce.to_string();
        body["nonce"] = nonce.clone().into();
        let reply = self.reply.take();
        if let Some(r) = reply {
            body["message_reference"] = json!({"message_id": r.id().to_string()});
            body["allowed_mentions"] = json!({"replied_user": r.mentions()});
        }
        let picked = self.picked.clone();
        let p = Pending {
            nonce,
            channel: self.chan,
            text: shown,
            picked,
            reply,
            edit: None,
            body,
            files: Arc::new(files),
            cancel: None,
            gone: 0,
            error: None,
        };
        self.queue(p);
        self.log().scroll = 0.0;
        self.all();
    }

    // ---- navigation ----

    pub fn log(&mut self) -> &mut Log {
        self.logs.entry(self.chan).or_default()
    }

    pub fn open(&mut self, id: Id) {
        if self.ask_entry(id, Act::Open(id)) {
            return;
        }
        let Some(c) = self.d.channels.get(&id) else { return self.fetch_thread(id, 0, false) };
        if !c.has_text() && !c.is_forum() {
            return;
        }
        let (guild, forum, parent) = (c.guild_id, c.is_forum(), c.parent_id);
        self.mod_keyed = false;
        self.crop_pending = None;
        // Pins stay when their channel is opened again, as after a lost connection.
        let pins = format!("pins {id}");
        let own = |p: &Popup| matches!(p, Popup::Pins(s) if s.done.as_ref() == Some(&pins));
        (self.popup, self.under) = (self.popup.take().filter(own), None);
        if self.place != Place::Favs || !self.d.prefs.channels.iter().any(|f| f.channel == id) {
            let place = if guild == 0 { Place::Dms } else { Place::Guild(guild) };
            // A switcher, tab or link can enter a different list without clicking its server.
            if self.fluxer() && self.place != place {
                self.side_scroll = 0.;
            }
            self.place = place;
        }
        if id == self.chan {
            return self.act(Act::Bottom);
        }
        let tab = self.cfg.tabs.as_mut().is_some_and(|t| t.visit(self.chan, id));
        if self.trail.get(self.at).is_none_or(|v| v.chan != id) {
            let reading =
                if tab { self.trail.iter().rev().find(|v| v.chan == id).and_then(|v| v.reading) } else { None };
            self.trail.truncate(self.at + 1);
            self.trail.push(Visit { chan: id, reading });
            if self.trail.len() > 50 {
                self.trail.remove(0);
            }
            self.at = self.trail.len() - 1;
        }
        self.stop_wheel();
        let reading = self.trail[self.at].reading;
        self.lay.jump = None;
        let old = self.chan;
        self.stash(old);
        self.group_scroll = 0.0;
        self.typed_at = None;
        self.leave_media();
        self.file_text.left();
        self.chan = id;
        self.reveal_channel = true;
        if self.search.as_ref().is_some_and(|s| s.focus) {
            self.offer();
        }
        (self.sel, self.picks) = (None, None);
        self.cfg.last = id;
        // A thread nobody follows is forgotten on the way out.
        let c = self.d.channels.get(&id).filter(|c| c.is_thread() && c.member.is_none());
        self.cfg.been.insert(guild, c.map_or(id, |c| c.parent_id));
        self.cfg.save();
        self.unstash(id);
        self.save_drafts();

        let left = self.guild_of(old);
        // After a lost connection nothing is open, and what was beside it stays.
        if left != guild && old != 0 {
            self.leave_panels();
        }
        if left != guild {
            let mut subs = serde_json::Map::new();
            self.people = None;
            if left != 0 {
                // Large guilds go quiet for us now, so what we hold of them
                // silently falls behind. It is asked for again on the way back.
                let d = &self.d;
                self.logs.retain(|c, l| d.channels.get(c).is_none_or(|c| c.guild_id != left) || l.doubt());
                // Only followed threads are kept up to date from now on.
                self.d.channels.retain(|_, c| !c.is_thread() || c.guild_id != left || c.member.is_some());
                // People keep their colours until they are asked for again.
                let me = self.d.me.id;
                if let Some(g) = self.d.guilds.iter_mut().find(|g| g.id == left && g.members.len() > 5000) {
                    g.members.retain(|u, _| *u == me);
                }
                self.ask.forget(left);
                self.asked.retain(|a| a.0 != left);
                subs.insert(left.to_string(), json!({"active": false, "typing": false, "member_list_channels": {}}));
            }
            if guild != 0 {
                subs.insert(guild.to_string(), self.listen(guild));
            }
            self.net.gateway(14, json!({"subscriptions": subs}));
            // What happened in a large server before it was open wasn't told.
            self.mod_stale();
        }
        self.strangers_left();
        let frame = self.imgs.frame;
        let mark = self.d.read_to(id);
        self.kept = 0;
        if forum {
            self.enter_forum(id, mark);
        } else {
            self.leave_forum(parent);
            if let Some(l) = self.logs.get_mut(&old) {
                l.shorten();
            }
            let log = self.log();
            log.used = frame;
            log.mark = mark;
            log.told = false;
            if let Some((msg, offset)) = reading {
                if log.msgs.iter().any(|m| m.id == msg) {
                    let old = log.old.is_some();
                    self.lay.jump = Some((msg, Some(offset)));
                    if old {
                        self.load(At::Return(msg, offset));
                    }
                } else {
                    self.load(At::Return(msg, offset));
                }
            } else if log.newer {
                self.act(Act::Bottom);
            } else if !log.loaded {
                self.load(At::Newest);
            } else if log.old.is_some() {
                self.open_again();
            } else {
                log.error = None;
            }
        }
        self.spare_logs();
        self.lay.clear();
        self.revealed.clear();
        self.lay.expanded.clear();
        self.want_ack();
        self.all();
    }

    /// What stands beside the conversation is about the server that is left.
    fn leave_panels(&mut self) {
        if self.search.take().is_some() {
            self.lay.forget_found();
        }
        if self.cfg.mod_view {
            self.mod_close();
        }
    }

    /// What to hear of the open server.
    fn listen(&self, guild: Id) -> Value {
        let mut sub = json!({"active": true, "typing": true});
        if self.d.guild(guild).is_some_and(|g| g.threads) {
            sub["threads"] = json!(true);
        }
        sub
    }

    /// Whatever was asked while the line was dead never reached the gateway.
    fn listen_again(&mut self) {
        self.counted = None;
        let here = self.guild_of(self.chan);
        let mut subs = serde_json::Map::new();
        for g in self.trail.iter().map(|v| self.guild_of(v.chan)).filter(|g| *g != 0) {
            let off = json!({"active": false, "typing": false, "member_list_channels": {}});
            subs.insert(g.to_string(), if g == here { self.listen(g) } else { off });
        }
        if let Some(p) = &mut self.people {
            p.asked.clear();
            if let Some(sub) = subs.get_mut(&p.guild.to_string()).filter(|_| p.thread) {
                sub["thread_member_lists"] = json!([p.chan.to_string()]);
            }
        }
        if !subs.is_empty() {
            self.net.gateway(14, json!({"subscriptions": subs}));
        }
        self.ask_standing_again();
    }

    /// A large server says nothing until it is opened, so something may have
    /// come after its history was read and before it began to speak.
    fn catch_up(&mut self) {
        let end = self.d.channels.get(&self.chan).map_or(0, |c| c.last_message_id);
        let Some(log) = self.logs.get_mut(&self.chan).filter(|l| !l.newer) else { return };
        if log.loading {
            log.missed = end;
        } else if let Some(last) = log.msgs.last().map(|m| m.id).filter(|l| *l < end) {
            self.load(At::After(last));
        }
    }

    /// Asks again for history that failed to load.
    fn heal(&mut self) {
        let Some(log) = self.logs.get_mut(&self.chan) else { return };
        if let Some(at) = log.error.take() {
            self.load(at);
        }
    }

    pub fn load(&mut self, at: At) {
        let channel = self.chan;
        self.nonce += 1;
        let request = self.nonce;
        let log = self.log();
        // Jumping somewhere else replaces whatever was on its way.
        if channel == 0 || log.loading && !matches!(at, At::Around(_) | At::Unread(_) | At::Return(..) | At::Day(..)) {
            return;
        }
        log.loading = true;
        log.want = Some(request);
        log.error = None;
        let mut path = format!("/channels/{channel}/messages?limit={PAGE}&with_saved=true");
        match at {
            At::Newest => {}
            At::Before(id) => path += &format!("&before={id}"),
            At::After(id) => path += &format!("&after={id}"),
            At::Around(id) | At::Unread(id) | At::Return(id, _) => path += &format!("&around={id}"),
            At::Day(start, _) => path += &format!("&after={}", start.saturating_sub(1)),
        }
        self.net.side(move |h| Some(Ev::Messages { request, channel, at, res: h.get(&path) }));
    }

    /// Shows one message of the open channel, fetching its surroundings if needed.
    pub fn jump(&mut self, id: Id) {
        self.flash = Some((id, Instant::now() + Duration::from_secs(3)));
        if self.log().msgs.iter().any(|m| m.id == id) {
            self.lay.jump = Some((id, None));
        } else {
            self.load(At::Around(id));
        }
    }

    /// Asks the server to keep the visible part of the member list current.
    /// `rows` is the part on screen, or None while the list is hidden.
    pub fn follow_people(&mut self, rows: Option<(usize, usize)>) {
        let (guild, chan) = (self.guild_of(self.chan), self.chan);
        let Some((a, b)) = rows.filter(|_| guild != 0) else {
            if let Some(p) = self.people.take() {
                self.unfollow_people(&p);
            }
            return;
        };
        if self.d.channels.get(&chan).is_some_and(|c| c.is_thread()) {
            if self.people.as_ref().is_some_and(|p| p.chan == chan) {
                return;
            }
            if let Some(p) = self.people.take().filter(|p| p.guild == guild) {
                self.unfollow_people(&p);
            }
            let new = People {
                guild,
                chan,
                thread: true,
                rows: HashMap::new(),
                total: 0,
                scroll: 0.0,
                asked: vec![],
                all: vec![],
            };
            self.people = Some(new);
            return self.subscribe_people(guild, "thread_member_lists", json!([chan.to_string()]));
        }
        let mut want = vec![0, a / 100 * 100, b / 100 * 100];
        want.dedup();
        let mut lists = serde_json::Map::new();
        match &mut self.people {
            Some(p) if p.chan == chan => {
                if p.asked == want {
                    return;
                }
                p.rows.retain(|i, _| want.contains(&(i / 100 * 100)));
                p.asked = want.clone();
            }
            old => {
                let left = old.take().filter(|p| p.guild == guild);
                want = vec![0];
                let rows = HashMap::new();
                *old = Some(People {
                    guild,
                    chan,
                    thread: false,
                    rows,
                    total: 0,
                    scroll: 0.0,
                    asked: want.clone(),
                    all: vec![],
                });
                match left {
                    Some(p) if p.thread => self.unfollow_people(&p),
                    Some(p) => drop(lists.insert(p.chan.to_string(), json!([]))),
                    None => {}
                }
            }
        }
        let ranges: Vec<[usize; 2]> = want.iter().map(|w| [*w, w + 99]).collect();
        lists.insert(chan.to_string(), json!(ranges));
        self.subscribe_people(guild, "member_list_channels", lists.into());
    }

    fn unfollow_people(&self, p: &People) {
        if p.thread {
            return self.subscribe_people(p.guild, "thread_member_lists", json!([]));
        }
        let mut lists = serde_json::Map::new();
        lists.insert(p.chan.to_string(), json!([]));
        self.subscribe_people(p.guild, "member_list_channels", lists.into());
    }

    /// Everyone in the open thread.
    fn thread_people(&mut self, t: ThreadPeople) {
        let Some(p) = self.people.as_mut().filter(|p| p.thread && p.chan == t.thread_id) else { return };
        let Some(g) = self.d.guilds.iter_mut().find(|g| g.id == p.guild) else { return };
        let mut met = false;
        p.all.clear();
        for m in t.members {
            let pr = m.presence.unwrap_or_default();
            if let Some(x) = m.member.filter(|x| x.user.id != 0) {
                self.d.users.insert(m.user_id, x.user.clone());
                met |= g.meet(m.user_id, x);
            }
            p.all.push((m.user_id, Mark::from(&pr), pr.custom_status.map(|c| c.text).unwrap_or_default()));
        }
        self.group_thread();
        if met {
            self.lay.clear();
            self.all();
        }
    }

    /// Sorts the people of the open thread like the server does those of a channel: by
    /// their highest role that is shown apart, then others who are here, then who isn't.
    fn group_thread(&mut self) {
        let Some(p) = self.people.as_mut().filter(|p| p.thread) else { return };
        let Some(g) = self.d.guild(p.guild) else { return };
        let group = |u: Id, m: Mark| {
            if m == Mark::Away {
                return (2, 0, 0);
            }
            let roles = g.members.get(&u).into_iter().flat_map(|m| &m.roles);
            let shown = roles.filter_map(|r| g.roles.get(r)).filter(|r| r.hoist && r.id != g.id);
            shown.map(|r| (0, -i64::from(r.position), r.id)).min().unwrap_or((1, 0, 0))
        };
        let mut all: Vec<_> = p.all.iter().map(|x| (group(x.0, x.1), x)).collect();
        all.sort_by_cached_key(|(at, x)| (*at, self.d.user_name(x.0, g.id).to_lowercase(), x.0));
        let mut rows = Vec::new();
        for v in all.chunk_by(|a, b| a.0 == b.0) {
            let name = match v[0].0 {
                (0, _, role) => g.roles.get(&role).map(|r| r.name.clone()).unwrap_or_default(),
                (1, ..) => "Online".into(),
                _ => "Offline".into(),
            };
            let role = if v[0].0 .0 == 0 { v[0].0 .2 } else { 0 };
            rows.push(MemberRow::Group(name, v.len() as u32, role));
            rows.extend(v.iter().map(|(_, (u, m, s))| MemberRow::Person(*u, Some(*m), s.clone())));
        }
        p.total = rows.len();
        p.rows = rows.into_iter().enumerate().collect();
        self.dirty = self.dirty.union(&self.area_right);
    }

    fn subscribe_people(&self, guild: Id, what: &str, lists: Value) {
        let mut sub = json!({"active": self.guild_of(self.chan) == guild});
        sub[what] = lists;
        let mut subs = serde_json::Map::new();
        subs.insert(guild.to_string(), sub);
        self.net.gateway(14, json!({"subscriptions": subs}));
    }

    fn people_came(&mut self, e: MemberListEv) {
        let Some(p) = self.people.as_mut().filter(|p| p.guild == e.guild_id) else { return };
        if e.channel_id != 0 && e.channel_id != p.chan {
            return;
        }
        p.total = e.groups.iter().map(|g| g.count as usize + 1).sum();
        let total = p.total;
        p.rows.retain(|i, _| *i < total);
        let guild = self.d.guilds.iter_mut().find(|g| g.id == e.guild_id);
        let Some(guild) = guild else { return };
        let mut met = false;
        for op in e.ops.into_iter().filter(|o| o.op == "SYNC") {
            let (a, b) = op.range;
            p.rows.retain(|i, _| *i < a || *i > b);
            for (i, it) in op.items.into_iter().enumerate().take(100) {
                let row = if let Some(g) = it.group {
                    let count = e.groups.iter().find(|x| x.id == g.id).map_or(g.count, |x| x.count);
                    let role = g.id.parse::<Id>().unwrap_or_default();
                    let name = match (g.id.as_str(), guild.roles.get(&role)) {
                        (_, Some(r)) => r.name.clone(),
                        ("online", _) => "Online".into(),
                        ("offline", _) => "Offline".into(),
                        _ => "Members".into(),
                    };
                    MemberRow::Group(name, count, role)
                } else if let Some(m) = it.member {
                    let pr = m.presence.unwrap_or_default();
                    let id = m.member.user.id;
                    self.d.users.insert(id, m.member.user.clone());
                    met |= guild.meet(id, m.member);
                    let mark = Mark::from(&pr);
                    MemberRow::Person(id, Some(mark), pr.custom_status.map(|c| c.text).unwrap_or_default())
                } else {
                    continue;
                };
                p.rows.insert(a + i, row);
            }
        }
        // Their messages may show another name, colour or picture now.
        if met {
            self.lay.clear();
            self.all();
        }
        self.dirty = self.dirty.union(&self.area_right);
    }

    /// Sends the search in the field, or asks for a page of the last one.
    pub fn find(&mut self, page: Option<u32>) {
        let more = page.is_some();
        let (chan, guild) = (self.chan, self.guild_of(self.chan));
        let Some(s) = &self.search else { return };
        let q = if more { s.done.clone().unwrap_or_default() } else { s.q.trim().to_string() };
        if q.is_empty() || s.busy && page == Some(s.page) {
            return;
        }
        let page = page.unwrap_or(1);
        let body = crate::find::body(&self.d, &q, guild, chan);
        let key = body.as_ref().map(Value::to_string).unwrap_or_default();
        let known = self.shelf.found(&key).filter(|_| !more);
        if !more && body.is_ok() {
            self.remember_search(&q);
        }
        let s = self.search.as_mut().unwrap();
        s.turned = more;
        if more {
            // This page stays until the other one is here.
            s.again = true;
        } else {
            s.hits.clear();
            s.scroll = 0.0;
            s.total = 0;
            s.again = known.is_some();
            // What was found the last time, until the answer is here.
            if let Some((hits, total)) = known {
                let seen = |c: Id| self.d.sees(c) && self.d.gate(c).is_none();
                s.hits.extend(hits.into_iter().filter(|m| seen(m.channel_id)));
                s.total = total;
            }
        }
        s.done = Some(q);
        s.key.clone_from(&key);
        s.busy = false;
        s.offers.clear();
        s.error = None;
        if !more {
            self.lay.forget_found();
        }
        match body {
            Ok(mut b) => {
                s.busy = true;
                s.order = crate::find::Sort::from_body(&b);
                s.page = page;
                b["page"] = json!(page);
                self.net.side(move |h| {
                    let r = h.call("POST", "/search/messages", Some(b));
                    let res = r.and_then(|b| serde_json::from_slice(&b).map(Box::new).map_err(|e| e.to_string()));
                    Some(Ev::Found { key, page, res })
                });
            }
            Err(e) => s.error = Some(e),
        }
        self.all();
    }

    /// Copies text, except in scripts, which must leave the real clipboard alone.
    pub fn copy(&self, t: &str) {
        if self.headless {
            println!("copied {t:?}");
        } else {
            crate::copy(t);
        }
    }

    pub(crate) fn want_ack(&mut self) {
        if self.kept == self.chan {
            return;
        }
        if self.reading_chat() && (self.d.fresh(self.chan) || self.d.mentions(self.chan) > 0) {
            self.ack_at.get_or_insert(Instant::now() + Duration::from_millis(700));
        }
    }

    pub(crate) fn ack(&mut self, chan: Id) {
        let Some(last) = self.d.channels.get(&chan).map(|c| c.last_message_id).filter(|l| *l != 0) else { return };
        self.save_read(chan, (last, 0), false);
        // Reading the only new post of a forum leaves nothing new there.
        let d = &self.d;
        let forum = d.channels.get(&chan).map_or(0, |c| c.parent_id);
        if d.unread(forum) && d.channels.get(&forum).is_some_and(|f| f.is_forum() && f.last_message_id == chan) {
            let read = d.reads.get(&forum).map_or(0, |r| r.0);
            if !d.channels.values().any(|c| c.is_thread() && c.parent_id == forum && c.id != chan && c.id > read) {
                self.ack(forum);
            }
        }
        self.all();
    }

    fn save_read(&mut self, channel: Id, to: (Id, u32), manual: bool) {
        let was = self.d.reads.insert(channel, to);
        let path = format!("/channels/{channel}/messages/{}/ack", to.0);
        let mut body = json!({"mention_count": to.1});
        if manual {
            body["manual"] = true.into();
        }
        self.net.job(move |h| {
            h.call("POST", &path, Some(body)).err()?;
            Some(Ev::ReadFailed { channel, to, was, manual })
        });
    }

    fn mark_unread(&mut self, id: Id) {
        self.popup = None;
        let chan = self.chan;
        let me = self.d.me.id;
        let log = self.log();
        let last = log.msgs.iter().take_while(|m| m.id < id).last().map_or(id - 1, |m| m.id);
        (log.mark, log.told) = (last, true);
        let pings = log.msgs.iter().filter(|m| m.id > last && m.mentions.iter().any(|u| u.id == me)).count();
        self.save_read(chan, (last, pings as u32), true);
        (self.kept, self.ack_at) = (chan, None);
        self.all();
    }

    /// Asks for the nicknames and roles of everyone in a conversation, also of
    /// those known from an earlier visit, who may have changed since.
    pub fn ask_members(&mut self, channel: Id) {
        let Some(log) = self.logs.get_mut(&channel) else { return };
        let msgs = std::mem::take(&mut log.msgs);
        msgs.iter().for_each(|m| self.ask_named(m, 0));
        if let Some(log) = self.logs.get_mut(&channel) {
            log.msgs = msgs;
        }
    }

    /// Notes that someone's name and roles here are about to be shown.
    pub fn want_member(&mut self, guild: Id, user: Id) {
        self.ask.want(guild, user);
    }

    /// Asks for the name and roles someone has in a server right now.
    pub fn ask_member(&mut self, guild: Id, user: Id) {
        self.ask.renew(guild, user);
    }

    fn send_asks(&mut self) {
        while let Some(r) = self.ask.next(Instant::now()) {
            let ids: Vec<String> = r.users.iter().map(|i| i.to_string()).collect();
            let d = json!({"guild_id": r.guild.to_string(), "user_ids": ids, "nonce": r.nonce.to_string()});
            self.net.gateway(8, d);
        }
    }

    /// Remembers an account. Messages show its name and picture.
    fn know(&mut self, u: &User) {
        if u.id == 0 {
            return;
        }
        let old = self.d.users.insert(u.id, u.clone());
        if old.is_some_and(|o| o.display() != u.display() || o.avatar != u.avatar) {
            self.lay.clear();
            self.all();
        }
    }

    /// Someone and their place in a server, as Fluxer has just told.
    pub fn meet(&mut self, guild: Id, m: Member) {
        if m.user.id == 0 {
            return;
        }
        if !m.user.username.is_empty() {
            self.know(&m.user);
        }
        if let Some(g) = self.d.guilds.iter_mut().find(|g| g.id == guild) {
            if g.meet(m.user.id, m) {
                self.group_thread();
                self.lay.clear();
                self.all();
            }
        }
    }

    pub fn learn(&mut self, m: &Message) {
        if m.webhook_id == 0 {
            self.know(&m.author);
            m.mentions.iter().for_each(|u| self.know(u));
            if let Some(r) = &m.referenced_message {
                self.know(&r.author);
            }
        }
        if let (Some(mb), 0) = (&m.member, m.webhook_id) {
            if let Some(g) = self.d.guilds.iter_mut().find(|g| g.id == m.guild_id) {
                let known = g.members.contains_key(&m.author.id);
                if g.meet(m.author.id, mb.clone()) {
                    self.group_thread();
                    if known {
                        self.lay.clear();
                    }
                    self.all();
                }
            }
        }
    }

    // ---- events ----

    pub fn on_ev(&mut self, ev: Ev) {
        match ev {
            #[cfg(target_os = "android")]
            Ev::Android(_) => {}
            Ev::Reduced(answer) => self.system_motion(answer),
            Ev::Scheme(dark) => self.system_scheme(dark),
            Ev::Film => self.film_event(),
            Ev::Strangers(gone, found) => self.strangers_came(gone, found),
            Ev::FileText(msg, id, got) => self.received_text(msg, id, got),
            Ev::Translated(id, ticket, got) => self.translated(id, ticket, got),
            Ev::PictureCopied(data) => self.picture_ready(data),
            Ev::Checked(r) => self.checked(r),
            Ev::From(scope, event) => {
                if scope.strong_count() != 0 {
                    self.on_ev(*event);
                }
            }
            Ev::Beside(no, event) => self.beside_ev(no, *event),
            Ev::Discovered(server, result) => self.discovered(server, result),
            Ev::Ready(r) => self.ready(*r),
            Ev::Resumed => {
                self.refresh_bookmarks();
                self.ask.cut(Instant::now());
                self.offline = None;
                self.listen_again();
                self.heal();
                self.forum_heal();
                self.all();
            }
            Ev::Offline(why) => {
                if why.is_some() {
                    self.typing.clear();
                    self.stop_camera();
                    self.stop_sharing();
                }
                self.offline = why;
                self.all();
            }
            Ev::Incompatible => {
                self.close_verification();
                self.screen = Screen::Incompatible;
                self.all();
            }
            Ev::Zone(saved) => self.zone_saved(saved),
            Ev::Verified(at, result) => self.verified(at, result),
            Ev::LoggedOut => {
                self.stop_translating();
                self.save_drafts();
                self.confirmed = None;
                self.zone_pending = None;
                self.devices = None;
                self.grants = None;
                self.profile_badges = None;
                self.connections = None;
                self.net.disconnected();
                self.posting.clear();
                self.file_text = Default::default();
                self.offline = None;
                self.typing.clear();
                self.status_at = None;
                self.recorder = None;
                (self.popup, self.under, self.modview) = (None, None, None);
                self.give_up();
                self.leave();
                self.stop_audio();
                self.listening = Default::default();
                self.stop_camera();
                self.stop_sharing();
                self.cfg.accounts.ended(&self.cfg.instance);
                self.screen =
                    Screen::Login { code: None, error: Some("The session ended. Sign in again.".into()), busy: false };
                self.all();
            }
            Ev::SignedOut(Ok(())) => self.after_sign_out(),
            Ev::SignedOut(Err(e)) => {
                let e = format!("Signed out here, but not at Fluxer ({e}). End this session in Fluxer's settings.");
                self.screen = Screen::Login { code: None, error: Some(e), busy: false };
                self.all();
            }
            Ev::LoginCode { code, url } => {
                self.keyboard_end();
                self.login.at = 0.;
                self.screen = Screen::Login { code: Some((code, url)), error: None, busy: true };
                self.all();
            }
            Ev::LoginFailed(e) => {
                self.keyboard_end();
                self.login.at = 0.;
                self.screen = Screen::Login { code: None, error: Some(e), busy: false };
                self.all();
            }
            Ev::LoggedIn(t) => {
                if let Err(e) = self.cfg.accounts.signed_in(&self.cfg.instance, &t) {
                    self.say(format!("Couldn't save the session: {e}"));
                }
                self.screen = Screen::Connecting;
                self.net.connect(t);
                self.all();
            }
            Ev::Create(m) => self.created(*m),
            Ev::VoiceState(v) => self.voice_state(*v),
            Ev::Way(w) => self.way_came(*w),
            Ev::Call(c, over) => {
                if self.net.http.voice {
                    self.call_state(*c, over);
                }
            }
            Ev::Refused(code) => self.refused(&code),
            Ev::Stage(e) => self.stage_ev(e),
            Ev::Voice(no, n) => self.voice_news(no, n),
            Ev::Level(l) => self.level(l),
            Ev::Shot { conn, img, sealed } => self.shot_came(conn, img, sealed),
            Ev::Devices(d) => self.devices_found(d),
            Ev::Update(mut p) => {
                if let Some(text) = &p.content {
                    self.pending.retain(|q| q.edit != Some(p.id) || q.body["content"].as_str() != Some(text.as_str()));
                }
                if let Some(mut t) = p.thread.take() {
                    t.guild_id = self.guild_of(p.channel_id);
                    self.put_channel(*t);
                    self.all();
                }
                self.lay.forget(p.id);
                // Fluxer also sends one when a link gets its preview.
                let said = self.logs.get(&p.channel_id).and_then(|l| l.msgs.iter().find(|m| m.id == p.id));
                if p.channel_id == self.chan
                    && said.is_some_and(|m| {
                        p.content.as_ref().is_some_and(|c| m.content != *c)
                            || p.flags.is_some_and(|flags| flags != m.flags)
                    })
                {
                    self.translations.forget(p.id);
                }
                for u in p.mentions.iter().flatten() {
                    self.know(u);
                    if p.channel_id == self.chan {
                        self.ask.want(self.guild_of(self.chan), u.id);
                    }
                }
                if let Some(text) = p.content.as_ref().filter(|_| p.channel_id == self.chan) {
                    crate::named::named(text).for_each(|u| self.ask.want(self.guild_of(self.chan), u));
                }
                for (s, pins) in lists(&mut self.search, &mut self.popup, &mut self.under) {
                    if let Some(i) = s.hits.iter().position(|m| m.id == p.id) {
                        amend(&mut s.hits[i], (*p).clone());
                        if pins && p.pinned == Some(false) {
                            s.hits.remove(i);
                            s.total = s.total.saturating_sub(1);
                        }
                        self.dirty = Rect::new(0, 0, self.size.0, self.size.1);
                    }
                }
                self.shelf.copies(p.id).for_each(|m| amend(m, (*p).clone()));
                let mut listed = false;
                for m in self.inbox().into_iter().flat_map(|i| i.messages_mut()).filter(|m| m.id == p.id) {
                    amend(m, (*p).clone());
                    listed = true;
                }
                if listed {
                    self.all();
                }
                for m in self.modview.iter_mut().flat_map(|v| v.said_mut()).filter(|m| m.id == p.id) {
                    amend(m, (*p).clone());
                    self.dirty = self.dirty.union(&self.area_right);
                }
                if let Some(m) = self.logs.get_mut(&p.channel_id).and_then(|l| l.msgs.iter_mut().find(|m| m.id == p.id))
                {
                    amend(m, *p);
                    self.all();
                }
            }
            Ev::Places(r) => self.join_reply(r),
            Ev::Groups(r) => self.group_reply(r),
            Ev::Bookmarks(n) => self.bookmark_news(n),
            Ev::Mentions { path, res } => self.mentions_came(path, res),
            Ev::MentionGone(id) => self.unmention(id),
            Ev::Previews(b) => self.previews_came(b),
            Ev::Delete { channel, ids } => {
                if channel == self.chan {
                    for &id in &ids {
                        self.translations.forget(id);
                        self.lay.forget(id);
                    }
                }
                self.mod_gone(channel, &ids);
                self.inbox_deleted(&ids);
                self.post_gone(channel, &ids);
                self.bookmark_deleted(&ids);
                self.shelf.deleted(&ids);
                self.unpick(&ids);
                if let Some(c) = self.d.channels.get_mut(&channel).filter(|c| c.is_thread()) {
                    c.message_count = c.message_count.saturating_sub(ids.len() as u32);
                    self.lay.forget(channel);
                }
                if channel == self.chan && self.reply.is_some_and(|r| ids.contains(&r.id())) {
                    self.reply = None;
                    self.say("The message you were answering was deleted.");
                }
                if channel == self.chan && self.editing.is_some_and(|id| ids.contains(&id)) {
                    self.end_edit();
                    self.say("The message you were editing was deleted.");
                }
                self.pending.retain(|p| p.channel != channel || !p.edit.is_some_and(|id| ids.contains(&id)));
                for (s, _) in lists(&mut self.search, &mut self.popup, &mut self.under) {
                    let n = s.hits.len();
                    s.hits.retain(|m| !ids.contains(&m.id));
                    if n != s.hits.len() {
                        s.total = s.total.saturating_sub((n - s.hits.len()) as u32);
                        self.dirty = Rect::new(0, 0, self.size.0, self.size.1);
                    }
                }
                if let Some(l) = self.logs.get_mut(&channel) {
                    l.msgs.retain(|m| !ids.contains(&m.id));
                    self.all();
                }
            }
            Ev::Reactors { all, message, emoji, users } => {
                if all {
                    self.who_known(message, &emoji, users.as_deref());
                }
                self.tip_known(message, emoji, users);
            }
            Ev::PieceHome(id, home) => self.piece_known(id, home),
            Ev::Reaction { ev, add } => {
                self.tip_changed(ev.message_id, &ev.emoji, ev.user_id, add);
                self.who_changed(ev.message_id, &ev.emoji, ev.user_id, add);
                let mine = ev.user_id == self.d.me.id;
                let count = |a: &App| {
                    let m = a.shown(ev.message_id)?;
                    Some(m.reactions.iter().find(|r| r.emoji == ev.emoji).map_or(0, |r| r.count))
                };
                let was = count(self);
                self.revise(ev.channel_id, ev.message_id, |m| react(m, &ev.emoji, mine, add));
                if let (Some(was), Some(now)) = (was, count(self)) {
                    self.roll(ev.message_id, &ev.emoji, was, now);
                }
            }
            Ev::NotReacted { ev, add, why } => {
                self.on_ev(Ev::Reaction { ev, add });
                self.say(why);
            }
            Ev::ReactionsCleared { channel, message, emoji } => {
                self.revise(channel, message, |m| {
                    m.reactions.retain(|r| emoji.as_ref().is_some_and(|e| *e != r.emoji))
                });
            }
            Ev::ReadFailed { channel, to, was, manual } => {
                if self.d.reads.get(&channel) != Some(&to) {
                    return;
                }
                self.d.reads.remove(&channel);
                if let Some(old) = was {
                    self.d.reads.insert(channel, old);
                }
                if manual && self.kept == channel {
                    self.kept = 0;
                    let mark = self.d.read_to(channel);
                    if let Some(log) = self.logs.get_mut(&channel) {
                        log.mark = mark;
                    }
                }
                self.say("Couldn't save the read mark. Try again.");
            }
            Ev::Ack(r) => {
                // The answer to an older one may come after more was read.
                if r.manual || r.last_message_id >= self.d.reads.get(&r.id).map_or(0, |o| o.0) {
                    self.d.reads.insert(r.id, (r.last_message_id, r.mention_count));
                    self.all();
                }
            }
            Ev::Typing { channel, guild, user, member } => {
                if let Some(m) = member {
                    self.on_ev(Ev::Members { guild, members: vec![*m], nonce: 0 });
                }
                if !self.d.users.contains_key(&user) {
                    self.ask_member(guild, user);
                }
                if user != self.d.me.id && !self.d.blocked(user) {
                    self.typing.retain(|t| (t.0, t.1) != (channel, user));
                    self.typing.push((channel, user, Instant::now() + Duration::from_secs(10)));
                    if channel == self.chan {
                        self.all();
                    } else {
                        self.dirty = self.dirty.union(&self.area_side);
                    }
                }
            }
            Ev::ChannelUp(c) => {
                for u in &c.recipients {
                    self.d.users.entry(u.id).or_insert_with(|| u.clone());
                }
                let id = c.id;
                self.put_channel(*c);
                self.unshut(id);
                self.check_entry();
                self.arrived();
                self.all();
            }
            Ev::Bond(id, r) => self.bonded(id, r),
            Ev::PinnedDms(pins) => {
                self.d.set_pins(pins);
                self.all();
            }
            Ev::Here(h) => {
                let mark = Mark::from(&h.presence);
                if self.told.marks.insert(h.user.id, mark) != Some(mark) && self.popup.is_some() {
                    self.all();
                }
                if self.d.friends.contains_key(&h.user.id) {
                    self.d.here.insert(h.user.id, h.presence);
                    let in_header =
                        self.fluxer()
                            && self.d.channels.get(&self.chan).is_some_and(|c| {
                                c.kind == 1 && c.recipients.first().is_some_and(|u| u.id == h.user.id)
                            });
                    if in_header {
                        self.dirty = self.dirty.union(&Rect::new(0, 0, self.size.0, self.px(self.metrics().header)));
                    }
                    if self.popup.is_none() {
                        self.dirty = self.dirty.union(&self.area_side).union(&self.area_right);
                    } else {
                        self.all();
                    }
                }
            }
            Ev::ThreadSync(t) => self.sync_threads(*t),
            Ev::Joined(id, m) => self.joined(id, m),
            Ev::ThreadPeople(t) => self.thread_people(*t),
            Ev::Fetched(c, msg, from) => self.fetched(*c, msg, from),
            Ev::Linked(c) => {
                self.shelf.keep_link(&c);
                self.put_channel(*c);
                self.lay.clear();
                self.all();
            }
            Ev::Threads { to, append, res } => self.threads_came(to, append, res),
            Ev::Posts { forum, res } => {
                if self.forum.as_ref().is_some_and(|f| f.id == forum) {
                    match res {
                        Ok(v) => self.took_posts(v),
                        Err(e) => self.say(e),
                    }
                    self.all();
                }
            }
            Ev::PostProgress(forum, pct) => self.post_progress(forum, pct),
            Ev::Posted(forum, res) => self.posted(forum, res),
            Ev::ChannelDel(id) => {
                self.d.pinned_dms.remove(&id);
                let gone = self.d.channels.remove(&id);
                self.d.channels.retain(|_, c| !c.is_thread() || c.parent_id != id);
                self.unshut(id);
                self.dismiss_missing_targets();
                let had_tabs = self.cfg.tabs.is_some();
                self.check_tabs();
                self.logs.remove(&id);
                self.shelf.forget_link(id);
                self.lay.forget(id);
                if self.chan != 0 && !self.d.channels.contains_key(&self.chan) {
                    // A closed chat can be reopened with its draft intact.
                    let closed = gone.as_ref().is_some_and(|c| c.kind == 1);
                    let up = gone.filter(|c| c.is_thread()).map_or(0, |c| c.parent_id);
                    self.stop_audio();
                    self.stash(if closed { id } else { 0 });
                    if closed {
                        self.cfg.last = 0;
                        self.cfg.been.remove(&0);
                        self.cfg.save();
                    }
                    if matches!(self.popup, Some(Popup::Topic { .. })) {
                        (self.popup, self.under) = (None, None);
                    }
                    self.pins_close();
                    self.chan = 0;
                    if had_tabs && self.cfg.last != 0 {
                        self.open(self.cfg.last);
                    } else if self.d.channels.contains_key(&up) {
                        self.open(up);
                    }
                }
                self.all();
            }
            Ev::GuildUp(g) => {
                let id = g.id;
                self.put_guild(*g);
                self.check_entry();
                self.order_guilds();
                self.arrived();
                self.lay.clear();
                // Fluxer sends servers that are slow to load after READY.
                let last = self.cfg.last;
                if self.chan == 0 && self.popup.is_none() && id != 0 && self.guild_of(last) == id {
                    self.open(last);
                }
                if self.guild_of(self.chan) == id {
                    self.catch_up();
                }
                self.all();
            }
            Ev::GuildProps { id, props } => {
                let large = props.large();
                if let Some(g) = self.d.guilds.iter_mut().find(|g| g.id == id) {
                    g.member_dms_disabled = props.member_dms_disabled().unwrap_or(g.member_dms_disabled);
                    if let Some(features) = props.features {
                        g.features = features;
                    }
                    g.mfa = props.mfa_level.map_or(g.mfa, |n| n > 0);
                    g.announcements_off = g.features.iter().any(|f| f == "ANNOUNCEMENT_CHANNELS_DISABLED");
                    (g.name, g.icon, g.banner) = (props.name, props.icon, props.banner);
                    if props.owner_id != 0 {
                        g.owner = props.owner_id;
                    }
                    g.level = props.default_message_notifications.unwrap_or(g.level);
                    g.large |= large;
                    g.nsfw = props.nsfw.unwrap_or(g.nsfw);
                    g.warning = props.content_warning_level;
                }
                self.strips_heal(id);
                self.check_entry();
                self.all();
            }
            Ev::MemberLeft(guild, user) => self.member_left(guild, user),
            Ev::GuildDel(id) => {
                self.d.guilds.retain(|g| g.id != id);
                self.d.channels.retain(|_, c| c.guild_id != id);
                let d = &self.d;
                self.logs.retain(|c, _| d.channels.contains_key(c));
                self.dismiss_missing_targets();
                let had_tabs = self.cfg.tabs.is_some();
                self.check_tabs();
                if self.place == Place::Guild(id) {
                    self.place = Place::Dms;
                }
                if self.chan != 0 && !self.d.channels.contains_key(&self.chan) {
                    self.stop_audio();
                    self.stash(0);
                    if matches!(self.popup, Some(Popup::Topic { .. })) {
                        (self.popup, self.under) = (None, None);
                    }
                    self.pins_close();
                    self.chan = 0;
                    if had_tabs && self.cfg.last != 0 {
                        self.open(self.cfg.last);
                    }
                }
                self.all();
            }
            Ev::RoleUp { guild, role } => {
                if let Some(g) = self.d.guilds.iter_mut().find(|g| g.id == guild) {
                    g.roles.insert(role.id, role);
                    self.group_thread();
                    self.lay.clear();
                    self.all();
                }
            }
            Ev::RoleDel { guild, role } => {
                if let Some(g) = self.d.guilds.iter_mut().find(|g| g.id == guild) {
                    g.roles.remove(&role);
                    for member in g.members.values_mut() {
                        member.roles.retain(|id| *id != role);
                    }
                    for c in self.d.channels.values_mut().filter(|c| c.guild_id == guild) {
                        c.permission_overwrites.retain(|o| o.id != role);
                    }
                    self.role_gone(guild, role);
                    self.group_thread();
                    self.lay.clear();
                    self.all();
                }
            }
            Ev::Emojis { guild, emojis } => {
                if let Some(g) = self.d.guilds.iter_mut().find(|g| g.id == guild) {
                    g.emojis = emojis;
                    self.all();
                }
            }
            Ev::Stickers { guild, stickers } => {
                if let Some(g) = self.d.guilds.iter_mut().find(|g| g.id == guild) {
                    g.stickers = stickers;
                    self.all();
                }
            }
            Ev::Members { guild, members, nonce } => {
                let asked = self.ask.answered(nonce);
                if let Some(g) = self.d.guilds.iter_mut().find(|g| g.id == guild) {
                    let mut new = false;
                    for m in members {
                        if !m.user.username.is_empty() && self.d.users.get(&m.user.id) != Some(&m.user) {
                            self.d.users.insert(m.user.id, m.user.clone());
                            new = true;
                        }
                        new |= g.meet(m.user.id, m);
                    }
                    // Whoever left the server isn't in the answer, but still has a name.
                    self.look_up(asked);
                    // Someone typing brings along who they are each time.
                    if !new {
                        return;
                    }
                    self.settle();
                    self.group_thread();
                    if guild == self.guild_of(self.chan) || self.popup.is_some() {
                        self.lay.clear();
                        // Not when a line was chosen: it would move away.
                        if self.search.as_ref().is_some_and(|s| s.focus && s.pick.unwrap_or(0) == 0) {
                            self.offer();
                        }
                        if self.awaiting_names && guild == self.guild_of(self.chan) {
                            let selected = self.comp.as_ref().filter(|c| c.sel > 0).map(|c| c.items[c.sel].clone());
                            self.complete();
                            if let (Some(c), Some(item)) = (&mut self.comp, selected) {
                                c.sel = c.items.iter().position(|i| *i == item).unwrap_or(0);
                            }
                        }
                        self.all();
                    }
                }
            }
            Ev::Settings(s) => {
                let shown = |s: &Settings| (s.status.clone(), s.custom_status.clone());
                let old = shown(&self.d.set);
                self.settings(*s);
                self.check_entry();
                if old != shown(&self.d.set) {
                    // Other people see what this connection says, not the setting.
                    let (status, doing) = (&self.d.set.status, self.d.set.custom_status.wire());
                    let d = json!({"status": status, "afk": false, "mobile": false, "custom_status": doing});
                    self.net.gateway(3, d);
                }
                self.all();
            }
            Ev::GuildSettings(s) => {
                self.d.gset.insert(s.guild_id, *s);
                self.all();
            }
            Ev::Passive { channels } => {
                for (c, last) in channels {
                    if let Some(c) = self.d.channels.get_mut(&c) {
                        c.last_message_id = c.last_message_id.max(last);
                    }
                }
                self.all();
            }
            Ev::KeptAll(k) => self.kept_all(*k),
            Ev::KeptOne { keep, res, said } => self.kept_one(&keep, res, said),
            Ev::Unkept(id, res) => match res {
                Ok(()) => {
                    self.favs_gone(&[id]);
                    self.say("Removed from favourites");
                }
                Err(e) => self.say(e),
            },
            Ev::FavEdited { asked, typed, res } => self.favorite_edited(asked, &typed, res),
            Ev::FavNew(f) => {
                self.stars.add(&f);
                self.all();
                self.on_ev(Ev::FavChanged);
            }
            Ev::FavGone(ids) => self.favs_gone(&ids),
            Ev::FavUpdated(items) => items.into_iter().for_each(|f| self.favorite_updated(f)),
            Ev::FavChanged => {
                if self.grid_query(Tab::Favs).is_some() {
                    self.fetch_grid(false);
                }
            }
            Ev::Messages { request, channel, at, res } => self.messages(request, channel, at, res),
            Ev::MemberList(e) => self.people_came(*e),
            Ev::Counts(c) => self.people_counted(c),
            Ev::Done(page, r) => self.done(page, r),
            Ev::Connections(r) => {
                if matches!(self.popup, Some(Popup::Settings { page: me::Page::Connections, .. })) && !self.cfg.streamer
                {
                    self.connections = Some(r);
                    self.all();
                }
            }
            Ev::ProfileBadges(r) => {
                if matches!(self.popup, Some(Popup::Settings { page: me::Page::ProfileBadges, .. }))
                    && !self.cfg.streamer
                {
                    self.profile_badges = Some(r);
                    self.all();
                }
            }
            Ev::Apps(r) => {
                if matches!(self.popup, Some(Popup::Settings { page: me::Page::Apps, .. })) {
                    self.grants = Some(r);
                    self.all();
                }
            }
            Ev::SignedIn(r) => {
                self.devices = Some(r);
                self.all();
            }
            Ev::Case { guild, user, joined, past } => self.case_came(guild, user, joined, past),
            Ev::ReportFlow(at, result) => self.report_flow(at, result),
            Ev::Reported(at, result) => self.reported(at, result),
            Ev::Judged { text, undo } => self.judged(text, undo),
            Ev::Watched(news) => self.mod_news(news),
            Ev::Mods(got) => self.mod_got(*got),
            Ev::People { guild, have, rows } => self.members_came(guild, have, rows),
            Ev::AdminRows { guild, page, rows } => {
                let top = self.popup.as_mut().filter(|p| p.stays());
                if let Some(Popup::Admin(a)) = top.or(self.under.as_deref_mut()) {
                    if (a.guild, a.page) == (guild, page) && !a.editing_section() {
                        a.rows = Some(match (a.rows.take(), rows) {
                            (Some(Ok(Rows::Log(old))), Ok(Rows::Log(new))) => Ok(Rows::Log(old.join(new))),
                            (_, rows) => rows,
                        });
                        self.all();
                    }
                }
            }
            Ev::Gift(code, reply) => self.gift_known(code, reply),
            Ev::InviteReply(r) => self.invite_reply(r),
            Ev::Invited(link) => {
                self.copy(&link);
                self.done(self.admin_page().filter(|(_, p)| *p == Page::Invites), Ok("Invite link copied."));
            }
            Ev::Desk(guild, news) => self.desk_news(guild, *news),
            Ev::Guests(guild, q, r) => self.guests(guild, &q, r),
            Ev::Expression(pick, sticker, many, name, data) => {
                self.upload_expression(pick, &name, &data, sticker, many)
            }
            Ev::Crop(news) => self.crop_news(*news),
            #[cfg(target_os = "linux")]
            Ev::CameraChoices { no, request, allow, got } => self.camera_choices(no, request, allow, got),
            #[cfg(target_os = "linux")]
            Ev::Background(got) => self.background_came(got),
            Ev::Me(r, say) => self.me_came(r, say),
            Ev::MineHere(guild, r, say) => self.here_came(guild, r, say),
            Ev::HereSaved(guild, r) => self.here_saved(guild, r),
            Ev::Unshown(no) => self.upload_gone(no),
            Ev::Own(own) => {
                self.standing = *own;
                self.all();
            }
            Ev::UserUp(u) => self.user_up(*u),
            Ev::Note(n) => self.note_came(n),
            Ev::Answered(id, got) => self.answered(id, got),
            Ev::Pins(now, res) => self.pins_came(now, res),
            Ev::Found { key, page, res } => {
                if let Ok(f) = &res {
                    for m in &f.messages {
                        self.learn(m);
                        self.ask_named(m, 0);
                    }
                }
                let mut threads = vec![];
                let Some(s) = self.search.as_mut().filter(|s| s.key == key && s.page == page) else {
                    return;
                };
                s.busy = false;
                if std::mem::take(&mut s.again) {
                    s.hits.clear();
                    self.lay.found_changed();
                }
                if std::mem::take(&mut s.turned) {
                    s.scroll = 0.0;
                    self.motion.stop_wheel();
                }
                match res {
                    Ok(f) if f.indexing => {
                        s.error = Some("Fluxer is still indexing older messages. Try again in a minute.".into())
                    }
                    Ok(f) => {
                        s.total = f.total;
                        let have: HashSet<Id> = s.hits.iter().map(|m| m.id).collect();
                        s.hits.extend(
                            f.messages
                                .into_iter()
                                .filter(|m| !have.contains(&m.id) && self.d.gate(m.channel_id).is_none()),
                        );
                        s.hits.iter_mut().for_each(|m| m.thread = None);
                        threads = f.threads;
                        if page == 1 {
                            self.shelf.keep_found(key, s.hits.clone(), s.total);
                        }
                    }
                    Err(e) => s.error = Some(e),
                }
                threads.into_iter().for_each(|t| self.put_channel(t));
                self.all();
            }
            Ev::Sent { nonce, res } => self.sent(&nonce, res),
            Ev::Progress { nonce, pct } => self.progress(&nonce, pct),
            Ev::Failed(e) => self.say(e),
            Ev::Poll(n) => self.poll_news(n),
            Ev::Gifs { q, res } => {
                if self.grid_query(Tab::Gifs) == Some(q) {
                    self.grid_busy = false;
                    match res {
                        Ok(g) => self.gifs = g,
                        Err(e) => self.say(e),
                    }
                    self.all();
                }
            }
            Ev::Favs { q, append, res } => {
                if self.grid_query(Tab::Favs) == Some(q) {
                    self.grid_busy = false;
                    match res {
                        Ok((v, next)) => {
                            v.iter().for_each(|f| self.stars.add(f));
                            if !append {
                                self.favs.clear();
                            }
                            self.favs.extend(v);
                            self.fav_next = next;
                        }
                        Err(e) => self.say(e),
                    }
                    self.all();
                }
            }
            Ev::CardReply(r) => self.card_reply(r),
            Ev::Profile { user, guild, res } => {
                if let Ok(p) = &res {
                    self.shelf.keep_profile(user, guild, p.clone());
                    self.d.users.insert(user, p.user.clone());
                    let g = self.d.guilds.iter_mut().find(|g| g.id == guild);
                    if let (Some(g), Some(m)) = (g, &p.guild_member) {
                        g.meet(user, m.clone());
                        self.lay.clear();
                    }
                }
                let top = self.popup.as_mut().filter(|p| matches!(p, Popup::Profile(_)));
                if let Some(Popup::Profile(s)) = top.or(self.under.as_deref_mut()) {
                    if s.user == user {
                        // What was on show already is only brought up to date.
                        let new = s.data.is_none();
                        s.data = Some(res);
                        if new {
                            self.card_fills();
                        }
                    }
                }
                self.ask_standing();
                self.all();
            }
            Ev::CommandDm(from, c, text) => {
                let id = c.id;
                self.on_ev(Ev::ChannelUp(c));
                self.send_direct(from, id, text);
            }
            Ev::Direct(c) => {
                let id = c.id;
                self.on_ev(Ev::ChannelUp(c));
                self.place = Place::Dms;
                self.open(id);
            }
            Ev::Frame(r) => {
                if let Some(key) = self.imgs.ready(r) {
                    for &(_, area) in self.anims.iter().filter(|a| a.0 == key) {
                        self.dirty = self.dirty.union(&area);
                    }
                }
            }
            Ev::Image(key, img) => {
                self.tone_came(key, img.as_ref());
                let area = self.imgs.insert(key, img);
                self.dirty = self.dirty.union(&area);
            }
            Ev::GifRetry(key, img) => {
                let area = self.imgs.insert_retry(key, img);
                self.dirty = self.dirty.union(&area);
            }
            Ev::Shrunk(key, req, img) => {
                let area = self.imgs.insert_preview(key, req, img);
                self.dirty = self.dirty.union(&area);
            }
            Ev::VerifyPaste(at, text) => self.verify_paste(at, text),
            Ev::Clipboard(Clip::Text(t)) if matches!(self.popup, Some(Popup::Verify(_))) => {
                drop(zeroize::Zeroizing::new(t));
            }
            Ev::Input(target, ev) => {
                if self.input_target() == target {
                    self.on_ev(*ev);
                } else if self.screen == Screen::Main {
                    self.say("The destination changed. Paste or attach again.");
                }
            }
            Ev::Clipboard(_) if matches!(self.popup, Some(Popup::Verify(_))) => {}
            Ev::Clipboard(Clip::Text(t)) => self.pasted(&t),
            Ev::Clipboard(Clip::File { name, data }) => {
                self.accept_file(name, crate::upload::Source::Memory(Arc::new(data)))
            }
            Ev::LargeFile(name, data) => self.accept_file(name, data),
            Ev::Drag(d) => self.file_drag(d),
            Ev::Misplaced(old, e) => self.misplaced(old, e),
            Ev::Preview { id, got, large } => self.previewed(id, got, large),
            #[cfg(target_os = "macos")]
            Ev::MacEdit(key) => {
                if self.focused {
                    self.key(KeyIn { k: K::Char, text: key.into(), ctrl: true, shift: false, alt: false });
                }
            }
            Ev::Tray(command) => {
                use crate::os::tray::Command;
                match command {
                    Command::Quit => self.quit = true,
                    Command::Mute | Command::Deafen => self.hush_self(command == Command::Deafen),
                    Command::Open | Command::Changed => {}
                }
            }
            Ev::Notice(n) => self.clicked_notice(n),
            Ev::MessageCue(n) => self.message_cue(n),
            Ev::ReplyNotice(n, text) => self.reply_notice(n, text),
            Ev::Launch(link) => {
                if self.screen != Screen::Main || !crate::os::instance::link(&link) {
                    return;
                }
                // A desktop launch must not replace a form or change where typing goes.
                if self.popup.is_some() {
                    return self.say("Close the dialog and open the link again.");
                }
                if self.only_moves(&link) {
                    return self.follow_link(&link);
                }
                let items = vec![("Open this Fluxer link?".into(), Act::Url(link)), ("Cancel".into(), Act::Close)];
                self.menu_scroll = 0.0;
                self.popup = Some(Popup::Menu { x: self.size.0 / 3, y: self.size.1 / 3, items });
                self.keyboard_start();
                self.all();
            }
        }
    }

    fn accept_file(&mut self, name: String, data: crate::upload::Source) {
        if matches!(self.popup, Some(Popup::Profile(_))) {
            return self.say("Open the direct chat to attach files.");
        }
        match self.no_files() {
            Some(why) => self.say(why),
            None => self.add_file(name, data),
        }
        self.all();
    }

    fn put_guild(&mut self, g: GuildIn) {
        if g.unavailable {
            return;
        }
        let (threads, large) = (g.threads.is_some(), g.properties.large());
        let mut who = g.members;
        if let Some(v) = g.voice_states {
            self.d.voices.retain(|_, v| v.guild_id != g.id);
            crate::trace::note(|| format!("voice: everyone in /guilds/{} again, {} connections", g.id, v.len()));
            for mut v in v {
                v.guild_id = g.id;
                if let Some(mut m) = v.member.take() {
                    m.user.id = v.user_id;
                    who.push(*m);
                }
                self.d.heard_of(v);
            }
            self.viewers_changed();
        }
        self.d.stages.retain(|c, _| self.d.channels.get(c).is_some_and(|c| c.guild_id != g.id));
        self.d.put_stages(g.stage_instances, g.stage_counts);
        let mut channels = g.channels;
        channels.extend(g.threads.into_iter().flatten());
        let new: HashSet<Id> = channels.iter().map(|c| c.id).collect();
        // Threads this doesn't mention are either archived or not followed.
        self.d.channels.retain(|_, c| c.guild_id != g.id || threads && c.is_thread() && new.contains(&c.parent_id));
        for c in self.d.channels.values_mut().filter(|c| c.guild_id == g.id && !c.archived()) {
            c.member = None;
        }
        for mut c in channels {
            c.guild_id = g.id;
            let id = c.id;
            self.d.channels.insert(id, c);
            self.unshut(id);
        }
        let current = self.voice.call.as_ref().is_some_and(|c| c.guild == g.id);
        let old = self.d.guilds.iter().position(|o| o.id == g.id);
        let joined = iso_secs(&g.joined_at).map(first_id).or(old.map(|i| self.d.guilds[i].joined)).unwrap_or(Id::MAX);
        let mut members = old.map(|i| std::mem::take(&mut self.d.guilds[i].members)).unwrap_or_default();
        for m in who {
            if !m.user.username.is_empty() {
                self.d.users.insert(m.user.id, m.user.clone());
            }
            members.insert(m.user.id, m.into());
        }
        let was = old.map(|i| (self.d.guilds[i].level, self.d.guilds[i].large)).unwrap_or_default();
        let id = g.id;
        let g = Guild {
            id: g.id,
            owner: g.properties.owner_id,
            nsfw: g.properties.nsfw.unwrap_or_default(),
            warning: g.properties.content_warning_level,
            announcements_off: g.properties.features.iter().flatten().any(|f| f == "ANNOUNCEMENT_CHANNELS_DISABLED"),
            member_dms_disabled: g.properties.member_dms_disabled().unwrap_or_default(),
            features: g.properties.features.unwrap_or_default(),
            mfa: g.properties.mfa_level.unwrap_or_default() > 0,
            name: g.properties.name,
            icon: g.properties.icon,
            banner: g.properties.banner,
            roles: g.roles.into_iter().map(|r| (r.id, r)).collect(),
            emojis: g.emojis,
            stickers: g.stickers,
            members,
            threads,
            joined,
            level: g.properties.default_message_notifications.unwrap_or(was.0),
            large: was.1 || g.member_count > 250 || large,
            count: g.online_count.map(|n| (n, g.member_count)),
        };
        match old {
            Some(i) => self.d.guilds[i] = g,
            None => {
                self.d.guilds.push(g);
                self.order_guilds();
            }
        }
        if current {
            self.refresh_quality();
        }
        self.strips_heal(id);
        self.check_watch();
    }

    fn settings(&mut self, mut s: Settings) {
        if let Some(p) = Prefs::parse(&s.synced_preferences) {
            // Once saved, a later revocation from another client must take effect.
            self.d.accepted.retain(|g| !p.agreed.contains(g));
            self.d.prefs = p;
            self.rank_reactions();
        }
        self.d.prefs_raw = std::mem::take(&mut s.synced_preferences);
        self.d.set = s;
        self.status_at = self.status_wake();
        self.order_guilds();
    }

    fn ready(&mut self, mut r: Ready) {
        self.stop_translating();
        self.account_came(&r.user);
        self.typing.clear();
        self.offline = None;
        self.stars = Kept::default();
        let limits = &self.net.http.limits;
        self.standing = std::mem::take(&mut r.own);
        self.voice.traits = r.traits.clone();
        self.max_recording = crate::attach::limit(limits, &r.traits, "max_voice_message_duration", 1200);
        let max_file = crate::attach::max_size(limits, &r.traits);
        let picture_limit =
            crate::attach::limit(limits, &r.traits, "avatar_max_size", 10 << 20).min(crate::attach::HUGE) as usize;
        let max_group = crate::attach::limit(limits, &r.traits, "max_group_dm_recipients", crate::group::MOST) as usize;
        let max_message = crate::attach::limit(limits, &r.traits, "max_message_length", 2000);
        // An instance that names no limits is taken to have none.
        let global_emoji =
            limits.is_null() || crate::attach::limit(limits, &r.traits, "feature_global_expressions", 0) > 0;
        let mut old = std::mem::replace(
            &mut self.d,
            Data {
                me: r.user.clone(),
                max_file,
                picture_limit: Some(picture_limit),
                max_message,
                max_group,
                global_emoji,
                ..Default::default()
            },
        );
        self.d.streamer = self.cfg.streamer;
        if old.me.id != self.d.me.id {
            self.logs.clear();
            self.forums.clear();
            self.shelf = Default::default();
            if old.me.id != 0 {
                // A different account signed in after the session ended.
                self.leave();
                self.stop_audio();
                self.recorder = None;
                self.stash(0);
                self.drafts.clear();
                self.drafts_read = false;
                self.drafts_written.clear();
                self.pending.clear();
                self.posting.clear();
                self.file_text = Default::default();
                self.listening = Default::default();
                self.polls = Default::default();
                (self.popup, self.under, self.modview) = (None, None, None);
                (self.edits, self.devices) = (None, None);
                (self.confirmed, self.grants, self.connections) = (None, None, None);
                self.profile_badges = None;
                self.zone_pending = None;
                (self.favs, self.fav_next) = (Vec::new(), None);
                (self.search, self.forum, self.sel, self.picks, self.comp, self.flash) =
                    (None, None, None, None, None, None);
                (self.arriving, self.crop_pending, self.large, self.keyboard) = (None, None, None, None);
                self.invites.clear();
                self.gifts.clear();
                self.revealed.clear();
                self.lay.expanded.clear();
                self.cool.clear();
                self.slow_shown.clear();
                self.undo.clear();
                (self.kept, self.ack_at, self.hush, self.status_at, self.counted) = (0, None, None, None, None);
                (self.place, self.chan, self.cfg.last) = (Place::Dms, 0, 0);
                self.cfg.been.clear();
                self.cfg.reacted.clear();
                self.trail.clear();
                self.at = 0;
            }
            old = Data::default();
        }
        self.d.dms_disabled = self.net.http.dms_disabled;
        self.polls.session = r.session_id;
        // After a lost connection nobody turns into a stranger.
        self.d.recent_emoji = old.recent_emoji;
        self.d.accepted = old.accepted;
        self.d.users = old.users;
        for u in r.users.into_iter().chain([r.user]) {
            self.d.users.insert(u.id, u);
        }
        for g in r.guilds {
            self.put_guild(g);
        }
        for g in old.guilds {
            if let Some(new) = self.d.guilds.iter_mut().find(|n| n.id == g.id) {
                // The next count can be a minute away.
                new.count = new.count.or(g.count);
                for (u, m) in g.members {
                    new.members.entry(u).or_insert(m);
                }
            }
        }
        self.d.set_pins(r.pinned_dms);
        for c in r.private_channels {
            for u in &c.recipients {
                self.d.users.entry(u.id).or_insert_with(|| u.clone());
            }
            self.d.channels.insert(c.id, c);
        }
        self.d.friends = r.relationships.into_iter().map(|r| (r.id, r)).collect();
        self.told = Default::default();
        self.told.marks = r.presences.iter().map(|h| (h.user.id, Mark::from(&h.presence))).collect();
        let near = r.presences.into_iter().filter(|h| self.d.friends.contains_key(&h.user.id));
        self.d.here = near.map(|h| (h.user.id, h.presence)).collect();
        self.d.notes = r.notes;
        self.d.reads = r.read_states.into_iter().map(|r| (r.id, (r.last_message_id, r.mention_count))).collect();
        self.d.gset = r.user_guild_settings.into_iter().map(|s| (s.guild_id, s)).collect();
        self.settings(r.user_settings);
        self.d.hosts = self.net.http.hosts.clone();
        self.screen = Screen::Main;
        self.sync_zone();
        // Messages may have been missed, so history is fetched again.
        let d = &self.d;
        self.logs.retain(|c, l| d.channels.contains_key(c) && l.doubt());
        self.shelf.renew();
        self.refresh_bookmarks();
        self.people = None;
        self.mod_stale();
        self.forum_anew();
        self.asked.clear();
        self.ask = Asker::default();
        self.lay.clear();
        self.check_tabs();
        let want = if self.chan != 0 { self.chan } else { self.cfg.last };
        // Everything in the composer waits under its channel while that reopens.
        if self.chan != 0 {
            self.stash(self.chan);
        }
        self.load_drafts();
        // What was recorded in this channel outlives a lost connection.
        let recorder = self.recorder.take();
        self.stop_audio();
        self.chan = 0;
        if self.d.channels.contains_key(&want) {
            self.open(want);
            self.recorder = recorder.filter(|_| self.chan == want);
        } else if want != 0 {
            // Perhaps a thread that isn't followed.
            self.fetch_thread(want, 0, true);
        }
        self.check_entry();
        self.rejoin();
        self.ask_standing();
        if let Some(n) = self.bound.take().filter(|n| self.ours(n)) {
            self.clicked_notice(n);
        }
        self.all();
        crate::give_back_memory();
    }

    fn messages(&mut self, request: u64, channel: Id, at: At, res: Result<Vec<Message>, String>) {
        let Some(log) = self.logs.get_mut(&channel).filter(|l| l.want == Some(request)) else { return };
        log.loading = false;
        log.want = None;
        match res {
            Ok(mut v) => {
                v.sort_by_key(|m| m.id);
                v.dedup_by_key(|m| m.id);
                if v.iter().any(|m| m.id == 0 || m.channel_id != channel || m.author.id == 0) {
                    log.error = Some(at);
                    return self.all();
                }
                if let At::Day(start, end) = at {
                    if channel != self.chan {
                        return;
                    }
                    if !v.first().is_some_and(|m| (start..end).contains(&m.id)) {
                        return self.say("No messages on that date.");
                    }
                }
                let mut log = std::mem::take(log);
                if channel == self.chan && !matches!(at, At::Before(_)) {
                    // A fresh page can replace edited messages or leave them out altogether.
                    for m in &log.msgs {
                        if matches!(at, At::After(id) if m.id <= id) {
                            continue;
                        }
                        if self.translations.has(m.id) {
                            self.lay.forget(m.id);
                        }
                        self.translations.forget(m.id);
                    }
                }
                // The newest message of before, which may be gone by now.
                let old = if matches!(at, At::Before(_) | At::After(_)) { None } else { log.old.take() };
                if old.is_some() && channel == self.chan {
                    self.lay.clear();
                }
                self.take_threads(channel, v.iter_mut());
                let full = v.len() >= PAGE;
                log.loaded = true;
                for m in &v {
                    self.learn(m);
                }
                self.links_seen(v.iter().map(Message::displayed));
                let end = self.d.channels.get(&channel).map_or(0, |c| c.last_message_id);
                let back = log.newer;
                match at {
                    At::Newest => {
                        // Messages that arrived while this was on its way.
                        let last = v.last().map_or(0, |m| m.id).max(old.unwrap_or(0));
                        v.extend(std::mem::take(&mut log.msgs).into_iter().filter(|m| m.id > last));
                        log.msgs = v;
                        log.more = full;
                        log.newer = false;
                        if let (Some(l), Some(c)) = (log.msgs.last(), self.d.channels.get_mut(&channel)) {
                            c.last_message_id = c.last_message_id.max(l.id);
                        }
                    }
                    At::Before(id) => {
                        v.retain(|m| m.id < id);
                        log.more = full && !v.is_empty();
                        v.append(&mut log.msgs);
                        log.msgs = v;
                    }
                    At::After(id) => {
                        v.retain(|m| m.id > id);
                        // What came meanwhile is in the page, or after it.
                        let i = log.msgs.partition_point(|m| m.id <= id);
                        let after = log.msgs.split_off(i);
                        if !full {
                            let last = v.last().map_or(id, |m| m.id);
                            v.extend(after.into_iter().filter(|m| m.id > last));
                        }
                        // One more look for what came while this was on its way.
                        let last = v.last().map_or(id, |m| m.id);
                        log.newer = full && !v.is_empty() || last < std::mem::take(&mut log.missed);
                        if log.scroll > 0.0 || back {
                            log.grew.extend(v.iter().map(|m| m.id));
                        }
                        log.msgs.append(&mut v);
                    }
                    At::Day(..) => {
                        let first = v[0].id;
                        self.lay.jump = Some((first, None));
                        self.flash = Some((first, Instant::now() + Duration::from_secs(3)));
                        log.grew.clear();
                        log.more = true;
                        log.newer = full || v.last().is_some_and(|m| m.id < end);
                        log.msgs = v;
                    }
                    At::Around(id) | At::Unread(id) | At::Return(id, _) => {
                        log.more = true;
                        log.newer = v.last().is_some_and(|m| m.id < end);
                        log.grew.clear();
                        if channel == self.chan {
                            let unread = matches!(at, At::Unread(_));
                            let near = v.iter().find(|m| if unread { m.id > id } else { m.id == id });
                            if let Some(m) = near {
                                let offset = if let At::Return(_, y) = at { Some(y) } else { None };
                                self.lay.jump = Some((m.id, offset));
                                if unread {
                                    self.flash = Some((m.id, Instant::now() + Duration::from_secs(3)));
                                }
                            } else {
                                self.say("That message is gone.");
                            }
                        }
                        log.msgs = v;
                    }
                }
                let late = !log.newer && log.msgs.last().is_some_and(|m| m.id < log.missed);
                log.missed = if log.newer { log.missed } else { 0 };
                // Slow mode still holds for what was sent before nyxr started.
                if at == At::Newest {
                    let me = self.d.me.id;
                    let mine = log.msgs.iter().rev().find(|m| m.author.id == me && matches!(m.kind, 0 | 19));
                    if let Some(id) = mine.map(|m| m.id) {
                        self.cool_from(channel, crate::now() - crate::model::unix_secs(id));
                    }
                }
                self.logs.insert(channel, log);
                if late && channel == self.chan {
                    self.catch_up();
                }
                self.poll_loaded(channel);
            }
            Err(_) => log.error = Some(at),
        }
        self.ask_members(channel);
        self.spare_logs();
        self.want_ack();
        self.tidy_at = Some(Instant::now() + Duration::from_secs(4));
        self.all();
    }

    fn created(&mut self, mut m: Message) {
        self.learn(&m);
        self.mod_wrote(&m);
        if m.channel_id == self.chan {
            // The author came along, those mentioned or answered didn't.
            self.ask_named(&m, 1);
        }
        let has_thread = m.thread.is_some();
        self.take_threads(m.channel_id, std::iter::once(&mut m));
        self.links_seen(std::iter::once(m.displayed()));
        let (id, chan) = (m.id, m.channel_id);
        let mine = m.author.id == self.d.me.id;
        let typing_before = self.typing.len();
        self.typing.retain(|t| (t.0, t.1) != (chan, m.author.id));
        let typing_changed = self.typing.len() != typing_before;
        if let Some(n) = m.nonce.as_str().filter(|_| mine) {
            self.pending.retain(|p| p.nonce != n);
        }
        // The send reply and its gateway echo can arrive in either order.
        if mine && self.logs.get(&chan).is_some_and(|l| l.msgs.iter().any(|old| old.id == id)) {
            return;
        }
        if mine && matches!(m.kind, 0 | 19) {
            self.d.sent_emoji(&m.content);
            m.saved.get_or_insert(false);
            self.cool_from(chan, 0);
        }
        let blocked = self.d.blocked(m.author.id);
        let ping = !mine && !blocked && self.d.pings_me(&m);
        if ping {
            self.mention_came(&m);
        }
        if !mine && !blocked {
            self.unread_came(&m);
        }
        let was_unread = self.d.unread(chan);
        let Some(c) = self.d.channels.get_mut(&chan) else { return };
        let before = c.last_message_id;
        c.last_message_id = before.max(id);
        if c.is_thread() && id != chan && (!mine || id > before) {
            c.message_count += 1;
            self.lay.forget(chan);
        }
        let c = c.clone();
        let caught_up = before <= self.d.read_to(chan);
        let pings = self.d.tally(id, chan, mine, ping || c.is_dm() && !blocked);
        // What blocked people write is as good as read, unless more is new.
        let skip = blocked && caught_up && pings == 0;
        if skip {
            self.ack(chan);
        }
        let looking = self.reading_chat() && self.chan == chan;
        if self.cfg.notify && !self.cfg.streamer && !looking && self.d.calls_for(&m, &c, ping) {
            if self.headless {
                self.cue(crate::voice::Cue::Message);
            } else {
                self.notify(&m, &c);
            }
        }
        let mut back = false;
        if let Some(log) = self.logs.get_mut(&chan).filter(|l| l.loaded || l.loading || mine) {
            // Read up to here: what comes while nobody looks is new.
            if !mine && !blocked && caught_up && (!looking || log.scroll > 0.0) {
                (log.mark, log.told) = (before, false);
            } else if mine || skip && log.mark >= before {
                // Whoever answers has seen what was new.
                log.mark = id;
            }
            let away = log.scroll > 0.0 && !mine && (self.chan == chan || log.msgs.len() <= 150);
            // Nothing moves for someone reading further up, but the end of the
            // channel isn't kept without limit.
            log.newer |= away && log.msgs.len() >= MOST;
            if log.newer {
                // The end of the channel isn't loaded; it is fetched on the way back.
                log.missed = id;
                back = mine && self.chan == chan;
            } else if !log.msgs.iter().any(|x| x.id == id) {
                if away {
                    log.grew.push(id);
                } else {
                    log.scroll = 0.0;
                    log.grew.clear();
                    // An older page on its way belongs before the oldest of these.
                    if log.msgs.len() > 150 && !log.loading {
                        for old in log.msgs.drain(..log.msgs.len() - 80) {
                            if chan == self.chan {
                                self.translations.forget(old.id);
                            }
                            self.lay.forget(old.id);
                        }
                        log.more = true;
                    }
                }
                let i = log.msgs.partition_point(|old| old.id < id);
                log.msgs.insert(i, m);
            }
        }
        self.spare_logs();
        if back {
            self.act(Act::Bottom);
        }
        if looking {
            self.want_ack();
        }
        // Only repaint what this message can actually change.
        let full = self.screen != Screen::Main
            || self.popup.is_some()
            || self.tip.is_some()
            || self.search.is_some()
            || self.modview.is_some()
            || self.in_forum()
            || c.is_thread()
            || has_thread
            || back
            || self.area_msgs.empty();
        if full {
            self.all();
        } else if chan == self.chan {
            self.dirty = self.dirty.union(&self.area_msgs);
            if mine || typing_changed {
                self.dirty = self.dirty.union(&self.lay.draft);
            }
            // Chats are listed by their last message.
            if typing_changed || !looking || mine || c.is_dm() {
                if self.cfg.tabs.is_some() {
                    self.all();
                } else {
                    self.dirty = self.dirty.union(&self.area_side).union(&self.area_rail);
                }
            }
        } else if !was_unread || ping || c.is_dm() || typing_changed || mine {
            if self.cfg.tabs.is_some() {
                self.all();
            } else {
                self.dirty = self.dirty.union(&self.area_rail).union(&self.area_side);
            }
        }
    }

    /// Tells about something that is not a message.
    pub fn tell(&self, title: &str, body: &str) {
        if self.d.set.status != "dnd" {
            self.toast(title.into(), body, 0, None, false);
        }
    }

    fn notify(&mut self, m: &Message, c: &Channel) {
        let title = crate::notify::heading(&self.d, m, c);
        let body = crate::notify::preview(&self.d, m, self.cfg.preview, &self.cfg.display);
        let sound = self.notice_sounds();
        self.toast(title, &body, c.id, Some(m), sound);
    }

    /// Whether the next notification makes a sound.
    pub(crate) fn notice_sounds(&mut self) -> bool {
        self.cfg.message_sounds
            && self.cfg.sound_volume > 0
            && (!crate::os::SYSTEM_SOUND || self.sounds.due(crate::voice::Cue::Message, Instant::now()))
    }

    /// Tells about a call that rings.
    pub fn ring_notice(&self, who: &str, chan: Id) {
        self.toast(format!("{who} is calling"), "", chan, None, false);
    }

    /// A desktop notification. A click opens the message or the call.
    fn toast(&self, title: String, body: &str, chan: Id, msg: Option<&Message>, sound: bool) {
        let message = msg.map_or(0, |m| m.id);
        let can_reply = message != 0 && self.can_reply_from_notice(chan);
        let notice = crate::notify::Notice {
            server: self.notice_server(),
            account: self.d.me.id,
            chan,
            message,
            read: false,
            can_reply,
        };
        self.show_notice(
            title,
            body,
            notice,
            sound,
            self.net.lifetime(),
            #[cfg(target_os = "android")]
            msg.and_then(|m| self.avatar_url(&m.author, m.guild_id, 128))
                .map(|url| (self.net.http.origin.clone(), url)),
        );
    }

    /// Shows it, if the account it is about is still connected by then.
    pub(crate) fn show_notice(
        &self,
        title: String,
        body: &str,
        notice: crate::notify::Notice,
        sound: bool,
        alive: std::sync::Weak<()>,
        #[cfg(target_os = "android")] face: Option<(String, String)>,
    ) {
        if self.headless || !self.cfg.notify || self.cfg.streamer {
            return;
        }
        let title = text::line(&title).into_owned();
        let body: String = text::line(body).chars().take(200).collect();
        #[cfg(target_os = "android")]
        if alive.strong_count() != 0 {
            let sound = if notice.message == 0 && notice.chan != 0 {
                self.cfg.call_sounds && self.cfg.sound_volume > 0
            } else {
                sound
            };
            crate::os::notify(&title, &body, notice, face, sound);
        }
        #[cfg(not(target_os = "android"))]
        self.desktop_notice(title, body, notice, sound, alive);
    }

    #[cfg(not(target_os = "android"))]
    fn desktop_notice(
        &self,
        title: String,
        body: String,
        notice: crate::notify::Notice,
        sound: bool,
        alive: std::sync::Weak<()>,
    ) {
        let tx = self.net.desktop.clone();
        // While it waits for a click it takes a process and a thread. With many, the
        // rest is only shown.
        let waits = Waits::new();
        crate::net::spawn("notify", move || {
            if crate::os::quiet() || alive.strong_count() == 0 {
                return;
            }
            if sound && !crate::os::SYSTEM_SOUND {
                tx(Ev::MessageCue(notice));
            }
            let clicked = crate::os::notify(&title, &body, notice, waits.is_some(), sound);
            drop(waits);
            if let Some(event) = clicked.filter(|_| notice.chan != 0) {
                tx(event);
            }
        });
    }

    // ---- actions ----

    pub fn act(&mut self, a: Act) {
        self.hint_drop();
        self.stop_wheel();
        self.menu_scroll = 0.0;
        let leaves = matches!(
            a,
            Act::Open(_)
                | Act::Goto(..)
                | Act::View(_)
                | Act::Switcher
                | Act::Drafts
                | Act::Settings(_)
                | Act::Profile(_)
                | Act::FullProfile(_)
                | Act::Viewer(_)
                | Act::Friends(_)
                | Act::Threads(..)
                | Act::Picker(..)
                | Act::Search
                | Act::SearchField
                | Act::Message(_)
                | Act::Inbox(crate::inbox::Do::Open | crate::inbox::Do::OpenLeft | crate::inbox::Do::Visit(..))
                | Act::Mod(crate::modview::Do::Show(..))
        );
        if leaves {
            self.crop_pending = None;
        }
        if leaves && self.desk_stays() {
            return;
        }
        let closes =
            matches!(self.popup, Some(Popup::Menu { .. })) && !matches!(a, Act::PickStream(_) | Act::Overview(_));
        if closes {
            self.popup = None;
        }
        let full = matches!(a, Act::FullProfile(_));
        if matches!(a, Act::Reply(_) | Act::Edit(_) | Act::Editor(..)) {
            self.mod_keys(false);
        }
        match a {
            Act::Block | Act::Row | Act::Volume(_) => {}
            Act::AgeMenu(id) => self.age_menu(id),
            Act::AcceptEntry => self.accept_entry(),
            Act::Join(_) | Act::Call(_) | Act::RingMenu(_) | Act::RingPerson(..) if !self.net.http.voice => {
                self.say("Calls are off on this server.")
            }
            Act::Voice(id) if self.ask_entry(id, Act::Voice(id)) => {}
            Act::Voice(id) => {
                self.open(id);
                if self.net.http.voice && self.d.can_in(id, 20) {
                    self.join(id);
                }
            }
            Act::Join(id) => self.join(id),
            Act::Audience(id) => self.audience_open(id),
            Act::Topic => self.popup = Some(Popup::Topic { scroll: 0.0 }),
            Act::Call(id) => self.call(id),
            Act::RingMenu(id) => self.ring_menu(id),
            Act::RingPerson(id, u, stop) => self.ring_person(id, u, stop),
            Act::Leave => self.leave(),
            Act::Mute => self.hush_self(false),
            Act::Deafen => self.hush_self(true),
            Act::Ignore => self.ignore(),
            Act::Camera => self.choose_camera(),
            Act::UseCamera(chan, no, device) => self.start_camera(chan, no, device),
            Act::CameraOff => self.stop_camera(),
            Act::Cameras => self.show_cameras(),
            Act::CallGrid => self.call_grid(),
            Act::OverviewMenu => self.overview_menu(),
            Act::Overview(c) => self.overview_set(c),
            Act::Tile(i) => self.select_tile(i),
            Act::PageOfCameras(page) => self.camera_page(page),
            Act::ShareScreen => self.choose_share(),
            Act::ShareHeight(no, value) => self.share_setting(no, true, value),
            Act::ShareRate(no, value) => self.share_setting(no, false, value),
            Act::StartShare(sound, chan, no) => self.share_screen(sound, chan, no),
            Act::StopScreenSound => self.stop_screen_sound(),
            Act::StopSharing => self.stop_sharing(),
            Act::Watch(conn) => self.watch(&conn),
            Act::WatchToo(conn) => self.watch_too(&conn),
            Act::WatchAll => self.watch_all(),
            Act::ChooseStreams => self.choose_streams(),
            Act::PickStream(conn) => self.pick_stream(&conn),
            Act::WatchGrid => self.watch_grid(),
            Act::Unwatch(conn) => self.unwatch(&conn),
            Act::StreamMenu(conn) => self.stream_menu(&conn),
            Act::StopWatching => self.stop_watching(),
            Act::WatchFull(on) => drop(self.watch_size(on)),
            Act::WatchFloat(on) => self.watch_float(on),
            Act::WatchPop(on) => self.watch_pop(on),
            Act::WatchFit => self.watch_fit(),
            Act::WatchVolume => self.watch_volume(),
            Act::LocalMute(u) => self.local_mute(u),
            Act::WatchMenu => {
                let items = self.watch_items();
                self.popup = Some(Popup::Menu { x: self.mouse.0, y: self.mouse.1, items });
            }
            Act::CallSound => self.call_sound(),
            Act::Viewers => self.show_viewers(self.mouse),
            Act::PickDevice(mic) => self.pick_device(mic),
            Act::Device(d) => self.set_device(*d),
            Act::Bookmark(a) => self.bookmark_act(a),
            Act::Inbox(d) => self.inbox_act(d),
            Act::CheckUpdates => self.check_updates(true),
            Act::News(all) => {
                self.updates.seen = true;
                self.popup = Some(Popup::News { all, scroll: 0.0 });
            }
            Act::Restart => self.restart(),
            Act::Servers(d) => self.join_act(d),
            Act::Group(d) => self.group_act(d),
            Act::Folders(d) => self.folder_act(d),
            Act::Order(d) => self.order_act(d),
            Act::Sections(d) => self.edit_sections(d),
            Act::Desk(d) => self.desk_act(d),
            Act::NewChan(d) => self.make_act(d),
            Act::CopyChannel(id) => self.copy_channel(id),
            Act::EraseServer(g) => self.confirm_server(g, crate::net::verify::Deed::Delete),
            Act::GiveServer(g, u) => self.confirm_server(g, crate::net::verify::Deed::Give(u)),
            Act::Guard(g, on) => self.confirm_server(g, crate::net::verify::Deed::Guard(on)),
            Act::GuildFeature(g, feature, on) => self.guild_feature(g, feature, on),
            Act::TryMic => self.try_mic(),
            Act::TalkKey => self.choose_key(),
            Act::View(p) => {
                self.place = p;
                self.side_scroll = 0.0;
                if self.fluxer() {
                    self.reveal_channel = true;
                }
                // Direct messages count as server 0.
                let to = match p {
                    Place::Guild(g) => Some(g),
                    Place::Dms => Some(0),
                    Place::Favs => None,
                };
                let there = |c: &Channel, g: Id| c.guild_id == g && (g != 0 || c.is_dm());
                if let Some(g) = to.filter(|g| !self.d.channels.get(&self.chan).is_some_and(|c| there(c, *g))) {
                    let been = self.cfg.been.get(&g).copied();
                    let been = been.filter(|c| {
                        self.d.channels.get(c).is_some_and(|c| there(c, g))
                            && self.d.sees(*c)
                            && (g == 0 || !self.d.hidden_by_mute(*c))
                    });
                    let first = || if g == 0 { self.d.dms().first().copied() } else { self.first_channel(g) };
                    if let Some(c) = been.or_else(first) {
                        self.open(c);
                        self.place = p;
                    } else {
                        // Nothing can be opened there, but this server was left as well.
                        self.leave_panels();
                    }
                }
            }
            Act::Open(c) if matches!(self.popup, Some(Popup::Switcher { .. })) && !self.d.sees(c) => {
                self.say("That channel is no longer available.");
            }
            #[cfg(target_os = "android")]
            Act::Open(c) if self.sharing() && matches!(self.popup, Some(Popup::Switcher { .. })) => self.share_here(c),
            Act::Open(c) => self.open(c),
            Act::Travel(by) => self.travel(by),
            Act::Tab(action) => self.tab_action(action),
            Act::Reveal(rail, dy) => {
                let scroll = if rail { &mut self.rail_scroll } else { &mut self.side_scroll };
                *scroll = (*scroll + dy as f32).max(0.0);
            }
            Act::Devices(chan, user) => self.open_devices(chan, user),
            Act::CollapseAll(guild, shut) => {
                for c in self.d.channels.values().filter(|c| c.kind == 4 && c.guild_id == guild) {
                    if shut {
                        self.cfg.collapsed.insert(c.id);
                    } else {
                        self.cfg.collapsed.remove(&c.id);
                    }
                }
                self.cfg.save();
            }
            Act::Collapse(c) => {
                if !self.cfg.collapsed.remove(&c) {
                    self.cfg.collapsed.insert(c);
                }
                self.cfg.save();
            }
            Act::Url(u) if self.own_link(&u) => self.follow_link(&u),
            Act::Url(u) | Act::Play(u) if self.headless => println!("opened {u}"),
            Act::Url(u) => crate::open_url(&u),
            Act::Record(a) => self.record_click(a),
            Act::AudioSpeed => self.audio_speed(),
            Act::Audio(url, bar) => self.audio_click(url, bar),
            Act::Movie(control) => self.control_film(control),
            Act::Film(url, original) => self.start_film(url, original),
            #[cfg(target_os = "android")]
            Act::Play(u) if crate::web(&u) => self.play_file(u),
            Act::Play(u) => crate::play(&u),
            Act::Out(w) => self.over(Popup::Way(w)),
            Act::Go(w, always) => self.go(w, always),
            Act::Clip(z) => self.start_film(z.proxy, z.open),
            Act::Zoom(z) => self.over(Popup::Zoom(*z)),
            Act::ShowMore(id) => self.show_more(id),
            Act::Spoiler(m) => {
                self.revealed.insert(m);
                self.translations.forget(m);
                self.lay.forget(m);
            }
            Act::React(id, e) | Act::Quick(id, e) => {
                let me = self.d.me.id;
                let mine = |m: &Message| m.reactions.iter().any(|r| r.me && r.emoji == e);
                let (chan, on) = self.shown(id).map_or((self.chan, false), |m| (m.channel_id, mine(m)));
                let path = format!("/channels/{chan}/messages/{id}/reactions/{}/@me", crate::tips::code(&e));
                if !on {
                    self.reacted_with(&e);
                }
                let ev = ReactionEv { user_id: me, channel_id: chan, message_id: id, emoji: e };
                let back = ev.clone();
                self.on_ev(Ev::Reaction { ev, add: !on });
                self.net.job(move |h| {
                    let why = h.call(if on { "DELETE" } else { "PUT" }, &path, None).err()?;
                    Some(Ev::NotReacted { ev: back, add: on, why })
                });
            }
            Act::Reply(id) => {
                self.end_edit();
                self.reply = Some(self.reply_to(id));
                self.popup = None;
            }
            Act::ReplyMention(confirmed) => self.toggle_mention(confirmed),
            Act::Edit(id) => {
                if let Some(s) = self.log().msgs.iter().find(|m| m.id == id).map(|m| m.content.clone()) {
                    // Show names instead of raw IDs while editing.
                    let (s, picked, wait) = self.chipped(&s);
                    self.begin_edit(id, &s, picked);
                    self.await_names(wait);
                }
                self.popup = None;
            }
            Act::AskDelete(id) => {
                let (x, y) = self.mouse;
                let items = vec![("Delete this message".into(), Act::Delete(id)), ("Keep it".into(), Act::Close)];
                self.popup = Some(Popup::Menu { x, y, items });
            }
            Act::Delete(id) => {
                if self.editing == Some(id) {
                    self.act(Act::CancelCtx);
                }
                self.net.fire("DELETE", format!("/channels/{}/messages/{id}", self.chan), None);
            }
            Act::CopyText(t) => self.copy(&t),
            Act::CopyEmojiLicence => self.copy(include_str!("../assets/twemoji.LICENSE")),
            Act::Translate(id) => self.translate(id),
            Act::TranslateBrowser(id) => self.translate_browser(id),
            Act::Untranslate(id) => self.untranslate(id),
            Act::TranslateChannel(chan) => self.translate_channel(chan),
            Act::StartTranslating(chan) => self.start_translating(chan),
            Act::TranslateMenu => self.translate_menu(),
            Act::TranslateTo(lang) => self.translate_to(lang),
            Act::TranslateDraft => self.translate_draft(),
            Act::DraftLangMenu => self.draft_language_menu(),
            Act::DraftLang(lang) => self.set_draft_language(lang),
            Act::CopyCode(code) => {
                self.copy(&code);
                self.say("Code copied.");
            }
            Act::ExpandText(msg, id) => self.expand_text(msg, id),
            Act::TextFile(what, msg, file) => self.text_file(what, msg, file),
            Act::CopyPicture(url) => self.copy_picture(url),
            Act::Keep(k) => self.keep(*k, true),
            Act::Star(k) => match self.stars.find(&k) {
                Some(id @ 1..) => self.act(Act::AskUnFav(id)),
                _ => self.keep(*k, false),
            },
            Act::AskUnFav(id) => {
                let (x, y) = self.mouse;
                let items = vec![("Remove from favourites".into(), Act::UnFav(id)), ("Keep it".into(), Act::Close)];
                self.over(Popup::Menu { x, y, items });
            }
            Act::MsgMenu(id) => self.msg_menu(id, None),
            Act::Express(d) => self.express(d),
            Act::Quicks(_) => {}
            Act::Found(d) => self.found_do(d),
            Act::More(items) => self.over(Popup::Menu { x: self.mouse.0, y: self.mouse.1, items }),
            Act::ChanMenu(id) => self.chan_menu(id),
            Act::FavChan(id) => {
                let guild = self.guild_of(id);
                self.change_prefs(move |p| prefs::toggle_channel(p, id, guild));
            }
            Act::FavEmoji(e) => self.fav_emoji(e),
            Act::FavSticker(id) => self.fav_sticker(id),
            Act::FirstTheme(name) => self.pick_first_theme(name),
            Act::Layout(layout) | Act::FirstLook(layout) => {
                let first = matches!(a, Act::FirstLook(_));
                if layout == self.cfg.layout || first && self.first_look.is_none() {
                    return;
                }
                self.cfg.layout = layout;
                if self.fluxer() {
                    self.side_scroll = 0.;
                }
                for (i, width) in layout.metrics().lists.into_iter().enumerate() {
                    if !self.cfg.resized[i] {
                        self.cfg.lists[i] = width;
                    }
                }
                if first {
                    self.suggest_first_theme();
                }
                self.cfg.save();
                self.lay.clear();
                self.sel = None;
                self.bar = None;
                self.reveal_channel = true;
                self.all();
            }
            Act::Faces(f) => {
                self.cfg.faces = f;
                self.cfg.save();
                self.lay.clear();
            }
            Act::MarkRead(id) => self.ack(id),
            Act::ReadHere => self.read_here(),
            Act::ShutStrip(key) => self.shut_strip(key),
            Act::TextMenu => self.open_text_menu(),
            Act::Text(what, true) => self.text_do(what),
            Act::Text(_, false) => {}
            Act::MarkUnread(id) => self.mark_unread(id),
            Act::Picker(Tab::Gifs, _) if !self.net.http.gifs => self.say("GIF search is off on this server."),
            Act::Picker(tab, react) => {
                let same =
                    matches!(&self.popup, Some(Popup::Picker { tab: t, react: r, .. }) if *t == tab && *r == react);
                if same && react.is_none() {
                    self.close();
                } else {
                    let picker = Popup::Picker { tab, q: String::new(), react, scroll: 0.0 };
                    if react.is_some() {
                        // What the message is in stays below, or nobody knows where it is.
                        self.over(picker);
                    } else {
                        self.popup = Some(picker);
                    }
                    if tab == Tab::Gifs {
                        self.kept_ask();
                    }
                    self.fetch_grid(false);
                }
            }
            Act::Gif(g) => {
                self.before_picker_send();
                let (url, id) = (g.url.clone(), g.id.clone());
                let q = self.grid_query(Tab::Gifs).filter(|q| !q.is_empty());
                self.post(json!({"content": url}), vec![], g.url);
                self.net.job(move |h| {
                    h.call("POST", "/gifs/register-share", Some(json!({"id": id, "q": q}))).err().and(None)
                });
                self.close();
            }
            Act::GifMenu(url) => {
                if let Some(g) = self.gifs.iter().find(|g| g.url == url).cloned() {
                    self.gif_menu(Box::new(g));
                }
            }
            Act::FavMenu(id) => {
                if let Some(f) = self.favs.iter().find(|f| f.id == id).cloned() {
                    self.favorite_menu(Box::new(f));
                }
            }
            Act::FavGif(g) => {
                let keep = Keep::gif(&g.provider, &g.id, &g.url);
                if self.stars.find(&keep).is_none() {
                    self.keep(keep, true);
                }
            }
            Act::Fav(f) => {
                self.before_picker_send();
                let url = f.send_url().to_owned();
                self.post(json!({"content": url}), vec![], url);
                self.close();
            }
            Act::UnFav(id) => self.unkeep(id),
            Act::Poll(a) => self.poll_act(a),
            Act::StatusTime(id) => self.status_time(id),
            Act::StatusEmoji => {
                self.over(Popup::Picker { tab: Tab::Emoji, q: String::new(), react: None, scroll: 0.0 })
            }
            Act::SkinTone(i) => {
                if self.d.prefs.tone != i {
                    self.change_prefs(move |p| prefs::set_tone(p, i));
                }
            }
            Act::Emoji(e) if self.choosing_status() => self.choose_status(e),
            Act::Emoji(e) if self.poll_emoji(&e) => {}
            Act::Emoji(e) => {
                let react = match &self.popup {
                    Some(Popup::Picker { react, .. }) => *react,
                    _ => None,
                };
                if let Some(m) = react {
                    self.close();
                    self.act(Act::React(m, e));
                } else if e.id != 0 {
                    self.put_chip(0, &format!(":{}:", e.name), Means::Emoji(e.id, e.animated));
                    self.comp = None;
                    self.all();
                } else {
                    self.insert(&e.name);
                }
            }
            Act::Sticker(id) => {
                if !self
                    .d
                    .guilds
                    .iter()
                    .any(|g| g.stickers.iter().any(|s| s.image.id == id) && self.may_send_sticker(g.id))
                {
                    return self.say("That sticker is no longer available here.");
                }
                self.post(json!({"sticker_ids": [id.to_string()]}), vec![], String::new());
                self.close();
            }
            Act::Settings(page) => self.open_settings(page),
            Act::Field(i) => self.press_field(i),
            Act::SaveProfile => self.save_profile(),
            Act::UndoProfile => self.undo_profile(),
            Act::Picture(which) => self.pick_crop(crate::crop::Target::Profile(self.here_open().unwrap_or(0), which)),
            Act::Crop(act) => self.crop_act(act),
            Act::NoPicture(which, true) => self.set_picture(which, Value::Null),
            Act::NoPicture(which, false) => {
                let name = if which == "avatar" { "picture" } else { which };
                let items =
                    vec![(format!("Remove your {name}"), Act::NoPicture(which, true)), ("Keep it".into(), Act::Close)];
                self.over(Popup::Menu { x: self.mouse.0, y: self.mouse.1, items });
            }
            Act::Flip(f) => {
                if matches!(f, me::Flip::Icons) {
                    self.lay.clear();
                }
                self.flip(f);
            }
            Act::Rebind(cmd) => self.binding = Some(cmd),
            Act::Bind(cmd, c) => self.bind(cmd, c),
            Act::ResetKeys(cmd) => self.reset_keys(cmd),
            Act::MeMenu => {
                let items = self.me_items();
                self.over(Popup::Menu { x: self.mouse.0, y: self.mouse.1, items });
            }
            Act::AskLogout => {
                // Nobody can sign in to such an account again, and Fluxer deletes it.
                let what = if self.d.me.claimed == Some(false) { "Sign out and lose this account" } else { "Sign out" };
                let items = vec![(what.into(), Act::Logout), ("Stay".into(), Act::Close)];
                self.over(Popup::Menu { x: self.mouse.0, y: self.mouse.1, items });
            }
            Act::Theme(n) => self.use_new_theme(&n),
            Act::ChooseFont(kind) => self.choose_font(kind),
            Act::Font(kind, name) => {
                if matches!(self.popup, Some(Popup::Fonts(_))) {
                    self.close();
                }
                self.cfg.display.fonts[kind as usize] = name;
                let theme = self.cfg.theme.clone();
                self.set_theme(&theme);
            }
            Act::Make(d) => self.make(d),
            a @ (Act::Drafts | Act::Switcher) => {
                self.under = None;
                let q = if matches!(a, Act::Drafts) { "draft: " } else { "" };
                let items = self.switch_items(q);
                self.popup = Some(Popup::Switcher { q: q.into(), sel: 0, items });
            }
            Act::Command(cmd) => {
                self.popup = None;
                self.run_command(cmd);
            }
            Act::Close => self.close(),
            Act::Do(r) => self.request(*r),
            Act::GuildDms { guild, bots, allow } => self.guild_dms(guild, bots, allow),
            Act::EndDevice(action) => self.end_device(action),
            Act::Erase(id, all) => self.confirm_erase(id, all),
            Act::Zone(action) => self.edit_zone(action),
            Act::LinkAccount(action) => self.link_account(action),
            Act::ShowBadge(i) => self.profile_badges(Some(i)),
            Act::RevokeApp(id, confirmed) => self.revoke_app(id, confirmed),
            Act::Sure(what, r) => {
                let (x, y) = self.mouse;
                let items = vec![(what, Act::Do(r)), ("Cancel".into(), Act::Close)];
                self.over(Popup::Menu { x, y, items });
            }
            Act::Ask(a) => {
                if self.touch.on && a.is_favorite_edit() {
                    self.touch.typing = true;
                }
                self.over(Popup::Ask(*a));
            }
            Act::Answer => self.answer(),
            Act::EditNote(user) => self.edit_note(user),
            Act::NoteClick => self.note_click(),
            Act::SaveNote => self.save_note(),
            Act::Trouble(d) => self.trouble(d),
            Act::Admin(g, p) => self.admin(g, p),
            Act::Judge(d) => self.judge(d),
            Act::Mod(d) => self.moderate(d),
            Act::Report(d) => self.report(d),
            Act::PersonMenu(u, guild) => {
                let items = self.person_items(u, guild);
                self.over(Popup::Menu { x: self.mouse.0, y: self.mouse.1, items });
            }
            Act::Invite(c) => self.create_invite(c),
            Act::Invitation(action) => self.invitation(action),
            Act::PickEmoji => self.pick_expression(false, false),
            Act::PickManyEmoji => self.pick_expression(false, true),
            Act::PickSticker => self.pick_expression(true, false),
            Act::HookCopy(id) => self.hook_copy(id),
            Act::HookPicture(id, choose) => self.hook_picture(id, choose),
            Act::Attach if self.headless => self.pick(true, crate::attach::attached),
            #[cfg(target_os = "android")]
            Act::Attach => self.poll_act(crate::polls::PollAct::Plus),
            #[cfg(target_os = "android")]
            Act::PickFile(code) => self.pick_attachment(code),
            #[cfg(not(target_os = "android"))]
            Act::Attach => crate::pick_files(self.input_tx(), true, None),
            Act::ShowFile(id) => self.show_waiting(id),
            Act::Save(url, name) => self.save_file(url, name),
            #[cfg(target_os = "android")]
            Act::ShareFile(url, name) => self.export(url, name, crate::os::Export::Share),
            Act::FileMenu(id) => self.file_menu(id),
            Act::FileSpoiler(id) => self.file_spoiler(id),
            Act::AttachText => self.attach_text(),
            Act::FileAbout(id) => self.file_about(id),
            Act::FileRename(id) => self.file_rename(id),
            Act::FileMove(id, by) => self.file_move(id, by),
            Act::Forward(id) => self.start_forward(id),
            Act::ForwardPick(d) => self.forward_pick(d),
            Act::ForwardFocus(comment) => self.forward_focus(comment),
            Act::ForwardSend => self.forward_send(),
            Act::Unattach(i) => {
                if i < self.files.len() {
                    self.files.remove(i);
                }
            }
            Act::CancelCtx => {
                if self.editing.is_some() {
                    self.end_edit();
                } else {
                    self.reply = None;
                }
            }
            Act::CancelUpload(nonce) => self.cancel_upload(&nonce),
            Act::Resend(n) => self.retry(&n),
            Act::Rework(n) => self.rework(&n),
            Act::Unsend(n) => self.unsend(&n),
            Act::RetryHistory => self.heal(),
            Act::ChangeServer => self.change_server(),
            Act::CheckServer => self.check_server(false),
            Act::AllowHttp => self.check_server(true),
            Act::HomeServer => self.try_server(crate::instance::HOME.into(), false),
            Act::BackServer => self.leave_server(),
            Act::Login => {
                if !matches!(self.screen, Screen::Login { busy: false, .. }) {
                    return;
                }
                self.end_first_look();
                self.keyboard_end();
                self.login = Default::default();
                self.screen = Screen::Login { code: None, error: None, busy: true };
                self.net.login();
            }
            Act::Accounts(d) => self.accounts_act(d),
            Act::Logout => {
                self.stop_translating();
                self.confirmed = None;
                self.zone_pending = None;
                self.devices = None;
                self.grants = None;
                self.profile_badges = None;
                self.connections = None;
                self.cfg.accounts.forget(&self.cfg.instance);
                self.cfg.settle(Default::default());
                self.cfg.save();
                self.search = None;
                self.drafts_read = false;
                self.drafts_written.clear();
                self.status_at = None;
                self.recorder = None;
                self.leave();
                (self.popup, self.under) = (None, None);
                self.stop_audio();
                self.screen = Screen::Leaving;
                self.posting.clear();
                self.file_text = Default::default();
                self.listening = Default::default();
                self.upload_finish();
                self.net.sign_out();
                self.all();
            }
            Act::Jump(id) => self.jump(id),
            Act::StepPicture(n) => self.step_picture(n),
            Act::ZoomBy(n) => {
                let mid = (self.size.0 / 2, self.size.1 / 2);
                self.zoom_by(if n == 0 { 0.0 } else { 1.5f32.powi(n) }, mid);
            }
            Act::Bar(_) => {}
            Act::Grab => {
                let near = matches!(&self.popup, Some(Popup::Zoom(z)) if z.k > 1.0);
                self.zoom_by(if near { 0.0 } else { 2.5 }, self.mouse);
            }
            Act::ToNew(id) => {
                self.log().told = true;
                if id == self.log().mark {
                    self.load(At::Unread(id));
                } else {
                    self.jump(id);
                }
            }
            Act::Goto(c, id) if self.ask_entry(c, Act::Goto(c, id)) => {}
            Act::Goto(c, id) => {
                self.pins_close();
                match self.d.channels.get(&c) {
                    None => return self.fetch_thread(c, id, false),
                    Some(c) if !c.has_text() => {
                        return self.say("That message is somewhere nyxr can't open yet.");
                    }
                    _ => {}
                }
                if c != self.chan {
                    self.open(c);
                }
                if let Some(s) = &mut self.search {
                    s.focus = false;
                }
                self.jump(id);
            }
            Act::Turn(page) => self.turn_to(page),
            Act::SendIt => self.send(),
            #[cfg(target_os = "android")]
            Act::SelectText(s) => crate::os::select_text(&s, self.theme.dark()),
            Act::People
                if self.paged()
                    || self.touch.on
                        && self.area_msgs.w < self.px(340.) + self.px(self.cfg.lists[1] as f32)
                        && self.area_right.empty() =>
            {
                self.popup = None;
                self.search = None;
                self.turn_to(crate::touch::Page::People);
            }
            Act::People => {
                self.search = None;
                // The mod view is where the members would be.
                let hid = self.mod_open();
                if hid {
                    self.mod_close();
                }
                self.cfg.people = hid || !self.cfg.people;
                self.cfg.save();
            }
            Act::SearchTool(tool) => self.search_tool(tool),
            Act::Search | Act::SearchField => {
                self.popup = None;
                self.search.get_or_insert_with(Search::default).focus = true;
                self.offer();
            }
            Act::CloseSearch => {
                self.search = None;
                self.lay.forget_found();
            }
            Act::Offer(i) => self.take_offer(i),
            Act::MoreFound if matches!(self.popup, Some(Popup::Pins(_))) => self.pins(true),
            Act::MoreFound => self.find(Some(self.search.as_ref().map_or(1, |s| s.page.max(1)))),
            Act::FoundPage(n) => self.find(Some(n)),
            Act::Pins => self.pins(false),
            Act::Complete(i) => self.accept(i),
            Act::GuildMenu(g) => self.guild_menu(g),
            Act::Notify(g, c, change) => {
                // A menu is done with once its choice is made; a settings window stays.
                if !self.popup.as_ref().is_some_and(Popup::stays) {
                    self.popup = self.under.take().map(|p| *p);
                }
                self.notify_change(g, c, change);
            }
            Act::Silence(g, c) => self.silence_menu(g, c),
            Act::BadgeMenu(g, c) => self.badge_menu(g, c),
            Act::Levels(c) => self.level_menu(c),
            Act::ServerAlerts(g) => self.server_alerts(g),
            Act::MarkGuild(g) => self.ack_many(self.d.unread_in(g, None)),
            Act::MarkCategory(id) => self.ack_many(self.d.unread_in(self.guild_of(id), Some(id))),
            Act::Size(s, by) => self.set_size(s, by),
            Act::Threads(c, tab) => self.open_threads(c, tab),
            Act::MoreThreads => self.more_threads(),
            Act::Tag(t, new) => self.toggle_tag(t, new),
            Act::SortPosts => self.sort_posts(),
            Act::PostLayout => self.post_layout(),
            Act::MorePosts => self.fetch_posts(true),
            Act::WritePost(on) => {
                if let Some(s) = &mut self.search {
                    s.focus = false;
                }
                self.write_post(on);
            }
            Act::Friends(c) => self.open_friends(c),
            Act::OlderLog(g) => self.fetch_log(g, true),
            Act::CancelPost => self.cancel_post(),
            Act::PostTitle => self.write_post(true),
            Act::ProfileTab(n) => {
                // From the card it leads to the page.
                if let Some(Popup::Profile(Sheet { user, full: false, .. })) = self.popup {
                    self.act(Act::FullProfile(user));
                }
                if let Some(Popup::Profile(s)) = &mut self.popup {
                    (s.tab, s.scroll) = (n, 0.0);
                }
            }
            Act::Profile(user) | Act::FullProfile(user) | Act::Viewer(user) => {
                let guild = self.guild_of(self.chan);
                self.under = None;
                let mut at = self.card_place(user);
                let (old, quick) = match self.popup.take() {
                    Some(Popup::Profile(s)) if s.user == user => {
                        at = s.at;
                        (s.data, s.quick)
                    }
                    _ => (None, None),
                };
                let known = old.is_some();
                let kept = self.shelf.profile(user, guild).filter(|_| !known);
                // Your own changes where you change it.
                let recent = kept.as_ref().is_some_and(|k| k.1) && user != self.d.me.id;
                let old = old.or(kept.map(|k| Ok(k.0)));
                self.popup = Some(Popup::Profile(Sheet { user, at, full, tab: 0, scroll: 0.0, data: old, quick }));
                self.ask_standing();
                if known || recent {
                    return self.all();
                }
                let mut path = format!("/users/{user}/profile?with_mutual_friends=true&with_mutual_guilds=true");
                if guild != 0 {
                    path += &format!("&guild_id={guild}");
                }
                self.net.side(move |h| Some(Ev::Profile { user, guild, res: h.get(&path).map(Box::new) }));
            }
            Act::Activity(user, chan) => {
                if !self.cfg.streamer
                    && self.d.activity(user, self.guild_of(self.chan)).is_some_and(|v| v.channel_id == chan)
                {
                    self.open(chan);
                } else {
                    self.say("That call is no longer visible.");
                }
            }
            Act::CardField => self.card_click(),
            Act::CardSend => self.card_send(),
            Act::Message(user) if !self.can_message(user) => self.say("Direct messaging is unavailable."),
            Act::Message(user) => {
                (self.popup, self.under) = (None, None);
                let dm = |c: &&Channel| c.kind == 1 && c.recipients.first().is_some_and(|u| u.id == user);
                match self.d.channels.values().find(dm).map(|c| c.id) {
                    Some(c) => {
                        self.place = Place::Dms;
                        self.open(c);
                    }
                    None => self.net.job(move |h| {
                        let r = h.call("POST", "/users/@me/channels", Some(json!({"recipient_id": user.to_string()})));
                        match r.and_then(|b| serde_json::from_slice(&b).map_err(|e| e.to_string())) {
                            Ok(c) => Some(Ev::Direct(Box::new(c))),
                            Err(e) => Some(Ev::Failed(format!("Can't open that conversation: {e}"))),
                        }
                    }),
                }
            }
            Act::Bottom => {
                let log = self.log();
                log.scroll = 0.0;
                log.grew.clear();
                self.heal();
                let log = self.log();
                if log.newer {
                    *log = Log { mark: log.mark, told: log.told, used: log.used, ..Default::default() };
                    self.load(At::Newest);
                }
            }
            Act::Wrap(mark) => self.wrap_text(mark),
            Act::Editor(x, y) => {
                if let Some(s) = &mut self.search {
                    s.focus = false;
                }
                if let Some(f) = &mut self.forum {
                    f.in_title = false;
                }
                let n = self.presses();
                press_text(&mut self.ed, &mut self.fonts.fs, (x, y), n);
                self.snap(None);
                self.awaiting_names = false;
                self.comp = None;
            }
        }
        if closes && self.popup.is_none() {
            self.popup = self.under.take().map(|p| *p);
        }
        self.all();
    }

    pub fn first_channel(&self, g: Id) -> Option<Id> {
        let call = self.voice.call.as_ref().map_or(0, |c| c.chan);
        let all = self.d.sidebar_rows(g, &HashSet::new(), 0, call);
        let first = |f: fn(&Channel) -> bool| {
            all.iter().copied().find(|c| self.d.channels.get(c).is_some_and(f) && self.d.sees(*c))
        };
        first(|c| c.has_text() && !c.is_voice()).or_else(|| first(|c| c.is_forum()))
    }

    pub(crate) fn close(&mut self) {
        self.crop_pending = None;
        if self.leave_maker() || self.desk_holds() {
            return;
        }
        self.keep_trouble();
        if matches!(&self.popup, Some(Popup::Ask(a)) if a.is_favorite_edit()) {
            self.touch.typing = false;
        }
        if matches!(self.popup, Some(Popup::Settings { page: me::Page::Apps | me::Page::Connections, .. })) {
            self.grants = None;
            self.connections = None;
        }
        if matches!(self.popup, Some(Popup::Settings { page: me::Page::ProfileBadges, .. })) {
            self.profile_badges = None;
        }
        if let Some(Popup::Picker { .. }) = self.popup.take() {
            // The grids hold hundreds of glyphs and previews.
            (self.gifs, self.favs, self.fav_next) = (Vec::new(), Vec::new(), None);
            self.search_at = None;
            self.fonts.trim();
            crate::give_back_memory();
        }
        self.popup = self.under.take().map(|p| *p);
        self.all();
    }

    /// Changes what the account keeps for every client.
    pub(crate) fn change_prefs(&self, change: impl FnOnce(&str) -> Option<String> + Send + 'static) {
        // Two changes at once would undo each other.
        static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
        self.net.job(move |h| {
            let _one = ONE.lock();
            // Always change the newest copy; another client may have written.
            let r = h.get::<Settings>("/users/@me/settings").and_then(|s| {
                let p = change(&s.synced_preferences)
                    .ok_or("Your synced preferences could not be read, so nothing was changed.")?;
                h.call("PATCH", "/users/@me/settings", Some(json!({"synced_preferences": p})))
            });
            match r.and_then(|b| serde_json::from_slice::<Settings>(&b).map_err(|e| e.to_string())) {
                Ok(s) => Some(Ev::Settings(Box::new(s))),
                Err(e) => Some(Ev::Failed(e)),
            }
        });
    }

    /// What the account's preferences call an emoji.
    pub(crate) fn emoji_key(&self, e: &Emoji) -> Option<String> {
        if e.id != 0 {
            let g = self.d.guilds.iter().find(|g| g.emojis.iter().any(|o| o.id == e.id))?;
            return Some(format!("custom:{}:{}", g.id, e.id));
        }
        Some(format!("unicode:{}", text::emoji_name(&e.name)?))
    }

    fn fav_emoji(&mut self, e: Emoji) {
        let Some(key) = self.emoji_key(&e) else { return };
        self.change_prefs(move |p| prefs::toggle_pick(p, prefs::EMOJI_PICKER, &key, |k| e.is_key(k)));
    }

    fn fav_sticker(&mut self, id: Id) {
        let Some(g) = self.d.guilds.iter().find(|g| g.stickers.iter().any(|s| s.image.id == id)) else { return };
        let key = format!("{}:{id}", g.id);
        self.change_prefs(move |p| {
            prefs::toggle_pick(p, prefs::STICKER_PICKER, &key, |k| prefs::last_id(k) == Some(id))
        });
    }

    /// A message on show: in the conversation, or in a list of what was found.
    pub fn shown(&self, id: Id) -> Option<&Message> {
        let log = self.logs.get(&self.chan).into_iter().flat_map(|l| &l.msgs);
        let pins = self.popup.as_ref().into_iter().chain(self.under.as_deref()).filter_map(|p| match p {
            Popup::Pins(s) => Some(s),
            _ => None,
        });
        let theirs = self.modview.iter().flat_map(|v| v.said());
        let inbox = self.popup.as_ref().into_iter().chain(self.under.as_deref()).filter_map(|p| match p {
            Popup::Inbox(i) => Some(i.messages()),
            _ => None,
        });
        let found = self.search.iter().chain(pins).flat_map(|s| &s.hits);
        log.chain(found).chain(theirs).chain(inbox.flatten()).find(|m| m.id == id)
    }

    /// Changes a message wherever it is on show.
    fn revise(&mut self, chan: Id, id: Id, change: impl Fn(&mut Message)) {
        let log = self.logs.get_mut(&chan).into_iter().flat_map(|l| &mut l.msgs);
        let found = lists(&mut self.search, &mut self.popup, &mut self.under).flat_map(|(s, _)| &mut s.hits);
        let mut any = false;
        let theirs = self.modview.iter_mut().flat_map(|v| v.said_mut());
        for m in log.chain(found).chain(theirs).filter(|m| m.id == id) {
            change(m);
            any = true;
        }
        for m in self.inbox().into_iter().flat_map(|i| i.messages_mut()).filter(|m| m.id == id) {
            change(m);
            any = true;
        }
        if any {
            self.lay.forget(id);
            self.all();
        }
    }

    pub fn link_to(&self, m: &Message) -> String {
        let guild = match self.guild_of(m.channel_id) {
            0 => "@me".to_string(),
            g => g.to_string(),
        };
        format!("{}/channels/{guild}/{}/{}", self.net.http.web, m.channel_id, m.id)
    }

    /// What can be done with the files of a message.
    pub fn file_items(&self, m: &Message) -> Vec<(String, Act)> {
        let mut items = Vec::new();
        let forwarded = m.message_snapshots.iter().flat_map(|s| &s.attachments);
        for a in m.attachments.iter().chain(forwarded).filter(|a| !a.media.url.is_empty()) {
            if self.hide_downloads(m.channel_id)
                && (a.media.content_type.starts_with("image/") || a.media.content_type.starts_with("video/"))
            {
                continue;
            }
            let mut short: String = a.filename.chars().take(28).collect();
            if short.len() < a.filename.len() {
                short.push_str("...");
            }
            if a.copyable(self.revealed.contains(&m.id)) {
                items.push((format!("Copy picture {short}"), Act::CopyPicture(a.media.proxy_url.clone())));
            }
            if a.media.content_type.starts_with("video/") {
                items.push(("Open in another app".into(), self.original(&a.media.url, &a.media.proxy_url, true)));
            }
            #[cfg(target_os = "android")]
            items.push((format!("Share {short}"), Act::ShareFile(a.media.url.clone(), a.filename.clone())));
            items.push((format!("Save {short}"), Act::Save(a.media.url.clone(), a.filename.clone())));
        }
        items
    }

    /// Copies what a message says, as it is read and as it was written.
    pub fn text_items(&self, m: &Message) -> Vec<(String, Act)> {
        let mut items = Vec::new();
        let guild = self.guild_of(m.channel_id);
        let source = std::iter::once(m.displayed())
            .chain(m.message_snapshots.iter().map(|s| s.content.as_str()))
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        if crate::system::is(m.kind) && m.kind != crate::polls::RESULT {
            let text = crate::system::line(m, &self.d, guild).into_iter().map(|r| r.text).collect();
            items.push(("Copy text".into(), Act::CopyText(text)));
        } else if !source.is_empty() {
            let text = text::readable(&self.cfg.display, &self.veil(&source), self.revealed.contains(&m.id), &|s| {
                self.d.mention(s, guild).0
            });
            let different = text != source;
            items.push(("Copy text".into(), Act::CopyText(text)));
            if different {
                items.push(("Copy Markdown".into(), Act::CopyText(source)));
            }
        }
        items
    }

    // ---- picker ----

    fn before_picker_send(&mut self) {
        if self.popup.is_none() && matches!(self.under.as_deref(), Some(Popup::Picker { .. })) {
            self.popup = self.under.take().map(|p| *p);
        }
    }

    fn grid_query(&self, want: Tab) -> Option<String> {
        self.popup.iter().chain(self.under.as_deref()).find_map(|p| match p {
            Popup::Picker { tab, q, .. } if *tab == want => Some(q.trim().to_string()),
            _ => None,
        })
    }

    pub fn fetch_grid(&mut self, more: bool) {
        self.search_at = None;
        if let Some(q) = self.grid_query(Tab::Gifs) {
            self.grid_busy = true;
            self.net.side(move |h| {
                let path =
                    if q.is_empty() { "/gifs/trending".to_string() } else { format!("/gifs/search?q={}", enc(&q)) };
                Some(Ev::Gifs { res: h.get(&path), q })
            });
        } else if let Some(q) = self.grid_query(Tab::Favs) {
            let cursor = self.fav_next.take().filter(|_| more);
            if more && cursor.is_none() {
                return;
            }
            self.grid_busy = true;
            self.net.side(move |h| {
                #[derive(serde::Deserialize)]
                struct Page {
                    items: Vec<Favorite>,
                    next_cursor: Option<Value>,
                }
                let mut path = if q.is_empty() {
                    "/users/@me/favorites?limit=60".to_string()
                } else {
                    format!("/users/@me/favorites/search?limit=50&q={}", enc(&q))
                };
                if let Some(c) = &cursor {
                    path += &format!("&cursor={}", enc(c));
                }
                let res = h.get::<Page>(&path).map(|p| {
                    let next = p
                        .next_cursor
                        .and_then(|c| c.as_str().map(str::to_string).or(c.as_u64().map(|n| n.to_string())));
                    (p.items, next)
                });
                Some(Ev::Favs { q, append: more, res })
            });
        }
        self.all();
    }

    // ---- input ----

    pub fn hit(&self, x: i32, y: i32) -> Option<&Hit> {
        self.hits.iter().rev().find(|h| h.r.contains(x, y))
    }

    /// Whether the pointer is there. Remembers what may light up.
    pub fn hot(&self, r: &Rect) -> bool {
        self.glows.borrow_mut().push(*r);
        let (x, y) = self.mouse;
        r.contains(x, y) && !self.cover.contains(x, y) && !self.haul.moves()
    }

    /// Returns whether the pointer is over something clickable.
    pub fn pointer(&mut self, x: i32, y: i32) -> bool {
        self.keyboard_end();
        let old = std::mem::replace(&mut self.mouse, (x, y));
        let click = self.hit(x, y).is_some_and(|h| !matches!(h.act, Act::Row | Act::Block | Act::Bar(_)));
        // The bar of a server stands beside it, that of a message above it.
        let gutter = (self.metrics().rail - self.metrics().server) / 2.;
        let (dx, dy) = (self.px(gutter + 2.), self.px(24.0));
        for r in self.glows.borrow().iter().filter(|r| r.contains(old.0, old.1) != r.contains(x, y)) {
            self.dirty = self.dirty.union(&Rect::new(r.x - dx, r.y - dy, r.w + 2 * dx, r.h + 2 * dy));
        }
        if self.bar.is_some_and(|b| b.2.contains(old.0, old.1) != b.2.contains(x, y)) {
            self.dirty = self.dirty.union(&self.area_msgs);
        }
        self.tip_follow();
        self.glimpse_follow();
        self.peek_follow();
        self.hint_follow();
        self.steer_on();
        click
    }

    /// Shift went down or up. While it is down a message can be deleted at once.
    pub fn shift_to(&mut self, on: bool) {
        if std::mem::replace(&mut self.shift, on) != on && self.bar.is_some() {
            self.dirty = self.dirty.union(&self.area_msgs);
        }
    }

    /// Whether the pointer is on text being written, where dragging selects.
    pub fn on_text(&self) -> bool {
        let (x, y) = self.mouse;
        match (&self.popup, &self.edits) {
            (None, _) => matches!(self.hit(x, y), Some(Hit { act: Act::Editor(..), .. })),
            (Some(Popup::Polls(_)), _) => {
                matches!(self.hit(x, y), Some(Hit { act: Act::Poll(crate::polls::PollAct::Field(_)), .. }))
            }
            (Some(Popup::Admin(_)), _) => self.on_pad(),
            (Some(_), Some(_)) => matches!(self.hit(x, y), Some(Hit { act: Act::Field(_), .. })),
            _ => false,
        }
    }

    pub fn drag(&mut self, x: i32, y: i32) {
        if matches!(self.popup, Some(Popup::Polls(_))) {
            return self.poll_drag(x, y);
        }
        if matches!(self.popup, Some(Popup::Admin(_))) {
            return self.drag_pad(x, y);
        }
        if self.popup.is_some() {
            return self.drag_field(x, y);
        }
        if !std::mem::replace(&mut self.marking, true) && !self.format_at.empty() {
            self.all();
        }
        let r = self.area_ed;
        self.ed.action(&mut self.fonts.fs, Action::Drag { x: x - r.x, y: y - r.y });
        self.snap(None);
        self.dirty = self.dirty.union(&r);
    }

    pub fn click(&mut self, right: bool) {
        self.keyboard_end();
        self.mod_point();
        let (x, y) = self.mouse;
        let hit = self.hit(x, y).map(|h| (h.act.clone(), h.alt.clone()));
        let outside = !matches!(hit, Some((ref a, _)) if !matches!(a, Act::Close));
        if self.popup.is_some() && outside {
            return self.close();
        }
        if right && self.on_line() {
            return self.open_text_menu();
        }
        match hit {
            Some((a, Some(alt))) if right => {
                let url = matches!(alt, Act::MsgMenu(_) | Act::Found(_)).then(|| crate::links::address(&a)).flatten();
                let clip = match &a {
                    Act::Zoom(z) if z.film && matches!(alt, Act::MsgMenu(_) | Act::Found(_)) => {
                        Some(Act::Film(z.proxy.clone(), z.open.clone()))
                    }
                    _ => None,
                };
                self.act(alt);
                if let (Some(film), Some(Popup::Menu { items, .. })) = (clip, &mut self.popup) {
                    items.splice(0..0, [("Play with sound".to_string(), film), crate::admin::gap()]);
                }
                if let (Some(url), Some(Popup::Menu { items, .. })) = (url, &mut self.popup) {
                    crate::view::menu::add_link(items, url, a);
                }
            }
            Some((Act::Editor(..), _)) if !right => {
                let r = self.area_ed;
                self.act(Act::Editor(x - r.x, y - r.y));
            }
            Some((a, _)) if !right => {
                self.act(a);
                self.skip_question();
            }
            _ => {}
        }
    }

    pub fn zooming(&self) -> bool {
        matches!(self.popup, Some(Popup::Zoom(_)))
    }

    /// Zooms the open picture around a point, or back to fitting with 0.
    pub(crate) fn zoom_by(&mut self, f: f32, at: (i32, i32)) {
        let (size, scale) = (self.size, self.scale);
        if let Some(Popup::Zoom(z)) = &mut self.popup {
            z.by(f, at, size, scale);
            self.all();
        }
    }

    /// The left button went down. Over messages the click waits for the
    /// release, because it may become a text selection.
    pub fn down(&mut self) {
        self.keyboard_end();
        self.mod_point();
        if self.crop_down() {
            return;
        }
        if self.bar_down() || self.movie_down() || self.line_down() {
            return;
        }
        let (x, y) = self.mouse;
        if let Some(Act::Movie(c @ (crate::film::Control::Seek(_) | crate::film::Control::Volume(_)))) =
            self.hit(x, y).map(|h| h.act.clone())
        {
            if let Some(p) = &mut self.film {
                p.drag = Some(c);
            }
            return self.control_film(c);
        }
        if let Some(Hit { act: Act::Volume(u), r, .. }) = self.hit(x, y) {
            self.slide = Some((*u, self.track(r)));
            return self.slide_to(x);
        }
        if let Some(Hit { act: Act::Desk(crate::admin::desk::Do::Slide(s)), r, .. }) = self.hit(x, y) {
            let (s, r) = (s.clone(), *r);
            return self.desk_grab(s, r);
        }
        if let Some(Hit { act: Act::Make(maker::Do::Grab(g)), .. }) = self.hit(x, y) {
            let g = *g;
            self.grab(Some(g));
            return;
        }
        // A floating unread button can cover a draggable channel or server.
        if matches!(self.hit(x, y).map(|h| &h.act), Some(Act::Reveal(..))) {
            return self.click(false);
        }
        if self.tab_down() || self.watch_down() || self.pick_up() || self.haul_pick() {
            return;
        }
        if self.picking() && self.popup.is_none() && self.area_msgs.contains(x, y) {
            return self.click(false);
        }
        if matches!(self.hit(x, y), Some(Hit { act: Act::Grab, .. })) {
            (self.press, self.dragged) = (Some((x, y)), false);
        } else if self.popup.is_none() && self.screen == Screen::Main && self.area_msgs.contains(x, y) {
            self.press = Some((x, y));
            self.dragged = false;
            if self.sel.take().is_some() {
                self.dirty = self.dirty.union(&self.area_msgs);
            }
            if !self.format_at.contains(x, y) && self.ed.selection() != Selection::None {
                self.ed.set_selection(Selection::None);
                self.all();
            }
        } else {
            // What is copied next is what was selected last.
            if self.area_ed.contains(x, y) && self.sel.take().is_some() {
                self.dirty = self.dirty.union(&self.area_msgs);
            }
            self.click(false);
        }
    }

    /// Whether message text is being selected right now.
    pub fn selecting(&self) -> bool {
        self.press.is_some() && self.dragged && self.popup.is_none()
    }

    /// The pointer moved with the left button down.
    pub fn pull(&mut self) {
        if self.cropping() {
            return self.crop_pull();
        }
        if self.bar_pull() || self.movie_pull() || self.line_pull() {
            return;
        }
        if let Some(c) = self.film.as_ref().and_then(|p| p.drag) {
            return self.control_film(c);
        }
        if self.slide.is_some() {
            return self.slide_to(self.mouse.0);
        }
        if self.grip.is_some() {
            return self.pull_colour();
        }
        if self.desk_slide() {
            return;
        }
        if self.voice.carry.is_some() {
            return self.carry_on();
        }
        if self.tab_pull() || self.watch_pull() || self.haul_on() {
            return;
        }
        let Some((x, y)) = self.press else { return };
        let (mx, my) = self.mouse;
        if !self.dragged && (mx - x).abs().max((my - y).abs()) < self.px(4.0) {
            return;
        }
        let (size, scale) = (self.size, self.scale);
        if let Some(Popup::Zoom(z)) = &mut self.popup {
            z.off = (z.off.0 + (mx - x) as f32, z.off.1 + (my - y) as f32);
            z.hold(size, scale);
            (self.press, self.dragged) = (Some((mx, my)), true);
            return self.all();
        }
        if !self.dragged {
            self.dragged = true;
            self.sel = self.spot(x, y).map(|s| (s, s));
        }
        // Reaching past the edge scrolls on, also while the pointer rests there.
        let edge = self.px(12.0);
        let step = self.px(24.0) as f32;
        let area = self.area_msgs;
        let (above, below) = (my < area.y + edge, my > area.bottom() - edge);
        if !above && !below {
            self.pull_at = None;
        } else if self.pull_at.is_none_or(|t| t <= Instant::now()) {
            self.pull_at = Some(Instant::now() + Duration::from_millis(40));
            let l = self.log();
            l.scroll = (l.scroll + if above { step } else { -step }).max(0.0);
        }
        if let (Some(s), Some((a, _))) = (self.spot(mx, my), self.sel) {
            self.sel = Some((a, s));
        }
        self.dirty = self.dirty.union(&area);
    }

    pub fn up(&mut self) {
        self.crop_up();
        if std::mem::take(&mut self.marking) {
            self.all();
        }
        if self.bar_up() || self.movie_up() || self.line_up() {
            return;
        }
        if let Some(c) = self.film.as_mut().and_then(|p| p.drag.take()) {
            if matches!(c, crate::film::Control::Volume(_)) {
                self.cfg.save();
            }
            return self.all();
        }
        if let Some((u, _)) = self.slide.take() {
            if u == crate::talk::SOUNDS {
                self.try_sounds();
            }
            return self.cfg.save();
        }
        if self.desk_drop()
            || self.tab_up()
            || self.grab(None)
            || self.watch_up()
            || self.put_down()
            || self.haul_drop()
        {
            return;
        }
        let Some(at) = self.press.take() else { return };
        self.pull_at = None;
        if self.popup.is_some() {
            // A picture that wasn't dragged was clicked.
            if !self.dragged {
                self.click(false);
            }
            return;
        }
        if self.dragged {
            if self.sel.is_some_and(|(a, b)| a.key() == b.key()) {
                self.sel = None;
            }
            // The row under the pointer lights up again.
            self.dirty = self.dirty.union(&self.area_msgs);
            return;
        }
        let plain = self.hit(at.0, at.1).is_none_or(|h| matches!(h.act, Act::Row));
        let n = self.clicks(at);
        if plain && n > 1 {
            self.sel = if n == 2 { self.word(at.0, at.1) } else { self.passage(at.0, at.1) };
            self.dirty = self.dirty.union(&self.area_msgs);
        } else {
            self.click(false);
        }
    }

    /// How many clicks this is in a row at one place, up to three.
    fn clicks(&mut self, at: (i32, i32)) -> u8 {
        // Hands shake a little between clicks.
        let slack = self.px(4.0);
        let near = |p: (i32, i32)| (p.0 - at.0).abs().max((p.1 - at.1).abs()) <= slack;
        let last = self.clicked.filter(|(t, p, _)| t.elapsed() < Duration::from_millis(400) && near(*p));
        let n = last.map_or(1, |l| l.2 % 3 + 1);
        self.clicked = Some((Instant::now(), at, n));
        n
    }

    /// How a press in a text field counts: how many in a row, or 0 with shift.
    pub fn presses(&mut self) -> u8 {
        match self.clicks(self.mouse) {
            1 if self.shift => 0,
            n => n,
        }
    }

    pub fn wheel(&mut self, dy: f32) {
        self.keyboard_end();
        self.wheel_at(dy, self.mouse);
    }

    /// A wheel or touchpad that goes to the side.
    pub fn sideways(&mut self, dx: f32) {
        self.file_wheel(dx, true);
    }

    pub fn wheel_at(&mut self, dy: f32, (x, y): (i32, i32)) {
        if self.cropping() {
            return self.crop_zoom(1.2f64.powf(f64::from(dy / (60.0 * self.scale))), (x, y));
        }
        if self.file_wheel(dy, self.shift) {
            return;
        }
        if let Some(Popup::Admin(a)) = &mut self.popup {
            if a.desk.side_at.contains(x, y) {
                a.desk.side = (a.desk.side - dy).max(0.0);
                return self.all();
            }
        }
        if let Some(scroll) = self.popup.as_mut().and_then(Popup::scroll) {
            *scroll = (*scroll - dy).max(0.0);
            return self.all();
        }
        match &mut self.popup {
            Some(Popup::Switcher { .. }) if self.touch.on => {
                self.menu_scroll = (self.menu_scroll - dy).max(0.);
                return self.all();
            }
            Some(Popup::Menu { .. }) => {
                self.menu_scroll = (self.menu_scroll - dy).max(0.0);
                return self.all();
            }
            Some(Popup::Zoom(_)) => return self.zoom_by(1.2f32.powf(dy / (60.0 * self.scale)), (x, y)),
            Some(Popup::Report(r)) => {
                r.scroll -= dy;
                return self.all();
            }
            Some(Popup::Polls(_)) => return self.poll_wheel(dy),
            Some(_) => return,
            None => {}
        }
        if matches!(self.screen, Screen::Login { .. }) && self.login.view.contains(x, y) {
            return self.login_scroll(self.login.at - dy);
        }
        if self.watch_wheel(dy) {
            return;
        }
        if let Some(c) = self.comp.as_mut().filter(|c| c.area.contains(x, y)) {
            c.scroll -= dy;
            return self.all();
        }
        if self.area_right.contains(x, y) {
            let mods = self.mod_open();
            let scroll = match (&mut self.search, &mut self.people) {
                (Some(s), _) => &mut s.scroll,
                _ if mods => match &mut self.modview {
                    Some(v) => v.scrolled(),
                    None => return,
                },
                (None, Some(p)) => &mut p.scroll,
                (None, None) if self.d.channels.get(&self.chan).is_some_and(|c| c.kind == 3) => &mut self.group_scroll,
                _ => return,
            };
            *scroll = (*scroll - dy).max(0.0);
            self.dirty = self.dirty.union(&self.area_right);
        } else if self.box_scrolls() && self.area_box.contains(x, y) {
            // Drawing keeps it within the text.
            self.ed_scroll -= dy;
            if self.format_at.empty() {
                self.dirty = self.dirty.union(&self.area_box);
            } else {
                self.all();
            }
        } else if self.area_msgs.contains(x, y) {
            let l = self.log();
            l.scroll = (l.scroll + dy).max(0.0);
            if l.loaded {
                l.error = None;
            }
            self.dirty = self.dirty.union(&self.area_msgs);
            self.hint_drop();
        } else if let Some(f) = self.forum.as_mut().filter(|f| f.id == self.chan && f.area.contains(x, y)) {
            f.scroll = (f.scroll - dy).max(0.0);
            self.all();
        } else if self.area_side.contains(x, y) {
            self.side_scroll = (self.side_scroll - dy).max(0.0);
            self.dirty = self.dirty.union(&self.area_side);
        } else if self.area_rail.contains(x, y) {
            self.rail_scroll = (self.rail_scroll - dy).max(0.0);
            self.dirty = self.dirty.union(&self.area_rail);
        }
    }

    pub fn key(&mut self, e: KeyIn) {
        if matches!(self.popup, Some(Popup::Verify(_))) {
            return self.verify_key(e);
        }
        if !self.hot_key(&e) {
            self.plain_key(e);
        }
    }

    /// Takes a key that works wherever the focus is: a shortcut, one that is about to
    /// become a shortcut, or Esc for what the pointer holds.
    pub fn hot_key(&mut self, e: &KeyIn) -> bool {
        if self.cropping() && !e.ctrl && !e.alt {
            return false;
        }
        if self.steer_end() && e.k == K::Esc {
            return true;
        }
        if self.screen != Screen::Main {
            return false;
        }
        if e.k == K::Esc && (self.tab_interrupt() || self.haul_cancel()) {
            return true;
        }
        if e.k == K::Esc && self.voice.carry.take().is_some() {
            self.all();
            return true;
        }
        if matches!(self.popup, Some(Popup::Settings { page: me::Page::Look, .. }))
            && e.ctrl
            && !e.shift
            && !e.alt
            && e.text.eq_ignore_ascii_case("z")
            && self.can_undo_theme()
        {
            self.act(Act::Make(maker::Do::Undo));
            return true;
        }
        let used = self.capture_key(e) || self.shortcut(e) || self.tab_key(e);
        if used && self.popup.is_some() {
            self.keyboard_start();
        }
        used
    }

    /// Any other key.
    pub fn plain_key(&mut self, e: KeyIn) {
        if self.cropping() {
            return self.crop_key(&e);
        }
        self.same_field();
        if matches!(self.popup, Some(Popup::Movie)) {
            use crate::film::Control;
            match (e.k, e.text.as_str()) {
                (K::Left, _) => return self.control_film(Control::By(-5000)),
                (K::Right, _) => return self.control_film(Control::By(5000)),
                (K::Char, " " | "k" | "K") => return self.control_film(Control::Toggle),
                (K::Char, "m" | "M") => return self.control_film(Control::Mute),
                (K::Char, "f" | "F") => return self.control_film(Control::Large),
                (K::Home, _) => return self.control_film(Control::By(-86_400_000)),
                _ => {}
            }
        }
        if matches!(self.screen, Screen::Login { .. }) && self.login_key(&e) {
            return;
        }
        if self.line_key(&e) || self.mod_key(&e) || self.navigate(&e) {
            return;
        }
        if matches!(self.screen, Screen::Server { .. }) {
            return self.server_key(e);
        }
        if self.screen != Screen::Main {
            if e.k == K::Enter && matches!(self.screen, Screen::Login { busy: false, .. }) {
                self.act(Act::Login);
            }
            return;
        }
        let ch = if e.ctrl && e.k == K::Char { e.text.to_lowercase() } else { String::new() };
        if self.popup.is_some() {
            return self.popup_key(e);
        }
        if self.pick_key(&e) {
            return;
        }
        if e.k == K::Esc && self.search.is_some() && self.comp.is_none() {
            return self.act(Act::CloseSearch);
        }
        if self.sel.is_some() && e.k == K::Esc {
            self.sel = None;
            return self.all();
        }
        if self.search.as_ref().is_some_and(|s| s.focus) && self.offer_key(&e) {
            return;
        }
        if let Some(s) = self.search.as_mut().filter(|s| s.focus) {
            match e.k {
                K::Esc => return self.act(Act::CloseSearch),
                K::Enter => return self.find(None),
                _ if self.line.edit(&mut s.q, &e) => {
                    self.offer();
                    return self.all();
                }
                K::Char if ch == "v" => return self.paste(),
                _ => return,
            }
        }
        if let Some(c) = &mut self.comp {
            let n = c.items.len();
            match e.k {
                K::PgUp | K::PgDn => {
                    c.sel = if e.k == K::PgUp { 0 } else { n - 1 };
                    return self.all();
                }
                K::Up | K::Tab if e.k == K::Up || e.shift => {
                    c.sel = (c.sel + n - 1) % n;
                    return self.all();
                }
                K::Down => {
                    c.sel = (c.sel + 1) % n;
                    return self.all();
                }
                K::Tab | K::Enter if !e.shift => {
                    let s = c.sel;
                    return self.accept(s);
                }
                K::Esc => {
                    self.awaiting_names = false;
                    self.comp = None;
                    return self.all();
                }
                _ => {}
            }
        }
        if self.recorder.is_some() {
            if e.k == K::Esc {
                self.act(Act::Record(crate::audio::Record::Discard));
            }
            return;
        }
        if self.in_forum() && self.forum_key(&e) {
            return;
        }
        let page = self.area_msgs.h as f32 * 0.85;
        // Where nothing can be written, keys only scroll and copy.
        let shut = self.d.silenced(self.chan).is_some();
        match (e.k, ch.as_str()) {
            (K::Enter, _) if !e.shift && !shut => self.send(),
            (K::Up, _) if self.ed_text.is_empty() && self.editing.is_none() => {
                let me = self.d.me.id;
                let last = self.log().msgs.iter().rev().find(|m| m.author.id == me && m.editable());
                if let Some(id) = last.map(|m| m.id).filter(|_| !shut) {
                    self.act(Act::Edit(id));
                }
            }
            (K::Esc, _) if self.watch_size(false) => {}
            (K::Esc, _) => {
                self.awaiting_names = false;
                if self.reply.is_some() || self.editing.is_some() {
                    self.act(Act::CancelCtx);
                } else if !self.mod_escape() {
                    self.kept = 0;
                    self.act(Act::Bottom);
                    self.read_here();
                }
            }
            (K::PgUp, _) => {
                self.log().scroll += page;
                self.all();
            }
            (K::PgDn, _) => {
                let l = self.log();
                l.scroll = (l.scroll - page).max(0.0);
                self.all();
            }
            (_, "c") if self.sel.is_some() && self.ed.copy_selection().is_none() => {
                let t = self.selected();
                self.copy(&t);
            }
            _ if shut => {}
            (_, "v") => self.paste(),
            (_, "z") if !e.alt => self.undo_text(e.shift),
            (_, "y") if !e.alt && !e.shift => self.undo_text(true),
            _ => match self.composer_key(&e) {
                Edited::No => {}
                Edited::Moved => {
                    self.awaiting_names = false;
                    self.comp = None;
                    self.all();
                }
                Edited::Copied(t) => self.copy(&t),
                Edited::Changed(cut) => {
                    if let Some(t) = cut {
                        self.copy(&t);
                    }
                    let (offered, empty) = (self.comp.is_some(), self.ed_text.is_empty());
                    let count = self.ed_count;
                    self.edited();
                    // Once the box is full, more lines scroll inside it without moving the chat.
                    let same = self.ed.with_buffer(|b| {
                        let lines = b.layout_runs().take(9).count().max(1) as i32;
                        let lh = b.metrics().line_height as i32;
                        lines * lh == self.area_ed.h.min(9 * lh)
                    });
                    // The microphone button is only there beside an empty line.
                    let same = same && empty == self.ed_text.is_empty();
                    let same = same && self.format_at.empty();
                    if same && !self.area_ed.empty() && !offered && self.comp.is_none() {
                        let area = if count.is_some() || self.ed_count.is_some() {
                            self.lay.draft
                        } else {
                            self.area_ed.intersect(&self.lay.draft)
                        };
                        self.dirty = self.dirty.union(&area);
                    } else {
                        self.all();
                    }
                }
            },
        }
    }

    pub fn paste(&self) {
        if !self.headless {
            crate::paste(self.input_tx());
        }
    }

    /// Text from the clipboard goes wherever typing goes.
    fn pasted(&mut self, t: &str) {
        if self.cfg.streamer && self.popup.as_ref().is_some_and(Popup::private_form) {
            return;
        }
        self.same_field();
        let t = t.replace("\r\n", "\n");
        let line = t.replace('\n', " ");
        if let Screen::Server { address, error, warn, busy: false } = &mut self.screen {
            self.line.put(address, &line);
            *error = None;
            *warn = false;
            return self.all();
        }
        if self.screen != Screen::Main {
            return;
        }
        let soon = Some(Instant::now() + Duration::from_millis(350));
        match &mut self.popup {
            Some(Popup::Ask(a)) => self.line.put(&mut a.q, &line),
            Some(Popup::Note(f)) => f.paste(&mut self.fonts.pages, &t),
            Some(Popup::Bug(f)) => f.paste(&mut self.fonts.pages, &t),
            Some(Popup::Profile(_)) if self.cfg.streamer => return,
            Some(Popup::Profile(Sheet { quick: Some(q), .. })) => q.paste(&mut self.fonts.pages, &t),
            Some(Popup::Case(_)) => return self.case_paste(&line),
            Some(Popup::Admin(a)) if a.page.searches() => {
                self.line.put(&mut a.q, &line);
                return self.admin_typed();
            }
            Some(Popup::Admin(_)) => {
                self.desk_paste(&t);
                return;
            }
            Some(Popup::Make(_)) => return self.make_paste(&line),
            Some(
                Popup::Settings { page: me::Page::Keys | me::Page::Find, q, scroll }
                | Popup::Friends { q, scroll, .. }
                | Popup::Group(crate::group::Pick { q, scroll, .. }),
            ) => {
                self.line.put(q, &line);
                *scroll = 0.0;
            }
            Some(Popup::Fonts(p)) => {
                self.line.put(&mut p.q, &line);
                p.filter();
            }
            Some(Popup::Languages(l)) => {
                self.line.put(&mut l.q, &line);
                l.typed();
            }
            Some(Popup::Places(p)) => p.paste(&mut self.line, &line),
            Some(Popup::Switcher { q, sel, .. }) => {
                self.line.put(q, &line);
                *sel = 0;
                let q = q.clone();
                self.menu_scroll = 0.;
                let found = self.switch_items(&q);
                if let Some(Popup::Switcher { items, .. }) = &mut self.popup {
                    *items = found;
                }
            }
            Some(Popup::Forward(f)) => f.paste(&mut self.line, &mut self.fonts.pages, &t),
            Some(Popup::Picker { q, .. }) => {
                self.line.put(q, &line);
                self.search_at = soon;
            }
            Some(Popup::Maker(_)) => return self.maker_paste(&line),
            Some(Popup::Settings { page: me::Page::Look, .. }) => return self.add_theme(&t),
            Some(Popup::Polls(_)) => self.poll_paste(&t),
            Some(_) => {
                let mut pages = std::mem::take(&mut self.fonts.pages);
                if let Some(f) = self.form() {
                    f.insert(&mut pages, &t);
                }
                self.fonts.pages = pages;
            }
            None => {
                if let Some(s) = self.search.as_mut().filter(|s| s.focus) {
                    self.line.put(&mut s.q, &line);
                    self.offer();
                } else if !self.forum_text(&line) && self.d.silenced(self.chan).is_none() {
                    let link = crate::format::masked_link(&self.ed, &t);
                    self.insert(link.as_deref().unwrap_or(&t));
                }
            }
        }
        self.all();
    }

    /// Asks for files. Without a display it makes one up.
    pub(crate) fn pick(&self, many: bool, to: impl Fn(String, Vec<u8>) -> Ev + Send + 'static) {
        if self.headless {
            let mut png = std::io::Cursor::new(Vec::new());
            let _ = image::DynamicImage::new_rgb8(2, 2).write_to(&mut png, image::ImageFormat::Png);
            return (self.net.tx)(to("picked.png".into(), png.into_inner()));
        }
        crate::pick_files(self.net.tx.clone(), many, Some(Box::new(to)));
    }

    /// Marks the open channel as read at once, and takes away what points at new messages.
    fn read_here(&mut self) {
        let chan = self.chan;
        if self.d.fresh(chan) || self.d.mentions(chan) > 0 {
            self.ack(chan);
        }
        self.ack_at = None;
        let log = self.log();
        (log.mark, log.told) = (0, true);
        self.all();
    }

    pub fn typed(&mut self, s: &str) {
        self.key(KeyIn { k: K::Char, text: s.into(), ctrl: false, shift: false, alt: false });
    }

    fn popup_key(&mut self, e: KeyIn) {
        if matches!(self.popup, Some(Popup::Zone(_))) {
            return self.zone_keypress(&e);
        }
        if matches!(self.popup, Some(Popup::Polls(_))) {
            return self.poll_key(e);
        }
        if e.k == K::Esc {
            return self.close();
        }
        if self.cfg.streamer && self.popup.as_ref().is_some_and(Popup::private_form) {
            return;
        }
        if e.ctrl && e.k == K::Char && e.text.eq_ignore_ascii_case("v") {
            return self.paste();
        }
        if matches!(self.popup, Some(Popup::Note(_))) {
            return self.note_key(&e);
        }
        if matches!(self.popup, Some(Popup::Bug(_))) {
            return self.trouble_key(&e);
        }
        if matches!(self.popup, Some(Popup::Profile(_))) {
            return self.card_key(&e);
        }
        if self.form().is_some() {
            return self.form_key(e);
        }
        if matches!(self.popup, Some(Popup::Case(_))) {
            return self.case_key(&e);
        }
        if matches!(self.popup, Some(Popup::Report(_))) {
            return self.report_key(&e);
        }
        if matches!(self.popup, Some(Popup::Admin(_))) {
            return self.admin_key(&e);
        }
        if matches!(self.popup, Some(Popup::Make(_))) {
            return self.make_key(&e);
        }
        if matches!(self.popup, Some(Popup::Maker(_))) {
            return self.maker_key(&e);
        }
        if matches!(self.popup, Some(Popup::Places(_))) {
            return self.join_key(&e);
        }
        if matches!(self.popup, Some(Popup::Forward(_))) {
            return self.forward_key(e);
        }
        let mut search = false;
        if self.zooming() {
            if e.ctrl && e.text.eq_ignore_ascii_case("c") && !self.hide_downloads(self.chan) {
                if let Some(Popup::Zoom(z)) = &self.popup {
                    return self.copy_picture(z.still());
                }
            }
            let fitted = matches!(&self.popup, Some(Popup::Zoom(z)) if z.k <= 1.0);
            let step = self.px(80.0) as f32;
            let (dx, dy) = match (e.k, e.text.as_str()) {
                (_, "+" | "=") => return self.act(Act::ZoomBy(1)),
                (_, "-" | "_") => return self.act(Act::ZoomBy(-1)),
                (_, "0") => return self.act(Act::ZoomBy(0)),
                (K::Left, _) if fitted => return self.step_picture(-1),
                (K::Right, _) if fitted => return self.step_picture(1),
                (K::Left, _) => (step, 0.0),
                (K::Right, _) => (-step, 0.0),
                (K::Up, _) => (0.0, step),
                (K::Down, _) => (0.0, -step),
                _ => return,
            };
            let (size, scale) = (self.size, self.scale);
            if let Some(Popup::Zoom(z)) = &mut self.popup {
                z.off = (z.off.0 + dx, z.off.1 + dy);
                z.hold(size, scale);
            }
            return self.all();
        }
        match &mut self.popup {
            Some(Popup::Fonts(p)) => match e.k {
                K::Up | K::Down => p.step(e.k == K::Down),
                K::Enter => {
                    if let Some(act) = p.selected() {
                        return self.act(act);
                    }
                }
                _ if self.line.edit(&mut p.q, &e) => p.filter(),
                _ => {}
            },
            Some(Popup::Languages(l)) => match e.k {
                K::Up | K::Down => l.step(e.k == K::Down),
                K::Enter => {
                    if let Some(act) = l.chosen() {
                        return self.act(act);
                    }
                }
                _ if self.line.edit(&mut l.q, &e) => l.typed(),
                _ => {}
            },
            Some(Popup::File(w)) => {
                let (line, page) = (40.0 * self.scale, self.size.1 as f32 * 0.8);
                match e.k {
                    K::Up => w.at.1 -= line,
                    K::Down => w.at.1 += line,
                    K::PgUp => w.at.1 -= page,
                    K::PgDn => w.at.1 += page,
                    K::Left => w.at.0 -= line,
                    K::Right => w.at.0 += line,
                    K::Home => w.at = (0.0, 0.0),
                    K::End => w.at.1 = f32::MAX,
                    _ => {}
                }
            }
            Some(Popup::Accounts { sel }) => {
                let sel = *sel;
                return self.accounts_key(sel, e.k);
            }
            Some(Popup::Switcher { q, sel, items }) => match e.k {
                K::Up => *sel = sel.saturating_sub(1),
                K::Down => *sel = (*sel + 1).min(items.len().saturating_sub(1)),
                K::Enter => {
                    if let Some(choice) = items.get(*sel).copied() {
                        return self.act(choice.act());
                    }
                }
                _ if self.line.edit(q, &e) => {
                    *sel = 0;
                    let q = q.clone();
                    self.menu_scroll = 0.;
                    let found = self.switch_items(&q);
                    if let Some(Popup::Switcher { items, .. }) = &mut self.popup {
                        *items = found;
                    }
                }
                _ => {}
            },
            Some(Popup::Ask(a)) => {
                if e.k == K::Enter {
                    return self.answer();
                }
                self.line.edit(&mut a.q, &e);
            }
            Some(
                Popup::Settings { page: me::Page::Keys | me::Page::Find, q, scroll }
                | Popup::Friends { q, scroll, .. }
                | Popup::Group(crate::group::Pick { q, scroll, .. }),
            ) => {
                if self.line.edit(q, &e) {
                    *scroll = 0.0;
                }
            }
            Some(Popup::Picker { q, scroll, .. }) => {
                if e.k == K::Enter {
                    return self.fetch_grid(false);
                }
                if self.line.edit(q, &e) {
                    *scroll = 0.0;
                    search = true;
                }
            }
            _ => {}
        }
        if search {
            self.search_at = Some(Instant::now() + Duration::from_millis(350));
        }
        self.all();
    }

    /// What Ctrl+K lists. "draft:" looks through unfinished messages instead.
    pub fn switch_items(&self, q: &str) -> Vec<crate::switcher::Choice> {
        #[cfg(target_os = "android")]
        if self.sharing() {
            return self.destinations(q);
        }
        match q.trim_start().strip_prefix("draft:") {
            Some(q) => self.drafts_like(q).into_iter().map(crate::switcher::Choice::Channel).collect(),
            None if self.touch.on => crate::switcher::ranked(
                &self.d,
                self.trail.iter().map(|v| v.chan),
                self.chan,
                q,
                48,
                |c| !matches!(c, crate::switcher::Choice::Settings(_, p) if !self.has_page(p)),
            ),
            None => crate::switcher::choices(&self.d, self.trail.iter().map(|v| v.chan), self.chan, q),
        }
    }

    /// Channels that were open, the latest first.
    pub(crate) fn opened_last(&self) -> Vec<Id> {
        let mut out = Vec::new();
        for v in self.trail.iter().rev() {
            if !out.contains(&v.chan) {
                out.push(v.chan);
            }
        }
        out
    }

    /// Channels with an unfinished message, most recently active first.
    pub fn drafts_like(&self, q: &str) -> Vec<Id> {
        let q = q.trim().trim_start_matches(['#', '@']).to_lowercase();
        let mut v: Vec<(bool, std::cmp::Reverse<Id>, Id)> = self
            .d
            .channels
            .values()
            .filter(|c| (c.has_text() || c.is_forum()) && self.has_draft(c.id) && self.d.can_in(c.id, 10))
            .filter_map(|c| {
                let n = self.d.chan_name(c.id).to_lowercase();
                let g = self.d.guild(c.guild_id).map(|g| g.name.to_lowercase()).unwrap_or_default();
                let all = q.split_whitespace().all(|w| n.contains(w) || g.contains(w));
                all.then_some((!n.starts_with(&q), std::cmp::Reverse(c.last_message_id), c.id))
            })
            .collect();
        v.sort_unstable();
        v.into_iter().map(|t| t.2).collect()
    }

    // ---- time ----

    /// When `tick` next has something to do, if ever.
    pub fn next_wake(&mut self) -> Option<Instant> {
        let mut v = [
            self.confirmed.as_ref().map(|p| p.until),
            self.toast.as_ref().map(|t| t.1),
            self.flash.map(|f| f.1),
            self.ack_at,
            self.search_at,
            self.tidy_at,
            self.midnight,
            self.minute,
            self.translation_wake(),
            (!self.voice.hidden).then(|| self.imgs.retry_at()).flatten(),
            self.pull_at,
            self.hush,
            self.notice_at,
            self.slow_wake(),
            self.forum.as_ref().and_then(|f| f.at),
            self.tip.as_ref().and_then(|t| t.at),
            self.hint.as_ref().and_then(|h| h.at),
            self.peek.as_ref().and_then(|p| p.at),
            self.motion.at.filter(|_| !self.motion.paced),
            self.toast_wake(),
            self.voice_wake(),
            self.shots_wake(),
            self.graph_wake(),
            self.upload_wake(),
            self.back_wake(),
            self.pop_deadline(),
            self.player.as_ref().map(|p| p.wake),
            self.recorder.as_ref().and_then(|r| r.wake),
            self.poll_wake(),
            self.status_at,
            self.updates.at,
            self.count_wake(),
            self.mod_wake(),
            self.finger_wake(),
        ]
        .into_iter()
        .flatten()
        .min();
        if self.offline.is_none() {
            if let Some(t) = self.ask.wake(Instant::now()) {
                v = Some(v.map_or(t, |v| v.min(t)));
            }
        }
        for t in &self.typing {
            v = Some(v.map_or(t.2, |v| v.min(t.2)));
        }
        if self.dots_move() {
            v = Some(v.map_or(self.dot_at, |v| v.min(self.dot_at)));
        }
        if self.focused && !self.voice.hidden {
            if let Some((at, _)) = self.imgs.next_frame(&self.anims) {
                v = Some(v.map_or(at, |v| v.min(at)));
            }
        }
        v
    }

    fn dots_move(&self) -> bool {
        self.focused && !self.voice.hidden && self.cfg.animate && !self.dots.is_empty()
    }

    /// After every batch of events. Most of them bring no `tick`, which is only for times.
    pub fn settled(&mut self) {
        self.band_fit();
        self.upload_tick(Instant::now());
        self.stay_awake();
        self.ask_trouble();
    }

    pub fn tick(&mut self) {
        let now = Instant::now();
        if self.confirmed.as_ref().is_some_and(|p| p.until <= now) {
            self.confirmed = None;
        }
        if self.offline.is_none() {
            self.send_asks();
        }
        self.count_people(now);
        self.finger_tick(now);
        self.mod_tick(now);
        self.voice_tick(now);
        self.shots_tick(now);
        self.graph_tick(now);
        self.back_tick(now);
        self.pop_tick(now);
        self.audio_tick(now);
        self.record_tick(now);
        if self.toast_wake().is_some_and(|t| t <= now) {
            self.toast_moves();
        }
        if !self.motion.paced && self.motion.at.is_some_and(|t| t <= now) {
            self.motion_step(now);
        }
        self.poll_tick(now);
        self.status_tick(now);
        if self.updates.at.is_some_and(|t| t <= now) {
            self.check_updates(false);
        }
        if self.dots_move() && self.dot_at <= now {
            self.dot = (self.dot + 1) % 3;
            self.dot_at = now + Duration::from_millis(350);
            for r in &self.dots {
                self.dirty = self.dirty.union(r);
            }
        }
        if self.toast.as_ref().is_some_and(|t| t.1 <= now) {
            self.toast = None;
            self.all();
        }
        if self.flash.is_some_and(|f| f.1 <= now) {
            self.flash = None;
            self.dirty = self.dirty.union(&self.area_msgs);
        }
        if self.ack_at.is_some_and(|t| t <= now) {
            self.ack_at = None;
            let c = self.chan;
            // What is kept from before doesn't show what is new until the answer comes.
            let at_end = self.logs.get(&c).is_some_and(|l| l.loaded && l.old.is_none() && !l.newer && l.scroll < 40.0);
            if self.reading_chat() && (at_end || self.in_forum()) && (self.d.fresh(c) || self.d.mentions(c) > 0) {
                self.ack(c);
            }
        }
        if self.forum.as_ref().and_then(|f| f.at).is_some_and(|t| t <= now) {
            self.search_posts();
        }
        if self.hint.as_ref().and_then(|h| h.at).is_some_and(|t| t <= now) {
            self.hint_show();
        }
        self.peek_show(now);
        if self.tip.as_ref().and_then(|t| t.at).is_some_and(|t| t <= now) {
            self.tip_ask();
        }
        if self.pull_at.is_some_and(|t| t <= now) {
            self.pull();
        }
        self.slow_tick();
        self.notice_tick(now);
        self.translate_again(now);
        if !self.voice.hidden {
            self.dirty = self.dirty.union(&self.imgs.retry_area(now));
        }
        if self.hush.is_some_and(|t| t <= now) {
            self.hush = None;
            self.all();
        }
        if self.tidy_at.is_some_and(|t| t <= now) {
            self.tidy_at = None;
            self.fonts.trim();
            crate::give_back_memory();
        }
        if self.search_at.is_some_and(|t| t <= now) {
            match &self.popup {
                Some(Popup::Admin(a)) => {
                    let (g, own) = (a.guild, a.page == Page::Members);
                    self.search_at = None;
                    if own {
                        self.fetch_people(g, false);
                    } else {
                        self.fetch_found();
                    }
                }
                Some(Popup::Make(_)) => {
                    self.search_at = None;
                    self.find_guests();
                }
                _ => {}
            }
            self.fetch_grid(false);
        }
        if self.midnight.is_some_and(|t| t <= now) {
            self.midnight = None;
            self.all();
        }
        if self.minute.is_some_and(|t| t <= now) {
            self.minute = None;
            self.all();
        }
        let n = self.typing.len();
        self.typing.retain(|t| t.2 > now);
        if n != self.typing.len() {
            self.all();
        }
        if self.focused && !self.voice.hidden {
            if let Some((_, key)) = self.imgs.next_frame(&self.anims).filter(|(at, _)| *at <= now) {
                self.imgs.step(key, now, &self.net.tx);
            }
        }
    }

    /// The window title and the matching count on the app icon.
    pub fn title(&self) -> (String, u32) {
        if self.cfg.streamer || self.screen != Screen::Main {
            return ("nyxr".into(), 0);
        }
        let d = &self.d;
        // What waits for the other accounts counts as well.
        let n = d.channels.values().fold(self.beside.unread(), |sum, c| sum.saturating_add(d.attention(c)));
        let base = if self.chan == 0 { "nyxr".into() } else { format!("{} - nyxr", self.d.chan_name(self.chan)) };
        if n > 0 {
            (format!("({n}) {base}"), if self.cfg.app_badge { n } else { 0 })
        } else {
            (base, 0)
        }
    }
}

/// Changes a message to what its update says.
fn amend(m: &mut Message, p: MessagePatch) {
    if let (Some(old), Some(new)) = (&mut m.poll, p.poll) {
        old.merge(*new);
    }
    if let Some(c) = p.content {
        m.content = c;
    }
    if p.edited_timestamp.is_some() {
        m.edited_timestamp = p.edited_timestamp;
    }
    if let Some(e) = p.embeds {
        m.embeds = e;
    }
    if let Some(a) = p.attachments {
        m.attachments = a;
    }
    if let Some(flags) = p.flags {
        m.flags = flags;
    }
    if let Some(p) = p.pinned {
        m.pinned = p;
    }
    if let Some(u) = p.mentions {
        m.mentions = u;
    }
    if p.call.is_some() {
        m.call = p.call;
    }
}

fn text_key(s: &str) -> Id {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut h = DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

fn theme_mtime(name: &str) -> Option<std::time::SystemTime> {
    std::fs::metadata(theme::dir().join(format!("{name}.toml"))).ok()?.modified().ok()
}

pub enum Edited {
    No,
    Moved,
    Copied(String),
    /// With what was cut, if it was.
    Changed(Option<String>),
}

/// Applies one key to an editor, or takes back what others did. `many` allows more than
/// one line.
pub fn edit_key(ed: &mut Editor<'static>, fonts: &mut Fonts, e: &KeyIn, many: bool) -> Edited {
    if let Some(redo) = crate::undo::asked(e) {
        let done = fonts.pages.turn(ed, &mut fonts.fs, redo);
        return if done { Edited::Changed(None) } else { Edited::No };
    }
    let selected = ed.selection_bounds().is_some_and(|(a, b)| a != b);
    let writes = match e.k {
        K::Char if e.ctrl => selected && e.text.eq_ignore_ascii_case("x"),
        K::Char => !e.alt,
        K::Enter => many,
        k => matches!(k, K::Back | K::Del),
    };
    if !writes {
        return apply_key(ed, fonts, e, many);
    }
    let alone = selected || e.ctrl || e.k == K::Enter;
    fonts.pages.before(ed, (!alone).then_some(e.k));
    let done = apply_key(ed, fonts, e, many);
    fonts.pages.after(ed);
    done
}

/// The key itself.
pub(crate) fn apply_key(ed: &mut Editor<'static>, fonts: &mut Fonts, e: &KeyIn, many: bool) -> Edited {
    let fs = &mut fonts.fs;
    let mv = match (e.k, e.ctrl) {
        (K::Left, false) => Motion::Left,
        (K::Right, false) => Motion::Right,
        (K::Left, true) => Motion::LeftWord,
        (K::Right, true) => Motion::RightWord,
        (K::Home, true) => Motion::BufferStart,
        (K::End, true) => Motion::BufferEnd,
        (K::Home, false) => Motion::Home,
        (K::End, false) => Motion::End,
        (K::Down, _) => Motion::Down,
        (K::Up, _) => Motion::Up,
        (K::Enter, _) if many => {
            ed.action(fs, Action::Enter);
            return Edited::Changed(None);
        }
        (K::Back | K::Del, ctrl) => {
            if ctrl && ed.selection() == Selection::None {
                ed.set_selection(Selection::Normal(ed.cursor()));
                ed.action(fs, Action::Motion(if e.k == K::Back { Motion::LeftWord } else { Motion::RightWord }));
            }
            ed.action(fs, if e.k == K::Back { Action::Backspace } else { Action::Delete });
            return Edited::Changed(None);
        }
        (K::Char, true) => {
            return match e.text.to_lowercase().as_str() {
                "a" => {
                    let start = cosmic_text::Cursor::new(0, 0);
                    ed.set_cursor(start);
                    ed.set_selection(Selection::Normal(start));
                    ed.action(fs, Action::Motion(Motion::BufferEnd));
                    Edited::Moved
                }
                "c" => ed.copy_selection().map_or(Edited::No, Edited::Copied),
                "x" => match ed.copy_selection() {
                    Some(t) => {
                        ed.delete_selection();
                        Edited::Changed(Some(t))
                    }
                    None => Edited::No,
                },
                _ => Edited::No,
            }
        }
        (K::Char, false) if !e.alt => {
            ed.insert_string(&e.text, None);
            return Edited::Changed(None);
        }
        _ => return Edited::No,
    };
    if e.shift && ed.selection() == Selection::None {
        ed.set_selection(Selection::Normal(ed.cursor()));
    } else if !e.shift {
        ed.set_selection(Selection::None);
    }
    ed.action(fs, Action::Motion(mv));
    Edited::Moved
}

/// Edits text whose cursor is always at its end.
pub fn edit_line(q: &mut String, e: &KeyIn) -> bool {
    crate::line::Line::default().edit(q, e)
}

/// Stands in while the real one is drawn.
pub(crate) fn no_editor() -> Editor<'static> {
    Editor::new(Buffer::new_empty(Metrics::new(14.0, 20.0)))
}

pub fn emoji_token(e: &Emoji) -> String {
    format!("<{}:{}:{}>", if e.animated { "a" } else { "" }, e.name, e.id)
}

/// A press in a text field: one places the cursor, two in a row take the word,
/// three the line, and with shift (0) the selection reaches to there.
pub fn press_text(ed: &mut Editor<'static>, fs: &mut FontSystem, (x, y): (i32, i32), n: u8) {
    match n {
        0 => return ed.action(fs, Action::Drag { x, y }),
        3 => return ed.action(fs, Action::TripleClick { x, y }),
        _ => ed.action(fs, Action::Click { x, y }),
    }
    if n != 2 {
        return;
    }
    let at = ed.cursor();
    let (a, b) = ed.with_buffer(|b| b.lines.get(at.line).map_or((0, 0), |l| word_at(l.text(), at.index)));
    if a < b {
        ed.set_selection(Selection::Normal(Cursor::new(at.line, a)));
        ed.set_cursor(Cursor::new(at.line, b));
    }
}

/// The word around a place in a line, or the run of other signs there.
pub fn word_at(s: &str, at: usize) -> (usize, usize) {
    let kind = |c: char| if c.is_alphanumeric() || c == '_' || c == '\'' { 0 } else { 1 + u8::from(c.is_whitespace()) };
    let (left, right) = s.split_at(at.min(s.len()));
    // Between two kinds the word counts, on whichever side it is.
    let near = [right.chars().next(), left.chars().next_back()];
    let Some(k) = near.into_iter().flatten().map(kind).min() else { return (at, at) };
    let a = left.trim_end_matches(|c| kind(c) == k).len();
    let b = s.len() - right.trim_start_matches(|c| kind(c) == k).len();
    (a, b)
}

#[test]
fn words_around_a_place() {
    let s = "the quick-brown fox  é";
    for (at, word) in [(0, "the"), (3, "the"), (4, "quick"), (9, "quick"), (10, "brown"), (20, "  "), (23, "é")] {
        let (a, b) = word_at(s, at);
        assert_eq!(&s[a..b], word, "at {at}");
    }
    assert_eq!(word_at("", 0), (0, 0));
}

/// Adds or removes one person's reaction. Repeats of our own are ignored,
/// because the change was already shown when it was clicked.
fn react(m: &mut Message, e: &Emoji, mine: bool, add: bool) {
    let i = m.reactions.iter().position(|r| r.emoji == *e);
    match (i, add) {
        (Some(i), true) => {
            let r = &mut m.reactions[i];
            if !(mine && r.me) {
                r.count += 1;
                r.me |= mine;
            }
        }
        (None, true) => m.reactions.push(Reaction { emoji: e.clone(), count: 1, me: mine }),
        (Some(i), false) => {
            let r = &mut m.reactions[i];
            if mine && !r.me {
                return;
            }
            r.count = r.count.saturating_sub(1);
            r.me &= !mine;
            if r.count == 0 {
                m.reactions.remove(i);
            }
        }
        _ => {}
    }
}

/// Replaces `:name:` outside code, links and existing `<:name:id>` tokens.
pub(crate) fn shortcodes(s: &str, find: &dyn Fn(&str) -> Option<String>) -> String {
    let mut out = String::with_capacity(s.len());
    let mut code = false;
    let mut i = 0;
    let mut prev = ' ';
    while i < s.len() {
        let c = s[i..].chars().next().unwrap();
        if c == '`' {
            code = !code;
        }
        if c == ':' && !code && !prev.is_alphanumeric() && prev != '<' && prev != '/' {
            if let Some(e) = s[i + 1..].find(':') {
                let name = &s[i + 1..i + 1 + e];
                let ok = name.len() > 1 && name.chars().all(|c| c.is_alphanumeric() || "_+-".contains(c));
                if let Some(r) = ok.then(|| find(name)).flatten() {
                    out += &r;
                    i += e + 2;
                    prev = ' ';
                    continue;
                }
            }
        }
        out.push(c);
        prev = c;
        i += c.len_utf8();
    }
    out
}

#[cfg(test)]
#[path = "app_tests.rs"]
mod flow;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_few_notifications_wait_for_a_click() {
        let mut all: Vec<_> = (0..50).map(|_| Waits::new()).collect();
        assert_eq!(all.iter().flatten().count(), 8);
        all.clear();
        assert!(Waits::new().is_some());
    }

    #[test]
    fn shortcodes_leave_code_links_and_tokens_alone() {
        let f = |n: &str| (n == "hi").then(|| "<:hi:1>".to_string());
        assert_eq!(
            shortcodes("a :hi: b:hi: `:hi:` <:hi:9> :no: :hi::hi:", &f),
            "a <:hi:1> b:hi: `:hi:` <:hi:9> :no: <:hi:1><:hi:1>"
        );
        assert_eq!(shortcodes("12:30:45 é: :", &f), "12:30:45 é: :");
    }

    #[test]
    fn zooming_keeps_the_point_and_the_picture_in_sight() {
        let mut z = Zoom { w: 1600, h: 900, ..Default::default() };
        let size = (1000, 800);
        let at = (700, 420);
        let old = z.rect(size, 1.0);
        z.by(3.0, at, size, 1.0);
        let new = z.rect(size, 1.0);
        let part = |r: Rect| (at.0 - r.x) as f32 / r.w as f32;
        assert!((part(old) - part(new)).abs() < 0.01);
        z.off = (9e5, -9e5);
        z.hold(size, 1.0);
        let r = z.rect(size, 1.0);
        assert!(r.x == 0 && r.bottom() == size.1);
        z.by(0.0, at, size, 1.0);
        assert_eq!((z.k, z.off), (1.0, (0.0, 0.0)));
        // Never asked for larger than it is.
        z.k = 9.0;
        assert!(960.0 * z.sharp(960) <= 1600.5);
    }

    #[test]
    fn own_reaction_is_counted_once() {
        let mut m = Message::default();
        let e = Emoji { name: "👍".into(), ..Default::default() };
        react(&mut m, &e, true, true);
        react(&mut m, &e, true, true);
        react(&mut m, &e, false, true);
        assert_eq!((m.reactions[0].count, m.reactions[0].me), (2, true));
        react(&mut m, &e, true, false);
        react(&mut m, &e, true, false);
        assert_eq!((m.reactions[0].count, m.reactions[0].me), (1, false));
        react(&mut m, &e, false, false);
        assert!(m.reactions.is_empty());
    }

    #[test]
    fn notification_rules() {
        let mut d = Data { me: User { id: 1, ..Default::default() }, ..Default::default() };
        d.channels.insert(5, Channel { id: 5, guild_id: 9, parent_id: 6, ..Default::default() });
        d.channels.insert(6, Channel { id: 6, guild_id: 9, kind: 4, ..Default::default() });
        let mut s =
            GuildSettings { guild_id: 9, message_notifications: 1, suppress_everyone: true, ..Default::default() };
        s.channel_overrides
            .insert("6".into(), Override { muted: true, message_notifications: Some(3), ..Default::default() });
        d.gset.insert(9, s);
        assert!(d.muted(5) && !d.hushed(5) && d.hushed(6));
        assert_eq!(d.level(&d.channels[&5].clone()), 1);
        let mut m = Message { guild_id: 9, mention_everyone: true, ..Default::default() };
        assert!(!d.pings_me(&m));
        m.mentions.push(User { id: 1, ..Default::default() });
        assert!(d.pings_me(&m));
    }

    #[test]
    fn background_messages_only_dirty_the_lists_when_something_changes() {
        let (net, _, _) = crate::net::fake("http://127.0.0.1:1".into());
        let mut a = App::new(net, Config::from_table(Default::default()), 1.);
        a.headless = true;
        a.screen = Screen::Main;
        a.d.me.id = 1;
        a.d.guilds.push(Guild { id: 9, name: "G".into(), ..Default::default() });
        a.d.channels.insert(10, Channel { id: 10, guild_id: 9, name: "open".into(), ..Default::default() });
        a.d.channels.insert(11, Channel { id: 11, guild_id: 9, name: "other".into(), ..Default::default() });
        a.chan = 10;
        a.place = Place::Guild(9);
        a.resize(1200, 800, 1.);
        a.area_rail = Rect::new(0, 0, 64, 800);
        a.area_side = Rect::new(64, 0, 220, 800);
        a.area_msgs = Rect::new(284, 48, 700, 680);
        a.dirty = Rect::default();
        let msg = |id, channel_id| Message {
            id,
            channel_id,
            guild_id: 9,
            author: User { id: 2, username: "bob".into(), ..Default::default() },
            content: "hi".into(),
            ..Default::default()
        };
        // First unread message in another channel dirties rail and sidebar, not chat.
        a.on_ev(Ev::Create(Box::new(msg(100, 11))));
        assert!(a.dirty == a.area_rail.union(&a.area_side));
        // A second message in that already-unread channel needs no repaint at all.
        a.dirty = Rect::default();
        a.on_ev(Ev::Create(Box::new(msg(101, 11))));
        assert!(a.dirty.empty());
        // A message in the open channel dirties only the message list.
        a.on_ev(Ev::Create(Box::new(msg(102, 10))));
        assert!(a.dirty == a.area_msgs);
    }

    #[test]
    fn a_message_in_the_open_chat_repaints_the_order_of_chats() {
        let (net, _, _) = crate::net::fake("http://127.0.0.1:1".into());
        let mut a = App::new(net, Config::from_table(Default::default()), 1.);
        a.headless = true;
        a.focused = true;
        a.screen = Screen::Main;
        a.d.me.id = 1;
        for (id, last) in [(10, 50), (11, 60)] {
            a.d.channels.insert(id, Channel { id, kind: 1, last_message_id: last, ..Default::default() });
        }
        a.chan = 10;
        a.place = Place::Dms;
        a.resize(1200, 800, 1.);
        a.area_side = Rect::new(64, 0, 220, 800);
        a.area_msgs = Rect::new(284, 48, 700, 680);
        a.dirty = Rect::default();
        assert_eq!(a.d.dms(), [11, 10]);
        a.on_ev(Ev::Create(Box::new(Message {
            id: 100,
            channel_id: 10,
            author: User { id: 2, username: "bob".into(), ..Default::default() },
            content: "hi".into(),
            ..Default::default()
        })));
        assert_eq!(a.d.dms(), [10, 11]);
        assert!(a.dirty.intersect(&a.area_side) == a.area_side);
    }

    #[test]
    fn chat_partial_repaints_leave_no_stale_pixels_and_keep_off_clip_hits() {
        use crate::canvas::Canvas;
        let (net, _, _) = crate::net::fake("http://127.0.0.1:1".into());
        let mut a = App::new(net, Config::from_table(Default::default()), 1.);
        a.headless = true;
        a.focused = true;
        a.screen = Screen::Main;
        a.d.me = User { id: 1, username: "me".into(), ..Default::default() };
        a.d.guilds.push(Guild { id: 9, name: "G".into(), ..Default::default() });
        a.d.channels.insert(10, Channel { id: 10, guild_id: 9, name: "open".into(), ..Default::default() });
        a.d.channels.insert(11, Channel { id: 11, guild_id: 9, name: "other".into(), ..Default::default() });
        a.d.users.insert(2, User { id: 2, username: "bob".into(), ..Default::default() });
        a.chan = 10;
        a.place = Place::Guild(9);
        a.cfg.people = true;
        a.people = Some(People {
            guild: 9,
            chan: 10,
            thread: false,
            rows: HashMap::from([
                (0, MemberRow::Group("Online".into(), 1, 0)),
                (1, MemberRow::Person(2, Some(Mark::Online), String::new())),
            ]),
            total: 2,
            scroll: 0.0,
            asked: vec![],
            all: vec![],
        });
        let mut log = Log { loaded: true, ..Default::default() };
        log.msgs.push(Message {
            id: 100 << 22,
            channel_id: 10,
            guild_id: 9,
            author: User { id: 2, username: "bob".into(), ..Default::default() },
            content: "hello".into(),
            ..Default::default()
        });
        a.logs.insert(10, log);
        a.resize(1200, 800, 1.);

        let check = |a: &mut App, buf: &mut Vec<u32>, label: &str| {
            let (w, h) = a.size;
            let full = Rect::new(0, 0, w, h);
            let resized = buf.len() != (w * h) as usize;
            if resized {
                *buf = vec![0; (w * h) as usize];
            }
            let dirty = std::mem::take(&mut a.dirty).intersect(&full);
            let clip = if resized { full } else { dirty };
            if !clip.empty() {
                a.paint(&mut Canvas { buf, w, clip });
            }
            let mut fresh = vec![0; (w * h) as usize];
            a.paint(&mut Canvas { buf: &mut fresh, w, clip: full });
            assert!(*buf == fresh, "stale pixels after {label} (clip {clip:?})");
        };

        let side_hits = |a: &App| -> Vec<(Rect, u8, Id)> {
            a.hits
                .iter()
                .filter(|h| !a.area_msgs.contains(h.r.x, h.r.y))
                .filter_map(|h| match h.act {
                    Act::Open(id) if id == 10 || id == 11 => Some((h.r, 1, id)),
                    Act::Profile(2) => Some((h.r, 2, 2)),
                    _ => None,
                })
                .collect()
        };

        let mut buf = Vec::new();
        check(&mut a, &mut buf, "initial");
        let full_side_hits = side_hits(&a);
        assert_eq!(full_side_hits.len(), 3);

        // New message in open channel triggers partial repaint of area_msgs only; off-clip hits stay intact.
        let m2_id = 200 << 22;
        a.on_ev(Ev::Create(Box::new(Message {
            id: m2_id,
            channel_id: 10,
            guild_id: 9,
            author: User { id: 2, username: "bob".into(), ..Default::default() },
            content: "second message".into(),
            ..Default::default()
        })));
        assert!(a.dirty == a.area_msgs);
        let partial_clip = std::mem::take(&mut a.dirty);
        let w = a.size.0;
        a.paint(&mut Canvas { buf: &mut buf, w, clip: partial_clip });
        assert_eq!(side_hits(&a), full_side_hits);
        let mut fresh = vec![0; buf.len()];
        a.paint(&mut Canvas { buf: &mut fresh, w, clip: Rect::new(0, 0, a.size.0, a.size.1) });
        assert!(buf == fresh, "stale pixels after new message");

        // Edit message.
        a.on_ev(Ev::Update(Box::new(MessagePatch {
            id: m2_id,
            channel_id: 10,
            content: Some("edited message".into()),
            ..Default::default()
        })));
        check(&mut a, &mut buf, "edit");

        // Reaction add and remove.
        let rev = ReactionEv {
            user_id: 1,
            channel_id: 10,
            message_id: m2_id,
            emoji: Emoji { id: 0, name: "👍".into(), animated: false },
        };
        a.on_ev(Ev::Reaction { ev: rev.clone(), add: true });
        check(&mut a, &mut buf, "reaction add");
        a.on_ev(Ev::Reaction { ev: rev, add: false });
        check(&mut a, &mut buf, "reaction remove");

        // Delete message.
        a.on_ev(Ev::Delete { channel: 10, ids: vec![m2_id] });
        check(&mut a, &mut buf, "delete");

        // Open and close a menu popup.
        a.popup = Some(Popup::Menu { x: 400, y: 200, items: vec![("Item".into(), Act::Block)] });
        a.all();
        check(&mut a, &mut buf, "menu open");
        a.popup = None;
        a.all();
        check(&mut a, &mut buf, "menu close");

        // Lists that let the background through don't pile up.
        std::rc::Rc::make_mut(&mut a.theme).colors.sidebar = 0x8022_3344;
        a.all();
        check(&mut a, &mut buf, "see-through lists");
        a.all();
        check(&mut a, &mut buf, "see-through lists again");

        // Theme change and resize.
        std::rc::Rc::make_mut(&mut a.theme).colors.bg = 0xff18_1c24;
        a.all();
        check(&mut a, &mut buf, "theme change");
        a.resize(960, 640, 1.);
        check(&mut a, &mut buf, "resize");
    }
}
