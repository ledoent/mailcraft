// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! RFC 8555 and RFC 8823. One synchronous job per owner request, off the window thread.
//! Opaque errors only. Never forward a CA response body, nonce or protocol URL to the UI.
use crate::http::{self, Reply, Request, Url};
use mailcraft_charset::base64::URL_SAFE_NO_PAD as B64;
use mailcraft_model::{Account, AccountKind};
use serde_json::{Value, json};
use std::time::{Duration, Instant};
mod email;
#[cfg(test)]
mod tests;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Origin,
    Network,
    Nonce,
    RateLimit,
    Order,
    Validation,
    Key,
    Graph,
    Rejected,
    Uncertain,
    Cancelled,
    Timeout,
    Terms,
}
use Error::*;
type Result<T> = std::result::Result<T, Error>;

/// Implemented only by the desktop host. Sign the JWS input with ES256, returning raw r || s.
pub trait Owner {
    fn public(&self) -> Result<Vec<u8>>;
    fn sign(&self, input: &[u8]) -> Result<[u8; 64]>;
    fn active(&self) -> bool;
    /// Show the actual destination and durably consume the challenge before allowing one send.
    fn approve(&self, to: &str, replay_id: &str) -> Result<()>;
}

fn hash(bytes: impl AsRef<[u8]>) -> String {
    B64.encode(ring::digest::digest(&ring::digest::SHA256, bytes.as_ref()))
}

fn jwk(point: &[u8]) -> Result<String> {
    if point.len() != 65 || point.first() != Some(&4) {
        return Err(Key);
    }
    let x = B64.encode(point.get(1..33).ok_or(Key)?);
    let y = B64.encode(point.get(33..).ok_or(Key)?);
    // RFC 7638 lexical order. Both coordinates have exactly 32 bytes, even for x or y < 2^248.
    Ok(format!(r#"{{"crv":"P-256","kty":"EC","x":"{x}","y":"{y}"}}"#))
}
fn object(reply: &Reply) -> Result<Value> {
    serde_json::from_slice(&reply.body).map_err(|_| Invalid)
}
fn field<'a>(v: &'a Value, key: &str) -> Result<&'a str> {
    v.get(key).and_then(Value::as_str).filter(|s| !s.is_empty()).ok_or(Invalid)
}
fn endpoint(url: &str) -> Result<Url> {
    let parsed = Url::parse(url).map_err(|_| Origin)?;
    if url.trim() != url || url.contains('\\') || !parsed.secure && !cfg!(test) {
        return Err(Origin);
    }
    Ok(parsed)
}
pub fn directory_allowed(url: &str) -> bool {
    url.starts_with("https://") && endpoint(url).is_ok()
}

struct Client<'a> {
    owner: &'a dyn Owner,
    origin: Url,
    nonce_url: String,
    nonce: Option<String>,
    kid: Option<String>,
    jwk: String,
    began: Instant,
}

impl Client<'_> {
    fn check(&self) -> Result<()> {
        if !self.owner.active() {
            return Err(Cancelled);
        }
        if self.began.elapsed() > Duration::from_secs(600) {
            return Err(Timeout);
        }
        Ok(())
    }
    fn url(&self, url: &str) -> Result<Url> {
        let parsed = endpoint(url)?;
        if !parsed.same_server(&self.origin) {
            return Err(Origin);
        }
        Ok(parsed)
    }
    fn request(&mut self, url: &str, body: Option<&[u8]>, pem: bool) -> Result<Reply> {
        self.check()?;
        let req = Request {
            method: if body.is_some() { "POST" } else { "GET" },
            body,
            headers: &[
                ("Accept", if pem { "application/pem-certificate-chain" } else { "application/json" }),
                ("Content-Type", "application/jose+json"),
            ],
            patience: Duration::from_secs(15),
            max_body: if pem { 262144 } else { 65536 },
        };
        let reply = http::request(&self.url(url)?, &req).map_err(|_| Network)?;
        if reply.status == 429 || reply.status == 503 {
            return Err(RateLimit);
        }
        self.nonce = reply.replay_nonce.clone().filter(|s| !s.is_empty() && B64.decode(s).is_ok());
        Ok(reply)
    }
    fn post(&mut self, url: &str, value: Option<Value>, pem: bool) -> Result<Reply> {
        self.url(url)?;
        let payload = value.map(|v| B64.encode(v.to_string())).unwrap_or_default();
        for attempt in 0..2 {
            self.check()?;
            if self.nonce.is_none() {
                let nonce_url = self.nonce_url.clone();
                if self.request(&nonce_url, None, false)?.status != 204 {
                    return Err(Nonce);
                }
            }
            let nonce = self.nonce.take().ok_or(Nonce)?;
            let mut header = json!({"alg":"ES256","url":url,"nonce":nonce});
            if let Some(kid) = &self.kid {
                header["kid"] = json!(kid)
            } else {
                header["jwk"] = serde_json::from_str(&self.jwk).map_err(|_| Key)?
            }
            let protected = B64.encode(header.to_string());
            let sig = self.owner.sign(format!("{protected}.{payload}").as_bytes())?;
            let jws = json!({"protected":protected,"payload":payload,"signature":B64.encode(sig)}).to_string();
            let reply = self.request(url, Some(jws.as_bytes()), pem)?;
            if self.nonce.as_ref() == Some(&nonce) {
                return Err(Nonce);
            }
            if matches!(reply.status, 200 | 201) {
                return Ok(reply);
            }
            let problem = object(&reply).ok();
            match problem.as_ref().and_then(|p| p.get("type")).and_then(Value::as_str) {
                Some("urn:ietf:params:acme:error:badNonce") if attempt == 0 && self.nonce.is_some() => continue,
                Some("urn:ietf:params:acme:error:badNonce") => return Err(Nonce),
                Some("urn:ietf:params:acme:error:rateLimited") => return Err(RateLimit),
                _ => return Err(Order),
            }
        }
        Err(Nonce)
    }
    fn pause(&self, reply: &Reply) -> Result<()> {
        let seconds = delay(reply.retry_after.as_deref())?;
        if !cfg!(test) {
            for _ in 0..seconds {
                self.check()?;
                std::thread::sleep(Duration::from_secs(1));
            }
        }
        Ok(())
    }
    fn location(&self, reply: &Reply) -> Result<String> {
        let url = reply.location.as_deref().ok_or(Invalid)?;
        self.url(url)?;
        Ok(url.to_owned())
    }
}
fn delay(value: Option<&str>) -> Result<u64> {
    let Some(text) = value else { return Ok(3) };
    let seconds = text
        .parse::<u64>()
        .ok()
        .or_else(|| mailcraft_dav::status::http_date(text).map(|t| t.saturating_sub(mailcraft_time::now()).max(0) as u64))
        .ok_or(RateLimit)?;
    if seconds > 60 {
        return Err(RateLimit);
    }
    Ok(seconds.max(2))
}

struct OrderInfo {
    url: String,
    auth: String,
    finalize: String,
    identifier: Value,
}
impl OrderInfo {
    fn status<'a>(&self, v: &'a Value) -> Result<&'a str> {
        if v.get("identifiers") != Some(&json!([self.identifier]))
            || v.get("authorizations") != Some(&json!([self.auth]))
            || field(v, "finalize")? != self.finalize
        {
            return Err(Order);
        }
        field(v, "status")
    }
    fn authorization<'a>(&self, v: &'a Value) -> Result<&'a str> {
        if v.get("identifier") != Some(&self.identifier) || v.get("wildcard").is_some_and(|b| b != false) {
            return Err(Order);
        }
        field(v, "status")
    }
}

/// A directory requiring a legal agreement is refused. This pilot cannot accept terms for an owner.
pub fn issue(directory: &str, account: &Account, access: &str, csr: &[u8], owner: &dyn Owner) -> Result<Vec<u8>> {
    if !directory_allowed(directory) {
        return Err(Origin);
    }
    run(directory, account, access, csr, owner, &crate::graph::graph_base())
}
fn run(directory: &str, account: &Account, access: &str, csr: &[u8], owner: &dyn Owner, graph: &str) -> Result<Vec<u8>> {
    let address = &account.email;
    if account.kind != AccountKind::Microsoft
        || account.is_shared()
        || account.is_archive()
        || !email::address(address)
        || csr.is_empty()
        || csr.len() > 4096
    {
        return Err(Invalid);
    }
    let mut ca = Client {
        origin: endpoint(directory)?,
        owner,
        jwk: jwk(&owner.public()?)?,
        nonce_url: String::new(),
        nonce: None,
        kid: None,
        began: Instant::now(),
    };
    let directory = ca.request(directory, None, false)?;
    if directory.status != 200 {
        return Err(Order);
    }
    let dir = object(&directory)?;
    if dir.pointer("/meta/termsOfService").is_some() {
        return Err(Terms);
    }
    ca.nonce_url = field(&dir, "newNonce")?.to_owned();
    ca.url(&ca.nonce_url)?;
    let registration = ca.post(field(&dir, "newAccount")?, Some(json!({})), false)?;
    if field(&object(&registration)?, "status")? != "valid" {
        return Err(Order);
    }
    ca.kid = Some(ca.location(&registration)?);
    let identifier = json!({"type":"email","value":address});
    let since = mailcraft_time::now();
    let created = ca.post(field(&dir, "newOrder")?, Some(json!({"identifiers":[identifier]})), false)?;
    if created.status != 201 {
        return Err(Order);
    }
    let v = object(&created)?;
    let order = OrderInfo {
        url: ca.location(&created)?,
        auth: v.pointer("/authorizations/0").and_then(Value::as_str).ok_or(Order)?.into(),
        finalize: field(&v, "finalize")?.into(),
        identifier,
    };
    ca.url(&order.finalize)?;
    let status = order.status(&v)?;
    if !matches!(status, "pending" | "ready") {
        return Err(Order);
    }
    let auth = object(&ca.post(&order.auth, None, false)?)?;
    match order.authorization(&auth)? {
        "pending" if status == "pending" => {
            let mut challenges =
                auth.get("challenges").and_then(Value::as_array).ok_or(Order)?.iter().filter(|c| field(c, "type") == Ok("email-reply-00"));
            let challenge = challenges.next().ok_or(Order)?;
            if challenges.next().is_some() || field(challenge, "status")? != "pending" || challenge.get("error").is_some() {
                return Err(Order);
            }
            let url = field(challenge, "url")?;
            ca.url(url)?;
            email::verify(&ca, account, access, graph, challenge, since)?;
            let mut reply = ca.post(url, Some(json!({})), false)?;
            let ack = object(&reply)?;
            if !matching_challenge(challenge, &ack) || !matches!(field(&ack, "status")?, "pending" | "processing" | "valid") {
                return Err(Validation);
            }
            for attempt in 0..30 {
                ca.pause(&reply)?;
                reply = ca.post(&order.auth, None, false)?;
                let polled = object(&reply)?;
                let mut matches =
                    polled.get("challenges").and_then(Value::as_array).ok_or(Validation)?.iter().filter(|next| matching_challenge(challenge, next));
                let current = matches.next().ok_or(Validation)?;
                if matches.next().is_some() || field(current, "status")? == "invalid" {
                    return Err(Validation);
                }
                match order.authorization(&polled)? {
                    "valid" if field(current, "status")? == "valid" => break,
                    "pending" if attempt < 29 => (),
                    _ => return Err(Validation),
                }
            }
        }
        "valid" => (),
        _ => return Err(Validation),
    }
    let mut finalized = false;
    for _ in 0..30 {
        let mut reply = ca.post(&order.url, None, false)?;
        let info = object(&reply)?;
        match (order.status(&info)?, finalized) {
            ("pending", false) | ("processing", true) => (),
            ("ready", false) => {
                finalized = true;
                reply = ca.post(&order.finalize, Some(json!({"csr":B64.encode(csr)})), false)?;
                let info = object(&reply)?;
                if !matches!(order.status(&info)?, "processing" | "valid") {
                    return Err(Order);
                }
                if order.status(&info)? == "valid" {
                    return download(&mut ca, &info);
                }
            }
            ("valid", true) => return download(&mut ca, &info),
            _ => return Err(Order),
        }
        ca.pause(&reply)?;
    }
    Err(Timeout)
}
// A valid authorization for a different challenge cannot confirm this delivery.
fn matching_challenge(previous: &Value, next: &Value) -> bool {
    ["type", "url", "token", "from"].iter().all(|key| previous.get(key).is_some() && previous.get(key) == next.get(key))
        && (next.get("error").is_none() || matches!(field(next, "status"), Ok("processing" | "invalid")))
}

fn download(ca: &mut Client<'_>, v: &Value) -> Result<Vec<u8>> {
    let reply = ca.post(field(v, "certificate")?, None, true)?;
    if reply.status != 200 || !reply.content_type.as_deref().is_some_and(|s| s.eq_ignore_ascii_case("application/pem-certificate-chain")) {
        return Err(Invalid);
    }
    Ok(reply.body)
}

/// Exercise the untrusted protocol readers with no I/O, key or sign-in.
#[doc(hidden)]
pub fn read_for_fuzzing(data: &[u8]) {
    if data.len() > 262144 {
        return;
    }
    let account = Account { kind: AccountKind::Microsoft, email: "ada@lumen.example".into(), ..Default::default() };
    let _ = email::read(data, "id", &account, "ca@example.org", 0);
    if let Ok(text) = std::str::from_utf8(data) {
        let _ = email::subject(text);
        let _ = directory_allowed(text);
    }
    if let Ok(v) = object(&Reply { body: data.to_owned(), ..Default::default() }) {
        let order =
            OrderInfo { url: String::new(), auth: String::new(), finalize: String::new(), identifier: json!({"type":"email","value":account.email}) };
        let _ = email::candidates(&v, 0);
        let _ = order.status(&v);
        let _ = order.authorization(&v);
    }
}
