//! The tray's gate: the override, the Omarchy plugin and the GNOME extension, on a private session bus.

#[cfg(test)]
#[expect(dead_code, reason = "each suite uses only part of the shared fixture")]
mod support;

#[cfg(test)]
mod tests {
    use std::fs;
    use std::time::Duration;

    use tokio::runtime::Builder as Runtime;

    use super::support::bus::{BUS_NAME, owned_connection};
    use super::support::players::PROPERTIES;
    use super::support::rig::Rig;
    use super::support::tray::{ITEM, ITEM_PATH, property, registered, shell, watcher};

    const QUIET_WINDOW: Duration = Duration::from_millis(100);

    /// Where a case puts the Omarchy plugin folder.
    enum Plugin {
        Absent,
        ConfigHome,
        /// Under `$HOME/.config`, where the Omarchy shell reads, while `XDG_CONFIG_HOME` points elsewhere.
        ShellFolder,
    }

    #[test]
    fn watcher_can_appear_after_the_daemon() {
        let runtime = Runtime::new_current_thread().enable_all().build().unwrap();
        let mut rig = Rig::new();
        let address = rig.session_bus().to_owned();
        rig.start();
        runtime.block_on(async {
            let _bus = owned_connection(&address, rig.daemon()).await;
            tokio::time::sleep(QUIET_WINDOW).await;
            let (_watcher, mut requests) = watcher(&address).await;
            registered(&mut requests).await;
        });
        assert!(!rig.daemon().log().contains("desktop tray:"));
        rig.finish();
    }

    #[test]
    fn tray_respects_overrides_and_desktop_integrations() {
        let runtime = Runtime::new_current_thread().enable_all().build().unwrap();
        // The shell's answer wins over the folder; with no shell the folder decides.
        for (setting, plugin, gnome, shell_state, enabled) in [
            (Some("0"), Plugin::Absent, false, None, false),
            (None, Plugin::ConfigHome, false, None, false),
            (None, Plugin::ShellFolder, false, None, false),
            (None, Plugin::Absent, true, None, false),
            (Some("1"), Plugin::ConfigHome, true, None, true),
            (None, Plugin::Absent, true, Some(2.0), true),
            (None, Plugin::Absent, false, Some(1.0), false),
            (None, Plugin::Absent, false, Some(6.0), true),
        ] {
            let desktop = gnome || shell_state.is_some();
            let mut rig = Rig::new();
            let plugin_root = match plugin {
                Plugin::Absent => None,
                Plugin::ConfigHome => Some(rig.session().config_home()),
                Plugin::ShellFolder => Some(rig.session().home().join(".config")),
            };
            if let Some(root) = plugin_root {
                fs::create_dir_all(root.join("omarchy/plugins/superwhisper.pods")).unwrap();
            }
            let data = rig.session().config_home().join("data");
            if gnome {
                fs::create_dir_all(data.join("gnome-shell/extensions/pods@superwhisper.com"))
                    .unwrap();
            }
            rig.prepare(move |command| {
                command.env("XDG_DATA_HOME", data).env(
                    "XDG_CURRENT_DESKTOP",
                    if desktop { "ubuntu:GNOME" } else { "KDE" },
                );
                if let Some(setting) = setting {
                    command.env("PODS_TRAY", setting);
                }
            });
            let address = rig.session_bus().to_owned();
            let (_watcher, mut requests) = runtime.block_on(watcher(&address));
            let _shell = shell_state.map(|state| runtime.block_on(shell(&address, state)));
            rig.start();
            runtime.block_on(async {
                let bus = owned_connection(&address, rig.daemon()).await;
                if enabled {
                    registered(&mut requests).await;
                    assert_eq!(
                        String::try_from(property(&bus, ITEM_PATH, ITEM, "Status").await).unwrap(),
                        "Passive"
                    );
                } else {
                    let reply = bus
                        .call_method(
                            Some(BUS_NAME),
                            ITEM_PATH,
                            Some(PROPERTIES),
                            "Get",
                            &(ITEM, "Status"),
                        )
                        .await;
                    assert!(
                        matches!(reply, Err(zbus::Error::FDO(ref error)) if matches!(**error, zbus::fdo::Error::UnknownObject(_))),
                        "{reply:?}"
                    );
                    assert!(
                        tokio::time::timeout(QUIET_WINDOW, requests.recv())
                            .await
                            .is_err()
                    );
                }
            });
            rig.finish();
        }
    }
}
