// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
use super::*;
use crate::people_view::testing;
use egui_kittest::kittest::Queryable;
use mailcraft_model::sync::Tokens;
use std::sync::mpsc::channel;

fn setup() -> (testing::Window, u64, Sender<Event>, Arc<AtomicBool>) {
    let mut window = testing::window("view.mail");
    let app = window.state_mut();
    let _ = app.execute("ui.dismissReminder", json!({"all":true}));
    let account = app.session.mailbox.accounts.first_mut().unwrap();
    account.kind = AccountKind::Microsoft;
    let id = account.id;
    let key = json!({"format":"smime","fingerprint":"AB".repeat(32),"label":"Existing signer"});
    app.execute("account.setSigning", json!({"account":id,"key":key,"always":true})).unwrap();
    let mut dialog = DigitalSignatures::open(app, id).unwrap();
    let mut panel = Panel::new(app, id);
    let cancel = Arc::new(AtomicBool::new(false));
    let (tx, rx) = channel();
    panel.pending = Some(Pending { rx, cancel: cancel.clone(), confirm: None });
    dialog.enrollment = Some(panel);
    app.set_dialog(Some(Dialog::DigitalSignatures(Box::new(dialog))));
    window.run_steps(5);
    (window, id, tx, cancel)
}
#[test]
fn cancel_discards_a_pending_verification() {
    let (mut w, id, tx, cancel) = setup();
    let (approve, rx) = channel();
    assert!(tx.send(Event::Confirm("verify@example.org".into(), approve)).is_ok());
    w.run_steps(4);
    assert!(w.query_by_label("Confirm verification").is_some());
    w.get_by_label("Cancel").click();
    w.run_steps(4);
    assert!(cancel.load(Ordering::Acquire));
    assert!(rx.try_recv().is_err());
    let old = &w.state().session.mailbox.account(id).unwrap().signing;
    assert!(old.always);
    assert_eq!(old.key.as_ref().unwrap().label, "Existing signer");
}

#[test]
fn offline_and_failed_renewal_keep_the_old_signer() {
    for offline in [false, true] {
        let (mut w, id, tx, cancel) = setup();
        let app = w.state_mut();
        let old = app.session.mailbox.account(id).unwrap().signing.clone();
        app.session.prefs.offline = offline;
        assert!(tx.send(Event::Failed(Failure::Certificate)).is_ok());
        w.run_steps(4);
        assert!(cancel.load(Ordering::Acquire));
        assert_eq!(w.state().session.mailbox.account(id).unwrap().signing, old);
    }
}

#[test]
fn no_enrollment_state_in_agent_view_or_mailbox_on_restart() {
    let (mut w, id, tx, _) = setup();
    let app = w.state_mut();
    app.seed_graph_token(id, Tokens { access: "synthetic-bearer".into(), ..Default::default() });
    let (approve, _rx) = channel();
    assert!(tx.send(Event::Confirm("verification-only@example.org".into(), approve)).is_ok());
    w.run_steps(4);
    let app = w.state_mut();
    let inspect = crate::control::inspect(app, &egui::Context::default()).to_string();
    let saved = serde_json::to_string(&app.session.mailbox).unwrap();
    for text in [&saved, &inspect] {
        assert!(!text.contains("synthetic-bearer") && !text.contains("verification-only@example.org"));
    }
    let reopened = testing::window_on(serde_json::from_str(&saved).unwrap(), "view.mail");
    assert!(reopened.query_by_label("Confirm verification").is_none());
    assert_eq!(reopened.state().session.mailbox.account(id).unwrap().signing, app.session.mailbox.account(id).unwrap().signing);
}
#[test]
fn renewal_boundary() {
    let expiry = now().saturating_add(30 * 86400);
    assert!(due(expiry, now()));
    assert!(!due(expiry.saturating_add(1), expiry.saturating_sub(30 * 86400)));
}

#[test]
fn only_the_owner_activates_a_successful_renewal() {
    let (mut w, id, tx, _) = setup();
    let before = w.state().session.mailbox.account(id).unwrap().signing.clone();
    let replacement = CertificateInfo {
        der: Vec::new(),
        fingerprint: ["CD"; 32].join(":"),
        addresses: vec![w.state().session.mailbox.account(id).unwrap().email.clone()],
        not_after: now().saturating_add(86400),
        for_mail: true,
        authority: false,
        unknown_critical: false,
        name: "Example signer".into(),
        issuer: "Independent mail CA".into(),
    };
    assert!(tx.send(Event::Finished(Store::default(), Some(replacement))).is_ok());
    w.run_steps(5);
    assert_eq!(w.state().session.mailbox.account(id).unwrap().signing, before);
    w.state_mut().driven = true;
    w.get_by_label("Use signing certificate").click();
    w.run_steps(4);
    assert_eq!(w.state().session.mailbox.account(id).unwrap().signing, before);
    w.state_mut().driven = false;
    w.run_steps(5);
    w.get_by_label("Use signing certificate").click();
    w.run_steps(4);
    let after = &w.state().session.mailbox.account(id).unwrap().signing;
    assert_eq!(after.key.as_ref().unwrap().fingerprint, "CD".repeat(32));
    assert_eq!(after.always, before.always);
}
