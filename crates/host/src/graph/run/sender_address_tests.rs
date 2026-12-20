// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! An IMAP account signed in with Microsoft sends its Outbox through Graph first; a message from
//! one of its other sender addresses goes there as any other, by `sendMail` with its From line
//! saying so, never as a draft (CodeRabbit on #3046): its sign-in has no leave to make one
//! (`Mail.ReadWrite`), and a refused draft would leave the message to SMTP, which many
//! organisations turn off. Played against the stand-in for Microsoft Graph; every address is
//! invented.

use mailcraft_model::sync::Tokens;
use mailcraft_model::{Account, AccountKind, Address, Directory, Message, OAuth, OAuthProvider, SenderAddress};
use mailcraft_net::NetError;
use mailcraft_net::graph::standin::{StandIn, TOKEN};
use mailcraft_net::oauth::{GraphTokens, SmtpTokens};

use crate::graph::{GraphRequest, graph_sending_smtp_with};

const OWNER: &str = "ada@example.org";
const ALIAS: &str = "sales@example.org";

fn granted() -> Result<GraphTokens, NetError> {
    let tokens = Tokens {
        access: TOKEN.into(),
        refresh: "ref-2".into(),
        expires_at: mailcraft_time::now() + 3_600,
        email: OWNER.into(),
        ..Default::default()
    };
    Ok(GraphTokens { tokens, extras_missing: false, covers_favorites: false })
}

#[test]
fn an_imap_accounts_message_from_an_alias_goes_by_send_mail_never_as_a_draft() {
    let server = StandIn::start().unwrap();
    server.state().owner = OWNER.into();
    let _route = server.route();
    let oauth = OAuth { provider: OAuthProvider::Microsoft, client_id: "app".into(), directory: Directory::Organisation, ..Default::default() };
    let alias = SenderAddress { email: ALIAS.into(), display_name: "Ada at Sales".into(), ..Default::default() };
    let account = Account {
        id: 4,
        kind: AccountKind::Imap,
        email: OWNER.into(),
        oauth: Some(oauth.clone()),
        sender_addresses: vec![alias],
        ..Default::default()
    };
    let message = Message {
        id: 9,
        from: Address::new("Ada at Sales", ALIAS),
        to: vec![Address::new("Bob", "bob@example.net")],
        subject: "Prices".into(),
        message_id: "prices.1@example.org".into(),
        ..Default::default()
    };
    let request = GraphRequest {
        account: account.clone(),
        oauth,
        refresh: "refresh".into(),
        access: String::new(),
        outbox: vec![message],
        directory: false,
        calendar: None,
        changes: None,
        asks: Vec::new(),
        settings: false,
        favorites: false,
        favorites_scopes: false,
        mail: None,
        mail_pieces: None,
        cancel: Default::default(),
        signer: Some(account),
        contacts: None,
    };
    let never = |_: &_, _: &_| SmtpTokens { token: Err(NetError::Config("a work account asks no token for SMTP".into())), newest: None };
    let out = graph_sending_smtp_with(request, "UTC", &|_, _, _| granted(), &|_, _| granted(), &never);
    assert_eq!(out.sent, [9], "{:?}", out.errors);
    let state = server.state();
    assert_eq!(state.sent.iter().map(|s| s.how.as_str()).collect::<Vec<_>>(), ["sendMail"]);
    let drafts = state.well_known("drafts");
    assert!(state.mailbox.messages.values().all(|m| !(m.folder == drafts && m.draft)), "no draft made");
}
