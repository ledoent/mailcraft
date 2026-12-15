// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The people of the owner's organisation among the suggestions while addressing (#2886): asked
//! only while the owner has it on, once the typing pauses, one lookup at a time, with a token for
//! that alone; the owner's yes asked for on a page of its own.

use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};

use mailcraft_engine::Session;
use mailcraft_engine::cmd::compose::Suggestion;
use mailcraft_host::fetch::{Access, Renewal};
use mailcraft_host::people_lookup::{PeopleFound, PeopleLookup};
use mailcraft_model::sync::Tokens;
use mailcraft_model::{Address, Directory, Id};
use serde_json::json;

use crate::org_people::{MIN_TYPED, MOST, PAUSE_MS, merged, want};
use crate::{MailApp, SignInRequest};

/// A directory of an organisation, as an identity token names it.
const TENANT: &str = "0b3e7a52-1c2d-4e5f-8a9b-0c1d2e3f4a5b";

type Lookups = Arc<Mutex<Vec<(PeopleLookup, Sender<PeopleFound>)>>>;

/// A window with one work account that signs in with Microsoft, and lookups that wait to be
/// answered.
fn app() -> (MailApp, Id, Lookups, egui::Context) {
    let mut app = MailApp::new(Session::empty(), crate::Services::default());
    let a = app.execute("account.add", json!({"email": "ada@example.org", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    app.seed_graph_token(a, Tokens { refresh: "first-refresh".into(), tenant: TENANT.into(), ..Default::default() });
    let lookups: Lookups = Default::default();
    let capture = lookups.clone();
    app.services.graph_people = Some(Box::new(move |job| {
        let (tx, rx) = mpsc::channel();
        capture.lock().unwrap().push((job, tx));
        rx
    }));
    (app, a, lookups, egui::Context::default())
}

fn people(names: &[(&str, &str)]) -> Vec<Address> {
    names.iter().map(|(name, email)| Address::new(*name, *email)).collect()
}

fn token(access: &str) -> Tokens {
    Tokens { access: access.into(), email: "ada@example.org".into(), expires_at: mailcraft_time::now() + 3600, ..Default::default() }
}

/// The lookup asked for first, answered with `people` (and `renewal`).
fn answer(lookups: &Lookups, people: Result<Vec<Address>, String>, renewal: Renewal) -> PeopleLookup {
    let (job, tx) = lookups.lock().unwrap().remove(0);
    tx.send(PeopleFound { account: job.account, typed: job.typed.clone(), people, renewal }).unwrap();
    job
}

/// The line being typed in says it wants `typed`, and the window looks, at `at` ms.
fn typing(app: &mut MailApp, ctx: &egui::Context, account: Id, typed: &str, at: f64) {
    want(ctx, account, typed);
    app.drive_org_people_at(ctx, at);
}

fn status(app: &MailApp) -> String {
    app.status_msg.as_ref().map(|(text, _)| text.clone()).unwrap_or_default()
}

fn asked(lookups: &Lookups) -> usize {
    lookups.lock().unwrap().len()
}

#[test]
fn nothing_is_looked_up_while_the_choice_is_off() {
    let (mut app, a, lookups, ctx) = app();
    assert!(!app.ui.suggest_organisation, "off until the owner turns it on");
    assert_eq!(app.org_account(a), None);
    for at in [0.0, 1_000.0, 60_000.0] {
        typing(&mut app, &ctx, a, "ada lovelace", at);
    }
    assert_eq!(asked(&lookups), 0);
}

#[test]
fn the_organisation_is_asked_once_the_typing_pauses_and_once_for_each_name() {
    let (mut app, a, lookups, ctx) = app();
    let said = app.execute("ui.suggestOrganisation", json!({"value": true})).unwrap();
    assert_eq!(said["value"], true);
    assert_eq!(app.org_account(a), Some(a));
    // Turned on, the account's sign-in is tried for it: renewed with its refresh token, with
    // nothing typed.
    app.drive_org_people_at(&ctx, 0.0);
    let probe = answer(&lookups, Ok(Vec::new()), Renewal { tokens: Some(token("people-access")), ..Default::default() });
    assert_eq!(probe.typed, "");
    assert!(matches!(&probe.access, Access::Renew { refresh, .. } if refresh == "first-refresh"));
    app.drive_org_people_at(&ctx, 10.0);

    // Too little typed: nothing is asked, however long the pause.
    typing(&mut app, &ctx, a, &"a".repeat(MIN_TYPED - 1), 100.0);
    typing(&mut app, &ctx, a, &"a".repeat(MIN_TYPED - 1), 10_000.0);
    assert_eq!(asked(&lookups), 0);
    // Typing: nothing until it pauses, then once, with the token of the session.
    typing(&mut app, &ctx, a, "ada", 20_000.0);
    typing(&mut app, &ctx, a, "ada", 20_000.0 + PAUSE_MS / 2.0);
    assert_eq!(asked(&lookups), 0);
    typing(&mut app, &ctx, a, "ada", 20_000.0 + PAUSE_MS);
    assert_eq!(asked(&lookups), 1);
    // One at a time: the next name waits for the answer.
    typing(&mut app, &ctx, a, "adam", 21_000.0);
    typing(&mut app, &ctx, a, "adam", 22_000.0);
    assert_eq!(asked(&lookups), 1);
    let generation = app.org_people.generation;
    let found = people(&[("Ada Lovelace", "ada.lovelace@example.org"), ("Adam Smith", "adam@example.org")]);
    let job = answer(&lookups, Ok(found.clone()), Renewal::default());
    assert_eq!((job.account, job.typed.as_str(), job.most), (a, "ada", MOST));
    assert!(matches!(&job.access, Access::Held(token) if token == "people-access"));
    app.drive_org_people_at(&ctx, 22_100.0);
    assert_ne!(app.org_people.generation, generation, "the suggestions are asked again");
    assert_eq!(app.org_people.found_for(a, "ADA "), found);
    // The answer had all there were for "ada": "adam" is answered by it, and not asked.
    assert_eq!(app.org_people.found_for(a, "adam"), people(&[("Adam Smith", "adam@example.org")]));
    typing(&mut app, &ctx, a, "adam", 23_000.0);
    typing(&mut app, &ctx, a, "adam", 24_000.0);
    // The same name again isn't asked again either.
    typing(&mut app, &ctx, a, "ada", 25_000.0);
    typing(&mut app, &ctx, a, "ada", 26_000.0);
    assert_eq!(asked(&lookups), 0);
    // Another account's organisation, or a line nobody types in, asks nothing.
    app.drive_org_people_at(&ctx, 27_000.0);
    assert_eq!(asked(&lookups), 0);

    // Turned off, what was found goes, and nothing more is asked.
    app.execute("ui.suggestOrganisation", json!({"value": false})).unwrap();
    assert!(app.org_people.found_for(a, "ada").is_empty());
    typing(&mut app, &ctx, a, "bea", 30_000.0);
    typing(&mut app, &ctx, a, "bea", 31_000.0);
    assert_eq!(asked(&lookups), 0);
}

#[test]
fn a_sign_in_that_doesnt_cover_it_is_said_and_the_owner_is_asked_on_a_page_of_its_own() {
    let (mut app, a, lookups, ctx) = app();
    let pages: Arc<Mutex<Vec<(SignInRequest, Sender<Result<Tokens, String>>)>>> = Default::default();
    let capture = pages.clone();
    app.services.sign_in = Some(Box::new(move |request| {
        let (tx, rx) = mpsc::channel();
        capture.lock().unwrap().push((request, tx));
        rx
    }));
    app.execute("ui.suggestOrganisation", json!({"value": true})).unwrap();
    app.drive_org_people_at(&ctx, 0.0);
    answer(&lookups, Err("no token".into()), Renewal { consent_needed: true, ..Default::default() });
    app.drive_org_people_at(&ctx, 10.0);
    assert!(app.org_people.consent_needed.contains(&a));
    assert!(status(&app).contains("File › Options › Mail"), "{}", status(&app));
    // Nothing is asked while it isn't allowed.
    typing(&mut app, &ctx, a, "ada", 1_000.0);
    typing(&mut app, &ctx, a, "ada", 5_000.0);
    assert_eq!(asked(&lookups), 0);
    assert_eq!(app.execute("ui.suggestOrganisation", json!({"value": true})).unwrap()["consentNeeded"], json!([a]));

    // The owner asks: one page, for Graph, for looking people up alone.
    let said = app.execute("ui.connectPeople", json!({"account": a})).unwrap();
    assert_eq!(said["pending"], "signIn");
    let (request, tx) = pages.lock().unwrap().remove(0);
    assert!(request.graph && request.people && !request.favorites && !request.sync && !request.mail_only);
    assert_eq!(request.email, "ada@example.org");
    let refresh_before = app.tokens[&a].refresh.clone();
    tx.send(Ok(token("page-access"))).unwrap();
    app.poll_sign_in();
    assert!(!app.org_people.consent_needed.contains(&a));
    // The account's own sign-in is as it was: the page's token is for looking people up alone.
    assert_eq!(app.tokens[&a].refresh, refresh_before);
    assert_ne!(app.graph_tokens[&a].access, "page-access");
    typing(&mut app, &ctx, a, "ada", 10_000.0);
    typing(&mut app, &ctx, a, "ada", 11_000.0);
    let job = answer(&lookups, Ok(Vec::new()), Renewal::default());
    assert!(matches!(&job.access, Access::Held(token) if token == "page-access"));
}

#[test]
fn somebody_elses_page_is_not_taken() {
    let (mut app, a, _, _) = app();
    let pages: Arc<Mutex<Vec<Sender<Result<Tokens, String>>>>> = Default::default();
    let capture = pages.clone();
    app.services.sign_in = Some(Box::new(move |_| {
        let (tx, rx) = mpsc::channel();
        capture.lock().unwrap().push(tx);
        rx
    }));
    app.execute("ui.suggestOrganisation", json!({"value": true})).unwrap();
    app.execute("ui.connectPeople", json!({"account": a})).unwrap();
    let tx = pages.lock().unwrap().remove(0);
    tx.send(Ok(Tokens { email: "eve@example.org".into(), ..token("eves-access") })).unwrap();
    app.poll_sign_in();
    assert!(app.org_people.found_for(a, "ada").is_empty());
    assert!(!status(&app).contains("will be suggested"), "{}", status(&app));
}

#[test]
fn a_lookup_that_fails_leaves_the_account_alone_a_while_and_a_dead_token_is_dropped() {
    let (mut app, a, lookups, ctx) = app();
    app.execute("ui.suggestOrganisation", json!({"value": true})).unwrap();
    app.drive_org_people_at(&ctx, 0.0);
    answer(&lookups, Ok(Vec::new()), Renewal { tokens: Some(token("people-access")), ..Default::default() });
    app.drive_org_people_at(&ctx, 10.0);
    // A token of the session that Graph won't take goes; the next pause has one made.
    typing(&mut app, &ctx, a, "ada", 1_000.0);
    typing(&mut app, &ctx, a, "ada", 2_000.0);
    let job = answer(&lookups, Err("Microsoft Graph didn't take the sign-in".into()), Renewal::default());
    assert!(matches!(job.access, Access::Held(_)));
    app.drive_org_people_at(&ctx, 2_100.0);
    typing(&mut app, &ctx, a, "ada", 3_000.0);
    typing(&mut app, &ctx, a, "ada", 4_000.0);
    let job = answer(&lookups, Err("unreachable".into()), Renewal { offline: true, ..Default::default() });
    assert!(matches!(job.access, Access::Renew { .. }));
    app.drive_org_people_at(&ctx, 4_100.0);
    // That one came to nothing: the account is left alone a while.
    typing(&mut app, &ctx, a, "ada", 5_000.0);
    typing(&mut app, &ctx, a, "ada", 6_000.0);
    assert_eq!(asked(&lookups), 0);
    typing(&mut app, &ctx, a, "ada", 70_000.0);
    typing(&mut app, &ctx, a, "ada", 71_000.0);
    assert_eq!(asked(&lookups), 1);
}

#[test]
fn only_a_work_or_school_account_that_signs_in_is_asked() {
    let (mut app, a, _, _) = app();
    app.execute("ui.suggestOrganisation", json!({"value": true})).unwrap();
    assert_eq!(app.org_account(a), Some(a));
    // A personal Microsoft account has no organisation.
    app.note_directory(a, Directory::PERSONAL_TENANT);
    assert_eq!(app.org_account(a), None);
    // An account of another kind has no Microsoft Graph.
    let imap = app.execute("account.add", json!({"email": "bo@example.org", "kind": "imap"})).unwrap()["id"].as_u64().unwrap();
    assert_eq!(app.org_account(imap), None);
    // Offline, nothing goes.
    let (mut app, a, _, _) = self::app();
    app.execute("ui.suggestOrganisation", json!({"value": true})).unwrap();
    app.session.prefs.offline = true;
    assert_eq!(app.org_account(a), None);
}

#[test]
fn the_organisations_people_come_after_this_computers_each_address_once() {
    let local = vec![
        Suggestion { name: "Ada Lovelace".into(), email: "ada@example.org".into(), contact: true },
        Suggestion { name: String::new(), email: "adam@example.org".into(), contact: false },
    ];
    let org =
        people(&[("Ada L.", "ADA@example.org"), ("Adele Org", "adele@example.org"), ("Adam", "adam@example.org"), ("Adrian", "adrian@example.org")]);
    let (all, shown) = merged(local, &org);
    assert_eq!(shown, 2);
    let emails: Vec<&str> = all.iter().map(|s| s.email.as_str()).collect();
    assert_eq!(emails, ["ada@example.org", "adam@example.org", "adele@example.org", "adrian@example.org"]);
    assert!(!all[2].contact);
    // No more of the organisation's than [`MOST`].
    let many: Vec<Address> = (0..50).map(|i| Address::new("P", format!("p{i}@example.org"))).collect();
    assert_eq!(merged(Vec::new(), &many).0.len(), MOST);
}

#[test]
fn an_agent_may_not_turn_it_on_nor_open_the_page() {
    for id in ["ui.suggestOrganisation", "ui.connectPeople"] {
        assert!(matches!(mailcraft_engine::agent::access(id), Some(mailcraft_engine::agent::Access::Owner(_))), "{id}");
    }
}

/// The list under To shows the organisation's people when they come, after it opened with this
/// computer's alone: egui would keep it at the height it opened with (two rows and a half), and
/// the rest would be hidden below.
#[test]
fn the_list_grows_to_show_the_organisations_people_when_they_come() {
    use egui_kittest::Harness;
    let (mut app, a, _, _) = app();
    app.services.graph_people = Some(Box::new(|job: PeopleLookup| {
        let (tx, rx) = mpsc::channel();
        let found =
            people(&[("Adebayo Lawal", "adebayo.lawal@example.org"), ("Adela Ruiz", "adela.ruiz@example.org"), ("Ade Desk", "ade.desk@example.org")]);
        let _ = tx.send(PeopleFound { account: job.account, typed: job.typed, people: Ok(found), renewal: Renewal::default() });
        rx
    }));
    app.autosave = false;
    app.execute("people.new", json!({"first": "Adele", "last": "Brook", "email": "adele.brook@example.org"})).unwrap();
    app.execute("ui.suggestOrganisation", json!({"value": true})).unwrap();
    app.execute("mail.new", json!({"account": a})).unwrap();
    let compose = app.session.compose_id().unwrap();
    let mut h = Harness::builder().with_accessibility_check(false).allow_missing_glyphs().with_size(egui::vec2(1280.0, 800.0)).build_ui_state(
        |ui, app: &mut MailApp| {
            let ctx = ui.ctx().clone();
            app.logic(&ctx);
            app.ui(ui);
        },
        app,
    );
    h.run_steps(6);
    h.event(egui::Event::Text("ade".into()));
    h.run_steps(4);
    let popup = crate::compose::header_id(compose, "to").with("completion_popup");
    let height = |h: &Harness<'static, MailApp>| egui::AreaState::load(&h.ctx, popup).and_then(|s| s.size).map_or(0.0, |s| s.y);
    let one = height(&h);
    assert!(one > 0.0, "the list is open with this computer's suggestion");
    // The typing pauses: the organisation is asked, and its three come.
    std::thread::sleep(std::time::Duration::from_millis((PAUSE_MS + 50.0) as u64));
    h.run_steps(10);
    assert_eq!(h.state().org_people.found_for(a, "ade").len(), 3);
    let four = height(&h);
    assert!(four > one * 3.0, "four rows have room: {one} then {four}");
}

/// Somebody taken off the suggestions, alone or with their whole domain, doesn't come back as one
/// of the organisation's people.
#[test]
fn somebody_taken_off_the_suggestions_isnt_offered_from_the_organisation() {
    use egui_kittest::{Harness, kittest::Queryable as _};
    let (mut app, a, _, _) = app();
    app.services.graph_people = Some(Box::new(|job: PeopleLookup| {
        let (tx, rx) = mpsc::channel();
        let found = people(&[("Adebayo Lawal", "adebayo@example.org"), ("Adela Ruiz", "adela@example.org"), ("Ade Desk", "ade@old.example")]);
        let _ = tx.send(PeopleFound { account: job.account, typed: job.typed, people: Ok(found), renewal: Renewal::default() });
        rx
    }));
    app.autosave = false;
    app.execute("ui.suggestOrganisation", json!({"value": true})).unwrap();
    app.execute("compose.hideSuggestion", json!({"email": "Adela@example.org"})).unwrap();
    app.execute("compose.hideSuggestion", json!({"email": "@old.example"})).unwrap();
    app.execute("mail.new", json!({"account": a})).unwrap();
    let mut h = Harness::builder().with_accessibility_check(false).allow_missing_glyphs().with_size(egui::vec2(1280.0, 800.0)).build_ui_state(
        |ui, app: &mut MailApp| {
            let ctx = ui.ctx().clone();
            app.logic(&ctx);
            app.ui(ui);
        },
        app,
    );
    h.run_steps(6);
    h.event(egui::Event::Text("ade".into()));
    h.run_steps(4);
    std::thread::sleep(std::time::Duration::from_millis((PAUSE_MS + 50.0) as u64));
    h.run_steps(10);
    assert_eq!(h.state().org_people.found_for(a, "ade").len(), 3, "the organisation answered with all three");
    assert_eq!(h.query_all_by_label_contains("adebayo@example.org").count(), 1);
    assert_eq!(h.query_all_by_label_contains("adela@example.org").count(), 0);
    assert_eq!(h.query_all_by_label_contains("ade@old.example").count(), 0);
}
