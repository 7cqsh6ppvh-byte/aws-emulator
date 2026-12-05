// SPDX-License-Identifier: CC0-1.0

//! The page window every paginated listing of `codestar-notifications` answers with, on
//! the ASSEMBLED emulator (`aws_emulator_router::build_router`, every service mounted, the
//! same dispatch a signed client reaches).
//!
//! RULE under test: **one page of a listing holds the first `MaxResults` items of the
//! request's order from the position its `NextToken` resumed at, and ends on a `NextToken`
//! that resumes one position past the item the page ended on only when the order still
//! held more** — so a client that follows the tokens sees every matching item exactly once,
//! in the listing's own order, whatever page size it asks for and whatever the listing
//! pages over; and a token this service never minted is refused with HTTP 400
//! `InvalidNextTokenException`, naming the rejected input member and echoing the token, by
//! every one of them.
//!
//! The three paginated operations page over three different populations — the published
//! event-type catalog, the account's notification rules, the account's targets — and the
//! rows below differ along what the rule generalises over: which listing serves the
//! request, whether the order is narrowed by `Filters` (a narrowing whose matches are NOT
//! contiguous in the order included), and the page size (the modelled minimum, sizes that
//! divide each population evenly and unevenly, and the modelled maximum).
//!
//! Why it lives beside the router's suites: the assembled router is the surface a client
//! dials, and this walk is the one a paginating SDK client performs.

use std::collections::BTreeSet;

use aws_emulator_router::{build_router, new_engine};
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every request below is signed for — a listing names its own Region's
/// resources.
const REGION: &str = "us-west-2";

/// The page sizes every order is walked at: `MaxResults`' modelled minimum, sizes that
/// divide the populations evenly and unevenly, and its modelled maximum
/// (`smithy_query(query="shape",shape="MaxResults")`: `@range min 1 max 100`).
const PAGE_SIZES: [i64; 5] = [1, 2, 3, 5, 100];

/// A bound on how many pages one walk may take: every population below is far smaller, so
/// a token rule that never terminates fails the case instead of hanging it.
const MAX_PAGES: usize = 256;

/// How many notification rules the account is seeded with.
const SEEDED_RULES: usize = 6;

/// The event type all but one seeded rule watches, so an `EVENT_TYPE_ID` narrowing selects
/// a set that is not contiguous in creation order. It is an id the published catalog holds.
const SHARED_EVENT_TYPE: &str = "codepipeline-pipeline-manual-approval-needed";

/// The event type the one remaining rule watches instead.
const OTHER_EVENT_TYPE: &str = "codebuild-project-build-state-failed";

/// One paginated listing: the path a request reaches it at, the output member it reports
/// its page in, the member that identifies one entry of that page, and one `Filters`
/// narrowing of its own filter-name enum.
struct Listing {
    path: &'static str,
    member: &'static str,
    key: &'static str,
    narrowing: (&'static str, &'static str),
}

/// Every paginated operation of this service, each with a narrowing whose matches are not
/// contiguous in the order the listing pages over.
const LISTINGS: &[Listing] = &[
    Listing {
        path: "/listEventTypes",
        member: "EventTypes",
        key: "EventTypeId",
        // `ListEventTypesFilterName`'s `SERVICE_NAME`
        // (`smithy_query(query="shape",shape="ListEventTypesFilterName")`): the catalog
        // publishes this service's entries at positions another service's entry sits
        // between.
        narrowing: ("SERVICE_NAME", "CodePipeline"),
    },
    Listing {
        path: "/listNotificationRules",
        member: "NotificationRules",
        key: "Arn",
        // `ListNotificationRulesFilterName`'s `EVENT_TYPE_ID`
        // (`smithy_query(query="shape",shape="ListNotificationRulesFilterName")`).
        narrowing: ("EVENT_TYPE_ID", SHARED_EVENT_TYPE),
    },
    Listing {
        path: "/listTargets",
        member: "Targets",
        key: "TargetAddress",
        // `ListTargetsFilterName`'s `TARGET_TYPE`
        // (`smithy_query(query="shape",shape="ListTargetsFilterName")`): one seeded target
        // is of another type, and it is registered between the SNS ones.
        narrowing: ("TARGET_TYPE", "SNS"),
    },
];

/// Values `NextToken`'s modelled pattern (`^[\w/+=]+$`) admits, so each reaches the
/// handler, but that no page of this service ever issued. They differ along length
/// (a single character included), whether the value is hexadecimal at all, whether it
/// decodes to text this service could have minted, and whether it carries the `/+=`
/// characters the pattern allows.
const FOREIGN_TOKENS: [&str; 6] = [
    "notarealtoken",
    "7",
    "AAAA==",
    "a/b+c=",
    "76393a33",
    "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
];

/// One emulator, assembled as the binary assembles it, with an empty store.
fn emulator() -> MultiServiceRouter {
    let mut router = build_router(new_engine());
    // Signature verification is the emulator's own concern: switch it off so the suite
    // exercises the handlers rather than SigV4.
    router.set_request_authentication(false);
    router
}

/// POST one restJson1 request to this service, signed for [`REGION`] — the credential
/// scope the router routes on — and return its status and parsed body, with the wire error
/// code (restJson1 puts it in `x-amzn-errortype`) carried into the body a case asserts on.
async fn post(router: &MultiServiceRouter, path: &str, body: &Value) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri(format!(
            "https://codestar-notifications.{REGION}.amazonaws.com{path}"
        ))
        .header("host", format!("codestar-notifications.{REGION}.amazonaws.com"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDCODESTARPAGE/20260101/{REGION}/codestar-notifications/aws4_request, \
                 SignedHeaders=host, Signature=0000"
            ),
        )
        .header("content-type", "application/json")
        .body(bytes::Bytes::from(
            serde_json::to_vec(body).expect("the request body serializes"),
        ))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let error_type = response
        .headers()
        .get("x-amzn-errortype")
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    let raw = response.into_body();
    let mut parsed: Value = if raw.is_empty() {
        Value::Object(serde_json::Map::new())
    } else {
        serde_json::from_slice(&raw)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&raw).to_string()))
    };
    if let (Some(code), Some(object)) = (error_type, parsed.as_object_mut()) {
        object.insert("__errorType".to_string(), Value::String(code));
    }
    (status, parsed)
}

/// POST a request that must succeed, and return its body.
async fn ok(router: &MultiServiceRouter, case: &str, path: &str, body: &Value) -> Value {
    let (status, parsed) = post(router, path, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from {path}, got {status} with {parsed}"
    );
    parsed
}

/// The wire error code of a failed call.
fn error_code(body: &Value) -> String {
    body.get("__errorType")
        .and_then(Value::as_str)
        .or_else(|| body.get("__type").and_then(Value::as_str))
        .unwrap_or("<none>")
        .to_string()
}

/// The `Message` member of an error body.
fn message(body: &Value) -> String {
    body.get("Message")
        .or_else(|| body.get("message"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// Seed the account: [`SEEDED_RULES`] notification rules in creation order, each notifying
/// its own SNS topic, one of them also an `AWSChatbotSlack` configuration registered
/// between two SNS topics, and that same one watching another event type — so each
/// narrowing in [`LISTINGS`] selects a set with a gap in it.
async fn seed(router: &MultiServiceRouter) {
    for index in 0..SEEDED_RULES {
        let odd_one_out = index == 2;
        let mut targets = vec![json!({
            "TargetType": "SNS",
            "TargetAddress": format!("arn:aws:sns:{REGION}:123456789012:paging-topic-{index}"),
        })];
        if odd_one_out {
            targets.push(json!({
                "TargetType": "AWSChatbotSlack",
                "TargetAddress":
                    "arn:aws:chatbot::123456789012:chat-configuration/slack-channel/paging",
            }));
        }
        let event_type = if odd_one_out {
            OTHER_EVENT_TYPE
        } else {
            SHARED_EVENT_TYPE
        };
        ok(
            router,
            "seed",
            "/createNotificationRule",
            &json!({
                "Name": format!("paging-rule-{index}"),
                "Resource": format!("arn:aws:codecommit:{REGION}:123456789012:paging-repo-{index}"),
                "DetailType": if index % 2 == 0 { "FULL" } else { "BASIC" },
                "EventTypeIds": [event_type],
                "Targets": targets,
            }),
        )
        .await;
    }
}

/// One page of a walk: the entry keys it named, and the `NextToken` it ended on.
struct Page {
    keys: Vec<String>,
    next_token: Option<String>,
}

/// Walk one listing from its first page at `page_size`, following ONLY the tokens the
/// service itself issues, and return the pages it answered with.
async fn walk(
    router: &MultiServiceRouter,
    case: &str,
    listing: &Listing,
    narrowing: Option<(&str, &str)>,
    page_size: i64,
) -> Vec<Page> {
    let mut request = json!({ "MaxResults": page_size });
    if let Some((name, value)) = narrowing {
        request["Filters"] = json!([{ "Name": name, "Value": value }]);
    }
    let mut pages: Vec<Page> = Vec::new();
    loop {
        let body = ok(router, case, listing.path, &request).await;
        let Some(entries) = body.get(listing.member).and_then(Value::as_array).cloned() else {
            panic!(
                "case {case:?}: expected a {} list in the page, got {body}",
                listing.member
            );
        };
        let keys: Vec<String> = entries
            .iter()
            .map(|entry| {
                entry
                    .get(listing.key)
                    .and_then(Value::as_str)
                    .unwrap_or_else(|| {
                        panic!(
                            "case {case:?}: expected a {} on every entry, got {entry}",
                            listing.key
                        )
                    })
                    .to_string()
            })
            .collect();
        let next_token = body
            .get("NextToken")
            .and_then(Value::as_str)
            .map(str::to_string);
        pages.push(Page {
            keys,
            next_token: next_token.clone(),
        });
        assert!(
            pages.len() <= MAX_PAGES,
            "case {case:?}: expected the walk to end within {MAX_PAGES} pages, still paging \
             after {} with token {next_token:?}",
            pages.len()
        );
        match next_token {
            Some(token) => request["NextToken"] = Value::String(token),
            None => return pages,
        }
    }
}

/// RULE: every paginated listing answers the same page window — a full page while the
/// order holds more, a token resuming one position past the item the page ended on, no
/// token on the page that empties the order — so the pages of a walk are exactly the whole
/// matching order, each entry once, in the listing's order.
#[tokio::test]
async fn every_listing_answers_the_same_page_window() {
    let router = emulator();
    seed(&router).await;

    for listing in LISTINGS {
        for narrowing in [None, Some(listing.narrowing)] {
            let label = narrowing.map_or_else(
                || "no Filters".to_string(),
                |(name, value)| format!("Filters {name}={value}"),
            );

            // The whole matching order, read at the modelled maximum page size: every
            // population here is smaller than one such page, so it arrives in one page
            // with no token.
            let whole_case = format!("{} ({label}), whole order", listing.path);
            let whole = walk(&router, &whole_case, listing, narrowing, 100).await;
            assert_eq!(
                whole.len(),
                1,
                "case {whole_case:?}: expected the whole order in one page of 100, got {} pages",
                whole.len()
            );
            let expected = &whole[0].keys;
            assert!(
                expected.len() > 1,
                "case {whole_case:?}: expected a seeded order worth paging, got {expected:?}"
            );
            let distinct: BTreeSet<&String> = expected.iter().collect();
            assert_eq!(
                distinct.len(),
                expected.len(),
                "case {whole_case:?}: expected each entry once, got {expected:?}"
            );

            for page_size in PAGE_SIZES {
                let case = format!("{} ({label}) at MaxResults {page_size}", listing.path);
                let size = usize::try_from(page_size).expect("a positive page size");
                let pages = walk(&router, &case, listing, narrowing, page_size).await;

                let wanted_pages = expected.len().div_ceil(size);
                assert_eq!(
                    pages.len(),
                    wanted_pages,
                    "case {case:?}: expected {wanted_pages} pages for {} entries, got {}",
                    expected.len(),
                    pages.len()
                );
                for (index, page) in pages.iter().enumerate() {
                    if index + 1 == pages.len() {
                        assert!(
                            page.next_token.is_none(),
                            "case {case:?}: expected no NextToken on the page that empties the \
                             order, got {:?}",
                            page.next_token
                        );
                        assert!(
                            !page.keys.is_empty() && page.keys.len() <= size,
                            "case {case:?}: expected 1..={size} entries on the final page, got {:?}",
                            page.keys
                        );
                    } else {
                        assert!(
                            page.next_token.is_some(),
                            "case {case:?}: expected a NextToken on page {index}, which left \
                             entries over, got none"
                        );
                        assert_eq!(
                            page.keys.len(),
                            size,
                            "case {case:?}: expected a full page of {size} at page {index}, got \
                             {:?}",
                            page.keys
                        );
                    }
                }

                let walked: Vec<String> = pages.iter().flat_map(|page| page.keys.clone()).collect();
                assert_eq!(
                    &walked, expected,
                    "case {case:?}: expected the whole matching order once, in order, got \
                     {walked:?}"
                );
            }
        }
    }
}

/// RULE: a `NextToken` this service did not mint is refused with HTTP 400
/// `InvalidNextTokenException`, whose message names the rejected input member and echoes
/// the token the request submitted — the same refusal from every paginated listing.
#[tokio::test]
async fn a_token_no_page_minted_is_refused_the_same_way_by_every_listing() {
    let router = emulator();
    // Give the rule and target listings something to page over, so a refusal is the
    // token's and not an empty store's.
    seed(&router).await;

    for listing in LISTINGS {
        for token in FOREIGN_TOKENS {
            let case = format!("{} with {token:?}", listing.path);
            let (status, body) = post(&router, listing.path, &json!({ "NextToken": token })).await;
            assert_eq!(
                status, 400,
                "case {case:?}: expected HTTP 400, got {status} with {body}"
            );
            assert_eq!(
                error_code(&body),
                "InvalidNextTokenException",
                "case {case:?}: expected InvalidNextTokenException, got {body}"
            );
            let wanted = format!("Invalid nextToken parameter {token}.");
            assert_eq!(
                message(&body),
                wanted,
                "case {case:?}: expected {wanted:?}, got {body}"
            );
        }
    }
}
