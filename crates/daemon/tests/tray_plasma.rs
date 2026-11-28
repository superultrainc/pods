//! The tray gate against the Plasma widget: placed on a panel it replaces the tray, merely installed it does not.

#[cfg(test)]
#[expect(dead_code, reason = "each suite uses only part of the shared fixture")]
mod support;

#[cfg(test)]
mod tests {
    use std::fs;
    use std::time::Duration;

    use tokio::runtime::Builder as Runtime;
    use tokio::sync::mpsc;
    use zbus::connection::Builder;
    use zbus::{Connection, interface};

    use super::support::HANG_LIMIT;
    use super::support::bus::owned_connection;
    use super::support::rig::Rig;

    const WATCHER: &str = "org.kde.StatusNotifierWatcher";
    const WATCHER_PATH: &str = "/StatusNotifierWatcher";
    const ITEM_PATH: &str = "/StatusNotifierItem";
    const APPLETS_FILE: &str = "plasma-org.kde.plasma.desktop-appletsrc";
    const QUIET_WINDOW: Duration = Duration::from_millis(300);
    const PLACED: &str = "[Containments][1][Applets][7]\nplugin=com.superwhisper.pods\n";
    /// Only the applet's Configuration subgroup names the plugin, so nothing is placed.
    const SUBGROUP_ONLY: &str =
        "[Containments][1][Applets][7][Configuration]\nplugin=com.superwhisper.pods\n";
    const OTHER_WIDGET: &str = "[Containments][1][Applets][7]\nplugin=org.kde.plasma.battery\n";

    #[derive(Debug)]
    struct Watcher(mpsc::UnboundedSender<String>);

    #[interface(name = "org.kde.StatusNotifierWatcher")]
    impl Watcher {
        fn register_status_notifier_item(&self, path: &str) {
            self.0.send(path.to_owned()).unwrap();
        }
    }

    async fn watcher(address: &str) -> (Connection, mpsc::UnboundedReceiver<String>) {
        let (sent, received) = mpsc::unbounded_channel();
        let connection = Builder::address(address)
            .serve_at(WATCHER_PATH, Watcher(sent))
            .name(WATCHER)
            .build()
            .await
            .unwrap();
        (connection, received)
    }

    #[test]
    fn placed_plasma_widget_replaces_the_tray() {
        let runtime = Runtime::new_current_thread().enable_all().build().unwrap();
        for (desktop, applets, tray) in [
            ("KDE", PLACED, false),
            ("KDE", SUBGROUP_ONLY, true),
            ("KDE", OTHER_WIDGET, true),
            ("Hyprland", PLACED, true),
        ] {
            let mut rig = Rig::new();
            let config = rig.session().config_home();
            fs::create_dir_all(&config).unwrap();
            fs::write(config.join(APPLETS_FILE), applets).unwrap();
            rig.prepare(move |command| {
                command.env("XDG_CURRENT_DESKTOP", desktop);
            });
            let address = rig.session_bus().to_owned();
            let (_watcher, mut requests) = runtime.block_on(watcher(&address));
            rig.start();
            runtime.block_on(async {
                let _bus = owned_connection(&address, rig.daemon()).await;
                if tray {
                    let requested = tokio::time::timeout(HANG_LIMIT, requests.recv()).await;
                    let path = requested.unwrap();
                    assert_eq!(path.as_deref(), Some(ITEM_PATH), "{desktop} {applets:?}");
                } else {
                    let requested = tokio::time::timeout(QUIET_WINDOW, requests.recv()).await;
                    assert!(requested.is_err(), "{desktop} {applets:?}: {requested:?}");
                }
            });
            rig.finish();
        }
    }
}
