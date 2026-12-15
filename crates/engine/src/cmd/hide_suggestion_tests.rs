// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! An address taken off the recipient suggestions, as Outlook's "Remove From Auto-Complete List":
//! not suggested, from mail or from the contacts, until mail is sent to it again; the search box
//! still offers it, Undo puts it back, and a file's list is kept tidy.

use mailcraft_model::{Address, Contact, FolderKind, Labeled, MAX_HIDDEN_SUGGESTIONS, Mailbox, Message};
use mailcraft_time::{Date, DateTime};
use serde_json::json;

use crate::Session;

fn now() -> i64 {
    DateTime::new(Date::new(2026, 10, 14).unwrap(), 16, 0, 0).unwrap().to_timestamp(0)
}

fn session() -> Session {
    Session::at(Mailbox::with_local_account("Avery Quinn", "avery@lumen.example"), now(), 0)
}

/// Mail the owner sent to `email`.
fn sent_to(s: &mut Session, email: &str, date: i64) {
    let account = s.mailbox.accounts[0].id;
    let folder = s.mailbox.folder_of_kind(account, FolderKind::Sent).unwrap();
    let m = Message {
        account,
        folder,
        from: Address::new("Avery Quinn", "avery@lumen.example"),
        to: vec![Address::new("Dext", email)],
        date,
        subject: "x".into(),
        ..Default::default()
    };
    s.mailbox.add_message(m).unwrap();
    s.mailbox_changed();
}

fn emails(s: &Session, q: &str) -> Vec<String> {
    super::compose::suggest(s, q, 20).into_iter().map(|x| x.email).collect()
}

/// A typo sent once, beside the right address: the typo goes, the right one stays, and the search
/// box still offers the typo after `from:`/`to:`, so its mail can be found and deleted.
#[test]
fn a_hidden_address_is_not_suggested_but_is_still_searched_for() {
    let mut s = session();
    sent_to(&mut s, "dext@inspiretel.example", now() - 3_600);
    sent_to(&mut s, "inspiretel@dext.example", now() - 7_200);
    assert_eq!(emails(&s, "dext"), ["dext@inspiretel.example", "inspiretel@dext.example"]);
    let out = s.run("compose.hideSuggestion", &json!({"email": " Dext@Inspiretel.example "})).unwrap();
    assert_eq!(out["hidden"], "dext@inspiretel.example");
    assert_eq!(emails(&s, "dext"), ["inspiretel@dext.example"]);
    let search = super::view::search_suggestions(&s, "to:dext", 7);
    assert!(search.iter().any(|x| x.address.as_deref() == Some("dext@inspiretel.example")), "the search box still offers it");
    let listed = s.run("compose.hiddenSuggestions", &json!({})).unwrap();
    assert_eq!(listed["hidden"], json!([{"email": "dext@inspiretel.example", "at": now()}]));
}

/// A contact taken off is not suggested either, and stays a contact.
#[test]
fn a_hidden_contact_is_not_suggested_and_stays_a_contact() {
    let mut s = session();
    s.mailbox.add_contact(Contact { display_name: "Zed One".into(), emails: vec![Labeled::new("work", "zed@example.org")], ..Default::default() });
    s.mailbox_changed();
    assert_eq!(emails(&s, "zed"), ["zed@example.org"]);
    s.run("compose.hideSuggestion", &json!({"email": "zed@example.org"})).unwrap();
    assert!(emails(&s, "zed").is_empty());
    assert_eq!(s.mailbox.contacts.len(), 1);
}

/// Mail sent to it after it was taken off brings it back, as Outlook adds it to its list again;
/// mail sent before doesn't.
#[test]
fn sending_to_it_again_brings_it_back() {
    let mut s = session();
    sent_to(&mut s, "ada@example.org", now() - 60);
    s.run("compose.hideSuggestion", &json!({"email": "ada@example.org"})).unwrap();
    sent_to(&mut s, "ada@example.org", now() - 30);
    assert!(emails(&s, "ada").is_empty(), "mail from before it was hidden");
    // A minute on, it is written to again.
    s.clock.now = Some(now() + 60);
    sent_to(&mut s, "ada@example.org", now() + 60);
    assert_eq!(emails(&s, "ada"), ["ada@example.org"]);
}

/// Undo puts it back; Suggest Again does too, and refuses an address that isn't kept off.
#[test]
fn undo_and_suggest_again_put_it_back() {
    let mut s = session();
    sent_to(&mut s, "ada@example.org", now() - 60);
    s.run("compose.hideSuggestion", &json!({"email": "ada@example.org"})).unwrap();
    s.run("edit.undo", &json!({})).unwrap();
    assert_eq!(emails(&s, "ada"), ["ada@example.org"]);
    assert!(s.mailbox.hidden_suggestions.is_empty());

    s.run("compose.hideSuggestion", &json!({"email": "ada@example.org"})).unwrap();
    assert_eq!(s.run("compose.showSuggestion", &json!({"email": "ADA@example.org"})).unwrap()["shown"], "ada@example.org");
    assert_eq!(emails(&s, "ada"), ["ada@example.org"]);
    assert!(s.run("compose.showSuggestion", &json!({"email": "ada@example.org"})).is_err());
    assert!(s.run("compose.hideSuggestion", &json!({"email": "not an address"})).is_err());
    assert!(s.mailbox.hidden_suggestions.is_empty());
}

/// Taken off twice, it is kept once, with the later time; past the most kept, the oldest goes.
#[test]
fn the_list_keeps_each_address_once_and_no_more_than_the_most() {
    let mut mb = Mailbox::default();
    mb.hide_suggestion("Ada@example.org", 1);
    mb.hide_suggestion("ada@example.org", 2);
    assert_eq!(mb.hidden_suggestions.len(), 1);
    assert_eq!(mb.suggestion_hidden_at("ada@example.org"), Some(2));
    for n in 0..MAX_HIDDEN_SUGGESTIONS {
        mb.hide_suggestion(&format!("p{n}@example.org"), 3);
    }
    assert_eq!(mb.hidden_suggestions.len(), MAX_HIDDEN_SUGGESTIONS);
    assert_eq!(mb.suggestion_hidden_at("ada@example.org"), None, "the oldest went");
}

/// A file's list, written by hand or by another build, is read as `hide_suggestion` keeps it:
/// lower case, each once (the latest), none empty, no more than the most.
#[test]
fn a_files_list_is_tidied_as_it_is_read() {
    let mut mb = Mailbox::with_local_account("Avery Quinn", "avery@lumen.example");
    let mut hidden: Vec<serde_json::Value> =
        vec![json!({"email": "Ada@Example.org", "at": 1}), json!({"email": " ", "at": 2}), json!({"email": "ada@example.org", "at": 3})];
    hidden.extend((0..MAX_HIDDEN_SUGGESTIONS).map(|n| json!({"email": format!("p{n}@example.org"), "at": 4})));
    let mut file = serde_json::to_value(&mb).unwrap();
    file["hiddenSuggestions"] = json!(hidden);
    mb = serde_json::from_value(file).unwrap();
    mb.repair();
    assert_eq!(mb.hidden_suggestions.len(), MAX_HIDDEN_SUGGESTIONS);
    assert_eq!(mb.suggestion_hidden_at("ada@example.org"), None, "the oldest went");
    assert_eq!(mb.hidden_suggestions.last().map(|h| h.email.as_str()), Some(format!("p{}@example.org", MAX_HIDDEN_SUGGESTIONS - 1).as_str()));
    let mut small = Mailbox::with_local_account("Avery Quinn", "avery@lumen.example");
    let mut file = serde_json::to_value(&small).unwrap();
    file["hiddenSuggestions"] = json!([{"email": "Ada@Example.org", "at": 1}, {"email": "", "at": 2}, {"email": "ada@example.org", "at": 3}, "junk"]);
    small = serde_json::from_value(file).unwrap();
    small.repair();
    assert_eq!(small.hidden_suggestions, vec![mailcraft_model::HiddenSuggestion { email: "ada@example.org".into(), at: 3, shown: false }]);
}

/// A whole domain goes at once, from mail and from the contacts, and no other domain with it; mail
/// sent to somebody there later brings that one back alone.
#[test]
fn a_whole_domain_is_hidden_at_once() {
    let mut s = session();
    sent_to(&mut s, "dext@old.example", now() - 60);
    sent_to(&mut s, "dext@sub.old.example", now() - 60);
    sent_to(&mut s, "dext@notold.example", now() - 60);
    s.mailbox.add_contact(Contact { display_name: "Dext Two".into(), emails: vec![Labeled::new("work", "two@old.example")], ..Default::default() });
    s.mailbox_changed();
    assert_eq!(emails(&s, "dext").len(), 4);
    assert_eq!(s.run("compose.hideSuggestion", &json!({"email": " @Old.example "})).unwrap()["hidden"], "@old.example");
    let mut left = emails(&s, "dext");
    left.sort();
    assert_eq!(left, ["dext@notold.example", "dext@sub.old.example"]);
    s.clock.now = Some(now() + 60);
    sent_to(&mut s, "dext@old.example", now() + 60);
    assert!(emails(&s, "dext").contains(&"dext@old.example".to_string()), "written to again");
    assert!(!emails(&s, "dext").contains(&"two@old.example".to_string()), "the others stay off");
    for bad in ["@", "@@old.example", "old.example"] {
        assert!(s.run("compose.hideSuggestion", &json!({"email": bad})).is_err(), "{bad}");
    }
}

/// Somebody can be kept on although their domain is off; that outlives a save, and goes with the
/// domain's entry.
#[test]
fn one_person_of_a_hidden_domain_is_kept_on() {
    let mut s = session();
    sent_to(&mut s, "dext@old.example", now() - 60);
    sent_to(&mut s, "pat.dext@old.example", now() - 60);
    s.run("compose.hideSuggestion", &json!({"email": "@old.example"})).unwrap();
    assert!(emails(&s, "dext").is_empty());
    s.run("compose.showSuggestion", &json!({"email": "Dext@old.example"})).unwrap();
    assert_eq!(emails(&s, "dext"), ["dext@old.example"]);
    let listed = s.run("compose.hiddenSuggestions", &json!({})).unwrap();
    assert_eq!(listed, json!({"hidden": [{"email": "@old.example", "at": now()}], "shown": ["dext@old.example"]}));

    let mut again: Mailbox = serde_json::from_value(serde_json::to_value(&s.mailbox).unwrap()).unwrap();
    again.repair();
    assert_eq!(again.hidden_suggestions, s.mailbox.hidden_suggestions);

    // Taken off by itself, it goes like any other.
    s.run("compose.hideSuggestion", &json!({"email": "dext@old.example"})).unwrap();
    assert!(emails(&s, "dext").is_empty());
    s.run("compose.showSuggestion", &json!({"email": "dext@old.example"})).unwrap();
    s.run("compose.showSuggestion", &json!({"email": "@old.example"})).unwrap();
    assert!(s.mailbox.hidden_suggestions.is_empty());
    assert_eq!(emails(&s, "dext").len(), 2);
}
