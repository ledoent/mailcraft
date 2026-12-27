// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A Microsoft account sends from its mailbox's aliases (#2576): they are its other sender
//! addresses (#797), offered as From; a draft from one names it to Graph (`from`) once, and again
//! only when it changes; a message never saved as a draft says it to the send. A shared mailbox and
//! an Exchange server account take none.

use mailcraft_model::sync::{DraftState, ServerDraft, ServerMessage};
use mailcraft_model::{Account, AccountKind, Address, FolderKind, Id, Message};
use serde_json::json;

use crate::Session;

const OWN: &str = "ada@contoso.example";
const ALIAS: &str = "sales@contoso.example";

/// A Microsoft account's own mailbox at `email`, as a draft of it is sent up for (tests of other
/// things that go up with a draft name the message's own From).
pub(crate) fn mailbox_of(email: &str) -> Account {
    Account { email: email.into(), kind: AccountKind::Microsoft, ..Default::default() }
}

/// The account `session` makes, as a draft of it is sent up for: Ada, who sends from `ALIAS` too.
fn ada() -> Account {
    let alias = mailcraft_model::SenderAddress { email: ALIAS.into(), display_name: "Ada at Sales".into(), ..Default::default() };
    Account { display_name: "Ada".into(), sender_addresses: vec![alias], ..mailbox_of(OWN) }
}

/// A Microsoft account that sends from `ALIAS`; its id.
fn session() -> (Session, Id) {
    let mut s = Session::empty();
    let id = s.run("account.add", &json!({"email": OWN, "displayName": "Ada", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    s.run("account.setSenderAddresses", &json!({"id": id, "addresses": [{"email": ALIAS, "displayName": "Ada at Sales"}]})).unwrap();
    (s, id)
}

#[test]
fn a_microsoft_account_takes_its_aliases_and_offers_them_as_from() {
    let (mut s, id) = session();
    let shown = s.run("account.senderAddresses", &json!({"id": id})).unwrap();
    assert_eq!(shown["takes"], true);
    assert_eq!(shown["addresses"], json!([{"email": ALIAS, "displayName": "Ada at Sales", "kind": "alias"}]));
    s.run("mail.new", &json!({"account": id, "from": "Sales@Contoso.example"})).unwrap();
    assert_eq!(s.compose.as_ref().unwrap().from, ALIAS, "as the account keeps it");
    assert!(s.run("compose.set", &json!({"from": "boss@contoso.example"})).is_err(), "not one of the account's");
}

#[test]
fn a_shared_mailbox_and_an_exchange_server_account_take_none() {
    let mut s = Session::empty();
    let owner = s.run("account.add", &json!({"email": OWN, "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    s.mailbox.accounts.push(Account {
        id: 900,
        email: "team@contoso.example".into(),
        kind: AccountKind::Microsoft,
        shared_of: Some(owner),
        ..Default::default()
    });
    let why = s.run("account.setSenderAddresses", &json!({"id": 900, "addresses": [{"email": ALIAS}]})).unwrap_err().to_string();
    assert!(why.contains("shared mailbox"), "{why}");
    assert_eq!(s.run("account.senderAddresses", &json!({"id": 900})).unwrap()["takes"], false);
    let ews = json!({"email": "ada@example.org", "kind": "exchange", "ews": {"url": "https://mail.example.org/EWS/Exchange.asmx"}});
    let exchange = s.run("account.add", &ews).unwrap()["id"].as_u64().unwrap();
    let why = s.run("account.setSenderAddresses", &json!({"id": exchange, "addresses": [{"email": "sales@example.org"}]})).unwrap_err().to_string();
    assert!(why.contains("Exchange"), "{why}");
    // (An empty list is never refused.)
    s.run("account.setSenderAddresses", &json!({"id": exchange, "addresses": []})).unwrap();
}

/// A draft of `account` from `from`, saved here; what the server last had of it, `synced`.
fn draft(account: Id, from: &str, synced: Option<DraftState>) -> Message {
    Message {
        id: 7,
        account,
        draft: true,
        from: Address::new("Ada", from),
        to: vec![Address::new("Kit", "kit@example.net")],
        subject: "Quote".into(),
        server: synced.is_some().then(|| ServerMessage { id: "AAkD7".into(), ..Default::default() }),
        server_draft: Some(ServerDraft { marker: "mc-7".into(), synced, pending: true, saves: 1, ..Default::default() }),
        ..Default::default()
    }
}

#[test]
fn a_draft_names_who_it_is_from_only_for_an_alias_or_a_change() {
    let up = |m: &Message| super::graph_drafts::draft_up(m, &ada()).unwrap().from.map(|a| a.email);
    // New, from the account's own address: Graph's own default, never named.
    assert_eq!(up(&draft(1, OWN, None)), None);
    // New, from the alias: named.
    assert_eq!(up(&draft(1, ALIAS, None)).as_deref(), Some(ALIAS));
    // The server has it from the alias already: not named again.
    let from_alias = DraftState::of(&draft(1, ALIAS, None));
    assert_eq!(up(&draft(1, ALIAS, Some(from_alias.clone()))), None);
    assert_eq!(up(&draft(1, "SALES@contoso.example", Some(from_alias.clone()))), None, "in any letter case");
    // Changed back to the account's own address: named, so the server's draft says so too.
    assert_eq!(up(&draft(1, OWN, Some(from_alias))).as_deref(), Some(OWN));
    // Kept before the From was written down: taken for the account's own.
    let before = DraftState { from: String::new(), ..DraftState::of(&draft(1, OWN, None)) };
    assert_eq!(up(&draft(1, OWN, Some(before.clone()))), None);
    assert_eq!(up(&draft(1, ALIAS, Some(before))).as_deref(), Some(ALIAS));
    // Sent, a draft goes up whole: an alias is named whatever the server had.
    let whole = |m: &Message| super::graph_drafts::draft_up_whole(m, &ada()).unwrap().from.map(|a| a.email);
    assert_eq!(whole(&draft(1, ALIAS, Some(DraftState::of(&draft(1, ALIAS, None))))).as_deref(), Some(ALIAS));
    // The account's own address only while the server's copy may be from an alias (benandez on
    // #3046): here it is, as the last save said.
    assert_eq!(whole(&draft(1, OWN, Some(DraftState::of(&draft(1, ALIAS, None))))).as_deref(), Some(OWN));
    assert_eq!(whole(&draft(1, OWN, Some(DraftState::of(&draft(1, OWN, None))))), None);
}

#[test]
fn a_message_from_an_alias_tells_the_send_so() {
    let (mut s, a) = session();
    for from in [ALIAS, OWN] {
        s.run("mail.new", &json!({"account": a, "from": from, "to": "kit@example.net", "subject": from, "body": "Hello."})).unwrap();
        s.run("compose.send", &json!({})).unwrap();
    }
    let outbox = s.mailbox.folder_of_kind(a, FolderKind::Outbox).unwrap();
    assert_eq!(s.mailbox.messages_in(outbox).count(), 2);
    let sends = crate::cmd::graph_send::sends(&s, a);
    let from_of = |subject: &str| {
        let up = sends.iter().find(|u| u.mime.as_ref().is_some_and(|m| m.subject == subject)).unwrap();
        up.from.as_ref().map(|f| (f.name.clone(), f.email.clone()))
    };
    assert_eq!(from_of(ALIAS), Some(("Ada at Sales".to_string(), ALIAS.to_string())));
    assert_eq!(from_of(OWN), None, "the mailbox's own address goes as it always has");
}

/// #1313 on a Microsoft account: a send-as address (a group or a list the mailbox may send as) is
/// named to Microsoft as an alias is, but it isn't the owner's own: mail sent to it is answered
/// from the account's own address.
#[test]
fn a_send_as_address_is_named_to_microsoft_but_isnt_the_owners_own() {
    const TEAM: &str = "team@contoso.example";
    let (mut s, a) = session();
    let list = json!([{"email": ALIAS, "displayName": "Ada at Sales"}, {"email": TEAM, "displayName": "Contoso Team", "kind": "sendAs"}]);
    s.run("account.setSenderAddresses", &json!({"id": a, "addresses": list})).unwrap();
    s.run("mail.new", &json!({"account": a, "from": TEAM, "to": "kit@example.net", "subject": "As the team", "body": "Hello."})).unwrap();
    s.run("compose.send", &json!({})).unwrap();
    let sends = crate::cmd::graph_send::sends(&s, a);
    let up = sends.iter().find(|u| u.mime.as_ref().is_some_and(|m| m.subject == "As the team")).unwrap();
    assert_eq!(up.from.as_ref().map(|f| (f.name.as_str(), f.email.as_str())), Some(("Contoso Team", TEAM)));
    let account = s.mailbox.account(a).unwrap();
    assert!(account.is_own(ALIAS) && !account.is_own(TEAM));
    let inbox = s.mailbox.folder_of_kind(a, FolderKind::Inbox).unwrap();
    let m = Message {
        account: a,
        folder: inbox,
        from: Address::new("Kit", "kit@example.net"),
        to: vec![Address::new("", TEAM)],
        subject: "To the team".into(),
        message_id: "1313.1@example.net".into(),
        ..Default::default()
    };
    let id = s.mailbox.add_message(m).unwrap();
    s.run("mail.reply", &json!({"id": id})).unwrap();
    assert_eq!(s.compose.as_ref().unwrap().from, "", "the account's own address");
}

#[test]
fn an_address_that_is_only_written_in_from_is_never_named_to_microsoft() {
    let (mut s, a) = session();
    let outbox = s.mailbox.folder_of_kind(a, FolderKind::Outbox).unwrap();
    // A message put in the Outbox from elsewhere, from somebody else's address.
    let m = Message {
        account: a,
        folder: outbox,
        from: Address::new("Boss", "boss@contoso.example"),
        to: vec![Address::new("Kit", "kit@example.net")],
        subject: "Planted".into(),
        ..Default::default()
    };
    s.mailbox.add_message(m).unwrap();
    let sends = crate::cmd::graph_send::sends(&s, a);
    assert!(sends.iter().all(|u| u.from.is_none()), "{sends:?}");
    // It goes from the account's own address, as a saved draft does.
    let from: Vec<_> = sends.iter().filter_map(|u| u.mime.as_ref()).map(|m| m.from.email.as_str()).collect();
    assert_eq!(from, [OWN]);
}

#[test]
fn a_reply_to_mail_sent_to_the_alias_is_from_the_alias() {
    let (mut s, a) = session();
    let inbox = s.mailbox.folder_of_kind(a, FolderKind::Inbox).unwrap();
    let m = Message {
        account: a,
        folder: inbox,
        from: Address::new("Kit", "kit@example.net"),
        to: vec![Address::new("", ALIAS)],
        subject: "Prices".into(),
        message_id: "2576.1@example.net".into(),
        ..Default::default()
    };
    let id = s.mailbox.add_message(m).unwrap();
    s.run("mail.reply", &json!({"id": id})).unwrap();
    assert_eq!(s.compose.as_ref().unwrap().from, ALIAS);
}

#[test]
fn a_change_back_to_the_own_address_after_an_alias_went_up_is_named() {
    let (mut s, a) = session();
    let drafts = s.mailbox.folder_of_kind(a, FolderKind::Drafts).unwrap();
    let id = s.mailbox.add_message(Message { folder: drafts, ..draft(a, ALIAS, None) }).unwrap();
    // Saved from the alias, and taken in by the server.
    let up = super::graph_drafts::draft_up(s.mailbox.message(id).unwrap(), &ada()).unwrap();
    assert_eq!(up.from.as_ref().map(|f| f.email.as_str()), Some(ALIAS));
    let done = mailcraft_model::sync::DraftDone { change: up, id: "AAkD7".into(), fields: true, ..Default::default() };
    assert!(super::graph_drafts::draft_done(&mut s.mailbox, a, &done, Default::default(), &mut Vec::new()));
    let synced = s.mailbox.message(id).unwrap().server_draft.as_ref().unwrap().synced.clone().unwrap();
    assert_eq!(synced.from, ALIAS, "the baseline says who the server has it from (CodeRabbit on #3046)");
    // Then changed back to the account's own address: the server's draft is told, when it is
    // saved and when it is sent.
    let m = s.mailbox.message_mut(id).unwrap();
    m.from = Address::new("Ada", OWN);
    let m = s.mailbox.message(id).unwrap();
    assert_eq!(super::graph_drafts::draft_up(m, &ada()).unwrap().from.map(|f| f.email).as_deref(), Some(OWN));
    assert_eq!(super::graph_drafts::draft_up_whole(m, &ada()).unwrap().from.map(|f| f.email).as_deref(), Some(OWN));
}

#[test]
fn a_draft_the_server_may_have_unknown_to_this_computer_names_who_it_is_from_after_an_alias() {
    // Saved again after a save whose answer never came, and on the server with no baseline.
    let mut again = draft(1, OWN, None);
    again.server_draft.as_mut().unwrap().saves = 2;
    let mut there = draft(1, OWN, None);
    there.server = Some(ServerMessage { id: "AAkD7".into(), ..Default::default() });
    for mut m in [again, there] {
        let named = |m: &Message| {
            let (up, whole) = (super::graph_drafts::draft_up(m, &ada()), super::graph_drafts::draft_up_whole(m, &ada()));
            [up, whole].map(|up| up.unwrap().from.map(|a| a.email))
        };
        // It never had an alias: nothing is said of it, as ever (benandez on #3046).
        assert_eq!(named(&m), [None, None]);
        // The server may hold it from the alias it once had: named, so that it doesn't stay so
        // (CodeRabbit on #3046).
        m.server_draft.as_mut().unwrap().aliased = true;
        assert_eq!(named(&m), [Some(OWN.to_string()), Some(OWN.to_string())]);
    }
}

/// What a save of message `id` of `account` and a send of it would name to the server as from.
fn named(s: &Session, account: Id, id: Id) -> [Option<String>; 2] {
    let (m, account) = (s.mailbox.message(id).unwrap(), s.mailbox.account(account).unwrap());
    let ups = [super::graph_drafts::draft_up(m, account), super::graph_drafts::draft_up_whole(m, account)];
    ups.map(|up| up.unwrap().from.map(|a| a.email))
}

fn save(s: &mut Session) -> Id {
    s.run("compose.saveDraft", &json!({})).unwrap()["draft"].as_u64().unwrap()
}

/// The server took what a save of `id` said.
fn taken(s: &mut Session, account: Id, id: Id) {
    let up = super::graph_drafts::draft_up(s.mailbox.message(id).unwrap(), s.mailbox.account(account).unwrap()).unwrap();
    let done = mailcraft_model::sync::DraftDone { change: up, id: "AAkD7".into(), fields: true, ..Default::default() };
    super::graph_drafts::draft_done(&mut s.mailbox, account, &done, Default::default(), &mut Vec::new());
}

/// benandez on #3046: a message that never had an alias goes exactly as it did before there were
/// any, also from an account that signs in with a name that isn't its mailbox's main address, which
/// is what the server's copy says it is from.
#[test]
fn a_message_that_never_had_an_alias_never_names_who_it_is_from() {
    let (mut s, a) = session();
    s.run("mail.new", &json!({"account": a, "to": "kit@example.net", "subject": "Quote"})).unwrap();
    let id = save(&mut s);
    assert_eq!(named(&s, a, id), [None, None], "a first save");
    s.run("compose.set", &json!({"subject": "The quote"})).unwrap();
    save(&mut s);
    assert_eq!(named(&s, a, id), [None, None], "saved again before the first save's answer came");
    taken(&mut s, a, id);
    s.run("compose.set", &json!({"subject": "Our quote"})).unwrap();
    save(&mut s);
    assert_eq!(named(&s, a, id), [None, None], "once the server has it");
    s.mailbox.message_mut(id).unwrap().server_draft.as_mut().unwrap().synced.as_mut().unwrap().from = "ada.main@contoso.example".into();
    assert_eq!(named(&s, a, id), [None, None], "which has it from the mailbox's main address");
    s.run("compose.send", &json!({})).unwrap();
    let sends = crate::cmd::graph_send::sends(&s, a);
    assert_eq!(sends[0].draft.as_ref().expect("sent as the draft it is").from, None);
}

/// Saved from an alias, and MailCraft closed before the answer: the server may hold it so. Back to
/// the account's own address, that is named until the server has taken it, and no longer.
#[test]
fn a_draft_once_saved_from_an_alias_names_the_own_address_until_the_server_has_it() {
    let (mut s, a) = session();
    s.run("mail.new", &json!({"account": a, "from": ALIAS, "to": "kit@example.net", "subject": "Quote"})).unwrap();
    let id = save(&mut s);
    assert_eq!(named(&s, a, id), [Some(ALIAS.to_string()), Some(ALIAS.to_string())]);
    s.run("compose.set", &json!({"from": ""})).unwrap();
    save(&mut s);
    let own = || [Some(OWN.to_string()), Some(OWN.to_string())];
    assert_eq!(named(&s, a, id), own());
    // Known after a restart too, and once the alias is off the account's list.
    let kept = serde_json::to_string(s.mailbox.message(id).unwrap()).unwrap();
    assert!(serde_json::from_str::<Message>(&kept).unwrap().server_draft.unwrap().aliased);
    s.run("account.setSenderAddresses", &json!({"id": a, "addresses": []})).unwrap();
    assert_eq!(named(&s, a, id), own());
    taken(&mut s, a, id);
    s.run("compose.set", &json!({"subject": "The quote"})).unwrap();
    save(&mut s);
    assert_eq!(named(&s, a, id), [None, None], "the server has it from the account's own address");
}

/// A save undone puts the draft back from the alias it was from before, to go up so: changed to the
/// account's own address again, that is named.
#[test]
fn a_draft_put_back_from_an_alias_by_an_undo_names_the_own_address_after() {
    let (mut s, a) = session();
    s.run("mail.new", &json!({"account": a, "from": ALIAS, "to": "kit@example.net", "subject": "Quote"})).unwrap();
    let id = save(&mut s);
    taken(&mut s, a, id);
    s.run("compose.set", &json!({"from": ""})).unwrap();
    save(&mut s);
    taken(&mut s, a, id);
    s.run("compose.close", &json!({})).unwrap();
    assert!(!s.mailbox.message(id).unwrap().server_draft.as_ref().unwrap().aliased, "the server has it from the own address");
    s.run("edit.undo", &json!({})).unwrap();
    let m = s.mailbox.message_mut(id).unwrap();
    assert_eq!(m.from.email, ALIAS, "back as it was");
    m.from = Address::new("Ada", OWN);
    assert_eq!(named(&s, a, id), [Some(OWN.to_string()), Some(OWN.to_string())]);
}

/// Queued from an alias, the server's draft may be given it before the send is refused or taken
/// back; written on from the account's own address, that is named.
#[test]
fn a_message_taken_back_after_it_was_queued_from_an_alias_names_the_own_address() {
    let (mut s, a) = session();
    s.run("sync.waitBeforeSending", &json!({"seconds": 5})).unwrap();
    s.run("mail.new", &json!({"account": a, "to": "kit@example.net", "subject": "Quote"})).unwrap();
    let id = save(&mut s);
    taken(&mut s, a, id);
    s.run("compose.set", &json!({"from": ALIAS})).unwrap();
    s.run("compose.send", &json!({})).unwrap();
    s.run("compose.undoSend", &json!({})).unwrap();
    s.run("compose.set", &json!({"from": ""})).unwrap();
    let id = save(&mut s);
    assert_eq!(named(&s, a, id), [Some(OWN.to_string()), Some(OWN.to_string())]);
}

/// A draft fetched from the server, where it was written from the alias: sent from here once the
/// alias is off the account's list, it goes from the account's own address, as the window shows it.
#[test]
fn a_draft_fetched_from_an_alias_names_the_own_address_once_the_alias_is_off_the_list() {
    let (mut s, a) = session();
    let drafts = s.mailbox.folder_of_kind(a, FolderKind::Drafts).unwrap();
    let listed = Message {
        account: a,
        folder: drafts,
        draft: true,
        unfetched: true,
        server: Some(ServerMessage { id: "AAkD9".into(), ..Default::default() }),
        ..Default::default()
    };
    let id = s.mailbox.add_message(listed).unwrap();
    let mime = format!("From: Ada <{ALIAS}>\r\nTo: kit@example.net\r\nSubject: Quote\r\n\r\nHello.");
    let mut index = Default::default();
    assert_eq!(super::graph_down::take_fetched_as(&mut s.mailbox, &mut index, a, "AAkD9", mime.as_bytes()), Some(id));
    assert_eq!(named(&s, a, id), [None, Some(ALIAS.to_string())]);
    s.run("account.setSenderAddresses", &json!({"id": a, "addresses": []})).unwrap();
    assert_eq!(named(&s, a, id), [Some(OWN.to_string()), Some(OWN.to_string())]);
}

/// A draft begun in another program, from an address that is neither the account's nor on its list:
/// the mailbox's main address, where the owner signs in with another name, or an alias MailCraft
/// wasn't told of. The two look the same from here, so nothing is named, and it goes from the
/// address it was begun from, as it did before there were aliases (benandez on #3046).
#[test]
fn a_draft_begun_elsewhere_from_an_address_not_on_the_list_goes_as_the_server_has_it() {
    let (mut s, a) = session();
    let drafts = s.mailbox.folder_of_kind(a, FolderKind::Drafts).unwrap();
    let server = Some(ServerMessage { id: "AAkD9".into(), ..Default::default() });
    let listed = Message { account: a, folder: drafts, draft: true, unfetched: true, server, ..Default::default() };
    let id = s.mailbox.add_message(listed).unwrap();
    let mime = b"From: Ada <ada.quill@contoso.example>\r\nTo: kit@example.net\r\nSubject: Quote\r\n\r\nHello.";
    assert_eq!(super::graph_down::take_fetched_as(&mut s.mailbox, &mut Default::default(), a, "AAkD9", mime), Some(id));
    assert_eq!(named(&s, a, id), [None, None]);
}

/// CodeRabbit on #3046: a shared mailbox's draft never names who it is from, saved or sent, even
/// when what its server has isn't known: the mailbox sends from its own address only.
#[test]
fn a_shared_mailboxs_draft_never_names_who_it_is_from() {
    const TEAM: &str = "team@contoso.example";
    let shared = Account { display_name: "Team".into(), shared_of: Some(1), ..mailbox_of(TEAM) };
    let mut again = draft(2, TEAM, None);
    again.server_draft.as_mut().unwrap().saves = 2;
    let mut there = draft(2, TEAM, None);
    there.server = Some(ServerMessage { id: "AAkD7".into(), ..Default::default() });
    let synced = draft(2, TEAM, Some(DraftState::of(&draft(2, TEAM, None))));
    for mut m in [draft(2, TEAM, None), again, there, synced] {
        m.server_draft.as_mut().unwrap().aliased = true;
        assert_eq!(super::graph_drafts::draft_up(&m, &shared).unwrap().from, None, "saved");
        assert_eq!(super::graph_drafts::draft_up_whole(&m, &shared).unwrap().from, None, "sent");
    }
}

#[test]
fn a_saved_draft_goes_from_an_alias_only_while_the_account_still_has_it() {
    let (mut s, a) = session();
    let outbox = s.mailbox.folder_of_kind(a, FolderKind::Outbox).unwrap();
    // Saved from the alias, the server has it so, and it waits in the Outbox.
    let from_alias = DraftState::of(&draft(a, ALIAS, None));
    let mut saved = draft(a, ALIAS, Some(from_alias));
    saved.server_draft.as_mut().unwrap().aliased = true;
    let id = s.mailbox.add_message(Message { folder: outbox, ..saved }).unwrap();
    let from_of = |s: &Session| {
        let sends = crate::cmd::graph_send::sends(s, a);
        let up = sends.iter().find(|u| u.message == id).unwrap();
        up.draft.as_ref().unwrap().from.as_ref().map(|f| (f.name.clone(), f.email.clone()))
    };
    assert_eq!(from_of(&s).map(|(_, email)| email).as_deref(), Some(ALIAS));
    // The alias taken off the account before Send/Receive: it goes from the mailbox's own
    // address, as the message window would show it (CodeRabbit on #3046).
    s.run("account.setSenderAddresses", &json!({"id": a, "addresses": []})).unwrap();
    assert_eq!(from_of(&s), Some(("Ada".to_string(), OWN.to_string())));
}

/// benandez on #3046: a message that was never saved as a draft goes from an alias only while the
/// account still has it, as a saved one does.
#[test]
fn a_message_never_saved_goes_from_an_alias_only_while_the_account_still_has_it() {
    let (mut s, a) = session();
    s.run("mail.new", &json!({"account": a, "from": ALIAS, "to": "kit@example.net", "subject": "Queued", "body": "Hello."})).unwrap();
    s.run("compose.send", &json!({})).unwrap();
    // What is told to the send beside the message, and what the message itself says.
    let from_of = |s: &Session| {
        let sends = crate::cmd::graph_send::sends(s, a);
        let [up] = sends.as_slice() else { panic!("{sends:?}") };
        assert!(up.draft.is_none(), "it was never saved");
        (up.from.as_ref().map(|f| f.email.clone()), up.mime.as_ref().map(|m| (m.from.name.clone(), m.from.email.clone())).unwrap())
    };
    assert_eq!(from_of(&s), (Some(ALIAS.to_string()), ("Ada at Sales".to_string(), ALIAS.to_string())));
    s.run("account.setSenderAddresses", &json!({"id": a, "addresses": []})).unwrap();
    assert_eq!(from_of(&s), (None, ("Ada".to_string(), OWN.to_string())));
}

/// benandez on #3046: the alias went up to the server's draft but the answer was lost, so this
/// computer still thinks the server has it from the account's own address. Changed back to that
/// address and sent, the send names it, and Microsoft doesn't send from the alias the owner took
/// off the message.
#[test]
fn a_change_back_after_an_alias_whose_answer_was_lost_is_named_at_the_next_save_and_send() {
    let (mut s, a) = session();
    let drafts = s.mailbox.folder_of_kind(a, FolderKind::Drafts).unwrap();
    let from_own = DraftState::of(&draft(a, OWN, None));
    let id = s.mailbox.add_message(Message { folder: drafts, ..draft(a, ALIAS, Some(from_own)) }).unwrap();
    let up = super::graph_drafts::draft_up(s.mailbox.message(id).unwrap(), &ada()).unwrap();
    assert_eq!(up.from.as_ref().map(|f| f.email.as_str()), Some(ALIAS));
    // Taken by the server, but what it took was never heard (`fields` false).
    let done = mailcraft_model::sync::DraftDone { change: up, id: "AAkD7".into(), fields: false, ..Default::default() };
    super::graph_drafts::draft_done(&mut s.mailbox, a, &done, Default::default(), &mut Vec::new());
    let synced = s.mailbox.message(id).unwrap().server_draft.as_ref().unwrap().synced.clone().unwrap();
    assert_eq!(synced.from, mailcraft_model::sync::FROM_UNKNOWN, "what the server has it from isn't known");
    // Changed back to the account's own address and saved: named, though the server seemed to
    // have it so (CodeRabbit on #3046).
    s.mailbox.message_mut(id).unwrap().from = Address::new("Ada", OWN);
    let up = super::graph_drafts::draft_up(s.mailbox.message(id).unwrap(), &ada()).unwrap();
    assert_eq!(up.from.as_ref().map(|f| f.email.as_str()), Some(OWN), "named at the next save");
    // That save's answer comes: the server has it from the account's own address, and the save
    // after that names nothing.
    let done = mailcraft_model::sync::DraftDone { change: up, id: "AAkD7".into(), fields: true, ..Default::default() };
    super::graph_drafts::draft_done(&mut s.mailbox, a, &done, Default::default(), &mut Vec::new());
    let synced = s.mailbox.message(id).unwrap().server_draft.as_ref().unwrap().synced.clone().unwrap();
    assert_eq!(synced.from, OWN);
    assert_eq!(super::graph_drafts::draft_up(s.mailbox.message(id).unwrap(), &ada()).unwrap().from, None);
    // Changed to the alias, its answer lost again, then back, and sent.
    s.mailbox.message_mut(id).unwrap().from = Address::new("Ada at Sales", ALIAS);
    let up = super::graph_drafts::draft_up(s.mailbox.message(id).unwrap(), &ada()).unwrap();
    let done = mailcraft_model::sync::DraftDone { change: up, id: "AAkD7".into(), fields: false, ..Default::default() };
    super::graph_drafts::draft_done(&mut s.mailbox, a, &done, Default::default(), &mut Vec::new());
    let outbox = s.mailbox.folder_of_kind(a, FolderKind::Outbox).unwrap();
    let m = s.mailbox.message_mut(id).unwrap();
    (m.from, m.folder) = (Address::new("Ada", OWN), outbox);
    let sends = crate::cmd::graph_send::sends(&s, a);
    let up = sends.iter().find(|u| u.message == id).unwrap().draft.as_ref().unwrap();
    assert_eq!(up.from.as_ref().map(|f| f.email.as_str()), Some(OWN), "named, though it seems the server has it so");
}

/// benandez on #3046: a draft names to Graph only who it may go from. A From that is only written
/// in the message (moved into Drafts from elsewhere, or an alias taken off the list since) goes up
/// as the account's own address, when it is saved as when it is sent.
#[test]
fn a_draft_from_an_address_that_isnt_the_owners_goes_up_from_the_owners_own() {
    let stranger = "boss@contoso.example";
    let up = |m: &Message| super::graph_drafts::draft_up(m, &ada()).unwrap().from.map(|a| (a.name, a.email));
    let whole = |m: &Message| super::graph_drafts::draft_up_whole(m, &ada()).unwrap().from.map(|a| a.email);
    let own = Some(("Ada".to_string(), OWN.to_string()));
    // A first save: the account's own address is Graph's own default, and nothing is named.
    assert_eq!(up(&draft(1, stranger, None)), None);
    // The server has it from the alias: the change is named, as the account's own.
    let from_alias = DraftState::of(&draft(1, ALIAS, None));
    assert_eq!(up(&draft(1, stranger, Some(from_alias.clone()))), own);
    // Saved again after a save whose answer never came: nothing is named, unless it may have gone
    // up from an alias; then the account's own.
    let mut again = draft(1, stranger, None);
    again.server_draft.as_mut().unwrap().saves = 2;
    assert_eq!((up(&again), whole(&again)), (None, None));
    again.server_draft.as_mut().unwrap().aliased = true;
    assert_eq!(up(&again), own);
    // Sent: the account's own.
    assert_eq!(whole(&draft(1, stranger, Some(from_alias))).as_deref(), Some(OWN));
}
