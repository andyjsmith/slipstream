//! The Secret Service, which GNOME Keyring, KeePassXC, new versions of KDE and others provide, and KWallet's own interface
//! for older versions of KDE. Each takes the place of the other where it is missing.

use anyhow::{bail, ensure, Context, Result};
use secret_service::{Collection, EncryptionType, Error, SecretService};
use std::{collections::HashMap, future::Future};
use zbus::{zvariant::{DynamicType, Type}, Connection};

const APP: &str = "Slipstream";

fn wait<T>(f: impl Future<Output = Result<T>>) -> Result<T> {
    tokio::runtime::Builder::new_current_thread().enable_all().build()?.block_on(f)
}

enum Store {
    Wallet(Wallet),
    Service(SecretService<'static>),
}

/// Whether the bus has this service or can start it.
async fn starts(bus: &Connection, name: &str) -> bool {
    const BUS: &str = "org.freedesktop.DBus";
    bus.call_method(Some(BUS), "/org/freedesktop/DBus", Some(BUS), "StartServiceByName", &(name, 0u32)).await.is_ok()
}

async fn open() -> Result<Store> {
    let bus = Connection::session().await.context("there is no session bus, and so no password store")?;
    let kde = std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|d| d.split(':').any(|d| d.eq_ignore_ascii_case("kde")));
    // New versions keep their old interface too, but there it fails for a person without a wallet, after making one.
    let old_kde = kde && !starts(&bus, "org.kde.secretservicecompat").await;
    for wallet in [old_kde, !old_kde] {
        if wallet {
            if let Some(w) = Wallet::find(&bus).await {
                return Ok(Store::Wallet(w));
            }
        } else if let Ok(s) = SecretService::connect(EncryptionType::Dh).await {
            return Ok(Store::Service(s));
        }
    }
    bail!("this computer has no password store, such as GNOME Keyring or KWallet")
}

pub fn get(address: &str, user: &str) -> Result<Option<String>> {
    wait(async {
        match open().await? {
            Store::Wallet(w) => w.get(&key(address, user)).await,
            Store::Service(s) => {
                let found = s.search_items(about(address, user)).await.map_err(plain)?;
                let Some(item) = found.unlocked.first().or(found.locked.first()) else { return Ok(None) };
                if item.is_locked().await.map_err(plain)? {
                    item.unlock().await.map_err(plain)?;
                }
                let secret = item.get_secret().await.map_err(plain)?;
                Ok(Some(String::from_utf8(secret).context("the saved password is not text")?))
            }
        }
    })
}

pub fn set(address: &str, user: &str, password: &str) -> Result<()> {
    wait(async {
        match open().await? {
            Store::Wallet(w) => w.set(&key(address, user), password).await,
            Store::Service(s) => {
                let c = collection(&s).await.map_err(plain)?;
                if c.is_locked().await.map_err(plain)? {
                    c.unlock().await.map_err(plain)?;
                }
                let label = format!("{APP}: {}", key(address, user));
                c.create_item(&label, about(address, user), password.as_bytes(), true, "text/plain").await.map_err(plain)?;
                Ok(())
            }
        }
    })
}

pub fn forget(address: &str, user: &str) -> Result<()> {
    wait(async {
        match open().await? {
            Store::Wallet(w) => w.forget(&key(address, user)).await,
            Store::Service(s) => {
                let found = s.search_items(about(address, user)).await.map_err(plain)?;
                for item in found.unlocked.iter().chain(&found.locked) {
                    if item.is_locked().await.map_err(plain)? {
                        item.unlock().await.map_err(plain)?;
                    }
                    item.delete().await.map_err(plain)?;
                }
                Ok(())
            }
        }
    })
}

fn key(address: &str, user: &str) -> String {
    format!("{user}@{address}")
}

/// What an item is found by.
fn about<'a>(address: &'a str, user: &'a str) -> HashMap<&'a str, &'a str> {
    HashMap::from([("xdg:schema", "io.github.slipstream"), ("address", address), ("user", user)])
}

fn plain(e: Error) -> anyhow::Error {
    match e {
        Error::Prompt | Error::Locked => anyhow::anyhow!("the password store stayed locked"),
        e => anyhow::Error::new(e).context("the password store does not work"),
    }
}

/// Where new passwords go. A person's first one may have to be made, for which the store asks for its password.
async fn collection<'a>(s: &'a SecretService<'static>) -> Result<Collection<'a>, Error> {
    match s.get_default_collection().await {
        Err(Error::NoResult) => s.create_collection("Default", "default").await,
        c => c,
    }
}

struct Wallet {
    bus: Connection,
    /// The program's name differs between KDE's versions.
    name: &'static str,
}

impl Wallet {
    async fn find(bus: &Connection) -> Option<Self> {
        for name in ["kwalletd6", "kwalletd5"] {
            let w = Self { bus: bus.clone(), name };
            if w.call("isEnabled", &()).await.unwrap_or(false) {
                return Some(w);
            }
        }
        None
    }

    async fn call<B, R>(&self, method: &str, body: &B) -> Result<R>
    where
        B: serde::ser::Serialize + DynamicType,
        R: serde::de::DeserializeOwned + Type,
    {
        let (to, path) = (format!("org.kde.{}", self.name), format!("/modules/{}", self.name));
        let reply = self.bus.call_method(Some(to.as_str()), path.as_str(), Some("org.kde.KWallet"), method, body).await.context("KWallet does not work")?;
        Ok(reply.body().deserialize()?)
    }

    /// Asks the person for the wallet's password if it is closed.
    async fn open(&self) -> Result<i32> {
        let wallet: String = self.call("networkWallet", &()).await?;
        let handle: i32 = self.call("open", &(wallet, 0i64, APP)).await?;
        ensure!(handle >= 0, "the wallet stayed closed");
        Ok(handle)
    }

    async fn get(&self, key: &str) -> Result<Option<String>> {
        let h = self.open().await?;
        if !self.call::<_, bool>("hasEntry", &(h, APP, key, APP)).await? {
            return Ok(None);
        }
        Ok(Some(self.call("readPassword", &(h, APP, key, APP)).await?))
    }

    async fn set(&self, key: &str, password: &str) -> Result<()> {
        let h = self.open().await?;
        if !self.call::<_, bool>("hasFolder", &(h, APP, APP)).await? {
            ensure!(self.call::<_, bool>("createFolder", &(h, APP, APP)).await?, "KWallet did not save the password");
        }
        let failed: i32 = self.call("writePassword", &(h, APP, key, password, APP)).await?;
        ensure!(failed == 0, "KWallet did not save the password");
        Ok(())
    }

    async fn forget(&self, key: &str) -> Result<()> {
        let h = self.open().await?;
        if self.call::<_, bool>("hasEntry", &(h, APP, key, APP)).await? {
            let failed: i32 = self.call("removeEntry", &(h, APP, key, APP)).await?;
            ensure!(failed == 0, "KWallet did not remove the password");
        }
        Ok(())
    }
}
