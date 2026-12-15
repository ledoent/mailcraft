// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Dismiss and Snooze of an event's reminder, told to the server that keeps the event (#2860).
//! The server's side is written out by hand, as `mailcraft-net` brings it from Microsoft Graph;
//! everyone and everything is invented.

use mailcraft_model::remote::{EventResult, EventsDownload, EventsUploaded, RemoteEvent, RemoteEventKind};
use mailcraft_model::remote_reminders::{MAX_REMINDER_ACTIONS, MAX_REMINDER_TRIES, ReminderAction, ReminderDo, ReminderOutcome};
use mailcraft_model::{Freq, Id, Mailbox, Recurrence};
use mailcraft_time::{Date, DateTime, Timestamp, Weekday};
use serde_json::{Value, json};

use crate::Session;
use crate::cmd::calendar_reminders::{told_to_server, upload};
use crate::cmd::remote::{apply_event_outcomes, apply_events, event_upload, events_waiting};

/// A zone four hours behind UTC.
const OFFSET: i32 = -240;

/// An instant, by the clock in UTC.
fn at(month: u8, day: u8, hour: u8, minute: u8) -> Timestamp {
    DateTime::new(Date::new(2026, month, day).unwrap(), hour, minute, 0).unwrap().to_timestamp(0)
}

/// Wednesday 2026-10-14, 08:50 here.
fn now() -> Timestamp {
    at(10, 14, 12, 50)
}

struct Rig {
    s: Session,
    account: Id,
    /// "Budget review", once, at nine here today.
    once: Id,
    /// The stand-up: Monday, Wednesday and Friday at nine here, from Monday the 5th.
    series: Id,
    /// An event of the mailbox's own calendar, which no server keeps.
    local: Id,
}

fn rig() -> Rig {
    let mut s = Session::at(Mailbox::with_local_account("Ann", "ann@example.org"), now(), OFFSET);
    let local =
        s.run("calendar.new", &json!({"title": "Walk", "start": "2026-10-14T09:00", "end": "2026-10-14T10:00"})).unwrap()["id"].as_u64().unwrap();
    let added = s.run("account.add", &json!({"email": "ada@example.org", "kind": "microsoft"})).unwrap();
    let account = added["id"].as_u64().unwrap();
    let event = |id: &str, title: &str, start: Timestamp| RemoteEvent {
        id: id.into(),
        change_key: format!("ck-{id}"),
        title: title.into(),
        start,
        end: start + 1_800,
        reminder_minutes: Some(15),
        ..Default::default()
    };
    let rule = Recurrence { by_day: vec![Weekday::Mon, Weekday::Wed, Weekday::Fri], ..Recurrence::every(Freq::Weekly) };
    let standup = RemoteEvent {
        kind: RemoteEventKind::SeriesMaster,
        recurrence: Some(rule),
        series_day: Date::new(2026, 10, 5),
        ..event("AAMkSeries-1=", "Stand-up", at(10, 5, 13, 0))
    };
    // Its occurrences in October, each just as the series has it.
    let instances = [5, 7, 9, 12, 14, 16, 19, 21, 23, 26, 28, 30].map(|day| RemoteEvent {
        kind: RemoteEventKind::Occurrence,
        series: "AAMkSeries-1=".into(),
        original: Some(at(10, day, 13, 0)),
        ..event(&format!("AAMkSeries-1-{day}="), "Stand-up", at(10, day, 13, 0))
    });
    let download = EventsDownload {
        account,
        email: "ada@example.org".into(),
        from: at(10, 1, 0, 0),
        to: at(11, 1, 0, 0),
        complete: true,
        events: [event("AAMkOnce-1=", "Budget review", at(10, 14, 13, 0)), standup].into_iter().chain(instances).collect(),
        ..Default::default()
    };
    apply_events(&mut s, &download).unwrap();
    let called = |s: &Session, id: &str| s.mailbox.events.values().find(|e| e.origin.id == id).map(|e| e.id).unwrap();
    let (once, series) = (called(&s, "AAMkOnce-1="), called(&s, "AAMkSeries-1="));
    // (What made the rig is no step to undo in the tests.)
    s.forget_history();
    Rig { s, account, once, series, local }
}

fn run(s: &mut Session, id: &str, params: Value) -> Value {
    s.run(id, &params).unwrap_or_else(|e| panic!("{id} {params}: {e}"))
}

/// The answer of a server that said `result` to every reminder action of the upload.
fn answer(s: &Session, account: Id, result: EventResult) -> EventsUploaded {
    let upload = event_upload(s, account).unwrap();
    let outcome = |action: &ReminderAction| ReminderOutcome { action: action.clone(), result, error: "said no".into(), ..Default::default() };
    EventsUploaded { account, email: "ada@example.org".into(), reminders: upload.reminders.iter().map(outcome).collect(), ..Default::default() }
}

#[test]
fn a_dismissal_is_noted_and_goes_up_with_the_calendars_changes() {
    let Rig { mut s, account, once, .. } = rig();
    s.dirty = false;
    let said = run(&mut s, "calendar.dismissReminder", json!({"event": once, "occurrence": "2026-10-14T09:00"}));
    assert_eq!(said, json!({"noted": 1, "skipped": 0, "waiting": 1}));
    assert!(s.dirty, "kept in the mailbox file");
    assert!(!s.can_undo(), "not a step of the history: nothing of the event changed");
    let want = ReminderAction { account, remote: "AAMkOnce-1=".into(), at: now(), ..Default::default() };
    assert_eq!(s.mailbox.reminder_actions, std::slice::from_ref(&want));
    // The calendar's next job carries it, though no change to an event waits.
    assert_eq!(events_waiting(&s, account).due, 1);
    let upload = s.calendar_changes(account).expect("something to send");
    assert!(upload.ops.is_empty());
    assert_eq!(upload.reminders, [want]);
    // The server took it: nothing waits any more, and nothing else changed.
    let events = s.mailbox.events.clone();
    let applied = {
        let said = answer(&s, account, EventResult::Done);
        apply_event_outcomes(&mut s, &said)
    }
    .unwrap();
    assert_eq!((applied.reminders.told, applied.reminders.given_up, applied.reminders.failed), (1, 0, 0));
    assert!(applied.messages.is_empty(), "nothing to tell the owner");
    assert!(s.mailbox.reminder_actions.is_empty());
    assert_eq!(s.mailbox.events, events);
    assert!(s.calendar_changes(account).is_none());
}

#[test]
fn an_occurrence_of_a_series_is_named_by_the_series_and_when_the_series_has_it() {
    let Rig { mut s, account, series, .. } = rig();
    let said = run(&mut s, "calendar.snoozeReminder", json!({"event": series, "occurrence": "2026-10-16T09:00", "minutes": 10}));
    assert_eq!(said["noted"], 1);
    let want = ReminderAction {
        account,
        action: ReminderDo::Snooze,
        series: "AAMkSeries-1=".into(),
        occurrence: at(10, 16, 13, 0),
        until: now() + 600,
        at: now(),
        ..Default::default()
    };
    assert_eq!(s.mailbox.reminder_actions, [want]);
    // Which occurrence is said, and it is one the series has.
    for bad in [json!({"event": series, "minutes": 10}), json!({"event": series, "occurrence": "2026-10-15T09:00", "minutes": 10})] {
        assert!(s.run("calendar.snoozeReminder", &bad).is_err(), "{bad}");
    }
    // An event that happens once starts when it starts.
    let once = rig();
    let mut t = once.s;
    assert!(t.run("calendar.dismissReminder", &json!({"event": once.once, "occurrence": "2026-10-14T10:00"})).is_err());
    assert!(t.run("calendar.dismissReminder", &json!({"event": once.once})).is_ok(), "or isn't said at all");
}

#[test]
fn what_no_server_is_told_of_is_refused_alone_and_left_out_of_a_list() {
    let Rig { mut s, once, local, .. } = rig();
    let refused = s.run("calendar.dismissReminder", &json!({"event": local, "occurrence": "2026-10-14T09:00"})).unwrap_err().to_string();
    assert!(refused.contains("kept on this computer only"), "{refused}");
    assert!(s.run("calendar.dismissReminder", &json!({"event": 999_999})).is_err());
    assert!(s.mailbox.reminder_actions.is_empty() && !s.can_undo());
    let list = json!({"reminders": [
        {"event": local, "occurrence": "2026-10-14T09:00"},
        {"event": once, "occurrence": "2026-10-14T09:00"},
        {"event": 999_999},
    ]});
    assert_eq!(run(&mut s, "calendar.dismissReminder", list), json!({"noted": 1, "skipped": 2, "waiting": 1}));
    // Only what the params can mean.
    for bad in [
        json!({"event": once, "reminders": []}),
        json!({"reminders": "all"}),
        json!({"reminders": [{"occurrence": "2026-10-14T09:00"}]}),
        json!({"event": once, "all": true}),
        json!({"reminders": (0..101).map(|_| json!({"event": once})).collect::<Vec<_>>()}),
    ] {
        assert!(s.run("calendar.dismissReminder", &bad).is_err(), "{bad}");
    }
    for minutes in [json!(0), json!(10_081), json!("10"), json!(-5), Value::Null] {
        assert!(s.run("calendar.snoozeReminder", &json!({"event": once, "minutes": minutes})).is_err(), "{minutes}");
    }
}

#[test]
fn a_shared_mailboxs_and_another_kind_of_accounts_reminders_stay_here() {
    let Rig { mut s, account, once, .. } = rig();
    // An account that is no Microsoft one is told nothing.
    s.mailbox.accounts.iter_mut().find(|a| a.id == account).unwrap().oauth = None;
    assert!(!super::told_to_server(&s, once));
    assert!(s.run("calendar.dismissReminder", &json!({"event": once})).is_err());
    // And what waited for it isn't sent.
    s.mailbox.reminder_actions.push(ReminderAction { account, remote: "AAMkOnce-1=".into(), at: now(), ..Default::default() });
    assert!(event_upload(&s, account).unwrap().reminders.is_empty());
    assert_eq!(events_waiting(&s, account).total, 0);
}

#[test]
fn the_last_word_about_a_reminder_counts() {
    let Rig { mut s, account, once, .. } = rig();
    run(&mut s, "calendar.snoozeReminder", json!({"event": once, "minutes": 5}));
    // The snooze is on its way when the owner dismisses the reminder.
    let sent = answer(&s, account, EventResult::Done);
    run(&mut s, "calendar.dismissReminder", json!({"event": once}));
    assert_eq!(s.mailbox.reminder_actions.len(), 1);
    assert_eq!(s.mailbox.reminder_actions[0].action, ReminderDo::Dismiss);
    // The answer to the snooze leaves the dismissal waiting: it goes next.
    let applied = apply_event_outcomes(&mut s, &sent).unwrap();
    assert_eq!(applied.reminders.told, 0);
    assert_eq!(event_upload(&s, account).unwrap().reminders.len(), 1);
    assert_eq!(event_upload(&s, account).unwrap().reminders[0].action, ReminderDo::Dismiss);
}

#[test]
fn a_failure_waits_longer_each_time_and_a_refusal_is_given_up() {
    let Rig { mut s, account, once, series, .. } = rig();
    run(&mut s, "calendar.dismissReminder", json!({"event": once}));
    let applied = {
        let said = answer(&s, account, EventResult::Failed);
        apply_event_outcomes(&mut s, &said)
    }
    .unwrap();
    assert_eq!(applied.reminders.failed, 1);
    let held = s.mailbox.reminder_actions[0].clone();
    assert!(held.failures == 1 && held.retry_at > now() && held.error == "said no", "{held:?}");
    let waiting = events_waiting(&s, account);
    assert_eq!((waiting.total, waiting.due, waiting.next), (1, 0, Some(held.retry_at)));
    assert!(event_upload(&s, account).unwrap().reminders.is_empty(), "held back");
    // Once its time came it goes again; tried too often, it is given up.
    s.clock.now = Some(held.retry_at);
    assert_eq!(event_upload(&s, account).unwrap().reminders.len(), 1);
    s.mailbox.reminder_actions[0].failures = MAX_REMINDER_TRIES - 1;
    let applied = {
        let said = answer(&s, account, EventResult::Failed);
        apply_event_outcomes(&mut s, &said)
    }
    .unwrap();
    assert_eq!((applied.reminders.given_up, applied.reminders.failed), (1, 0));
    assert!(s.mailbox.reminder_actions.is_empty());
    // Refused, denied: given up at once. Gone: nothing to tell.
    for (result, told) in [(EventResult::Refused, 0), (EventResult::Denied, 0), (EventResult::Gone, 1)] {
        run(&mut s, "calendar.dismissReminder", json!({"event": series, "occurrence": "2026-10-16T09:00"}));
        let applied = {
            let said = answer(&s, account, result);
            apply_event_outcomes(&mut s, &said)
        }
        .unwrap();
        assert_eq!(applied.reminders.told, told, "{result:?}");
        assert!(s.mailbox.reminder_actions.is_empty(), "{result:?}");
        assert!(applied.messages.is_empty(), "{result:?}: the reminder stays dismissed here; nothing to say");
    }
}

#[test]
fn a_snooze_whose_time_came_before_it_could_go_is_not_sent() {
    let Rig { mut s, account, once, .. } = rig();
    run(&mut s, "calendar.snoozeReminder", json!({"event": once, "minutes": 1}));
    assert_eq!(events_waiting(&s, account).due, 1);
    s.clock.now = Some(now() + 61);
    assert!(event_upload(&s, account).unwrap().reminders.is_empty());
    assert_eq!(events_waiting(&s, account).total, 0);
    assert!(s.calendar_changes(account).is_none());
    // A dismissal two weeks old has nothing left to say either.
    run(&mut s, "calendar.dismissReminder", json!({"event": once}));
    s.clock.now = Some(now() + 15 * 86_400);
    assert!(event_upload(&s, account).unwrap().reminders.is_empty());
}

#[test]
fn what_waits_is_capped_and_kept_in_the_mailbox_file_and_goes_with_its_account() {
    let Rig { mut s, account, once, .. } = rig();
    let filler = |n: usize| ReminderAction { account, remote: format!("AAMkOther-{n}="), at: now(), ..Default::default() };
    s.mailbox.reminder_actions = (0..MAX_REMINDER_ACTIONS + 20).map(filler).collect();
    run(&mut s, "calendar.dismissReminder", json!({"event": once}));
    assert_eq!(s.mailbox.reminder_actions.len(), MAX_REMINDER_ACTIONS);
    assert_eq!(s.mailbox.reminder_actions.last().unwrap().remote, "AAMkOnce-1=", "the newest is kept, the oldest give way");
    assert_eq!(event_upload(&s, account).unwrap().reminders.len(), 50, "an upload carries so many");
    // Through a file, as it was; an entry that makes no sense in it is passed over.
    let mut file: Value = serde_json::to_value(&s.mailbox).unwrap();
    let list = file["reminderActions"].as_array_mut().unwrap();
    list.push(json!("not an action"));
    list.push(json!({"account": "x"}));
    let back: Mailbox = serde_json::from_value(file).unwrap();
    assert_eq!(back.reminder_actions, s.mailbox.reminder_actions);
    // An account that goes takes what waited for it along.
    s.mailbox.remove_account(account).unwrap();
    assert!(s.mailbox.reminder_actions.is_empty());
}

#[test]
fn a_calendar_servers_event_is_never_named_to_microsoft() {
    // (A Microsoft sign-in's account may read a calendar server's calendars too, #209: their
    // addresses are never named to Graph.)
    let Rig { mut s, account, once, .. } = rig();
    let calendar = s.mailbox.event(once).map(|e| e.calendar).unwrap();
    if let Some(c) = s.mailbox.calendars.iter_mut().find(|c| c.id == calendar) {
        c.origin.id = "https://dav.example.org/cal/home/".into();
    }
    assert!(!told_to_server(&s, once));
    assert!(s.run("calendar.dismissReminder", &json!({"event": once})).is_err());
    let at = s.now();
    s.mailbox.reminder_actions.push(ReminderAction { account, remote: "https://dav.example.org/cal/home/a.ics".into(), at, ..Default::default() });
    assert!(upload(&s, account).is_empty());
}
