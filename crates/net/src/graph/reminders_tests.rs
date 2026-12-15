// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A reminder dismissed or snoozed here, told to Microsoft's server (#2860), through the strict
//! Graph stand-in. Nothing leaves this machine and everything is invented.

use mailcraft_model::remote::{EventResult, EventsUpload};
use mailcraft_model::remote_reminders::{ReminderAction, ReminderDo, ReminderOutcome};
use serde_json::json;

use super::standin::{StandIn, TOKEN};
use super::{EventOptions, push_events_at};

/// Wednesday 2026-10-14, 13:00 UTC.
const NOW: i64 = 1_791_982_800;

fn upload(reminders: Vec<ReminderAction>) -> EventsUpload {
    EventsUpload { account: 3, email: "owner@example.org".into(), reminders, ..Default::default() }
}

fn dismiss(remote: &str) -> ReminderAction {
    ReminderAction { account: 3, remote: remote.into(), at: NOW, ..Default::default() }
}

fn results(outcomes: &[ReminderOutcome]) -> Vec<EventResult> {
    outcomes.iter().map(|o| o.result).collect()
}

#[test]
fn a_dismissal_and_a_snooze_reach_the_event() {
    let server = StandIn::start().unwrap();
    let main = server.state().main_calendar();
    let budget = server.state().add_event(&main, "Budget review", NOW);
    let lunch = server.state().add_event(&main, "Lunch", NOW + 3_600);
    let snooze = ReminderAction { action: ReminderDo::Snooze, until: NOW + 600, ..dismiss(&lunch) };
    let sent = push_events_at(&server.url(), TOKEN, &upload(vec![dismiss(&budget), snooze.clone()]), &EventOptions::default());
    assert!(!sent.token_refused && sent.outcomes.is_empty());
    assert_eq!(results(&sent.reminders), [EventResult::Done, EventResult::Done], "{:?}", sent.reminders);
    assert_eq!(sent.reminders[1].action, snooze, "the action comes back with its answer");
    assert_eq!(server.state().reminders, [format!("dismiss:{budget}"), format!("snooze:{lunch}:2026-10-14T13:10:00Z")]);
}

#[test]
fn one_occurrence_of_a_series_is_found_and_the_series_is_left_alone() {
    let server = StandIn::start().unwrap();
    let main = server.state().main_calendar();
    let series = server.state().add_event(&main, "Stand-up", NOW);
    {
        let mut state = server.state();
        let stored = state.events.iter_mut().find(|e| e.id == series).unwrap();
        stored.recurrence = Some(json!({"pattern": {"type": "daily", "interval": 1}, "range": {"type": "noEnd", "startDate": "2026-10-14"}}));
    }
    let tomorrow = ReminderAction { account: 3, series: series.clone(), occurrence: NOW + 86_400, at: NOW, ..Default::default() };
    let sent = push_events_at(&server.url(), TOKEN, &upload(vec![tomorrow]), &EventOptions::default());
    assert_eq!(results(&sent.reminders), [EventResult::Done], "{:?}", sent.reminders);
    let done = server.state().reminders.clone();
    assert_eq!(done.len(), 1);
    assert!(done[0].starts_with("dismiss:") && done[0] != format!("dismiss:{series}"), "the occurrence's own id: {done:?}");
    // A time the series has no occurrence at: gone, and nothing is done.
    let never = ReminderAction { account: 3, series, occurrence: NOW + 86_400 + 7 * 3_600, at: NOW, ..Default::default() };
    let sent = push_events_at(&server.url(), TOKEN, &upload(vec![never]), &EventOptions::default());
    assert_eq!(results(&sent.reminders), [EventResult::Gone]);
    assert_eq!(server.state().reminders.len(), 1);
}

#[test]
fn what_the_server_no_longer_has_is_gone_and_a_malformed_id_is_refused() {
    let server = StandIn::start().unwrap();
    let main = server.state().main_calendar();
    let kept = server.state().add_event(&main, "Budget review", NOW);
    let missing = "AAMkAGQ4NmQ5ZTEzLTk0YTAtNDg2Yy1hYzI5LTk5MDAwMDAwMDAwMA=";
    let actions = vec![dismiss(missing), dismiss("short"), ReminderAction::default(), dismiss(&kept)];
    let sent = push_events_at(&server.url(), TOKEN, &upload(actions), &EventOptions::default());
    assert_eq!(results(&sent.reminders), [EventResult::Gone, EventResult::Refused, EventResult::Refused, EventResult::Done]);
    // What the owner reads says nothing that was sent.
    assert!(sent.reminders.iter().all(|o| !o.error.contains(missing) && !o.error.contains(TOKEN)), "{:?}", sent.reminders);
}

#[test]
fn a_refused_sign_in_stops_and_a_shared_mailbox_is_never_told() {
    let server = StandIn::start().unwrap();
    let main = server.state().main_calendar();
    let budget = server.state().add_event(&main, "Budget review", NOW);
    let sent = push_events_at(&server.url(), "not-the-token", &upload(vec![dismiss(&budget), dismiss(&budget)]), &EventOptions::default());
    assert!(sent.token_refused && sent.reminders.is_empty());
    let shared = EventOptions { shared: "team@example.org".into(), ..Default::default() };
    let sent = push_events_at(&server.url(), TOKEN, &upload(vec![dismiss(&budget)]), &shared);
    assert!(sent.reminders.is_empty());
    assert!(server.state().reminders.is_empty());
}
