// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Owner-only ACME pilot. No command parameters, persisted dialog state or UI inspection data.
use crate::{MailApp, dialogs::Dialog, digital_signatures::DigitalSignatures};
use egui::Ui;
use mailcraft_model::{Account, AccountKind, signing::AccountSigning};
use mailcraft_smime::{
    Anchors, enrollment,
    import::{self, CertificateInfo},
};
use mailcraft_time::{format_iso_utc, now};
use serde_json::json;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc::{Receiver, Sender, TryRecvError},
};

/// Public certificates and the directory selected by the owner. Never in a mailbox.
#[derive(Default, serde::Serialize, serde::Deserialize)]
pub struct Store {
    pub roots: Vec<Vec<u8>>,
    pub issued: Vec<Record>,
}
#[derive(serde::Serialize, serde::Deserialize)]
pub struct Record {
    pub email: String,
    pub directory: String,
    pub chain: Vec<Vec<u8>>,
    pub point: Vec<u8>,
}

pub enum Job {
    Inspect,
    Trust { der: Vec<u8>, add: bool },
    Issue { account: Box<Account>, directory: String, access: zeroize::Zeroizing<String>, cancel: Arc<AtomicBool> },
}
pub enum Event {
    Confirm(String, Sender<()>),
    Finished(Store, Option<CertificateInfo>),
    Failed(Failure),
}
#[derive(Clone, Copy)]
pub enum Failure {
    Store,
    Certificate,
    Delivery,
    Uncertain,
    Validation,
    Rate,
    Network,
    Terms,
    Invalid,
    Cancelled,
}
impl Failure {
    fn text(self) -> &'static str {
        match self {
            Self::Store => tl!("Keychain could not load or save the signing identity or mail authorities."),
            Self::Certificate => tl!("The certificate failed the address, key, date, signing purpose or trust check."),
            Self::Delivery => tl!("Microsoft Graph refused the request. Sign in again and check mail permissions."),
            Self::Uncertain => tl!("Delivery is uncertain. MailCraft will not resend this verification."),
            Self::Validation => tl!("Verification failed. Check that both mail routes sign all required RFC 8823 headers with DKIM."),
            Self::Rate => tl!("The authority asked MailCraft to try again later."),
            Self::Network => tl!("The certificate authority did not respond. No signing preference changed."),
            Self::Terms => tl!("This authority requires a terms agreement that the pilot cannot accept."),
            Self::Invalid => tl!("The address, directory or authority response is unsupported."),
            Self::Cancelled => tl!("Enrollment stopped. The previous signing preference is unchanged."),
        }
    }
}
pub trait Enrollment: Send + Sync {
    fn start(&self, job: Job) -> Receiver<Event>;
}

#[derive(Default)]
pub(crate) struct State {
    store: Store,
    waiting: Option<Receiver<Event>>,
    error: Option<Failure>,
    reminded: Vec<String>,
    next_check: i64,
}
fn host(app: &MailApp) -> Option<&dyn Enrollment> {
    app.services.signing.as_deref()?.enrollment()
}
fn eligible(a: &Account) -> bool {
    a.kind == AccountKind::Microsoft && !a.is_shared() && !a.is_archive() && a.email.is_ascii()
}
fn current<'a>(app: &'a MailApp, a: &Account) -> Option<&'a Record> {
    let key = a.signing.key.as_ref()?;
    app.enrollment.store.issued.iter().find(|r| {
        r.email == a.email
            && r.chain.first().and_then(|der| import::certificate_info(der)).is_some_and(|i| i.fingerprint.replace(':', "") == key.fingerprint)
    })
}
fn due(expires: i64, time: i64) -> bool {
    expires <= time.saturating_add(30 * 86400)
}
pub fn load(app: &mut MailApp) {
    app.enrollment.waiting = host(app).map(|h| h.start(Job::Inspect));
}
fn install(app: &mut MailApp, store: Store) {
    app.session.set_trust_anchors(&store.roots);
    app.enrollment.store = store;
    app.enrollment.error = None;
    app.enrollment.next_check = 0;
}
pub(crate) fn tick(app: &mut MailApp, ctx: &egui::Context) {
    if let Some(rx) = &app.enrollment.waiting {
        match rx.try_recv() {
            Err(TryRecvError::Empty) => {
                ctx.request_repaint_after(std::time::Duration::from_millis(200));
                return;
            }
            Ok(Event::Finished(store, _)) => install(app, store),
            _ => {
                app.enrollment.error = Some(Failure::Store);
                app.status(Failure::Store.text());
            }
        }
        app.enrollment.waiting = None;
    }
    if app.enrollment.store.issued.is_empty() {
        return;
    }
    let time = now();
    if time < app.enrollment.next_check {
        return;
    }
    app.enrollment.next_check = time.saturating_add(3600);
    for a in &app.session.mailbox.accounts {
        if let Some(r) = current(app, a)
            && let Some(info) = r.chain.first().and_then(|d| import::certificate_info(d))
            && due(info.not_after, time)
            && !app.enrollment.reminded.contains(&info.fingerprint)
        {
            let text = crate::i18n::fmt(tl!("Renew the signing certificate for {account} in File › Options › Security."), &[("account", &a.email)]);
            app.enrollment.reminded.push(info.fingerprint);
            app.status(text);
            break;
        }
    }
}
pub(crate) fn options(app: &mut MailApp, ui: &mut Ui) {
    ui.strong(tl!("Automatic certificate enrollment"));
    let available = host(app).is_some();
    let accounts: Vec<_> = app.session.mailbox.accounts.iter().filter(|a| eligible(a)).take(128).map(|a| (a.id, a.email.clone())).collect();
    if !available || accounts.is_empty() {
        ui.weak(tl!("Available for a primary Microsoft 365 mailbox on macOS."));
    }
    for (id, email) in accounts {
        if ui.add_enabled(available, egui::Button::new(email)).clicked()
            && !app.driven
            && let Some(mut dialog) = DigitalSignatures::open(app, id)
        {
            dialog.enrollment = Some(Panel::new(app, id));
            app.set_dialog(Some(Dialog::DigitalSignatures(Box::new(dialog))));
        }
    }
    ui.separator();
}
struct Pending {
    rx: Receiver<Event>,
    cancel: Arc<AtomicBool>,
    confirm: Option<(String, Sender<()>)>,
}
impl Drop for Pending {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release)
    }
}
pub(crate) struct Panel {
    directory: String,
    pem: String,
    fingerprint: String,
    candidate: Option<CertificateInfo>,
    remove: Option<String>,
    route: bool,
    always: bool,
    pending: Option<Pending>,
    error: Option<Failure>,
    ready: Option<CertificateInfo>,
    original: AccountSigning,
    email: String,
}
fn details(ui: &mut Ui, info: &CertificateInfo) {
    ui.label(crate::i18n::fmt(tl!("Issued by {issuer} · Expires {date}"), &[("issuer", &info.issuer), ("date", &format_iso_utc(info.not_after))]));
    ui.monospace(&info.fingerprint);
}
impl Panel {
    pub(crate) fn new(app: &MailApp, id: u64) -> Self {
        let a = app.session.mailbox.account(id);
        let directory = a.and_then(|a| current(app, a)).map(|r| r.directory.clone()).unwrap_or_default();
        let original = a.map(|a| a.signing.clone()).unwrap_or_default();
        Self {
            directory,
            pem: String::new(),
            fingerprint: String::new(),
            candidate: None,
            remove: None,
            route: false,
            always: original.key.is_none() || original.always,
            pending: None,
            error: None,
            ready: None,
            original,
            email: a.map(|a| a.email.clone()).unwrap_or_default(),
        }
    }
    pub(crate) fn show(&mut self, app: &mut MailApp, ui: &mut Ui, id: u64) -> bool {
        let Some(a) = app.session.mailbox.account(id).filter(|a| eligible(a) && a.email == self.email && a.signing == self.original).cloned() else {
            return true;
        };
        let offline = app.offline() || app.unconfirmed || app.data_removed;
        if offline && self.pending.take().is_some() {
            self.error = Some(Failure::Cancelled)
        }
        ui.strong(tl!("Automatic certificate enrollment"));
        ui.label(&a.email);
        ui.weak(tl!("Experimental S/MIME signing on macOS. Revocation is not checked."));
        if let Some(pending) = &mut self.pending {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(150));
            match pending.rx.try_recv() {
                Ok(Event::Confirm(to, tx)) => pending.confirm = Some((to, tx)),
                Ok(Event::Finished(store, info)) => {
                    install(app, store);
                    self.ready = info;
                    self.pending = None;
                    return false;
                }
                Err(TryRecvError::Empty) => (),
                other => {
                    self.error = Some(if let Ok(Event::Failed(f)) = other { f } else { Failure::Cancelled });
                    self.pending = None;
                    return false;
                }
            }
            if let Some((to, _)) = &pending.confirm {
                ui.label(tl!("Send a single verification reply through Microsoft Graph to"));
                ui.monospace(to);
                if ui.button(tl!("Confirm verification")).clicked()
                    && !app.driven
                    && let Some((_, tx)) = pending.confirm.take()
                {
                    let _ = tx.send(());
                }
            } else {
                ui.spinner();
                ui.label(tl!("Waiting for the authority and a DKIM-verified challenge…"));
            }
            return ui.button(tl!("Cancel")).clicked() && !app.driven;
        }
        if let Some(e) = self.error.or(app.enrollment.error) {
            ui.colored_label(crate::theme::Tokens::get(ui.ctx()).red, e.text());
        }
        if let Some(info) = &self.ready {
            ui.strong(tl!("Certificate verified against trusted mail authorities"));
            details(ui, info);
            ui.checkbox(&mut self.always, tl!("Always sign"));
            if ui.add_enabled(!offline && info.not_after > now(), egui::Button::new(tl!("Use signing certificate"))).clicked() && !app.driven {
                let key = json!({"format":"smime","fingerprint":info.fingerprint,"label":a.email});
                if app.execute("account.setSigning", json!({"account":id,"key":key,"always":self.always})).is_ok() {
                    return true;
                }
                self.error = Some(Failure::Store);
            }
        } else {
            let record = current(app, &a);
            if let Some(r) = record
                && let Some(info) = r.chain.first().and_then(|d| import::certificate_info(d))
            {
                ui.collapsing(tl!("Certificate details"), |ui| {
                    details(ui, &info);
                    let trusted = enrollment::validate(&r.chain, &a.email, &r.point, &Anchors::new(&app.enrollment.store.roots), now()).is_some();
                    ui.label(if trusted { tl!("Trusted for mail") } else { tl!("Mail trust or validity check failed") });
                });
                if due(info.not_after, now()) {
                    ui.strong(tl!("Renewal due"));
                }
            }
            ui.label(tl!("Certificate authority"));
            ui.add(
                egui::TextEdit::singleline(&mut self.directory)
                    .hint_text("https://ca.example/acme/directory")
                    .char_limit(2000)
                    .desired_width(f32::INFINITY),
            );
            ui.label(tl!("The authority receives your primary email address and public keys. MailCraft checks recent Inbox subjects and reads possible challenges. You decide whether to reply."));
            ui.checkbox(&mut self.route, tl!("My administrator confirmed RFC 8823 outbound DKIM coverage."));
            let token = app.graph_tokens.get(&id).filter(|t| t.fresh_for(now(), 120) && t.email.eq_ignore_ascii_case(&a.email));
            let usable = !offline
                && token.is_some()
                && !app.enrollment.store.roots.is_empty()
                && self.route
                && self.directory.starts_with("https://")
                && app.enrollment.waiting.is_none();
            if offline {
                ui.weak(tl!("Connect and confirm this mailbox to enroll."));
            } else if token.is_none() {
                ui.weak(tl!("Run Send/Receive or sign in to Microsoft 365 first."));
            }
            let label = if record.is_some() { tl!("Renew certificate") } else { tl!("Get signing certificate") };
            if ui.add_enabled(usable, egui::Button::new(label)).clicked()
                && !app.driven
                && let (Some(host), Some(token)) = (host(app), token)
            {
                let cancel = Arc::new(AtomicBool::new(false));
                let job = Job::Issue {
                    account: Box::new(a),
                    directory: self.directory.clone(),
                    access: zeroize::Zeroizing::new(token.access.clone()),
                    cancel: cancel.clone(),
                };
                self.pending = Some(Pending { rx: host.start(job), cancel, confirm: None });
                self.error = None;
            }
            ui.separator();
            self.trust(app, ui);
        }
        ui.button(tl!("Close")).clicked() && !app.driven
    }
    fn trust(&mut self, app: &mut MailApp, ui: &mut Ui) {
        ui.strong(tl!("Trusted mail authorities"));
        if app.enrollment.waiting.is_some() {
            ui.spinner();
            return;
        }
        let mut job = None;
        for der in &app.enrollment.store.roots {
            if let Some(info) = import::certificate_info(der) {
                ui.collapsing(format!("{} · {}", info.name, info.fingerprint.get(..11).unwrap_or_default()), |ui| {
                    details(ui, &info);
                    if self.remove.as_ref() == Some(&info.fingerprint) {
                        if ui.button(tl!("Confirm removal")).clicked() {
                            job = Some(Job::Trust { der: der.clone(), add: false });
                        }
                    } else if ui.button(tl!("Remove")).clicked() {
                        self.remove = Some(info.fingerprint.clone());
                    }
                });
            }
        }
        if let Some(info) = &self.candidate {
            details(ui, info);
            ui.label(tl!("Enter the full SHA-256 fingerprint from an independent source. Trust applies to all mail accounts on this Mac."));
            ui.add(egui::TextEdit::singleline(&mut self.fingerprint).char_limit(128));
            let matches = self.fingerprint.replace([' ', ':'], "").eq_ignore_ascii_case(&info.fingerprint.replace(':', ""));
            if ui.add_enabled(matches, egui::Button::new(tl!("Trust for mail"))).clicked() {
                job = Some(Job::Trust { der: info.der.clone(), add: true });
            }
            if ui.button(tl!("Cancel import")).clicked() {
                self.candidate = None;
            }
        } else {
            ui.collapsing(tl!("Import a mail authority"), |ui| {
                ui.label(tl!("Paste one PEM certificate obtained separately from the enrollment service."));
                ui.add(egui::TextEdit::multiline(&mut self.pem).char_limit(65536).desired_rows(2));
                if ui.button(tl!("Inspect certificate")).clicked() {
                    self.candidate = enrollment::authority(self.pem.as_bytes(), now());
                    self.pem.clear();
                    self.fingerprint.clear();
                    self.error = self.candidate.is_none().then_some(Failure::Certificate);
                }
            });
        }
        if let Some(job) = job
            && !app.driven
        {
            app.enrollment.waiting = host(app).map(|h| h.start(job));
            self.candidate = None;
            self.remove = None;
        }
    }
}
pub(crate) fn button(app: &MailApp, ui: &mut Ui, id: u64) -> bool {
    let enabled = host(app).is_some() && app.session.mailbox.account(id).is_some_and(eligible);
    ui.add_enabled(enabled, egui::Button::new(tl!("Automatic certificate enrollment"))).clicked() && !app.driven
}

#[cfg(test)]
mod tests;
