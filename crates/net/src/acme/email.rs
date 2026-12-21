// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Only fresh MIME from Graph enters the challenge path. No engine message, draft or automatic reply.
use super::{B64, Client, Error::*, Result, field, hash, object};
use crate::graph::enrollment_request;
use mailcraft_charset::base64::{STANDARD, URL_SAFE};
use mailcraft_model::{Account, sync::ServerMessage, unsubscribe::signed_headers};
use mailcraft_time::{format_rfc5322, iso_to_timestamp, now, parse_rfc5322};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

const COVERED: &[&str] = &[
    "from",
    "sender",
    "reply-to",
    "to",
    "cc",
    "subject",
    "date",
    "in-reply-to",
    "references",
    "message-id",
    "auto-submitted",
    "content-type",
    "content-transfer-encoding",
];

pub(super) fn address(s: &str) -> bool {
    let Some((local, domain)) = s.split_once('@') else { return false };
    s.len() <= 254
        && !local.is_empty()
        && local.len() <= 64
        && !local.starts_with('.')
        && !local.ends_with('.')
        && !local.contains("..")
        && local.bytes().all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
        && domain.contains('.')
        && domain.split('.').all(|l| {
            !l.is_empty() && l.len() <= 63 && !l.starts_with('-') && !l.ends_with('-') && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

fn mailbox(value: &str) -> Option<&str> {
    let addr = if let Some((name, rest)) = value.split_once('<') {
        if name.contains([',', ';', ':', '@', '>']) {
            return None;
        }
        rest.strip_suffix('>')?
    } else {
        value
    };
    address(addr).then_some(addr)
}

fn token(s: &str) -> bool {
    s.len() <= 256 && B64.decode(s).or_else(|_| URL_SAFE.decode(s)).is_ok_and(|v| v.len() >= 16)
}

pub(super) fn subject(raw: &str) -> Option<String> {
    if raw.len() > 1024 {
        return None;
    }
    // Skip complete words, including base64 padding immediately before the terminator.
    let mut rest = raw;
    while let Some((_, word)) = rest.split_once("=?") {
        let (charset, encoded) = word.split_once('?')?;
        let (kind, content) = encoded.split_once('?')?;
        let (content, tail) = content.split_once("?=")?;
        rest = tail;
        if kind.eq_ignore_ascii_case("B") && STANDARD.decode(content).is_err() {
            return None;
        }
        let name = charset.split('*').next()?;
        if !name.eq_ignore_ascii_case("utf-8") && !name.eq_ignore_ascii_case("us-ascii") {
            return None;
        }
    }
    let decoded = mailcraft_mime::decode_words(raw);
    let tail = decoded.strip_prefix("ACME:")?.strip_prefix([' ', '\t'])?;
    let part = tail.replace([' ', '\t'], "");
    token(&part).then_some(part)
}

// Reject duplicates before MIME parsing could collapse them. Only a narrow, unfolded ASCII
// subset is accepted for the protocol fields. The body is never interpreted.
fn headers(head: &str) -> Option<HashMap<String, String>> {
    let mut fields = HashMap::<String, String>::new();
    let mut last = None;
    for line in head.split("\r\n") {
        if line.len() > 998 || line.bytes().any(|b| b.is_ascii_control() && b != b'\t') {
            return None;
        }
        if line.starts_with([' ', '\t']) {
            if let Some(name) = last.as_ref() {
                let current = fields.get_mut(name)?;
                current.push(' ');
                current.push_str(line.trim_ascii());
            }
            continue;
        }
        let (name, value) = line.split_once(':')?;
        if name.is_empty() || !name.bytes().all(|b| b.is_ascii_graphic()) {
            return None;
        }
        let name = name.to_ascii_lowercase();
        if name.starts_with("resent-")
            || name.starts_with("list-")
            || matches!(name.as_str(), "in-reply-to" | "references" | "x-forwarded-to" | "x-forwarded-for")
        {
            return None;
        }
        last = None;
        if COVERED.contains(&name.as_str()) {
            if fields.insert(name.clone(), value.trim_ascii().to_owned()).is_some() {
                return None;
            }
            last = Some(name);
        }
    }
    Some(fields)
}

pub(super) struct Challenge {
    pub(super) part: String,
    pub(super) to: String,
    mid: String,
}
pub(super) fn read(bytes: &[u8], id: &str, account: &Account, from: &str, since: i64) -> Option<Challenge> {
    let end = bytes.get(..bytes.len().min(65536))?.windows(4).position(|w| w == b"\r\n\r\n")?;
    let h = headers(std::str::from_utf8(bytes.get(..end)?).ok()?)?;
    if mailbox(h.get("from")?)? != from || mailbox(h.get("to")?)? != account.email {
        return None;
    }
    if h.get("sender").is_some_and(|s| mailbox(s) != Some(from)) {
        return None;
    }
    let auto = h.get("auto-submitted")?;
    let mut params = auto.split(';');
    if !params.next()?.trim_ascii().eq_ignore_ascii_case("auto-generated") || params.any(|p| !p.trim_ascii().eq_ignore_ascii_case("type=acme")) {
        return None;
    }
    let part = subject(h.get("subject")?)?;
    let date = parse_rfc5322(h.get("date")?)?.0;
    if date < since.saturating_sub(60) || date > now().saturating_add(60) {
        return None;
    }
    let mid = h.get("message-id")?;
    if !address(mid.strip_prefix('<')?.strip_suffix('>')?) {
        return None;
    }
    let to = mailbox(h.get("reply-to").map_or(from, String::as_str))?;
    let mut m = mailcraft_mime_model::parse_fetched(bytes.get(..end.checked_add(4)?)?);
    m.server = Some(ServerMessage { id: id.into(), ..Default::default() });
    let (_, domain) = from.split_once('@')?;
    // DKIM tag names are case sensitive. A second h=, or an extension such as H=,
    // must never stand in for the actual signed header list.
    for signature in m.header_values("DKIM-Signature") {
        let mut seen = HashSet::new();
        for tag in signature.split(';').map(str::trim).filter(|s| !s.is_empty()) {
            let (key, _) = tag.split_once('=')?;
            let key = key.trim();
            if !seen.insert(key) || ["d", "h", "b"].iter().any(|name| key.eq_ignore_ascii_case(name) && key != *name) {
                return None;
            }
        }
        if !["d", "h", "b"].iter().all(|name| seen.contains(name)) {
            return None;
        }
    }
    if m.headers_cut || !signed_headers(Some(account), &m, Some(domain), COVERED) {
        return None;
    }
    Some(Challenge { part, to: to.into(), mid: mid.clone() })
}

impl Challenge {
    pub(super) fn response(&self, email: &str, second: &str, thumb: &str) -> String {
        // Token halves are the encoded strings, including any supplied padding (RFC 8823 §3).
        let digest = hash(format!("{}{second}.{thumb}", self.part));
        let date = format_rfc5322(now(), 0);
        let mid = hash(format!("{}.{digest}", self.mid));
        let domain = email.split_once('@').map_or("mailcraft.local", |(_, d)| d);
        format!(
            "Date: {date}\r\nMessage-ID: <{mid}@{domain}>\r\nFrom: {email}\r\nTo: {}\r\nIn-Reply-To: {}\r\nReferences: {}\r\nSubject: Re: ACME: {}\r\nMIME-Version: 1.0\r\nContent-Type: text/plain; charset=us-ascii\r\nContent-Transfer-Encoding: 7bit\r\n\r\n-----BEGIN ACME RESPONSE-----\r\n{digest}\r\n-----END ACME RESPONSE-----\r\n",
            self.to, self.mid, self.mid, self.part
        )
    }
}
fn check_read(status: u16) -> Result<()> {
    match status {
        200 => Ok(()),
        429 => Err(RateLimit),
        _ => Err(Graph),
    }
}

// Graph lists newest first. Do not follow continuation URLs or choose a challenge
// if a candidate could be hidden beyond the bounded page.
pub(super) fn candidates(page: &Value, since: i64) -> Result<Vec<(&str, String)>> {
    let items = page.get("value").and_then(Value::as_array).ok_or(Graph)?;
    if items.len() > 25 {
        return Err(Validation);
    }
    let mut last = now().saturating_add(60);
    let mut found = Vec::new();
    for item in items {
        let received = iso_to_timestamp(field(item, "receivedDateTime")?, 0).ok_or(Graph)?;
        if received > last {
            return Err(Validation);
        }
        last = received;
        if received < since {
            continue;
        }
        let Some(part) = item.get("subject").and_then(Value::as_str).and_then(subject) else { continue };
        let id = field(item, "id")?;
        if id.len() > 512 || matches!(id, "." | "..") || found.iter().any(|(other, _)| *other == id) {
            return Err(Validation);
        }
        found.push((id, part));
    }
    if last >= since && page.get("@odata.nextLink").is_some_and(|v| !v.is_null()) {
        return Err(Validation);
    }
    Ok(found)
}

pub(super) fn verify(ca: &Client<'_>, account: &Account, access: &str, base: &str, challenge: &Value, since: i64) -> Result<()> {
    let from = field(challenge, "from")?;
    let second = field(challenge, "token")?;
    if !address(from) || !token(second) {
        return Err(Invalid);
    }
    let mut seen = HashSet::new();
    let path = "/v1.0/me/mailFolders/inbox/messages?$select=id,receivedDateTime,subject&$orderby=receivedDateTime%20desc&$top=25";
    for _ in 0..40 {
        ca.check()?;
        let list = enrollment_request(base, access, path, None).map_err(|_| Graph)?;
        check_read(list.status)?;
        let mut found = None;
        let page = object(&list)?;
        for (id, part) in candidates(&page, since)? {
            if !seen.insert(id.to_owned()) {
                continue;
            }
            if seen.len() > 32 {
                return Err(Validation);
            }
            ca.check()?;
            let path = format!("/v1.0/me/messages/{}/$value", crate::http::encode(id));
            let mime = enrollment_request(base, access, &path, None).map_err(|_| Graph)?;
            check_read(mime.status)?;
            if let Some(parsed) = read(&mime.body, id, account, from, since) {
                if parsed.part != part || found.is_some() {
                    return Err(Validation);
                }
                found = Some(parsed);
            }
        }
        if let Some(reply) = found {
            ca.check()?;
            let replay = hash(format!("{}:{}", account.email, reply.part.trim_end_matches('=')));
            ca.owner.approve(&reply.to, &replay)?;
            ca.check()?;
            let mime = STANDARD.encode(reply.response(&account.email, second, &hash(&ca.jwk)));
            let sent = enrollment_request(base, access, "/v1.0/me/sendMail", Some(&mime)).map_err(|_| Uncertain)?;
            return match sent.status {
                202 => Ok(()),
                429 => Err(RateLimit),
                400..=499 => Err(Rejected),
                _ => Err(Uncertain),
            };
        }
        ca.pause(&list)?;
    }
    Err(Validation)
}
