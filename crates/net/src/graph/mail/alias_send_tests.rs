// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A Microsoft account's message from one of its mailbox's aliases (#2576), against the strict
//! stand-in. Graph is told the alias in the message's `from`, which only a draft has: a saved
//! draft is changed to say it, and a message never saved as one is made a draft from its MIME,
//! given it, and sent. A Digitally signed one still goes as its own bytes. Nothing here leaves
//! this machine; every name and message is invented.

use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use mailcraft_model::digital_signature::SignatureFormat;
use mailcraft_model::signing::SigningKey;
use mailcraft_model::sync::{DraftUp, GraphMailRequest, GraphMailResult, SendOutcome, SendUp};
use mailcraft_model::{Address, Body, Message};

use super::whole_run;
use crate::graph::pace::{Gate, Retry};
use crate::graph::standin::{StandIn, TOKEN};

const QUICK: Retry = Retry { tries: 4, first_wait: Duration::from_millis(5), longest_wait: Duration::from_secs(60) };
const OWN: &str = "owner@example.org";
const ALIAS: &str = "sales@example.org";

fn run(server: &StandIn, request: GraphMailRequest) -> GraphMailResult {
    let request = GraphMailRequest { account: 3, email: OWN.into(), ..request };
    let pieces = whole_run(&server.url(), TOKEN, &request, Arc::new(Gate::new()), QUICK, &AtomicBool::new(false));
    pieces.into_iter().fold(GraphMailResult::default(), |mut all, piece| {
        all.absorb(piece);
        all
    })
}

fn alias() -> Address {
    Address::new("Owner at Sales", ALIAS)
}

fn going(from: Address) -> Message {
    Message {
        from,
        to: vec![Address::new("Kit", "kit@example.net")],
        subject: "Quote".into(),
        body: Body { text: "Hello Kit.".into(), html: None },
        message_id: "quote.1@example.org".into(),
        date: 1_790_000_000,
        ..Default::default()
    }
}

fn send(m: Message, from: Option<Address>) -> GraphMailRequest {
    GraphMailRequest { sends: vec![SendUp { message: 9, mime: Some(Box::new(m)), from, ..Default::default() }], ..Default::default() }
}

fn drafts_left(server: &StandIn) -> usize {
    let state = server.state();
    let drafts = state.well_known("drafts");
    state.mailbox.messages.values().filter(|m| m.folder == drafts && m.draft).count()
}

#[test]
fn a_message_from_an_alias_is_made_a_draft_from_that_alias_and_sent() {
    let server = StandIn::start().unwrap();
    let all = run(&server, send(going(alias()), Some(alias())));
    assert!(matches!(all.sent.as_slice(), [d] if d.outcome == SendOutcome::Sent), "{:?} {:?}", all.sent, all.errors);
    let state = server.state();
    assert_eq!(state.sent.len(), 1, "sent once");
    assert_eq!(state.sent[0].how, "send", "as a draft, which can say who it is from");
    assert_eq!(state.sent[0].from, ALIAS);
    let sent_items = state.well_known("sentitems");
    let copy = state.mailbox.messages.values().find(|m| m.folder == sent_items).expect("filed in Sent Items");
    assert_eq!(copy.from, ALIAS, "the copy filed says the alias too");
    assert!(!copy.delivery_receipt, "nobody asked for a receipt");
    drop(state);
    assert_eq!(drafts_left(&server), 0);
}

#[test]
fn a_message_from_the_mailboxs_own_address_still_goes_with_send_mail() {
    let server = StandIn::start().unwrap();
    let all = run(&server, send(going(Address::new("Owner", OWN)), None));
    assert!(matches!(all.sent.as_slice(), [d] if d.outcome == SendOutcome::Sent), "{:?} {:?}", all.sent, all.errors);
    let state = server.state();
    assert_eq!(state.sent.iter().map(|s| (s.how.as_str(), s.from.as_str())).collect::<Vec<_>>(), [("sendMail", OWN)]);
}

#[test]
fn a_message_from_an_alias_that_asks_for_a_delivery_receipt_has_both() {
    let server = StandIn::start().unwrap();
    let all = run(&server, send(Message { delivery_receipt: true, ..going(alias()) }, Some(alias())));
    assert!(matches!(all.sent.as_slice(), [d] if d.outcome == SendOutcome::Sent), "{:?} {:?}", all.sent, all.errors);
    let state = server.state();
    assert_eq!(state.sent.len(), 1);
    assert_eq!(state.sent[0].from, ALIAS);
    let sent_items = state.well_known("sentitems");
    let copy = state.mailbox.messages.values().find(|m| m.folder == sent_items).expect("filed");
    assert!(copy.delivery_receipt);
    assert_eq!(copy.from, ALIAS);
}

#[test]
fn an_alias_the_server_wont_set_holds_the_message_and_leaves_no_draft() {
    let server = StandIn::start().unwrap();
    server.state().fail_next.push(("PATCH".into(), 400, "ErrorInvalidRequest".into()));
    let all = run(&server, send(going(alias()), Some(alias())));
    assert!(
        matches!(all.sent.as_slice(), [d] if matches!(d.outcome, SendOutcome::Held { lost: false, .. })),
        "held, and known not to have gone: {:?} {:?}",
        all.sent,
        all.errors
    );
    assert!(server.state().sent.is_empty(), "never sent from the mailbox's own address instead");
    assert_eq!(drafts_left(&server), 0, "the draft that never got its `from` is taken away");
}

#[test]
fn an_alias_microsoft_wont_send_as_is_held_with_why() {
    let server = StandIn::start().unwrap();
    server.state().fail_next.push(("POST /v1.0/me/messages/*/send".into(), 403, "ErrorSendAsDenied".into()));
    let all = run(&server, send(going(alias()), Some(alias())));
    assert!(
        matches!(all.sent.as_slice(), [d] if matches!(d.outcome, SendOutcome::Held { lost: false, ref why } if why.contains("may not send as that address"))),
        "{:?} {:?}",
        all.sent,
        all.errors
    );
    assert!(server.state().sent.is_empty());
}

#[test]
fn a_saved_draft_from_an_alias_is_changed_to_say_so_and_sent() {
    let server = StandIn::start().unwrap();
    // The draft goes up first, as one saved from the alias, and is then sent.
    let made = run(
        &server,
        GraphMailRequest {
            drafts: vec![DraftUp {
                message: 9,
                marker: "mailcraft-draft-9-1".into(),
                saves: 1,
                subject: Some("Quote".into()),
                from: Some(alias()),
                to: Some(vec![Address::new("Kit", "kit@example.net")]),
                ..Default::default()
            }],
            ..Default::default()
        },
    );
    let draft = made.drafts.first().cloned().unwrap_or_else(|| panic!("made: {:?}", made.errors));
    assert_eq!(server.state().mailbox.messages.get(&draft.id).map(|m| m.from.clone()).as_deref(), Some(ALIAS), "the draft says the alias");
    // (Sent, it goes up whole, as the engine sends it: `draft_up_whole`.)
    let up = DraftUp {
        message: 9,
        id: draft.id.clone(),
        marker: "mailcraft-draft-9-1".into(),
        change_key: draft.change_key.clone(),
        saves: 1,
        subject: Some("Quote".into()),
        from: Some(alias()),
        to: Some(vec![Address::new("Kit", "kit@example.net")]),
        ..Default::default()
    };
    let all = run(&server, GraphMailRequest { sends: vec![SendUp { message: 9, draft: Some(up), ..Default::default() }], ..Default::default() });
    assert!(matches!(all.sent.as_slice(), [d] if d.outcome == SendOutcome::Sent), "{:?} {:?}", all.sent, all.errors);
    let state = server.state();
    assert_eq!(state.sent.iter().map(|s| (s.how.as_str(), s.from.as_str())).collect::<Vec<_>>(), [("send", ALIAS)]);
}

#[test]
fn a_signed_message_from_an_alias_still_goes_as_its_own_bytes() {
    let server = StandIn::start().unwrap();
    let key = SigningKey::new(SignatureFormat::Smime, &"AB".repeat(32), "Owner").unwrap_or_else(|| panic!("a key"));
    let m = Message { sign_with: Some(key), ..going(alias()) };
    let entity = mailcraft_mime_model::signable(&m);
    let body = mailcraft_mime::multipart_signed(&entity, mailcraft_mime::SignatureKind::Smime, "sha-256", &[0x30, 0x03, 0x02, 0x01, 0x01])
        .unwrap_or_else(|e| panic!("{e}"));
    let m = Message { original: mailcraft_model::Original::new(body), ..m };
    let all = run(&server, send(m, Some(alias())));
    assert!(matches!(all.sent.as_slice(), [d] if d.outcome == SendOutcome::Sent), "{:?} {:?}", all.sent, all.errors);
    let state = server.state();
    let sent = state.sent.first().cloned().unwrap_or_default();
    assert_eq!(sent.how, "sendMail", "a signed message is never made again on the server");
    let parts = mailcraft_mime::signed_parts(&sent.mime).unwrap_or_else(|| panic!("sent signed"));
    assert_eq!(parts.content, entity, "what was signed went byte for byte");
    let head = String::from_utf8_lossy(&sent.mime);
    assert!(head.lines().any(|l| l.starts_with("From:") && l.contains(ALIAS)), "the alias is in its From line: {head}");
}

/// CodeRabbit on #3046: a draft an interrupted try left (the answer to making it lost) is taken
/// away before another is made. When Drafts can't be looked through for it, no other is made: the
/// next try takes the leftover away and the message goes once, with no copy left behind.
#[test]
fn no_second_draft_is_made_while_a_leftover_cant_be_looked_for() {
    let server = StandIn::start().unwrap();
    server.state().lose_next.push("POST /v1.0/me/messages".into());
    let all = run(&server, send(going(alias()), Some(alias())));
    assert!(matches!(all.sent.as_slice(), [done] if matches!(done.outcome, SendOutcome::Held { lost: false, .. })), "{:?}", all.sent);
    assert_eq!(drafts_left(&server), 1, "made, and the answer never came back");
    // The look for it fails (a 500 isn't tried again): nothing is made or sent.
    server.state().fail_next.push(("GET /v1.0/me/mailFolders/drafts/messages".into(), 500, "InternalServerError".into()));
    let all = run(&server, send(going(alias()), Some(alias())));
    assert!(server.state().sent.is_empty(), "{:?} {:?}", all.sent, all.errors);
    assert!(all.sent.iter().all(|d| d.outcome != SendOutcome::Sent), "{:?}", all.sent);
    assert_eq!(drafts_left(&server), 1, "no second draft beside the leftover");
    // The next try: the leftover goes, then the message, once.
    let all = run(&server, send(going(alias()), Some(alias())));
    assert!(matches!(all.sent.as_slice(), [done] if done.outcome == SendOutcome::Sent), "{:?} {:?}", all.sent, all.errors);
    assert_eq!(drafts_left(&server), 0);
    assert_eq!(server.state().sent.len(), 1);
}

/// benandez on #3046: a refused stamp names, in the log, all that was asked for.
#[test]
fn a_refused_stamp_names_all_that_was_refused() {
    let alias = Address::new("Ada at Sales", "sales@contoso.example");
    let refused = |receipt, from| super::send::Stamp { receipt, from }.refused();
    assert_eq!(refused(true, Some(&alias)), "a delivery receipt and the address a message is from could not be set");
    assert_eq!(refused(true, None), "a delivery receipt could not be set");
    assert_eq!(refused(false, Some(&alias)), "the address a message is from could not be set");
}
