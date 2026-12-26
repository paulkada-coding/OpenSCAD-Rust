//! User preferences, saved between runs by eframe's persistence.

use eframe::egui;
use serde::{Deserialize, Serialize};

pub const STORAGE_KEY: &str = "settings";

/// How often the window is redrawn.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum FrameRate {
    /// Redraw every refresh. A steady frame rate keeps variable-refresh
    /// displays (G-Sync / FreeSync) at a fixed rate, which avoids the
    /// brightness flicker OLED panels show when the rate keeps changing.
    #[default]
    Constant,
    /// Redraw only when something changes: lowest power use.
    OnDemand,
}

/// Which side of the window hosts the Customizer ("Parameters") panel.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum PanelSide {
    #[default]
    Right,
    Left,
}

/// Light or dark colors.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Colors {
    /// Those of Windows.
    #[default]
    System,
    Light,
    Dark,
}

impl Colors {
    pub fn preference(self) -> egui::ThemePreference {
        match self {
            Self::System => egui::ThemePreference::System,
            Self::Light => egui::ThemePreference::Light,
            Self::Dark => egui::ThemePreference::Dark,
        }
    }
}

/// What a side panel shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Tab {
    /// The tree of the objects.
    Model,
    Code,
    Properties,
    Parameters,
}

/// The panels around the 3D view.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Layout {
    pub left: bool,
    pub right: bool,
    pub console: bool,
    pub left_tab: Tab,
    pub right_tab: Tab,
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            left: true,
            right: true,
            console: false,
            left_tab: Tab::Model,
            right_tab: Tab::Properties,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub colors: Colors,
    pub layout: Layout,
    pub frame_rate: FrameRate,
    pub customizer_side: PanelSide,
    /// Re-render the model while typing, without saving.
    pub live_preview: bool,
    /// Check GitHub Releases at most once per day on startup.
    pub check_updates_at_startup: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            colors: Colors::default(),
            layout: Layout::default(),
            frame_rate: FrameRate::default(),
            customizer_side: PanelSide::default(),
            live_preview: true,
            check_updates_at_startup: true,
        }
    }
}

impl Settings {
    pub fn load(storage: Option<&dyn eframe::Storage>) -> Self {
        storage
            .and_then(|s| eframe::get_value(s, STORAGE_KEY))
            .unwrap_or_default()
    }
}

/// Contents of the settings window; changes apply immediately.
pub fn settings_ui(ui: &mut egui::Ui, settings: &mut Settings) {
    ui.heading("Display");
    ui.add_space(4.0);
    ui.label("Colors");
    ui.horizontal(|ui| {
        for (colors, name) in [
            (Colors::System, "Like Windows"),
            (Colors::Light, "Light"),
            (Colors::Dark, "Dark"),
        ] {
            ui.radio_value(&mut settings.colors, colors, name);
        }
    });
    ui.add_space(8.0);
    ui.label("Frame rate");
    ui.radio_value(
        &mut settings.frame_rate,
        FrameRate::Constant,
        "Constant (recommended for OLED and G-Sync/FreeSync monitors)",
    );
    ui.radio_value(
        &mut settings.frame_rate,
        FrameRate::OnDemand,
        "On demand (lowest power usage)",
    );
    ui.add_space(4.0);
    ui.weak(
        "With G-Sync/FreeSync the monitor refresh rate follows the app: when it varies \
         continuously, OLED panels slightly shift brightness (VRR flicker). In constant mode \
         the app redraws on every monitor refresh, keeping the refresh rate steady.",
    );
    ui.add_space(4.0);
    ui.weak(
        "Alternatively, you can disable G-Sync for this app only in NVIDIA Control Panel → \
         Manage 3D settings → Program Settings → Monitor Technology: Fixed Refresh.",
    );

    ui.add_space(8.0);
    let dt = ui.input(|i| i.stable_dt).max(1e-4);
    ui.label(format!("Frames per second: {:.0}", 1.0 / dt));

    ui.add_space(12.0);
    ui.separator();
    ui.add_space(4.0);
    ui.heading("Layout");
    ui.add_space(4.0);
    ui.label("Side of the Parameters tab");
    ui.radio_value(
        &mut settings.customizer_side,
        PanelSide::Right,
        "Right, next to the properties",
    );
    ui.radio_value(
        &mut settings.customizer_side,
        PanelSide::Left,
        "Left, next to the model and the code",
    );

    ui.add_space(12.0);
    ui.separator();
    ui.add_space(4.0);
    ui.heading("Editor");
    ui.add_space(4.0);
    ui.checkbox(
        &mut settings.live_preview,
        "Update the model while typing (without saving)",
    );
    ui.weak("When off, the model is updated when you save (Ctrl+S) or press F5.");

    ui.add_space(12.0);
    ui.separator();
    ui.add_space(4.0);
    ui.heading("Updates");
    ui.add_space(4.0);
    ui.checkbox(
        &mut settings.check_updates_at_startup,
        "Check for updates at startup",
    );
    ui.weak("Checks GitHub Releases at most once every 24 hours. No personal data is sent.");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_settings_without_update_flag_default_to_enabled() {
        let legacy_json =
            r#"{"frame_rate":"OnDemand","customizer_side":"Left","live_preview":false}"#;
        let parsed: Settings = serde_json::from_str(legacy_json).unwrap();
        assert_eq!(parsed.frame_rate, FrameRate::OnDemand);
        assert_eq!(parsed.customizer_side, PanelSide::Left);
        assert!(!parsed.live_preview);
        assert!(parsed.check_updates_at_startup);
        assert_eq!(parsed.colors, Colors::System);
        assert_eq!(parsed.layout, Layout::default());
    }
}
