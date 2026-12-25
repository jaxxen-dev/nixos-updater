/* SPDX-License-Identifier: MIT
 * Copyright (C) 2026 Jaxxen
 */

//! Everything over D-Bus: the single instance, the tray icon, notifications, the desktop's
//! light or dark preference, starting the system services and restarting.
//!
//! It runs on a thread of its own and talks to the window through two channels.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;

use iced::futures::Stream;
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};
use zbus::zvariant::{OwnedValue, Value};

use crate::config::Duration;
use crate::reminders::Notice;
use crate::text;

pub const NAME: &str = "dev.jaxxen.NixosUpdater";
const PATH: &str = "/dev/jaxxen/NixosUpdater";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Show,
    Update,
    Check,
    Snooze(Duration),
    Later,
    Restart,
    Dark(bool),
    FontsChanged,
    Failed(String),
    /// When systemd next starts the check, in seconds since the epoch, if it knows.
    NextCheck(Option<i64>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Tray(TrayModel),
    Notify(Notice),
    Withdraw,
    Start(String),
    Restart,
    /// Asks systemd when this timer next fires.
    NextCheck(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayStatus {
    Passive,
    Active,
    NeedsAttention,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayModel {
    pub status: TrayStatus,
    pub icon: String,
    pub title: String,
    pub body: String,
    pub can_check: bool,
    pub can_update: bool,
    pub can_snooze: bool,
    pub can_restart: bool,
}

#[derive(Clone)]
pub struct Handle {
    commands: UnboundedSender<Command>,
}

impl Handle {
    pub fn send(&self, command: Command) {
        let _ = self.commands.send(command);
    }
}

pub enum Start {
    Running(Handle),
    /// Another instance owns the name; it was asked to show its window.
    AlreadyRunning,
    /// No session bus: the window still works, without a tray or notifications.
    Offline(String),
}

static EVENTS: OnceLock<Mutex<Option<UnboundedReceiver<Event>>>> = OnceLock::new();

/// The events for the window's subscription. Only the first call gets them.
pub fn events() -> impl Stream<Item = Event> {
    let receiver = EVENTS
        .get()
        .and_then(|m| m.lock().ok().and_then(|mut r| r.take()));
    iced::futures::stream::unfold(receiver, |receiver| async move {
        let mut receiver = receiver?;
        let event = receiver.recv().await?;
        Some((event, Some(receiver)))
    })
}

pub fn start(snooze: Vec<Duration>, show: bool) -> Start {
    let (event_tx, event_rx) = mpsc::unbounded_channel();
    let (command_tx, command_rx) = mpsc::unbounded_channel();
    let _ = EVENTS.set(Mutex::new(Some(event_rx)));
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    thread::Builder::new()
        .name("dbus".into())
        .spawn(move || {
            let runtime = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime,
                Err(e) => {
                    let _ = ready_tx.send(Err(Some(e.to_string())));
                    return;
                }
            };
            runtime.block_on(run(snooze, show, event_tx, command_rx, ready_tx));
        })
        .expect("spawning the D-Bus thread");
    match ready_rx.recv() {
        Ok(Ok(())) => Start::Running(Handle {
            commands: command_tx,
        }),
        Ok(Err(None)) => Start::AlreadyRunning,
        Ok(Err(Some(e))) => Start::Offline(e),
        Err(_) => Start::Offline("the D-Bus thread stopped".into()),
    }
}

type Ready = std::sync::mpsc::Sender<Result<(), Option<String>>>;

async fn run(
    snooze: Vec<Duration>,
    show: bool,
    events: UnboundedSender<Event>,
    mut commands: UnboundedReceiver<Command>,
    ready: Ready,
) {
    let session = match zbus::connection::Builder::session()
        .map(|b| {
            b.allow_name_replacements(false)
                .replace_existing_names(false)
        })
        .and_then(|b| b.name(NAME))
        .and_then(|b| {
            b.serve_at(
                PATH,
                Service {
                    events: events.clone(),
                },
            )
        }) {
        Ok(builder) => builder.build().await,
        Err(e) => Err(e),
    };
    let session = match session {
        Ok(session) => session,
        Err(zbus::Error::NameTaken) => {
            if show {
                let _ = poke_running_instance().await;
            }
            let _ = ready.send(Err(None));
            return;
        }
        Err(e) => {
            let _ = ready.send(Err(Some(e.to_string())));
            return;
        }
    };
    let _ = ready.send(Ok(()));

    let tray = spawn_tray(snooze, events.clone()).await;
    let shown: Arc<Mutex<Option<(u32, Notice)>>> = Arc::default();
    tokio::spawn(listen_to_notifications(
        session.clone(),
        shown.clone(),
        events.clone(),
    ));
    tokio::spawn(follow_color_scheme(session.clone(), events.clone()));

    let mut system: Option<zbus::Connection> = None;
    while let Some(command) = commands.recv().await {
        match command {
            Command::Tray(model) => {
                if let Some(tray) = &tray {
                    tray.update(move |t: &mut Tray| t.model = Some(model)).await;
                }
            }
            Command::Notify(notice) => {
                let replaces = shown.lock().ok().and_then(|s| s.map(|(id, _)| id));
                match notify(&session, notice, replaces).await {
                    Ok(id) => {
                        if let Ok(mut s) = shown.lock() {
                            *s = Some((id, notice));
                        }
                    }
                    Err(e) => eprintln!("nixos-updater: could not show a notification: {e}"),
                }
            }
            Command::Withdraw => {
                let id = shown
                    .lock()
                    .ok()
                    .and_then(|mut s| s.take().map(|(id, _)| id));
                if let Some(id) = id
                    && let Ok(proxy) = NotificationsProxy::new(&session).await
                {
                    let _ = proxy.close_notification(id).await;
                }
            }
            Command::Start(unit) => {
                if let Err(e) = start_unit(&mut system, &unit).await {
                    let _ = events.send(Event::Failed(format!("Couldn't start {unit}: {e}")));
                }
            }
            Command::NextCheck(timer) => {
                let next = next_elapse(&mut system, &timer).await.ok().flatten();
                let _ = events.send(Event::NextCheck(next));
            }
            Command::Restart => {
                if let Err(e) = restart(&session, &mut system).await {
                    let _ = events.send(Event::Failed(format!("Couldn't restart: {e}")));
                }
            }
        }
    }
}

async fn poke_running_instance() -> zbus::Result<()> {
    let session = zbus::Connection::session().await?;
    session
        .call_method(Some(NAME), PATH, Some(NAME), "Show", &())
        .await?;
    Ok(())
}

struct Service {
    events: UnboundedSender<Event>,
}

#[zbus::interface(name = "dev.jaxxen.NixosUpdater")]
impl Service {
    fn show(&self) {
        let _ = self.events.send(Event::Show);
    }

    fn check(&self) {
        let _ = self.events.send(Event::Check);
    }

    fn update(&self) {
        let _ = self.events.send(Event::Update);
    }
}

pub struct Tray {
    model: Option<TrayModel>,
    snooze: Vec<Duration>,
    events: UnboundedSender<Event>,
}

async fn spawn_tray(
    snooze: Vec<Duration>,
    events: UnboundedSender<Event>,
) -> Option<ksni::Handle<Tray>> {
    use ksni::TrayMethods;
    let tray = Tray {
        model: None,
        snooze,
        events,
    };
    match tray.assume_sni_available(true).spawn().await {
        Ok(handle) => Some(handle),
        Err(e) => {
            eprintln!("nixos-updater: no tray icon: {e}");
            None
        }
    }
}

impl ksni::Tray for Tray {
    fn id(&self) -> String {
        "nixos-updater".into()
    }

    fn title(&self) -> String {
        "System Updates".into()
    }

    fn category(&self) -> ksni::Category {
        ksni::Category::SystemServices
    }

    fn status(&self) -> ksni::Status {
        match self.model.as_ref().map(|m| m.status) {
            Some(TrayStatus::NeedsAttention) => ksni::Status::NeedsAttention,
            Some(TrayStatus::Active) => ksni::Status::Active,
            _ => ksni::Status::Passive,
        }
    }

    fn icon_name(&self) -> String {
        self.model
            .as_ref()
            .map_or_else(|| "update-none".into(), |m| m.icon.clone())
    }

    fn attention_icon_name(&self) -> String {
        self.icon_name()
    }

    fn tool_tip(&self) -> ksni::ToolTip {
        let (title, description) = self
            .model
            .as_ref()
            .map(|m| (m.title.clone(), m.body.clone()))
            .unwrap_or_default();
        ksni::ToolTip {
            icon_name: self.icon_name(),
            title,
            description,
            ..ksni::ToolTip::default()
        }
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        let _ = self.events.send(Event::Show);
    }

    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        use ksni::menu::{StandardItem, SubMenu};
        let model = self.model.clone();
        let flag = |f: fn(&TrayModel) -> bool| model.as_ref().is_some_and(f);
        let item = |label: &str, icon: &str, enabled: bool, event: Event| -> ksni::MenuItem<Self> {
            StandardItem {
                label: label.into(),
                icon_name: icon.into(),
                enabled,
                activate: Box::new(move |t: &mut Self| {
                    let _ = t.events.send(event.clone());
                }),
                ..StandardItem::default()
            }
            .into()
        };
        let mut items = vec![
            item(
                "Open System Updates",
                "system-software-update",
                true,
                Event::Show,
            ),
            ksni::MenuItem::Separator,
            item(
                "Check for updates",
                "view-refresh",
                flag(|m| m.can_check),
                Event::Check,
            ),
            item(
                "Update now",
                "system-software-update",
                flag(|m| m.can_update),
                Event::Update,
            ),
        ];
        if flag(|m| m.can_restart) {
            items.push(item("Restart now", "system-reboot", true, Event::Restart));
        }
        if flag(|m| m.can_snooze) {
            items.push(
                SubMenu {
                    label: "Remind me in".into(),
                    icon_name: "chronometer".into(),
                    submenu: self
                        .snooze
                        .iter()
                        .map(|d| item(&d.to_string(), "", true, Event::Snooze(*d)))
                        .collect(),
                    ..SubMenu::default()
                }
                .into(),
            );
        }
        items
    }
}

#[zbus::proxy(
    interface = "org.freedesktop.Notifications",
    default_service = "org.freedesktop.Notifications",
    default_path = "/org/freedesktop/Notifications"
)]
trait Notifications {
    #[allow(clippy::too_many_arguments)]
    fn notify(
        &self,
        app_name: &str,
        replaces_id: u32,
        app_icon: &str,
        summary: &str,
        body: &str,
        actions: &[&str],
        hints: HashMap<&str, Value<'_>>,
        expire_timeout: i32,
    ) -> zbus::Result<u32>;

    fn close_notification(&self, id: u32) -> zbus::Result<()>;

    #[zbus(signal)]
    fn action_invoked(&self, id: u32, action_key: String) -> zbus::Result<()>;

    #[zbus(signal)]
    fn notification_closed(&self, id: u32, reason: u32) -> zbus::Result<()>;
}

async fn notify(
    session: &zbus::Connection,
    notice: Notice,
    replaces: Option<u32>,
) -> zbus::Result<u32> {
    let proxy = NotificationsProxy::new(session).await?;
    let (summary, body) = text::notification(notice);
    let actions: &[&str] = match notice {
        Notice::Ready => &[
            "default",
            "Open",
            "update",
            "Update now",
            "later",
            "Remind me later",
        ],
        Notice::Restart => &[
            "default",
            "Open",
            "restart",
            "Restart now",
            "later",
            "Later",
        ],
        Notice::Failed => &["default", "Open", "open", "Details"],
    };
    let icon = match notice {
        Notice::Ready => "system-software-update",
        Notice::Restart => "system-reboot",
        Notice::Failed => "dialog-warning",
    };
    let mut hints = HashMap::new();
    hints.insert("desktop-entry", Value::from("nixos-updater"));
    hints.insert("urgency", Value::U8(1));
    proxy
        .notify(
            "System Updates",
            replaces.unwrap_or(0),
            icon,
            summary,
            body,
            actions,
            hints,
            -1,
        )
        .await
}

async fn listen_to_notifications(
    session: zbus::Connection,
    shown: Arc<Mutex<Option<(u32, Notice)>>>,
    events: UnboundedSender<Event>,
) -> zbus::Result<()> {
    use iced::futures::StreamExt;
    let proxy = NotificationsProxy::new(&session).await?;
    let mut actions = proxy.receive_action_invoked().await?;
    let mut closed = proxy.receive_notification_closed().await?;
    loop {
        tokio::select! {
            Some(signal) = actions.next() => {
                let Ok(args) = signal.args() else { continue };
                let current = shown.lock().ok().and_then(|s| *s);
                let Some((id, _)) = current.filter(|(id, _)| *id == args.id) else {
                    continue;
                };
                let event = match args.action_key.as_str() {
                    "update" => Event::Update,
                    "restart" => Event::Restart,
                    "later" => Event::Later,
                    _ => Event::Show,
                };
                if let Ok(mut s) = shown.lock()
                    && s.is_some_and(|(shown_id, _)| shown_id == id)
                {
                    *s = None;
                }
                let _ = events.send(event);
            }
            Some(signal) = closed.next() => {
                let Ok(args) = signal.args() else { continue };
                if let Ok(mut s) = shown.lock()
                    && s.is_some_and(|(id, _)| id == args.id)
                {
                    *s = None;
                }
            }
            else => return Ok(()),
        }
    }
}

#[zbus::proxy(
    interface = "org.freedesktop.portal.Settings",
    default_service = "org.freedesktop.portal.Desktop",
    default_path = "/org/freedesktop/portal/desktop"
)]
trait Settings {
    fn read_one(&self, namespace: &str, key: &str) -> zbus::Result<OwnedValue>;

    #[zbus(signal)]
    fn setting_changed(
        &self,
        namespace: String,
        key: String,
        value: OwnedValue,
    ) -> zbus::Result<()>;
}

/// The freedesktop `color-scheme` setting: 1 asks for dark, 2 for light, 0 says nothing.
fn prefers_dark(value: &Value<'_>) -> Option<bool> {
    match value {
        Value::Value(inner) => prefers_dark(inner),
        Value::U32(1) => Some(true),
        Value::U32(_) => Some(false),
        _ => None,
    }
}

/// The portal settings that hold the desktop's fonts: Plasma's and GNOME's.
fn is_font_setting(namespace: &str, key: &str) -> bool {
    matches!(
        (namespace, key),
        ("org.kde.kdeglobals.General", "font" | "fixed")
            | (
                "org.gnome.desktop.interface",
                "font-name" | "monospace-font-name"
            )
    )
}

async fn follow_color_scheme(
    session: zbus::Connection,
    events: UnboundedSender<Event>,
) -> zbus::Result<()> {
    use iced::futures::StreamExt;
    let proxy = SettingsProxy::new(&session).await?;
    if let Ok(value) = proxy
        .read_one("org.freedesktop.appearance", "color-scheme")
        .await
        && let Some(dark) = prefers_dark(&value)
    {
        let _ = events.send(Event::Dark(dark));
    }
    let mut changes = proxy.receive_setting_changed().await?;
    while let Some(signal) = changes.next().await {
        let Ok(args) = signal.args() else { continue };
        if args.namespace == "org.freedesktop.appearance"
            && args.key == "color-scheme"
            && let Some(dark) = prefers_dark(&args.value)
        {
            let _ = events.send(Event::Dark(dark));
        } else if is_font_setting(&args.namespace, &args.key) {
            let _ = events.send(Event::FontsChanged);
        }
    }
    Ok(())
}

#[zbus::proxy(
    interface = "org.freedesktop.systemd1.Manager",
    default_service = "org.freedesktop.systemd1",
    default_path = "/org/freedesktop/systemd1"
)]
trait Systemd {
    #[zbus(allow_interactive_auth)]
    fn start_unit(&self, name: &str, mode: &str) -> zbus::Result<zbus::zvariant::OwnedObjectPath>;
    fn get_unit(&self, name: &str) -> zbus::Result<zbus::zvariant::OwnedObjectPath>;
}

#[zbus::proxy(
    interface = "org.freedesktop.systemd1.Timer",
    default_service = "org.freedesktop.systemd1"
)]
trait Timer {
    #[zbus(property, name = "NextElapseUSecRealtime")]
    fn next_elapse_usec_realtime(&self) -> zbus::Result<u64>;
}

#[zbus::proxy(
    interface = "org.freedesktop.login1.Manager",
    default_service = "org.freedesktop.login1",
    default_path = "/org/freedesktop/login1"
)]
trait Login {
    #[zbus(allow_interactive_auth)]
    fn reboot(&self, interactive: bool) -> zbus::Result<()>;
}

async fn system_bus(system: &mut Option<zbus::Connection>) -> zbus::Result<zbus::Connection> {
    if let Some(connection) = system {
        return Ok(connection.clone());
    }
    let connection = zbus::Connection::system().await?;
    *system = Some(connection.clone());
    Ok(connection)
}

async fn start_unit(system: &mut Option<zbus::Connection>, unit: &str) -> zbus::Result<()> {
    let connection = system_bus(system).await?;
    SystemdProxy::new(&connection)
        .await?
        .start_unit(unit, "replace")
        .await?;
    Ok(())
}

/// When systemd next fires `timer`, in seconds since the epoch, or nothing if it won't.
async fn next_elapse(
    system: &mut Option<zbus::Connection>,
    timer: &str,
) -> zbus::Result<Option<i64>> {
    let connection = system_bus(system).await?;
    let path = SystemdProxy::new(&connection)
        .await?
        .get_unit(timer)
        .await?;
    let usec = TimerProxy::builder(&connection)
        .path(path)?
        .cache_properties(zbus::proxy::CacheProperties::No)
        .build()
        .await?
        .next_elapse_usec_realtime()
        .await?;
    Ok((usec > 0).then_some((usec / 1_000_000) as i64))
}

/// Asks Plasma to restart, so open apps can save; without Plasma, asks logind.
async fn restart(
    session: &zbus::Connection,
    system: &mut Option<zbus::Connection>,
) -> zbus::Result<()> {
    let plasma = session
        .call_method(
            Some("org.kde.Shutdown"),
            "/Shutdown",
            Some("org.kde.Shutdown"),
            "logoutAndReboot",
            &(),
        )
        .await;
    if plasma.is_ok() {
        return Ok(());
    }
    let connection = system_bus(system).await?;
    LoginProxy::new(&connection).await?.reboot(true).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notices_font_settings_only() {
        assert!(is_font_setting("org.kde.kdeglobals.General", "font"));
        assert!(is_font_setting("org.kde.kdeglobals.General", "fixed"));
        assert!(is_font_setting("org.gnome.desktop.interface", "font-name"));
        assert!(!is_font_setting(
            "org.kde.kdeglobals.General",
            "ColorScheme"
        ));
        assert!(!is_font_setting(
            "org.gnome.desktop.interface",
            "color-scheme"
        ));
    }

    #[test]
    fn reads_the_color_scheme_however_it_is_wrapped() {
        assert_eq!(prefers_dark(&Value::U32(1)), Some(true));
        assert_eq!(prefers_dark(&Value::U32(2)), Some(false));
        assert_eq!(prefers_dark(&Value::U32(0)), Some(false));
        assert_eq!(
            prefers_dark(&Value::Value(Box::new(Value::U32(1)))),
            Some(true)
        );
        assert_eq!(prefers_dark(&Value::from("dark")), None);
    }
}
