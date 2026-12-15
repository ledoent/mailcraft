// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A lookup of the organisation's people (#2886): the token it takes, what it brings back, and
//! nothing of what was typed or who was found in its `Debug` output.

use std::cell::Cell;

use mailcraft_model::sync::Tokens;
use mailcraft_model::{Address, OAuth, OAuthProvider};
use mailcraft_net::NetError;
use mailcraft_net::oauth::GraphTokens;

use crate::fetch::Access;
use crate::people_lookup::{PeopleLookup, run_with};

fn oauth() -> OAuth {
    OAuth { provider: OAuthProvider::Microsoft, client_id: "app-id".into(), ..Default::default() }
}

fn job(access: Access) -> PeopleLookup {
    PeopleLookup { account: 7, typed: "adalo".into(), access, most: 6 }
}

fn ada() -> Vec<Address> {
    vec![Address::new("Ada Lovelace", "ada@example.org")]
}

#[test]
fn a_held_token_looks_the_name_up_without_a_renewal() {
    let never = |_: &OAuth, _: &str| -> Result<GraphTokens, NetError> { Err(NetError::Config("not asked".into())) };
    let asked = Cell::new(0);
    let find = |token: &str, typed: &str, most: usize| -> Result<Vec<Address>, NetError> {
        asked.set(asked.get() + 1);
        assert_eq!((token, typed, most), ("held", "adalo", 6));
        Ok(ada())
    };
    let found = run_with(job(Access::Held("held".into())), &never, &find);
    assert_eq!((found.account, found.typed.as_str(), asked.get()), (7, "adalo", 1));
    assert_eq!(found.people, Ok(ada()));
    assert!(found.renewal.tokens.is_none());
    // Nothing of who was asked for, nor who was found, nor the token, in its `Debug` output.
    let shown = format!("{found:?} {:?}", job(Access::Held("held".into())));
    assert!(!shown.contains("adalo") && !shown.contains("ada@") && !shown.contains("Lovelace") && !shown.contains("held\""), "{shown}");
}

#[test]
fn a_renewal_for_reading_people_brings_its_token_back() {
    let renew = |_: &OAuth, refresh: &str| -> Result<GraphTokens, NetError> {
        assert_eq!(refresh, "r1");
        let tokens = Tokens { access: "people-access".into(), refresh: "r2".into(), expires_at: 3600, ..Default::default() };
        Ok(GraphTokens { tokens, extras_missing: true, covers_favorites: false })
    };
    let find = |token: &str, _: &str, _: usize| -> Result<Vec<Address>, NetError> {
        assert_eq!(token, "people-access");
        Ok(ada())
    };
    let found = run_with(job(Access::Renew { oauth: Box::new(oauth()), refresh: "r1".into() }), &renew, &find);
    assert_eq!(found.people, Ok(ada()));
    assert_eq!(found.renewal.tokens.as_ref().map(|t| t.access.as_str()), Some("people-access"));
}

#[test]
fn no_consent_asks_nothing_of_graph_and_says_so() {
    let consent = |_: &OAuth, _: &str| -> Result<GraphTokens, NetError> { Err(NetError::ConsentNeeded("People.Read".into())) };
    let asked = Cell::new(0);
    let find = |_: &str, _: &str, _: usize| -> Result<Vec<Address>, NetError> {
        asked.set(asked.get() + 1);
        Ok(ada())
    };
    let found = run_with(job(Access::Renew { oauth: Box::new(oauth()), refresh: "r1".into() }), &consent, &find);
    assert!(found.people.is_err() && found.renewal.consent_needed && asked.get() == 0);
    // Graph saying no is an error that names nothing typed.
    let refused = |_: &str, _: &str, _: usize| -> Result<Vec<Address>, NetError> { Err(NetError::Forbidden("may not look people up".into())) };
    let never = |_: &OAuth, _: &str| -> Result<GraphTokens, NetError> { Err(NetError::Config("not asked".into())) };
    let found = run_with(job(Access::Held("held".into())), &never, &refused);
    let why = found.people.unwrap_err();
    assert!(why.contains("look people up") && !why.contains("adalo"), "{why}");
}
