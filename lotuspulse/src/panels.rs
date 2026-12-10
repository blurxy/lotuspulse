use crate::connect::{self, Change, Client, Row, State};
use std::{
    path::PathBuf,
    sync::mpsc::{self, Receiver},
    thread,
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Action {
    Change(Client, Change),
    Retry(Client),
    ConnectAll,
    CopySetup,
    Release(String),
    Unload(String),
    Config(Client),
    Fix(Client),
    CpuSetup,
    HeatLog,
    Storage,
    DataFolder,
    Done,
    Settings,
    Skin(lotuspulse_core::SkinId),
    Mode(lotuspulse_core::Theme),
}

#[derive(Clone, Copy)]
pub enum Tone {
    Normal,
    Muted,
    Good,
    Warning,
    Error,
}

pub struct Button {
    pub caption: &'static str,
    pub hint: String,
    pub action: Action,
}

impl Button {
    pub fn new(caption: &'static str, hint: impl Into<String>, action: Action) -> Self {
        Self {
            caption,
            hint: hint.into(),
            action,
        }
    }
}

pub struct Line {
    pub title: String,
    pub detail: String,
    pub glyph: Option<&'static str>,
    pub tone: Tone,
    pub button: Option<Button>,
    pub section: bool,
    pub fleet: Option<crate::fleet::Row>,
}

impl Line {
    pub fn new(title: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            detail: detail.into(),
            glyph: None,
            tone: Tone::Normal,
            button: None,
            section: false,
            fleet: None,
        }
    }

    pub fn section(title: &'static str) -> Self {
        Self {
            section: true,
            ..Self::new(title, "")
        }
    }

    pub fn button(
        mut self,
        caption: &'static str,
        hint: impl Into<String>,
        action: Action,
    ) -> Self {
        self.button = Some(Button::new(caption, hint, action));
        self
    }

    pub fn tone(mut self, tone: Tone) -> Self {
        self.tone = tone;
        self
    }

    pub fn height(&self) -> i32 {
        if let Some(row) = &self.fleet {
            row.height()
        } else if self.section {
            29
        } else if self.detail.is_empty() {
            35
        } else {
            48
        }
    }
}

pub fn appearance(config: &lotuspulse_core::Config) -> Vec<Line> {
    use lotuspulse_core::Theme;
    let mut lines = vec![Line::section("Skin")];
    for &(id, skin) in crate::skins::AVAILABLE {
        let selected = config.skin() == id;
        lines.push(Line::new(skin.name, skin.credit).tone(Tone::Muted).button(
            if selected { "✓ Selected" } else { "Select" },
            "Apply this skin.",
            Action::Skin(id),
        ));
    }
    lines.push(Line::section("Mode"));
    for (mode, label) in [
        (Theme::System, "Follow Windows"),
        (Theme::Light, "Light"),
        (Theme::Dark, "Dark"),
    ] {
        lines.push(Line::new(label, "").button(
            if config.mode() == mode {
                "✓ Selected"
            } else {
                "Select"
            },
            "Apply this color mode.",
            Action::Mode(mode),
        ));
    }
    lines.push(
        Line::new(
            "Monitoring and startup",
            "Sampling, thresholds, notifications and login.",
        )
        .button(
            "Configure…",
            "Open monitoring and startup settings.",
            Action::Settings,
        ),
    );
    lines
}

pub struct Connect {
    pub rows: Vec<Row>,
    pub busy: bool,
    reply: Option<Receiver<Reply>>,
    pub destination: Option<Client>,
}

struct Reply {
    row: Option<Row>,
    feedback: Option<(bool, String)>,
    finished: bool,
}

pub enum Job {
    Scan,
    Retry(Client),
    Edit(Client, Change),
    All(Vec<Client>),
}

impl Connect {
    pub fn new() -> Self {
        Self {
            rows: Vec::new(),
            busy: false,
            reply: None,
            destination: None,
        }
    }

    pub fn start(&mut self, job: Job, wake: impl Fn() + Send + 'static) {
        if self.busy {
            return;
        }
        let (send, receive) = mpsc::channel();
        self.reply = Some(receive);
        self.busy = true;
        thread::spawn(move || {
            let answer = |reply| {
                let _ = send.send(reply);
                wake();
            };
            let exe = match connect::binary() {
                Ok(exe) => exe,
                Err(_) => {
                    answer(Reply {
                        row: None,
                        feedback: Some((
                            false,
                            "LotusPulse could not locate its MCP executable.".into(),
                        )),
                        finished: true,
                    });
                    return;
                }
            };
            let report = |row, feedback| {
                answer(Reply {
                    row,
                    feedback,
                    finished: false,
                })
            };
            match job {
                Job::Scan => {
                    for client in Client::ALL {
                        report(Some(connect::detect(client, &exe)), None);
                    }
                }
                Job::Retry(client) => report(Some(connect::detect(client, &exe)), None),
                Job::Edit(client, change) => {
                    let (row, feedback) = edit(client, &exe, change);
                    report(Some(row), Some(feedback));
                }
                Job::All(clients) => {
                    let count = clients.len();
                    let mut successes = 0;
                    for client in clients {
                        let (row, (ok, feedback)) = edit(client, &exe, Change::Connect);
                        successes += usize::from(ok);
                        report(Some(row), (!ok).then_some((false, feedback)));
                    }
                    report(
                        None,
                        Some((
                            successes == count,
                            format!(
                                "Connected {successes} of {count} apps. Restart connected apps."
                            ),
                        )),
                    );
                }
            }
            answer(Reply {
                row: None,
                feedback: None,
                finished: true,
            });
        });
    }

    pub fn receive(&mut self) -> Option<(bool, String)> {
        let mut feedback = None;
        let Some(rx) = &self.reply else {
            return None;
        };
        while let Ok(reply) = rx.try_recv() {
            if let Some(mut row) = reply.row {
                if let Some(current) = self
                    .rows
                    .iter_mut()
                    .find(|current| current.client == row.client)
                {
                    row.restart |= current.state == row.state && current.restart;
                    *current = row;
                } else {
                    self.rows.push(row);
                }
            }
            if reply.feedback.is_some() {
                feedback = reply.feedback;
            }
            if reply.finished {
                self.busy = false;
                self.reply = None;
                break;
            }
        }
        feedback
    }

    pub fn candidates(&self) -> Vec<Client> {
        self.rows
            .iter()
            .filter(|row| row.state == State::Ready && row.client != Client::T3)
            .map(|row| row.client)
            .collect()
    }

    pub fn lines(&self) -> Vec<Line> {
        let available = self
            .rows
            .iter()
            .filter(|row| row.state != State::Absent && row.client != Client::T3)
            .count();
        let connected = self
            .rows
            .iter()
            .filter(|row| row.state == State::Current && row.client != Client::T3)
            .count();
        let all_set = !self.busy && available > 0 && available == connected;
        let mut top = if self.busy {
            Line::new("Checking AI apps", "Reading local connection settings…")
        } else if all_set {
            Line::new("All set ✓", format!("{connected} of {available} connected")).tone(Tone::Good)
        } else {
            Line::new(
                format!("{connected} of {available} connected"),
                "Restart each app after changing its connection.",
            )
        };
        top = if self.busy {
            top
        } else if !self.candidates().is_empty() {
            top.button(
                "Connect all",
                "Add the LotusPulse entry for each app marked Connect.",
                Action::ConnectAll,
            )
        } else {
            top.button("Done", "Return to Overview.", Action::Done)
        };
        let mut lines = vec![top];
        for client in Client::ALL {
            let row = self.rows.iter().find(|row| row.client == client);
            if row.is_some_and(|row| row.state == State::Absent) {
                continue;
            }
            let tone = match row.map(|row| row.state) {
                Some(State::Current) => Tone::Good,
                Some(State::Stale) => Tone::Warning,
                Some(State::Error) => Tone::Error,
                Some(State::Ready) => Tone::Normal,
                _ => Tone::Muted,
            };
            let status = row.map_or("Checking…".into(), |row| {
                if row.restart {
                    format!("{} · Restart this app", row.detail)
                } else {
                    row.detail.into()
                }
            });
            let mut line = Line::new(client.name(), status).tone(tone);
            line.glyph = Some(client.glyph());
            if !self.busy
                && let Some(row) = row
            {
                let hint = |verb: &str| {
                    format!("{verb} {} in {}", client.key(), display_path(client.path()))
                };
                line.button = match (client, row.state) {
                    (_, State::Absent) => None,
                    (Client::T3, _) => Some(Button::new(
                        "Copy setup",
                        "Copy instructions for the T3 Code MCP registry.",
                        Action::CopySetup,
                    )),
                    (_, State::Ready) => Some(Button::new(
                        "Connect",
                        hint("Add"),
                        Action::Change(client, Change::Connect),
                    )),
                    (_, State::Stale) => Some(Button::new(
                        "Update",
                        hint("Update"),
                        Action::Change(client, Change::Update),
                    )),
                    (_, State::Current) => Some(Button::new(
                        "Remove",
                        hint("Remove"),
                        Action::Change(client, Change::Remove),
                    )),
                    (_, State::Error) => {
                        Some(Button::new("Retry", hint("Check"), Action::Retry(client)))
                    }
                };
            }
            lines.push(line);
        }
        let missing: Vec<_> = self
            .rows
            .iter()
            .filter(|row| row.state == State::Absent)
            .map(|row| row.client.name())
            .collect();
        if !missing.is_empty() {
            lines.push(Line::new("Not installed", missing.join(" · ")).tone(Tone::Muted));
        }
        lines
    }
}

fn edit(client: Client, exe: &std::path::Path, change: Change) -> (Row, (bool, String)) {
    match connect::change(client, exe, change) {
        Ok(row) => (
            row,
            (
                true,
                format!(
                    "{} {}. Restart the app.",
                    client.name(),
                    if change == Change::Remove {
                        "disconnected"
                    } else {
                        "connected"
                    }
                ),
            ),
        ),
        Err(error) => (
            connect::detect(client, exe),
            (false, format!("{} · {error}", client.name())),
        ),
    }
}

fn display_path(path: Option<PathBuf>) -> String {
    let Some(path) = path else {
        return "the user configuration".into();
    };
    for (var, label) in [("APPDATA", "%APPDATA%"), ("USERPROFILE", "~")] {
        if let Some(base) = std::env::var_os(var)
            && let Ok(relative) = path.strip_prefix(base)
        {
            return format!(r"{label}\{}", relative.display());
        }
    }
    path.to_string_lossy().into_owned()
}

#[derive(Default)]
pub struct List {
    pub lines: Vec<Line>,
    pub scroll: i32,
    pub focused: Option<Action>,
    pub hover: Option<Action>,
    pub pressed: Option<Action>,
    pub feedback: Option<(bool, String)>,
}

pub const TOP: i32 = 51;
pub const FOOTER: i32 = 78;
pub fn button_width(width: i32) -> i32 {
    if width < 480 { 94 } else { 126 }
}

impl List {
    pub fn max_scroll(&self, height: i32) -> i32 {
        (self.lines.iter().map(Line::height).sum::<i32>() + TOP + FOOTER - height).max(0)
    }

    pub fn button_at(&self, x: i32, y: i32, width: i32, height: i32) -> Option<&Button> {
        if x < width - button_width(width) - 30
            || x > width - 30
            || !(TOP..height - FOOTER).contains(&y)
        {
            return None;
        }
        let mut top = TOP - self.scroll;
        for line in &self.lines {
            let bottom = top + line.height();
            if (top + 7..bottom - 7).contains(&y) {
                return line.button.as_ref();
            }
            top = bottom;
        }
        None
    }

    pub fn shift_focus(&mut self, reverse: bool, height: i32) {
        let choices: Vec<_> = self
            .lines
            .iter()
            .filter_map(|line| line.button.as_ref())
            .collect();
        if choices.is_empty() {
            return;
        }
        let current = choices
            .iter()
            .position(|button| Some(&button.action) == self.focused.as_ref());
        let target = if reverse {
            current
                .filter(|i| *i > 0)
                .map_or(choices.len() - 1, |i| i - 1)
        } else {
            current.map_or(0, |i| (i + 1) % choices.len())
        };
        self.focused = Some(choices[target].action.clone());
        self.hover = None;
        self.reveal_focus(height);
    }

    pub fn reveal_focus(&mut self, height: i32) {
        let mut top = 0;
        for line in &self.lines {
            let next = top + line.height();
            if line
                .button
                .as_ref()
                .is_some_and(|b| Some(&b.action) == self.focused.as_ref())
            {
                if top < self.scroll {
                    self.scroll = top;
                }
                if next > self.scroll + height - TOP - FOOTER {
                    self.scroll = (next - height + TOP + FOOTER).min(self.max_scroll(height));
                }
                break;
            }
            top = next;
        }
    }

    pub fn hint(&self) -> Option<&str> {
        let active = self.hover.as_ref().or(self.focused.as_ref())?;
        self.lines
            .iter()
            .filter_map(|line| line.button.as_ref())
            .find(|button| &button.action == active)
            .map(|button| button.hint.as_str())
    }
}
