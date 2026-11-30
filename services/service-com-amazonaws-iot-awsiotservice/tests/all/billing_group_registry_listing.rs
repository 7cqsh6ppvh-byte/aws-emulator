// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP coverage of `ListBillingGroups`: the reader of the account's billing
//! group registry.
//!
//! Every case drives the real wire path — `MultiServiceRouter::dispatch` over a restJson1
//! `GET /billing-groups` — so what is asserted is what an AWS SDK client would see, not an
//! internal function's return value.
//!
//! The rules under test:
//!
//! * the listing reports every billing group the account holds — "Lists the billing groups
//!   you have created" — each with the ARN its own record carries, so the listing and
//!   `DescribeBillingGroup` cannot disagree, and a group that was deleted is gone from it;
//! * `namePrefixFilter` — "Limit the results to billing groups whose names have the given
//!   prefix" — reports a group only when its own name starts with it, and an account with no
//!   matching group answers an EMPTY list rather than a refusal;
//! * the listing is `@paginated` (`inputToken nextToken`, `items billingGroups`,
//!   `pageSize maxResults`, `smithy_query(query="operation",operation="ListBillingGroups")`),
//!   so `maxResults` bounds a page and the listing's own token resumes where that page
//!   stopped; a token another listing issued is refused `InvalidRequestException` (400);
//! * the listing is a read: it changes neither the registry nor any record in it.
//!
//! The table spans what the rules generalise over: how many groups the account holds, the
//! form and length of each name within the modelled `length 1..128, pattern
//! ^[a-zA-Z0-9:_-]+$`, which prefix the caller filters on, and the page size it asks for.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_iot_awsiotservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The account id this emulator serves (`engine::emulator_account_id`), which the ARNs of
/// this account's records carry.
const ACCOUNT_ID: &str = "000000000000";

/// The region every request in this suite is signed for.
const REGION: &str = "eu-west-1";

/// The wire error shape of a request the service cannot make sense of.
const INVALID_REQUEST: &str = "InvalidRequestException";

/// The longest name a billing group admits: `BillingGroupName` is `length 1..128, pattern
/// ^[a-zA-Z0-9:_-]+$` (`smithy_query(query="operation",operation="ListBillingGroups")`).
const MAX_NAME_LEN: usize = 128;

/// A SigV4 `Authorization` header whose credential scope names the `iot` signing name: the
/// scope is how the router picks the claiming service. The signature itself is never checked
/// here — the harness turns request authentication off, exactly as an unauthenticated
/// emulator runs.
fn signed_for_iot() -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDTESTIOT/20260101/{REGION}/iot/aws4_request, \
         SignedHeaders=host;x-amz-date, Signature=0000"
    )
}

/// One response, reduced to what a client branches on.
#[derive(Debug)]
struct Reply {
    status: u16,
    body: Value,
}

impl Reply {
    /// A string member of the body, or `None` when it is absent or not a string.
    fn text(&self, name: &str) -> Option<String> {
        self.body
            .get(name)
            .and_then(Value::as_str)
            .map(str::to_string)
    }

    /// The error shape an SDK branches on, as this service names it in the body.
    fn error_code(&self) -> Option<String> {
        self.text("__type")
    }

    /// The `(groupName, groupArn)` pairs this page reports, in the order it carries them.
    fn groups(&self) -> Vec<(String, String)> {
        self.body
            .get("billingGroups")
            .and_then(Value::as_array)
            .map(|groups| {
                groups
                    .iter()
                    .map(|group| {
                        (
                            group["groupName"].as_str().unwrap_or_default().to_string(),
                            group["groupArn"].as_str().unwrap_or_default().to_string(),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Just the names this page reports.
    fn group_names(&self) -> Vec<String> {
        self.groups().into_iter().map(|(name, _)| name).collect()
    }

    /// The token that resumes this listing after the page, when it is truncated.
    fn next_token(&self) -> Option<String> {
        self.text("nextToken")
    }

    /// The `billingGroupArn` a read of one group reports.
    fn group_arn(&self) -> Option<String> {
        self.text("billingGroupArn")
    }
}

/// The emulator under test: ONE shared engine with the IoT service mounted on it, reached
/// the way the production router reaches it.
struct Emulator {
    router: MultiServiceRouter,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(engine));
        Self { router }
    }

    async fn call(&self, method: &str, path: &str, body: Option<&Value>) -> Reply {
        let payload = body.map_or_else(Vec::new, |value| {
            serde_json::to_vec(value).expect("a request body serializes")
        });
        let request = http::Request::builder()
            .method(method)
            .uri(format!("https://iot.{REGION}.amazonaws.com{path}"))
            .header("authorization", signed_for_iot())
            .header("content-type", "application/json")
            .body(bytes::Bytes::from(payload))
            .expect("a well-formed request");

        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let bytes = response.into_body();
        let body = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap_or(Value::Null)
        };
        Reply { status, body }
    }

    /// `CreateBillingGroup`, bound to `POST /billing-groups/{billingGroupName}`.
    async fn create_group(&self, name: &str) -> Reply {
        self.call("POST", &format!("/billing-groups/{name}"), Some(&json!({})))
            .await
    }

    /// `DescribeBillingGroup`, bound to `GET /billing-groups/{billingGroupName}`.
    async fn describe_group(&self, name: &str) -> Reply {
        self.call("GET", &format!("/billing-groups/{name}"), None)
            .await
    }

    /// `DeleteBillingGroup`, bound to `DELETE /billing-groups/{billingGroupName}`.
    async fn delete_group(&self, name: &str) -> Reply {
        self.call("DELETE", &format!("/billing-groups/{name}"), None)
            .await
    }

    /// `ListBillingGroups`, bound to `GET /billing-groups`; `maxResults`, `nextToken` and
    /// `namePrefixFilter` are all `@httpQuery` members.
    async fn list_groups(&self, query: &str) -> Reply {
        let path = if query.is_empty() {
            "/billing-groups".to_string()
        } else {
            format!("/billing-groups?{query}")
        };
        self.call("GET", &path, None).await
    }
}

/// `arn:aws:iot:<region>:<account>:billinggroup/<name>` — the ARN the registry mints for a
/// group, which the listing reports beside its name.
fn billing_group_arn(name: &str) -> String {
    format!("arn:aws:iot:{REGION}:{ACCOUNT_ID}:billinggroup/{name}")
}

/// The names every case below registers. They differ along what the rule generalises over:
/// the form and length of a name within the modelled `length 1..128, pattern
/// ^[a-zA-Z0-9:_-]+$`, shared prefixes of different lengths, and an uppercase initial, so the
/// order and the prefix match under test are the registry's rather than ours.
fn registered_names() -> Vec<String> {
    vec![
        "metered-fleet".to_string(),
        "metered-fleet-eu".to_string(),
        "metered_fleet".to_string(),
        "EU:billing_group-9".to_string(),
        "b".to_string(),
        "z".repeat(MAX_NAME_LEN),
    ]
}

/// RULE: the listing reports every group the account holds, each with the ARN its own record
/// carries, and an account holding none answers an empty list.
#[tokio::test]
async fn the_listing_reports_every_group_the_account_holds() {
    let emulator = Emulator::new();
    // An account that holds no group: "nothing matches" is an answer, not a refusal.
    let empty = emulator.list_groups("").await;
    assert_eq!(
        empty.status, 200,
        "case an account holding no group: expected 200, got {empty:?}"
    );
    assert_eq!(
        empty.group_names(),
        Vec::<String>::new(),
        "case an account holding no group: expected an empty list, got {empty:?}"
    );

    for name in registered_names() {
        assert_eq!(
            emulator.create_group(&name).await.status,
            200,
            "group {name:?}: the create must succeed"
        );
    }
    let mut expected: Vec<(String, String)> = registered_names()
        .into_iter()
        .map(|name| (name.clone(), billing_group_arn(&name)))
        .collect();
    expected.sort();

    let listed = emulator.list_groups("maxResults=250").await;
    assert_eq!(
        listed.status, 200,
        "expected the listing to succeed, got {listed:?}"
    );
    assert_eq!(
        listed.groups(),
        expected,
        "expected {expected:?}, got {:?}",
        listed.groups()
    );
    // The ARN the listing reports is the one the group's own reader reports.
    for (name, arn) in &expected {
        let read = emulator.describe_group(name).await;
        assert_eq!(
            read.group_arn().as_ref(),
            Some(arn),
            "group {name:?}: expected the reader to report {arn:?}, got {read:?}"
        );
    }

    // The listing is a read: a second one reports the same page.
    let again = emulator.list_groups("maxResults=250").await;
    assert_eq!(
        again.body, listed.body,
        "expected a second listing to report the same page, got {again:?}"
    );

    // A group that stops existing stops being listed, and the others are untouched.
    assert_eq!(
        emulator.delete_group("metered-fleet").await.status,
        200,
        "the group must be deletable"
    );
    let after_delete = emulator.list_groups("maxResults=250").await;
    expected.retain(|(name, _)| name != "metered-fleet");
    assert_eq!(
        after_delete.groups(),
        expected,
        "expected the deleted group gone and the rest kept, got {:?}",
        after_delete.groups()
    );
}

/// RULE: `namePrefixFilter` reports a group only when its own name starts with the prefix.
#[tokio::test]
async fn the_name_prefix_filter_selects_by_prefix() {
    let emulator = Emulator::new();
    for name in registered_names() {
        assert_eq!(
            emulator.create_group(&name).await.status,
            200,
            "group {name:?}: the create must succeed"
        );
    }

    // The rows span what the rule generalises over: a prefix several names share, one that
    // selects a single group, a whole name, a prefix in the wrong case (the match is on the
    // name as stored), a name at the modelled ceiling, and one nothing starts with.
    let ceiling = "z".repeat(MAX_NAME_LEN);
    let filters: Vec<(&str, String, Vec<String>)> = vec![
        (
            "a prefix several names share",
            "metered".to_string(),
            vec![
                "metered-fleet".to_string(),
                "metered-fleet-eu".to_string(),
                "metered_fleet".to_string(),
            ],
        ),
        (
            "a prefix one hyphenated family shares",
            "metered-".to_string(),
            vec![
                "metered-fleet".to_string(),
                "metered-fleet-eu".to_string(),
            ],
        ),
        (
            "a whole stored name",
            "metered-fleet-eu".to_string(),
            vec!["metered-fleet-eu".to_string()],
        ),
        ("a single-character prefix", "b".to_string(), vec![
            "b".to_string()
        ]),
        (
            "a prefix in another case",
            "Metered".to_string(),
            Vec::new(),
        ),
        (
            "a prefix at the modelled ceiling",
            ceiling.clone(),
            vec![ceiling.clone()],
        ),
        (
            "a prefix nothing starts with",
            "absent".to_string(),
            Vec::new(),
        ),
    ];
    for (label, prefix, mut expected) in filters {
        let filtered = emulator
            .list_groups(&format!("maxResults=250&namePrefixFilter={prefix}"))
            .await;
        assert_eq!(
            filtered.status, 200,
            "case {label:?}: expected 200, got {filtered:?}"
        );
        expected.sort();
        assert_eq!(
            filtered.group_names(),
            expected,
            "case {label:?}: expected {expected:?}, got {:?}",
            filtered.group_names()
        );
    }
}

/// RULE: the listing is paginated, so `maxResults` bounds a page and the token it answers
/// with resumes exactly where that page stopped, over the registry's order.
#[tokio::test]
async fn the_listing_pages_over_the_registry() {
    let emulator = Emulator::new();
    let names = registered_names();
    for name in &names {
        assert_eq!(
            emulator.create_group(name).await.status,
            200,
            "group {name:?}: the create must succeed"
        );
    }
    let mut whole = names.clone();
    whole.sort();

    // The rows span the page sizes the rule generalises over: one at a time, two, exactly the
    // registry, one more than it, and the modelled `maxResults` ceiling (range 1..250).
    for page_size in [1usize, 2, 6, 7, 250] {
        let mut seen: Vec<String> = Vec::new();
        let mut query = format!("maxResults={page_size}");
        // Every page carries at least one row, so the walk cannot outrun the registry.
        for _ in 0..=names.len() {
            let page = emulator.list_groups(&query).await;
            assert_eq!(
                page.status, 200,
                "case maxResults={page_size}: expected 200, got {page:?}"
            );
            let group_names = page.group_names();
            assert!(
                group_names.len() <= page_size,
                "case maxResults={page_size}: a page holds at most {page_size}, got \
                 {group_names:?}"
            );
            seen.extend(group_names);
            match page.next_token() {
                Some(token) => query = format!("maxResults={page_size}&nextToken={token}"),
                None => break,
            }
        }
        assert_eq!(
            seen, whole,
            "case maxResults={page_size}: expected every group once, in the registry's order, \
             got {seen:?}"
        );
    }

    // A filtered listing pages over its own selection, and its token belongs to THAT listing:
    // a token issued under a different filter is refused rather than silently resuming
    // another selection.
    let filtered_token = emulator
        .list_groups("maxResults=1&namePrefixFilter=metered")
        .await
        .next_token()
        .expect("a truncated filtered listing answers a token");
    let foreign: Vec<(&str, String)> = vec![
        ("a token that is not a token at all", "nextToken=not-a-token".to_string()),
        (
            "a token issued under another filter",
            format!("nextToken={filtered_token}"),
        ),
    ];
    for (label, query) in foreign {
        let refused = emulator.list_groups(&query).await;
        assert_eq!(
            refused.status, 400,
            "case {label:?}: expected a 400 refusal, got {refused:?}"
        );
        assert_eq!(
            refused.error_code().as_deref(),
            Some(INVALID_REQUEST),
            "case {label:?}: expected {INVALID_REQUEST}, got {refused:?}"
        );
    }

    // That same token resumes the listing it WAS issued for.
    let resumed = emulator
        .list_groups(&format!(
            "maxResults=250&namePrefixFilter=metered&nextToken={filtered_token}"
        ))
        .await;
    assert_eq!(
        resumed.status, 200,
        "expected the filtered listing to resume, got {resumed:?}"
    );
    assert_eq!(
        resumed.group_names(),
        vec![
            "metered-fleet-eu".to_string(),
            "metered_fleet".to_string()
        ],
        "expected the rest of the filtered listing, got {:?}",
        resumed.group_names()
    );
}
