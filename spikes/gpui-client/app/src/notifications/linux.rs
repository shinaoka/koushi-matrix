//! The session bus carries only the display payload and opaque platform ids.
use std::{
    collections::HashMap,
    env,
    ffi::OsStr,
    hash::{BuildHasher, RandomState},
    process::Stdio,
    sync::{Arc, LazyLock},
    time::Duration,
};

use async_io::Timer;
use futures::{
    StreamExt as _,
    future::{Either, select},
    lock::Mutex,
};
use zbus::{Connection, Proxy, proxy::SignalStream, zvariant::Value};

use super::NativeAttentionSoundOutcome as Outcome;
pub use super::unsupported_permissions::*;

const SERVICE: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";
const TIMEOUT: Duration = Duration::from_secs(3);

// Keep a stable sender for launcher badges and for closing our own banners.
async fn session() -> zbus::Result<Connection> {
    static BUS: LazyLock<Mutex<Option<Connection>>> = LazyLock::new(Default::default);
    let mut bus = BUS.lock().await;
    if let Some(connection) = bus.as_ref().filter(|c| !c.is_closed()) {
        return Ok(connection.clone());
    }
    let connection = zbus::connection::Builder::session()?
        .method_timeout(TIMEOUT)
        .build()
        .await?;
    *bus = Some(connection.clone());
    Ok(connection)
}

pub fn room_key(tab: &str, room: &str) -> u32 {
    static SALT: LazyLock<RandomState> = LazyLock::new(RandomState::new);
    SALT.hash_one((tab, room)) as u32 | (1 << 31)
}

pub struct Banner {
    id: Id,
    signals: SignalStream<'static>,
}

#[derive(Clone)]
pub struct Id {
    connection: Connection,
    owner: String,
    number: u32,
}

fn avatar(source: &str) -> Option<Value<'static>> {
    let content = koushi_gpui_bridge::lookup_renderable_thumbnail(source)?;
    let pixels = image::load_from_memory(&content.bytes).ok()?.to_rgba8();
    let width = i32::try_from(pixels.width()).ok()?;
    let height = i32::try_from(pixels.height()).ok()?;
    Some(Value::from((
        width,
        height,
        width.checked_mul(4)?,
        true,
        8i32,
        4i32,
        pixels.into_raw(),
    )))
}

// Serialize only consecutive posts for one account and room. Some servers
// assign their own id even when given a nonzero replacement key.
pub(super) type Slot = Arc<Mutex<Option<Id>>>;

async fn post(
    slot: &Slot,
    room: u32,
    payload: super::NativeNotificationPayload,
    withdrawn: &mut futures::channel::oneshot::Receiver<super::Withdrawal>,
) -> Option<Banner> {
    let mut current = slot.lock().await;
    match withdrawn.try_recv() {
        Ok(None) => {}
        Ok(Some(super::Withdrawal::Close)) => {
            if let Some(id) = current.take() {
                remove(&id).await;
            }
            return None;
        }
        _ => return None,
    }
    let mut replace = room;
    if let Some(id) = current.as_ref()
        && let Ok(bus) = zbus::fdo::DBusProxy::new(&id.connection).await
        && let Ok(owner) = bus.get_name_owner(SERVICE.try_into().unwrap()).await
        && owner.as_str() == id.owner
    {
        replace = id.number;
    }
    let next = Banner::post(replace, payload.title, payload.body, payload.sender_avatar).await;
    if let Some(old) = current.take()
        && next.is_none()
    {
        remove(&old).await;
    }
    *current = next.as_ref().map(Banner::id);
    next
}

impl super::Banner for Banner {
    type Id = Id;

    async fn post(title: String, body: String) -> Option<Self> {
        // 0 asks the server for a banner that replaces none.
        Self::post(0, title, body, None).await
    }

    async fn post_at(
        place: &super::Place,
        payload: super::NativeNotificationPayload,
        withdrawn: &mut futures::channel::oneshot::Receiver<super::Withdrawal>,
    ) -> Option<Self> {
        post(&place.slot, place.room, payload, withdrawn).await
    }

    fn id(&self) -> Id {
        self.id()
    }

    async fn clicked(self) -> bool {
        self.clicked().await
    }

    async fn remove(id: &Id) {
        remove(id).await;
    }
}

impl Banner {
    pub async fn post(
        room: u32,
        title: String,
        body: String,
        source: Option<String>,
    ) -> Option<Self> {
        let connection = session().await.ok()?;
        let proxy = zbus::proxy::Builder::<Proxy>::new(&connection)
            .destination(SERVICE)
            .ok()?
            .path(PATH)
            .ok()?
            .interface(SERVICE)
            .ok()?
            .cache_properties(zbus::proxy::CacheProperties::No)
            .build()
            .await
            .ok()?;
        // Subscribe before Notify. A fast response can beat the method reply.
        let signals = proxy.receive_all_signals().await.ok()?;
        let mut hints = HashMap::from([
            ("desktop-entry", Value::from("Koushi")),
            ("category", Value::from("im.received")),
            // Core admits sound separately, even when banners are disabled.
            // Keep sound-name and sound-file out of Notify. On affected Plasma
            // versions, synchronous playback can freeze the shell (KDE bug 511472).
            ("suppress-sound", Value::from(true)),
        ]);
        if let Some(image) = source.as_deref().and_then(avatar) {
            hints.insert("image-data", image);
        }
        let body = body
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        let open = crate::i18n::t("context.selectRoom");
        let actions = vec!["default", open.as_ref()];
        let reply = proxy
            .call_method(
                "Notify",
                &(
                    crate::NAME,
                    room,
                    "koushi-desktop",
                    title,
                    body,
                    actions,
                    hints,
                    -1i32,
                ),
            )
            .await
            .ok()?;
        let owner = reply.header().sender()?.to_string();
        let number = reply.body().deserialize().ok()?;
        Some(Self {
            id: Id {
                connection,
                owner,
                number,
            },
            signals,
        })
    }

    pub fn id(&self) -> Id {
        self.id.clone()
    }

    pub async fn clicked(mut self) -> bool {
        while let Some(signal) = self.signals.next().await {
            let header = signal.header();
            if header.sender().map(|s| s.as_str()) != Some(self.id.owner.as_str()) {
                continue;
            }
            match header.member().map(|s| s.as_str()) {
                Some("ActionInvoked") => {
                    if let Ok((id, action)) = signal.body().deserialize::<(u32, String)>()
                        && id == self.id.number
                        && action == "default"
                    {
                        return true;
                    }
                }
                Some("NotificationClosed") => {
                    if let Ok((id, _)) = signal.body().deserialize::<(u32, u32)>()
                        && id == self.id.number
                    {
                        return false;
                    }
                }
                _ => {}
            }
        }
        false
    }
}

pub async fn remove(id: &Id) {
    // Never send a stale id to a replacement notification daemon.
    let _ = id
        .connection
        .call_method(
            Some(id.owner.as_str()),
            PATH,
            Some(SERVICE),
            "CloseNotification",
            &id.number,
        )
        .await;
}

/// KDE and Unity-compatible launchers associate this signal with Koushi.desktop.
pub async fn set_badge(count: u64) {
    let Ok(connection) = session().await else {
        return;
    };
    let props = HashMap::from([
        ("count", Value::from(count.min(i64::MAX as u64) as i64)),
        ("count-visible", Value::from(count != 0)),
    ]);
    let _ = connection
        .emit_signal(
            None::<&str>,
            "/chat/koushi/desktop",
            "com.canonical.Unity.LauncherEntry",
            "Update",
            &("application://Koushi.desktop", props),
        )
        .await;
}

pub async fn play_sound() -> Outcome {
    let data_dirs = env::var_os("XDG_DATA_DIRS")
        .filter(|dirs| !dirs.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    let sound = dirs::data_dir()
        .into_iter()
        .chain(env::split_paths(&data_dirs))
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join("sounds/freedesktop/stereo/message-new-instant.oga"))
        .find(|file| file.is_file());

    let event = (
        "canberra-gtk-play",
        &[OsStr::new("--id=message-new-instant")][..],
    );
    let Some(sound) = sound else {
        return play(&[event]).await;
    };
    let file = &[sound.as_os_str()][..];
    play(&[event, ("pw-play", file), ("paplay", file)]).await
}

pub(super) async fn play(players: &[(&str, &[&OsStr])]) -> Outcome {
    // Never look for a player in the working directory.
    let path = env::var_os("PATH").unwrap_or_else(|| "/usr/local/bin:/usr/bin:/bin".into());
    let Ok(path) = env::join_paths(env::split_paths(&path).filter(|dir| dir.is_absolute())) else {
        return Outcome::Unsupported;
    };
    if path.is_empty() {
        return Outcome::Unsupported;
    }

    let mut outcome = Outcome::Unsupported;
    let mut deadline = Timer::after(TIMEOUT);
    for &(player, args) in players {
        let attempt = async {
            async_process::Command::new(player)
                .env("PATH", &path)
                .args(args)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .kill_on_drop(true)
                .status()
                .await
        };
        match select(&mut deadline, Box::pin(attempt)).await {
            Either::Left(_) => return Outcome::Failed,
            Either::Right((Ok(status), _)) if status.success() => return Outcome::Played,
            Either::Right((Err(error), _)) if error.kind() == std::io::ErrorKind::NotFound => {}
            _ => outcome = Outcome::Failed,
        }
    }
    outcome
}
