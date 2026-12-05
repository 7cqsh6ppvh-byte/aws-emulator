// SPDX-License-Identifier: CC0-1.0

//! The notification-rule lifecycle over the wire: create, describe, list (with filters
//! and pagination), subscribe, update and delete, driven through the same
//! `MultiServiceRouter` dispatch the emulator serves production requests with.
//!
//! Every suite here asserts a RULE over a TABLE of inputs — the rows differ in the
//! dimension the rule generalises over (detail type, status, event type count, target
//! count and type, tag count, region, page size) — rather than pinning one recorded
//! request.

use std::collections::BTreeMap;
use std::sync::Arc;

use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};
use serde_json::{json, Value};
use service_com_amazonaws_codestarnotifications_codestarnotifications_20191015 as codestar;
use smithy_server_runtime::MultiServiceRouter;

/// The emulated service behind the router that mounts it, exactly as the production
/// front door assembles it: one shared engine, one registered service.
///
/// `pub(crate)` so the sibling suites in this test target drive the emulator through
/// this ONE harness rather than each building their own.
pub(crate) struct Emulator {
    router: MultiServiceRouter,
}

impl Emulator {
    pub(crate) fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // Signature verification is the emulator's, not this service's: switch it off so
        // the suite exercises the handlers rather than SigV4.
        router.set_request_authentication(false);
        router.register_service(codestar::EmulatedService::new(engine));
        Self { router }
    }

    /// POST one restJson1 request, signed for `region`, and return its status and body.
    pub(crate) async fn post_in(&self, region: &str, path: &str, body: &Value) -> (u16, Value) {
        let authorization = format!(
            "AWS4-HMAC-SHA256 Credential=AKIDTESTFIXTURE/20260101/{region}/codestar-notifications/aws4_request, \
             SignedHeaders=host;x-amz-date, Signature=0123456789abcdef"
        );
        let request = http::Request::builder()
            .method("POST")
            .uri(format!(
                "https://codestar-notifications.{region}.amazonaws.com{path}"
            ))
            .header("authorization", authorization)
            .header("content-type", "application/json")
            .body(bytes::Bytes::from(
                serde_json::to_vec(body).expect("the request body serializes"),
            ))
            .expect("a well-formed request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let error_code = response
            .headers()
            .get("x-amzn-errortype")
            .and_then(|value| value.to_str().ok())
            .map(str::to_string);
        let mut parsed: Value = if response.body().is_empty() {
            Value::Object(serde_json::Map::new())
        } else {
            serde_json::from_slice(response.body()).unwrap_or(Value::Null)
        };
        // Carry the wire error code (restJson1 puts it in `x-amzn-errortype`) into the
        // body a case can assert on.
        if let (Some(code), Some(object)) = (error_code, parsed.as_object_mut()) {
            object.insert("__errorType".to_string(), Value::String(code));
        }
        (status, parsed)
    }

    pub(crate) async fn post(&self, path: &str, body: &Value) -> (u16, Value) {
        self.post_in("us-east-1", path, body).await
    }

    /// POST a request that must succeed, and return its body.
    pub(crate) async fn ok(&self, case: &str, path: &str, body: &Value) -> Value {
        let (status, parsed) = self.post(path, body).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from {path}, got {status} with {parsed}"
        );
        parsed
    }
}

/// The wire error code of a failed call.
pub(crate) fn error_code(body: &Value) -> String {
    body.get("__errorType")
        .and_then(Value::as_str)
        .or_else(|| body.get("__type").and_then(Value::as_str))
        .unwrap_or("<none>")
        .to_string()
}

pub(crate) fn string(body: &Value, member: &str) -> String {
    body.get(member)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// The `Message` member of an error body. restJson1 renders it under the modelled member
/// name; a client that lowercases it is served by the second lookup.
pub(crate) fn message(body: &Value) -> String {
    body.get("Message")
        .or_else(|| body.get("message"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

fn number(body: &Value, member: &str) -> f64 {
    body.get(member).and_then(Value::as_f64).unwrap_or(f64::NAN)
}

/// One row of the create/describe table.
struct RuleCase {
    label: &'static str,
    name: &'static str,
    resource: &'static str,
    detail_type: &'static str,
    status: Option<&'static str>,
    event_type_ids: &'static [&'static str],
    targets: &'static [(&'static str, &'static str)],
    tags: &'static [(&'static str, &'static str)],
}

impl RuleCase {
    fn request(&self) -> Value {
        let mut body = json!({
            "Name": self.name,
            "Resource": self.resource,
            "DetailType": self.detail_type,
            "EventTypeIds": self.event_type_ids,
            "Targets": self.targets.iter().map(target_json).collect::<Vec<_>>(),
        });
        if let Some(status) = self.status {
            body["Status"] = json!(status);
        }
        if !self.tags.is_empty() {
            body["Tags"] = Value::Object(
                self.tags
                    .iter()
                    .map(|(k, v)| ((*k).to_string(), json!(v)))
                    .collect(),
            );
        }
        body
    }

    /// The status the rule must report: the one asked for, else `ENABLED` — the default
    /// `CreateNotificationRule$Status` documents.
    fn expected_status(&self) -> &str {
        self.status.unwrap_or("ENABLED")
    }
}

fn target_json((target_type, address): &(&str, &str)) -> Value {
    json!({ "TargetType": target_type, "TargetAddress": address })
}

/// The table every create/describe assertion runs over. The rows differ in detail type,
/// status (absent / both values), event-type count and owning service, target count
/// (including the modelled minimum of zero) and type, and tag count — the dimensions the
/// create-then-read rule generalises over.
const RULE_CASES: &[RuleCase] = &[
    RuleCase {
        label: "codecommit, FULL, default status, one SNS target, one tag",
        name: "demo-rule",
        resource: "arn:aws:codecommit:us-east-1:123456789012:MyRepo",
        detail_type: "FULL",
        status: None,
        event_type_ids: &["codecommit-repository-comments-on-commits"],
        targets: &[("SNS", "arn:aws:sns:us-east-1:123456789012:demo-topic")],
        tags: &[("Team", "dev")],
    },
    RuleCase {
        label: "codebuild, BASIC, DISABLED, three event types, two targets, no tags",
        name: "build_alerts",
        resource: "arn:aws:codebuild:us-east-1:123456789012:project/widget",
        detail_type: "BASIC",
        status: Some("DISABLED"),
        event_type_ids: &[
            "codebuild-project-build-state-failed",
            "codebuild-project-build-state-succeeded",
            "codebuild-project-build-phase-failure",
        ],
        targets: &[
            ("SNS", "arn:aws:sns:us-east-1:123456789012:builds"),
            ("AWSChatbotSlack", "arn:aws:chatbot::123456789012:chat-configuration/slack-channel/eng"),
        ],
        tags: &[],
    },
    RuleCase {
        label: "codepipeline, FULL, ENABLED, zero targets (the modelled minimum), two tags",
        name: "Pipeline Watch",
        resource: "arn:aws:codepipeline:us-east-1:123456789012:release",
        detail_type: "FULL",
        status: Some("ENABLED"),
        event_type_ids: &["codepipeline-pipeline-pipeline-execution-failed"],
        targets: &[],
        tags: &[("Team", "platform"), ("env", "prod")],
    },
    RuleCase {
        label: "codedeploy, BASIC, default status, one SNS target, no tags",
        name: "deploy-events",
        resource: "arn:aws:codedeploy:us-east-1:123456789012:application:app",
        detail_type: "BASIC",
        status: None,
        event_type_ids: &["codedeploy-application-deployment-succeeded"],
        targets: &[("SNS", "arn:aws:sns:us-east-1:123456789012:deploys")],
        tags: &[],
    },
];

/// A rule that was created is readable, member for member, from the store — and every
/// event type id it carries resolves to the catalog's own service and resource type.
#[tokio::test]
async fn a_created_rule_describes_exactly_what_was_created() {
    let emulator = Emulator::new();

    for case in RULE_CASES {
        let created = emulator
            .ok(case.label, "/createNotificationRule", &case.request())
            .await;
        let arn = string(&created, "Arn");
        assert_arn(case.label, &arn, "us-east-1");

        let described = emulator
            .ok(
                case.label,
                "/describeNotificationRule",
                &json!({ "Arn": arn }),
            )
            .await;

        assert_eq!(
            string(&described, "Arn"),
            arn,
            "case {:?}: describe must report the ARN it was asked about, got {described}",
            case.label
        );
        assert_eq!(
            string(&described, "Name"),
            case.name,
            "case {:?}: expected Name {:?}, got {described}",
            case.label,
            case.name
        );
        assert_eq!(
            string(&described, "Resource"),
            case.resource,
            "case {:?}: expected Resource {:?}, got {described}",
            case.label,
            case.resource
        );
        assert_eq!(
            string(&described, "DetailType"),
            case.detail_type,
            "case {:?}: expected DetailType {:?}, got {described}",
            case.label,
            case.detail_type
        );
        assert_eq!(
            string(&described, "Status"),
            case.expected_status(),
            "case {:?}: expected Status {:?}, got {described}",
            case.label,
            case.expected_status()
        );
        assert!(
            !string(&described, "CreatedBy").is_empty(),
            "case {:?}: CreatedBy is len 1.., got {described}",
            case.label
        );
        let created_at = number(&described, "CreatedTimestamp");
        let modified_at = number(&described, "LastModifiedTimestamp");
        assert!(
            created_at > 0.0 && modified_at >= created_at,
            "case {:?}: expected 0 < CreatedTimestamp <= LastModifiedTimestamp, got {created_at} and {modified_at}",
            case.label
        );

        // Tags: reported exactly as stored (an untagged rule reports an empty map; see
        // the Tags suite in `describe_notification_rule_fidelity.rs`).
        let described_tags = tags_of(&described);
        let expected_tags: BTreeMap<String, String> = case
            .tags
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect();
        assert_eq!(
            described_tags, expected_tags,
            "case {:?}: expected Tags {expected_tags:?}, got {described}",
            case.label
        );

        // Targets: one summary per stored address, carrying the type it was created
        // with and the target's own status.
        let described_targets = described
            .get("Targets")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        assert_eq!(
            described_targets.len(),
            case.targets.len(),
            "case {:?}: expected {} targets, got {described}",
            case.label,
            case.targets.len()
        );
        for (target_type, address) in case.targets {
            let found = described_targets
                .iter()
                .find(|summary| string(summary, "TargetAddress") == *address)
                .unwrap_or_else(|| {
                    panic!(
                        "case {:?}: target {address} is missing from {described}",
                        case.label
                    )
                });
            assert_eq!(
                string(found, "TargetType"),
                *target_type,
                "case {:?}: expected TargetType {target_type:?} for {address}, got {found}",
                case.label
            );
            assert_eq!(
                string(found, "TargetStatus"),
                "ACTIVE",
                "case {:?}: a subscribed target is ACTIVE, got {found}",
                case.label
            );
        }

        // EventTypes: one summary per stored id, in the order the rule stores them.
        let event_types = described
            .get("EventTypes")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        assert_eq!(
            event_types.len(),
            case.event_type_ids.len(),
            "case {:?}: expected {} event types, got {described}",
            case.label,
            case.event_type_ids.len()
        );
        for (index, id) in case.event_type_ids.iter().enumerate() {
            let summary = &event_types[index];
            assert_eq!(
                string(summary, "EventTypeId"),
                *id,
                "case {:?}: expected EventTypeId {id:?} at {index}, got {summary}",
                case.label
            );
            let catalogued = codestar::state::EVENT_TYPE_CATALOG
                .iter()
                .any(|entry| entry.event_type_id == *id);
            assert!(
                catalogued,
                "case {:?}: a stored event type id is one the service publishes, got {id:?}",
                case.label
            );
            assert!(
                !string(summary, "ServiceName").is_empty()
                    && !string(summary, "ResourceType").is_empty()
                    && !string(summary, "EventTypeName").is_empty(),
                "case {:?}: a catalogued event type resolves every member, got {summary}",
                case.label
            );
        }
    }
}

/// Every entry of the seeded catalog resolves, including ones no case above cites.
///
/// The table at the top pins rows to LITERAL expected values — the catalog data itself,
/// not just the plumbing — and the loop then checks that no entry is left unresolved.
#[tokio::test]
async fn every_catalogued_event_type_resolves_to_its_service_and_resource_type() {
    let emulator = Emulator::new();

    // Literal rows, taken from the "Notification concepts" list in the Developer Tools
    // Console User Guide that `EventTypeSummary$EventTypeId`'s documentation links to.
    // One per service in the catalog, none of them cited by the create/describe table.
    let pinned: &[(&str, &str, &str, &str)] = &[
        (
            "codecommit-repository-branches-and-tags-created",
            "CodeCommit",
            "Repository",
            "Branches and tags: Created",
        ),
        (
            "codebuild-project-build-phase-success",
            "CodeBuild",
            "Project",
            "Build phase: Success",
        ),
        (
            "codedeploy-application-deployment-started",
            "CodeDeploy",
            "Application",
            "Deployment: Started",
        ),
        (
            "codepipeline-pipeline-manual-approval-needed",
            "CodePipeline",
            "Pipeline",
            "Manual approval: Needed",
        ),
    ];

    for (index, (id, service_name, resource_type, event_type_name)) in
        pinned.iter().enumerate()
    {
        let created = emulator
            .ok(
                id,
                "/createNotificationRule",
                &json!({
                    "Name": format!("pinned-{index}"),
                    "Resource": "arn:aws:codecommit:us-east-1:123456789012:MyRepo",
                    "DetailType": "BASIC",
                    "EventTypeIds": [id],
                    "Targets": [],
                }),
            )
            .await;
        let described = emulator
            .ok(
                id,
                "/describeNotificationRule",
                &json!({ "Arn": string(&created, "Arn") }),
            )
            .await;
        let summary = described
            .get("EventTypes")
            .and_then(Value::as_array)
            .and_then(|list| list.first())
            .cloned()
            .unwrap_or(Value::Null);
        assert_eq!(
            (
                string(&summary, "ServiceName"),
                string(&summary, "ResourceType"),
                string(&summary, "EventTypeName"),
            ),
            (
                (*service_name).to_string(),
                (*resource_type).to_string(),
                (*event_type_name).to_string(),
            ),
            "case {id:?}: unexpected resolved event type {summary}"
        );
    }

    for (index, entry) in codestar::state::EVENT_TYPE_CATALOG.iter().enumerate() {
        let name = format!("catalog-rule-{index}");
        let created = emulator
            .ok(
                entry.event_type_id,
                "/createNotificationRule",
                &json!({
                    "Name": name,
                    "Resource": "arn:aws:codecommit:us-east-1:123456789012:MyRepo",
                    "DetailType": "BASIC",
                    "EventTypeIds": [entry.event_type_id],
                    "Targets": [],
                }),
            )
            .await;
        let described = emulator
            .ok(
                entry.event_type_id,
                "/describeNotificationRule",
                &json!({ "Arn": string(&created, "Arn") }),
            )
            .await;
        let summary = described
            .get("EventTypes")
            .and_then(Value::as_array)
            .and_then(|list| list.first())
            .cloned()
            .unwrap_or(Value::Null);
        assert_eq!(
            string(&summary, "ServiceName"),
            entry.service_name,
            "case {:?}: expected ServiceName {:?}, got {summary}",
            entry.event_type_id,
            entry.service_name
        );
        assert_eq!(
            string(&summary, "ResourceType"),
            entry.resource_type,
            "case {:?}: expected ResourceType {:?}, got {summary}",
            entry.event_type_id,
            entry.resource_type
        );
        assert_eq!(
            string(&summary, "EventTypeName"),
            entry.event_type_name,
            "case {:?}: expected EventTypeName {:?}, got {summary}",
            entry.event_type_id,
            entry.event_type_name
        );
    }
}

/// The ARN a rule is minted with carries the region the request was signed for, the
/// canonical emulator account, and an id inside `NotificationRuleId`'s 1..40 length.
#[tokio::test]
async fn the_rule_arn_is_built_from_the_requests_own_region() {
    let emulator = Emulator::new();

    for region in ["us-east-1", "eu-west-1", "ap-southeast-2"] {
        let body = json!({
            "Name": format!("region-{region}"),
            "Resource": "arn:aws:codecommit:us-east-1:123456789012:MyRepo",
            "DetailType": "BASIC",
            "EventTypeIds": ["codecommit-repository-pull-request-created"],
            "Targets": [{ "TargetType": "SNS", "TargetAddress": "arn:aws:sns:us-east-1:123456789012:t" }],
        });
        let (status, created) = emulator.post_in(region, "/createNotificationRule", &body).await;
        assert_eq!(
            status, 200,
            "case {region:?}: expected 200, got {status} with {created}"
        );
        assert_arn(region, &string(&created, "Arn"), region);
    }
}

fn assert_arn(case: &str, arn: &str, region: &str) {
    let segments: Vec<&str> = arn.splitn(6, ':').collect();
    assert_eq!(
        segments.len(),
        6,
        "case {case:?}: a notification rule ARN has six segments, got {arn:?}"
    );
    assert_eq!(
        (segments[0], segments[1], segments[2]),
        ("arn", "aws", "codestar-notifications"),
        "case {case:?}: unexpected ARN prefix in {arn:?}"
    );
    assert_eq!(
        segments[3], region,
        "case {case:?}: expected the request's region in {arn:?}"
    );
    assert_eq!(
        segments[4].len(),
        12,
        "case {case:?}: the account segment is 12 digits, got {arn:?}"
    );
    assert!(
        segments[4].chars().all(char::is_numeric),
        "case {case:?}: the account segment is 12 digits, got {arn:?}"
    );
    let id = segments[5]
        .strip_prefix("notificationrule/")
        .unwrap_or_else(|| panic!("case {case:?}: expected a notificationrule/ resource in {arn:?}"));
    assert!(
        (1..=40).contains(&id.len()),
        "case {case:?}: NotificationRuleId is len 1..40, got {id:?}"
    );
}

pub(crate) fn tags_of(body: &Value) -> BTreeMap<String, String> {
    body.get("Tags")
        .and_then(Value::as_object)
        .map(|map| {
            map.iter()
                .map(|(k, v)| {
                    (
                        k.clone(),
                        v.as_str().unwrap_or_default().to_string(),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

/// A rule name is unique per account: re-using one is a 409, whatever else the second
/// request changes.
#[tokio::test]
async fn a_second_rule_with_a_taken_name_is_a_conflict() {
    let emulator = Emulator::new();

    for case in RULE_CASES {
        emulator
            .ok(case.label, "/createNotificationRule", &case.request())
            .await;

        // Same name, everything else different.
        let mut second = case.request();
        second["Resource"] = json!("arn:aws:codecommit:us-east-1:123456789012:OtherRepo");
        second["DetailType"] = json!("FULL");
        second["Targets"] = json!([]);
        let (status, body) = emulator.post("/createNotificationRule", &second).await;
        assert_eq!(
            status, 409,
            "case {:?}: a taken rule name is a 409, got {status} with {body}",
            case.label
        );
        assert_eq!(
            error_code(&body),
            "ResourceAlreadyExistsException",
            "case {:?}: got {body}",
            case.label
        );
    }
}

/// `Tags` key names cannot start with the characters "aws:", which the service keeps for
/// itself (`CreateNotificationRule$Tags`) — a key that merely begins with the letters
/// `aws` is an ordinary key.
#[tokio::test]
async fn a_reserved_tag_key_is_refused_and_an_allowed_one_is_kept() {
    let emulator = Emulator::new();

    for (index, (key, allowed)) in [
        ("Team", true),
        ("env", true),
        ("awsome", true),
        ("AWS", true),
        ("aws:created-by", false),
        ("AWS:Managed", false),
    ]
    .iter()
    .enumerate()
    {
        let body = json!({
            "Name": format!("tag-case-{index}"),
            "Resource": "arn:aws:codecommit:us-east-1:123456789012:MyRepo",
            "DetailType": "BASIC",
            "EventTypeIds": ["codecommit-repository-pull-request-created"],
            "Targets": [],
            "Tags": { *key: "value" },
        });
        let (status, parsed) = emulator.post("/createNotificationRule", &body).await;
        if *allowed {
            assert_eq!(
                status, 200,
                "case {key:?}: expected the tag to be accepted, got {status} with {parsed}"
            );
        } else {
            assert_eq!(
                status, 400,
                "case {key:?}: a key starting with \"aws:\" is refused, got {status} with {parsed}"
            );
            assert_eq!(
                error_code(&parsed),
                "ValidationException",
                "case {key:?}: got {parsed}"
            );
        }
    }
}

/// A `ClientRequestToken` replayed with the same parameters returns the rule it first
/// created; replayed with a changed parameter it is refused.
#[tokio::test]
async fn an_idempotency_token_replays_the_first_rule() {
    let emulator = Emulator::new();

    for (index, token) in ["token-1", "client/token:2", "A-very_long-token-3"]
        .iter()
        .enumerate()
    {
        let mut body = RULE_CASES[0].request();
        body["Name"] = json!(format!("idempotent-{index}"));
        body["ClientRequestToken"] = json!(token);

        let first = emulator.ok(token, "/createNotificationRule", &body).await;
        let replay = emulator.ok(token, "/createNotificationRule", &body).await;
        assert_eq!(
            string(&first, "Arn"),
            string(&replay, "Arn"),
            "case {token:?}: a replayed token must report the original rule, got {replay}"
        );

        // The name index must not have been consumed twice either: exactly one rule.
        let listed = emulator.ok(token, "/listNotificationRules", &json!({})).await;
        let matching = listed
            .get("NotificationRules")
            .and_then(Value::as_array)
            .map(|rules| {
                rules
                    .iter()
                    .filter(|summary| string(summary, "Arn") == string(&first, "Arn"))
                    .count()
            })
            .unwrap_or_default();
        assert_eq!(
            matching, 1,
            "case {token:?}: the replay must not create a second rule, got {listed}"
        );

        let mut changed = body.clone();
        changed["Name"] = json!(format!("idempotent-changed-{index}"));
        let (status, parsed) = emulator.post("/createNotificationRule", &changed).await;
        assert_eq!(
            status, 400,
            "case {token:?}: a token reused with a changed parameter is refused, got {status} with {parsed}"
        );
        assert_eq!(
            error_code(&parsed),
            "ValidationException",
            "case {token:?}: got {parsed}"
        );
    }
}

/// What a replay of a `ClientRequestToken` must answer, which is a function of the row
/// and of nothing else.
#[derive(Debug, PartialEq, Eq)]
enum ReplayOutcome {
    /// The same region, the same parameters: the resource the token first bought.
    TheFirstRule,
    /// The same region, a changed parameter: refused.
    Refused,
    /// Another region: the token bought nothing here, so this endpoint does its own write.
    ARuleOfItsOwn,
}

/// One row of the region-scoped idempotency table: the region a token is first used in,
/// the region the same token is replayed in, and the region the replayed body's
/// `Resource` names — the one fingerprinted member that carries a region.
struct TokenRegionCase {
    label: &'static str,
    first: &'static str,
    replayed: &'static str,
    replay_resource: &'static str,
    outcome: ReplayOutcome,
}

/// The table the region-scoping rule runs over. The rows differ in whether the replay is
/// served by the endpoint that first saw the token, in which direction the pair of regions
/// runs, and in whether the replayed body changes a region-bearing parameter — so the one
/// recorded case (a us-east-1 token replayed for eu-west-1) is one row of several.
const TOKEN_REGION_CASES: &[TokenRegionCase] = &[
    TokenRegionCase {
        label: "the same region, the same parameters",
        first: "us-east-1",
        replayed: "us-east-1",
        replay_resource: "us-east-1",
        outcome: ReplayOutcome::TheFirstRule,
    },
    TokenRegionCase {
        label: "the same region, a changed Resource",
        first: "us-east-1",
        replayed: "us-east-1",
        replay_resource: "eu-west-1",
        outcome: ReplayOutcome::Refused,
    },
    TokenRegionCase {
        label: "another region, the same parameters",
        first: "us-east-1",
        replayed: "eu-west-1",
        replay_resource: "us-east-1",
        outcome: ReplayOutcome::ARuleOfItsOwn,
    },
    TokenRegionCase {
        label: "another region, the same parameters, the other way round",
        first: "eu-west-1",
        replayed: "us-east-1",
        replay_resource: "eu-west-1",
        outcome: ReplayOutcome::ARuleOfItsOwn,
    },
    TokenRegionCase {
        label: "another region, with a Resource of that region",
        first: "eu-central-1",
        replayed: "ap-southeast-2",
        replay_resource: "ap-southeast-2",
        outcome: ReplayOutcome::ARuleOfItsOwn,
    },
    TokenRegionCase {
        label: "another region of the same geography",
        first: "us-west-2",
        replayed: "us-west-1",
        replay_resource: "us-west-1",
        outcome: ReplayOutcome::ARuleOfItsOwn,
    },
];

/// The target every region-scoping row subscribes; a target is an account-wide resource,
/// so one address serves every row.
const REGION_SCOPE_TARGET: &str = "arn:aws:sns:us-east-1:123456789012:region-scope-topic";

/// A `CreateNotificationRule` body whose `Resource` names `resource_region`, so a row can
/// vary the one fingerprinted member that carries a region.
fn regional_create_body(name: &str, resource_region: &str, token: &str) -> Value {
    json!({
        "Name": name,
        "Resource": format!("arn:aws:codecommit:{resource_region}:123456789012:MyRepo"),
        "DetailType": "BASIC",
        "EventTypeIds": ["codecommit-repository-comments-on-commits"],
        "Targets": [{ "TargetType": "SNS", "TargetAddress": REGION_SCOPE_TARGET }],
        "ClientRequestToken": token,
    })
}

/// The `Arn` of every rule a listing reported.
fn listed_arns(body: &Value) -> Vec<String> {
    body.get("NotificationRules")
        .and_then(Value::as_array)
        .map(|rules| rules.iter().map(|summary| string(summary, "Arn")).collect())
        .unwrap_or_default()
}

/// A `ClientRequestToken` is remembered by the regional endpoint that served it: a token
/// replayed against ANOTHER region has bought nothing there, so that endpoint creates its
/// own rule (and never reports, or refuses on account of, a rule it does not hold) — while
/// a replay against the region that first used it keeps answering with the first rule.
#[tokio::test]
async fn an_idempotency_token_is_scoped_to_the_region_it_was_first_used_in() {
    let emulator = Emulator::new();

    for (index, case) in TOKEN_REGION_CASES.iter().enumerate() {
        let label = case.label;
        // A rule name is taken for the whole ACCOUNT, so each endpoint's rule carries a
        // name of its own: what this row varies is the region the TOKEN was first used
        // in, not the name.
        let name_in = |region: &str| format!("region-scope-{index}-{region}");
        let name = name_in(case.first);
        let replay_name = name_in(case.replayed);
        let token = format!("region-scope-token-{index}");

        let first_body = regional_create_body(&name, case.first, &token);
        let (status, created) = emulator
            .post_in(case.first, "/createNotificationRule", &first_body)
            .await;
        assert_eq!(
            status, 200,
            "case {label:?}: the first create must succeed, got {status} with {created}"
        );
        // The ARN the first endpoint minted is a rule of ITS region.
        let first_arn = string(&created, "Arn");
        assert_arn(label, &first_arn, case.first);

        let replay_body = regional_create_body(&replay_name, case.replay_resource, &token);
        let (status, replayed) = emulator
            .post_in(case.replayed, "/createNotificationRule", &replay_body)
            .await;

        match case.outcome {
            ReplayOutcome::Refused => {
                assert_eq!(
                    status, 400,
                    "case {label:?}: a token reused in its own region with a changed \
                     parameter is refused, got {status} with {replayed}"
                );
                assert_eq!(
                    error_code(&replayed),
                    "ValidationException",
                    "case {label:?}: got {replayed}"
                );
            }
            ReplayOutcome::TheFirstRule => {
                assert_eq!(
                    status, 200,
                    "case {label:?}: a replay in the same region succeeds, got {status} with {replayed}"
                );
                assert_eq!(
                    string(&replayed, "Arn"),
                    first_arn,
                    "case {label:?}: expected the first rule {first_arn:?}, got {replayed}"
                );
            }
            ReplayOutcome::ARuleOfItsOwn => {
                assert_eq!(
                    status, 200,
                    "case {label:?}: a token this region has never seen is not refused, \
                     got {status} with {replayed}"
                );
                let replay_arn = string(&replayed, "Arn");
                assert_ne!(
                    replay_arn, first_arn,
                    "case {label:?}: the endpoint must mint its own rule rather than \
                     report {first_arn:?}, got {replayed}"
                );
                assert_arn(label, &replay_arn, case.replayed);

                // The rule the answer names is readable at the endpoint that minted it,
                let (status, described) = emulator
                    .post_in(
                        case.replayed,
                        "/describeNotificationRule",
                        &json!({ "Arn": replay_arn }),
                    )
                    .await;
                assert_eq!(
                    status, 200,
                    "case {label:?}: the ARN the create returned must describe at the \
                     endpoint that returned it, got {status} with {described}"
                );
                assert_eq!(
                    string(&described, "Name"),
                    replay_name,
                    "case {label:?}: expected Name {replay_name:?}, got {described}"
                );

                // the other region's rule is not,
                let (status, absent) = emulator
                    .post_in(
                        case.replayed,
                        "/describeNotificationRule",
                        &json!({ "Arn": first_arn }),
                    )
                    .await;
                assert_eq!(
                    status, 404,
                    "case {label:?}: a rule of {:?} is absent from {:?}, got {status} with {absent}",
                    case.first, case.replayed
                );
                assert_eq!(
                    error_code(&absent),
                    "ResourceNotFoundException",
                    "case {label:?}: got {absent}"
                );

                // and the first rule still stands in the region that created it.
                let (status, still_there) = emulator
                    .post_in(
                        case.first,
                        "/describeNotificationRule",
                        &json!({ "Arn": first_arn }),
                    )
                    .await;
                assert_eq!(
                    status, 200,
                    "case {label:?}: the first rule must survive, got {status} with {still_there}"
                );

                // The replay region holds exactly the one rule it minted.
                let (status, listed) = emulator
                    .post_in(case.replayed, "/listNotificationRules", &json!({}))
                    .await;
                assert_eq!(
                    status, 200,
                    "case {label:?}: the listing must succeed, got {status} with {listed}"
                );
                let arns = listed_arns(&listed);
                assert_eq!(
                    arns.iter().filter(|arn| **arn == replay_arn).count(),
                    1,
                    "case {label:?}: {replay_arn:?} must be held once by {:?}, got {arns:?}",
                    case.replayed
                );
                assert!(
                    !arns.contains(&first_arn),
                    "case {label:?}: {:?} must not hold {first_arn:?}, got {arns:?}",
                    case.replayed
                );

                // And the token now has a memory of its own in this region.
                let (status, again) = emulator
                    .post_in(case.replayed, "/createNotificationRule", &replay_body)
                    .await;
                assert_eq!(
                    status, 200,
                    "case {label:?}: the replay in this region succeeds, got {status} with {again}"
                );
                assert_eq!(
                    string(&again, "Arn"),
                    replay_arn,
                    "case {label:?}: expected this region's own rule {replay_arn:?}, got {again}"
                );
            }
        }
    }
}

/// The region pairs the `Subscribe` rows run over: the region a token is first used in,
/// and another region the same token is then replayed at.
const SUBSCRIBE_REGION_PAIRS: &[(&str, &str)] = &[
    ("us-east-1", "eu-west-1"),
    ("eu-west-1", "ap-northeast-1"),
    ("eu-central-1", "us-west-2"),
];

/// A `CreateNotificationRule` body with no targets (the modelled minimum of zero), so the
/// subscription a row adds is the only one its rule carries.
fn untargeted_create_body(name: &str, region: &str) -> Value {
    json!({
        "Name": name,
        "Resource": format!("arn:aws:codecommit:{region}:123456789012:MyRepo"),
        "DetailType": "BASIC",
        "EventTypeIds": ["codecommit-repository-comments-on-commits"],
        "Targets": [],
    })
}

/// The same rule holds for `Subscribe`, the other operation that takes a
/// `ClientRequestToken`: a token is remembered by the region that served it, so a replay
/// at another regional endpoint is answered by that endpoint's own state — the rule it
/// does not hold is absent, and the rule it does hold is subscribed.
#[tokio::test]
async fn a_subscribe_token_is_scoped_to_the_region_it_was_first_used_in() {
    let emulator = Emulator::new();

    for (index, (first, other)) in SUBSCRIBE_REGION_PAIRS.iter().enumerate() {
        let case = format!("{first} then {other}");
        // A rule name is taken for the whole ACCOUNT, so each region's rule carries a name
        // of its own; what this row varies is where the TOKEN was first used.
        let name_first = format!("subscribe-region-{index}-{first}");
        let name_other = format!("subscribe-region-{index}-{other}");
        let token = format!("subscribe-region-token-{index}");
        let address = format!("arn:aws:sns:{first}:123456789012:subscribe-region-{index}");

        // One rule per region, each holding a name of its own.
        let (status, in_first) = emulator
            .post_in(
                first,
                "/createNotificationRule",
                &untargeted_create_body(&name_first, first),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the rule in {first} must be created, got {status} with {in_first}"
        );
        let arn_first = string(&in_first, "Arn");
        let (status, in_other) = emulator
            .post_in(
                other,
                "/createNotificationRule",
                &untargeted_create_body(&name_other, other),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the rule in {other} must be created, got {status} with {in_other}"
        );
        let arn_other = string(&in_other, "Arn");

        let subscribe_first = json!({
            "Arn": arn_first,
            "Target": { "TargetType": "SNS", "TargetAddress": address },
            "ClientRequestToken": token,
        });
        let (status, subscribed) = emulator.post_in(first, "/subscribe", &subscribe_first).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the first subscribe must succeed, got {status} with {subscribed}"
        );
        assert_eq!(
            string(&subscribed, "Arn"),
            arn_first,
            "case {case:?}: expected the rule it subscribed, got {subscribed}"
        );

        // The same token at the OTHER endpoint, naming the first region's rule: that
        // endpoint holds no such rule, so the ledger must not answer for it.
        let (status, absent) = emulator.post_in(other, "/subscribe", &subscribe_first).await;
        assert_eq!(
            status, 404,
            "case {case:?}: a rule of {first} is absent from {other}, got {status} with {absent}"
        );
        assert_eq!(
            error_code(&absent),
            "ResourceNotFoundException",
            "case {case:?}: got {absent}"
        );

        // The same token at that endpoint, naming its OWN rule, does its own write.
        let subscribe_other = json!({
            "Arn": arn_other,
            "Target": { "TargetType": "SNS", "TargetAddress": address },
            "ClientRequestToken": token,
        });
        let (status, elsewhere) = emulator.post_in(other, "/subscribe", &subscribe_other).await;
        assert_eq!(
            status, 200,
            "case {case:?}: a token {other} has never seen is not refused, got {status} with {elsewhere}"
        );
        assert_eq!(
            string(&elsewhere, "Arn"),
            arn_other,
            "case {case:?}: expected {arn_other:?}, got {elsewhere}"
        );
        let (status, described) = emulator
            .post_in(
                other,
                "/describeNotificationRule",
                &json!({ "Arn": arn_other }),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the subscribed rule must describe, got {status} with {described}"
        );
        assert_eq!(
            target_addresses_of(&described),
            vec![address.clone()],
            "case {case:?}: the subscription must really be there, got {described}"
        );

        // And the replay in the region that first used the token still reports its rule.
        let (status, replayed) = emulator.post_in(first, "/subscribe", &subscribe_first).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the replay in {first} succeeds, got {status} with {replayed}"
        );
        assert_eq!(
            string(&replayed, "Arn"),
            arn_first,
            "case {case:?}: expected {arn_first:?}, got {replayed}"
        );
    }
}

/// One row of the cross-region `Subscribe` replay table.
struct CrossRegionReplayCase {
    label: &'static str,
    /// The region the token is first used in, and so the only one holding the rule the
    /// request names.
    first: &'static str,
    /// The region the IDENTICAL request is then signed for.
    other: &'static str,
    /// The type the target is subscribed with.
    target_type: &'static str,
    /// The token both requests carry; the forms are what `ClientRequestToken`'s
    /// `^[\w:/-]+$` admits.
    token: &'static str,
}

/// The table the cross-region replay rule runs over. The rows differ in the pair of
/// regions and the direction it runs in (including two regions of one geography), in the
/// target type — `Target$TargetType`'s documented values — and in the token's form, the
/// dimensions a replay generalises over.
const CROSS_REGION_REPLAY_CASES: &[CrossRegionReplayCase] = &[
    CrossRegionReplayCase {
        label: "us-east-1 then eu-west-1, an SNS topic",
        first: "us-east-1",
        other: "eu-west-1",
        target_type: "SNS",
        token: "tok-1",
    },
    CrossRegionReplayCase {
        label: "eu-west-1 then us-east-1, a Slack client, a token with separators",
        first: "eu-west-1",
        other: "us-east-1",
        target_type: "AWSChatbotSlack",
        token: "client/token:2",
    },
    CrossRegionReplayCase {
        label: "ap-northeast-1 then ap-southeast-2, a Microsoft Teams client",
        first: "ap-northeast-1",
        other: "ap-southeast-2",
        target_type: "AWSChatbotMicrosoftTeams",
        token: "A-very_long-token-3",
    },
    CrossRegionReplayCase {
        label: "us-west-2 then us-west-1, two regions of one geography",
        first: "us-west-2",
        other: "us-west-1",
        target_type: "SNS",
        token: "tok-4",
    },
];

/// A `ClientRequestToken` cannot buy a rule the endpoint serving the request does not
/// hold: a `Subscribe` whose `Arn` names a rule of another region is refused exactly as
/// the same request WITHOUT the token is — same status, same error code, same message —
/// it leaves that endpoint's state untouched, and the region that does hold the rule still
/// answers the replay with its one subscription.
#[tokio::test]
async fn a_cross_region_subscribe_replay_is_refused_exactly_as_the_tokenless_request() {
    for case in CROSS_REGION_REPLAY_CASES {
        let label = case.label;
        // A store per row, so what each endpoint lists is this row's state and nothing a
        // previous row left behind.
        let emulator = Emulator::new();
        let address = subscription_address(case.target_type, "cross-region-topic");

        // The named rule lives in `first`; `other` holds a rule of its own, so the refusal
        // is about the ARN the request names rather than about an empty endpoint.
        let (status, created_first) = emulator
            .post_in(
                case.first,
                "/createNotificationRule",
                &untargeted_create_body("cross-region-rule", case.first),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {label:?}: the rule in {} must be created, got {status} with {created_first}",
            case.first
        );
        let arn_first = string(&created_first, "Arn");
        let (status, created_other) = emulator
            .post_in(
                case.other,
                "/createNotificationRule",
                &untargeted_create_body("other-region-rule", case.other),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {label:?}: the rule in {} must be created, got {status} with {created_other}",
            case.other
        );
        let arn_other = string(&created_other, "Arn");

        let subscribe = json!({
            "Arn": arn_first,
            "Target": { "TargetType": case.target_type, "TargetAddress": address },
            "ClientRequestToken": case.token,
        });
        let (status, subscribed) = emulator.post_in(case.first, "/subscribe", &subscribe).await;
        assert_eq!(
            status, 200,
            "case {label:?}: the first subscribe must succeed, got {status} with {subscribed}"
        );
        assert_eq!(
            string(&subscribed, "Arn"),
            arn_first,
            "case {label:?}: expected the rule it subscribed, got {subscribed}"
        );

        // The same body at the other endpoint, with the token and without it.
        let mut tokenless = subscribe.clone();
        tokenless
            .as_object_mut()
            .expect("the request body is an object")
            .remove("ClientRequestToken");
        let (replay_status, replayed) = emulator.post_in(case.other, "/subscribe", &subscribe).await;
        let (plain_status, plain) = emulator.post_in(case.other, "/subscribe", &tokenless).await;
        assert_eq!(
            replay_status, 404,
            "case {label:?}: a rule of {} is absent from {}, got {replay_status} with {replayed}",
            case.first, case.other
        );
        assert_eq!(
            error_code(&replayed),
            "ResourceNotFoundException",
            "case {label:?}: got {replayed}"
        );
        assert_eq!(
            (replay_status, error_code(&replayed), message(&replayed)),
            (plain_status, error_code(&plain), message(&plain)),
            "case {label:?}: the token must not change the answer, got {replayed} \
             against {plain}"
        );

        // The refused endpoint holds nothing new: no rule, and not the address either.
        let (status, described_here) = emulator
            .post_in(
                case.other,
                "/describeNotificationRule",
                &json!({ "Arn": arn_first }),
            )
            .await;
        assert_eq!(
            status, 404,
            "case {label:?}: {} must not have gained the rule, got {status} with {described_here}",
            case.other
        );
        let (status, listed_here) = emulator
            .post_in(case.other, "/listNotificationRules", &json!({}))
            .await;
        assert_eq!(
            status, 200,
            "case {label:?}: expected 200 from /listNotificationRules, got {status} with {listed_here}"
        );
        assert_eq!(
            listed_arns(&listed_here),
            vec![arn_other.clone()],
            "case {label:?}: {} must still hold only its own rule, got {listed_here}",
            case.other
        );
        let (status, targets_here) = emulator
            .post_in(case.other, "/listTargets", &json!({}))
            .await;
        assert_eq!(
            status, 200,
            "case {label:?}: expected 200 from /listTargets, got {status} with {targets_here}"
        );
        let addresses_here = target_addresses_of(&targets_here);
        assert!(
            !addresses_here.contains(&address),
            "case {label:?}: nothing was attached in {}, got {addresses_here:?}",
            case.other
        );

        // And the region that does hold the rule still answers the replay with it, once.
        let (status, replayed_there) = emulator.post_in(case.first, "/subscribe", &subscribe).await;
        assert_eq!(
            status, 200,
            "case {label:?}: the replay in {} succeeds, got {status} with {replayed_there}",
            case.first
        );
        assert_eq!(
            string(&replayed_there, "Arn"),
            arn_first,
            "case {label:?}: expected {arn_first:?}, got {replayed_there}"
        );
        let (status, described_there) = emulator
            .post_in(
                case.first,
                "/describeNotificationRule",
                &json!({ "Arn": arn_first }),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {label:?}: the subscribed rule must describe, got {status} with {described_there}"
        );
        assert_eq!(
            target_addresses_of(&described_there),
            vec![address.clone()],
            "case {label:?}: the rule carries exactly its one subscription, got {described_there}"
        );
    }
}

/// Every permutation of three positions — the whole order space of a three-entry
/// collection, used to re-list one in every order a caller could have sent it.
const PERMUTATIONS_OF_THREE: [[usize; 3]; 6] = [
    [0, 1, 2],
    [0, 2, 1],
    [1, 0, 2],
    [1, 2, 0],
    [2, 0, 1],
    [2, 1, 0],
];

/// One replay whose collections changed in CONTENT, which stays a changed parameter.
struct ChangedCase<'a> {
    label: &'a str,
    targets: Vec<(&'a str, &'a str)>,
    event_ids: Vec<&'a str>,
}

/// The collections a `ClientRequestToken` is matched on carry no order in the rule a
/// create stores, so a replay that differs only in the order it lists one of them reports
/// the first request's rule — while a replay that changes what a collection CONTAINS is
/// still the "repeated with a changed parameter" the member refuses.
///
/// The replaying rows walk every permutation of both three-entry collections (and a
/// re-listed address, which is one subscription); the refused rows change the content of
/// each collection in every way one can change: an entry's value, an entry added, an entry
/// removed. (`Tags` has no wire order to vary: a JSON object's members reach the handler
/// key-ordered, and the rule stores them key-ordered too.)
#[tokio::test]
async fn an_idempotent_replay_ignores_the_order_a_collection_was_listed_in() {
    let emulator = Emulator::new();

    const TARGETS: [(&str, &str); 3] = [
        ("SNS", "arn:aws:sns:us-east-1:123456789012:order-a"),
        ("SNS", "arn:aws:sns:us-east-1:123456789012:order-b"),
        (
            "AWSChatbotSlack",
            "arn:aws:chatbot::123456789012:chat-configuration/slack-channel/order",
        ),
    ];
    // Three catalogued CodeCommit event types (the catalog in src/state.rs, whose source
    // is `EventTypeSummary$EventTypeId`'s own documentation).
    const EVENT_IDS: [&str; 3] = [
        "codecommit-repository-pull-request-created",
        "codecommit-repository-comments-on-commits",
        "codecommit-repository-branches-and-tags-created",
    ];
    const TOKEN: &str = "order-insensitive-token";
    const NAME: &str = "order-insensitive";

    fn request(targets: &[(&str, &str)], event_ids: &[&str]) -> Value {
        json!({
            "Name": NAME,
            "Resource": "arn:aws:codecommit:us-east-1:123456789012:MyRepo",
            "DetailType": "BASIC",
            "EventTypeIds": event_ids,
            "Targets": targets.iter().map(target_json).collect::<Vec<_>>(),
            "Tags": { "Team": "dev", "env": "prod" },
            "ClientRequestToken": TOKEN,
        })
    }

    let first = emulator
        .ok(
            "the first create",
            "/createNotificationRule",
            &request(&TARGETS, &EVENT_IDS),
        )
        .await;
    let arn = string(&first, "Arn");

    for targets_order in PERMUTATIONS_OF_THREE {
        for event_order in PERMUTATIONS_OF_THREE {
            let case = format!("targets {targets_order:?}, event ids {event_order:?}");
            let targets: Vec<(&str, &str)> =
                targets_order.iter().map(|index| TARGETS[*index]).collect();
            let event_ids: Vec<&str> = event_order
                .iter()
                .map(|index| EVENT_IDS[*index])
                .collect();
            let replay = emulator
                .ok(&case, "/createNotificationRule", &request(&targets, &event_ids))
                .await;
            assert_eq!(
                string(&replay, "Arn"),
                arn,
                "case {case:?}: a replay that only reorders a collection must report the \
                 first rule {arn:?}, got {replay}"
            );
        }
    }

    // A repeated address is one subscription, with the type last given for it, so naming
    // an address twice is the same parameter as naming it once.
    let mut repeated: Vec<(&str, &str)> = TARGETS.to_vec();
    repeated.insert(0, TARGETS[2]);
    let replay = emulator
        .ok(
            "a repeated target address",
            "/createNotificationRule",
            &request(&repeated, &EVENT_IDS),
        )
        .await;
    assert_eq!(
        string(&replay, "Arn"),
        arn,
        "case \"a repeated target address\": expected the first rule {arn:?}, got {replay}"
    );

    let changed = [
        ChangedCase {
            label: "one target address changed",
            targets: vec![
                TARGETS[0],
                ("SNS", "arn:aws:sns:us-east-1:123456789012:order-c"),
                TARGETS[2],
            ],
            event_ids: EVENT_IDS.to_vec(),
        },
        ChangedCase {
            label: "one target type changed",
            targets: vec![("AWSChatbotSlack", TARGETS[0].1), TARGETS[1], TARGETS[2]],
            event_ids: EVENT_IDS.to_vec(),
        },
        ChangedCase {
            label: "a target removed",
            targets: vec![TARGETS[0], TARGETS[1]],
            event_ids: EVENT_IDS.to_vec(),
        },
        ChangedCase {
            label: "a target added",
            targets: vec![
                TARGETS[0],
                TARGETS[1],
                TARGETS[2],
                ("SNS", "arn:aws:sns:us-east-1:123456789012:order-d"),
            ],
            event_ids: EVENT_IDS.to_vec(),
        },
        ChangedCase {
            label: "one event id changed",
            targets: TARGETS.to_vec(),
            event_ids: vec![
                EVENT_IDS[0],
                EVENT_IDS[1],
                "codecommit-repository-pull-request-merged",
            ],
        },
        ChangedCase {
            label: "an event id removed",
            targets: TARGETS.to_vec(),
            event_ids: vec![EVENT_IDS[0], EVENT_IDS[1]],
        },
    ];
    for ChangedCase {
        label,
        targets,
        event_ids,
    } in &changed
    {
        let (status, parsed) = emulator
            .post("/createNotificationRule", &request(targets, event_ids))
            .await;
        assert_eq!(
            status, 400,
            "case {label:?}: a token reused with changed collection content is refused, \
             got {status} with {parsed}"
        );
        assert_eq!(
            error_code(&parsed),
            "ValidationException",
            "case {label:?}: got {parsed}"
        );
    }

    // Neither the replays nor the refusals created a second rule.
    let listed = emulator
        .ok("after the replays", "/listNotificationRules", &json!({}))
        .await;
    let matching = listed
        .get("NotificationRules")
        .and_then(Value::as_array)
        .map(|rules| {
            rules
                .iter()
                .filter(|summary| string(summary, "Arn") == arn)
                .count()
        })
        .unwrap_or_default();
    assert_eq!(
        matching, 1,
        "case \"after the replays\": exactly one rule must exist for {arn:?}, got {listed}"
    );
}

/// Describing an ARN the store does not hold is a 404.
#[tokio::test]
async fn describing_an_unknown_rule_is_a_404() {
    let emulator = Emulator::new();

    for arn in [
        "arn:aws:codestar-notifications:us-east-1:000000000000:notificationrule/11111111-1111-4111-8111-111111111111",
        "arn:aws:codestar-notifications:eu-west-1:000000000000:notificationrule/does-not-exist",
    ] {
        let (status, parsed) = emulator
            .post("/describeNotificationRule", &json!({ "Arn": arn }))
            .await;
        assert_eq!(
            status, 404,
            "case {arn:?}: expected 404, got {status} with {parsed}"
        );
        assert_eq!(
            error_code(&parsed),
            "ResourceNotFoundException",
            "case {arn:?}: got {parsed}"
        );
    }
}

/// Create a fixed set of rules and return their ARNs in creation order.
async fn seed_rules(emulator: &Emulator, count: usize) -> Vec<String> {
    let mut arns = Vec::with_capacity(count);
    for index in 0..count {
        let created = emulator
            .ok(
                "seed",
                "/createNotificationRule",
                &json!({
                    "Name": format!("seeded-{index}"),
                    "Resource": format!("arn:aws:codecommit:us-east-1:123456789012:Repo{}", index % 2),
                    "DetailType": "BASIC",
                    "EventTypeIds": ["codecommit-repository-pull-request-created"],
                    "Targets": [{
                        "TargetType": "SNS",
                        "TargetAddress": format!("arn:aws:sns:us-east-1:123456789012:topic-{index}"),
                    }],
                }),
            )
            .await;
        arns.push(string(&created, "Arn"));
    }
    arns
}

/// Whatever page size a client asks for, following `NextToken` walks every rule exactly
/// once, in the account's creation order.
#[tokio::test]
async fn paging_with_any_max_results_walks_every_rule_once() {
    let emulator = Emulator::new();
    let expected = seed_rules(&emulator, 7).await;

    // Row 1 is the modelled minimum page size, row 5 is the whole collection in one
    // page, row 100 is the modelled maximum, and `None` is a request with no
    // `MaxResults` at all.
    for max_results in [Some(1), Some(2), Some(3), Some(7), Some(100), None] {
        let case = format!("MaxResults={max_results:?}");
        let mut seen: Vec<String> = Vec::new();
        let mut token: Option<String> = None;
        let mut pages = 0;
        loop {
            let mut body = json!({});
            if let Some(max) = max_results {
                body["MaxResults"] = json!(max);
            }
            if let Some(value) = &token {
                body["NextToken"] = json!(value);
            }
            let listed = emulator.ok(&case, "/listNotificationRules", &body).await;
            let page = listed
                .get("NotificationRules")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            if let Some(max) = max_results {
                assert!(
                    page.len() <= max as usize,
                    "case {case:?}: a page must not exceed MaxResults, got {listed}"
                );
            }
            for summary in &page {
                let id = string(summary, "Id");
                assert!(
                    (1..=40).contains(&id.len()),
                    "case {case:?}: every summary carries the rule's own Id, got {summary}"
                );
                seen.push(string(summary, "Arn"));
            }
            pages += 1;
            assert!(
                pages <= 20,
                "case {case:?}: pagination did not terminate after {pages} pages"
            );
            match listed.get("NextToken").and_then(Value::as_str) {
                Some(next) => token = Some(next.to_string()),
                None => break,
            }
        }
        assert_eq!(
            seen, expected,
            "case {case:?}: paging must yield every rule once, in creation order"
        );
    }
}

/// A `NextToken` this service did not mint does not decode.
#[tokio::test]
async fn an_undecodable_next_token_is_refused() {
    let emulator = Emulator::new();
    seed_rules(&emulator, 2).await;

    // Each row satisfies `NextToken`'s `^[\w/+=]+$` pattern, so it reaches the handler.
    for token in ["notarealtoken", "deadbeef", "AAAA====", "7"] {
        let (status, parsed) = emulator
            .post("/listNotificationRules", &json!({ "NextToken": token }))
            .await;
        assert_eq!(
            status, 400,
            "case {token:?}: expected 400, got {status} with {parsed}"
        );
        assert_eq!(
            error_code(&parsed),
            "InvalidNextTokenException",
            "case {token:?}: got {parsed}"
        );
    }
}

/// `MaxResults` outside its modelled 1..100 range is refused.
#[tokio::test]
async fn max_results_outside_the_modelled_range_is_refused() {
    let emulator = Emulator::new();
    seed_rules(&emulator, 2).await;

    for (max_results, accepted) in [(0, false), (1, true), (100, true), (101, false)] {
        let (status, parsed) = emulator
            .post(
                "/listNotificationRules",
                &json!({ "MaxResults": max_results }),
            )
            .await;
        let expected = if accepted { 200 } else { 400 };
        assert_eq!(
            status, expected,
            "case MaxResults={max_results}: expected {expected}, got {status} with {parsed}"
        );
    }
}

/// Filters are ORed within one filter name and ANDed across names, as `Filters`
/// documents.
#[tokio::test]
async fn filters_or_within_a_name_and_and_across_names() {
    let emulator = Emulator::new();
    let arns = seed_rules(&emulator, 4).await;
    // `seed_rules` alternates the resource and gives each rule its own topic.
    let repo0 = "arn:aws:codecommit:us-east-1:123456789012:Repo0";
    let repo1 = "arn:aws:codecommit:us-east-1:123456789012:Repo1";

    let cases: Vec<(&str, Value, Vec<String>)> = vec![
        (
            "one RESOURCE filter",
            json!([{ "Name": "RESOURCE", "Value": repo0 }]),
            vec![arns[0].clone(), arns[2].clone()],
        ),
        (
            "two RESOURCE filters are an OR",
            json!([
                { "Name": "RESOURCE", "Value": repo0 },
                { "Name": "RESOURCE", "Value": repo1 },
            ]),
            arns.clone(),
        ),
        (
            "RESOURCE and TARGET_ADDRESS are an AND",
            json!([
                { "Name": "RESOURCE", "Value": repo0 },
                { "Name": "TARGET_ADDRESS", "Value": "arn:aws:sns:us-east-1:123456789012:topic-2" },
            ]),
            vec![arns[2].clone()],
        ),
        (
            "an AND with no overlap matches nothing",
            json!([
                { "Name": "RESOURCE", "Value": repo1 },
                { "Name": "TARGET_ADDRESS", "Value": "arn:aws:sns:us-east-1:123456789012:topic-2" },
            ]),
            vec![],
        ),
        (
            "EVENT_TYPE_ID matches every seeded rule",
            json!([{ "Name": "EVENT_TYPE_ID", "Value": "codecommit-repository-pull-request-created" }]),
            arns.clone(),
        ),
        (
            "an event type nothing was created with matches nothing",
            json!([{ "Name": "EVENT_TYPE_ID", "Value": "codebuild-project-build-state-failed" }]),
            vec![],
        ),
    ];

    for (case, filters, expected) in cases {
        let listed = emulator
            .ok(case, "/listNotificationRules", &json!({ "Filters": filters }))
            .await;
        let got = listed_arns(&listed);
        assert_eq!(
            got, expected,
            "case {case:?}: unexpected filtered listing {listed}"
        );
    }
}

/// A notification rule is a REGIONAL resource: a listing names only the region it was
/// asked in, and an ARN from another region is not found through this region's endpoint.
/// Its NAME is not regional, though — the name index is the account's, which the suites
/// at the end of this file cover — so each region's rule here carries a name of its own.
#[tokio::test]
async fn rules_are_scoped_to_the_region_they_were_created_in() {
    let emulator = Emulator::new();
    let request_for = |region: &str| {
        json!({
            "Name": format!("scoped-{region}"),
            "Resource": "arn:aws:codecommit:us-east-1:123456789012:MyRepo",
            "DetailType": "BASIC",
            "EventTypeIds": ["codecommit-repository-pull-request-created"],
            "Targets": [],
        })
    };

    let mut arns: BTreeMap<&str, String> = BTreeMap::new();
    for region in ["us-east-1", "eu-west-1", "ap-southeast-2"] {
        let (status, created) = emulator
            .post_in(region, "/createNotificationRule", &request_for(region))
            .await;
        assert_eq!(
            status, 200,
            "case {region:?}: a rule of its own name is created in each region, got {status} with {created}"
        );
        arns.insert(region, string(&created, "Arn"));
    }

    // The name IS taken once a rule holds it.
    let (status, parsed) = emulator
        .post_in(
            "eu-west-1",
            "/createNotificationRule",
            &request_for("eu-west-1"),
        )
        .await;
    assert_eq!(
        status, 409,
        "case \"the same name twice in one region\": expected 409, got {status} with {parsed}"
    );

    for (region, arn) in &arns {
        // Each region lists exactly its own rule.
        let (status, listed) = emulator
            .post_in(region, "/listNotificationRules", &json!({}))
            .await;
        assert_eq!(status, 200, "case {region:?}: got {status} with {listed}");
        let held = listed_arns(&listed);
        assert_eq!(
            held,
            vec![arn.clone()],
            "case {region:?}: a regional listing names only that region's rules, got {listed}"
        );

        // And the other regions' ARNs are not found here.
        for (other_region, other_arn) in &arns {
            let (status, parsed) = emulator
                .post_in(region, "/describeNotificationRule", &json!({ "Arn": other_arn }))
                .await;
            let expected = if other_region == region { 200 } else { 404 };
            assert_eq!(
                status, expected,
                "case {region:?} describing {other_region:?}: expected {expected}, got {status} with {parsed}"
            );
        }
    }
}

/// The filter list a request may carry is bounded.
#[tokio::test]
async fn an_oversized_filter_list_is_refused() {
    let emulator = Emulator::new();
    seed_rules(&emulator, 1).await;

    for (count, accepted) in [(1, true), (32, true), (33, false), (500, false)] {
        let filters: Vec<Value> = (0..count)
            .map(|index| json!({ "Name": "RESOURCE", "Value": format!("arn:aws:codecommit:us-east-1:123456789012:Repo{index}") }))
            .collect();
        let (status, parsed) = emulator
            .post("/listNotificationRules", &json!({ "Filters": filters }))
            .await;
        let expected = if accepted { 200 } else { 400 };
        assert_eq!(
            status, expected,
            "case \"{count} filters\": expected {expected}, got {status} with {parsed}"
        );
        if !accepted {
            assert_eq!(
                error_code(&parsed),
                "ValidationException",
                "case \"{count} filters\": got {parsed}"
            );
        }
    }
}

/// `Subscribe` upserts one target per address on the stored rule, and the next describe
/// sees it.
#[tokio::test]
async fn subscribe_upserts_a_target_the_next_describe_reports() {
    let emulator = Emulator::new();
    let created = emulator
        .ok("subscribe", "/createNotificationRule", &RULE_CASES[0].request())
        .await;
    let arn = string(&created, "Arn");

    // Each row is (target type, address, how many targets the rule must then hold).
    let rows = [
        ("SNS", "arn:aws:sns:us-east-1:123456789012:second-topic", 2),
        ("SNS", "arn:aws:sns:us-east-1:123456789012:third-topic", 3),
        // The same address again is one subscription, not a second one...
        ("SNS", "arn:aws:sns:us-east-1:123456789012:third-topic", 3),
        // ...and re-stating it with another type updates the type in place.
        ("AWSChatbotSlack", "arn:aws:sns:us-east-1:123456789012:third-topic", 3),
    ];

    for (target_type, address, expected_len) in rows {
        let case = format!("{target_type} {address}");
        let subscribed = emulator
            .ok(
                &case,
                "/subscribe",
                &json!({
                    "Arn": arn,
                    "Target": { "TargetType": target_type, "TargetAddress": address },
                }),
            )
            .await;
        assert_eq!(
            string(&subscribed, "Arn"),
            arn,
            "case {case:?}: subscribe reports the rule it subscribed to, got {subscribed}"
        );

        let described = emulator
            .ok(&case, "/describeNotificationRule", &json!({ "Arn": arn }))
            .await;
        let targets = described
            .get("Targets")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        assert_eq!(
            targets.len(),
            expected_len,
            "case {case:?}: expected {expected_len} targets, got {described}"
        );
        let found = targets
            .iter()
            .find(|summary| string(summary, "TargetAddress") == address)
            .unwrap_or_else(|| panic!("case {case:?}: {address} is missing from {described}"));
        assert_eq!(
            string(found, "TargetType"),
            target_type,
            "case {case:?}: the last type given for an address wins, got {found}"
        );
    }
}

/// Subscribing on an ARN the store does not hold is a 404; an incomplete target is a
/// 400 `ConfigurationException`; and a rule cannot hold more targets than the model
/// allows.
#[tokio::test]
async fn subscribe_refuses_an_unknown_rule_an_incomplete_target_and_an_overfull_rule() {
    let emulator = Emulator::new();
    let created = emulator
        .ok("overfull", "/createNotificationRule", &RULE_CASES[2].request())
        .await;
    let arn = string(&created, "Arn");
    let unknown =
        "arn:aws:codestar-notifications:us-east-1:000000000000:notificationrule/22222222-2222-4222-8222-222222222222";

    let (status, parsed) = emulator
        .post(
            "/subscribe",
            &json!({
                "Arn": unknown,
                "Target": { "TargetType": "SNS", "TargetAddress": "arn:aws:sns:us-east-1:123456789012:t" },
            }),
        )
        .await;
    assert_eq!(
        status, 404,
        "case \"unknown rule\": expected 404, got {status} with {parsed}"
    );
    assert_eq!(
        error_code(&parsed),
        "ResourceNotFoundException",
        "case \"unknown rule\": got {parsed}"
    );

    for (case, target) in [
        ("no address", json!({ "TargetType": "SNS" })),
        (
            "no type",
            json!({ "TargetAddress": "arn:aws:sns:us-east-1:123456789012:t" }),
        ),
    ] {
        let (status, parsed) = emulator
            .post("/subscribe", &json!({ "Arn": arn, "Target": target }))
            .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400, got {status} with {parsed}"
        );
        assert_eq!(
            error_code(&parsed),
            "ConfigurationException",
            "case {case:?}: got {parsed}"
        );
    }

    // `Targets` is `@length(min: 0, max: 10)`: the tenth address fits, the eleventh does
    // not.
    for index in 0..11 {
        let address = format!("arn:aws:sns:us-east-1:123456789012:fill-{index}");
        let (status, parsed) = emulator
            .post(
                "/subscribe",
                &json!({
                    "Arn": arn,
                    "Target": { "TargetType": "SNS", "TargetAddress": address },
                }),
            )
            .await;
        let expected = if index < 10 { 200 } else { 400 };
        assert_eq!(
            status, expected,
            "case \"target {index}\": expected {expected}, got {status} with {parsed}"
        );
        if expected == 400 {
            assert_eq!(
                error_code(&parsed),
                "ConfigurationException",
                "case \"target {index}\": got {parsed}"
            );
        }
    }
}

/// `UpdateNotificationRule` changes the members it is given and nothing else, and the
/// change is what the next describe reports.
#[tokio::test]
async fn update_mutates_only_the_members_it_is_given() {
    let emulator = Emulator::new();

    // Each row is (label, the patch, the members it must change).
    let rows: Vec<(&str, Value)> = vec![
        ("status only", json!({ "Status": "DISABLED" })),
        ("detail type only", json!({ "DetailType": "BASIC" })),
        ("name only", json!({ "Name": "renamed-rule" })),
        (
            "event type ids only",
            json!({ "EventTypeIds": ["codebuild-project-build-state-failed"] }),
        ),
        (
            "targets only",
            json!({ "Targets": [{ "TargetType": "SNS", "TargetAddress": "arn:aws:sns:us-east-1:123456789012:replacement" }] }),
        ),
        (
            "several members at once",
            json!({ "Name": "multi-updated", "Status": "DISABLED", "DetailType": "BASIC" }),
        ),
    ];

    for (index, (case, patch)) in rows.iter().enumerate() {
        let mut create = RULE_CASES[0].request();
        create["Name"] = json!(format!("update-case-{index}"));
        let created = emulator.ok(case, "/createNotificationRule", &create).await;
        let arn = string(&created, "Arn");
        let before = emulator
            .ok(case, "/describeNotificationRule", &json!({ "Arn": arn }))
            .await;

        // A measurable gap, so the bumped LastModifiedTimestamp is observable.
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;

        let mut body = patch.clone();
        body["Arn"] = json!(arn);
        let updated = emulator.ok(case, "/updateNotificationRule", &body).await;
        assert_eq!(
            updated,
            json!({}),
            "case {case:?}: UpdateNotificationRule has no output members, got {updated}"
        );

        let after = emulator
            .ok(case, "/describeNotificationRule", &json!({ "Arn": arn }))
            .await;
        assert!(
            number(&after, "LastModifiedTimestamp") > number(&before, "LastModifiedTimestamp"),
            "case {case:?}: LastModifiedTimestamp must be bumped, got {} then {}",
            number(&before, "LastModifiedTimestamp"),
            number(&after, "LastModifiedTimestamp")
        );
        assert_eq!(
            number(&after, "CreatedTimestamp"),
            number(&before, "CreatedTimestamp"),
            "case {case:?}: CreatedTimestamp never changes, got {after}"
        );

        for member in ["Name", "Status", "DetailType"] {
            let expected = patch
                .get(member)
                .and_then(Value::as_str)
                .map_or_else(|| string(&before, member), str::to_string);
            assert_eq!(
                string(&after, member),
                expected,
                "case {case:?}: expected {member} {expected:?}, got {after}"
            );
        }

        let expected_event_type_ids = patch
            .get("EventTypeIds")
            .and_then(Value::as_array)
            .map_or_else(
                || event_type_ids_of(&before),
                |ids| {
                    ids.iter()
                        .map(|id| id.as_str().unwrap_or_default().to_string())
                        .collect()
                },
            );
        assert_eq!(
            event_type_ids_of(&after),
            expected_event_type_ids,
            "case {case:?}: expected EventTypes {expected_event_type_ids:?}, got {after}"
        );

        let expected_addresses = patch.get("Targets").and_then(Value::as_array).map_or_else(
            || target_addresses_of(&before),
            |targets| {
                targets
                    .iter()
                    .map(|target| string(target, "TargetAddress"))
                    .collect()
            },
        );
        assert_eq!(
            target_addresses_of(&after),
            expected_addresses,
            "case {case:?}: expected Targets {expected_addresses:?}, got {after}"
        );

        // Tags are untouched by this operation ("To add or remove tags for a
        // notification rule, you must use TagResource and UntagResource").
        assert_eq!(
            tags_of(&after),
            tags_of(&before),
            "case {case:?}: Tags must be untouched, got {after}"
        );
    }
}

fn event_type_ids_of(body: &Value) -> Vec<String> {
    body.get("EventTypes")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .map(|summary| string(summary, "EventTypeId"))
                .collect()
        })
        .unwrap_or_default()
}

pub(crate) fn target_addresses_of(body: &Value) -> Vec<String> {
    body.get("Targets")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .map(|summary| string(summary, "TargetAddress"))
                .collect()
        })
        .unwrap_or_default()
}

/// Updating an ARN the store does not hold is a 404, and a rename onto a name another
/// rule already holds is refused.
#[tokio::test]
async fn update_refuses_an_unknown_rule_and_a_name_already_taken() {
    let emulator = Emulator::new();
    let first = emulator
        .ok("taken", "/createNotificationRule", &RULE_CASES[0].request())
        .await;
    let mut second_request = RULE_CASES[1].request();
    second_request["Name"] = json!("the-other-rule");
    let second = emulator
        .ok("taken", "/createNotificationRule", &second_request)
        .await;

    let (status, parsed) = emulator
        .post(
            "/updateNotificationRule",
            &json!({
                "Arn": "arn:aws:codestar-notifications:us-east-1:000000000000:notificationrule/33333333-3333-4333-8333-333333333333",
                "Status": "DISABLED",
            }),
        )
        .await;
    assert_eq!(
        status, 404,
        "case \"unknown rule\": expected 404, got {status} with {parsed}"
    );
    assert_eq!(
        error_code(&parsed),
        "ResourceNotFoundException",
        "case \"unknown rule\": got {parsed}"
    );

    let (status, parsed) = emulator
        .post(
            "/updateNotificationRule",
            &json!({ "Arn": string(&second, "Arn"), "Name": RULE_CASES[0].name }),
        )
        .await;
    assert_eq!(
        status, 400,
        "case \"name already taken\": expected 400, got {status} with {parsed}"
    );
    assert_eq!(
        error_code(&parsed),
        "ValidationException",
        "case \"name already taken\": got {parsed}"
    );

    // Renaming a rule to its OWN name is not a conflict.
    let (status, parsed) = emulator
        .post(
            "/updateNotificationRule",
            &json!({ "Arn": string(&first, "Arn"), "Name": RULE_CASES[0].name }),
        )
        .await;
    assert_eq!(
        status, 200,
        "case \"rename to its own name\": expected 200, got {status} with {parsed}"
    );
}

/// A renamed rule frees its old name and holds the new one.
#[tokio::test]
async fn renaming_a_rule_moves_the_name_index() {
    let emulator = Emulator::new();
    let created = emulator
        .ok("rename", "/createNotificationRule", &RULE_CASES[0].request())
        .await;
    let arn = string(&created, "Arn");

    emulator
        .ok(
            "rename",
            "/updateNotificationRule",
            &json!({ "Arn": arn, "Name": "renamed" }),
        )
        .await;

    // The old name is free again...
    let mut reuse = RULE_CASES[0].request();
    reuse["Targets"] = json!([]);
    emulator
        .ok("rename", "/createNotificationRule", &reuse)
        .await;

    // ...and the new one is taken.
    let mut taken = RULE_CASES[0].request();
    taken["Name"] = json!("renamed");
    let (status, parsed) = emulator.post("/createNotificationRule", &taken).await;
    assert_eq!(
        status, 409,
        "case \"the new name is taken\": expected 409, got {status} with {parsed}"
    );
}

/// Delete removes the rule from the store: describe answers 404, the listing no longer
/// holds it, its name is reusable, and a second delete is a success that deletes
/// nothing (the operation models no not-found error).
#[tokio::test]
async fn delete_removes_the_rule_from_the_store() {
    let emulator = Emulator::new();
    let arns = seed_rules(&emulator, 3).await;

    for (index, arn) in arns.iter().enumerate() {
        let case = format!("delete {index}");
        let deleted = emulator
            .ok(&case, "/deleteNotificationRule", &json!({ "Arn": arn }))
            .await;
        assert_eq!(
            string(&deleted, "Arn"),
            *arn,
            "case {case:?}: delete reports the ARN of the rule it deleted, got {deleted}"
        );

        let (status, parsed) = emulator
            .post("/describeNotificationRule", &json!({ "Arn": arn }))
            .await;
        assert_eq!(
            status, 404,
            "case {case:?}: a deleted rule is gone, got {status} with {parsed}"
        );

        let listed = emulator
            .ok(&case, "/listNotificationRules", &json!({}))
            .await;
        let remaining: Vec<String> = listed
            .get("NotificationRules")
            .and_then(Value::as_array)
            .map(|rules| rules.iter().map(|r| string(r, "Arn")).collect())
            .unwrap_or_default();
        assert_eq!(
            remaining,
            arns[index + 1..].to_vec(),
            "case {case:?}: the listing must hold exactly the rules that are left, got {listed}"
        );

        // Deleting it again changes nothing and is not an error.
        let (status, parsed) = emulator
            .post("/deleteNotificationRule", &json!({ "Arn": arn }))
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: delete models no not-found error, got {status} with {parsed}"
        );

        // The name the rule held is free again. Create it anew, then delete it so the
        // next row's listing assertion still sees only the seeded rules.
        let recreated = emulator
            .ok(
                &case,
                "/createNotificationRule",
                &json!({
                    "Name": format!("seeded-{index}"),
                    "Resource": "arn:aws:codecommit:us-east-1:123456789012:MyRepo",
                    "DetailType": "BASIC",
                    "EventTypeIds": ["codecommit-repository-pull-request-created"],
                    "Targets": [],
                }),
            )
            .await;
        emulator
            .ok(
                &case,
                "/deleteNotificationRule",
                &json!({ "Arn": string(&recreated, "Arn") }),
            )
            .await;
    }
}

/// A target the service subscribes is `ACTIVE` as soon as it exists: the association
/// is usable when the call that created it returns, so there is no transient status for
/// a later read to settle.
#[tokio::test]
async fn a_subscribed_target_is_active_from_the_first_read() {
    let emulator = Emulator::new();
    let created = emulator
        .ok("activation", "/createNotificationRule", &RULE_CASES[0].request())
        .await;
    let arn = string(&created, "Arn");

    let described = emulator
        .ok("activation", "/describeNotificationRule", &json!({ "Arn": arn }))
        .await;
    assert_eq!(
        target_statuses_of(&described),
        vec!["ACTIVE".to_string()],
        "case \"immediately after create\": expected ACTIVE, got {described}"
    );

    // Reading it again changes nothing: the status is terminal, not settled by a read.
    let described = emulator
        .ok("activation", "/describeNotificationRule", &json!({ "Arn": arn }))
        .await;
    assert_eq!(
        target_statuses_of(&described),
        vec!["ACTIVE".to_string()],
        "case \"a second read\": expected ACTIVE, got {described}"
    );

    // A target subscribed later is ACTIVE straight away too.
    emulator
        .ok(
            "activation",
            "/subscribe",
            &json!({
                "Arn": arn,
                "Target": { "TargetType": "SNS", "TargetAddress": "arn:aws:sns:us-east-1:123456789012:late" },
            }),
        )
        .await;
    let described = emulator
        .ok("activation", "/describeNotificationRule", &json!({ "Arn": arn }))
        .await;
    assert_eq!(
        target_statuses_of(&described),
        vec!["ACTIVE".to_string(), "ACTIVE".to_string()],
        "case \"a newly subscribed target\": expected both ACTIVE, got {described}"
    );
}

pub(crate) fn target_statuses_of(body: &Value) -> Vec<String> {
    body.get("Targets")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .map(|summary| string(summary, "TargetStatus"))
                .collect()
        })
        .unwrap_or_default()
}

/// One `ClientRequestToken` used on two different operations is two records, not one:
/// neither operation hands back the other's resource.
#[tokio::test]
async fn one_token_used_on_create_and_subscribe_does_not_collide() {
    let emulator = Emulator::new();
    let token = "shared-token";

    let mut create = RULE_CASES[0].request();
    create["ClientRequestToken"] = json!(token);
    let created = emulator.ok(token, "/createNotificationRule", &create).await;
    let arn = string(&created, "Arn");

    let subscribed = emulator
        .ok(
            token,
            "/subscribe",
            &json!({
                "Arn": arn,
                "Target": { "TargetType": "SNS", "TargetAddress": "arn:aws:sns:us-east-1:123456789012:shared" },
                "ClientRequestToken": token,
            }),
        )
        .await;
    assert_eq!(
        string(&subscribed, "Arn"),
        arn,
        "case {token:?}: subscribe must answer for the rule it was given, got {subscribed}"
    );

    // Both replays still answer from their own record.
    let create_replay = emulator.ok(token, "/createNotificationRule", &create).await;
    assert_eq!(
        string(&create_replay, "Arn"),
        arn,
        "case {token:?}: the create replay must report the original rule, got {create_replay}"
    );
    let described = emulator
        .ok(token, "/describeNotificationRule", &json!({ "Arn": arn }))
        .await;
    assert_eq!(
        target_addresses_of(&described).len(),
        2,
        "case {token:?}: the subscribe must have landed, got {described}"
    );
}

/// The account holds a bounded number of rules: the request past the cap is refused
/// with the modelled `LimitExceededException` rather than growing the store further.
#[tokio::test]
async fn the_rule_store_is_bounded_per_account() {
    let emulator = Emulator::new();
    let cap = codestar::state::MAX_RULES_PER_REGION;

    for index in 0..cap {
        let (status, parsed) = emulator
            .post(
                "/createNotificationRule",
                &json!({
                    "Name": format!("bounded-{index}"),
                    "Resource": "arn:aws:codecommit:us-east-1:123456789012:MyRepo",
                    "DetailType": "BASIC",
                    "EventTypeIds": ["codecommit-repository-pull-request-created"],
                    "Targets": [],
                }),
            )
            .await;
        assert_eq!(
            status, 200,
            "case \"rule {index} of {cap}\": expected 200, got {status} with {parsed}"
        );
    }

    let (status, parsed) = emulator
        .post(
            "/createNotificationRule",
            &json!({
                "Name": "one-too-many",
                "Resource": "arn:aws:codecommit:us-east-1:123456789012:MyRepo",
                "DetailType": "BASIC",
                "EventTypeIds": ["codecommit-repository-pull-request-created"],
                "Targets": [],
            }),
        )
        .await;
    assert_eq!(
        status, 400,
        "case \"one past the cap\": expected 400, got {status} with {parsed}"
    );
    assert_eq!(
        error_code(&parsed),
        "LimitExceededException",
        "case \"one past the cap\": got {parsed}"
    );
}

/// The store is bounded by a figure that does NOT depend on a request-controlled key:
/// the region a rule lands in comes from the caller's own credential scope, so a client
/// that varies it must not be able to open a fresh per-region budget forever. Once the
/// whole store is at `MAX_RULES_TOTAL`, a create in a region that holds NO rules at all
/// is still refused with the modelled `LimitExceededException`.
#[tokio::test]
async fn the_rule_store_is_bounded_across_every_region() {
    let emulator = Emulator::new();
    let per_region = codestar::state::MAX_RULES_PER_REGION;
    let total = codestar::state::MAX_RULES_TOTAL;
    // Each region takes the per-region cap, so filling the global cap takes this many
    // of them — and the next region after that holds nothing.
    let regions = total / per_region;

    for region_index in 0..regions {
        let region = format!("eu-region-{region_index}");
        for index in 0..per_region {
            let (status, parsed) = emulator
                .post_in(
                    &region,
                    "/createNotificationRule",
                    &json!({
                        "Name": format!("spread-{region}-{index}"),
                        "Resource": "arn:aws:codecommit:us-east-1:123456789012:MyRepo",
                        "DetailType": "BASIC",
                        "EventTypeIds": ["codecommit-repository-pull-request-created"],
                        "Targets": [],
                    }),
                )
                .await;
            assert_eq!(
                status, 200,
                "case \"rule {index} in {region}\": expected 200, got {status} with {parsed}"
            );
        }
    }

    let (status, parsed) = emulator
        .post_in(
            "eu-region-empty",
            "/createNotificationRule",
            &json!({
                "Name": "one-region-too-many",
                "Resource": "arn:aws:codecommit:us-east-1:123456789012:MyRepo",
                "DetailType": "BASIC",
                "EventTypeIds": ["codecommit-repository-pull-request-created"],
                "Targets": [],
            }),
        )
        .await;
    assert_eq!(
        status, 400,
        "case \"a fresh region past the global cap of {total}\": expected 400, got {status} with {parsed}"
    );
    assert_eq!(
        error_code(&parsed),
        "LimitExceededException",
        "case \"a fresh region past the global cap of {total}\": got {parsed}"
    );
}

/// An address no rule subscribes to any more is released, so a later subscription to it
/// is a NEW subscription — reported, with its own status, by the rule that made it.
#[tokio::test]
async fn a_target_is_released_when_its_last_rule_goes_away() {
    let emulator = Emulator::new();
    let address = "arn:aws:sns:us-east-1:123456789012:recycled";

    let request = json!({
        "Name": "recycler",
        "Resource": "arn:aws:codecommit:us-east-1:123456789012:MyRepo",
        "DetailType": "BASIC",
        "EventTypeIds": ["codecommit-repository-pull-request-created"],
        "Targets": [{ "TargetType": "SNS", "TargetAddress": address }],
    });
    let created = emulator
        .ok("recycled", "/createNotificationRule", &request)
        .await;
    let arn = string(&created, "Arn");
    let described = emulator
        .ok("recycled", "/describeNotificationRule", &json!({ "Arn": arn }))
        .await;
    assert_eq!(
        target_statuses_of(&described),
        vec!["ACTIVE".to_string()],
        "case \"before the rule goes away\": expected ACTIVE, got {described}"
    );

    emulator
        .ok("recycled", "/deleteNotificationRule", &json!({ "Arn": arn }))
        .await;
    let recreated = emulator
        .ok("recycled", "/createNotificationRule", &request)
        .await;
    let described = emulator
        .ok(
            "recycled",
            "/describeNotificationRule",
            &json!({ "Arn": string(&recreated, "Arn") }),
        )
        .await;
    assert_eq!(
        target_addresses_of(&described),
        vec![address.to_string()],
        "case \"a fresh subscription to a released address\": expected the address back, got {described}"
    );
    assert_eq!(
        target_statuses_of(&described),
        vec!["ACTIVE".to_string()],
        "case \"a fresh subscription to a released address\": expected ACTIVE, got {described}"
    );
}

/// Every way this service drops ONE subscription while the rule it hung off stays in the
/// store. These are the paths the idempotency rule below has to hold over.
#[derive(Clone, Copy, Debug)]
enum SubscriptionRemoval {
    /// `Unsubscribe`, which detaches the address the request names.
    Unsubscribe,
    /// `DeleteTarget` with `ForceUnsubscribeAll`, which detaches it from every rule of
    /// the region that carries it.
    ForcedDeleteTarget,
    /// `UpdateNotificationRule` with a `Targets` list the address is not in, which
    /// replaces the rule's whole target list.
    TargetsReplacedByUpdate,
}

/// An address of the form its target type uses. The types are `Target$TargetType`'s own
/// documented values ("Amazon Q Developer in chat applications topics are specified as
/// `SNS`", Slack clients as `AWSChatbotSlack`, Microsoft Teams clients as
/// `AWSChatbotMicrosoftTeams`).
fn subscription_address(target_type: &str, label: &str) -> String {
    match target_type {
        "SNS" => format!("arn:aws:sns:us-east-1:123456789012:{label}"),
        other => format!(
            "arn:aws:chatbot::123456789012:chat-configuration/{}/{label}",
            other.to_ascii_lowercase()
        ),
    }
}

/// Drive one of the removal paths, which must all succeed.
async fn drop_subscription(
    emulator: &Emulator,
    case: &str,
    removal: SubscriptionRemoval,
    rule_arn: &str,
    address: &str,
    kept_targets: &[Value],
) {
    let (path, body) = match removal {
        SubscriptionRemoval::Unsubscribe => (
            "/unsubscribe",
            json!({ "Arn": rule_arn, "TargetAddress": address }),
        ),
        SubscriptionRemoval::ForcedDeleteTarget => (
            "/deleteTarget",
            json!({ "TargetAddress": address, "ForceUnsubscribeAll": true }),
        ),
        SubscriptionRemoval::TargetsReplacedByUpdate => (
            "/updateNotificationRule",
            json!({ "Arn": rule_arn, "Targets": kept_targets }),
        ),
    };
    emulator.ok(case, path, &body).await;
}

/// The addresses one rule reports, sorted so a case asserts the SET it carries rather
/// than the order a re-subscribe appended in.
async fn sorted_rule_addresses(emulator: &Emulator, case: &str, rule_arn: &str) -> Vec<String> {
    let described = emulator
        .ok(
            case,
            "/describeNotificationRule",
            &json!({ "Arn": rule_arn }),
        )
        .await;
    let mut addresses = target_addresses_of(&described);
    addresses.sort();
    addresses
}

/// The addresses the region's target registry reports, sorted for the same reason.
async fn sorted_registry_addresses(emulator: &Emulator, case: &str) -> Vec<String> {
    let listed = emulator.ok(case, "/listTargets", &json!({})).await;
    let mut addresses = target_addresses_of(&listed);
    addresses.sort();
    addresses
}

/// The table every idempotency-after-removal assertion runs over: one row per removal
/// path, each with a different target type, so neither the path that drops the
/// subscription nor the kind of address it holds changes the outcome.
const SUBSCRIPTION_REMOVALS: [(&str, SubscriptionRemoval, &str); 3] = [
    (
        "Unsubscribe, an SNS topic",
        SubscriptionRemoval::Unsubscribe,
        "SNS",
    ),
    (
        "a forced DeleteTarget, a Slack client",
        SubscriptionRemoval::ForcedDeleteTarget,
        "AWSChatbotSlack",
    ),
    (
        "a Targets replacement by UpdateNotificationRule, a Microsoft Teams client",
        SubscriptionRemoval::TargetsReplacedByUpdate,
        "AWSChatbotMicrosoftTeams",
    ),
];

/// RULE: an idempotency record may answer a replay only while the write it reports is
/// still in the store, so dropping a subscription forgets the `Subscribe` tokens that
/// wrote it — the replayed token subscribes the address again instead of reporting an
/// association the rule no longer carries — while a record whose write is the RULE keeps
/// answering for as long as the rule stands.
#[tokio::test]
async fn a_dropped_subscription_forgets_the_subscribe_token_that_wrote_it() {
    for (case, removal, target_type) in SUBSCRIPTION_REMOVALS {
        let emulator = Emulator::new();
        let kept = subscription_address("SNS", "kept");
        let dropped = subscription_address(target_type, "dropped");
        let kept_targets = vec![json!({ "TargetType": "SNS", "TargetAddress": kept })];

        let create = json!({
            "Name": "token-after-a-removal",
            "Resource": "arn:aws:codecommit:us-east-1:123456789012:MyRepo",
            "DetailType": "BASIC",
            "EventTypeIds": ["codecommit-repository-pull-request-created"],
            "Targets": kept_targets,
            "ClientRequestToken": "create-token",
        });
        let created = emulator.ok(case, "/createNotificationRule", &create).await;
        let arn = string(&created, "Arn");

        let subscribe = json!({
            "Arn": arn,
            "Target": { "TargetType": target_type, "TargetAddress": dropped },
            "ClientRequestToken": "subscribe-token",
        });
        let subscribed = emulator.ok(case, "/subscribe", &subscribe).await;
        assert_eq!(
            string(&subscribed, "Arn"),
            arn,
            "case {case:?}: subscribe answers for the rule it attached the target to, \
             got {subscribed}"
        );
        let mut both = vec![kept.clone(), dropped.clone()];
        both.sort();
        let attached = sorted_rule_addresses(&emulator, case, &arn).await;
        assert_eq!(
            attached, both,
            "case {case:?}: expected {both:?} attached, got {attached:?}"
        );

        drop_subscription(&emulator, case, removal, &arn, &dropped, &kept_targets).await;
        let remaining = sorted_rule_addresses(&emulator, case, &arn).await;
        assert_eq!(
            remaining,
            vec![kept.clone()],
            "case {case:?}: the removal must detach the address, got {remaining:?}"
        );

        // The token's write is gone, so the token has no memory left: the replay performs
        // the write again rather than reporting it.
        let replayed = emulator.ok(case, "/subscribe", &subscribe).await;
        assert_eq!(
            string(&replayed, "Arn"),
            arn,
            "case {case:?}: the replayed subscribe answers for the same rule, got {replayed}"
        );
        let reattached = sorted_rule_addresses(&emulator, case, &arn).await;
        assert_eq!(
            reattached, both,
            "case {case:?}: a replayed subscribe token must attach the address again, \
             expected {both:?}, got {reattached:?}"
        );
        let registered = sorted_registry_addresses(&emulator, case).await;
        assert_eq!(
            registered, both,
            "case {case:?}: the re-attached address must be back in the registry, \
             expected {both:?}, got {registered:?}"
        );

        // And the rule's OWN record is untouched by a subscription removal: it still
        // reports the rule it created, and creates no second one.
        let create_replay = emulator.ok(case, "/createNotificationRule", &create).await;
        assert_eq!(
            string(&create_replay, "Arn"),
            arn,
            "case {case:?}: the create token must still report the rule it created, \
             got {create_replay}"
        );
        let listed = emulator
            .ok(case, "/listNotificationRules", &json!({}))
            .await;
        let rules = listed
            .get("NotificationRules")
            .and_then(Value::as_array)
            .map(Vec::len)
            .unwrap_or_default();
        assert_eq!(
            rules, 1,
            "case {case:?}: the replayed create must not add a second rule, got {listed}"
        );
    }
}

/// RULE, from the other side: the record is remembered exactly while its subscription is
/// in the store. So the same token carrying DIFFERENT parameters is refused while the
/// subscription stands, and once it is dropped the token is free to write a new one.
#[tokio::test]
async fn a_subscribe_token_is_remembered_exactly_while_its_subscription_stands() {
    for (case, removal, target_type) in SUBSCRIPTION_REMOVALS {
        let emulator = Emulator::new();
        let first = subscription_address(target_type, "first");
        let second = subscription_address(target_type, "second");

        let created = emulator
            .ok(
                case,
                "/createNotificationRule",
                &json!({
                    "Name": "token-reused-with-other-parameters",
                    "Resource": "arn:aws:codecommit:us-east-1:123456789012:MyRepo",
                    "DetailType": "BASIC",
                    "EventTypeIds": ["codecommit-repository-pull-request-created"],
                    "Targets": [],
                }),
            )
            .await;
        let arn = string(&created, "Arn");
        let token = "subscribe-token";
        let subscribe_to = |address: &String| {
            json!({
                "Arn": arn,
                "Target": { "TargetType": target_type, "TargetAddress": address },
                "ClientRequestToken": token,
            })
        };

        emulator.ok(case, "/subscribe", &subscribe_to(&first)).await;

        // Remembered: the token cannot be reused for another address.
        let (status, refused) = emulator.post("/subscribe", &subscribe_to(&second)).await;
        assert_eq!(
            status, 400,
            "case {case:?}: a remembered token carrying other parameters must be \
             refused, got {status} with {refused}"
        );
        assert_eq!(
            error_code(&refused),
            "ValidationException",
            "case {case:?}: got {refused}"
        );
        let attached = sorted_rule_addresses(&emulator, case, &arn).await;
        assert_eq!(
            attached,
            vec![first.clone()],
            "case {case:?}: the refused reuse must attach nothing, got {attached:?}"
        );

        drop_subscription(&emulator, case, removal, &arn, &first, &[]).await;

        // Forgotten: the same reuse is now a subscription of its own.
        let accepted = emulator.ok(case, "/subscribe", &subscribe_to(&second)).await;
        assert_eq!(
            string(&accepted, "Arn"),
            arn,
            "case {case:?}: the reused token answers for the rule it subscribed, \
             got {accepted}"
        );
        let attached = sorted_rule_addresses(&emulator, case, &arn).await;
        assert_eq!(
            attached,
            vec![second.clone()],
            "case {case:?}: expected only the newly subscribed address, got {attached:?}"
        );
    }
}

/// Every way this service moves a subscription from one `TargetType` to another while the
/// address itself stays on the rule. A rule holds ONE subscription per address, so each of
/// these drops the (address, type) pair the rule held before.
#[derive(Clone, Copy, Debug)]
enum SubscriptionRetype {
    /// A second `Subscribe` for the same address stating another type, which re-states the
    /// rule's one subscription to that address.
    Resubscribe,
    /// `UpdateNotificationRule` with a `Targets` list that KEEPS the address and states
    /// another type for it.
    TargetsRetypedByUpdate,
}

/// The table the re-typing suites run over: one row per path that moves a subscription,
/// each moving between a different pair of `Target$TargetType`'s documented values
/// ("Amazon Q Developer in chat applications topics are specified as `SNS`", Slack clients
/// as `AWSChatbotSlack`, Microsoft Teams clients as `AWSChatbotMicrosoftTeams`), so
/// neither the path nor the types it moves between changes the outcome.
const SUBSCRIPTION_RETYPES: [(&str, SubscriptionRetype, &str, &str); 4] = [
    (
        "a second Subscribe, an SNS topic re-typed to a Slack client",
        SubscriptionRetype::Resubscribe,
        "SNS",
        "AWSChatbotSlack",
    ),
    (
        "a second Subscribe, a Microsoft Teams client re-typed to an SNS topic",
        SubscriptionRetype::Resubscribe,
        "AWSChatbotMicrosoftTeams",
        "SNS",
    ),
    (
        "a Targets retype by UpdateNotificationRule, a Slack client re-typed to a Microsoft Teams client",
        SubscriptionRetype::TargetsRetypedByUpdate,
        "AWSChatbotSlack",
        "AWSChatbotMicrosoftTeams",
    ),
    (
        "a Targets retype by UpdateNotificationRule, an SNS topic re-typed to a Slack client",
        SubscriptionRetype::TargetsRetypedByUpdate,
        "SNS",
        "AWSChatbotSlack",
    ),
];

/// Drive one of the re-typing paths, which must all succeed: `address` stays on
/// `rule_arn`, now subscribed with `target_type`, beside `kept_targets`.
async fn retype_subscription(
    emulator: &Emulator,
    case: &str,
    retype: SubscriptionRetype,
    rule_arn: &str,
    address: &str,
    target_type: &str,
    kept_targets: &[Value],
) {
    let retyped = json!({ "TargetType": target_type, "TargetAddress": address });
    let (path, body) = match retype {
        SubscriptionRetype::Resubscribe => {
            ("/subscribe", json!({ "Arn": rule_arn, "Target": retyped }))
        }
        SubscriptionRetype::TargetsRetypedByUpdate => {
            let mut targets = kept_targets.to_vec();
            targets.push(retyped);
            (
                "/updateNotificationRule",
                json!({ "Arn": rule_arn, "Targets": targets }),
            )
        }
    };
    emulator.ok(case, path, &body).await;
}

/// The (address, `TargetType`) pairs a `Targets` list reports, sorted so a case asserts
/// the SET of subscriptions rather than the order they arrived in.
fn sorted_target_pairs(body: &Value) -> Vec<(String, String)> {
    let mut pairs: Vec<(String, String)> = body
        .get("Targets")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .map(|summary| {
                    (
                        string(summary, "TargetAddress"),
                        string(summary, "TargetType"),
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    pairs.sort();
    pairs
}

/// The subscriptions one rule reports.
async fn rule_subscriptions(
    emulator: &Emulator,
    case: &str,
    rule_arn: &str,
) -> Vec<(String, String)> {
    let described = emulator
        .ok(
            case,
            "/describeNotificationRule",
            &json!({ "Arn": rule_arn }),
        )
        .await;
    sorted_target_pairs(&described)
}

/// The subscriptions the region's target registry reports.
async fn registry_subscriptions(emulator: &Emulator, case: &str) -> Vec<(String, String)> {
    let listed = emulator.ok(case, "/listTargets", &json!({})).await;
    sorted_target_pairs(&listed)
}

/// RULE: an idempotency record may answer a replay only while the write it reports is
/// still in the store, and what a `Subscribe` writes is the (address, `TargetType`) pair —
/// so re-typing the address on that rule drops the recorded subscription and forgets the
/// token, whose replay subscribes the address with its own type again rather than
/// reporting an association the rule no longer carries.
///
/// The rows differ in the path that re-types the address and in the types it moves
/// between.
#[tokio::test]
async fn a_retyped_subscription_forgets_the_subscribe_token_that_wrote_it() {
    for (case, retype, first_type, second_type) in SUBSCRIPTION_RETYPES {
        let emulator = Emulator::new();
        let kept = subscription_address("SNS", "kept");
        let address = subscription_address(first_type, "retyped");
        let kept_targets = vec![json!({ "TargetType": "SNS", "TargetAddress": kept })];

        let created = emulator
            .ok(
                case,
                "/createNotificationRule",
                &json!({
                    "Name": "token-after-a-retype",
                    "Resource": "arn:aws:codecommit:us-east-1:123456789012:MyRepo",
                    "DetailType": "BASIC",
                    "EventTypeIds": ["codecommit-repository-pull-request-created"],
                    "Targets": kept_targets,
                }),
            )
            .await;
        let arn = string(&created, "Arn");

        let subscribe = json!({
            "Arn": arn,
            "Target": { "TargetType": first_type, "TargetAddress": address },
            "ClientRequestToken": "subscribe-token",
        });
        emulator.ok(case, "/subscribe", &subscribe).await;
        let mut as_written = vec![
            (kept.clone(), "SNS".to_string()),
            (address.clone(), first_type.to_string()),
        ];
        as_written.sort();
        let attached = rule_subscriptions(&emulator, case, &arn).await;
        assert_eq!(
            attached, as_written,
            "case {case:?}: expected {as_written:?} subscribed, got {attached:?}"
        );

        retype_subscription(
            &emulator,
            case,
            retype,
            &arn,
            &address,
            second_type,
            &kept_targets,
        )
        .await;
        let mut as_retyped = vec![
            (kept.clone(), "SNS".to_string()),
            (address.clone(), second_type.to_string()),
        ];
        as_retyped.sort();
        let retyped = rule_subscriptions(&emulator, case, &arn).await;
        assert_eq!(
            retyped, as_retyped,
            "case {case:?}: the re-type must move the subscription, expected \
             {as_retyped:?}, got {retyped:?}"
        );
        let registered = registry_subscriptions(&emulator, case).await;
        assert_eq!(
            registered, as_retyped,
            "case {case:?}: the registry must report the new type, expected \
             {as_retyped:?}, got {registered:?}"
        );

        // The subscription the token wrote is gone, so the token has no memory left: the
        // replay performs its write again, exactly as the same request without a token
        // would.
        let replayed = emulator.ok(case, "/subscribe", &subscribe).await;
        assert_eq!(
            string(&replayed, "Arn"),
            arn,
            "case {case:?}: the replayed subscribe answers for the same rule, got {replayed}"
        );
        let after_replay = rule_subscriptions(&emulator, case, &arn).await;
        assert_eq!(
            after_replay, as_written,
            "case {case:?}: a replayed subscribe token must write its subscription again, \
             expected {as_written:?}, got {after_replay:?}"
        );
        let registered = registry_subscriptions(&emulator, case).await;
        assert_eq!(
            registered, as_written,
            "case {case:?}: the registry must report the re-applied type, expected \
             {as_written:?}, got {registered:?}"
        );
    }
}

/// RULE, from the other side: a re-type drops exactly ONE subscription, so it forgets
/// exactly the token that wrote that (address, `TargetType`) pair — a token whose own
/// subscription still stands keeps its memory and still refuses to be reused with other
/// parameters.
///
/// The rows differ in the path that re-types the address and in the types it moves
/// between.
#[tokio::test]
async fn a_retype_forgets_only_the_token_whose_subscription_it_dropped() {
    for (case, retype, first_type, second_type) in SUBSCRIPTION_RETYPES {
        let emulator = Emulator::new();
        let retyped_address = subscription_address(first_type, "retyped");
        let untouched = subscription_address("SNS", "untouched");
        let fresh = subscription_address(first_type, "fresh");

        let created = emulator
            .ok(
                case,
                "/createNotificationRule",
                &json!({
                    "Name": "two-tokens-and-one-retype",
                    "Resource": "arn:aws:codecommit:us-east-1:123456789012:MyRepo",
                    "DetailType": "BASIC",
                    "EventTypeIds": ["codecommit-repository-pull-request-created"],
                    "Targets": [],
                }),
            )
            .await;
        let arn = string(&created, "Arn");

        for (token, target_type, address) in [
            ("retyped-token", first_type, &retyped_address),
            ("untouched-token", "SNS", &untouched),
        ] {
            emulator
                .ok(
                    case,
                    "/subscribe",
                    &json!({
                        "Arn": arn,
                        "Target": { "TargetType": target_type, "TargetAddress": address },
                        "ClientRequestToken": token,
                    }),
                )
                .await;
        }

        let kept_targets = vec![json!({ "TargetType": "SNS", "TargetAddress": untouched })];
        retype_subscription(
            &emulator,
            case,
            retype,
            &arn,
            &retyped_address,
            second_type,
            &kept_targets,
        )
        .await;

        // The untouched subscription still stands, so its token is still remembered and
        // refuses to buy a second write.
        let (status, refused) = emulator
            .post(
                "/subscribe",
                &json!({
                    "Arn": arn,
                    "Target": { "TargetType": first_type, "TargetAddress": fresh },
                    "ClientRequestToken": "untouched-token",
                }),
            )
            .await;
        assert_eq!(
            status, 400,
            "case {case:?}: a token whose subscription still stands must refuse other \
             parameters, got {status} with {refused}"
        );
        assert_eq!(
            error_code(&refused),
            "ValidationException",
            "case {case:?}: got {refused}"
        );

        // The re-typed subscription is gone, so ITS token is free to write a new one.
        let accepted = emulator
            .ok(
                case,
                "/subscribe",
                &json!({
                    "Arn": arn,
                    "Target": { "TargetType": first_type, "TargetAddress": fresh },
                    "ClientRequestToken": "retyped-token",
                }),
            )
            .await;
        assert_eq!(
            string(&accepted, "Arn"),
            arn,
            "case {case:?}: the forgotten token answers for the rule it subscribed, \
             got {accepted}"
        );
        let mut expected = vec![
            (untouched.clone(), "SNS".to_string()),
            (retyped_address.clone(), second_type.to_string()),
            (fresh.clone(), first_type.to_string()),
        ];
        expected.sort();
        let attached = rule_subscriptions(&emulator, case, &arn).await;
        assert_eq!(
            attached, expected,
            "case {case:?}: expected {expected:?} subscribed, got {attached:?}"
        );
    }
}

/// The three values `Target$TargetType` documents ("Amazon Q Developer in chat
/// applications topics are specified as `SNS`", Slack clients as `AWSChatbotSlack`,
/// Microsoft Teams clients as `AWSChatbotMicrosoftTeams`), so the suite below re-types
/// over every ORDERED pair of them rather than the few the table above names.
const RETYPE_TYPE_VALUES: [&str; 3] = ["SNS", "AWSChatbotSlack", "AWSChatbotMicrosoftTeams"];

/// RULE, bounded from both sides: a re-type forgets exactly the records whose own
/// (address, `TargetType`) subscription it dropped — no more and no fewer. So re-stating
/// the type a rule already holds drops nothing and forgets nothing, and another RULE's
/// record for the same address keeps both its subscription and its memory, while the
/// re-typed rule's own token is free to write again.
///
/// The cases span every ordered pair of the documented types, over both paths that
/// re-type a held address.
#[tokio::test]
async fn a_retype_forgets_no_record_beyond_the_subscription_it_dropped() {
    for retype in [
        SubscriptionRetype::Resubscribe,
        SubscriptionRetype::TargetsRetypedByUpdate,
    ] {
        for from_type in RETYPE_TYPE_VALUES {
            for to_type in RETYPE_TYPE_VALUES {
                if from_type == to_type {
                    continue;
                }
                let case = format!("{retype:?}, {from_type} re-typed to {to_type}");
                let emulator = Emulator::new();
                let shared = subscription_address(from_type, "shared");
                let moved_on = subscription_address(from_type, "moved-on");

                let mut arns = Vec::new();
                for (index, token) in ["mover-token", "holder-token"].iter().enumerate() {
                    let created = emulator
                        .ok(
                            &case,
                            "/createNotificationRule",
                            &json!({
                                "Name": format!("retype-neighbour-{index}"),
                                "Resource": "arn:aws:codecommit:us-east-1:123456789012:MyRepo",
                                "DetailType": "BASIC",
                                "EventTypeIds": ["codecommit-repository-pull-request-created"],
                                "Targets": [],
                            }),
                        )
                        .await;
                    let arn = string(&created, "Arn");
                    emulator
                        .ok(
                            &case,
                            "/subscribe",
                            &json!({
                                "Arn": arn,
                                "Target": { "TargetType": from_type, "TargetAddress": shared },
                                "ClientRequestToken": token,
                            }),
                        )
                        .await;
                    arns.push(arn);
                }
                let (mover, holder) = (arns[0].clone(), arns[1].clone());

                // Re-stating the type the rule already holds drops no subscription, so
                // the record that bought it is still remembered and still refuses other
                // parameters.
                retype_subscription(&emulator, &case, retype, &mover, &shared, from_type, &[])
                    .await;
                let (status, refused) = emulator
                    .post(
                        "/subscribe",
                        &json!({
                            "Arn": mover,
                            "Target": { "TargetType": from_type, "TargetAddress": moved_on },
                            "ClientRequestToken": "mover-token",
                        }),
                    )
                    .await;
                assert_eq!(
                    status, 400,
                    "case {case:?}: re-stating the type a rule already holds must forget \
                     nothing, got {status} with {refused}"
                );
                assert_eq!(
                    error_code(&refused),
                    "ValidationException",
                    "case {case:?}: got {refused}"
                );

                // The re-type that does move the subscription drops the mover's own and
                // nothing else: the other rule still holds the address with the type it
                // subscribed it with.
                retype_subscription(&emulator, &case, retype, &mover, &shared, to_type, &[]).await;
                let held = rule_subscriptions(&emulator, &case, &holder).await;
                assert_eq!(
                    held,
                    vec![(shared.clone(), from_type.to_string())],
                    "case {case:?}: the other rule's subscription must be untouched, \
                     got {held:?}"
                );

                // And that rule's token still reports a write that is still in the store,
                // so it too refuses other parameters.
                let (status, refused) = emulator
                    .post(
                        "/subscribe",
                        &json!({
                            "Arn": holder,
                            "Target": { "TargetType": from_type, "TargetAddress": moved_on },
                            "ClientRequestToken": "holder-token",
                        }),
                    )
                    .await;
                assert_eq!(
                    status, 400,
                    "case {case:?}: another rule's token must keep its memory, got \
                     {status} with {refused}"
                );
                assert_eq!(
                    error_code(&refused),
                    "ValidationException",
                    "case {case:?}: got {refused}"
                );

                // The mover's own token, whose subscription the re-type dropped, writes
                // again.
                let accepted = emulator
                    .ok(
                        &case,
                        "/subscribe",
                        &json!({
                            "Arn": mover,
                            "Target": { "TargetType": from_type, "TargetAddress": moved_on },
                            "ClientRequestToken": "mover-token",
                        }),
                    )
                    .await;
                assert_eq!(
                    string(&accepted, "Arn"),
                    mover,
                    "case {case:?}: the forgotten token answers for the rule it \
                     subscribed, got {accepted}"
                );
                let mut expected = vec![
                    (shared.clone(), to_type.to_string()),
                    (moved_on.clone(), from_type.to_string()),
                ];
                expected.sort();
                let attached = rule_subscriptions(&emulator, &case, &mover).await;
                assert_eq!(
                    attached, expected,
                    "case {case:?}: expected {expected:?} on the re-typed rule, got \
                     {attached:?}"
                );
                let mut in_registry = vec![
                    (shared.clone(), from_type.to_string()),
                    (shared.clone(), to_type.to_string()),
                    (moved_on.clone(), from_type.to_string()),
                ];
                in_registry.sort();
                let listed = registry_subscriptions(&emulator, &case).await;
                assert_eq!(
                    listed, in_registry,
                    "case {case:?}: the registry must report every rule's own \
                     subscription, expected {in_registry:?}, got {listed:?}"
                );
            }
        }
    }
}

/// A bad enum value is refused rather than stored.
#[tokio::test]
async fn an_unmodelled_enum_value_is_refused() {
    let emulator = Emulator::new();

    for (index, (member, value)) in [
        ("DetailType", "SUMMARY"),
        ("DetailType", "full"),
        ("Status", "PAUSED"),
        ("Status", "enabled"),
    ]
    .iter()
    .enumerate()
    {
        let mut body = json!({
            "Name": format!("enum-case-{index}"),
            "Resource": "arn:aws:codecommit:us-east-1:123456789012:MyRepo",
            "DetailType": "BASIC",
            "EventTypeIds": ["codecommit-repository-pull-request-created"],
            "Targets": [],
        });
        body[*member] = json!(value);
        let (status, parsed) = emulator.post("/createNotificationRule", &body).await;
        assert_eq!(
            status, 400,
            "case {member:?}={value:?}: expected 400, got {status} with {parsed}"
        );
    }
}

// ---------------------------------------------------------------------------------------
// WHERE A RULE NAME IS UNIQUE
//
// A notification rule name identifies the rule within the ACCOUNT — not within one of its
// regions — so a name any rule of the account holds is taken at every regional endpoint of
// that account, and is free again, everywhere, as soon as its holder is deleted or renamed
// away. (`smithy_query(query="doc",shape="CreateNotificationRuleRequest",member="Name")`:
// "Notification rule names must be unique in your Amazon Web Services account", which
// `ResourceAlreadyExistsException`'s own doc repeats.) The suites below assert that over a
// TABLE whose rows differ along what the rule generalises over: the region the holder was
// created in, the region the second request is signed for, the FORM of the name, and
// whether the second request creates or renames. The regional SCOPE of the resource
// ITSELF — which endpoint serves and lists a rule — is `rules_are_scoped_to_the_region_they_were_created_in`
// above.
// ---------------------------------------------------------------------------------------

/// The regions these suites drive. Any region is as good as any other here: what the rows
/// vary is only whether a request reaches the endpoint that created the rule.
const NAME_REGIONS: [&str; 4] = ["us-east-1", "eu-west-1", "ap-southeast-2", "us-west-2"];

/// The name forms the rows span: `NotificationRuleName` is len 1..64 over
/// `^[A-Za-z0-9\-_ ]+$`
/// (`smithy_query(query="operation",operation="CreateNotificationRule")`), so the table
/// carries a plain name, one with a space, one with both allowed punctuation marks, the
/// shortest name there is, and one at the modelled maximum length.
fn name_forms() -> Vec<String> {
    vec![
        "plain".to_string(),
        "A Spaced Name".to_string(),
        "mixed-name_2".to_string(),
        "x".to_string(),
        "n".repeat(64),
    ]
}

/// The text this service states for a rule-name conflict, as `error_message_rules` pins
/// it: one fixed sentence pair for the class, interpolating nothing.
const NAME_TAKEN_TEXT: &str = "The notification rule was not created because another \
                              notification rule already exists with the same name. \
                              Notification rule names must be unique within an AWS \
                              account. This helps prevent exceeding the maximum allowed \
                              number of notification rules.";

/// A well-formed `CreateNotificationRule` body for `name`.
fn named_rule_body(name: &str) -> Value {
    json!({
        "Name": name,
        "Resource": "arn:aws:codecommit:us-east-1:123456789012:MyRepo",
        "DetailType": "BASIC",
        "EventTypeIds": ["codecommit-repository-pull-request-created"],
        "Targets": [],
    })
}

/// The ARNs `ListNotificationRules` reports in `region`.
async fn arns_listed_in(emulator: &Emulator, case: &str, region: &str) -> Vec<String> {
    let (status, listed) = emulator
        .post_in(region, "/listNotificationRules", &json!({}))
        .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from /listNotificationRules, got {status} with {listed}"
    );
    listed
        .get("NotificationRules")
        .and_then(Value::as_array)
        .map(|rules| rules.iter().map(|rule| string(rule, "Arn")).collect())
        .unwrap_or_default()
}

/// The `Name` the rule at `arn` reports through `region`'s endpoint.
async fn name_described_in(emulator: &Emulator, case: &str, region: &str, arn: &str) -> String {
    let (status, described) = emulator
        .post_in(region, "/describeNotificationRule", &json!({ "Arn": arn }))
        .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from /describeNotificationRule, got {status} with {described}"
    );
    string(&described, "Name")
}

/// RULE: a name one rule of the account holds is taken at every regional endpoint of that
/// account, so a second create asking for it is HTTP 409 `ResourceAlreadyExistsException`
/// with the class's text, and the refused request stores nothing.
///
/// The rows differ in the form of the name, the region the holder was created in and the
/// region the second create is signed for (the holder's own, and the three others).
#[tokio::test]
async fn a_taken_rule_name_is_refused_at_every_regional_endpoint() {
    for (index, name) in name_forms().iter().enumerate() {
        let home = NAME_REGIONS[index % NAME_REGIONS.len()];
        let emulator = Emulator::new();
        let case = format!("{name:?} held in {home}");
        let (status, created) = emulator
            .post_in(home, "/createNotificationRule", &named_rule_body(name))
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the first create must succeed, got {status} with {created}"
        );
        let holder_arn = string(&created, "Arn");

        for signing_region in NAME_REGIONS {
            let case = format!("{case}, create signed for {signing_region}");
            let (status, body) = emulator
                .post_in(
                    signing_region,
                    "/createNotificationRule",
                    &named_rule_body(name),
                )
                .await;
            assert_eq!(
                status, 409,
                "case {case:?}: a name the account holds is a 409, got {status} with {body}"
            );
            assert_eq!(
                error_code(&body),
                "ResourceAlreadyExistsException",
                "case {case:?}: got {body}"
            );
            let stated = message(&body);
            assert_eq!(
                stated, NAME_TAKEN_TEXT,
                "case {case:?}: expected the service's fixed text, got {stated:?}"
            );

            // The refusal stored nothing: the endpoint it was signed for still holds only
            // what it held before — the holder in its own region, no rule anywhere else.
            let served = arns_listed_in(&emulator, &case, signing_region).await;
            let expected: Vec<String> = if signing_region == home {
                vec![holder_arn.clone()]
            } else {
                Vec::new()
            };
            assert_eq!(
                served, expected,
                "case {case:?}: a refused create must store nothing, got {served:?}"
            );
        }
    }
}

/// RULE: the conflict is about the name being EQUAL, so a name no rule holds is accepted
/// at every endpoint however close it is to a taken one.
#[tokio::test]
async fn a_rule_name_no_rule_holds_is_accepted_at_every_regional_endpoint() {
    let emulator = Emulator::new();
    let (status, created) = emulator
        .post_in(
            NAME_REGIONS[0],
            "/createNotificationRule",
            &named_rule_body("taken"),
        )
        .await;
    assert_eq!(
        status, 200,
        "case \"the holder\": the first create must succeed, got {status} with {created}"
    );

    // Each row is a name that is NOT the held one: one longer, one shorter, one that
    // merely contains it, one differing in a single character.
    for (index, name) in ["taken2", "take", "not-taken", "taker"].iter().enumerate() {
        let region = NAME_REGIONS[(index + 1) % NAME_REGIONS.len()];
        let case = format!("{name:?} in {region}");
        let (status, body) = emulator
            .post_in(region, "/createNotificationRule", &named_rule_body(name))
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: a free name must be accepted, got {status} with {body}"
        );
        let arn = string(&body, "Arn");
        let stored = name_described_in(&emulator, &case, region, &arn).await;
        assert_eq!(
            stored, *name,
            "case {case:?}: the stored rule must hold the name it was created with, got {stored:?}"
        );
    }
}

/// RULE: the same account-wide index governs a RENAME, so `UpdateNotificationRule` cannot
/// move a rule onto a name another rule of the account holds, whichever region either of
/// them lives in, and the refused rename leaves the rule's name alone.
///
/// `UpdateNotificationRule` models no `ResourceAlreadyExistsException`
/// (`smithy_query(query="operation",operation="UpdateNotificationRule")` lists
/// `ConfigurationException`, `ResourceNotFoundException` and `ValidationException`), so
/// only the SHAPE differs from the create path: HTTP 400 `ValidationException` carrying
/// the same text.
///
/// The rows differ in the region of the rule that HOLDS the name, the region of the rule
/// being renamed, and the form of the name.
#[tokio::test]
async fn a_rename_onto_a_rule_name_the_account_holds_is_refused() {
    let names = name_forms();
    for (holder_index, holder_region) in NAME_REGIONS.iter().enumerate() {
        for (mover_index, mover_region) in NAME_REGIONS.iter().enumerate() {
            let name = &names[(holder_index + mover_index) % names.len()];
            let emulator = Emulator::new();
            let case = format!("{name:?} held in {holder_region}, mover in {mover_region}");

            let (status, holder) = emulator
                .post_in(
                    holder_region,
                    "/createNotificationRule",
                    &named_rule_body(name),
                )
                .await;
            assert_eq!(
                status, 200,
                "case {case:?}: seeding the holder must succeed, got {status} with {holder}"
            );
            let (status, mover) = emulator
                .post_in(
                    mover_region,
                    "/createNotificationRule",
                    &named_rule_body("the-mover"),
                )
                .await;
            assert_eq!(
                status, 200,
                "case {case:?}: seeding the mover must succeed, got {status} with {mover}"
            );
            let mover_arn = string(&mover, "Arn");

            let (status, body) = emulator
                .post_in(
                    mover_region,
                    "/updateNotificationRule",
                    &json!({ "Arn": mover_arn, "Name": name }),
                )
                .await;
            assert_eq!(
                status, 400,
                "case {case:?}: a rename onto a held name is a 400, got {status} with {body}"
            );
            assert_eq!(
                error_code(&body),
                "ValidationException",
                "case {case:?}: got {body}"
            );
            let stated = message(&body);
            assert_eq!(
                stated, NAME_TAKEN_TEXT,
                "case {case:?}: expected the service's fixed text, got {stated:?}"
            );

            let kept = name_described_in(&emulator, &case, mover_region, &mover_arn).await;
            assert_eq!(
                kept, "the-mover",
                "case {case:?}: a refused rename must leave the rule's name alone, got {kept:?}"
            );
        }
    }
}

/// RULE: a rename onto the name the rule ITSELF holds is no conflict — no OTHER rule holds
/// it — whichever region the rule lives in.
#[tokio::test]
async fn a_rename_onto_the_rules_own_name_is_accepted_in_every_region() {
    for region in NAME_REGIONS {
        let emulator = Emulator::new();
        let case = format!("self-rename in {region}");
        let (status, created) = emulator
            .post_in(region, "/createNotificationRule", &named_rule_body("itself"))
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the create must succeed, got {status} with {created}"
        );
        let arn = string(&created, "Arn");

        let (status, body) = emulator
            .post_in(
                region,
                "/updateNotificationRule",
                &json!({ "Arn": arn, "Name": "itself" }),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: renaming to its own name must succeed, got {status} with {body}"
        );
        let kept = name_described_in(&emulator, &case, region, &arn).await;
        assert_eq!(
            kept, "itself",
            "case {case:?}: the rule must keep its name, got {kept:?}"
        );
    }
}

/// RULE: the index holds a name only while a rule holds it, so deleting the holder — or
/// renaming it away — frees the name at EVERY endpoint of the account, and the rule that
/// then takes it holds it against every endpoint in turn.
///
/// The rows differ in how the name is released (a delete, a rename) and in the region that
/// then takes it (the holder's own, and the three others).
#[tokio::test]
async fn a_released_rule_name_is_free_at_every_regional_endpoint() {
    for release_by_rename in [false, true] {
        for taker_region in NAME_REGIONS {
            let emulator = Emulator::new();
            let case = format!(
                "released by {}, retaken in {taker_region}",
                if release_by_rename { "rename" } else { "delete" }
            );
            let home = NAME_REGIONS[0];
            let (status, created) = emulator
                .post_in(
                    home,
                    "/createNotificationRule",
                    &named_rule_body("recycled"),
                )
                .await;
            assert_eq!(
                status, 200,
                "case {case:?}: the create must succeed, got {status} with {created}"
            );
            let holder_arn = string(&created, "Arn");

            if release_by_rename {
                let (status, renamed) = emulator
                    .post_in(
                        home,
                        "/updateNotificationRule",
                        &json!({ "Arn": holder_arn, "Name": "moved-away" }),
                    )
                    .await;
                assert_eq!(
                    status, 200,
                    "case {case:?}: the rename must succeed, got {status} with {renamed}"
                );
            } else {
                let (status, deleted) = emulator
                    .post_in(
                        home,
                        "/deleteNotificationRule",
                        &json!({ "Arn": holder_arn }),
                    )
                    .await;
                assert_eq!(
                    status, 200,
                    "case {case:?}: the delete must succeed, got {status} with {deleted}"
                );
            }

            let (status, retaken) = emulator
                .post_in(
                    taker_region,
                    "/createNotificationRule",
                    &named_rule_body("recycled"),
                )
                .await;
            assert_eq!(
                status, 200,
                "case {case:?}: a released name must be free, got {status} with {retaken}"
            );
            let new_arn = string(&retaken, "Arn");
            assert_ne!(
                new_arn, holder_arn,
                "case {case:?}: the retaken name must belong to a NEW rule"
            );
            let stored = name_described_in(&emulator, &case, taker_region, &new_arn).await;
            assert_eq!(
                stored, "recycled",
                "case {case:?}: the new rule must hold the released name, got {stored:?}"
            );

            // And it is held again now, against every endpoint in turn.
            for signing_region in NAME_REGIONS {
                let (status, body) = emulator
                    .post_in(
                        signing_region,
                        "/createNotificationRule",
                        &named_rule_body("recycled"),
                    )
                    .await;
                assert_eq!(
                    status, 409,
                    "case {case:?}, retried in {signing_region}: the retaken name is held \
                     again, got {status} with {body}"
                );
            }
        }
    }
}

// --- the name index as an invariant, over generated interleavings ----------------------
//
// Where a rule name is unique is an INVARIANT of the store, not a property of the rows
// written out above: at every instant at most ONE rule of the account holds a given name,
// whichever regional endpoint created it, and a name is free again — everywhere — as soon
// as its holder lets go of it. So it holds for ANY interleaving of creates, renames and
// deletes across any regions. One seeded PRNG draws such an interleaving (which endpoint
// signs, which name out of a small pool so collisions really happen, and whether to
// create, rename or delete), a model beside it holds the one name -> rule mapping the
// account may have, and every answer is checked against what that model predicts. Each
// assertion carries the seed it was drawn with, so a failing interleaving is replayed by
// seeding the generator with that value.

/// How many independent interleavings are drawn, and how many commands each one runs.
const NAME_INTERLEAVINGS: usize = 6;
const COMMANDS_PER_INTERLEAVING: usize = 24;

/// One rule the model believes the account holds: where it lives, and the name it holds.
#[derive(Clone, Debug)]
struct ModelledRule {
    arn: String,
    region: &'static str,
    name: String,
}

/// Everything the emulator reports must agree with the model: each region's endpoint names
/// exactly the rules the model put there, each of them reports the name the model holds for
/// it, and no two rules of the account report the same name.
async fn assert_account_agrees_with_model(
    emulator: &Emulator,
    case: &str,
    model: &[ModelledRule],
) {
    for region in NAME_REGIONS {
        let mut listed = arns_listed_in(emulator, case, region).await;
        listed.sort();
        let mut expected: Vec<String> = model
            .iter()
            .filter(|rule| rule.region == region)
            .map(|rule| rule.arn.clone())
            .collect();
        expected.sort();
        assert_eq!(
            listed, expected,
            "case {case:?}: {region} must serve exactly the rules created there, got {listed:?}"
        );
    }

    let mut names: BTreeMap<String, String> = BTreeMap::new();
    for rule in model {
        let reported = name_described_in(emulator, case, rule.region, &rule.arn).await;
        assert_eq!(
            reported, rule.name,
            "case {case:?}: the rule at {} must hold the name it was last given, got {reported:?}",
            rule.arn
        );
        let previous = names.insert(reported.clone(), rule.arn.clone());
        assert_eq!(
            previous, None,
            "case {case:?}: {reported:?} is held by two rules of the account, {:?} and {}",
            previous, rule.arn
        );
    }
}

/// RULE: a notification rule name is held by at most one rule of the ACCOUNT at any
/// instant — the index behind it is keyed by the name alone, not by the region a request
/// was signed for — so a create asking for a held name is refused at EVERY regional
/// endpoint, a rename onto one is refused the same way, and a name its holder gives up
/// (by a delete or a rename away) is free at every endpoint again.
///
/// Driven as the invariant it is: over interleavings of creates, renames and deletes drawn
/// by a seeded generator and checked against a model of the one mapping the account may
/// hold, rather than over a fixed sequence.
#[tokio::test]
async fn any_interleaving_leaves_each_rule_name_held_by_one_rule_of_the_account() {
    // Drawn per run and carried into every assertion below, so a failure names the
    // interleaving that produced it and the run is reproducible by pinning this value.
    let seed: u64 = rand::rng().random();
    let mut rng = StdRng::seed_from_u64(seed);
    // A small pool, so the drawn commands collide on names often; its rows are the name
    // FORMS `NotificationRuleName` allows, as `name_forms` states them.
    let pool = name_forms();

    for interleaving in 0..NAME_INTERLEAVINGS {
        let emulator = Emulator::new();
        let mut model: Vec<ModelledRule> = Vec::new();

        for command in 0..COMMANDS_PER_INTERLEAVING {
            let head = format!("seed {seed}, interleaving {interleaving}, command {command}");
            // Create half the time, rename three times in ten, delete the rest — and
            // always create while the account holds nothing to rename or delete.
            let draw = if model.is_empty() {
                0
            } else {
                rng.random_range(0..10u8)
            };
            if draw < 5 {
                let region = NAME_REGIONS[rng.random_range(0..NAME_REGIONS.len())];
                let name = pool[rng.random_range(0..pool.len())].clone();
                let case = format!("{head}: create {name:?} signed for {region}");
                let (status, body) = emulator
                    .post_in(region, "/createNotificationRule", &named_rule_body(&name))
                    .await;
                if let Some(holder) = model.iter().find(|rule| rule.name == name) {
                    assert_eq!(
                        status, 409,
                        "case {case:?}: {:?} already holds that name, so the create is a 409, \
                         got {status} with {body}",
                        holder.arn
                    );
                    assert_eq!(
                        error_code(&body),
                        "ResourceAlreadyExistsException",
                        "case {case:?}: got {body}"
                    );
                    let stated = message(&body);
                    assert_eq!(
                        stated, NAME_TAKEN_TEXT,
                        "case {case:?}: expected the service's fixed text, got {stated:?}"
                    );
                } else {
                    assert_eq!(
                        status, 200,
                        "case {case:?}: no rule holds that name, so the create must succeed, \
                         got {status} with {body}"
                    );
                    let arn = string(&body, "Arn");
                    assert!(
                        !arn.is_empty(),
                        "case {case:?}: a create must answer with an ARN, got {body}"
                    );
                    model.push(ModelledRule { arn, region, name });
                }
            } else if draw < 8 {
                let index = rng.random_range(0..model.len());
                let name = pool[rng.random_range(0..pool.len())].clone();
                let moved = model[index].clone();
                let case = format!(
                    "{head}: rename {} in {} to {name:?}",
                    moved.arn, moved.region
                );
                let holder = model
                    .iter()
                    .enumerate()
                    .find(|(other, rule)| *other != index && rule.name == name)
                    .map(|(_, rule)| rule.clone());
                let (status, body) = emulator
                    .post_in(
                        moved.region,
                        "/updateNotificationRule",
                        &json!({ "Arn": moved.arn, "Name": name }),
                    )
                    .await;
                match holder {
                    Some(holder) => {
                        assert_eq!(
                            status, 400,
                            "case {case:?}: {} in {} holds that name, so the rename is a 400, \
                             got {status} with {body}",
                            holder.arn, holder.region
                        );
                        assert_eq!(
                            error_code(&body),
                            "ValidationException",
                            "case {case:?}: got {body}"
                        );
                        let stated = message(&body);
                        assert_eq!(
                            stated, NAME_TAKEN_TEXT,
                            "case {case:?}: expected the service's fixed text, got {stated:?}"
                        );
                    }
                    None => {
                        assert_eq!(
                            status, 200,
                            "case {case:?}: no other rule holds that name, so the rename must \
                             succeed, got {status} with {body}"
                        );
                        model[index].name = name;
                    }
                }
            } else {
                let index = rng.random_range(0..model.len());
                let dropped = model.remove(index);
                let case = format!("{head}: delete {} in {}", dropped.arn, dropped.region);
                let (status, body) = emulator
                    .post_in(
                        dropped.region,
                        "/deleteNotificationRule",
                        &json!({ "Arn": dropped.arn }),
                    )
                    .await;
                assert_eq!(
                    status, 200,
                    "case {case:?}: deleting a rule through its own endpoint must succeed, \
                     got {status} with {body}"
                );
            }

            assert_account_agrees_with_model(&emulator, &head, &model).await;
        }

        // What the interleaving left: every name the account holds is refused at every
        // endpoint, with the class's own shape and text.
        let head = format!("seed {seed}, interleaving {interleaving}, settled");
        for rule in model.clone() {
            for signing_region in NAME_REGIONS {
                let case = format!("{head}: retake {:?} in {signing_region}", rule.name);
                let (status, body) = emulator
                    .post_in(
                        signing_region,
                        "/createNotificationRule",
                        &named_rule_body(&rule.name),
                    )
                    .await;
                assert_eq!(
                    status, 409,
                    "case {case:?}: a name the account holds is a 409 at every endpoint, \
                     got {status} with {body}"
                );
                assert_eq!(
                    error_code(&body),
                    "ResourceAlreadyExistsException",
                    "case {case:?}: got {body}"
                );
            }
        }

        // And every name it does NOT hold — released by a delete or a rename above, or
        // never taken — is free at a drawn endpoint, wherever the rules holding the other
        // names live.
        for name in &pool {
            if model.iter().any(|rule| rule.name == *name) {
                continue;
            }
            let region = NAME_REGIONS[rng.random_range(0..NAME_REGIONS.len())];
            let case = format!("{head}: take the free {name:?} in {region}");
            let (status, body) = emulator
                .post_in(region, "/createNotificationRule", &named_rule_body(name))
                .await;
            assert_eq!(
                status, 200,
                "case {case:?}: a name no rule holds must be free at every endpoint, \
                 got {status} with {body}"
            );
            model.push(ModelledRule {
                arn: string(&body, "Arn"),
                region,
                name: name.clone(),
            });
        }
        assert_account_agrees_with_model(&emulator, &head, &model).await;
    }
}

/// The (`CreatedTimestamp`, `LastModifiedTimestamp`) a describe reports for one rule.
async fn rule_timestamps(emulator: &Emulator, case: &str, rule_arn: &str) -> (f64, f64) {
    let described = emulator
        .ok(
            case,
            "/describeNotificationRule",
            &json!({ "Arn": rule_arn }),
        )
        .await;
    (
        number(&described, "CreatedTimestamp"),
        number(&described, "LastModifiedTimestamp"),
    )
}

/// A `CreateNotificationRule` body carrying exactly the given (type, address) targets.
fn targeted_create_body(name: &str, targets: &[(&str, &str)]) -> Value {
    json!({
        "Name": name,
        "Resource": "arn:aws:codecommit:us-east-1:123456789012:MyRepo",
        "DetailType": "BASIC",
        "EventTypeIds": ["codecommit-repository-comments-on-commits"],
        "Targets": targets
            .iter()
            .map(|(target_type, address)| json!({
                "TargetType": target_type,
                "TargetAddress": address,
            }))
            .collect::<Vec<_>>(),
    })
}

/// The addresses the subscribe table subscribes: two Amazon SNS topics and one chat
/// client, the forms `Target$TargetType`'s own values describe.
const SUB_BUMP_TOPIC: &str = "arn:aws:sns:us-east-1:123456789012:sub-bump-topic";
const SUB_BUMP_OTHER_TOPIC: &str = "arn:aws:sns:us-east-1:123456789012:sub-bump-other-topic";
const SUB_BUMP_CHAT: &str =
    "arn:aws:chatbot::123456789012:chat-configuration/slack-channel/sub-bump";

/// One row of the subscribe table: the case, the (type, address) targets the rule is
/// created with, the (type, address) target the call submits, whether that call leaves the
/// rule carrying different targets, and the (type, address) targets it holds afterwards.
type SubscribeBumpRow<'a> = (
    &'a str,
    &'a [(&'a str, &'a str)],
    (&'a str, &'a str),
    bool,
    &'a [(&'a str, &'a str)],
);

/// RULE: a call that leaves a notification rule holding something different MODIFIED the
/// rule, so the instant it reports as the one it was most recently updated at moves to
/// that write (`LastModifiedTimestamp` is "the date and time the notification rule was
/// most recently updated"); a call that leaves the rule exactly as it was modified
/// nothing, so that instant stays where it was. `CreatedTimestamp` never moves either way.
///
/// The rows differ in what the subscribe does to the stored targets — a first
/// subscription, an address beside the ones already held, the address and type the rule
/// already carries re-stated, one of several re-stated, a held address re-typed — and so
/// in whether the write changed the rule at all. Every row is then subscribed a SECOND
/// time with the same body, tokenless and with a fresh `ClientRequestToken`: that repeat
/// re-states what the rule now holds, so it moves nothing however the first call went.
#[tokio::test]
async fn subscribing_what_the_rule_already_holds_leaves_its_last_modified_instant_alone() {
    // (case, targets at create, the target submitted, the rule changed, targets held)
    let rows: &[SubscribeBumpRow] = &[
        (
            "a first subscription on a rule carrying none",
            &[],
            ("SNS", SUB_BUMP_TOPIC),
            true,
            &[("SNS", SUB_BUMP_TOPIC)],
        ),
        (
            "an address beside the one the rule holds",
            &[("SNS", SUB_BUMP_TOPIC)],
            ("SNS", SUB_BUMP_OTHER_TOPIC),
            true,
            &[("SNS", SUB_BUMP_TOPIC), ("SNS", SUB_BUMP_OTHER_TOPIC)],
        ),
        (
            "an address of another type beside the one the rule holds",
            &[("SNS", SUB_BUMP_TOPIC)],
            ("AWSChatbotSlack", SUB_BUMP_CHAT),
            true,
            &[
                ("SNS", SUB_BUMP_TOPIC),
                ("AWSChatbotSlack", SUB_BUMP_CHAT),
            ],
        ),
        (
            "the address and type the rule already holds, re-stated",
            &[("SNS", SUB_BUMP_TOPIC)],
            ("SNS", SUB_BUMP_TOPIC),
            false,
            &[("SNS", SUB_BUMP_TOPIC)],
        ),
        (
            "one of several subscriptions the rule holds, re-stated",
            &[
                ("SNS", SUB_BUMP_TOPIC),
                ("SNS", SUB_BUMP_OTHER_TOPIC),
                ("AWSChatbotSlack", SUB_BUMP_CHAT),
            ],
            ("AWSChatbotSlack", SUB_BUMP_CHAT),
            false,
            &[
                ("SNS", SUB_BUMP_TOPIC),
                ("SNS", SUB_BUMP_OTHER_TOPIC),
                ("AWSChatbotSlack", SUB_BUMP_CHAT),
            ],
        ),
        (
            "the address the rule holds, re-typed",
            &[("SNS", SUB_BUMP_TOPIC)],
            ("AWSChatbotSlack", SUB_BUMP_TOPIC),
            true,
            &[("AWSChatbotSlack", SUB_BUMP_TOPIC)],
        ),
    ];

    let emulator = Emulator::new();

    for (index, (case, initial, submitted, changed, held)) in rows.iter().enumerate() {
        let created = emulator
            .ok(
                case,
                "/createNotificationRule",
                &targeted_create_body(&format!("subscribe-bump-{index}"), initial),
            )
            .await;
        let arn = string(&created, "Arn");
        let (created_before, modified_before) = rule_timestamps(&emulator, case, &arn).await;

        let (submitted_type, submitted_address) = *submitted;
        let request = json!({
            "Arn": arn,
            "Target": {
                "TargetType": submitted_type,
                "TargetAddress": submitted_address,
            },
        });
        emulator.ok(case, "/subscribe", &request).await;

        let mut want: Vec<(String, String)> = held
            .iter()
            .map(|(target_type, address)| ((*address).to_string(), (*target_type).to_string()))
            .collect();
        want.sort();
        let holding = rule_subscriptions(&emulator, case, &arn).await;
        assert_eq!(
            holding, want,
            "case {case:?}: expected the rule to hold {want:?}, got {holding:?}"
        );

        let (created_after, modified_after) = rule_timestamps(&emulator, case, &arn).await;
        if *changed {
            assert!(
                modified_after > modified_before,
                "case {case:?}: a changed target list moves LastModifiedTimestamp, \
                 got {modified_before} then {modified_after}"
            );
        } else {
            assert_eq!(
                modified_after, modified_before,
                "case {case:?}: a re-stated subscription leaves LastModifiedTimestamp \
                 alone, got {modified_before} then {modified_after}"
            );
        }
        assert_eq!(
            created_after, created_before,
            "case {case:?}: CreatedTimestamp never moves, got {created_before} then \
             {created_after}"
        );

        // The repeat: the same subscription again writes nothing, whether the caller
        // brings no token or a token the store has never seen.
        for (repeat, token) in [("tokenless", None), ("with a fresh token", Some(index))] {
            let repeat_case = format!("{case}, repeated {repeat}");
            let mut body = request.clone();
            if let Some(token) = token {
                body["ClientRequestToken"] = json!(format!("subscribe-bump-token-{token}"));
            }
            emulator.ok(&repeat_case, "/subscribe", &body).await;

            let (created_again, modified_again) =
                rule_timestamps(&emulator, &repeat_case, &arn).await;
            assert_eq!(
                modified_again, modified_after,
                "case {repeat_case:?}: a repeated subscription leaves \
                 LastModifiedTimestamp alone, got {modified_after} then {modified_again}"
            );
            assert_eq!(
                created_again, created_before,
                "case {repeat_case:?}: CreatedTimestamp never moves, got \
                 {created_before} then {created_again}"
            );
            let holding = rule_subscriptions(&emulator, &repeat_case, &arn).await;
            assert_eq!(
                holding, want,
                "case {repeat_case:?}: expected the rule to still hold {want:?}, got \
                 {holding:?}"
            );
        }
    }
}

/// The members the update table's rule is created with, so a row can re-state exactly what
/// the rule already holds.
const UPDATE_BUMP_EVENT_TYPE_IDS: &[&str] = &[
    "codecommit-repository-comments-on-commits",
    "codecommit-repository-comments-on-pull-requests",
];
const UPDATE_BUMP_DETAIL_TYPE: &str = "FULL";
const UPDATE_BUMP_STATUS: &str = "ENABLED";

/// A `CreateNotificationRule` body the update rows patch.
fn update_bump_create_body(name: &str) -> Value {
    json!({
        "Name": name,
        "Resource": "arn:aws:codecommit:us-east-1:123456789012:MyRepo",
        "DetailType": UPDATE_BUMP_DETAIL_TYPE,
        "Status": UPDATE_BUMP_STATUS,
        "EventTypeIds": UPDATE_BUMP_EVENT_TYPE_IDS,
        "Targets": [{
            "TargetType": "SNS",
            "TargetAddress": subscription_address("SNS", "update-bump"),
        }],
    })
}

/// One row of the update table: the case, the patch members the call carries beside `Arn`
/// (built from the rule's own name, so a row can re-state it), and whether the patch
/// leaves the rule holding something different.
type UpdateBumpRow = (&'static str, fn(&str) -> Value, bool);

/// RULE (the same one, through `UpdateNotificationRule`): a call that leaves the rule
/// holding something different moves the instant it reports as the one it was most
/// recently updated at; a call that only re-states what the rule already holds — or names
/// no member at all — modified nothing, so it leaves that instant alone.
///
/// The rows differ in which member the patch carries and whether that member's value is
/// the one the rule already holds: the name, the status, the detail type, the event type
/// id list and the target list, each re-stated and each changed, plus a patch naming
/// every member at once and a patch naming none.
#[tokio::test]
async fn updating_a_rule_with_the_values_it_holds_leaves_its_last_modified_instant_alone() {
    // (case, the patch beside `Arn`, the rule changed)
    let rows: &[UpdateBumpRow] = &[
        ("no member beside the ARN", |_| json!({}), false),
        (
            "the name the rule already holds",
            |name| json!({ "Name": name }),
            false,
        ),
        (
            "the status the rule already holds",
            |_| json!({ "Status": UPDATE_BUMP_STATUS }),
            false,
        ),
        (
            "the detail type the rule already holds",
            |_| json!({ "DetailType": UPDATE_BUMP_DETAIL_TYPE }),
            false,
        ),
        (
            "the event type ids the rule already holds",
            |_| json!({ "EventTypeIds": UPDATE_BUMP_EVENT_TYPE_IDS }),
            false,
        ),
        (
            "the targets the rule already holds",
            |_| json!({
                "Targets": [{
                    "TargetType": "SNS",
                    "TargetAddress": subscription_address("SNS", "update-bump"),
                }],
            }),
            false,
        ),
        (
            "every member re-stated at once",
            |name| json!({
                "Name": name,
                "Status": UPDATE_BUMP_STATUS,
                "DetailType": UPDATE_BUMP_DETAIL_TYPE,
                "EventTypeIds": UPDATE_BUMP_EVENT_TYPE_IDS,
                "Targets": [{
                    "TargetType": "SNS",
                    "TargetAddress": subscription_address("SNS", "update-bump"),
                }],
            }),
            false,
        ),
        (
            "another name",
            |name| json!({ "Name": format!("{name}-renamed") }),
            true,
        ),
        (
            "the other status",
            |_| json!({ "Status": "DISABLED" }),
            true,
        ),
        (
            "the other detail type",
            |_| json!({ "DetailType": "BASIC" }),
            true,
        ),
        (
            "one of the event type ids dropped",
            |_| json!({ "EventTypeIds": [UPDATE_BUMP_EVENT_TYPE_IDS[0]] }),
            true,
        ),
        (
            "another target in place of the one held",
            |_| json!({
                "Targets": [{
                    "TargetType": "SNS",
                    "TargetAddress": subscription_address("SNS", "update-bump-other"),
                }],
            }),
            true,
        ),
        (
            "a changed member beside one re-stated",
            |_| json!({ "Status": "DISABLED", "DetailType": UPDATE_BUMP_DETAIL_TYPE }),
            true,
        ),
    ];

    let emulator = Emulator::new();

    for (index, (case, patch, changed)) in rows.iter().enumerate() {
        let name = format!("update-bump-{index}");
        let created = emulator
            .ok(
                case,
                "/createNotificationRule",
                &update_bump_create_body(&name),
            )
            .await;
        let arn = string(&created, "Arn");
        let (created_before, modified_before) = rule_timestamps(&emulator, case, &arn).await;

        let mut body = patch(&name);
        body["Arn"] = json!(arn);
        emulator.ok(case, "/updateNotificationRule", &body).await;

        let (created_after, modified_after) = rule_timestamps(&emulator, case, &arn).await;
        if *changed {
            assert!(
                modified_after > modified_before,
                "case {case:?}: a changed rule moves LastModifiedTimestamp, got \
                 {modified_before} then {modified_after}"
            );
        } else {
            assert_eq!(
                modified_after, modified_before,
                "case {case:?}: a patch that changes nothing leaves \
                 LastModifiedTimestamp alone, got {modified_before} then {modified_after}"
            );
        }
        assert_eq!(
            created_after, created_before,
            "case {case:?}: CreatedTimestamp never moves, got {created_before} then \
             {created_after}"
        );
    }
}

/// The catalogued event type ids the changed-parameter rows draw from, so a row differs in
/// the collection it submits and not in whether its ids resolve.
const FINGERPRINT_EVENT_TYPES: [&str; 2] = [
    "codecommit-repository-pull-request-created",
    "codecommit-repository-comments-on-commits",
];

/// The address the changed-parameter rows subscribe. Every character of it is legal in a
/// `TagValue` too (`smithy_query(query="shape",shape="TagValue")`: pattern
/// `^([\p{L}\p{Z}\p{N}_.:/=+\-@]*)$`), which is what lets a row put the SAME text in a
/// target and in a tag.
const FINGERPRINT_TARGET: &str = "arn:aws:sns:us-east-1:123456789012:fingerprint-topic";

/// One row of the changed-parameter table: a PAIR of `CreateNotificationRule` requests
/// sent under ONE `ClientRequestToken`, each naming the members it differs from the shared
/// skeleton in, and whether the two requests ask for the same rule.
struct FingerprintPair {
    label: &'static str,
    first: Value,
    second: Value,
    /// `true` when the pair names equal parameters, however each listed them — the only
    /// case a token may be replayed in.
    same_parameters: bool,
}

/// The table the changed-parameter rule runs over. The rows differ in WHERE the change
/// sits (a tag key, a tag value, the split between the two, which collection holds a
/// value, a collection's length, a structure member) and in whether the pair is a genuine
/// replay — so a tag map whose key holds the character a previous encoding used as its own
/// separator is one row of several, not the rule.
fn fingerprint_pairs() -> Vec<FingerprintPair> {
    vec![
        FingerprintPair {
            label: "a tag key and value split either side of an `=`",
            first: json!({ "Tags": { "a=b": "c" } }),
            second: json!({ "Tags": { "a": "b=c" } }),
            same_parameters: false,
        },
        FingerprintPair {
            label: "a character moved from a tag value into its key",
            first: json!({ "Tags": { "k": "v" } }),
            second: json!({ "Tags": { "kv": "" } }),
            same_parameters: false,
        },
        FingerprintPair {
            label: "a target, then the same text as a tag and no target at all",
            first: json!({
                "Targets": [{ "TargetType": "SNS", "TargetAddress": FINGERPRINT_TARGET }],
            }),
            second: json!({
                "Targets": [],
                "Tags": { "SNS": FINGERPRINT_TARGET },
            }),
            same_parameters: false,
        },
        FingerprintPair {
            label: "a tag, then the same text as the target it is not",
            first: json!({
                "Targets": [],
                "Tags": { "SNS": FINGERPRINT_TARGET },
            }),
            second: json!({
                "Targets": [{ "TargetType": "SNS", "TargetAddress": FINGERPRINT_TARGET }],
            }),
            same_parameters: false,
        },
        FingerprintPair {
            label: "one more tag",
            first: json!({ "Tags": { "env": "prod" } }),
            second: json!({ "Tags": { "env": "prod", "team": "dev" } }),
            same_parameters: false,
        },
        FingerprintPair {
            label: "another TargetType for the same address",
            first: json!({
                "Targets": [{ "TargetType": "SNS", "TargetAddress": FINGERPRINT_TARGET }],
            }),
            second: json!({
                "Targets": [{
                    "TargetType": "AWSChatbotSlack",
                    "TargetAddress": FINGERPRINT_TARGET,
                }],
            }),
            same_parameters: false,
        },
        FingerprintPair {
            label: "one more event type",
            first: json!({ "EventTypeIds": [FINGERPRINT_EVENT_TYPES[0]] }),
            second: json!({ "EventTypeIds": FINGERPRINT_EVENT_TYPES }),
            same_parameters: false,
        },
        FingerprintPair {
            label: "the same request, byte for byte",
            first: json!({
                "EventTypeIds": FINGERPRINT_EVENT_TYPES,
                "Targets": [{ "TargetType": "SNS", "TargetAddress": FINGERPRINT_TARGET }],
                "Tags": { "env": "prod", "team": "dev" },
            }),
            second: json!({
                "EventTypeIds": FINGERPRINT_EVENT_TYPES,
                "Targets": [{ "TargetType": "SNS", "TargetAddress": FINGERPRINT_TARGET }],
                "Tags": { "env": "prod", "team": "dev" },
            }),
            same_parameters: true,
        },
        FingerprintPair {
            label: "the same parameters, every collection listed in the other order",
            first: json!({
                "EventTypeIds": [FINGERPRINT_EVENT_TYPES[0], FINGERPRINT_EVENT_TYPES[1]],
                "Targets": [
                    { "TargetType": "SNS", "TargetAddress": FINGERPRINT_TARGET },
                    { "TargetType": "SNS", "TargetAddress": "arn:aws:sns:us-east-1:123456789012:second" },
                ],
            }),
            second: json!({
                "EventTypeIds": [FINGERPRINT_EVENT_TYPES[1], FINGERPRINT_EVENT_TYPES[0]],
                "Targets": [
                    { "TargetType": "SNS", "TargetAddress": "arn:aws:sns:us-east-1:123456789012:second" },
                    { "TargetType": "SNS", "TargetAddress": FINGERPRINT_TARGET },
                ],
            }),
            same_parameters: true,
        },
    ]
}

/// A `CreateNotificationRule` body: the skeleton every changed-parameter row shares, with
/// the row's own members merged over it, so a pair differs in exactly what its row names.
fn fingerprint_body(name: &str, token: &str, members: &Value) -> Value {
    let mut body = json!({
        "Name": name,
        "Resource": "arn:aws:codecommit:us-east-1:123456789012:MyRepo",
        "DetailType": "BASIC",
        "EventTypeIds": [FINGERPRINT_EVENT_TYPES[0]],
        "Targets": [],
        "ClientRequestToken": token,
    });
    for (member, value) in members
        .as_object()
        .expect("every row names its members as a JSON object")
    {
        body[member.as_str()] = value.clone();
    }
    body
}

/// RULE: a `ClientRequestToken` is replayed only for a request whose PARAMETERS are equal
/// to the one it first served — any difference in any member, wherever it sits in a nested
/// value, is the "repeated with a changed parameter" `ClientRequestToken` documents and is
/// refused — and either way the store keeps exactly the rule the first request wrote.
///
/// The rows span where the difference sits, including the places a value's own characters
/// could be read as the boundary between the parts of a nested value (a tag's key and its
/// value) or between two collections (a target against a tag).
#[tokio::test]
async fn a_token_is_replayed_only_for_a_request_whose_parameters_are_equal() {
    let emulator = Emulator::new();

    for (index, row) in fingerprint_pairs().into_iter().enumerate() {
        let label = row.label;
        let name = format!("fingerprint-{index}");
        let token = format!("fingerprint-token-{index}");

        let first_body = fingerprint_body(&name, &token, &row.first);
        let created = emulator
            .ok(label, "/createNotificationRule", &first_body)
            .await;
        let first_arn = string(&created, "Arn");
        let before = emulator
            .ok(
                label,
                "/describeNotificationRule",
                &json!({ "Arn": first_arn }),
            )
            .await;

        let second_body = fingerprint_body(&name, &token, &row.second);
        let (status, replayed) = emulator.post("/createNotificationRule", &second_body).await;

        if row.same_parameters {
            assert_eq!(
                status, 200,
                "case {label:?}: a replay of equal parameters succeeds, got {status} with \
                 {replayed}"
            );
            assert_eq!(
                string(&replayed, "Arn"),
                first_arn,
                "case {label:?}: expected the first rule {first_arn:?}, got {replayed}"
            );
        } else {
            assert_eq!(
                status, 400,
                "case {label:?}: a token reused with a changed parameter is refused, got \
                 {status} with {replayed}"
            );
            assert_eq!(
                error_code(&replayed),
                "ValidationException",
                "case {label:?}: got {replayed}"
            );
            assert_eq!(
                message(&replayed),
                format!("ClientRequestToken {token} was already used with different parameters"),
                "case {label:?}: got {replayed}"
            );
        }

        // Either way the store holds exactly what the FIRST request wrote: nothing of the
        // second request reached the rule, and no second rule was created.
        let after = emulator
            .ok(
                label,
                "/describeNotificationRule",
                &json!({ "Arn": first_arn }),
            )
            .await;
        assert_eq!(
            tags_of(&after),
            tags_of(&before),
            "case {label:?}: the rule keeps the first request's Tags, got {after}"
        );
        assert_eq!(
            event_type_ids_of(&after),
            event_type_ids_of(&before),
            "case {label:?}: the rule keeps the first request's event types, got {after}"
        );
        assert_eq!(
            target_addresses_of(&after),
            target_addresses_of(&before),
            "case {label:?}: the rule keeps the first request's Targets, got {after}"
        );

        let listed = emulator
            .ok(label, "/listNotificationRules", &json!({}))
            .await;
        let matching = listed_arns(&listed)
            .iter()
            .filter(|arn| *arn == &first_arn)
            .count();
        assert_eq!(
            matching, 1,
            "case {label:?}: the pair writes exactly one rule, got {listed}"
        );
    }
}
