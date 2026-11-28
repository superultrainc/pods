//! A fake tray host and a fake GNOME Shell on the private session bus, for the tray suites.

use std::collections::HashMap;

use tokio::sync::mpsc;
use zbus::connection::Builder;
use zbus::export::serde::Serialize;
use zbus::{Connection, DynamicType, Message, OwnedVariant, interface};

use super::HANG_LIMIT;
use super::bus::BUS_NAME;
use super::players::PROPERTIES;

pub(crate) const ITEM: &str = "org.kde.StatusNotifierItem";
pub(crate) const ITEM_PATH: &str = "/StatusNotifierItem";
const WATCHER: &str = "org.kde.StatusNotifierWatcher";
const WATCHER_PATH: &str = "/StatusNotifierWatcher";
const SHELL: &str = "org.gnome.Shell";
const SHELL_PATH: &str = "/org/gnome/Shell";

#[derive(Debug)]
struct Watcher(mpsc::UnboundedSender<String>);

#[interface(name = "org.kde.StatusNotifierWatcher")]
impl Watcher {
    fn register_status_notifier_item(&self, path: &str) {
        self.0.send(path.to_owned()).unwrap();
    }
}

/// Answers `GetExtensionInfo` with one `ExtensionState`, as GNOME Shell 46 to 51 do.
#[derive(Debug)]
struct Shell(f64);

#[interface(name = "org.gnome.Shell.Extensions")]
impl Shell {
    fn get_extension_info(&self, uuid: &str) -> HashMap<String, OwnedVariant> {
        assert_eq!(uuid, "pods@superwhisper.com");
        HashMap::from([("state".to_owned(), OwnedVariant::from(self.0))])
    }
}

pub(crate) async fn shell(address: &str, state: f64) -> Connection {
    Builder::address(address)
        .serve_at(SHELL_PATH, Shell(state))
        .name(SHELL)
        .build()
        .await
        .unwrap()
}

pub(crate) async fn watcher(address: &str) -> (Connection, mpsc::UnboundedReceiver<String>) {
    let (sent, received) = mpsc::unbounded_channel();
    let connection = Builder::address(address)
        .serve_at(WATCHER_PATH, Watcher(sent))
        .name(WATCHER)
        .build()
        .await
        .unwrap();
    (connection, received)
}

pub(crate) async fn registered(requests: &mut mpsc::UnboundedReceiver<String>) {
    let requested = tokio::time::timeout(HANG_LIMIT, requests.recv()).await;
    assert_eq!(
        requested
            .expect("watcher registration timed out")
            .as_deref(),
        Some(ITEM_PATH)
    );
}

pub(crate) async fn call(
    bus: &Connection,
    path: &str,
    interface: &str,
    member: &str,
    body: &(impl Serialize + DynamicType),
) -> Message {
    bus.call_method(Some(BUS_NAME), path, Some(interface), member, body)
        .await
        .unwrap()
}

pub(crate) async fn property(
    bus: &Connection,
    path: &str,
    interface: &str,
    name: &str,
) -> OwnedVariant {
    call(bus, path, PROPERTIES, "Get", &(interface, name))
        .await
        .body()
        .deserialize()
        .unwrap()
}
