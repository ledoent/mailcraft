// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Only temporary SecKeys without a storage location. No login keychain items.
use super::*;
use ring::signature::{ECDSA_P256_SHA256_FIXED, UnparsedPublicKey};

fn temporary() -> SecKey {
    let mut options = GenerateKeyOptions::default();
    options.set_key_type(KeyType::ec_sec_prime_random()).set_size_in_bits(256);
    SecKey::new(&options).unwrap()
}

#[test]
fn separate_nonpersistent_keys_for_jws_and_csr() {
    let (tx, _) = mpsc::channel();
    let cancel = AtomicBool::new(false);
    let account = Session { key: temporary(), events: &tx, cancel: &cancel };
    let signer = temporary();
    let point = public(&signer).unwrap();
    let input = b"protected.payload";
    let sig = account.sign(input).unwrap();
    UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, account.public().unwrap()).verify(input, &sig).unwrap();
    assert!(UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, &point).verify(input, &sig).is_err());
    assert!(enrollment::csr("ada@example.org", &point, |data| sign(&signer, data)).is_some());
}
