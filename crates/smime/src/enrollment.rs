// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! RFC 8823 signing-only requests and acceptance policy. Private operations belong to the host.
use crate::{Anchors, cert::Cert, chain, import};
use const_oid::ObjectIdentifier;
use der::{
    Encode,
    asn1::{Any, BitString, Ia5String},
};
use mailcraft_charset::base64::STANDARD;
use spki::{AlgorithmIdentifierOwned, SubjectPublicKeyInfoOwned};
use x509_cert::{
    ext::{
        ToExtension,
        pkix::{KeyUsage, KeyUsages, SubjectAltName, name::GeneralName},
    },
    request::{CertReq, CertReqInfo, ExtensionReq},
};

fn public(point: &[u8]) -> Option<SubjectPublicKeyInfoOwned> {
    if point.len() != 65 || point.first() != Some(&4) {
        return None;
    }
    p256::ecdsa::VerifyingKey::from_sec1_bytes(point).ok()?;
    Some(SubjectPublicKeyInfoOwned {
        algorithm: AlgorithmIdentifierOwned {
            oid: ObjectIdentifier::new_unwrap("1.2.840.10045.2.1"),
            parameters: Some(Any::encode_from(&ObjectIdentifier::new_unwrap("1.2.840.10045.3.1.7")).ok()?),
        },
        subject_public_key: BitString::from_bytes(point).ok()?,
    })
}

pub fn csr(email: &str, point: &[u8], sign: impl FnOnce(&[u8]) -> Option<Vec<u8>>) -> Option<Vec<u8>> {
    if email.len() > 254 || email.contains('*') || !email.bytes().all(|b| b.is_ascii_graphic()) {
        return None;
    }
    let subject = Default::default();
    let san = SubjectAltName(vec![GeneralName::Rfc822Name(Ia5String::new(email).ok()?)]);
    let ku = KeyUsage(KeyUsages::DigitalSignature.into());
    let extensions = ExtensionReq(vec![(true, &san).to_extension(&subject, &[]).ok()?, (true, &ku).to_extension(&subject, &[]).ok()?]);
    let mut info = CertReqInfo { version: Default::default(), subject, public_key: public(point)?, attributes: Default::default() };
    info.attributes.insert(extensions.try_into().ok()?).ok()?;
    let signature = BitString::from_bytes(&sign(&info.to_der().ok()?)?).ok()?;
    let algorithm = AlgorithmIdentifierOwned { oid: ObjectIdentifier::new_unwrap("1.2.840.10045.4.3.2"), parameters: None };
    CertReq { info, algorithm, signature }.to_der().ok()
}

/// A single, independently supplied CA. Never derive anchors from the order response.
pub fn authority(bytes: &[u8], now: i64) -> Option<import::CertificateInfo> {
    if bytes.len() > 131072 || import::holds_private_key(bytes) {
        return None;
    }
    let ders = import::certificates_in(bytes);
    let [der] = ders.as_slice() else { return None };
    let ca = Cert::from_der(der)?;
    if !ca.is_ca() || !ca.may_vouch_for_mail() || !ca.valid_at(now) || ca.unknown_critical() {
        return None;
    }
    import::certificate_info(der)
}

/// RFC 8555 §9.1 strict PEM, leaf first. No explanatory text or skipped blocks.
pub fn chain_from_pem(bytes: &[u8]) -> Option<Vec<Vec<u8>>> {
    if bytes.len() > 262144 {
        return None;
    }
    let mut lines = std::str::from_utf8(bytes).ok()?.lines();
    let mut out = Vec::new();
    while let Some(begin) = lines.next() {
        if out.len() >= 10 || begin != "-----BEGIN CERTIFICATE-----" {
            return None;
        }
        let mut data = String::new();
        loop {
            let line = lines.next()?;
            if line == "-----END CERTIFICATE-----" {
                break;
            }
            if line.is_empty() || line.len() > 64 || !data.len().is_multiple_of(64) {
                return None;
            }
            data.push_str(line);
        }
        let der = STANDARD.decode(data).ok()?;
        let cert = Cert::from_der(&der)?;
        if cert.der() != der {
            return None;
        }
        out.push(der);
    }
    (!out.is_empty()).then_some(out)
}

pub fn validate(ders: &[Vec<u8>], email: &str, point: &[u8], roots: &Anchors, now: i64) -> Option<import::CertificateInfo> {
    if ders.len() > 10 {
        return None;
    }
    let (der, rest) = ders.split_first()?;
    let leaf = Cert::from_der(der)?;
    let tbs = leaf.certificate().tbs_certificate();
    let (_, san) = tbs.get_extension::<SubjectAltName>().ok()??;
    let (_, usage) = tbs.get_extension::<KeyUsage>().ok()??;
    if !matches!(san.0.as_slice(),[GeneralName::Rfc822Name(name)] if name.as_str()==email)
        || leaf.raw_addresses().iter().any(|a| a != email)
        || usage.0 != KeyUsages::DigitalSignature
        || leaf.public_key() != &public(point)?
        || !leaf.valid_at(now)
        || leaf.is_authority()
        || !leaf.for_email()
        || leaf.unknown_critical()
    {
        return None;
    }
    let pool = rest.iter().map(|d| Cert::from_der(d)).collect::<Option<Vec<_>>>()?;
    let mut budget = 64;
    chain::trust(&leaf, &pool, roots, now, &mut budget).ok()?;
    import::certificate_info(der)
}
