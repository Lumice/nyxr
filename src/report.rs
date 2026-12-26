//! Fluxer supplies the questions. Keep the answers here until the person presses Send.
use crate::app::{Act, App, KeyIn, Popup, K};
use crate::canvas::{Canvas, Rect};
use crate::model::Id;
use crate::net::Ev;
use crate::text::{self, Run};
use serde_json::{json, Value};
use std::time::Instant;

const OTHER: &str = "Please make this report in Fluxer's own app.";
const URGENT: &str = "If someone is in immediate danger, contact local emergency services.";

#[derive(Clone, Debug)]
pub enum Target {
    Message(Id, Id, Id),
    User(Id, Id),
    Guild(Id),
}

impl Target {
    fn kind(&self) -> &'static str {
        match self {
            Self::Message(..) => "message",
            Self::User(..) => "user",
            Self::Guild(_) => "guild",
        }
    }

    fn person(&self) -> Id {
        match *self {
            Self::Message(_, _, u) | Self::User(u, _) => u,
            Self::Guild(_) => 0,
        }
    }

    pub fn item(self) -> (String, Act) {
        ("Report".into(), Act::Report(Do::Open(self)))
    }

    fn fields(&self) -> Value {
        match *self {
            Self::Message(c, m, _) => json!({"channel_id":c.to_string(),"message_id":m.to_string()}),
            Self::User(u, 0) => json!({"user_id":u.to_string()}),
            Self::User(u, g) => json!({"user_id":u.to_string(),"guild_id":g.to_string()}),
            Self::Guild(g) => json!({"guild_id":g.to_string()}),
        }
    }
}

#[derive(Clone, Debug)]
pub enum Do {
    Open(Target),
    Pick(usize),
    Tick(usize),
    Next,
    Back,
    Send,
    Block,
    Retry,
}

enum Page {
    Loading,
    Screen(String),
    Review,
    Sending,
    Sent,
    Notice(String, String),
    Failed(String),
    Unknown,
}

pub struct Report {
    started: Instant,
    target: Target,
    preview: String,
    flow: Value,
    page: Page,
    steps: Vec<Value>,
    checked: Vec<String>,
    error: String,
    buttons: Vec<Act>,
    focus: usize,
    reveal: bool,
    pub scroll: f32,
}

// Missing and null fields mean the same thing.
fn word(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}

fn list(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}

fn named<'a>(v: &'a Value, id: &str) -> Option<&'a Value> {
    list(v).iter().find(|x| !id.is_empty() && word(&x["id"]) == id)
}

fn valid(id: &str) -> bool {
    (1..=48).contains(&id.len())
}

fn screen(flow: &Value, id: &str) -> Page {
    let Some(s) = named(&flow["screens"], id) else { return Page::Unknown };
    let check = &s["checklist"];
    let opts = list(&s["options"]);
    let items = list(&check["items"]);
    let min = check["min_checked"].as_u64().unwrap_or(1);
    if !valid(id)
        || word(&s["title"]).is_empty()
        || opts.iter().chain(items).any(|x| !valid(word(&x["id"])) || word(&x["label"]).is_empty())
        || (!check.is_null() && !(1..=items.len().min(32) as u64).contains(&min))
        || (check.is_null() && opts.is_empty() && word(&s["next_screen_id"]).is_empty())
    {
        return Page::Unknown;
    }
    Page::Screen(id.into())
}

fn start(flow: &Value, kind: &str) -> Page {
    if !(1..=64).contains(&word(&flow["revision_hash"]).len())
        || word(&flow["locale"]).len() > 35
        || !matches!(word(&flow["surface"]), "" | "in_app")
        || !flow["target_type"].is_null() && flow["target_type"] != kind
    {
        return Page::Unknown;
    }
    screen(flow, word(&flow["start_screen_id"]))
}

impl Report {
    fn show(&mut self, page: Page) {
        self.page = page;
        self.buttons.clear();
        self.focus = 0;
        self.scroll = 0.0;
        self.error.clear();
        self.checked.clear();
    }

    fn body(&self) -> Value {
        let mut b = self.target.fields();
        b["revision_hash"] = self.flow["revision_hash"].clone();
        if !word(&self.flow["locale"]).is_empty() {
            b["locale"] = self.flow["locale"].clone();
        }
        b["steps"] = json!(self.steps);
        b
    }

    fn back(&mut self) {
        if let Some(last) = self.steps.pop() {
            self.show(screen(&self.flow, word(&last["screen_id"])));
            self.checked = list(&last["item_ids"]).iter().map(|x| word(x).into()).collect();
        }
    }

    fn advance(&mut self, d: Do) -> Option<String> {
        let Page::Screen(id) = &self.page else { return None };
        let s = named(&self.flow["screens"], id)?;
        let mut step = json!({"screen_id":id});
        let check = &s["checklist"];
        let items = list(&check["items"]);
        let outcome = match d {
            Do::Tick(i) => {
                let key = word(&items.get(i)?["id"]);
                if let Some(i) = self.checked.iter().position(|v| v == key) {
                    self.checked.remove(i);
                } else if self.checked.len() < 32 {
                    self.checked.push(key.into());
                }
                return None;
            }
            Do::Pick(i) => {
                let opt = list(&s["options"]).get(i)?;
                step["option_id"] = opt["id"].clone();
                &opt["outcome"]
            }
            Do::Next if !check.is_null() => {
                let keys: Vec<_> =
                    items.iter().map(|x| word(&x["id"])).filter(|k| self.checked.iter().any(|v| v == k)).collect();
                if keys.len() < check["min_checked"].as_u64().unwrap_or(1) as usize || keys.len() > 32 {
                    return None;
                }
                step["item_ids"] = json!(keys);
                &check["outcome"]
            }
            Do::Next => &json!({"type":"screen","screen_id":s["next_screen_id"]}),
            _ => return None,
        };
        let page = match word(&outcome["type"]) {
            "screen" if self.steps.len() < 15 => screen(&self.flow, word(&outcome["screen_id"])),
            "submit" => Page::Review,
            "end" if outcome["notice_id"].is_null() => Page::Notice("No report sent".into(), String::new()),
            "end" => match named(&self.flow["notices"], word(&outcome["notice_id"])) {
                Some(n) => Page::Notice(word(&n["title"]).into(), word(&n["body"]).into()),
                None => Page::Unknown,
            },
            "link" if crate::links::host(word(&outcome["url"])).is_some() => return Some(word(&outcome["url"]).into()),
            _ => Page::Unknown,
        };
        self.steps.push(step);
        self.show(page);
        None
    }
}

impl App {
    fn open_report(&mut self, target: Target) {
        let kind = target.kind();
        let preview = match target {
            Target::Message(c, m, u) => {
                let guild = self.guild_of(c);
                let msg = self.logs.get(&c).and_then(|l| l.msgs.iter().find(|x| x.id == m));
                let name = match msg {
                    Some(x) if u == 0 => x.author.display().to_owned(),
                    _ => self.d.user_name(u, guild),
                };
                let body = msg
                    .map(|x| {
                        crate::polls::brief(x).unwrap_or_else(|| {
                            text::plain(&self.cfg.display, &self.veil(&x.content), &|s| self.d.mention(s, guild).0)
                        })
                    })
                    .unwrap_or_default();
                let mut sample: String = body.chars().take(180).collect();
                if sample.is_empty() {
                    sample = format!("Message {m}");
                } else if body.len() > sample.len() {
                    sample.push('…');
                }
                format!("Message from {name}\n{sample}")
            }
            Target::User(u, g) => {
                let name = self.d.user_name(u, g);
                match self.d.guild(g) {
                    Some(server) => format!("Profile of {name} in {}", server.name),
                    None => format!("Profile of {name}"),
                }
            }
            Target::Guild(g) => format!("Server · {}", self.d.guild(g).map_or("", |x| &x.name)),
        };
        let started = Instant::now();
        self.over(Popup::Report(Box::new(Report {
            started,
            target,
            preview,
            flow: Value::Null,
            page: Page::Loading,
            steps: vec![],
            checked: vec![],
            error: String::new(),
            buttons: vec![],
            focus: 0,
            reveal: false,
            scroll: 0.0,
        })));
        self.net.job(move |h| {
            let path = format!("/reports/flows/{kind}?surface=in_app&locale=en-US");
            Some(Ev::ReportFlow(started, h.get(&path)))
        });
    }

    pub fn report_flow(&mut self, started: Instant, result: Result<Value, String>) {
        let Some(Popup::Report(r)) = &mut self.popup else { return };
        if r.started != started {
            return;
        }
        match result {
            Ok(flow) => {
                r.show(start(&flow, r.target.kind()));
                r.flow = flow;
            }
            Err(e) => r.show(Page::Failed(e)),
        }
        self.all();
    }

    pub fn reported(&mut self, started: Instant, result: Result<(), (String, String)>) {
        if let Some(Popup::Report(r)) =
            self.popup.as_mut().filter(|p| matches!(p, Popup::Report(r) if r.started == started))
        {
            match result {
                Ok(()) => r.show(Page::Sent),
                Err((code, _)) if matches!(code.as_str(), "REPORT_FLOW_OUTDATED" | "INVALID_REPORT_FLOW_ANSWERS") => r
                    .show(Page::Failed(
                        "Fluxer couldn't use these answers. Start again with the latest questions.".into(),
                    )),
                Err((code, _)) if code == "CONFLICT" => {
                    r.show(Page::Notice("Already reported".into(), String::new()));
                }
                Err((code, e))
                    if code == "REPORT_BANNED"
                        || code.starts_with("CANNOT_REPORT_")
                        || code.starts_with("UNKNOWN_") =>
                {
                    r.show(Page::Notice("Report declined".into(), e));
                }
                Err((_, e)) => {
                    r.show(Page::Review);
                    r.error = e;
                }
            }
            self.all();
        } else {
            self.say(result.map_or_else(|(_, e)| e, |()| "Report sent.".into()));
        }
    }

    pub fn report(&mut self, d: Do) {
        if let Do::Open(t) = d {
            return self.open_report(t);
        }
        let Some(Popup::Report(r)) = &mut self.popup else { return };
        match d {
            Do::Send if matches!(r.page, Page::Review) => {
                let path = format!("/reports/flows/{}/submissions", r.target.kind());
                let b = r.body();
                let started = r.started;
                r.show(Page::Sending);
                self.net.post(move |h| Some(Ev::Reported(started, h.coded("POST", &path, b))));
            }
            Do::Retry => {
                let t = r.target.clone();
                self.open_report(t);
            }
            Do::Block if matches!(r.page, Page::Sent) => {
                let u = r.target.person();
                if u != 0 && !self.d.blocked(u) {
                    self.act(self.block_person(u));
                }
            }
            Do::Back if !matches!(r.page, Page::Sent | Page::Sending) => r.back(),
            _ => {
                if let Some(url) = r.advance(d) {
                    self.act(self.leads(false, &url));
                }
            }
        }
    }

    pub fn report_key(&mut self, e: &KeyIn) {
        let Some(Popup::Report(r)) = &mut self.popup else { return };
        let n = r.buttons.len();
        if n == 0 {
            return;
        }
        match e.k {
            K::Back | K::Left => return self.act(Act::Report(Do::Back)),
            K::Enter | K::Char if e.k == K::Enter || e.text == " " => {
                let a = r.buttons[r.focus].clone();
                return self.act(a);
            }
            K::Down | K::Up | K::Tab => {
                let prev = e.k == K::Up || e.k == K::Tab && e.shift;
                r.focus = (r.focus + if prev { n - 1 } else { 1 }) % n;
                r.reveal = true;
            }
            K::PgDn | K::PgUp => r.scroll += self.size.1 as f32 * if e.k == K::PgDn { 0.5 } else { -0.5 },
            K::Home => r.scroll = 0.0,
            K::End => r.scroll = f32::MAX,
            _ => return,
        }
        self.all();
    }
}

enum Row {
    Title(String),
    Note(String),
    Warning(String),
    Button(String, Do),
}

impl Report {
    fn questions(&self, s: &Value, rows: &mut Vec<Row>) {
        rows.push(Row::Title(word(&s["title"]).into()));
        if s["urgent"] == true {
            rows.push(Row::Warning(URGENT.into()))
        }
        for k in ["subtitle", "options_heading"] {
            if let Some(t) = s[k].as_str() {
                rows.push(Row::Note(t.into()))
            }
        }
        let check = &s["checklist"];
        if !check.is_null() {
            let min = check["min_checked"].as_u64().unwrap_or(1) as usize;
            rows.push(Row::Note(if min == 1 {
                "Choose one or more.".into()
            } else {
                format!("Choose at least {min}.")
            }));
            for (i, item) in list(&check["items"]).iter().enumerate() {
                let mark = if self.checked.iter().any(|k| k == word(&item["id"])) { "[x]" } else { "[ ]" };
                let mut label = format!("{mark}  {}", word(&item["label"]));
                if let Some(desc) = item["description"].as_str() {
                    label += &format!("\n{desc}")
                }
                rows.push(Row::Button(label, Do::Tick(i)));
            }
            if self.checked.len() >= min {
                rows.push(Row::Button("Next".into(), Do::Next))
            }
        } else {
            for (i, x) in list(&s["options"]).iter().enumerate() {
                let mut label = word(&x["label"]).to_string();
                if x["outcome"]["type"] == "link" {
                    label += " ↗"
                }
                rows.push(Row::Button(label, Do::Pick(i)));
            }
            if !word(&s["next_screen_id"]).is_empty() {
                rows.push(Row::Button("Next".into(), Do::Next))
            }
        }
    }

    fn review(&self, rows: &mut Vec<Row>) {
        rows.push(Row::Title("Check your report".into()));
        rows.push(Row::Note(self.preview.clone()));
        let mut urgent = false;
        for step in &self.steps {
            let Some(s) = named(&self.flow["screens"], word(&step["screen_id"])) else { continue };
            urgent |= s["urgent"] == true;
            if let Some(opt) = named(&s["options"], word(&step["option_id"])) {
                rows.push(Row::Note(word(&opt["label"]).into()));
            }
            for key in list(&step["item_ids"]) {
                if let Some(item) = named(&s["checklist"]["items"], word(key)) {
                    rows.push(Row::Note(format!("•  {}", word(&item["label"]))));
                }
            }
        }
        if urgent {
            rows.push(Row::Warning(URGENT.into()))
        }
        if !self.error.is_empty() {
            rows.push(Row::Warning(self.error.clone()))
        }
    }

    fn rows(&self, a: &App) -> Vec<Row> {
        let mut rows = vec![];
        match &self.page {
            Page::Loading => rows.push(Row::Title("Loading questions…".into())),
            Page::Sending => rows.push(Row::Title("Sending report…".into())),
            Page::Screen(id) => {
                if let Some(s) = named(&self.flow["screens"], id) {
                    self.questions(s, &mut rows)
                }
            }
            Page::Review => self.review(&mut rows),
            Page::Notice(title, body) => {
                rows.push(Row::Title(title.clone()));
                rows.push(Row::Note(body.clone()));
            }
            Page::Sent => {
                rows.push(Row::Title("Report sent.".into()));
                let u = self.target.person();
                if u != 0 && !a.d.blocked(u) {
                    rows.push(Row::Button(format!("Block {}", a.d.user_name(u, 0)), Do::Block));
                }
            }
            Page::Failed(e) => {
                rows.push(Row::Warning(e.clone()));
                rows.push(Row::Button("Start again".into(), Do::Retry));
            }
            Page::Unknown => rows.push(Row::Note(OTHER.into())),
        }
        rows
    }
}

impl App {
    pub fn report_view(&mut self, cv: &mut Canvas, r: &mut Report) {
        let t = self.theme.clone();
        let c = &t.colors;
        let p = self.px(18.0);
        let gap = self.px(8.0);
        let w = self.px(500.0).min(self.size.0 - 2 * gap);
        let inner = (w - 2 * p).max(1);
        let mut lines = vec![];
        let mut height = 0;
        r.buttons.clear();
        for row in r.rows(self) {
            let (s, col, bold, button) = match row {
                Row::Title(s) => (s, c.bright, true, None),
                Row::Note(s) => (s, c.text, false, None),
                Row::Warning(s) => (s, c.danger, false, None),
                Row::Button(s, d) => (s, c.bright, false, Some(d)),
            };
            if s.is_empty() {
                continue;
            }
            let pad = if button.is_some() { gap } else { 0 };
            let runs = [Run { text: s, st: if bold { text::BOLD } else { 0 }, span: None }];
            let size = t.fonts.size * if bold { 1.18 } else { 1.0 };
            let b = self.rich(&runs, size, col, (inner - 2 * pad).max(1), 0, false);
            let area = Rect::new(0, height, inner, b.h + 2 * pad);
            height += area.h + gap;
            let index = button.map(|d| {
                r.buttons.push(Act::Report(d));
                r.buttons.len() - 1
            });
            lines.push((area, b, col, index, pad));
        }
        let footer = self.px(34.0);
        let visible = height.min((self.size.1 - 2 * p - footer - 3 * gap).max(1));
        let h = visible + 2 * p + footer + gap;
        let panel = Rect::new((self.size.0 - w) / 2, (self.size.1 - h) / 2, w, h);
        self.panel(cv, panel);
        let body = Rect::new(panel.x + p, panel.y + p, inner, visible);
        let max = (height - visible) as f32;
        if r.reveal {
            if let Some((a, ..)) = lines.iter().find(|x| x.3 == Some(r.focus)) {
                r.scroll = r.scroll.max((a.bottom() - visible) as f32).min(a.y as f32);
            }
            r.reveal = false;
        }
        r.scroll = r.scroll.clamp(0.0, max);
        let rad = self.px(t.shape.radius as f32);
        let old = cv.push_clip(body);
        for (mut a, b, col, index, pad) in lines {
            a.x = body.x;
            a.y += body.y - r.scroll as i32;
            let hit = a.intersect(&body);
            if hit.empty() {
                continue;
            }
            if let Some(i) = index {
                let bg = c.input;
                let edge = if self.hot(&hit) {
                    c.bright
                } else if i == r.focus {
                    c.accent
                } else {
                    c.border
                };
                cv.boxed(a, rad, self.px(1.0), edge, bg);
                self.on(hit, r.buttons[i].clone());
            }
            self.fonts.draw(cv, &b.buf, a.x + pad, a.y + pad, col, &|_| true);
        }
        cv.clip = old;
        if max > 0.0 {
            let high = (visible * visible / height).max(gap);
            let top = body.y + ((visible - high) as f32 * r.scroll / max) as i32;
            cv.rrect(Rect::new(body.right() + gap, top, self.px(3.0), high), self.px(1.0), c.muted);
        }
        let y = body.bottom() + gap;
        let bw = self.px(92.0).min(inner / 3);
        let mut buttons = vec![("Close", Act::Close, body.x)];
        if !r.steps.is_empty() && !matches!(r.page, Page::Sending | Page::Sent) {
            buttons.push(("Back", Act::Report(Do::Back), body.right() - bw));
        }
        if matches!(r.page, Page::Review) {
            if let Some(back) = buttons.get_mut(1) {
                back.2 -= bw + gap;
            }
            buttons.push(("Send", Act::Report(Do::Send), body.right() - bw));
        }
        r.focus = r.focus.min(r.buttons.len() + buttons.len() - 1);
        for (label, act, x) in buttons {
            let a = Rect::new(x, y, bw, footer);
            if r.buttons.len() == r.focus {
                cv.boxed(a, rad, self.px(1.0), c.accent, c.raised);
            }
            r.buttons.push(act.clone());
            if matches!(act, Act::Report(Do::Send)) {
                self.danger_button(cv, a.inset(self.px(2.0)), label, act);
            } else {
                self.button(cv, a.inset(self.px(2.0)), label, act, false);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_and_null_fields_are_alike() {
        let mut f = json!({"revision_hash":"a","start_screen_id":"why",
            "screens":[{"id":"why","title":"Why?","options":null,"next_screen_id":"what"}]});
        assert!(matches!(start(&f, "message"), Page::Screen(_)));
        f["screens"][0]["checklist"] = Value::Null;
        f["screens"][0]["options"] = json!([]);
        assert!(matches!(start(&f, "message"), Page::Screen(_)));
        f["screens"][0]["next_screen_id"] = Value::Null;
        assert!(matches!(start(&f, "message"), Page::Unknown));
        assert!(matches!(start(&Value::Null, "user"), Page::Unknown));
    }

    #[test]
    fn only_the_final_path_goes_to_fluxer() {
        let flow = json!({"revision_hash":"a","start_screen_id":"why","screens":[
            {"id":"why","title":"Why?","options":[
                {"id":"new","label":"New","outcome":{"type":"future"}},
                {"id":"share","label":"Shared","outcome":{"type":"screen","screen_id":"what"}}]},
            {"id":"what","title":"What?","checklist":{"min_checked":2,
                "items":[{"id":"one","label":"One"},{"id":"two","label":"Two"}],"outcome":{"type":"submit"}}}]});
        let mut r = Report {
            started: Instant::now(),
            target: Target::User(3, 0),
            preview: String::new(),
            page: start(&flow, "user"),
            flow,
            steps: vec![],
            checked: vec![],
            error: String::new(),
            buttons: vec![],
            focus: 0,
            reveal: false,
            scroll: 0.0,
        };
        r.advance(Do::Pick(0));
        assert!(matches!(r.page, Page::Unknown));
        r.back();
        r.advance(Do::Pick(1));
        r.advance(Do::Tick(1));
        r.advance(Do::Next);
        assert!(matches!(r.page, Page::Screen(_)));
        r.advance(Do::Tick(0));
        r.advance(Do::Next);
        assert!(matches!(r.page, Page::Review));
        assert_eq!(
            r.body(),
            json!({"user_id":"3","revision_hash":"a","steps":[
            {"screen_id":"why","option_id":"share"},{"screen_id":"what","item_ids":["one","two"]}]})
        );
        r.back();
        assert_eq!(r.checked, ["one", "two"]);
    }
}
