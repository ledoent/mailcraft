// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The Dock's unread count (#2859) is on unless the owner turns it off, kept with the window's
//! settings, and a command like the other Options switches.

use crate::{MailApp, Services, UiState};
use serde_json::json;

#[test]
fn the_switch_is_on_for_old_settings_round_trips_and_a_damaged_one_reads_as_on() {
    let old: UiState = serde_json::from_value(json!({"theme": "dark"})).unwrap();
    assert!(old.dock_badge, "settings saved before the switch existed show the count");
    let saved = serde_json::to_value(UiState { dock_badge: false, ..old }).unwrap();
    assert_eq!(saved["dockBadge"], false);
    assert!(!serde_json::from_value::<UiState>(saved).unwrap().dock_badge);
    for junk in [json!("junk"), json!(0), json!(null), json!([]), json!({})] {
        let damaged: UiState = serde_json::from_value(json!({"dockBadge": junk, "theme": "dark"})).unwrap();
        assert!(damaged.dock_badge, "{junk}");
        assert_eq!(damaged.theme, crate::theme::Appearance::Dark, "a damaged switch doesn't lose the other settings");
    }
}

#[test]
fn the_command_sets_and_toggles_but_refuses_invalid_values() {
    let mut app = MailApp::new(mailcraft_engine::Session::new(mailcraft_model::Mailbox::default()), Services::default());
    assert!(app.ui.dock_badge);
    assert_eq!(app.execute("ui.dockBadge", json!({"value": false})).unwrap()["value"], false);
    for junk in [json!(null), json!(1), json!("true"), json!([]), json!({})] {
        assert!(app.execute("ui.dockBadge", json!({"value": junk})).is_err());
        assert!(!app.ui.dock_badge);
    }
    assert_eq!(app.execute("ui.dockBadge", json!({})).unwrap()["value"], true);
    assert!(app.ui.dock_badge);
}

#[cfg(target_os = "macos")]
#[test]
fn the_checkbox_is_in_general_on_by_default_in_light_and_dark() {
    use egui_kittest::kittest::Queryable as _;
    for theme in ["light", "dark"] {
        let mut app = MailApp::new(mailcraft_engine::Session::new(mailcraft_model::Mailbox::default()), Services::default());
        app.session.driver.set_auto_sync(false);
        app.autosave = false;
        app.execute("ui.theme", json!({"value": theme})).unwrap();
        app.execute("ui.backstage", json!({"value": true, "page": "options"})).unwrap();
        let mut harness = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .allow_missing_glyphs()
            .with_size(egui::vec2(1280.0, 800.0))
            .with_step_dt(1.0 / 60.0)
            .build_ui_state(
                |ui, app: &mut MailApp| {
                    app.logic(ui.ctx());
                    app.ui(ui);
                },
                app,
            );
        harness.run_steps(4);
        assert!(harness.state().ui.dock_badge);
        if let Ok(dir) = std::env::var("MAILCRAFT_SHOTS_DIR") {
            harness.render().unwrap().save(std::path::Path::new(&dir).join(format!("dock-badge-options-{theme}.png"))).unwrap();
        }
        harness.get_by_label("Show the unread count on the Dock icon").click();
        harness.run_steps(4);
        assert!(!harness.state().ui.dock_badge);
        harness.get_by_label("Show the unread count on the Dock icon").click();
        harness.run_steps(4);
        assert!(harness.state().ui.dock_badge);
    }
}
