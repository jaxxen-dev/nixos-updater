/* SPDX-License-Identifier: MIT
 * Copyright (C) 2026 Jaxxen
 */

mod style;
mod widgets;

use std::path::PathBuf;
use std::time::{Duration as Elapsed, Instant};

use iced::animation::Easing;
use iced::keyboard::{self, Key, key::Named};
use iced::widget::{button, canvas, column, container, mouse_area, row, scrollable, space, text};
use iced::{
    Alignment, Animation, Color, Element, Fill, Font, Size, Subscription, Task, Theme, clipboard,
    theme, time, window,
};
use jiff::tz::TimeZone;

use nixos_updater_common::paths::StateDir;
use nixos_updater_common::status::{self, boot_id, now};

use crate::bus::{self, Command, Event, TrayModel, TrayStatus};
use crate::config::{self, Config, Duration, Scheme};
use crate::fonts;
use crate::model::{self, Screen, Snapshot};
use crate::reminders::{self, Notice, UserState};
use crate::text as say;
use style::{Look, scale_alpha};
use widgets::{Bar, Emblem, Glyph};

const DETAILS_HEIGHT: f32 = 190.0;
const PENDING_TIMEOUT: Elapsed = Elapsed::from_secs(20);
/// At login the app can start before the desktop's notification server; reminders wait this long.
const SETTLE: Elapsed = Elapsed::from_secs(20);

#[derive(Debug, Clone, Copy)]
pub struct Fonts {
    pub regular: Font,
    pub bold: Font,
    pub mono: Font,
    pub size: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pending {
    Check,
    Update,
}

pub struct App {
    config: Config,
    ui_path: PathBuf,
    ui_text: Option<String>,
    desktop: Option<fonts::Desktop>,
    fonts: Fonts,
    bus: Option<bus::Handle>,
    state: StateDir,
    user_path: PathBuf,
    user: UserState,
    boot: Option<String>,
    tz: TimeZone,
    dark: bool,
    snapshot: Snapshot,
    screen: Screen,
    /// When systemd next starts the check, for the screen before the first one.
    next_check: Option<i64>,
    next_check_asked: Option<Instant>,
    pending: Option<(Pending, i64, Instant)>,
    window: Option<window::Id>,
    started: Instant,
    now: Instant,
    transition: Animation<bool>,
    snooze: Animation<bool>,
    progress: Animation<f32>,
    details: Option<String>,
    banner: Option<String>,
    login: bool,
    notice: Option<Notice>,
    tray: Option<TrayModel>,
}

#[derive(Debug, Clone)]
pub enum Message {
    Frame(Instant),
    Poll,
    FontLoaded,
    Bus(Event),
    Opened,
    CloseRequested(window::Id),
    Close,
    Drag,
    Escape,
    CheckNow,
    UpdateNow,
    ToggleSnooze,
    Snooze(Duration),
    RestartNow,
    Dismiss,
    TryAgain,
    ToggleDetails,
    CopyDetails,
}

impl App {
    pub fn new(
        config: Config,
        ui_path: PathBuf,
        desktop: Option<fonts::Desktop>,
        fonts: Fonts,
        bus: Option<bus::Handle>,
        show: bool,
        warning: Option<String>,
    ) -> (Self, Task<Message>) {
        let now = Instant::now();
        let user_path = UserState::path();
        let dark = config.ui.color_scheme == Scheme::Dark;
        let mut app = Self {
            state: StateDir::new(config.system.state_dir.clone()),
            user: UserState::load(&user_path),
            user_path,
            boot: boot_id(),
            tz: TimeZone::try_system().unwrap_or(TimeZone::UTC),
            dark,
            snapshot: Snapshot::default(),
            screen: Screen::NotChecked,
            next_check: None,
            next_check_asked: None,
            pending: None,
            window: None,
            started: now,
            now,
            transition: Animation::new(true),
            snooze: Animation::new(false),
            progress: Animation::new(0.0),
            details: None,
            banner: warning,
            login: true,
            notice: None,
            tray: None,
            ui_text: std::fs::read_to_string(&ui_path).ok(),
            ui_path,
            desktop,
            fonts,
            bus,
            config,
        };
        let refreshed = app.refresh();
        let task = if show { app.open() } else { Task::none() };
        (app, Task::batch([refreshed, task]))
    }

    /// Follows changes to the home-manager settings, which can come while the app runs.
    fn reload_ui(&mut self) -> Task<Message> {
        let text = std::fs::read_to_string(&self.ui_path).ok();
        if text == self.ui_text {
            return Task::none();
        }
        self.ui_text = text;
        let (ui, warning) = match &self.ui_text {
            Some(text) => config::parse::<config::Ui>(&self.ui_path, text),
            None => (config::Ui::default(), None),
        };
        if let Some(warning) = warning {
            eprintln!("nixos-updater: using the defaults: {warning}");
        }
        let fonts_changed = ui.style.font != self.config.ui.style.font
            || ui.style.monospace_font != self.config.ui.style.monospace_font
            || ui.style.font_size != self.config.ui.style.font_size;
        if ui.color_scheme != Scheme::Auto {
            self.dark = ui.color_scheme == Scheme::Dark;
        }
        self.config.ui = ui;
        self.tray = None;
        self.sync_tray();
        if fonts_changed {
            self.reload_fonts(true)
        } else {
            Task::none()
        }
    }

    /// Resolves the fonts again if the desktop's changed, or if `force`.
    fn reload_fonts(&mut self, force: bool) -> Task<Message> {
        let desktop = fonts::desktop(&fonts::Env::current());
        if !force && desktop == self.desktop {
            return Task::none();
        }
        self.desktop = desktop;
        let style = &self.config.ui.style;
        let found = fonts::load(
            style.font.as_deref(),
            style.monospace_font.as_deref(),
            style.font_size,
            self.desktop.as_ref(),
            &fonts::Fontconfig,
        );
        eprintln!("nixos-updater: fonts: {}", found.summary);
        self.fonts = Fonts {
            regular: found.regular,
            bold: found.bold,
            mono: found.mono,
            size: found.size,
        };
        Task::batch(
            found
                .data
                .into_iter()
                .map(|data| iced::font::load(data).map(|_| Message::FontLoaded)),
        )
    }

    fn duration(&self) -> Elapsed {
        Elapsed::from_millis(if self.config.ui.style.animations {
            self.config.ui.style.animation_ms
        } else {
            0
        })
    }

    fn animation<T>(&self, from: T) -> Animation<T>
    where
        T: Clone + Copy + PartialEq + iced::animation::Float,
    {
        Animation::new(from)
            .duration(self.duration())
            .easing(Easing::EaseOutCubic)
    }

    fn look(&self) -> Look {
        Look::new(&self.config.ui.style, self.dark)
    }

    fn ask_next_check(&mut self) {
        self.next_check_asked = Some(self.now);
        self.send(Command::NextCheck(self.config.system.check_timer.clone()));
    }

    fn send(&self, command: Command) {
        if let Some(bus) = &self.bus {
            bus.send(command);
        }
    }

    /// Rereads what the services wrote and follows it: the screen, the tray and reminders.
    fn refresh(&mut self) -> Task<Message> {
        let mut task = Task::none();
        self.now = Instant::now();
        self.snapshot = Snapshot::read(&self.state);
        let real = model::screen(
            &self.snapshot,
            self.boot.as_deref(),
            self.user.failure_dismissed_for,
        );
        let screen = self.with_pending(real);
        if screen.kind() != self.screen.kind() {
            self.transition = self.animation(false).go(true, self.now);
            self.snooze = self.animation(false);
            if self.details.take().is_some()
                && let Some(id) = self.window
            {
                task = window::resize(id, self.size(false));
            }
        }
        if let Screen::Applying { done, expected, .. } = screen
            && expected > 0
        {
            let fraction = done.min(expected) as f32 / expected as f32;
            if (fraction - self.progress.value()).abs() > f32::EPSILON {
                self.progress.go_mut(fraction, self.now);
            }
        } else if !matches!(screen, Screen::Applying { .. }) {
            self.progress = Animation::new(0.0)
                .duration(Elapsed::from_millis(600))
                .easing(Easing::EaseOutCubic);
        }
        self.screen = screen;
        self.sync_tray();
        self.remind();
        task
    }

    /// Shows what was just asked for until the services report it, so the click lands at once.
    fn with_pending(&mut self, real: Screen) -> Screen {
        let Some((pending, asked_at, since)) = self.pending else {
            return real;
        };
        let reported = match pending {
            Pending::Check => self
                .snapshot
                .check
                .attempted_at
                .is_some_and(|t| t >= asked_at),
            Pending::Update => {
                self.snapshot
                    .apply
                    .started_at
                    .is_some_and(|t| t >= asked_at)
                    || matches!(real, Screen::Applying { .. })
            }
        };
        if reported || since.elapsed() > PENDING_TIMEOUT {
            self.pending = None;
            return real;
        }
        match pending {
            Pending::Check => Screen::Checking,
            Pending::Update => Screen::Applying {
                phase: status::Phase::Preparing,
                done: 0,
                expected: 0,
            },
        }
    }

    fn snoozed_until(&self) -> Option<i64> {
        match self.screen {
            Screen::Available { .. } => self.user.update.snoozed_until,
            Screen::Restart => self.user.restart.snoozed_until,
            _ => None,
        }
    }

    fn sync_tray(&mut self) {
        let t = now();
        let snoozed = self.snoozed_until().is_some_and(|u| u > t);
        let icons = &self.config.ui.tray;
        let (status, icon) = match self.screen {
            Screen::NotChecked | Screen::UpToDate { .. } | Screen::CheckFailed => {
                (TrayStatus::Passive, &icons.icon)
            }
            Screen::Checking => (TrayStatus::Active, &icons.icon),
            Screen::Applying { .. } => (TrayStatus::Active, &icons.icon_updating),
            Screen::Available { .. } if snoozed => (TrayStatus::Active, &icons.icon_available),
            Screen::Available { .. } => (TrayStatus::NeedsAttention, &icons.icon_available),
            Screen::Restart if snoozed => (TrayStatus::Active, &icons.icon_restart),
            Screen::Restart => (TrayStatus::NeedsAttention, &icons.icon_restart),
            Screen::Failed => (TrayStatus::NeedsAttention, &icons.icon_failed),
        };
        let (title, body) = say::tooltip(&self.screen, self.snoozed_until(), t, &self.tz);
        let model = TrayModel {
            status,
            icon: icon.clone(),
            title,
            body,
            can_check: matches!(
                self.screen,
                Screen::NotChecked
                    | Screen::UpToDate { .. }
                    | Screen::CheckFailed
                    | Screen::Available { .. }
            ),
            can_update: matches!(self.screen, Screen::Available { .. } | Screen::Failed),
            can_snooze: matches!(self.screen, Screen::Available { .. } | Screen::Restart),
            can_restart: self.screen == Screen::Restart,
        };
        if self.tray.as_ref() != Some(&model) {
            self.send(Command::Tray(model.clone()));
            self.tray = Some(model);
        }
    }

    fn reminder_key(&self) -> Option<i64> {
        match self.screen {
            Screen::Available { .. } => self.snapshot.check.checked_at,
            Screen::Restart => self.snapshot.apply.finished_at,
            Screen::Failed => model::failure_key(&self.snapshot.apply),
            _ => None,
        }
    }

    fn remind(&mut self) {
        let wanted = match self.screen {
            Screen::Available { .. } => Some(Notice::Ready),
            Screen::Restart => Some(Notice::Restart),
            Screen::Failed => Some(Notice::Failed),
            _ => None,
        };
        if self.notice.is_some() && self.notice != wanted {
            self.send(Command::Withdraw);
            self.notice = None;
        }
        if self.window.is_some() || self.pending.is_some() || self.started.elapsed() < SETTLE {
            return;
        }
        let t = now();
        let key = self.reminder_key();
        let due = reminders::due(
            &self.screen,
            key,
            &self.user,
            t,
            self.config.system.reminder_interval.0,
            self.login,
        );
        self.login = false;
        if let Some(notice) = due {
            self.send(Command::Notify(notice));
            self.notice = Some(notice);
            self.user.notified(notice, key, t);
            self.save();
        }
    }

    fn save(&self) {
        if let Err(e) = self.user.save(&self.user_path) {
            eprintln!("nixos-updater: {}: {e}", self.user_path.display());
        }
    }

    fn size(&self, details: bool) -> Size {
        let style = &self.config.ui.style;
        let extra = if details { DETAILS_HEIGHT } else { 0.0 };
        Size::new(style.width, style.height + extra)
    }

    fn open(&mut self) -> Task<Message> {
        if let Some(id) = self.window {
            return window::gain_focus(id);
        }
        if self.screen == Screen::NotChecked {
            self.ask_next_check();
        }
        let fonts = self.reload_fonts(false);
        let style = &self.config.ui.style;
        let (id, opened) = window::open(window::Settings {
            size: self.size(self.details.is_some()),
            position: window::Position::Centered,
            resizable: false,
            minimizable: false,
            decorations: style.decorations,
            transparent: !style.decorations,
            blur: style.blur && !style.decorations,
            exit_on_close_request: false,
            platform_specific: window::settings::PlatformSpecific {
                application_id: "nixos-updater".into(),
                ..Default::default()
            },
            ..window::Settings::default()
        });
        self.window = Some(id);
        self.now = Instant::now();
        self.transition = self.animation(false).go(true, self.now);
        if self.notice.take().is_some() {
            self.send(Command::Withdraw);
        }
        Task::batch([fonts, opened.map(|_| Message::Opened)])
    }

    fn close(&mut self) -> Task<Message> {
        self.snooze = self.animation(false);
        match self.window.take() {
            Some(id) => window::close(id),
            None => Task::none(),
        }
    }

    fn start(&mut self, pending: Pending) -> Task<Message> {
        let unit = match pending {
            Pending::Check => self.config.system.check_unit.clone(),
            Pending::Update => self.config.system.apply_unit.clone(),
        };
        self.banner = None;
        self.pending = Some((pending, now(), Instant::now()));
        self.send(Command::Start(unit));
        if pending == Pending::Update {
            self.user.update.snoozed_until = None;
            self.save();
        }
        self.refresh()
    }

    fn snooze_for(&mut self, d: Duration) {
        let until = now() + d.0;
        match self.screen {
            Screen::Restart => self.user.restart.snooze(until),
            _ => self.user.update.snooze(until),
        }
        self.save();
        if self.notice.take().is_some() {
            self.send(Command::Withdraw);
        }
        self.tray = None;
        self.sync_tray();
    }

    pub fn update(&mut self, message: Message) -> Task<Message> {
        self.now = Instant::now();
        match message {
            Message::Frame(at) => {
                self.now = at;
                Task::none()
            }
            Message::Poll => {
                let ui = self.reload_ui();
                let stale = self.next_check.is_none_or(|t| t <= now());
                let asked = self
                    .next_check_asked
                    .is_some_and(|at| self.now.duration_since(at).as_secs() < 60);
                if self.window.is_some() && self.screen == Screen::NotChecked && stale && !asked {
                    self.ask_next_check();
                }
                Task::batch([ui, self.refresh()])
            }
            Message::FontLoaded | Message::Opened => Task::none(),
            Message::CloseRequested(id) if Some(id) == self.window => self.close(),
            Message::CloseRequested(id) => window::close(id),
            Message::Close | Message::Escape => self.close(),
            Message::Drag => self.window.map_or_else(Task::none, window::drag),
            Message::CheckNow => self.start(Pending::Check),
            Message::UpdateNow => self.start(Pending::Update),
            Message::TryAgain => {
                if self.screen == Screen::CheckFailed {
                    self.start(Pending::Check)
                } else {
                    self.user.failure_dismissed_for = model::failure_key(&self.snapshot.apply);
                    self.start(Pending::Update)
                }
            }
            Message::Dismiss => {
                self.user.failure_dismissed_for = model::failure_key(&self.snapshot.apply);
                self.save();
                self.refresh()
            }
            Message::ToggleSnooze => {
                let open = !self.snooze.value();
                self.snooze.go_mut(open, self.now);
                Task::none()
            }
            Message::Snooze(d) => {
                self.snooze_for(d);
                self.close()
            }
            Message::RestartNow => {
                self.send(Command::Restart);
                Task::none()
            }
            Message::ToggleDetails => {
                if self.details.take().is_none() {
                    let log = std::fs::read_to_string(self.state.apply_log())
                        .ok()
                        .map(|l| status::tail(&l, 200))
                        .filter(|l| !l.trim().is_empty())
                        .or_else(|| self.snapshot.apply.error.clone())
                        .unwrap_or_else(|| "There is no log for this update.".into());
                    self.details = Some(log);
                }
                let details = self.details.is_some();
                self.window
                    .map_or_else(Task::none, |id| window::resize(id, self.size(details)))
            }
            Message::CopyDetails => self
                .details
                .clone()
                .map_or_else(Task::none, clipboard::write),
            Message::Bus(event) => self.on_bus(event),
        }
    }

    fn on_bus(&mut self, event: Event) -> Task<Message> {
        match event {
            Event::Show => self.open(),
            Event::Update => self.update(Message::UpdateNow),
            Event::Check => self.update(Message::CheckNow),
            Event::Snooze(d) => {
                self.snooze_for(d);
                Task::none()
            }
            Event::Later => {
                self.snooze_for(self.config.system.default_snooze);
                Task::none()
            }
            Event::Restart => self.update(Message::RestartNow),
            Event::FontsChanged => self.reload_fonts(true),
            Event::Dark(dark) => {
                if self.config.ui.color_scheme == Scheme::Auto {
                    self.dark = dark;
                }
                Task::none()
            }
            Event::NextCheck(next) => {
                self.next_check = next;
                Task::none()
            }
            Event::Failed(reason) => {
                eprintln!("nixos-updater: {reason}");
                self.pending = None;
                self.banner = Some(reason);
                let refreshed = self.refresh();
                Task::batch([refreshed, self.open()])
            }
        }
    }

    fn animating(&self) -> bool {
        self.transition.is_animating(self.now)
            || self.snooze.is_animating(self.now)
            || self.progress.is_animating(self.now)
            || (self.config.ui.style.animations
                && matches!(
                    self.screen,
                    Screen::Checking | Screen::Applying { .. } | Screen::Available { .. }
                ))
    }

    pub fn subscription(&self) -> Subscription<Message> {
        let quick = self.window.is_some() || self.screen.busy() || self.pending.is_some();
        let every = if quick {
            Elapsed::from_millis(400)
        } else {
            Elapsed::from_secs(5)
        };
        let mut subscriptions = vec![
            Subscription::run(bus::events).map(Message::Bus),
            time::every(every).map(|_| Message::Poll),
            window::close_requests().map(Message::CloseRequested),
            keyboard::listen().filter_map(|event| match event {
                keyboard::Event::KeyPressed {
                    key: Key::Named(Named::Escape),
                    ..
                } => Some(Message::Escape),
                _ => None,
            }),
        ];
        if self.window.is_some() && self.animating() {
            subscriptions.push(window::frames().map(Message::Frame));
        }
        Subscription::batch(subscriptions)
    }

    pub fn theme(&self, _: window::Id) -> Theme {
        self.look().theme()
    }

    pub fn style(&self, _: &Theme) -> theme::Style {
        let look = self.look();
        theme::Style {
            background_color: if self.config.ui.style.decorations {
                look.background
            } else {
                Color::TRANSPARENT
            },
            text_color: look.foreground,
        }
    }

    fn glyph(&self) -> Glyph {
        match self.screen {
            Screen::NotChecked => Glyph::Clock,
            Screen::UpToDate { .. } => Glyph::Check,
            Screen::Checking => Glyph::Spinner,
            Screen::Available { .. } => Glyph::Download,
            Screen::Applying { .. } => Glyph::Updating,
            Screen::Restart => Glyph::Restart,
            Screen::Failed | Screen::CheckFailed => Glyph::Warning,
        }
    }

    pub fn view(&self, _: window::Id) -> Element<'_, Message> {
        let look = self.look();
        let style = &self.config.ui.style;
        let fs = self.fonts.size;
        let regular = self.fonts.regular;
        let entry = self.transition.interpolate(0.0, 1.0, self.now);
        let fade = if style.animations { entry } else { 1.0 };
        let time = self.now.duration_since(self.started).as_secs_f32();
        let ink = |c: Color| scale_alpha(c, fade);
        let t = now();

        let close = button(text("×").size(fs * 1.3).line_height(1.0))
            .padding([2, 9])
            .on_press(Message::Close)
            .style(look.close());
        let header = mouse_area(
            row![
                text("System Updates")
                    .size(fs * 0.85)
                    .color(look.muted)
                    .font(self.fonts.bold),
                space::horizontal(),
                close,
            ]
            .align_y(Alignment::Center),
        )
        .on_press(Message::Drag);

        let emblem = canvas(Emblem {
            glyph: self.glyph(),
            look,
            entry: if style.animations { entry } else { 1.0 },
            time: if style.animations { time } else { 0.0 },
        })
        .width(64)
        .height(64);
        let lift = (1.0 - fade) * 12.0;
        let words = column![
            text(say::title(&self.screen))
                .size(fs * 1.45)
                .font(self.fonts.bold)
                .color(ink(look.foreground)),
            text(say::subtitle(&self.screen, self.next_check, t, &self.tz))
                .size(fs)
                .font(regular)
                .color(ink(look.muted)),
        ]
        .spacing(5);
        let body = container(row![emblem, words].spacing(18).align_y(Alignment::Center))
            .padding(iced::Padding::ZERO.top(lift));

        let mut content = column![header, body].spacing(16);

        if let Screen::Applying { done, expected, .. } = self.screen {
            let fraction = (expected > 0).then(|| self.progress.interpolate_with(|v| v, self.now));
            let bar = canvas(Bar {
                fraction,
                look,
                time: if style.animations { time } else { 0.0 },
                fade,
            })
            .width(Fill)
            .height(10);
            let percent = say::progress(done, expected).unwrap_or_default();
            content = content.push(
                column![
                    bar,
                    row![
                        space::horizontal(),
                        text(percent)
                            .size(fs * 0.85)
                            .font(regular)
                            .color(ink(look.muted))
                    ]
                ]
                .spacing(6),
            );
        }

        if let Screen::Available { .. } = self.screen {
            content = content.push(
                text(say::KEEP_USING)
                    .size(fs * 0.85)
                    .font(regular)
                    .color(ink(look.muted)),
            );
            let open = self.snooze.interpolate(0.0, 1.0, self.now);
            if open > 0.01 {
                let mut chips = row![
                    text("Remind me in")
                        .size(fs * 0.85)
                        .font(regular)
                        .color(scale_alpha(look.muted, open))
                ]
                .spacing(8)
                .align_y(Alignment::Center);
                for d in &self.config.system.snooze {
                    chips = chips.push(
                        button(text(d.to_string()).size(fs * 0.85).font(regular))
                            .padding([4, 12])
                            .on_press(Message::Snooze(*d))
                            .style(look.chip(open)),
                    );
                }
                content = content
                    .push(container(chips).padding(iced::Padding::ZERO.left((1.0 - open) * 24.0)));
            }
        }

        if let Some(log) = &self.details {
            content = content.push(
                scrollable(
                    container(
                        text(log.as_str())
                            .size(fs * 0.78)
                            .font(self.fonts.mono)
                            .color(look.foreground),
                    )
                    .padding(10),
                )
                .height(DETAILS_HEIGHT - 30.0)
                .width(Fill)
                .anchor_bottom()
                .style(look.log()),
            );
        }

        if let Some(banner) = &self.banner {
            content = content.push(
                text(banner.as_str())
                    .size(fs * 0.85)
                    .font(regular)
                    .color(look.danger),
            );
        }

        let primary = |label: &'static str, message: Message| {
            button(text(label).size(fs).font(self.fonts.bold))
                .padding([9, 20])
                .on_press(message)
                .style(look.primary(fade))
        };
        let secondary = |label: &'static str, message: Message| {
            button(text(label).size(fs).font(regular))
                .padding([9, 18])
                .on_press(message)
                .style(look.secondary(fade))
        };
        let buttons: Vec<Element<'_, Message>> = match self.screen {
            Screen::NotChecked | Screen::UpToDate { .. } => vec![
                secondary("Close", Message::Close).into(),
                primary("Check for updates", Message::CheckNow).into(),
            ],
            Screen::Checking | Screen::Applying { .. } => {
                vec![secondary("Hide", Message::Close).into()]
            }
            Screen::Available { .. } => vec![
                secondary(
                    if self.snooze.value() {
                        "Not now"
                    } else {
                        "Remind me later"
                    },
                    Message::ToggleSnooze,
                )
                .into(),
                primary("Update now", Message::UpdateNow).into(),
            ],
            Screen::Restart => vec![
                secondary("Later", Message::Snooze(self.config.system.default_snooze)).into(),
                primary("Restart now", Message::RestartNow).into(),
            ],
            Screen::Failed => {
                let mut b: Vec<Element<'_, Message>> = vec![
                    secondary(
                        if self.details.is_some() {
                            "Hide details"
                        } else {
                            "Show details"
                        },
                        Message::ToggleDetails,
                    )
                    .into(),
                ];
                if self.details.is_some() {
                    b.push(secondary("Copy", Message::CopyDetails).into());
                }
                b.push(secondary("Close", Message::Dismiss).into());
                b.push(primary("Try again", Message::TryAgain).into());
                b
            }
            Screen::CheckFailed => vec![
                secondary("Close", Message::Close).into(),
                primary("Try again", Message::TryAgain).into(),
            ],
        };
        let mut footer = row![space::horizontal()]
            .spacing(10)
            .align_y(Alignment::Center);
        if let (Some(until), Screen::Available { .. } | Screen::Restart) =
            (self.snoozed_until(), &self.screen)
            && until > t
        {
            footer = row![
                text(format!(
                    "Reminder set for {}",
                    say::when(until, t, &self.tz)
                ))
                .size(fs * 0.8)
                .font(regular)
                .color(look.muted),
                space::horizontal()
            ]
            .spacing(10)
            .align_y(Alignment::Center);
        }
        for b in buttons {
            footer = footer.push(b);
        }
        content = content.push(space::vertical()).push(footer);

        container(content.padding(style.padding).height(Fill))
            .width(Fill)
            .height(Fill)
            .style(look.window(style.decorations))
            .into()
    }
}

pub fn title(_: &App, _: window::Id) -> String {
    "System Updates".into()
}
