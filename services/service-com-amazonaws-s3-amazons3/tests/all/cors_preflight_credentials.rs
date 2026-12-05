// SPDX-License-Identifier: CC0-1.0

//! What a matched CORS PREFLIGHT says about CREDENTIALS.
//!
//! A bucket's cors configuration states the origins it shares with, and a rule may name them
//! one by one or share with every origin: "`AllowedOrigins` — one or more origins you want
//! customers to be able to access the bucket from" (`CORSRule$AllowedOrigins`), whose entries
//! "can optionally contain at most one wildcard character (*)".
//!
//! RULE: the answer to a preflight a rule admits reports the ORIGIN that rule shares with — the
//! request's own for a rule that names it, and the wildcard for a rule that shares with every
//! origin, which is what lets a browser cache one answer for a resource open to all. A
//! credentialed cross-origin request is admitted against a single named origin alone, so only
//! the first of those two answers also admits credentials: an answer reporting the wildcard
//! carries no `Access-Control-Allow-Credentials` at all.
//!
//! Every assertion drives a real `OPTIONS` through the router, so what is pinned is the wire
//! behaviour: the status and the `Access-Control-*` headers a browser applies.

use smithy_server_runtime::MultiServiceRouter;

use super::bucket_cors::{put_cors, simple_rule};
use super::bucket_lifecycle::{create_bucket, router, send_bytes_signed, Answer};
use super::object_and_tagging_roundtrip::text;

/// The header saying a browser may send the request's credentials, and the only value it is
/// ever answered with.
const ALLOW_CREDENTIALS_HEADER: &str = "access-control-allow-credentials";
/// See [`ALLOW_CREDENTIALS_HEADER`].
const ALLOW_CREDENTIALS: &str = "true";

/// The header reporting the origin the matched rule shares with.
const ALLOW_ORIGIN_HEADER: &str = "access-control-allow-origin";

/// The value an `AllowedOrigin` shares with every origin with — "at most one wildcard
/// character (*)" standing for the whole origin (`CORSRule$AllowedOrigins`).
const WILDCARD: &str = "*";

/// The endpoint a preflight is addressed to, which carries no bucket — so the request is
/// PATH-STYLE, the form a browser sends for an endpoint addressed without the bucket.
const PREFLIGHT_HOST: &str = "s3.us-east-1.amazonaws.com";

/// Send one CORS preflight: the `OPTIONS` a browser sends before a cross-origin call, which
/// carries NO credential at all — a browser cannot sign one.
async fn preflight(
    router: &MultiServiceRouter,
    uri: &str,
    origin: &str,
    method: &str,
) -> Answer {
    send_bytes_signed(
        router,
        "",
        "OPTIONS",
        PREFLIGHT_HOST,
        uri,
        &[
            ("origin", origin),
            ("access-control-request-method", method),
        ],
        b"",
    )
    .await
}

/// RULE: a matched preflight reports the origin its rule shares with, and admits credentials
/// only where that origin is a NAMED one.
///
/// The rows differ along what the rule generalises over: the form of the `AllowedOrigin` the
/// matched rule states (one named origin, a subdomain wildcard, the wildcard that shares with
/// every origin), and the method asked about — including the case the recorded run turns on,
/// where the rule naming the origin does NOT allow the intended method and the wildcard rule
/// behind it is the one that answers.
#[tokio::test]
async fn a_matched_preflight_admits_credentials_only_for_a_named_origin() {
    let router = router();
    create_bucket(&router, "cors-credentials", None, None).await;

    // (case, the rules the bucket carries, the origin asking, the method it intends, the
    // origin the answer must report, whether it must admit credentials).
    let rows: &[(&str, String, &str, &str, &str, bool)] = &[
        (
            "a rule naming the origin",
            simple_rule("GET", "https://app.example.com"),
            "https://app.example.com",
            "GET",
            "https://app.example.com",
            true,
        ),
        (
            "a rule whose wildcard covers the origin's subdomain",
            simple_rule("GET", "https://*.cdn.example.net"),
            "https://assets.cdn.example.net",
            "GET",
            "https://assets.cdn.example.net",
            true,
        ),
        (
            "a rule sharing with every origin",
            simple_rule("GET", WILDCARD),
            "https://app.example.com",
            "GET",
            WILDCARD,
            false,
        ),
        (
            // The recorded case: the rule that names the origin lacks the method, so the
            // wildcard rule behind it is the one that admits the preflight — and that answer
            // is the wildcard's, credentials and all.
            "a wildcard rule answering an origin whose own rule lacks the method",
            format!(
                "{}{}",
                simple_rule("GET", "https://app.example.com"),
                simple_rule("PUT", WILDCARD)
            ),
            "https://app.example.com",
            "PUT",
            WILDCARD,
            false,
        ),
        (
            "the named rule still answering the method it does allow",
            format!(
                "{}{}",
                simple_rule("GET", "https://app.example.com"),
                simple_rule("PUT", WILDCARD)
            ),
            "https://app.example.com",
            "GET",
            "https://app.example.com",
            true,
        ),
    ];

    for (case, rules, origin, method, reported, credentialed) in rows {
        let configured = put_cors(&router, "cors-credentials", rules).await;
        assert_eq!(
            configured.status, 200,
            "case {case:?}: the bucket must take its cors configuration, got {} with body {:?}",
            configured.status,
            text(&configured)
        );
        let answered = preflight(
            &router,
            "/cors-credentials/spa/index.html",
            origin,
            method,
        )
        .await;
        assert_eq!(
            answered.status, 200,
            "case {case:?}: expected the preflight to be admitted, got {} with body {:?}",
            answered.status,
            text(&answered)
        );
        assert_eq!(
            answered.header(ALLOW_ORIGIN_HEADER).as_deref(),
            Some(*reported),
            "case {case:?}: expected the origin {reported:?} back, got {:?}",
            answered.header(ALLOW_ORIGIN_HEADER)
        );
        let expected = credentialed.then_some(ALLOW_CREDENTIALS);
        assert_eq!(
            answered.header(ALLOW_CREDENTIALS_HEADER).as_deref(),
            expected,
            "case {case:?}: expected {ALLOW_CREDENTIALS_HEADER} as {expected:?}, got {:?}",
            answered.header(ALLOW_CREDENTIALS_HEADER)
        );
    }
}
