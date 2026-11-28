//! Whether a Plasma panel or the Plasma system tray holds the Pods widget.

use std::env;
use std::fs::File;
use std::io::Read;
use std::path::Path;

use super::xdg_home;

const PLUGIN: &str = "com.superwhisper.pods";
/// Where plasmashell keeps every containment and applet of the desktop shell.
const APPLETS_FILE: &str = "plasma-org.kde.plasma.desktop-appletsrc";
/// Bounds memory when reading the Plasma desktop layout file.
const MAX_APPLETS_FILE_BYTES: u64 = 1024 * 1024;

/// An installed widget only shows in Add Widgets, so this reads what the shell actually placed.
pub(super) async fn widget_placed() -> bool {
    let kde = env::var("XDG_CURRENT_DESKTOP").is_ok_and(|desktop| desktop.contains("KDE"));
    let Some(path) = kde
        .then(|| xdg_home("XDG_CONFIG_HOME", ".config"))
        .flatten()
        .map(|config| config.join(APPLETS_FILE))
    else {
        return false;
    };
    tokio::task::spawn_blocking(move || read_bounded(&path).is_some_and(|text| holds_widget(&text)))
        .await
        .unwrap_or(false)
}

fn read_bounded(path: &Path) -> Option<String> {
    let file = File::open(path).ok()?;
    let mut text = String::new();
    file.take(MAX_APPLETS_FILE_BYTES)
        .read_to_string(&mut text)
        .ok()?;
    Some(text)
}

// Sample input: "[Containments][8][Applets][42]\nimmutability=1\nplugin=com.superwhisper.pods\n".
fn holds_widget(text: &str) -> bool {
    let mut in_applet = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            in_applet = is_applet_group(line);
        } else if in_applet
            && let Some((key, value)) = line.split_once('=')
            && key.trim() == "plugin"
            && value.trim() == PLUGIN
        {
            return true;
        }
    }
    false
}

// Sample input: `[Containments][8][Applets][42]`, but not its `[Configuration]` subgroup.
fn is_applet_group(header: &str) -> bool {
    let Some(inner) = header
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
    else {
        return false;
    };
    let parts: Vec<&str> = inner.split("][").collect();
    matches!(
        parts.as_slice(),
        ["Containments", containment, "Applets", applet] if numeric(containment) && numeric(applet)
    )
}

fn numeric(id: &str) -> bool {
    !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::holds_widget;

    #[test]
    fn panel_applet_counts() {
        let text = "[Containments][1]\nplugin=org.kde.panel\n\n\
            [Containments][1][Applets][7]\nimmutability=1\nplugin=com.superwhisper.pods\n";
        assert!(holds_widget(text));
    }

    #[test]
    fn system_tray_applet_counts() {
        let text = "[Containments][8]\nplugin=org.kde.plasma.private.systemtray\n\n\
            [Containments][8][Applets][42]\nplugin = com.superwhisper.pods\n";
        assert!(holds_widget(text));
    }

    #[test]
    fn other_groups_and_plugins_do_not_count() {
        for text in [
            "",
            "[Containments][1][Applets][7]\nplugin=org.kde.plasma.battery\n",
            "[Containments][1]\nplugin=com.superwhisper.pods\n",
            "[Containments][1][Applets][7][Configuration]\nplugin=com.superwhisper.pods\n",
            "[Containments][1][Applets][x]\nplugin=com.superwhisper.pods\n",
            "[Containments][1][Applets][7]\nextraItems=com.superwhisper.pods\n",
            "[Containments][1][Applets][7]\nplugin=com.superwhisper.pods.extra\n",
            "[Containments][1][Applets][7]\n[General]\nplugin=com.superwhisper.pods\n",
            "plugin=com.superwhisper.pods\n",
        ] {
            assert!(!holds_widget(text), "{text:?}");
        }
    }

    #[test]
    fn a_later_group_still_counts() {
        let text = "[Containments][1][Applets][3]\nplugin=org.kde.plasma.kickoff\n\
            [Containments][1][Applets][3][Configuration][General]\nfavorites=a\n\
            [Containments][1][Applets][9]\nplugin=com.superwhisper.pods\n";
        assert!(holds_widget(text));
    }

    #[test]
    fn oversized_settings_read_is_capped() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(super::APPLETS_FILE);
        let pad = "a".repeat(usize::try_from(super::MAX_APPLETS_FILE_BYTES).unwrap() + 128);
        let body = format!("{pad}\n[Containments][1][Applets][9]\nplugin=com.superwhisper.pods\n");
        std::fs::write(&path, body).unwrap();
        let text = super::read_bounded(&path).unwrap();
        assert_eq!(
            u64::try_from(text.len()).unwrap(),
            super::MAX_APPLETS_FILE_BYTES
        );
        assert!(!holds_widget(&text));
    }
}
