// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
use super::*;
use crate::fake::FakeHttp;
use der::{Decode, Encode};
use mailcraft_charset::base64::STANDARD;
use mailcraft_model::digital_signature::{Coverage, Verdict};
use mailcraft_smime::{self as smime, enrollment};
use mailcraft_time::now;
use p256::ecdsa::{
    Signature, SigningKey,
    signature::{Signer, hazmat::PrehashSigner},
};
use std::cell::Cell;

const ADDRESS: &str = "ada@lumen.example";
const FROM: &str = "ca@example.org";
const PART: &str = "AAECAwQFBgcICQoLDA0ODw==";
const SECOND: &str = "DGyRejmCefe7v4NfDGDKfA";
fn account() -> Account {
    Account { kind: AccountKind::Microsoft, email: ADDRESS.into(), ..Default::default() }
}
fn message() -> String {
    let date = mailcraft_time::format_rfc5322(now(), 0);
    format!("Received: from AM9PR01MB1234.eurprd01.prod.outlook.com by DB9PR01MB5678.eurprd01.prod.outlook.com with HTTPS; {date}
Authentication-Results: mx.microsoft.com 1; dkim=pass header.d=example.org
Received: from mail.example.org (192.0.2.10) by AM3PEPF0000A001.mail.protection.outlook.com (10.167.16.1) with Microsoft SMTP Server id 15.20.1 via Frontend Transport; {date}
DKIM-Signature: v=1; d=example.org; s=mail; b=AAAA; h=From:Sender:Reply-To:To:Cc:Subject:Date:In-Reply-To:References:Message-ID:Auto-Submitted:Content-Type:Content-Transfer-Encoding
From: {FROM}
Reply-To: verify@example.org
To: {ADDRESS}
Date: {date}
Subject: ACME: AAECAwQF
 BgcICQoLDA0ODw==
Message-ID: <abc@example.org>
Auto-Submitted: auto-generated; type=acme
X-MS-Exchange-Organization-MessageDirectionality: Incoming
X-MS-Exchange-Organization-AuthAs: Anonymous

").replace('\n',"\r\n")
}

#[test]
fn independent_vectors() {
    let point: Vec<u8> = std::iter::once(4).chain(0..64).collect();
    let thumb = hash(jwk(&point).unwrap());
    assert_eq!(thumb, "0r62zgBj277RicA3LnaBKQ5_9RCDIomrlbpWjO0QTG0");
    let m = email::read(message().as_bytes(), "id", &account(), FROM, now()).unwrap();
    assert_eq!(m.part, PART);
    let text = m.response(ADDRESS, SECOND, &thumb);
    assert!(text.contains("\r\nF62IR_v2X1JS7gclMSwlugDy12n9w4BnAi6Yu_44A_o\r\n"));
    assert!(!text.replace("\r\n", "").contains(['\r', '\n']));
    assert_eq!(email::subject("=?UTF-8?Q?ACME=3A_AAECAwQFBgcICQoLDA0ODw?=").as_deref(), Some("AAECAwQFBgcICQoLDA0ODw"));
    assert!(email::subject("=?ISO-8859-1?Q?ACME=3A_AAECAwQFBgcICQoLDA0ODw?=").is_none());
    for s in ["Re: ACME: ", "Fwd: ACME: ", "ACME:", "acme: "] {
        assert!(email::subject(&format!("{s}{PART}")).is_none())
    }
    assert!(email::subject("ACME: c2hvcnQ").is_none());
    let encoded = STANDARD.encode(format!("ACME: {PART} "));
    assert_eq!(email::subject(&format!("=?US-ASCII*en?B?{encoded}?=")).as_deref(), Some(PART));
}
#[test]
fn ignore_untrusted_or_ambiguous() {
    for (a, b) in [
        (FROM, "bob@example.org"),
        (ADDRESS, "bo@lumen.example"),
        ("dkim=pass", "dkim=fail"),
        ("h=From:", "h=From; h=From:"),
        ("h=From:", "H=From:"),
        ("d=example.org;", "d=other.example;"),
        ("Auto-Submitted:Content", "Content"),
        ("auto-generated", "no"),
        ("Subject: ", "To: bo@example.org\r\nSubject: "),
        ("Date: ", "Resent-From: ca@example.org\r\nDate: "),
        ("Reply-To: verify", "Reply-To: two@example.org,verify"),
        ("DKIM-Signature:", "Other:"),
    ] {
        assert!(email::read(message().replace(a, b).as_bytes(), "id", &account(), FROM, now()).is_none(), "{a}");
    }
}
struct TestOwner {
    key: SigningKey,
    sent: Cell<bool>,
    active: Cell<bool>,
}
fn key(n: u8) -> SigningKey {
    SigningKey::from_slice(&[n; 32]).unwrap()
}
fn owner() -> TestOwner {
    TestOwner { key: key(7), sent: Cell::new(false), active: Cell::new(true) }
}
impl Owner for TestOwner {
    fn public(&self) -> Result<Vec<u8>> {
        Ok(self.key.verifying_key().to_sec1_bytes().to_vec())
    }
    fn sign(&self, input: &[u8]) -> Result<[u8; 64]> {
        let sig: Signature = self.key.sign(input);
        Ok(sig.to_bytes().into())
    }
    fn active(&self) -> bool {
        self.active.get()
    }
    fn approve(&self, to: &str, id: &str) -> Result<()> {
        assert_eq!(to, "verify@example.org");
        assert!(!id.contains(PART));
        if self.sent.replace(true) {
            return Err(Cancelled);
        }
        Ok(())
    }
}
fn answer(status: u16, headers: &str, body: &str) -> Vec<u8> {
    format!("HTTP/1.1 {status} Test\r\nContent-Length: {}\r\nConnection: close\r\n{headers}\r\n{body}", body.len()).into_bytes()
}
fn graph(status: u16) -> FakeHttp {
    FakeHttp::start(move |_, req| {
        if req.starts_with("GET /v1.0/me/mailFolders/") {
            return answer(
                200,
                "",
                &json!({"value":[{"id":"id","subject":format!("ACME: {PART}"),"receivedDateTime":mailcraft_time::format_iso_utc(now())}]})
                    .to_string(),
            );
        }
        if req.starts_with("GET /v1.0/me/messages/id/$value") {
            return answer(200, "", &message());
        }
        assert!(req.starts_with("POST /v1.0/me/sendMail "));
        if status == 0 {
            return vec![];
        }
        answer(status, "", "")
    })
}
fn ca(pem: String) -> FakeHttp {
    FakeHttp::start(move |n, request| {
        let host = request.lines().find_map(|l| l.strip_prefix("Host: ")).unwrap();
        let base = format!("http://{host}");
        let url = |path: &str| format!("{base}/{path}");
        let identifier = json!({"type":"email","value":ADDRESS});
        let challenge = json!({"type":"email-reply-00","from":FROM,"token":SECOND,"status":if n==7 && pem!="unvalidated" {"valid"}else{"pending"},"url":url("challenge")});
        let order = |status: &str| json!({"status":status,"identifiers":[identifier],"authorizations":[url("auth")],"finalize":url("final"),"certificate":url("cert")});
        let nonce = format!("Replay-Nonce: {}\r\n", B64.encode(n.to_be_bytes()));
        let path = request.split_whitespace().nth(1).unwrap();
        if path == "/dir" {
            return answer(200, "", &json!({"newAccount":url("account"),"newOrder":url("order"),"newNonce":url("nonce")}).to_string());
        }
        if path == "/nonce" {
            return answer(204, &nonce, "");
        }
        assert!(!request.contains("Authorization:"));
        let body: Value = serde_json::from_str(request.split_once("\r\n\r\n").unwrap().1).unwrap();
        let protected = field(&body, "protected").unwrap();
        let payload = body["payload"].as_str().unwrap();
        let header: Value = serde_json::from_slice(&B64.decode(protected).unwrap()).unwrap();
        assert_eq!(header["url"], format!("{base}{path}"));
        assert_eq!(header["nonce"], B64.encode((n - 1).to_be_bytes()));
        assert_eq!(header.get("jwk").is_some(), path == "/account");
        if path != "/account" {
            assert_eq!(header["kid"], url("kid"))
        }
        ring::signature::UnparsedPublicKey::new(&ring::signature::ECDSA_P256_SHA256_FIXED, owner().public().unwrap())
            .verify(format!("{protected}.{payload}").as_bytes(), &B64.decode(field(&body, "signature").unwrap()).unwrap())
            .unwrap();
        let (code, location, obj) = match (path, n) {
            ("/account", 2) => return answer(400, &nonce, r#"{"type":"urn:ietf:params:acme:error:badNonce"}"#),
            ("/account", 3) => (201, "kid", json!({"status":"valid"})),
            ("/order", 4) => (201, "order/1", order("pending")),
            ("/auth", 5 | 7) => {
                assert_eq!(payload, "");
                (200, "", json!({"identifier":identifier,"challenges":[challenge],"status":if n==5{"pending"}else{"valid"}}))
            }
            ("/challenge", 6) => {
                assert_eq!(B64.decode(payload).unwrap(), b"{}");
                (200, "", challenge)
            }
            ("/order/1", 8) => (200, "", order("ready")),
            ("/final", 9) => (200, "", order("processing")),
            ("/order/1", 10) => (200, "", order("valid")),
            ("/cert", 11) => return answer(200, "Content-Type: application/pem-certificate-chain\r\n", &pem),
            _ => return answer(400, "", ""),
        };
        answer(code, &format!("{nonce}Location: {}\r\n", url(location)), &obj.to_string())
    })
}

#[test]
fn no_retry_after_send_or_replay() {
    for (status, expected) in [(403, Rejected), (429, RateLimit), (0, Uncertain), (503, Uncertain)] {
        let server = ca(String::new());
        let graph = graph(status);
        let signer = owner();
        let attempt = || run(&server.url("/dir"), &account(), "test", b"csr", &signer, &graph.url("/"));
        assert_eq!(attempt(), Err(expected));
        assert_eq!(graph.asked(), 3);
        assert_eq!(server.asked(), 6);
        assert!(signer.approve("verify@example.org", "id").is_err());
    }
}

#[test]
fn accepted_send_cannot_finalize_an_unvalidated_challenge() {
    let server = ca("unvalidated".into());
    let graph = graph(202);
    assert_eq!(run(&server.url("/dir"), &account(), "test", b"csr", &owner(), &graph.url("/")), Err(Validation));
    assert_eq!(graph.asked(), 3);
    assert_eq!(server.asked(), 8);
}

#[test]
fn fail_closed() {
    let o = owner();
    for (code, error) in [(429, RateLimit), (302, Order)] {
        let fake = FakeHttp::answering(answer(code, "Location: https://elsewhere.example/\r\n", ""));
        assert_eq!(run(&fake.url("/"), &account(), "test", b"csr", &o, ""), Err(error));
        assert_eq!(fake.asked(), 1);
    }
    let server = FakeHttp::answering(answer(204, "Replay-Nonce: bad==\r\n", ""));
    let mut client = Client {
        origin: endpoint(&server.url("/")).unwrap(),
        nonce_url: server.url("/"),
        owner: &o,
        jwk: jwk(&o.public().unwrap()).unwrap(),
        nonce: None,
        kid: None,
        began: Instant::now(),
    };
    assert_eq!(client.post(&server.url("/"), None, false), Err(Nonce));
    assert_eq!(client.post("https://example.org/", None, false), Err(Origin));
    assert_eq!(delay(Some("1234")), Err(RateLimit));
    o.active.set(false);
    assert_eq!(client.check(), Err(Cancelled));
    assert!(!directory_allowed("http://127.0.0.1/"));
    assert!(!directory_allowed("https://user@example.org/"));
}

#[test]
fn enrollment_and_detached_verification() {
    let signer = key(8);
    let point = signer.verifying_key().to_sec1_bytes();
    let csr = enrollment::csr(ADDRESS, &point, |input| {
        let sig: Signature = signer.sign(input);
        Some(sig.to_der().as_bytes().to_vec())
    })
    .unwrap();
    let decoded = x509_cert::request::CertReq::from_der(&csr).unwrap();
    ring::signature::UnparsedPublicKey::new(&ring::signature::ECDSA_P256_SHA256_ASN1, &point)
        .verify(&decoded.info.to_der().unwrap(), decoded.signature.as_bytes().unwrap())
        .unwrap();
    assert_eq!(decoded.info.public_key.subject_public_key.as_bytes().unwrap(), point.as_ref());
    struct Public(Vec<u8>);
    impl rcgen::PublicKeyData for Public {
        fn der_bytes(&self) -> &[u8] {
            &self.0
        }
        fn algorithm(&self) -> &'static rcgen::SignatureAlgorithm {
            &rcgen::PKCS_ECDSA_P256_SHA256
        }
    }
    let mut root = rcgen::CertificateParams::new(vec![]).unwrap();
    root.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    let root_key = rcgen::KeyPair::generate().unwrap();
    let root_der = root.self_signed(&root_key).unwrap().der().to_vec();
    let anchors = smime::Anchors::new([&root_der]);
    let issuer = rcgen::Issuer::new(root, &root_key);
    let mut leaf = rcgen::CertificateParams::new(vec![]).unwrap();
    leaf.distinguished_name = rcgen::DistinguishedName::new();
    leaf.subject_alt_names = vec![rcgen::SanType::Rfc822Name(ADDRESS.try_into().unwrap())];
    leaf.key_usages = vec![rcgen::KeyUsagePurpose::DigitalSignature];
    leaf.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::EmailProtection];
    let cert = leaf.signed_by(&Public(point.to_vec()), &issuer).unwrap();
    let encoded = STANDARD.encode(cert.der());
    let lines = encoded.as_bytes().chunks(64).map(|l| std::str::from_utf8(l).unwrap()).collect::<Vec<_>>().join("\n");
    let ca = ca(format!("-----BEGIN CERTIFICATE-----\n{lines}\n-----END CERTIFICATE-----\n"));
    let graph = graph(202);
    let issued = run(&ca.url("/dir"), &account(), "test", &csr, &owner(), &graph.url("/")).unwrap();
    // Inspect the actual JWS payload that reached the authority.
    let finalize = ca.request(9);
    let jws: Value = serde_json::from_str(finalize.split_once("\r\n\r\n").unwrap().1).unwrap();
    let payload: Value = serde_json::from_slice(&B64.decode(jws["payload"].as_str().unwrap()).unwrap()).unwrap();
    assert_eq!(payload, json!({"csr":B64.encode(&csr)}));
    check_signing_request(&decoded);
    let sent = graph.request(2);
    let mime = String::from_utf8(STANDARD.decode(sent.split_once("\r\n\r\n").unwrap().1).unwrap()).unwrap();
    assert!(mime.contains("To: verify@example.org\r\nIn-Reply-To: <abc@example.org>"));
    assert!(mime.contains(&format!("From: {ADDRESS}\r\n")));
    assert!(mime.contains(&format!("Subject: Re: ACME: {PART}\r\n")));
    let account_request = ca.request(3);
    let jws: Value = serde_json::from_str(account_request.split_once("\r\n\r\n").unwrap().1).unwrap();
    let header: Value = serde_json::from_slice(&B64.decode(jws["protected"].as_str().unwrap()).unwrap()).unwrap();
    let thumb = hash(header["jwk"].to_string());
    let expected = hash(format!("{PART}{SECOND}.{thumb}"));
    assert_eq!(mime.split_once("\r\n\r\n").unwrap().1, format!("-----BEGIN ACME RESPONSE-----\r\n{expected}\r\n-----END ACME RESPONSE-----\r\n"));
    let chain = enrollment::chain_from_pem(&issued).unwrap();
    assert!(enrollment::validate(&chain, ADDRESS, &point, &smime::Anchors::new(Vec::<Vec<u8>>::new()), now()).is_none());
    assert!(enrollment::validate(&chain, "other@example.org", &point, &anchors, now()).is_none());
    assert!(enrollment::validate(&chain, ADDRESS, &owner().public().unwrap(), &anchors, now()).is_none());
    assert!(enrollment::validate(&chain, ADDRESS, &point, &anchors, 253402300799).is_none());
    leaf.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth];
    let wrong = leaf.signed_by(&Public(point.to_vec()), &issuer).unwrap();
    assert!(enrollment::validate(&[wrong.der().to_vec()], ADDRESS, &point, &anchors, now()).is_none());
    let identity = enrollment::validate(&chain, ADDRESS, &point, &anchors, now()).unwrap();
    let content = b"Content-Type: text/plain\r\n\r\nHello Bob\r\n";
    let request = smime::SignRequest {
        certificate: &identity.der,
        content,
        chain: &[],
        digest: smime::DigestAlgorithm::Sha256,
        scheme: smime::SignatureScheme::Ecdsa,
        signing_time: now(),
    };
    let signature = smime::sign(&request, |digest| {
        let sig: Signature = signer.sign_prehash(digest).unwrap();
        Ok::<_, &str>(sig.to_der().as_bytes().to_vec())
    })
    .unwrap();
    let recipient = smime::Context { anchors: &smime::Anchors::new([root_der]), from: ADDRESS, now: now(), known: &[], coverage: Coverage::Whole };
    assert_eq!(smime::check(smime::Signed::Detached { content, signature: &signature }, &recipient).unwrap().signature.verdict, Verdict::Verified);
}
proptest::proptest! {
    #[test]
    fn hostile_protocol(data in proptest::collection::vec(proptest::num::u8::ANY,0..4096)){
        let _=email::read(&data,"id",&account(),FROM,0);
        let _=email::subject(&String::from_utf8_lossy(&data));
        let _=enrollment::chain_from_pem(&data);
    }
}

#[test]
fn an_incomplete_or_inconsistent_inbox_never_prompts_or_sends() {
    for (case, expected) in [
        ("different subject", Validation),
        ("incomplete page", Validation),
        ("duplicate", Validation),
        ("unreadable second candidate", Graph),
        ("rate limited", RateLimit),
    ] {
        let server = ca(String::new());
        let graph = FakeHttp::start(move |_, req| {
            if req.starts_with("GET /v1.0/me/mailFolders/") {
                let received = mailcraft_time::format_iso_utc(now());
                let item = |id: &str| json!({"id":id, "subject":format!("ACME: {PART}"), "receivedDateTime":received});
                let list = match case {
                    "incomplete page" => json!({"value":[item("one")], "@odata.nextLink":"https://other.example/next"}),
                    "different subject" => json!({"value":[item("one")]}),
                    _ => json!({"value":[item("one"),item("two")]}),
                };
                return answer(200, "", &list.to_string());
            }
            if req.starts_with("GET /v1.0/me/messages/one/$value") {
                let raw = if case == "different subject" { message().replace("AAECAwQF", "BAECAwQF") } else { message() };
                return answer(200, "", &raw);
            }
            if req.starts_with("GET /v1.0/me/messages/two/$value") {
                return match case {
                    "rate limited" => answer(429, "", ""),
                    "duplicate" => answer(200, "", &message()),
                    _ => answer(503, "", ""),
                };
            }
            answer(202, "", "")
        });
        let signer = owner();
        let result = run(&server.url("/dir"), &account(), "test", b"csr", &signer, &graph.url("/"));
        assert!(!signer.sent.get(), "asked for approval despite {case}");
        assert_eq!(result, Err(expected), "{case}");
        assert_eq!(server.asked(), 6, "no acknowledgment for {case}");
    }
}

fn check_signing_request(csr: &x509_cert::request::CertReq) {
    use x509_cert::ext::pkix::{KeyUsage, KeyUsages, SubjectAltName, name::GeneralName};
    let attrs = &csr.info.attributes;
    assert_eq!(attrs.len(), 1);
    let attribute = attrs.iter().next().unwrap();
    assert_eq!(attribute.oid.to_string(), "1.2.840.113549.1.9.14");
    assert_eq!(attribute.values.len(), 1);
    let extensions = attribute.values.iter().next().unwrap().decode_as::<x509_cert::ext::Extensions>().unwrap();
    assert_eq!(extensions.len(), 2);
    let ext = |oid| extensions.iter().find(|e| e.extn_id.to_string() == oid).unwrap();
    let san = SubjectAltName::from_der(ext("2.5.29.17").extn_value.as_bytes()).unwrap();
    assert!(matches!(san.0.as_slice(), [GeneralName::Rfc822Name(addr)] if addr.as_str() == ADDRESS));
    let usage = KeyUsage::from_der(ext("2.5.29.15").extn_value.as_bytes()).unwrap();
    assert_eq!(usage.0, KeyUsages::DigitalSignature);
}

#[test]
fn fuzz_seeds_reach_the_verified_challenge_and_paged_inbox_paths() {
    let raw = include_bytes!("../../../../fuzz/seeds/acme/challenge.eml");
    let mut page: Value = serde_json::from_slice(include_bytes!("../../../../fuzz/seeds/acme/inbox.json")).unwrap();
    let since = mailcraft_time::iso_to_timestamp("2020-12-05T09:08:55Z", 0).unwrap();
    let candidate = email::read(raw, "id", &account(), FROM, since).unwrap();
    assert_eq!(candidate.part, PART);
    page["@odata.nextLink"] = json!("https://other.example/next");
    let mut old = page["value"][0].clone();
    old["receivedDateTime"] = json!("2020-12-05T09:08:54Z");
    page["value"].as_array_mut().unwrap().push(old);
    assert_eq!(email::candidates(&page, since).unwrap(), [("id", candidate.part)]);
    page["value"].as_array_mut().unwrap().reverse();
    assert_eq!(email::candidates(&page, since), Err(Validation));
}
