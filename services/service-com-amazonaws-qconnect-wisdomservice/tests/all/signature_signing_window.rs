// SPDX-License-Identifier: CC0-1.0

//! How long a signature over a request to this endpoint stays usable, and how a request
//! presented past that is refused.
//!
//! Every assertion goes over the wire, through the same [`MultiServiceRouter`] the
//! production emulator mounts, against the harness the sibling suite
//! `content_constraint_refusals` owns.
//!
//! The rule under test: a SigV4 signature covers the instant it was made at, and a
//! header-signed request is accepted only while that instant is inside the five-minute
//! signing window around the service's clock (AWS General Reference, *Signature Version 4
//! signing process*). A request presented after its window has passed is refused for the
//! signature's AGE: HTTP 403, the error type [`EXPIRED_SIGNATURE`] — the code an SDK keys
//! its clock-skew correction and its retry decision on — and the sentence that names the
//! three instants the skew consists of, each in the stamp form SigV4 signs one in: the
//! instant the request signed, the start of the window that was accepted (exactly five
//! minutes before the service's clock) and the service's own clock.
//!
//! The rows span what the rule generalises over: how far past the window the stamp is, the
//! operation addressed (an implemented one and a scaffolded one), the method and whether
//! the request carries a body — the window is a property of the request's own signing
//! instant and not of the operation — and the other side of the bound, where a stamp inside
//! the window is served normally. Each stamp is built relative to the clock at the moment
//! the row runs, so nothing here depends on how fast the host runs and no row waits.
//!
//! A request that states no signing instant at all, and one following a URL this service
//! handed out — which carries its own validity window in its query — are not judged by this
//! window: the rows below pin both.

use std::time::{Duration, SystemTime};

use serde_json::{json, Value};

use super::content_constraint_refusals::{Emulator, CONTENT_TYPE_PLAIN};

/// The error type AWS answers a request whose signing window has passed, and the status it
/// answers it at. Written out here rather than imported from the implementation, so the
/// assertions pin what a client branches on.
const EXPIRED_SIGNATURE: &str = "InvalidSignatureException";
const EXPIRED_STATUS: u16 = 403;

/// The signing window itself, as the documented five minutes.
const SIGNING_WINDOW: Duration = Duration::from_secs(5 * 60);

/// The header a header-signed request states its signing instant in.
const X_AMZ_DATE: &str = "x-amz-date";

/// `instant` as a SigV4 stamp, `YYYYMMDDTHHMMSSZ` — the form a signing client writes its
/// own instant in, written here as a client writes it rather than taken from the
/// implementation.
fn amz_stamp(instant: SystemTime) -> String {
    let seconds = aws_smithy_types::DateTime::from(instant).secs();
    aws_smithy_types::DateTime::from_secs(seconds)
        .fmt(aws_smithy_types::date_time::Format::DateTime)
        .expect("render an instant this suite built")
        .replace(['-', ':'], "")
}

/// A request signed outside the window is refused for the signature's age, whichever
/// operation it addressed, and the refusal names the three instants the skew consists of.
#[tokio::test]
async fn a_request_signed_outside_the_window_is_refused_as_an_expired_signature() {
    let emulator = Emulator::new();
    let knowledge_base = emulator.knowledge_base("kb-window", "CUSTOM").await;

    // The rows differ along how far past the window the stamp is, the operation addressed
    // (a read, a create, and an operation this emulator has not implemented), the method
    // and whether the request carries a body.
    let ages = [
        ("one second past the window", SIGNING_WINDOW + Duration::from_secs(1)),
        ("ten minutes ago", Duration::from_secs(10 * 60)),
        ("twenty minutes ago", Duration::from_secs(20 * 60)),
        ("an hour ago", Duration::from_secs(60 * 60)),
        ("a day ago", Duration::from_secs(24 * 60 * 60)),
    ];
    let calls: Vec<(&str, &str, String, Option<Value>)> = vec![
        (
            "a read of the knowledge base",
            "GET",
            format!("/knowledgeBases/{knowledge_base}"),
            None,
        ),
        (
            "a listing",
            "GET",
            "/knowledgeBases?maxResults=1".to_string(),
            None,
        ),
        (
            "a create carrying a body",
            "POST",
            "/assistants".to_string(),
            Some(json!({ "name": "assistant-in-a-stale-request", "type": "AGENT" })),
        ),
        (
            "an upload start carrying a body",
            "POST",
            format!("/knowledgeBases/{knowledge_base}/upload"),
            Some(json!({ "contentType": CONTENT_TYPE_PLAIN })),
        ),
        (
            "an operation this emulator has not implemented",
            "POST",
            "/assistants/11111111-1111-1111-1111-111111111111/sessions/\
             22222222-2222-2222-2222-222222222222/message"
                .to_string(),
            Some(json!({ "type": "TEXT", "message": { "value": { "text": { "value": "hi" } } } })),
        ),
    ];

    for (age, behind) in ages {
        for (call, method, uri, body) in &calls {
            let case = format!("{call} signed {age}");
            let now = SystemTime::now();
            let signed_at = now - behind;
            let reply = emulator
                .send_with(
                    method,
                    uri,
                    body.clone(),
                    &[(X_AMZ_DATE, amz_stamp(signed_at))],
                )
                .await;
            assert_eq!(
                reply.status, EXPIRED_STATUS,
                "case {case:?}: expected HTTP {EXPIRED_STATUS}, got {} with {}",
                reply.status, reply.body
            );
            assert_eq!(
                reply.code(),
                EXPIRED_SIGNATURE,
                "case {case:?}: expected {EXPIRED_SIGNATURE}, got {:?} with {}",
                reply.code(),
                reply.body
            );
            // The message names the instant the request signed, the start of the window and
            // the service's clock. The clock is the service's own, so the row asserts the
            // fixed text and the request's own stamp, and that the window named opened
            // exactly the window's length before the clock named.
            let message = reply.message();
            let expected_opening = format!("Signature expired: {} is now earlier than ", amz_stamp(signed_at));
            assert!(
                message.starts_with(&expected_opening),
                "case {case:?}: expected the message to open {expected_opening:?}, got \
                 {message:?}"
            );
            let (window_start, clock) = stated_window(&message)
                .unwrap_or_else(|| panic!("case {case:?}: expected the window and the clock in {message:?}"));
            assert_eq!(
                clock.checked_sub(SIGNING_WINDOW),
                Some(window_start),
                "case {case:?}: expected the window to open {} s before the clock, got \
                 {message:?}",
                SIGNING_WINDOW.as_secs()
            );
            assert!(
                clock >= signed_at,
                "case {case:?}: expected the clock to be at or after the request's own \
                 instant, got {message:?}"
            );
        }
    }
}

/// A request signed INSIDE the window is served: the window is a bound, and a request at or
/// inside it reaches the operation it addressed.
#[tokio::test]
async fn a_request_signed_inside_the_window_is_served() {
    let emulator = Emulator::new();
    let knowledge_base = emulator.knowledge_base("kb-inside", "CUSTOM").await;

    // Every published bound of the window and one inside it, plus a request that states no
    // signing instant at all, which this window does not judge.
    let rows: Vec<(&str, Option<Duration>)> = vec![
        ("signed at this instant", Some(Duration::ZERO)),
        ("signed a minute ago", Some(Duration::from_secs(60))),
        ("signed at the window's edge", Some(SIGNING_WINDOW)),
        ("stating no signing instant", None),
    ];

    for (case, behind) in rows {
        let headers: Vec<(&str, String)> = match behind {
            Some(behind) => vec![(X_AMZ_DATE, amz_stamp(SystemTime::now() - behind))],
            None => Vec::new(),
        };
        let reply = emulator
            .send_with(
                "GET",
                &format!("/knowledgeBases/{knowledge_base}"),
                None,
                &headers,
            )
            .await;
        assert_eq!(
            reply.status, 200,
            "case {case:?}: expected HTTP 200, got {} with {}",
            reply.status, reply.body
        );
        assert_eq!(
            reply.string("/knowledgeBase/knowledgeBaseId"),
            knowledge_base,
            "case {case:?}: expected the knowledge base this suite created, got {}",
            reply.body
        );
    }
}

/// A URL this service handed out carries its OWN validity window in its query, so following
/// it long after it was signed is judged by that window and not by the header-signing one:
/// the write still lands.
#[tokio::test]
async fn following_a_published_url_is_not_judged_by_the_header_signing_window() {
    let emulator = Emulator::new();
    let knowledge_base = emulator.knowledge_base("kb-published", "CUSTOM").await;
    let started = emulator
        .send(
            "POST",
            &format!("/knowledgeBases/{knowledge_base}/upload"),
            Some(json!({ "contentType": CONTENT_TYPE_PLAIN })),
        )
        .await;
    assert_eq!(
        started.status, 200,
        "case setup: expected HTTP 200, got {} with {}",
        started.status, started.body
    );
    let url = started.string("/url");
    assert!(
        url.contains("X-Amz-Expires="),
        "case setup: expected the URL to carry its own validity window, got {url:?}"
    );
    let put = emulator
        .follow(
            "PUT",
            &url,
            &[("content-type", CONTENT_TYPE_PLAIN)],
            b"a passage",
        )
        .await;
    assert_eq!(
        put.status, 200,
        "case \"following a published URL\": expected HTTP 200, got {} with {}",
        put.status, put.body
    );
}

/// The window start and the clock a refusal's message states, read back out of it as the
/// instants they are.
fn stated_window(message: &str) -> Option<(SystemTime, SystemTime)> {
    let (_, rest) = message.split_once(" is now earlier than ")?;
    let (window_start, rest) = rest.split_once(" (")?;
    let (clock, _) = rest.split_once(" - ")?;
    Some((stamped_instant(window_start)?, stamped_instant(clock)?))
}

/// The instant a SigV4 stamp `YYYYMMDDTHHMMSSZ` names, read the way a client reads one.
fn stamped_instant(stamp: &str) -> Option<SystemTime> {
    let (date, time) = stamp.strip_suffix('Z')?.split_once('T')?;
    if date.len() != 8 || time.len() != 6 {
        return None;
    }
    let rfc3339 = format!(
        "{}-{}-{}T{}:{}:{}Z",
        &date[..4],
        &date[4..6],
        &date[6..],
        &time[..2],
        &time[2..4],
        &time[4..]
    );
    let parsed = aws_smithy_types::DateTime::from_str(
        &rfc3339,
        aws_smithy_types::date_time::Format::DateTime,
    )
    .ok()?;
    SystemTime::try_from(parsed).ok()
}
