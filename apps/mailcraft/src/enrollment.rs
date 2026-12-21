// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! macOS owner jobs. Only public points, certificate requests and signatures leave Keychain.
//! No issuer-supplied authority is added to the certificate store.
use mailcraft_net::acme::{self, Error, Owner};
use mailcraft_smime::{Anchors, enrollment, import::CertificateInfo};
use mailcraft_time::now;
use mailcraft_ui_egui::enrollment::{Enrollment, Event, Failure, Job, Record, Store};
use security_framework::{
    certificate::SecCertificate,
    item::{AddRef, ItemAddOptions, ItemAddValue, ItemClass, ItemSearchOptions, KeyClass, Limit, Location, Reference, SearchResult},
    key::{Algorithm, GenerateKeyOptions, KeyType, SecKey},
    os::macos::keychain::SecKeychain,
    passwords::{get_generic_password, set_generic_password},
};
use sha2::{Digest, Sha256};
use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
    mpsc::{self, Receiver, Sender},
};
use std::time::Duration;

const SERVICE: &str = "MailCraft S/MIME enrollment";
const DATA: &str = "Mail authorities and certificates";
const MISSING: i32 = -25300;
// Cached public chains avoid extra Keychain requests for manually imported signers.
static CHAINS: Mutex<Vec<Vec<Vec<u8>>>> = Mutex::new(Vec::new());
static BUSY: Mutex<()> = Mutex::new(());
type Result<T> = std::result::Result<T, Failure>;

fn load() -> Result<Store> {
    match get_generic_password(SERVICE, DATA) {
        Ok(bytes) if bytes.len() <= 2_000_000 => {
            let store: Store = serde_json::from_slice(&bytes).map_err(|_| Failure::Store)?;
            if store.roots.len() > 16 || store.issued.len() > 64 {
                return Err(Failure::Store);
            }
            Ok(store)
        }
        Err(e) if e.code() == MISSING => Ok(Store::default()),
        _ => Err(Failure::Store),
    }
}
fn save(store: &Store) -> Result<()> {
    let bytes = serde_json::to_vec(store).map_err(|_| Failure::Store)?;
    if bytes.len() > 2_000_000 {
        return Err(Failure::Store);
    }
    set_generic_password(SERVICE, DATA, &bytes).map_err(|_| Failure::Store)
}
/// Only for carrying intermediates with signatures. They confer no trust.
pub(crate) fn intermediates(leaf: &[u8]) -> Vec<Vec<u8>> {
    let Ok(chains) = CHAINS.lock() else { return Vec::new() };
    chains
        .iter()
        .find(|chain| chain.first().is_some_and(|d| d == leaf))
        .map(|chain| chain.iter().skip(1).take(9).cloned().collect())
        .unwrap_or_default()
}
fn generate(label: &str) -> Result<SecKey> {
    let mut options = GenerateKeyOptions::default();
    options.set_key_type(KeyType::ec_sec_prime_random()).set_size_in_bits(256).set_label(label).set_location(Location::DefaultFileKeychain);
    SecKey::new(&options).map_err(|_| Failure::Store)
}
fn account_key(directory: &str, email: &str) -> Result<SecKey> {
    let label = format!("MailCraft ACME {}", crate::key_holders::certificate::hex(&Sha256::digest(format!("{directory}\n{email}"))));
    match ItemSearchOptions::new().class(ItemClass::key()).key_class(KeyClass::private()).label(&label).load_refs(true).limit(Limit::Max(2)).search()
    {
        Ok(items) => match items.as_slice() {
            [SearchResult::Ref(Reference::Key(k))] => Ok(k.clone()),
            _ => Err(Failure::Store),
        },
        Err(e) if e.code() == MISSING => generate(&label),
        _ => Err(Failure::Store),
    }
}
fn public(key: &SecKey) -> Option<Vec<u8>> {
    Some(key.public_key()?.external_representation()?.to_vec())
}
fn sign(key: &SecKey, input: &[u8]) -> Option<Vec<u8>> {
    key.create_signature(Algorithm::ECDSASignatureDigestX962SHA256, &Sha256::digest(input)).ok()
}
struct Session<'a> {
    key: SecKey,
    cancel: &'a AtomicBool,
    events: &'a Sender<Event>,
}
impl Owner for Session<'_> {
    fn public(&self) -> std::result::Result<Vec<u8>, Error> {
        public(&self.key).ok_or(Error::Key)
    }
    fn active(&self) -> bool {
        !self.cancel.load(Ordering::Acquire)
    }
    fn sign(&self, input: &[u8]) -> std::result::Result<[u8; 64], Error> {
        let der = sign(&self.key, input).ok_or(Error::Key)?;
        Ok(p256::ecdsa::Signature::from_der(&der).map_err(|_| Error::Key)?.to_bytes().into())
    }
    fn approve(&self, to: &str, replay_id: &str) -> std::result::Result<(), Error> {
        let name = format!("Consumed {replay_id}");
        if !matches!(get_generic_password(SERVICE,&name),Err(e) if e.code()==MISSING) {
            return Err(Error::Validation);
        }
        let (tx, rx) = mpsc::channel();
        self.events.send(Event::Confirm(to.into(), tx)).map_err(|_| Error::Cancelled)?;
        rx.recv_timeout(Duration::from_secs(180)).map_err(|_| Error::Cancelled)?;
        if !self.active() {
            return Err(Error::Cancelled);
        }
        // Commit before send, even if the reply is subsequently lost or MailCraft exits.
        // Add only. Two processes can both have seen MISSING before the owner answered.
        SecKeychain::default().and_then(|chain| chain.add_generic_password(SERVICE, &name, b"1")).map_err(|_| Error::Key)
    }
}

fn failure(e: Error) -> Failure {
    match e {
        Error::Graph | Error::Rejected => Failure::Delivery,
        Error::Uncertain => Failure::Uncertain,
        Error::Network | Error::Timeout => Failure::Network,
        Error::RateLimit => Failure::Rate,
        Error::Validation => Failure::Validation,
        Error::Terms => Failure::Terms,
        Error::Key => Failure::Store,
        Error::Cancelled => Failure::Cancelled,
        _ => Failure::Invalid,
    }
}

struct PendingKey {
    key: SecKey,
    keep: bool,
}
impl Drop for PendingKey {
    fn drop(&mut self) {
        if !self.keep {
            let _ = self.key.delete();
        }
    }
}

fn work(job: Job, events: &Sender<Event>) -> Result<(Store, Option<CertificateInfo>)> {
    let _guard = BUSY.try_lock().map_err(|_| Failure::Store)?;
    let mut store = load()?;
    match job {
        Job::Inspect => return Ok((store, None)),
        Job::Trust { der, add } => {
            store.roots.retain(|r| r != &der);
            if add {
                if store.roots.len() >= 16 || enrollment::authority(&der, now()).is_none() {
                    return Err(Failure::Certificate);
                }
                store.roots.push(der);
            }
            save(&store)?;
        }
        Job::Issue { account, directory, access, cancel } => {
            if !acme::directory_allowed(&directory) || store.roots.is_empty() || store.issued.len() >= 64 {
                return Err(Failure::Invalid);
            }
            let email = &account.email;
            let session = Session { key: account_key(&directory, email)?, cancel: &cancel, events };
            if !session.active() {
                return Err(Failure::Cancelled);
            }
            let mut pending = PendingKey { key: generate("MailCraft S/MIME signing")?, keep: false };
            let point = public(&pending.key).ok_or(Failure::Store)?;
            if session.public().map_err(failure)? == point {
                return Err(Failure::Store);
            }
            let csr = enrollment::csr(email, &point, |data| sign(&pending.key, data)).ok_or(Failure::Store)?;
            let pem = acme::issue(&directory, &account, &access, &csr, &session).map_err(failure)?;
            let chain = enrollment::chain_from_pem(&pem).ok_or(Failure::Certificate)?;
            let info = enrollment::validate(&chain, email, &point, &Anchors::new(&store.roots), now()).ok_or(Failure::Certificate)?;
            if !session.active() {
                return Err(Failure::Cancelled);
            }
            let certificate = SecCertificate::from_der(&info.der).map_err(|_| Failure::Certificate)?;
            ItemAddOptions::new(ItemAddValue::Ref(AddRef::Certificate(certificate)))
                .set_location(Location::DefaultFileKeychain)
                .add()
                .map_err(|_| Failure::Store)?;
            pending.keep = true;
            // Confirm that the ordinary signing path can actually find the new identity.
            if !crate::key_holders::macos_keychain::certificates()
                .map_err(|_| Failure::Store)?
                .iter()
                .any(|c| c.der == info.der && c.can_sign && c.in_date)
            {
                return Err(Failure::Store);
            }
            store.issued.push(Record { directory, email: email.clone(), chain, point });
            save(&store)?;
            return Ok((store, Some(info)));
        }
    }
    Ok((store, None))
}
impl Enrollment for crate::signing::Host {
    fn start(&self, job: Job) -> Receiver<Event> {
        let (tx, rx) = mpsc::channel();
        let _ = std::thread::Builder::new().name("Mail certificate".into()).spawn(move || {
            let event = match work(job, &tx) {
                Ok((s, c)) => {
                    if let Ok(mut chains) = CHAINS.lock() {
                        *chains = s.issued.iter().map(|record| record.chain.clone()).collect();
                    }
                    Event::Finished(s, c)
                }
                Err(e) => Event::Failed(e),
            };
            let _ = tx.send(event);
        });
        rx
    }
}

#[cfg(test)]
mod tests;
