// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Looking up the people of the owner's organisation a name being typed could be (#2886), on a
//! thread of the host's: a token with `People.Read` (the one held, or one had from the account's
//! refresh token for that alone), then Microsoft Graph's People API once.
//!
//! What is typed and who comes back are never in a log line, nor in this module's `Debug` output.
//! The refresh token a renewal brings back is not handed on: the account's own stays the one the
//! other jobs keep, and nothing here races them for it.

use mailcraft_model::Address;

use crate::fetch::{Access, Renewal};

/// A lookup to do.
pub struct PeopleLookup {
    /// The account whose organisation is asked (a work or school Microsoft account).
    pub account: u64,
    /// The start of the name, as typed (what of it is sent is `mailcraft_net::graph::search_text`).
    pub typed: String,
    /// The token for it.
    pub access: Access,
    /// The most people to bring back.
    pub most: usize,
}

impl std::fmt::Debug for PeopleLookup {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PeopleLookup").field("account", &self.account).field("access", &self.access).finish_non_exhaustive()
    }
}

/// What a lookup came to.
pub struct PeopleFound {
    pub account: u64,
    /// The text it was for, as the lookup had it.
    pub typed: String,
    /// The people, best first; or why none could be asked for, in a few words that say nothing of
    /// what was typed.
    pub people: Result<Vec<Address>, String>,
    /// The token it took, when one had to be had, and why not when none could be.
    pub renewal: Renewal,
}

impl std::fmt::Debug for PeopleFound {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PeopleFound")
            .field("account", &self.account)
            .field("people", &self.people.as_ref().map(Vec::len))
            .field("renewal", &self.renewal)
            .finish_non_exhaustive()
    }
}

/// Do the lookup: renew with `People.Read` when the job holds no token, then ask Graph.
#[cfg(not(target_arch = "wasm32"))]
pub fn run(job: PeopleLookup) -> PeopleFound {
    run_with(job, &mailcraft_net::oauth::refresh_graph_people, &mailcraft_net::graph::find_people)
}

/// [`run`], renewing with `renew` and asking `find` (the tests' own).
#[cfg(not(target_arch = "wasm32"))]
pub fn run_with(
    job: PeopleLookup,
    renew: &dyn Fn(&mailcraft_model::OAuth, &str) -> Result<mailcraft_net::oauth::GraphTokens, mailcraft_net::NetError>,
    find: &dyn Fn(&str, &str, usize) -> Result<Vec<Address>, mailcraft_net::NetError>,
) -> PeopleFound {
    let PeopleLookup { account, typed, access, most } = job;
    let (found, renewal) = crate::fetch::with_access_renewing(access, renew, |token| find(token, &typed, most));
    let people = match found {
        Some(Ok(people)) => Ok(people),
        Some(Err(e)) => {
            log::info!("people: Microsoft Graph didn't look the name up");
            Err(e.to_string())
        }
        None => Err(renewal.error.clone().unwrap_or_else(|| "no token for looking people up".to_string())),
    };
    PeopleFound { account, typed, people, renewal }
}
