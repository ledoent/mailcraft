// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A cancellation in the mail calls a meeting off only when it comes from the meeting's organizer
//! (a local calendar) or from the account that keeps it (a server): what a message says of the
//! organizer is the sender's word.

use mailcraft_model::remote::{EventChangeKind, EventsDownload, RemoteEvent};
use mailcraft_model::{Address, Attachment, Attendee, FolderKind, Id, Message, Response};
use mailcraft_time::{Date, DateTime, Timestamp};
use serde_json::{Value, json};

use crate::{CmdError, Session, cmd::remote};

fn clock(day: u8, hour: u8) -> DateTime {
    DateTime::new(Date::new(2026, 10, day).unwrap(), hour, 0, 0).unwrap()
}

fn now() -> Timestamp {
    clock(14, 16).to_timestamp(0)
}

fn account(s: &mut Session, email: &str) -> Id {
    let added = s.run("account.add", &json!({"email": email, "name": "Ada", "incoming": {"host": "imap.example.org"}})).unwrap();
    added["id"].as_u64().unwrap()
}

fn session() -> (Session, Id) {
    let mut s = Session::at(crate::sample::mailbox(now(), 0), now(), 0);
    let id = account(&mut s, "ada@example.org");
    (s, id)
}

fn run(s: &mut Session, id: &str, params: Value) -> Value {
    s.run(id, &params).unwrap_or_else(|e| panic!("{id} {params}: {e}"))
}

/// A message with a calendar part for the meeting `uid`, organized by `organizer`, sent from `from`.
fn mail(s: &mut Session, account: Id, from: &str, method: &str, uid: &str, organizer: &str) -> Id {
    let ics = format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nMETHOD:{method}\r\nBEGIN:VEVENT\r\nUID:{uid}\r\nSUMMARY:Design review\r\n\
         DTSTART:20261015T140000Z\r\nDTEND:20261015T150000Z\r\nORGANIZER;CN=Org:mailto:{organizer}\r\n\
         ATTENDEE;CN=Ada:mailto:ada@example.org\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
    );
    let inbox = s.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
    let message = Message {
        folder: inbox,
        message_id: format!("{method}-{uid}-{from}-{organizer}@example.org"),
        from: Address::new("Sender", from),
        to: vec![Address::new("Ada", "ada@example.org")],
        subject: "Design review".into(),
        attachments: vec![Attachment::new("invite.ics", "text/calendar", ics.into_bytes())],
        ..Default::default()
    };
    s.mailbox.add_message(message).unwrap()
}

fn removable(s: &mut Session, message: Id) -> bool {
    run(s, "calendar.invitation", json!({"message": message}))["removable"].as_bool().unwrap()
}

fn refused(s: &mut Session, message: Id) -> String {
    match s.run("calendar.removeCancelled", &json!({"message": message})) {
        Err(e @ (CmdError::Failed(_) | CmdError::Said(_))) => e.to_string(),
        other => panic!("expected a refusal, got {other:?}"),
    }
}

#[test]
fn only_the_organizer_calls_off_a_meeting_on_a_local_calendar() {
    let (mut s, a) = session();
    let request = mail(&mut s, a, "bo@example.org", "REQUEST", "uid-bo", "bo@example.org");
    let event = run(&mut s, "calendar.respond", json!({"message": request, "response": "accept"}))["event"].as_u64().unwrap();
    // A cancellation that names another organizer.
    let other = mail(&mut s, a, "mallory@example.org", "CANCEL", "uid-bo", "mallory@example.org");
    assert!(!removable(&mut s, other));
    assert!(refused(&mut s, other).contains("organizer"));
    // One that names the real organizer but is sent from another address.
    let spoofed = mail(&mut s, a, "mallory@example.org", "CANCEL", "uid-bo", "bo@example.org");
    assert!(!removable(&mut s, spoofed));
    assert!(refused(&mut s, spoofed).contains("organizer"));
    assert!(s.mailbox.event(event).is_some());
    // The organizer's own (any case) calls it off.
    let real = mail(&mut s, a, "BO@example.org", "CANCEL", "uid-bo", "bo@example.org");
    assert!(removable(&mut s, real));
    assert_eq!(run(&mut s, "calendar.removeCancelled", json!({"message": real}))["removed"].as_u64(), Some(event));
    assert!(s.mailbox.event(event).is_none());
}

fn serve(s: &mut Session, account: Id, email: &str, events: Vec<RemoteEvent>) {
    let download = EventsDownload {
        account,
        email: email.into(),
        from: clock(1, 0).to_timestamp(0),
        to: clock(31, 0).to_timestamp(0),
        complete: true,
        events,
        ..Default::default()
    };
    remote::apply_events(s, &download).unwrap();
}

#[test]
fn a_cancellation_in_one_account_leaves_a_meeting_another_account_keeps() {
    let (mut s, a) = session();
    let b = account(&mut s, "ada@example.net");
    let start = clock(15, 14).to_timestamp(0);
    let theirs = RemoteEvent {
        id: "g-1".into(),
        change_key: "ck-1".into(),
        uid: "uid-1".into(),
        title: "Design review".into(),
        start,
        end: start + 3_600,
        organizer: Some(Address::new("Bo", "bo@example.org")),
        attendees: vec![Attendee { address: Address::new("Ada", "ada@example.org"), ..Default::default() }],
        is_organizer: Some(false),
        ..Default::default()
    };
    serve(&mut s, a, "ada@example.org", vec![theirs]);
    assert_eq!(s.mailbox.events.values().filter(|e| e.uid == "uid-1").count(), 1);
    // The cancellation arrived in the other account: shown, not offered.
    let stray = mail(&mut s, b, "bo@example.org", "CANCEL", "uid-1", "bo@example.org");
    assert!(!removable(&mut s, stray));
    assert!(refused(&mut s, stray).contains("organizer"));
    assert_eq!(s.mailbox.events.values().filter(|e| e.uid == "uid-1").count(), 1);
    // In the account that keeps it, it is.
    let own = mail(&mut s, a, "bo@example.org", "CANCEL", "uid-1", "bo@example.org");
    assert!(removable(&mut s, own));
}

/// A meeting Bo organizes that Ada attends.
fn guest_meeting() -> RemoteEvent {
    let start = clock(15, 14).to_timestamp(0);
    RemoteEvent {
        id: "g-1".into(),
        change_key: "ck-1".into(),
        uid: "uid-1".into(),
        title: "Design review".into(),
        start,
        end: start + 3_600,
        organizer: Some(Address::new("Bo", "bo@example.org")),
        attendees: vec![Attendee { address: Address::new("Ada", "ada@example.org"), ..Default::default() }],
        is_organizer: Some(false),
        ..Default::default()
    }
}

fn served_guest_meeting(s: &mut Session, a: Id) -> Id {
    let theirs = guest_meeting();
    serve(s, a, "ada@example.org", vec![theirs]);
    s.mailbox.events.values().find(|e| e.uid == "uid-1").map(|e| e.id).unwrap()
}

// #2807: Exchange's GlobalObjectId for "uid-1", including the trailing NUL seen in Graph.
const EXCHANGE_UID: &str =
    concat!("040000008200E00074C5B7101A82E008", "0000000000000000000000000000000000000000", "12000000", "7643616C2D55696401000000", "7569642D3100");

#[test]
fn an_invitation_finds_the_meeting_exchange_already_keeps_and_answers_it_once() {
    let (mut s, a) = session();
    let request = mail(&mut s, a, "bo@example.org", "REQUEST", "uid-1", "bo@example.org");
    let meeting = RemoteEvent { uid: EXCHANGE_UID.into(), response: Response::Accepted, ..guest_meeting() };
    let other = RemoteEvent { id: "g-2".into(), uid: "different".into(), ..guest_meeting() };
    serve(&mut s, a, "ada@example.org", vec![other.clone()]);
    // An overlap with the same organizer and title is no reason to make another meeting.
    assert_eq!(run(&mut s, "calendar.invitation", json!({"message": request}))["blocked"], "calendar");
    assert!(s.run("calendar.respond", &json!({"message": request, "response": "accept"})).is_err());

    serve(&mut s, a, "ada@example.org", vec![meeting, other]);
    let event = s.mailbox.events.values().find(|e| e.uid == EXCHANGE_UID).unwrap().id;
    let info = run(&mut s, "calendar.invitation", json!({"message": request}));
    assert_eq!(info["event"], event);
    assert_eq!(info["answerable"], true);
    assert_eq!(info["answered"]["response"], "accepted");
    let conflicts = info["conflicts"].as_array().unwrap();
    assert_eq!(conflicts.len(), 1);
    assert_ne!(conflicts[0]["id"], event);
    assert!(info["day"].as_array().unwrap().iter().any(|o| o["id"] == event && o["self"] == true));

    let count = s.mailbox.events.len();
    let answer = run(&mut s, "calendar.respond", json!({"message": request, "response": "tentative"}));
    assert_eq!(answer["event"], event);
    assert_eq!(s.mailbox.events.len(), count);
    assert_eq!(s.mailbox.event(event).unwrap().uid, EXCHANGE_UID);
    let ops = remote::event_upload(&s, a).unwrap().ops;
    assert_eq!(ops.len(), 1);
    assert_eq!((ops[0].kind, ops[0].remote.as_str(), ops[0].response), (EventChangeKind::Respond, "g-1", Response::Tentative));
}

#[test]
fn an_exchange_uid_requires_the_whole_id_and_the_receiving_account() {
    let (mut s, a) = session();
    let other = account(&mut s, "ada@example.net");
    let request = mail(&mut s, a, "bo@example.org", "REQUEST", "uid-1", "bo@example.org");
    let meeting = |uid: String| RemoteEvent { uid, ..guest_meeting() };
    serve(&mut s, other, "ada@example.net", vec![meeting(EXCHANGE_UID.into())]);
    assert!(run(&mut s, "calendar.invitation", json!({"message": request}))["event"].is_null());
    for bad in [
        EXCHANGE_UID.replace("E00800000000", "E00807EA0A0F"), // a dated exception
        EXCHANGE_UID.replace("12000000", "13000000"),         // wrong data size
        EXCHANGE_UID.replace("7643", "7644"),                 // wrong tag
        EXCHANGE_UID.replace("2D31", "2D32"),                 // different UID
        EXCHANGE_UID.replace("2D31", "2D3X"),
        format!("{EXCHANGE_UID}0"),
    ] {
        serve(&mut s, a, "ada@example.org", vec![meeting(bad)]);
        assert_eq!(run(&mut s, "calendar.invitation", json!({"message": request}))["blocked"], "calendar");
    }
    // The specification gives the UTF-8 bytes alone, without a terminator.
    let plain = EXCHANGE_UID.strip_suffix("00").unwrap().replace("12000000", "11000000").to_ascii_lowercase();
    serve(&mut s, a, "ada@example.org", vec![meeting(plain)]);
    assert_eq!(run(&mut s, "calendar.invitation", json!({"message": request}))["answerable"], true);
    let spoofed = mail(&mut s, a, "mallory@example.org", "REQUEST", "uid-1", "bo@example.org");
    assert_eq!(run(&mut s, "calendar.invitation", json!({"message": spoofed}))["blocked"], "mismatch");
    assert!(s.run("calendar.respond", &json!({"message": spoofed, "response": "decline"})).is_err());
    assert!(s.mailbox.event_changes.is_empty());
}

/// AU3-13: a meeting a server keeps is held to the same organizer checks as a local one. A
/// stranger's cancellation or invitation with its `UID`, naming herself or the real organizer,
/// is shown and changes nothing; the organizer's own still does.
#[test]
fn a_stranger_neither_calls_off_nor_answers_a_meeting_a_server_keeps() {
    for organizer in ["mallory@example.org", "bo@example.org"] {
        let (mut s, a) = session();
        let event = served_guest_meeting(&mut s, a);
        let cancel = mail(&mut s, a, "mallory@example.org", "CANCEL", "uid-1", organizer);
        assert!(!removable(&mut s, cancel), "{organizer}");
        assert!(refused(&mut s, cancel).contains("organizer"));
        assert!(s.mailbox.event(event).is_some() && s.mailbox.event_changes.is_empty());

        let request = mail(&mut s, a, "mallory@example.org", "REQUEST", "uid-1", organizer);
        let info = run(&mut s, "calendar.invitation", json!({"message": request}));
        assert_eq!(info["blocked"], "mismatch", "{organizer}: {info}");
        let answer = s.run("calendar.respond", &json!({"message": request, "response": "decline", "send": true}));
        assert!(matches!(answer, Err(CmdError::Failed(_) | CmdError::Said(_))), "{organizer}: {answer:?}");
        assert!(s.mailbox.event(event).is_some() && s.mailbox.event_changes.is_empty(), "{organizer}");
    }
    // The organizer's own word does what it says.
    let (mut s, a) = session();
    let event = served_guest_meeting(&mut s, a);
    let request = mail(&mut s, a, "bo@example.org", "REQUEST", "uid-1", "bo@example.org");
    assert!(run(&mut s, "calendar.invitation", json!({"message": request}))["blocked"].is_null());
    let cancel = mail(&mut s, a, "bo@example.org", "CANCEL", "uid-1", "bo@example.org");
    assert!(removable(&mut s, cancel));
    assert_eq!(run(&mut s, "calendar.removeCancelled", json!({"message": cancel}))["removed"].as_u64(), Some(event));
}

/// #755: a session without the window's settings (`mailcraft-cli run`, headless `mcp`) keeps an
/// answered request where it is; a saved choice, on or off, is read back as it was, and
/// preferences saved without the option leave it off. (A new install's window turns it on:
/// `ui-egui`'s `reading/tests/invitation.rs`.)
#[test]
fn a_session_without_the_windows_settings_keeps_an_answered_request_and_a_saved_choice_is_kept() {
    let (mut s, account) = session();
    assert!(!s.prefs.delete_answered_requests && !crate::Prefs::default().delete_answered_requests);
    let inbox = s.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
    let request = mail(&mut s, account, "bo@example.org", "REQUEST", "uid-1", "bo@example.org");
    let answer = run(&mut s, "calendar.respond", json!({"message": request, "response": "accept"}));
    assert_eq!((answer["deleted"].as_bool(), s.mailbox.message(request).map(|m| m.folder)), (Some(false), Some(inbox)));

    let saved = |on: bool| serde_json::to_value(crate::Prefs { delete_answered_requests: on, ..Default::default() }).unwrap();
    assert!(!serde_json::from_value::<crate::Prefs>(saved(false)).unwrap().delete_answered_requests);
    assert!(serde_json::from_value::<crate::Prefs>(saved(true)).unwrap().delete_answered_requests);
    assert!(!serde_json::from_value::<crate::Prefs>(json!({"weekNumbers": true})).unwrap().delete_answered_requests);

    // An owner who turned it on: the answered request leaves the Inbox for Deleted Items.
    let (mut s, account) = session();
    s.prefs = serde_json::from_value(saved(true)).unwrap();
    let bin = s.mailbox.folder_of_kind(account, FolderKind::Deleted).unwrap();
    let request = mail(&mut s, account, "bo@example.org", "REQUEST", "uid-1", "bo@example.org");
    let answer = run(&mut s, "calendar.respond", json!({"message": request, "response": "accept"}));
    assert_eq!((answer["deleted"].as_bool(), s.mailbox.message(request).map(|m| m.folder)), (Some(true), Some(bin)));
}

/// #755: only the Inbox is cleared, as the option says and as Outlook does: a request in another
/// folder (one a rule filed it in, or a folder under the Inbox) stays where it is, answered.
#[test]
fn an_answered_request_outside_the_inbox_stays_where_it_is() {
    let (mut s, account) = session();
    s.prefs.delete_answered_requests = true;
    let inbox = s.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
    let filed = s.mailbox.add_folder(account, None, "Meetings").unwrap();
    let under = s.mailbox.add_folder(account, Some(inbox), "Invitations").unwrap();
    for (n, folder) in [filed, under].into_iter().enumerate() {
        let request = mail(&mut s, account, "bo@example.org", "REQUEST", &format!("uid-{n}"), "bo@example.org");
        s.mailbox.message_mut(request).unwrap().folder = folder;
        s.mailbox_changed();
        let answer = run(&mut s, "calendar.respond", json!({"message": request, "response": "accept"}));
        assert_eq!((answer["deleted"].as_bool(), s.mailbox.message(request).map(|m| m.folder)), (Some(false), Some(folder)));
        assert!(s.mailbox.message(request).unwrap().answered);
    }
    // A cancellation from the organizer outside the Inbox likewise: the meeting goes, the mail stays.
    let cancel = mail(&mut s, account, "bo@example.org", "CANCEL", "uid-0", "bo@example.org");
    s.mailbox.message_mut(cancel).unwrap().folder = filed;
    s.mailbox_changed();
    let removed = run(&mut s, "calendar.removeCancelled", json!({"message": cancel}));
    assert_eq!((removed["deleted"].as_bool(), s.mailbox.message(cancel).map(|m| m.folder)), (Some(false), Some(filed)));
}

#[test]
fn adding_an_invitation_is_local_only_and_rechecks_eligibility() {
    let (mut s, a) = session();
    s.prefs.delete_answered_requests = true;
    serve(&mut s, a, "ada@example.org", vec![]);
    let bo = "bo@example.org";
    for (from, method, organizer) in
        [("other@example.org", "REQUEST", bo), (bo, "CANCEL", bo), (bo, "REPLY", bo), ("ada@example.org", "REQUEST", "ada@example.org")]
    {
        let message = mail(&mut s, a, from, method, "uid-1", organizer);
        assert_eq!(run(&mut s, "calendar.invitation", json!({"message": message}))["canAdd"], false);
        assert!(s.run("calendar.addInvitation", &json!({"message": message})).is_err());
    }
    let request = mail(&mut s, a, bo, "REQUEST", "uid-1", bo);
    let p = json!({"message": request});
    let before = s.mailbox.message(request).unwrap().clone();
    let added = run(&mut s, "calendar.addInvitation", p.clone());
    let id = added["event"].as_u64().unwrap();
    let event = s.mailbox.event(id).unwrap();
    assert!(event.origin.is_local());
    assert_eq!((event.start, event.end), (clock(15, 14), clock(15, 15)));
    assert_eq!(s.mailbox.message(request), Some(&before));
    assert!(s.mailbox.event_changes.is_empty());
    assert!(s.run("calendar.addInvitation", &p).is_err());
    assert_eq!(run(&mut s, "calendar.showInvitation", p.clone())["event"], id);
    // Saving the mailbox and opening it again keeps the match.
    let bytes = serde_json::to_vec(s.mailbox.event(id).unwrap()).unwrap();
    *s.mailbox.event_mut(id).unwrap() = serde_json::from_slice(&bytes).unwrap();
    let server = served_guest_meeting(&mut s, a);
    assert_ne!(server, id);
    assert!(s.mailbox.event(id).is_none());
    assert!(s.run("calendar.addInvitation", &p).is_err());
    assert_eq!(run(&mut s, "calendar.invitation", p)["answerable"], true);
}

#[test]
fn a_calendar_download_preserves_an_edited_local_invitation() {
    let (mut s, a) = session();
    serve(&mut s, a, "ada@example.org", vec![]);
    let request = mail(&mut s, a, "bo@example.org", "REQUEST", "uid-1", "bo@example.org");
    let id = run(&mut s, "calendar.addInvitation", json!({"message": request}))["event"].as_u64().unwrap();
    s.mailbox.event_mut(id).unwrap().description = "Personal notes".into();
    served_guest_meeting(&mut s, a);
    assert_eq!(s.mailbox.event(id).unwrap().description, "Personal notes");
    assert_eq!(run(&mut s, "calendar.invitation", json!({"message": request}))["onServer"], true);
}

fn design_reviews(s: &Session) -> Vec<&mailcraft_model::Event> {
    s.mailbox.events.values().filter(|e| e.title == "Design review").map(|e| e.as_ref()).collect()
}

/// #2807: a meeting Exchange already keeps under its own ID is no reason for a local copy.
#[test]
fn an_invitation_exchange_already_keeps_is_not_added_again() {
    let (mut s, a) = session();
    let request = mail(&mut s, a, "bo@example.org", "REQUEST", "uid-1", "bo@example.org");
    serve(&mut s, a, "ada@example.org", vec![RemoteEvent { uid: EXCHANGE_UID.into(), ..guest_meeting() }]);
    let info = run(&mut s, "calendar.invitation", json!({"message": request}));
    assert_eq!((info["canAdd"].as_bool(), info["answerable"].as_bool()), (Some(false), Some(true)), "{info}");
    assert!(s.run("calendar.addInvitation", &json!({"message": request})).is_err());
    assert_eq!(design_reviews(&s).len(), 1);
}

/// #2807: the local copy gives way when the meeting comes down under Exchange's own ID, and only
/// when that ID holds this invitation's UID.
#[test]
fn a_local_copy_gives_way_to_the_meeting_exchange_brings_under_its_own_id() {
    let (mut s, a) = session();
    serve(&mut s, a, "ada@example.org", vec![]);
    let request = mail(&mut s, a, "bo@example.org", "REQUEST", "uid-1", "bo@example.org");
    let local = run(&mut s, "calendar.addInvitation", json!({"message": request}))["event"].as_u64().unwrap();
    let another = RemoteEvent { uid: EXCHANGE_UID.replace("2D31", "2D32"), ..guest_meeting() }; // "uid-2"
    serve(&mut s, a, "ada@example.org", vec![another]);
    assert!(s.mailbox.event(local).is_some(), "another meeting's ID leaves the copy alone");
    serve(&mut s, a, "ada@example.org", vec![RemoteEvent { uid: EXCHANGE_UID.into(), ..guest_meeting() }]);
    assert!(s.mailbox.event(local).is_none());
    let left = design_reviews(&s);
    assert_eq!((left.len(), left[0].uid.as_str()), (1, EXCHANGE_UID));
    let info = run(&mut s, "calendar.invitation", json!({"message": request}));
    assert_eq!((info["answerable"].as_bool(), info["canAdd"].as_bool()), (Some(true), Some(false)), "{info}");
}
