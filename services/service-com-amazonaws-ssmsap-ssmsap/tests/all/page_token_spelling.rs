// SPDX-License-Identifier: CC0-1.0

//! How a continuation token of this service may be SPELLED, driven over the wire.
//!
//! Every case goes through the real router (the harness `tests/all/application_lifecycle.rs`
//! owns), so the restJson1 routing, the boundary constraint validation, the handler and the
//! response serialization all run exactly as they do in the emulator binary.
//!
//! RULE under test: a `NextToken` is this service's own opaque value, so one position in
//! one listing has exactly ONE token — the value the listing handed out, character for
//! character. Any other rendering of the same bytes is a value no caller was handed, and
//! a listing refuses it (the 400 `ValidationException` each paged operation models for a
//! `NextToken` it cannot resolve) rather than resuming from it.
//!
//! The rows span what the rule generalises over: every paged listing of this service, each
//! driven at the scope it is paged over, and, per row, each way a token's rendering can
//! differ from the one that was minted — every digit re-cased, the first letter re-cased,
//! the last letter re-cased, and alternating letters re-cased, which is where in the token
//! the re-spelled digit sits. Each re-spelling is checked to carry the SAME bytes as the
//! issued token, so the refusal is about the spelling and nothing else, and each row also
//! pins that the issued token itself still resumes and that the listing's own walk is
//! unchanged by the refusal.
//!
//! `tests/all/page_token_scope.rs` pins the other half of what a token is bound to (the
//! listing and the scope it names a position in), and `tests/all/sub_check_results.rs` the
//! families of token a listing never minted at all.
//!
//! One thing does NOT go through the wire: the sub-check results of a run are PLACED in the
//! store, for the reason `tests/all/sub_check_results.rs` gives (a run produces only the
//! results its check's rules decide).

use serde_json::{json, Value};
use service_com_amazonaws_ssmsap_ssmsap::ops::types::CONFIGURATION_CHECK_TYPE_VALUES;

use crate::application_lifecycle::{settle, Emulator, Reply};
use crate::configuration_checks::{started, string_field};
use crate::page_token_scope::registration;
use crate::sub_check_results::{place_results, sub_check_results};
use crate::validation_message_rendering::{message, VALIDATION_EXCEPTION};

/// The two applications the rows are driven against.
const APPLICATION_A: &str = "hdb-spelling-a";
const APPLICATION_B: &str = "hdb-spelling-b";

/// The paths the paged listings are bound to (`smithy_query(query="digest")`).
const APPLICATIONS: &str = "/list-applications";
const COMPONENTS: &str = "/list-components";
const DATABASES: &str = "/list-databases";
const OPERATIONS: &str = "/list-operations";
const OPERATION_EVENTS: &str = "/list-operation-events";
const CHECK_OPERATIONS: &str = "/list-configuration-check-operations";
const CHECK_DEFINITIONS: &str = "/list-configuration-check-definitions";
const SUB_CHECK_RESULTS: &str = "/list-sub-check-results";
const RULE_RESULTS: &str = "/list-sub-check-rule-results";

/// How many pages a walk follows before it gives up: a listing that handed out a token
/// that does not advance fails its case rather than looping forever.
const PAGE_LIMIT: usize = 64;

/// One paged listing, at one scope: the row the rule is driven on.
#[derive(Debug)]
struct Case {
    label: String,
    path: &'static str,
    /// The response member this listing reports its items in.
    items: &'static str,
    /// The request body, without `MaxResults` and `NextToken`.
    body: Value,
}

/// The items a listing reported, in the order it reported them.
fn items(reply: &Reply, member: &str) -> Vec<Value> {
    reply
        .member(member)
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// The `NextToken` a reply handed out, absent when it reported the last page.
fn next_token(reply: &Reply) -> Option<String> {
    reply
        .member("NextToken")
        .and_then(Value::as_str)
        .map(str::to_string)
}

/// One request to a listing, carrying `MaxResults` and `NextToken` only when given.
async fn request(
    emulator: &Emulator,
    case: &Case,
    max_results: Option<i32>,
    token: Option<&str>,
) -> Reply {
    let mut body = case
        .body
        .as_object()
        .cloned()
        .expect("a listing request body is a JSON object");
    if let Some(max_results) = max_results {
        body.insert("MaxResults".to_string(), json!(max_results));
    }
    if let Some(token) = token {
        body.insert("NextToken".to_string(), json!(token));
    }
    emulator.send(case.path, Value::Object(body)).await
}

/// Follow a listing's pages to exhaustion at `max_results` items per page, and return every
/// item reported, in the order the pages reported them.
async fn walk(emulator: &Emulator, case: &Case, max_results: Option<i32>) -> Vec<Value> {
    let mut seen: Vec<Value> = Vec::new();
    let mut token: Option<String> = None;
    for page in 0..PAGE_LIMIT {
        let reply = request(emulator, case, max_results, token.as_deref()).await;
        assert_eq!(
            reply.status, 200,
            "case {:?} page {page}: expected 200, got {reply:?}",
            case.label
        );
        seen.extend(items(&reply, case.items));
        token = next_token(&reply);
        if token.is_none() {
            return seen;
        }
    }
    panic!(
        "case {:?}: the listing handed out tokens for more than {PAGE_LIMIT} pages",
        case.label
    );
}

/// `token` with its first hexadecimal LETTER written in upper case.
fn first_letter_upper(token: &str) -> String {
    let mut done = false;
    token
        .chars()
        .map(|digit| {
            if !done && digit.is_ascii_alphabetic() {
                done = true;
                digit.to_ascii_uppercase()
            } else {
                digit
            }
        })
        .collect()
}

/// `token` with its last hexadecimal LETTER written in upper case.
fn last_letter_upper(token: &str) -> String {
    let reversed: String = first_letter_upper(&token.chars().rev().collect::<String>());
    reversed.chars().rev().collect()
}

/// `token` with every OTHER hexadecimal letter written in upper case.
fn alternating_letters_upper(token: &str) -> String {
    let mut letters = 0usize;
    token
        .chars()
        .map(|digit| {
            if digit.is_ascii_alphabetic() {
                letters += 1;
                if letters % 2 == 1 {
                    return digit.to_ascii_uppercase();
                }
            }
            digit
        })
        .collect()
}

/// Every rendering of `token`'s bytes that differs from `token` itself: the spellings
/// `hex::decode` reads but `hex::encode` never writes.
fn respellings(token: &str) -> Vec<(&'static str, String)> {
    let candidates = [
        ("every digit upper-cased", token.to_uppercase()),
        ("the first letter upper-cased", first_letter_upper(token)),
        ("the last letter upper-cased", last_letter_upper(token)),
        (
            "alternating letters upper-cased",
            alternating_letters_upper(token),
        ),
    ];
    let mut spellings: Vec<(&'static str, String)> = Vec::new();
    for (label, spelling) in candidates {
        if spelling != token && !spellings.iter().any(|(_, seen)| *seen == spelling) {
            spellings.push((label, spelling));
        }
    }
    spellings
}

/// Register one application and return the `OperationId` the registration reported.
///
/// The body is the one `tests/all/page_token_scope.rs` builds: a HANA application with two
/// components beside the SAP HANA component of its own System ID and credentials naming two
/// databases, so every listing scoped to ONE application holds more than one item and
/// therefore hands out a token at `MaxResults` 1.
async fn register(emulator: &Emulator, id: &str) -> String {
    let reply = emulator.send("/register-application", registration(id)).await;
    assert_eq!(
        reply.status, 200,
        "case {id:?}: expected 200 from RegisterApplication, got {reply:?}"
    );
    reply
        .member("OperationId")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// Start the first two checks of the model's catalogue against `application_id` and return
/// the `OperationId` of each run, so the check-operations listing of one application holds
/// more than one record.
async fn start_two_checks(emulator: &Emulator, application_id: &str) -> Vec<String> {
    assert!(
        CONFIGURATION_CHECK_TYPE_VALUES.len() >= 2,
        "the rows need two distinct checks, the model's catalogue holds {}",
        CONFIGURATION_CHECK_TYPE_VALUES.len()
    );
    let reply = emulator
        .start_checks(json!({
            "ApplicationId": application_id,
            "ConfigurationCheckIds": [
                CONFIGURATION_CHECK_TYPE_VALUES[0],
                CONFIGURATION_CHECK_TYPE_VALUES[1],
            ],
        }))
        .await;
    assert_eq!(
        reply.status, 200,
        "case {application_id:?}: expected 200 from StartConfigurationChecks, got {reply:?}"
    );
    let runs = started(&reply);
    assert_eq!(
        runs.len(),
        2,
        "case {application_id:?}: expected two started runs, got {runs:?}"
    );
    runs.iter().map(|run| string_field(run, "Id")).collect()
}

/// The emulator the rows are driven against, and one row per paged listing of this service.
///
/// Two applications, each with its components and databases; a second operation record per
/// application (a start, beside the registration); two configuration check runs on the
/// first; and placed sub-check results on one of those runs.
async fn fixture() -> (Emulator, Vec<Case>) {
    let emulator = Emulator::new();

    let registration_a = register(&emulator, APPLICATION_A).await;
    register(&emulator, APPLICATION_B).await;
    settle().await;

    // A second operation record for the first application, so its operations listing holds
    // more than one item.
    let started_a = emulator
        .send("/start-application", json!({"ApplicationId": APPLICATION_A}))
        .await;
    assert_eq!(
        started_a.status, 200,
        "expected 200 from StartApplication, got {started_a:?}"
    );
    settle().await;

    let runs = start_two_checks(&emulator, APPLICATION_A).await;
    let stored = sub_check_results(0xC0, 3, 2);
    place_results(&emulator, &runs[0], stored.clone()).await;

    let cases = vec![
        Case {
            label: "ListApplications over the Region".to_string(),
            path: APPLICATIONS,
            items: "Applications",
            body: json!({}),
        },
        Case {
            label: "ListComponents of one application".to_string(),
            path: COMPONENTS,
            items: "Components",
            body: json!({"ApplicationId": APPLICATION_A}),
        },
        Case {
            label: "ListDatabases of one application".to_string(),
            path: DATABASES,
            items: "Databases",
            body: json!({"ApplicationId": APPLICATION_A}),
        },
        Case {
            label: "ListOperations of one application".to_string(),
            path: OPERATIONS,
            items: "Operations",
            body: json!({"ApplicationId": APPLICATION_A}),
        },
        Case {
            label: "ListOperationEvents of one operation record".to_string(),
            path: OPERATION_EVENTS,
            items: "OperationEvents",
            body: json!({"OperationId": registration_a}),
        },
        Case {
            label: "ListConfigurationCheckOperations of one application".to_string(),
            path: CHECK_OPERATIONS,
            items: "ConfigurationCheckOperations",
            body: json!({"ApplicationId": APPLICATION_A}),
        },
        Case {
            label: "ListConfigurationCheckDefinitions over the service's catalogue".to_string(),
            path: CHECK_DEFINITIONS,
            items: "ConfigurationChecks",
            body: json!({}),
        },
        Case {
            label: "ListSubCheckResults of one configuration check run".to_string(),
            path: SUB_CHECK_RESULTS,
            items: "SubCheckResults",
            body: json!({"OperationId": runs[0]}),
        },
        Case {
            label: "ListSubCheckRuleResults of one sub-check result".to_string(),
            path: RULE_RESULTS,
            items: "RuleResults",
            body: json!({"SubCheckResultId": stored[0].id}),
        },
    ];

    (emulator, cases)
}

/// RULE: the token a listing hands out is the ONE value that resumes its page — a
/// re-rendering of the same bytes in any other case is a value the listing never issued, so
/// it is refused with the 400 `ValidationException` naming the member and the value, and the
/// listing's own paging is left reporting every item exactly once.
#[tokio::test]
async fn a_token_respelt_in_another_case_is_refused_by_every_paged_listing() {
    let (emulator, cases) = fixture().await;

    for case in &cases {
        let label = &case.label;

        // What the listing holds, before any re-spelled token is presented to it.
        let whole = walk(&emulator, case, None).await;
        assert!(
            whole.len() >= 2,
            "case {label:?}: the row needs the listing to hold at least two items, got {}",
            whole.len()
        );

        // The token the listing hands out, one item in.
        let first = request(&emulator, case, Some(1), None).await;
        assert_eq!(
            first.status, 200,
            "case {label:?}: expected 200, got {first:?}"
        );
        let token = next_token(&first).unwrap_or_else(|| {
            panic!("case {label:?}: expected the listing to hand out a token, got {first:?}")
        });

        // It is minted in lower-case hexadecimal and nothing else, which is what makes any
        // other case a spelling the listing never handed out.
        assert!(
            token
                .chars()
                .all(|digit| digit.is_ascii_digit() || ('a'..='f').contains(&digit)),
            "case {label:?}: expected a lower-case hexadecimal token, got {token:?}"
        );

        // The listing resumes from the token it issued.
        let resumed = request(&emulator, case, Some(1), Some(&token)).await;
        assert_eq!(
            resumed.status, 200,
            "case {label:?}: a listing resumes from its own token, got {resumed:?}"
        );
        let resumed_items = items(&resumed, case.items);
        assert_eq!(
            resumed_items,
            whole[1..2].to_vec(),
            "case {label:?}: expected the one item after the first, got {resumed_items:?}"
        );

        let spellings = respellings(&token);
        assert!(
            !spellings.is_empty(),
            "case {label:?}: expected the token {token:?} to have another rendering"
        );
        for (spelling, respelt) in &spellings {
            // The re-spelling carries the very bytes the issued token does, so what the
            // listing answers below is about the spelling alone.
            assert_eq!(
                ::hex::decode(respelt).ok(),
                ::hex::decode(&token).ok(),
                "case {label:?} / {spelling}: {respelt:?} must carry the bytes of {token:?}"
            );
            assert_ne!(
                respelt, &token,
                "case {label:?} / {spelling}: the re-spelling must differ from the token"
            );

            let refused = request(&emulator, case, None, Some(respelt)).await;
            assert_eq!(
                refused.status, 400,
                "case {label:?} / {spelling} ({respelt:?}): expected 400, got {refused:?}"
            );
            assert_eq!(
                refused.code(),
                VALIDATION_EXCEPTION,
                "case {label:?} / {spelling}: expected {VALIDATION_EXCEPTION}, got {refused:?}"
            );
            let expected = format!("NextToken {respelt} is not a valid pagination token");
            let stated = message(&refused);
            assert_eq!(
                stated, expected,
                "case {label:?} / {spelling}: expected {expected:?}, got {stated:?}"
            );
        }

        // And the refusals left the listing reporting every item it holds, exactly once and
        // in one order, whatever page size it is walked at — including from its own token.
        let again = request(&emulator, case, Some(1), Some(&token)).await;
        assert_eq!(
            items(&again, case.items),
            whole[1..2].to_vec(),
            "case {label:?}: the issued token still resumes after a re-spelling was refused, \
             got {again:?}"
        );
        for max_results in [Some(1), Some(2), None] {
            let walked = walk(&emulator, case, max_results).await;
            assert_eq!(
                walked, whole,
                "case {label:?} at MaxResults {max_results:?}: expected every item exactly \
                 once, got {walked:?}"
            );
        }
    }
}
