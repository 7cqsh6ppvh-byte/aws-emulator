// SPDX-License-Identifier: CC0-1.0

//! The identity a `ListNotificationRules` page reports for a notification rule, on the
//! ASSEMBLED emulator (`aws_emulator_router::build_router`, every service mounted, the
//! same dispatch a signed client reaches).
//!
//! RULE under test: **a notification rule's identifier is drawn for that rule when the
//! rule is created and is what every listing reports for it — `NotificationRuleSummary.Id`
//! is a `NotificationRuleId` (modelled `@length` 1..40) byte-for-byte the resource segment
//! after `notificationrule/` in that same entry's `Arn` — however the listing is narrowed
//! by `Filters`, split by `MaxResults`, resumed through a `NextToken`, or interleaved with
//! later changes to the account.** Narrowing and paging decide only WHICH rules a page
//! names; a later call decides what a rule watches, who it notifies and how it is
//! labelled. Neither ever re-identifies a rule a page still names.
//!
//! The suites assert that over a SET of inputs rather than one recorded request: the
//! seeded rules differ in the service that owns the resource they watch, their detail
//! type, status, event-type count, target count (the modelled minimum of zero included)
//! and tag count; the narrowings span every `ListNotificationRulesFilterName` value, one
//! value and two ORed for a name, two names ANDed, and a value nothing carries; and the
//! page sizes span the modelled minimum, a size that splits the population, the modelled
//! maximum and no `MaxResults` at all. The second suite spans the kinds of change that
//! can land between two pages of one walk.
//!
//! Why it lives beside the router's suites: the identity a listing reports is what a
//! client correlates a rule by across the whole emulator, and the assembled router is the
//! surface that client dials — the service crate's own suites drive the same rule through
//! a single-service harness.

use std::collections::{BTreeMap, BTreeSet};

use aws_emulator_router::{build_router, new_engine};
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every request below is signed for: the rules a listing names are the ones
/// of the caller's own Region.
const REGION: &str = "us-west-2";

/// `NotificationRuleId`'s modelled bounds
/// (`smithy_query(query="shape",shape="NotificationRuleId")`: `@length min 1 max 40`).
const ID_LENGTH_BOUNDS: std::ops::RangeInclusive<usize> = 1..=40;

/// The members a `NotificationRuleSummary` carries, sorted: the WHOLE shape
/// (`smithy_query(query="shape",shape="NotificationRuleSummary")` — `Id` ->
/// `NotificationRuleId`, `Arn` -> `NotificationRuleArn`) and no others.
const SUMMARY_MEMBERS: [&str; 2] = ["Arn", "Id"];

/// The filter names a listing may be narrowed by — `ListNotificationRulesFilterName`'s own
/// values (`smithy_query(query="shape",shape="ListNotificationRulesFilterName")`:
/// `EVENT_TYPE_ID`, `CREATED_BY`, `RESOURCE`, `TARGET_ADDRESS`).
const FILTER_NAMES: [&str; 4] = ["EVENT_TYPE_ID", "CREATED_BY", "RESOURCE", "TARGET_ADDRESS"];

/// The page sizes every narrowing is read at: `MaxResults`' modelled minimum, a size that
/// splits the seeded population over several pages, its modelled maximum
/// (`smithy_query(query="shape",shape="MaxResults")`: `@range min 1 max 100`), and a
/// request carrying no `MaxResults` at all.
const PAGE_SIZES: [Option<i64>; 4] = [Some(1), Some(2), Some(100), None];

/// One emulator, assembled as the binary assembles it, with an empty store.
fn emulator() -> MultiServiceRouter {
    let mut router = build_router(new_engine());
    // Signature verification is the emulator's own concern: switch it off so the suite
    // exercises the handlers rather than SigV4.
    router.set_request_authentication(false);
    router
}

/// POST one restJson1 request to this service, signed for [`REGION`] — the credential
/// scope the router routes on — and return its status and parsed body.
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
                "AWS4-HMAC-SHA256 Credential=AKIDCODESTARTEST/20260101/{REGION}/codestar-notifications/aws4_request, \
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
    let raw = response.into_body();
    let parsed: Value = if raw.is_empty() {
        Value::Object(serde_json::Map::new())
    } else {
        serde_json::from_slice(&raw)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&raw).to_string()))
    };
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

/// A string member of an answer, or a panic naming the case: a member this suite reads is
/// one the operation always answers.
fn member(case: &str, body: &Value, name: &str) -> String {
    body.get(name)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: expected a {name} string in {body}"))
        .to_string()
}

/// The resource segment of a notification-rule ARN, after `notificationrule/`.
fn id_of_arn<'a>(case: &str, arn: &'a str) -> &'a str {
    arn.split_once(":notificationrule/")
        .map(|(_, id)| id)
        .unwrap_or_else(|| {
            panic!("case {case:?}: expected a notificationrule/ resource segment in {arn:?}")
        })
}

/// One rule to seed. The rows differ along what the identity rule generalises over: the
/// service that owns the watched resource, the detail type, the status (absent and both
/// values), how many event types the rule is wired to, how many targets it notifies
/// (zero, the modelled minimum, included) and whether it is tagged.
struct RuleRow {
    label: &'static str,
    name: &'static str,
    resource: &'static str,
    detail_type: &'static str,
    status: Option<&'static str>,
    /// Event type ids out of the catalog `ListEventTypes` publishes.
    event_type_ids: &'static [&'static str],
    targets: &'static [(&'static str, &'static str)],
    tags: &'static [(&'static str, &'static str)],
}

impl RuleRow {
    fn request(&self) -> Value {
        let mut body = json!({
            "Name": self.name,
            "Resource": self.resource,
            "DetailType": self.detail_type,
            "EventTypeIds": self.event_type_ids,
            "Targets": self
                .targets
                .iter()
                .map(|(target_type, address)| {
                    json!({ "TargetType": target_type, "TargetAddress": address })
                })
                .collect::<Vec<_>>(),
        });
        if let Some(status) = self.status {
            body["Status"] = json!(status);
        }
        if !self.tags.is_empty() {
            body["Tags"] = Value::Object(
                self.tags
                    .iter()
                    .map(|(key, value)| ((*key).to_string(), json!(value)))
                    .collect(),
            );
        }
        body
    }
}

/// A topic two of the seeded rules share, so a `TARGET_ADDRESS` narrowing selects more
/// than one rule.
const SHARED_TOPIC: &str = "arn:aws:sns:us-west-2:123456789012:shared-alerts";

/// An event type two of the seeded rules share, for the same reason.
const SHARED_EVENT_TYPE: &str = "codebuild-project-build-state-failed";

/// The rules every suite seeds, in creation order — the order a listing names them in.
const RULE_ROWS: &[RuleRow] = &[
    RuleRow {
        label: "codecommit repository, FULL, default status, one topic, one tag",
        name: "identity-repo-comments",
        resource: "arn:aws:codecommit:us-west-2:123456789012:MyRepo",
        detail_type: "FULL",
        status: None,
        event_type_ids: &["codecommit-repository-comments-on-commits"],
        targets: &[("SNS", SHARED_TOPIC)],
        tags: &[("Team", "dev")],
    },
    RuleRow {
        label: "codebuild project, BASIC, DISABLED, two event types, two targets, no tags",
        name: "identity_build_alerts",
        resource: "arn:aws:codebuild:us-west-2:123456789012:project/widget",
        detail_type: "BASIC",
        status: Some("DISABLED"),
        event_type_ids: &[SHARED_EVENT_TYPE, "codebuild-project-build-state-succeeded"],
        targets: &[
            ("SNS", SHARED_TOPIC),
            (
                "AWSChatbotSlack",
                "arn:aws:chatbot::123456789012:chat-configuration/slack-channel/eng",
            ),
        ],
        tags: &[],
    },
    RuleRow {
        label: "codepipeline pipeline, FULL, ENABLED, zero targets, two tags",
        name: "Identity Pipeline Watch",
        resource: "arn:aws:codepipeline:us-west-2:123456789012:release",
        detail_type: "FULL",
        status: Some("ENABLED"),
        event_type_ids: &["codepipeline-pipeline-pipeline-execution-failed"],
        targets: &[],
        tags: &[("Team", "platform"), ("env", "prod")],
    },
    RuleRow {
        label: "codedeploy application, BASIC, default status, its own topic, no tags",
        name: "identity-deploy-events",
        resource: "arn:aws:codedeploy:us-west-2:123456789012:application:app",
        detail_type: "BASIC",
        status: None,
        event_type_ids: &["codedeploy-application-deployment-succeeded"],
        targets: &[("SNS", "arn:aws:sns:us-west-2:123456789012:deploys")],
        tags: &[],
    },
    RuleRow {
        label: "a second codebuild project sharing the first's event type",
        name: "identity-build-shared-event",
        resource: "arn:aws:codebuild:us-west-2:123456789012:project/gadget",
        detail_type: "FULL",
        status: Some("ENABLED"),
        event_type_ids: &[SHARED_EVENT_TYPE],
        targets: &[("SNS", "arn:aws:sns:us-west-2:123456789012:gadget-builds")],
        tags: &[("env", "test")],
    },
];

/// A seeded rule: the row it was created from, the ARN the create answered and the
/// identity that ARN carries.
struct Seeded {
    row: &'static RuleRow,
    arn: String,
    id: String,
}

/// Create `rows` in order, and read the identity each create answered.
async fn seed(router: &MultiServiceRouter, rows: &'static [RuleRow]) -> Vec<Seeded> {
    let mut seeded = Vec::new();
    for row in rows {
        let created = ok(
            router,
            row.label,
            "/createNotificationRule",
            &row.request(),
        )
        .await;
        let arn = member(row.label, &created, "Arn");
        let id = id_of_arn(row.label, &arn).to_string();
        seeded.push(Seeded { row, arn, id });
    }
    seeded
}

/// The principal the seeded rules record as their `CreatedBy`, read back from the service
/// rather than spelled here: it is the caller's own, so it is the value a `CREATED_BY`
/// narrowing has to carry.
async fn created_by(router: &MultiServiceRouter, arn: &str) -> String {
    let described = ok(
        router,
        "the caller's principal",
        "/describeNotificationRule",
        &json!({ "Arn": arn }),
    )
    .await;
    member("the caller's principal", &described, "CreatedBy")
}

/// The `(Id, Arn)` pairs one page reports, read through the JSON types the model lays out:
/// `NotificationRules` is an array, every entry an object carrying exactly
/// [`SUMMARY_MEMBERS`], each a plain string. A member carried in any other form fails here
/// rather than being coerced away.
fn page_identities(case: &str, page: &Value) -> Vec<(String, String)> {
    let entries = page
        .get("NotificationRules")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("case {case:?}: expected a NotificationRules array in {page}"));
    entries
        .iter()
        .map(|entry| {
            let object = entry
                .as_object()
                .unwrap_or_else(|| panic!("case {case:?}: expected a summary object, got {entry}"));
            // Sorted, because the shape fixes WHICH members a summary carries and not the
            // order a JSON object happens to render them in.
            let members: BTreeSet<&str> = object.keys().map(String::as_str).collect();
            assert_eq!(
                members,
                BTreeSet::from(SUMMARY_MEMBERS),
                "case {case:?}: a summary carries exactly {SUMMARY_MEMBERS:?}, got {members:?}"
            );
            let id = object
                .get("Id")
                .and_then(Value::as_str)
                .unwrap_or_else(|| panic!("case {case:?}: expected a string Id in {entry}"))
                .to_string();
            let arn = object
                .get("Arn")
                .and_then(Value::as_str)
                .unwrap_or_else(|| panic!("case {case:?}: expected a string Arn in {entry}"))
                .to_string();
            (id, arn)
        })
        .collect()
}

/// Walk a whole listing, following `NextToken` to the end, and return the `(Id, Arn)`
/// pairs in the order the pages named them.
///
/// Every entry of every page is checked against the rule as it is read: the `Id` is within
/// `NotificationRuleId`'s modelled length and is byte-for-byte the resource segment of
/// that same entry's own `Arn`.
async fn list_identities(
    router: &MultiServiceRouter,
    case: &str,
    filters: &[(&str, Vec<String>)],
    max_results: Option<i64>,
) -> Vec<(String, String)> {
    let wire_filters: Vec<Value> = filters
        .iter()
        .flat_map(|(name, values)| {
            values
                .iter()
                .map(move |value| json!({ "Name": name, "Value": value }))
        })
        .collect();

    let mut pairs: Vec<(String, String)> = Vec::new();
    let mut next_token: Option<String> = None;
    // The seeded population is small, so a walk that has not ended by here is not paging.
    for _ in 0..=RULE_ROWS.len() + 2 {
        let mut request = json!({ "Filters": wire_filters });
        if let Some(size) = max_results {
            request["MaxResults"] = json!(size);
        }
        if let Some(token) = &next_token {
            request["NextToken"] = json!(token);
        }
        let page = ok(router, case, "/listNotificationRules", &request).await;
        let page_pairs = page_identities(case, &page);
        if let Some(size) = max_results {
            assert!(
                page_pairs.len() as i64 <= size,
                "case {case:?}: a page holds at most MaxResults={size} entries, got {}",
                page_pairs.len()
            );
        }
        for (id, arn) in &page_pairs {
            assert!(
                ID_LENGTH_BOUNDS.contains(&id.len()),
                "case {case:?}: NotificationRuleId is length 1..40, got {} for {id:?}",
                id.len()
            );
            assert_eq!(
                id.as_str(),
                id_of_arn(case, arn),
                "case {case:?}: a summary's Id is the resource segment of its own Arn {arn:?}, \
                 got {id:?}"
            );
        }
        pairs.extend(page_pairs);
        next_token = page
            .get("NextToken")
            .and_then(Value::as_str)
            .map(str::to_string);
        if next_token.is_none() {
            return pairs;
        }
    }
    panic!("case {case:?}: the listing never ran out of pages, got {pairs:?}")
}

/// Whether a seeded row satisfies one filter name's ORed values, as `Filters` documents
/// the four names the enum lists.
fn row_satisfies(
    case: &str,
    seeded: &Seeded,
    principal: &str,
    name: &str,
    values: &[String],
) -> bool {
    values.iter().any(|value| match name {
        "CREATED_BY" => principal == value,
        "EVENT_TYPE_ID" => seeded.row.event_type_ids.contains(&value.as_str()),
        "RESOURCE" => seeded.row.resource == value,
        "TARGET_ADDRESS" => seeded
            .row
            .targets
            .iter()
            .any(|(_, address)| address == value),
        other => panic!("case {case:?}: {other} is not one of {FILTER_NAMES:?}"),
    })
}

/// One narrowing: how it is reported, and the filters it ANDs together (each name carrying
/// the values it ORs).
struct Narrowing {
    case: String,
    filters: Vec<(&'static str, Vec<String>)>,
}

/// Every narrowing the first suite drives: the unfiltered listing, each filter name on its
/// own with one value and with two ORed, two names ANDed down to a single rule, two names
/// ANDed to nothing, and one value per name that no seeded rule carries.
fn narrowings(seeded: &[Seeded], principal: &str) -> Vec<Narrowing> {
    let one = |name: &'static str, values: Vec<String>| Narrowing {
        case: format!("{name} = {values:?}"),
        filters: vec![(name, values)],
    };
    vec![
        Narrowing {
            case: "unfiltered".to_string(),
            filters: Vec::new(),
        },
        one("RESOURCE", vec![seeded[0].row.resource.to_string()]),
        one(
            "RESOURCE",
            vec![
                seeded[0].row.resource.to_string(),
                seeded[2].row.resource.to_string(),
            ],
        ),
        one("EVENT_TYPE_ID", vec![SHARED_EVENT_TYPE.to_string()]),
        one(
            "EVENT_TYPE_ID",
            vec![
                SHARED_EVENT_TYPE.to_string(),
                "codecommit-repository-comments-on-commits".to_string(),
            ],
        ),
        one("TARGET_ADDRESS", vec![SHARED_TOPIC.to_string()]),
        one("CREATED_BY", vec![principal.to_string()]),
        Narrowing {
            case: "RESOURCE and EVENT_TYPE_ID, both of one rule".to_string(),
            filters: vec![
                ("RESOURCE", vec![seeded[1].row.resource.to_string()]),
                ("EVENT_TYPE_ID", vec![SHARED_EVENT_TYPE.to_string()]),
            ],
        },
        Narrowing {
            case: "RESOURCE and EVENT_TYPE_ID of two different rules".to_string(),
            filters: vec![
                ("RESOURCE", vec![seeded[0].row.resource.to_string()]),
                ("EVENT_TYPE_ID", vec![SHARED_EVENT_TYPE.to_string()]),
            ],
        },
        one(
            "RESOURCE",
            // A resource of a type the service supports that no seeded rule watches.
            vec!["arn:aws:codecommit:us-west-2:123456789012:NobodysRepo".to_string()],
        ),
        one(
            "TARGET_ADDRESS",
            vec!["arn:aws:sns:us-west-2:123456789012:nobody".to_string()],
        ),
        one(
            "CREATED_BY",
            vec!["arn:aws:iam::123456789012:user/somebody-else".to_string()],
        ),
    ]
}

/// RULE: every listing reports, for each rule it names, that rule's own drawn identity —
/// an `Id` within `NotificationRuleId`'s modelled length and byte-for-byte the resource
/// segment of that entry's own `Arn`, the one the create answered — however the listing is
/// narrowed by `Filters` or split by `MaxResults`, and twice over for the same request.
#[tokio::test]
async fn every_listed_rule_is_named_by_the_identity_its_create_answered() {
    let router = emulator();
    let seeded = seed(&router, RULE_ROWS).await;
    let principal = created_by(&router, &seeded[0].arn).await;

    // The identity the account was issued, per rule, as the creates answered it.
    let issued: BTreeMap<&str, &str> = seeded
        .iter()
        .map(|rule| (rule.arn.as_str(), rule.id.as_str()))
        .collect();
    assert_eq!(
        issued.len(),
        seeded.len(),
        "the seeding must have left one ARN per rule, got {issued:?}"
    );
    let distinct: BTreeSet<&str> = seeded.iter().map(|rule| rule.id.as_str()).collect();
    assert_eq!(
        distinct.len(),
        seeded.len(),
        "an identity is drawn per rule, so no two rules share one, got {distinct:?}"
    );

    for narrowing in narrowings(&seeded, &principal) {
        // What this narrowing selects, computed from the requests the rules were created
        // with: values ORed within one filter name, names ANDed across.
        let expected: Vec<(String, String)> = seeded
            .iter()
            .filter(|rule| {
                narrowing.filters.iter().all(|(name, values)| {
                    row_satisfies(&narrowing.case, rule, &principal, name, values)
                })
            })
            .map(|rule| (rule.id.clone(), rule.arn.clone()))
            .collect();

        for max_results in PAGE_SIZES {
            let case = format!("{} at MaxResults={max_results:?}", narrowing.case);
            let listed = list_identities(&router, &case, &narrowing.filters, max_results).await;
            assert_eq!(
                listed, expected,
                "case {case:?}: the listing must name exactly the selected rules, each by the \
                 identity its create answered, got {listed:?}"
            );

            // Reading the same listing again reports the same identities: a listing is a
            // report, so it re-identifies nothing.
            let again = list_identities(&router, &case, &narrowing.filters, max_results).await;
            assert_eq!(
                again, listed,
                "case {case:?}: the same listing read twice must report the same identities, got \
                 {again:?} after {listed:?}"
            );
        }
    }
}

/// One change to the account, applied between two pages of one walk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Change {
    /// A rule the walk has not reached yet is created.
    AnotherRuleIsCreated,
    /// The rule the next page names is disabled.
    TheNextRuleIsUpdated,
    /// The rule the next page names takes another target.
    TheNextRuleIsSubscribed,
    /// The rule the next page names is tagged.
    TheNextRuleIsTagged,
    /// The LAST rule of the walk is deleted before the walk reaches it.
    TheLastRuleIsDeleted,
}

/// The rule a change is applied to, and the ARNs the rest of the walk must then name, in
/// creation order.
async fn apply_change(
    router: &MultiServiceRouter,
    change: Change,
    seeded: &[Seeded],
) -> Vec<String> {
    let case = format!("{change:?}");
    let rest: Vec<String> = seeded[1..].iter().map(|rule| rule.arn.clone()).collect();
    match change {
        Change::AnotherRuleIsCreated => {
            let created = ok(
                router,
                &case,
                "/createNotificationRule",
                &json!({
                    "Name": "identity-resumed-newcomer",
                    "Resource": "arn:aws:codecommit:us-west-2:123456789012:LateRepo",
                    "DetailType": "FULL",
                    "EventTypeIds": ["codecommit-repository-comments-on-commits"],
                    "Targets": [],
                }),
            )
            .await;
            let mut expected = rest;
            expected.push(member(&case, &created, "Arn"));
            expected
        }
        Change::TheNextRuleIsUpdated => {
            ok(
                router,
                &case,
                "/updateNotificationRule",
                &json!({ "Arn": seeded[1].arn, "Status": "DISABLED" }),
            )
            .await;
            rest
        }
        Change::TheNextRuleIsSubscribed => {
            ok(
                router,
                &case,
                "/subscribe",
                &json!({
                    "Arn": seeded[1].arn,
                    "Target": {
                        "TargetType": "SNS",
                        "TargetAddress": "arn:aws:sns:us-west-2:123456789012:resumed",
                    },
                }),
            )
            .await;
            rest
        }
        Change::TheNextRuleIsTagged => {
            ok(
                router,
                &case,
                "/tagResource",
                &json!({ "Arn": seeded[1].arn, "Tags": { "resumed": "yes" } }),
            )
            .await;
            rest
        }
        Change::TheLastRuleIsDeleted => {
            let last = &seeded[seeded.len() - 1];
            ok(
                router,
                &case,
                "/deleteNotificationRule",
                &json!({ "Arn": last.arn }),
            )
            .await;
            rest.into_iter().filter(|arn| arn != &last.arn).collect()
        }
    }
}

/// RULE: a change to the account between two pages of one listing decides only WHICH rules
/// the rest of the walk names — never the identity reported for a rule it names: every
/// remaining entry still carries the identity that rule's create answered, as the resource
/// segment of its own `Arn`.
#[tokio::test]
async fn a_page_resumed_after_the_account_changed_reports_each_rules_own_identity() {
    for change in [
        Change::AnotherRuleIsCreated,
        Change::TheNextRuleIsUpdated,
        Change::TheNextRuleIsSubscribed,
        Change::TheNextRuleIsTagged,
        Change::TheLastRuleIsDeleted,
    ] {
        let case = format!("{change:?}");
        let router = emulator();
        let seeded = seed(&router, RULE_ROWS).await;

        // The first page of a walk at the modelled minimum page size: one rule, and the
        // token the next page resumes at.
        let first = ok(
            &router,
            &case,
            "/listNotificationRules",
            &json!({ "MaxResults": 1 }),
        )
        .await;
        let first_pairs = page_identities(&case, &first);
        assert_eq!(
            first_pairs,
            vec![(seeded[0].id.clone(), seeded[0].arn.clone())],
            "case {case:?}: the first page must name the first rule by its own identity, got \
             {first_pairs:?}"
        );
        let token = member(&case, &first, "NextToken");

        let expected_rest = apply_change(&router, change, &seeded).await;

        // Resume the walk at the token the first page handed out, page by page to the end.
        let mut listed: Vec<(String, String)> = Vec::new();
        let mut next_token = Some(token);
        while let Some(resume_at) = next_token {
            let page = ok(
                &router,
                &case,
                "/listNotificationRules",
                &json!({ "MaxResults": 1, "NextToken": resume_at }),
            )
            .await;
            let pairs = page_identities(&case, &page);
            for (id, arn) in &pairs {
                assert_eq!(
                    id.as_str(),
                    id_of_arn(&case, arn),
                    "case {case:?}: a resumed page's Id is the resource segment of its own Arn \
                     {arn:?}, got {id:?}"
                );
            }
            listed.extend(pairs);
            next_token = page
                .get("NextToken")
                .and_then(Value::as_str)
                .map(str::to_string);
        }

        let listed_arns: Vec<String> = listed.iter().map(|(_, arn)| arn.clone()).collect();
        assert_eq!(
            listed_arns, expected_rest,
            "case {case:?}: the resumed walk must name the rules the change left, got \
             {listed_arns:?}"
        );
        // And every rule the walk still names reports the identity it was created with:
        // the seeded rules by the id their create answered, a rule created mid-walk by
        // its own.
        let issued: BTreeMap<&str, &str> = seeded
            .iter()
            .map(|rule| (rule.arn.as_str(), rule.id.as_str()))
            .collect();
        for (id, arn) in &listed {
            if let Some(expected_id) = issued.get(arn.as_str()) {
                assert_eq!(
                    id, expected_id,
                    "case {case:?}: {arn:?} must still be named by the identity its create \
                     answered, got {id:?}"
                );
            }
        }
    }
}
