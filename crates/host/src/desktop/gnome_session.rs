//! What GNOME asks its session manager for. There is none in our sessions, which run just the shell. So the host answers
//! in its place, and "Log Out" in the menu works.

use anyhow::{Context, Result};
use futures_util::StreamExt;
use std::{collections::HashMap, sync::atomic::{AtomicU32, Ordering::Relaxed}, time::Duration};
use zbus::{fdo::{RequestNameFlags, RequestNameReply}, message::Type, wire::{ObjectPath, Variant}, Connection, Message, MessageStream, Proxy};

const NAME: &str = "org.gnome.SessionManager";
const PATH: &str = "/org/gnome/SessionManager";

/// Takes the session manager's place, unless there is one.
pub async fn serve() -> Result<()> {
    let bus = Connection::session().await?;
    let calls = MessageStream::from(&bus);
    if bus.request_name_with_flags(NAME, RequestNameFlags::DO_NOT_QUEUE).await.is_ok_and(|r| r == RequestNameReply::PrimaryOwner) {
        tokio::spawn(answer(bus, calls));
    }
    Ok(())
}

async fn answer(bus: Connection, mut calls: MessageStream) {
    while let Some(Ok(m)) = calls.next().await {
        if m.message_type() == Type::MethodCall {
            if let Err(e) = one(&bus, &m).await {
                eprintln!("session manager: {e:#}");
            }
        }
    }
}

async fn one(bus: &Connection, m: &Message) -> Result<()> {
    static COOKIE: AtomicU32 = AtomicU32::new(1);
    let h = m.header();
    let property = |name: &str| match name {
        "SessionName" => Some(Variant::from("gnome")),
        "SessionIsActive" => Some(Variant::from(true)),
        "InhibitedActions" => Some(Variant::from(0u32)),
        "Renderer" => Some(Variant::from("")),
        _ => None,
    };
    match h.member().map_or("", |m| m.as_str()) {
        "Logout" => {
            let mode: u32 = m.body().deserialize()?;
            bus.reply(&h, &()).await?;
            let bus = bus.clone();
            // The shell answers only while this goes on listening.
            tokio::spawn(async move {
                // 0 is with a question, the others are without.
                if mode != 0 || agreed(&bus).await.unwrap_or_else(|e| {
                    eprintln!("GNOME did not ask before logging out: {e:#}");
                    true
                }) {
                    // SAFETY: a signal to this program itself, which ends as if the service had asked.
                    unsafe { libc::raise(libc::SIGTERM) };
                }
            });
        }
        // Whoever looks at a desktop from afar cannot turn the computer on again.
        "CanShutdown" | "CanRebootToFirmwareSetup" | "IsInhibited" => bus.reply(&h, &(false,)).await?,
        "IsSessionRunning" => bus.reply(&h, &(true,)).await?,
        "Inhibit" => bus.reply(&h, &(COOKIE.fetch_add(1, Relaxed),)).await?,
        "RegisterClient" => bus.reply(&h, &(ObjectPath::try_from(format!("{PATH}/Client{}", COOKIE.fetch_add(1, Relaxed)))?,)).await?,
        "GetClients" | "GetInhibitors" => bus.reply(&h, &(Vec::<ObjectPath<'_>>::new(),)).await?,
        "Uninhibit" | "UnregisterClient" | "Setenv" | "InitializationError" => bus.reply(&h, &()).await?,
        "GetAll" => {
            let all: HashMap<_, _> = ["SessionName", "SessionIsActive", "InhibitedActions", "Renderer"].into_iter().filter_map(|n| Some((n, property(n)?))).collect();
            bus.reply(&h, &(all,)).await?;
        }
        "Get" => {
            let (_, name): (String, String) = m.body().deserialize()?;
            match property(&name) {
                Some(v) => bus.reply(&h, &(v,)).await?,
                None => bus.reply_error(&h, "org.freedesktop.DBus.Error.UnknownProperty", &("no such property",)).await?,
            }
        }
        _ => bus.reply_error(&h, "org.freedesktop.DBus.Error.UnknownMethod", &("not available in a Slipstream session",)).await?,
    }
    Ok(())
}

/// Shows GNOME's own question. It agrees by itself after a minute.
async fn agreed(bus: &Connection) -> Result<bool> {
    let dialog = Proxy::new(bus, "org.gnome.Shell", "/org/gnome/SessionManager/EndSessionDialog", "org.gnome.SessionManager.EndSessionDialog").await?;
    let mut answers = dialog.receive_all_signals().await?;
    const LOGOUT: u32 = 0;
    dialog.call::<_, _, ()>("Open", &(LOGOUT, 0u32, 60u32, Vec::<ObjectPath<'_>>::new())).await.context("no dialog")?;
    let wait = async {
        while let Some(m) = answers.next().await {
            match m.header().member().map(|m| m.as_str()) {
                Some("ConfirmedLogout") => return true,
                Some("Canceled" | "Closed") => return false,
                _ => {}
            }
        }
        false
    };
    Ok(tokio::time::timeout(Duration::from_secs(90), wait).await.unwrap_or(false))
}
