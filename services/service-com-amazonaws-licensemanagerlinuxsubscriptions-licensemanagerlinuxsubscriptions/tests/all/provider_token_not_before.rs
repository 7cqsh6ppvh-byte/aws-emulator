// SPDX-License-Identifier: CC0-1.0

//! The NEAR side of the window a registered offline token declares: its `nbf`, "the time
//! before which the JWT MUST NOT be accepted for processing" (RFC 7519 §4.1.5).
//!
//! The rule under test: each side of a token's window is read on its own, so a token whose
//! `nbf` has not been reached at the instant the validation behind an admitted registration
//! falls due is one the provider does not honour then — the registration lands on `INVALID`
//! carrying the service's sentence about a provider token it cannot use and no retrieval
//! time — whether or not the token also names an expiry, and a token whose `nbf` HAS been
//! reached is judged by its expiry alone, which an offline refresh token is issued without.
//!
//! The table's rows therefore vary along two dimensions at once: WHERE the token's `nbf`
//! sits relative to that instant, and WHETHER an `exp` sits beside it. The two rows of one
//! `nbf` position must land on the same status: the far side's presence decides nothing
//! about the near one.
//!
//! Every call goes through the router's `dispatch`, with Secrets Manager mounted beside this
//! service on one engine, so the secret a row stores is the secret the handler reads.

use std::collections::BTreeMap;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

use crate::harness::{
    create_secret, harness_with_secrets_manager, jwt, member, provider_arn, register,
    terminal_provider_report, token_header, Reply, ACTIVE, INVALID, PENDING, RED_HAT,
    TOKEN_REFUSAL_MESSAGE,
};

/// The issuer an offline token names: the provider's single sign-on realm.
const SSO_ISSUER: &str = "https://sso.example-provider.com/auth/realms/external";

/// One row: the window claims the registered token declares and the terminal
/// `SubscriptionProviderStatus` the registration naming it must reach.
struct Case {
    /// How the row reads in an assertion message.
    label: &'static str,
    /// Where the token's `nbf` sits, as the row reads it — the first dimension, and the key
    /// the two rows of one position are paired by.
    position: &'static str,
    /// The window claims the token's payload carries, beside the claims that make it an
    /// offline token.
    window: Value,
    /// The status the validation behind the registration lands on.
    lands: &'static str,
}

/// Whole seconds since the epoch — the NumericDate form `exp` and `nbf` are written in
/// (RFC 7519 §2).
fn unix_seconds(at: SystemTime) -> i64 {
    at.duration_since(UNIX_EPOCH)
        .map(|since| since.as_secs() as i64)
        .unwrap_or_default()
}

/// An offline token whose payload declares the offline token type, the issuer and `window`.
fn offline_token(window: &Value) -> String {
    let mut payload = json!({
        "typ": "Offline",
        "iss": SSO_ISSUER,
        "scope": "offline_access",
    });
    for (claim, value) in window
        .as_object()
        .expect("a row's window claims are a JSON object")
    {
        payload[claim] = value.clone();
    }
    jwt(&token_header(), &payload, false)
}

/// The rows, against `now` in whole seconds.
///
/// The spans are hours and days on either side of `now` so that no row depends on how fast
/// the host runs: the instant the validation falls due sits a fraction of a second past the
/// call, far inside every row's margin.
fn cases(now: i64) -> Vec<Case> {
    vec![
        Case {
            label: "not valid until an hour from now, naming no expiry",
            position: "an hour from now",
            window: json!({ "nbf": now + 3_600 }),
            lands: INVALID,
        },
        Case {
            label: "not valid until an hour from now, expiring a day from now",
            position: "an hour from now",
            window: json!({ "nbf": now + 3_600, "exp": now + 86_400 }),
            lands: INVALID,
        },
        Case {
            label: "not valid until the year 2100, naming no expiry",
            position: "the far future",
            window: json!({ "nbf": 4_102_444_800i64 }),
            lands: INVALID,
        },
        Case {
            label: "not valid until the year 2100, expiring a year after that",
            position: "the far future",
            window: json!({ "nbf": 4_102_444_800i64, "exp": 4_133_980_800i64 }),
            lands: INVALID,
        },
        // A NumericDate may be fractional (RFC 7519 §2: "Non-integer values can be used"),
        // and this one is still an hour ahead.
        Case {
            label: "a fractional not-before an hour from now, naming no expiry",
            position: "an hour from now, fractionally",
            window: json!({ "nbf": (now + 3_600) as f64 + 0.5 }),
            lands: INVALID,
        },
        Case {
            label: "a fractional not-before an hour from now, expiring a day from now",
            position: "an hour from now, fractionally",
            window: json!({ "nbf": (now + 3_600) as f64 + 0.5, "exp": now + 86_400 }),
            lands: INVALID,
        },
        Case {
            label: "valid since an hour ago, naming no expiry",
            position: "an hour ago",
            window: json!({ "nbf": now - 3_600 }),
            lands: ACTIVE,
        },
        Case {
            label: "valid since an hour ago, expiring a day from now",
            position: "an hour ago",
            window: json!({ "nbf": now - 3_600, "exp": now + 86_400 }),
            lands: ACTIVE,
        },
        Case {
            label: "valid since the first second of the epoch, naming no expiry",
            position: "the epoch",
            window: json!({ "nbf": 1 }),
            lands: ACTIVE,
        },
        Case {
            label: "valid since the first second of the epoch, expiring a day from now",
            position: "the epoch",
            window: json!({ "nbf": 1, "exp": now + 86_400 }),
            lands: ACTIVE,
        },
        // A claim that is no NumericDate is no not-before at all
        // (`service_common::jwt::CompactJws::numeric_date`: "a claim that is not a JSON
        // number is no NumericDate and reads as absent"), so such a token is valid from its
        // issuance.
        Case {
            label: "a not-before that is no NumericDate, naming no expiry",
            position: "no not-before at all",
            window: json!({ "nbf": "tomorrow" }),
            lands: ACTIVE,
        },
        Case {
            label: "a not-before that is no NumericDate, expiring a day from now",
            position: "no not-before at all",
            window: json!({ "nbf": "tomorrow", "exp": now + 86_400 }),
            lands: ACTIVE,
        },
    ]
}

/// The `SubscriptionProviderStatusMessage` a 200 body reports, or `None`.
fn status_message(reply: &Reply, case: &str) -> Option<String> {
    match reply.ok(case).get("SubscriptionProviderStatusMessage") {
        None | Some(Value::Null) => None,
        Some(value) => Some(
            value
                .as_str()
                .unwrap_or_else(|| {
                    panic!("case {case:?}: the status message must be a string, got {value:?}")
                })
                .to_string(),
        ),
    }
}

/// The `LastSuccessfulDataRetrievalTime` a 200 body reports, or `None`.
fn retrieval_time(reply: &Reply, case: &str) -> Option<String> {
    match reply.ok(case).get("LastSuccessfulDataRetrievalTime") {
        None | Some(Value::Null) => None,
        Some(value) => Some(
            value
                .as_str()
                .unwrap_or_else(|| {
                    panic!("case {case:?}: the retrieval time must be a string, got {value:?}")
                })
                .to_string(),
        ),
    }
}

#[tokio::test]
async fn the_registered_tokens_not_before_decides_whether_an_expiry_is_named_or_not() {
    let now = unix_seconds(SystemTime::now());
    // Every row's verdict, keyed by the `nbf` position it is about, so the pairing is
    // asserted from what the calls actually answered.
    let mut by_position: BTreeMap<&'static str, Vec<(&'static str, String)>> = BTreeMap::new();

    for (index, case) in cases(now).into_iter().enumerate() {
        // An emulator per row: the account holds ONE registration per source, so a row's
        // registration must be the call that creates it.
        let h = harness_with_secrets_manager();
        let label = case.label;
        let secret_arn = create_secret(
            &h,
            &format!("provider-not-before-{index:02}"),
            &json!({ "SecretString": offline_token(&case.window) }),
        )
        .await;

        let reply = register(
            &h,
            &json!({ "SubscriptionProviderSource": RED_HAT, "SecretArn": secret_arn }),
        )
        .await;
        let arn = provider_arn(&reply, label);
        assert_eq!(
            member(&reply, label, "SubscriptionProviderStatus"),
            Some(PENDING),
            "case {label:?}: a taken registration reports the status of the registration \
             action, got {:?}",
            reply.body
        );

        let settled = terminal_provider_report(&h, &arn, label).await;
        let status = member(&settled, label, "SubscriptionProviderStatus")
            .unwrap_or_else(|| panic!("case {label:?}: no status in {:?}", settled.body))
            .to_string();
        assert_eq!(
            status, case.lands,
            "case {label:?}: expected {}, got {status:?} in {:?}",
            case.lands, settled.body
        );

        let message = status_message(&settled, label);
        let retrieved = retrieval_time(&settled, label);
        if case.lands == INVALID {
            assert_eq!(
                message.as_deref(),
                Some(TOKEN_REFUSAL_MESSAGE),
                "case {label:?}: a token the provider does not honour yet must be reported, \
                 got {message:?}"
            );
            assert_eq!(
                retrieved, None,
                "case {label:?}: no retrieval can have happened with a token that is not yet \
                 valid, got {retrieved:?}"
            );
        } else {
            assert_eq!(
                message, None,
                "case {label:?}: a usable registration has nothing to report about its token, \
                 got {message:?}"
            );
            assert!(
                retrieved.is_some(),
                "case {label:?}: a usable registration reports the retrieval that status is \
                 about, got {:?}",
                settled.body
            );
        }

        by_position
            .entry(case.position)
            .or_default()
            .push((label, status));
    }

    // The pairing: the presence of an expiry beside the `nbf` decides nothing, so the rows
    // of one position answered one status.
    for (position, verdicts) in &by_position {
        let statuses: Vec<&str> = verdicts
            .iter()
            .map(|(_, status)| status.as_str())
            .collect();
        let first = statuses
            .first()
            .expect("every position carries at least one row");
        assert!(
            statuses.iter().all(|status| status == first),
            "case {position:?}: a token's not-before decides the registration whether an \
             expiry is named beside it or not, got {verdicts:?}"
        );
    }
}
