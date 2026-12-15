// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The people of the owner's organisation among the suggestions while a name is typed in To, Cc
//! or Bcc (#2886): File › Options › Mail › "Suggest people from your organisation while
//! addressing", off until the owner turns it on.
//!
//! While it is on, a message from a Microsoft 365 work or school account asks Microsoft Graph's
//! People API who the name could be ([`mailcraft_host::people_lookup`]): after at least
//! [`MIN_TYPED`] characters and a pause, one lookup at a time, never per keystroke. Who comes back
//! is shown after the suggestions from this computer, each address once, and marked as from the
//! organisation. An answer that comes after the name changed is kept for that name and not shown
//! for this one; an answer that had fewer people than asked for also answers every longer name
//! that starts with it, which is then not asked for again.
//!
//! It takes `People.Read`, which the owner gives on a page of its own ([`MailApp::connect_people`],
//! from the Options or `ui.connectPeople`), never on the page of an ordinary sign-in. A token for it
//! is kept in memory for the session and for that alone; the account's refresh token is never
//! replaced by a lookup. What is typed, and who is found, are never in a log line, and nothing of
//! it is written anywhere: it lives in the window while the line is being typed.

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::sync::mpsc::{Receiver, TryRecvError};

use mailcraft_host::fetch::Access;
use mailcraft_host::people_lookup::{PeopleFound, PeopleLookup};
use mailcraft_model::sync::Tokens;
use mailcraft_model::{AccountKind, Address, Directory, Id};
use serde_json::{Value, json};

use crate::MailApp;

/// The fewest characters typed before the organisation is asked.
pub(crate) const MIN_TYPED: usize = 3;
/// How long the typing pauses before the organisation is asked, in milliseconds.
pub(crate) const PAUSE_MS: f64 = 350.0;
/// The most people asked for, and shown, from the organisation.
pub(crate) const MOST: usize = 6;
/// The most answers kept while the window is open.
const MAX_KEPT: usize = 64;
/// After a lookup that came to nothing, how long its account is left alone, in milliseconds.
const QUIET_MS: f64 = 60_000.0;
/// The longest name that is kept as asked for, in characters (no more of it is ever sent).
const MAX_KEY: usize = 64;

/// Where the line being typed in says what it would like looked up ([`want`]).
fn wanted_id() -> egui::Id {
    egui::Id::unique("mailcraft-org-people-wanted")
}

/// What a lookup was for: the account whose organisation is asked, and the name as it is
/// compared (trimmed, in small letters).
#[derive(Clone, Debug, PartialEq, Eq)]
struct Key {
    account: Id,
    typed: String,
}

impl Key {
    fn of(account: Id, typed: &str) -> Key {
        Key { account, typed: typed.trim().chars().take(MAX_KEY).collect::<String>().to_lowercase() }
    }
}

/// A lookup under way.
struct Asking {
    key: Key,
    /// It went with a token of this session (rather than one had for it).
    held: bool,
    /// The mailbox opening it was asked under: an answer that comes after another mailbox took
    /// its place is nobody's.
    opening: u64,
    rx: Receiver<PeopleFound>,
}

/// The lookups of the organisation's people, and what they found.
#[derive(Default)]
pub(crate) struct OrgPeople {
    asking: Option<Asking>,
    /// What the line being typed in wants looked up, and since when (ms).
    wanted: Option<(Key, f64)>,
    /// What was found, for each account and name, oldest first.
    found: VecDeque<(Key, Vec<Address>)>,
    /// A token of this session for looking people up (`People.Read` alone), each account's. Never
    /// written anywhere; no refresh token among them.
    tokens: HashMap<Id, Tokens>,
    /// The accounts whose sign-in doesn't let them look people up yet: the owner is to say yes
    /// on Microsoft's page (Options).
    pub(crate) consent_needed: BTreeSet<Id>,
    /// The accounts the status bar has told so, once each.
    told: BTreeSet<Id>,
    /// The accounts not asked again before then (ms): a lookup that came to nothing.
    quiet_until: HashMap<Id, f64>,
    /// Counts every change in what was found, so the suggestions are asked again.
    pub(crate) generation: u64,
    /// The accounts whose sign-in is to be tried for it (nothing typed is sent), once the owner
    /// turned the choice on: the Options then say at once which of them are to be allowed.
    probing: VecDeque<Id>,
    /// The mailbox opening what is here belongs to ([`mailcraft_engine::Session::openings`]).
    opening: u64,
}

impl OrgPeople {
    /// Who the organisation has for `typed` in `account`, as far as an answer here says: the
    /// answer for that very name; else, from an answer for a shorter start of it that had fewer
    /// people than were asked for (so all there are), those whose name or address starts with
    /// it too.
    pub(crate) fn found_for(&self, account: Id, typed: &str) -> Vec<Address> {
        let key = Key::of(account, typed);
        if let Some((_, people)) = self.found.iter().rev().find(|(k, _)| *k == key) {
            return people.clone();
        }
        self.whole_answer_for(&key).map(|people| people.iter().filter(|a| starts(a, &key.typed)).cloned().collect()).unwrap_or_default()
    }

    /// An answer for a shorter start of the name that had all there were (fewer than asked for).
    fn whole_answer_for(&self, key: &Key) -> Option<&Vec<Address>> {
        self.found
            .iter()
            .filter(|(k, people)| k.account == key.account && key.typed.starts_with(&k.typed) && people.len() < MOST)
            .max_by_key(|(k, _)| k.typed.len())
            .map(|(_, people)| people)
    }

    /// Whether `key` is answered already, or is being asked.
    fn known(&self, key: &Key) -> bool {
        self.asking.as_ref().is_some_and(|a| a.key == *key) || self.found.iter().any(|(k, _)| k == key) || self.whole_answer_for(key).is_some()
    }

    /// Everything of an account goes: its sign-in changed, or it went.
    fn forget_account(&mut self, account: Id) {
        self.tokens.remove(&account);
        self.found.retain(|(k, _)| k.account != account);
        self.consent_needed.remove(&account);
        self.quiet_until.remove(&account);
        self.generation = self.generation.wrapping_add(1);
    }
}

/// Whether a name's word or an address starts with `typed` (in small letters).
fn starts(who: &Address, typed: &str) -> bool {
    let name = who.name.to_lowercase();
    who.email.to_lowercase().starts_with(typed) || name.starts_with(typed) || name.split_whitespace().any(|word| word.starts_with(typed))
}

/// The line of recipients being typed in would like `typed` looked up in `account`'s organisation
/// (it says so every time it is drawn; the window looks once the typing pauses).
pub(crate) fn want(ctx: &egui::Context, account: Id, typed: &str) {
    ctx.data_mut(|d| d.insert_temp(wanted_id(), (account, typed.to_string())));
}

/// What a line of recipients needs to show the organisation's people for a message from
/// `account`: which account's organisation, and what was found.
pub(crate) struct Org<'a> {
    pub(crate) account: Id,
    pub(crate) people: &'a OrgPeople,
}

/// The suggestions from this computer, `local`, with the organisation's people for `typed` after
/// them: each address once, [`MOST`] of the organisation's at most. Which of them are the
/// organisation's: the ones after the first `local.len()`.
pub(crate) fn merged(
    local: Vec<mailcraft_engine::cmd::compose::Suggestion>,
    org: &[Address],
) -> (Vec<mailcraft_engine::cmd::compose::Suggestion>, usize) {
    let shown = local.len();
    let mut all = local;
    for who in org.iter().take(MOST) {
        if all.iter().any(|known| known.email.eq_ignore_ascii_case(&who.email)) {
            continue;
        }
        all.push(mailcraft_engine::cmd::compose::Suggestion { name: who.name.clone(), email: who.email.clone(), contact: false });
    }
    (all, shown)
}

impl MailApp {
    /// The account whose organisation is asked for a message from `account`, when the owner has
    /// the choice on and it can be asked now: a Microsoft account that signs in (a shared
    /// mailbox's owner for a shared mailbox), and not a personal one.
    pub(crate) fn org_account(&self, account: Id) -> Option<Id> {
        if !self.ui.suggest_organisation || self.offline() || self.unconfirmed || self.data_removed {
            return None;
        }
        let mailbox = &self.session.mailbox;
        let a = mailbox.owner_of(account).or_else(|| mailbox.account(account))?;
        let signs_in = a.kind == AccountKind::Microsoft && !a.is_shared() && a.oauth.is_some();
        (signs_in && self.session.account_directory(a.id) != Directory::Personal).then_some(a.id)
    }

    /// Look for answers, and ask what the typing that paused wants. Once a frame.
    pub(crate) fn drive_org_people(&mut self, ctx: &egui::Context) {
        self.drive_org_people_at(ctx, crate::now_ms());
    }

    /// [`MailApp::drive_org_people`] at `now` (ms).
    pub(crate) fn drive_org_people_at(&mut self, ctx: &egui::Context, now: f64) {
        // Another mailbox: its accounts are other accounts, whatever their ids.
        if self.org_people.opening != self.session.openings() {
            self.org_people = OrgPeople { opening: self.session.openings(), ..OrgPeople::default() };
        }
        self.take_org_answer(ctx, now);
        let wanted = ctx.data_mut(|d| d.remove_temp::<(Id, String)>(wanted_id()));
        match wanted {
            Some((account, typed)) => self.want_org(ctx, account, typed, now),
            None => self.org_people.wanted = None,
        }
        // Nothing typed waits: an account whose sign-in is to be tried is tried.
        while self.org_people.asking.is_none() && self.org_people.wanted.is_none() {
            let Some(account) = self.org_people.probing.pop_front() else { break };
            if self.org_account(account) == Some(account) {
                self.ask_org(Key::of(account, ""), String::new(), now);
            }
        }
    }

    /// The line being typed in wants `typed` looked up in `account`'s organisation: asked once the
    /// typing has paused, when it isn't answered already.
    fn want_org(&mut self, ctx: &egui::Context, account: Id, typed: String, now: f64) {
        let key = Key::of(account, &typed);
        let since = match &self.org_people.wanted {
            Some((was, since)) if *was == key => *since,
            _ => now,
        };
        self.org_people.wanted = Some((key.clone(), since));
        if key.typed.chars().count() < MIN_TYPED || self.org_people.known(&key) || self.org_account(account) != Some(account) {
            return;
        }
        let waited = now - since;
        if waited < PAUSE_MS {
            ctx.request_repaint_after(std::time::Duration::from_millis((PAUSE_MS - waited).max(1.0) as u64));
            return;
        }
        if self.org_people.asking.is_none() {
            self.ask_org(key, typed, now);
        }
    }

    /// Ask the organisation about `typed` for `key.account`, if it can be asked now.
    fn ask_org(&mut self, key: Key, typed: String, now: f64) {
        let account = key.account;
        if self.org_people.consent_needed.contains(&account) || self.org_people.quiet_until.get(&account).is_some_and(|until| now < *until) {
            return;
        }
        let Some(a) = self.session.mailbox.account(account).cloned() else { return };
        let held = self
            .org_people
            .tokens
            .get(&account)
            .filter(|t| t.fresh(mailcraft_time::now()) && !t.someone_else(&a.email, a.login()))
            .map(|t| t.access.clone());
        let access = match held {
            Some(token) => Access::Held(token),
            None => {
                let (Some(oauth), Some(refresh)) = (a.oauth.clone(), self.search_refresh(account)) else { return };
                Access::Renew { oauth: Box::new(self.effective_oauth(oauth)), refresh }
            }
        };
        let Some(lookup) = &self.services.graph_people else { return };
        let held = matches!(access, Access::Held(_));
        let rx = lookup(PeopleLookup { account, typed, access, most: MOST });
        self.org_people.asking = Some(Asking { key, held, opening: self.session.openings(), rx });
    }

    /// Take in the answer of the lookup under way, when it has come.
    fn take_org_answer(&mut self, ctx: &egui::Context, now: f64) {
        let Some(asking) = &self.org_people.asking else { return };
        let answer = match asking.rx.try_recv() {
            Ok(answer) => Some(answer),
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => None,
        };
        let Some(asking) = self.org_people.asking.take() else { return };
        let account = asking.key.account;
        let Some(found) = answer else {
            self.org_people.quiet_until.insert(account, now + QUIET_MS);
            return;
        };
        let Some(a) = self.session.mailbox.account(account).cloned().filter(|_| asking.opening == self.session.openings()) else { return };
        if let Some(tokens) = found.renewal.tokens
            && !tokens.someone_else(&a.email, a.login())
        {
            // The access token alone, for the session: the account's refresh token stays the one
            // its other jobs keep.
            self.org_people.tokens.insert(account, Tokens { refresh: String::new(), ..tokens });
        }
        if found.renewal.consent_needed {
            self.org_people.consent_needed.insert(account);
            if self.org_people.told.insert(account) {
                self.status(tl!("To suggest people from your organisation, allow it in File › Options › Mail."));
            }
            return;
        }
        match found.people {
            // (A sign-in tried, with nothing typed: it covers it, and nothing more is to be said.)
            Ok(_) if asking.key.typed.is_empty() => {}
            Ok(people) => {
                self.org_people.found.push_back((asking.key, people));
                while self.org_people.found.len() > MAX_KEPT {
                    self.org_people.found.pop_front();
                }
                self.org_people.generation = self.org_people.generation.wrapping_add(1);
                ctx.request_repaint();
            }
            // A token of this session that no longer works goes, and the next pause has one
            // made for it; anything else leaves the account alone a while.
            Err(_) if asking.held => {
                self.org_people.tokens.remove(&account);
            }
            Err(_) => {
                self.org_people.quiet_until.insert(account, now + QUIET_MS);
            }
        }
    }

    /// `ui.suggestOrganisation`: turn the suggestions from the organisation on or off. Off, what
    /// was found and the tokens for it go.
    fn suggest_organisation(&mut self, p: &Value) -> Result<Value, String> {
        let value = match p.get("value") {
            None => !self.ui.suggest_organisation,
            Some(Value::Bool(value)) => *value,
            Some(_) => return Err("value must be a boolean".into()),
        };
        let was = std::mem::replace(&mut self.ui.suggest_organisation, value);
        if !value {
            self.org_people = OrgPeople { opening: self.session.openings(), ..OrgPeople::default() };
        } else if !was {
            let accounts: Vec<Id> = self.session.mailbox.accounts.iter().map(|a| a.id).filter(|id| self.org_account(*id) == Some(*id)).collect();
            self.org_people.probing = accounts.into();
        }
        let waiting: Vec<Id> = self.org_people.consent_needed.iter().copied().collect();
        Ok(json!({"value": value, "consentNeeded": waiting}))
    }

    /// `ui.connectPeople`: have the owner agree, on Microsoft's page, to this program looking up
    /// the people of their organisation (`People.Read`). Nothing else is asked for there.
    pub(crate) fn connect_people(&mut self, p: &Value) -> Result<Value, String> {
        let named = p.get("account").and_then(Value::as_u64);
        let first = || self.session.mailbox.accounts.iter().map(|a| a.id).find(|id| self.org_account(*id) == Some(*id));
        let Some(account) = named.or_else(first) else { return Err(tl!("No work or school account signs in with Microsoft").to_string()) };
        let Some(owner) = self.session.mailbox.account(account).cloned().filter(|a| a.kind == AccountKind::Microsoft && !a.is_shared()) else {
            return Err(tl!("This account doesn't sign in with Microsoft").to_string());
        };
        let Some(oauth) = owner.oauth.clone() else { return Err(tl!("This account doesn't sign in with Microsoft").to_string()) };
        self.people_next = true;
        let begun = self.begin_sign_in(account, oauth, &owner.email, String::new(), false, true);
        self.people_next = false;
        begun?;
        Ok(json!({"pending": "signIn", "account": account}))
    }

    /// The owner's page for looking people up came back for `account`: with a token for it, the
    /// lookups go on; without, why not is said. Nothing else of the account changes.
    pub(crate) fn people_signed_in(&mut self, account: Id, answer: Result<Tokens, String>) {
        self.session.sync_status.clear();
        match answer {
            Ok(tokens) => {
                if self.signed_in_as_other(account, &tokens) {
                    return;
                }
                self.org_people.forget_account(account);
                self.org_people.told.remove(&account);
                self.org_people.tokens.insert(account, Tokens { refresh: String::new(), ..tokens });
                self.status(tl!("People from your organisation will be suggested while you address a message."));
            }
            Err(e) => {
                use crate::favorites_sync::{NEEDS_APPROVAL, REFUSED_BY_ORGANISATION, REFUSED_FOR_ACCOUNT};
                if [NEEDS_APPROVAL, REFUSED_BY_ORGANISATION, REFUSED_FOR_ACCOUNT].contains(&e.as_str()) {
                    self.status(tl!(&e));
                } else {
                    self.status(e);
                }
            }
        }
    }
}

/// File › Options › Mail: the choice, and a way to allow it for each account whose sign-in
/// doesn't let it look people up yet. Nothing is shown while no account signs in with Microsoft.
pub(crate) fn options(app: &mut MailApp, ui: &mut egui::Ui) {
    let microsoft: Vec<(Id, String)> =
        app.session.mailbox.accounts.iter().filter(|a| a.kind == AccountKind::Microsoft && !a.is_shared()).map(|a| (a.id, a.email.clone())).collect();
    if microsoft.is_empty() {
        return;
    }
    let mut on = app.ui.suggest_organisation;
    let about = tl!(
        "For a Microsoft 365 work or school account: as you type a name in To, Cc or Bcc, what you have typed is looked up in your organisation's directory through Microsoft Graph, after the suggestions from this computer. Nothing is looked up while this is off."
    );
    let resp = ui.checkbox(&mut on, tl!("Suggest people from your organisation while addressing")).on_hover_text(about);
    app.hit.add("suggestOrganisation", 0, resp.rect);
    if resp.changed()
        && let Err(e) = app.run("ui.suggestOrganisation", json!({"value": on}))
    {
        app.status(e);
    }
    if !on {
        return;
    }
    for (account, email) in microsoft {
        if !app.org_people.consent_needed.contains(&account) {
            continue;
        }
        ui.horizontal(|ui| {
            ui.add_space(24.0);
            let link = ui
                .link(crate::i18n::fmt(tl!("Allow for {account}"), &[("account", &email)]))
                .on_hover_text(tl!("Sign in with Microsoft once more to let MailCraft look up people in your organisation. Nothing else changes."));
            app.hit.add("connectPeople", account, link.rect);
            if link.clicked()
                && let Err(e) = app.run("ui.connectPeople", json!({"account": account}))
            {
                app.status(e);
            }
        });
    }
}

/// The `ui.*` commands of the suggestions from the organisation; `None` for any other.
pub(crate) fn ui_command(app: &mut MailApp, id: &str, p: &Value) -> Option<Result<Value, String>> {
    Some(match id {
        "ui.suggestOrganisation" => app.suggest_organisation(p),
        "ui.connectPeople" => app.connect_people(p),
        _ => return None,
    })
}
