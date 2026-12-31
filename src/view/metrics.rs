//! Logical pixels. Round only after applying the window scale.
use super::{App, TEXT};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Layout {
    #[default]
    Nyxr,
    Fluxer,
}

pub(crate) struct Metrics {
    pub lists: [i32; 2],
    pub rail: f32,
    pub server: f32,
    pub pitch: f32,
    pub header: f32,
    pub channel: f32,
    pub category: f32,
    pub voice: f32,
    pub indent: f32,
    pub icon: f32,
    pub step: f32,
    pub user: f32,
    pub inset: f32,
    pub call: f32,
    pub member: f32,
    pub picture: f32,
    pub text: f32,
    pub actions: f32,
    pub name: f32,
    pub divider: f32,
    pub reaction: f32,
    pub button: f32,
    pub composer: f32,
    pub tool_gap: f32,
}

const NYXR: Metrics = Metrics {
    lists: [232, 224],
    rail: 60.,
    server: 40.,
    pitch: 48.,
    header: 48.,
    channel: 28.,
    category: 28.,
    voice: 28.,
    indent: 28.,
    icon: 16.,
    step: 20.,
    user: 44.,
    inset: 0.,
    call: 62.,
    member: 40.,
    picture: 28.,
    text: TEXT,
    actions: 0.,
    name: 20.,
    divider: 28.,
    reaction: 26.,
    button: 28.,
    composer: 36.,
    tool_gap: 0.,
};

const FLUXER: Metrics = Metrics {
    lists: [320, 264],
    rail: 72.,
    server: 44.,
    pitch: 54.,
    header: 56.,
    channel: 33.,
    category: 36.,
    voice: 27.,
    indent: 34.,
    icon: 20.,
    step: 26.,
    user: 58.,
    inset: 6.,
    call: 90.,
    member: 42.,
    picture: 32.,
    text: 68.,
    actions: 48.,
    name: 22.,
    divider: 20.,
    reaction: 30.,
    button: 32.,
    composer: 58.,
    tool_gap: 8.,
};

/// For fingers, which need about 44 points to hit something.
const PHONE: Metrics = Metrics {
    rail: 68.,
    server: 48.,
    pitch: 58.,
    header: 56.,
    channel: 44.,
    category: 44.,
    voice: 44.,
    icon: 20.,
    step: 30.,
    user: 60.,
    call: 90.,
    member: 54.,
    picture: 36.,
    reaction: 44.,
    button: 44.,
    composer: 48.,
    ..NYXR
};

const PHONE_FLUXER: Metrics = Metrics {
    rail: 72.,
    server: 48.,
    pitch: 58.,
    channel: 44.,
    category: 44.,
    voice: 44.,
    user: 62.,
    member: 54.,
    picture: 36.,
    reaction: 44.,
    button: 44.,
    composer: 52.,
    ..FLUXER
};

impl Layout {
    pub(crate) fn metrics(self) -> &'static Metrics {
        match self {
            Self::Nyxr => &NYXR,
            Self::Fluxer => &FLUXER,
        }
    }
}

impl App {
    pub(crate) fn metrics(&self) -> &'static Metrics {
        match (self.touch.on, self.cfg.layout) {
            (false, l) => l.metrics(),
            (_, Layout::Nyxr) => &PHONE,
            (_, Layout::Fluxer) => &PHONE_FLUXER,
        }
    }

    pub(crate) fn fluxer(&self) -> bool {
        self.cfg.layout == Layout::Fluxer
    }
}
