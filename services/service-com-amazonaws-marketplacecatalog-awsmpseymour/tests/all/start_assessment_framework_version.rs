// SPDX-License-Identifier: CC0-1.0

//! `StartAssessment` reads its `FrameworkId` as the framework VERSION whose controls it
//! would run, end to end over HTTP.
//!
//! Every assertion here goes through the router, so each case exercises routing,
//! deserialization, the handler, the persisted state and serialization — the same path a
//! client takes. Nothing seeds the store: the entities assessed are the ones the change
//! set started below created.
//!
//! The rule under test: a request member naming the framework "that defines the controls
//! to run" is served only when it names a framework this catalog assesses against AT a
//! version this catalog evaluates — the unversioned form the member documents names that
//! version — and a value naming one of those frameworks at any OTHER version defines no
//! controls to run, so it is refused with the modelled `ValidationException` and its 422
//! rather than run under the evaluated version's controls and recorded under a framework
//! id the caller never asked for.
//!
//! The read side of the same value is wider on purpose: SELECTING by framework through
//! `ListAssessments` serves a version this catalog did not evaluate and selects nothing
//! by it (`framework_id_validation.rs`). The two sides therefore agree — every start this
//! catalog serves is findable by the framework id it was started with, which is what the
//! accepted rows below pin, and no start is served for a framework id that would select
//! nothing.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_marketplacecatalog_awsmpseymour::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The catalog every operation's `Catalog` member documents as its fixed value.
const CATALOG: &str = "AWSMarketplace";

/// A SigV4 credential scope naming this service's signing name (`aws-marketplace`), which
/// is what routes a request here.
const SIGNED_FOR_EU_WEST_1: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEXAMPLE/20260101/eu-west-1/aws-marketplace/aws4_request, \
     SignedHeaders=host, Signature=abc";

/// The frameworks this catalog assesses against, each with the entity type whose delivery
/// options it evaluates.
///
/// Spelled out here rather than imported from the crate, so a framework the service
/// invents fails this test instead of following it. The ids are the ones the model's own
/// union members give (`smithy_query(query="shape",
/// shape="FrameworkSummary,FrameworkFilters")`: `AMISecurityFilters` /
/// `AMISecuritySummary` -> `AMISecurity`, `ContainerSecurityFilters` /
/// `ContainerSecuritySummary` -> `ContainerSecurity`).
const PUBLISHED_FRAMEWORKS: &[(&str, &str)] = &[
    ("AMISecurity", "AmiProduct"),
    ("ContainerSecurity", "ContainerProduct"),
];

/// The framework version an assessment of this catalog reports, which is therefore the
/// one whose controls a start runs: `smithy_query(query="doc",
/// shape="DescribeAssessmentResponse", member="FrameworkId")` gives the versioned form
/// and its example — "frameworkId@version (for example, AMISecurity@1.0)".
const EVALUATED_VERSION: &str = "1.0";

/// Version runs this catalog does not evaluate, each one writable through
/// `StartAssessmentRequest$FrameworkId`'s own `@pattern` (`^[\w\-@]+$`,
/// `smithy_query(query="shape", shape="FrameworkId")`) so that every row reaches the
/// handler: the version before and after the evaluated one, a far later one, a dated one,
/// a version with a letter in it, and one written with a separator the published
/// `frameworkId@version` form does not use.
const UNEVALUATED_VERSIONS: &[&str] = &["0", "1", "2", "9", "20260101", "2a", "1_0"];

/// How long a poll waits for a condition the clock owes before giving up: far longer than
/// any span this service schedules, so a loaded host waits rather than failing.
const POLL_DEADLINE: Duration = Duration::from_secs(60);

/// How long a poll sleeps between looks.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// One emulator: a router carrying only this service, over one shared engine.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(engine));
    router
}

/// What the emulator answered: the HTTP status and the JSON body.
struct Answer {
    status: u16,
    body: Value,
}

impl Answer {
    /// The wire error code (`__type`), or the empty string on a success.
    fn error_code(&self) -> &str {
        let raw = self.body["__type"].as_str().unwrap_or_default();
        raw.rsplit('#').next().unwrap_or(raw)
    }

    /// The string at `pointer`, or the empty string.
    fn text(&self, pointer: &str) -> String {
        self.body
            .pointer(pointer)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }

    /// The fault message, however the envelope spells the member: the service's own
    /// refusal carries `Message`, the request boundary's carries `message`.
    fn message(&self) -> String {
        let message = self.text("/Message");
        if message.is_empty() {
            return self.text("/message");
        }
        message
    }

    /// The array at `pointer`, or an empty one when the member is absent.
    fn list(&self, pointer: &str) -> Vec<Value> {
        self.body
            .pointer(pointer)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    }
}

async fn call(router: &MultiServiceRouter, uri: &str, body: Value) -> Answer {
    let request = ::http::Request::builder()
        .method("POST")
        .uri(uri)
        .header("host", "catalog.marketplace.eu-west-1.amazonaws.com")
        .header("authorization", SIGNED_FOR_EU_WEST_1)
        .header("content-type", "application/json")
        .body(Bytes::from(body.to_string()))
        .expect("the test request is well formed");

    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or_else(|error| {
            panic!(
                "POST {uri} answered a body that is not JSON ({error}): {:?}",
                String::from_utf8_lossy(&bytes)
            )
        })
    };
    Answer { status, body }
}

/// The details of a change that submits one delivery option of a product of
/// `entity_type`, carrying everything that framework's controls read.
fn submitted_version(entity_type: &str) -> Value {
    let option = match entity_type {
        "ContainerProduct" => json!({
            "Details": {
                "EcrDeliveryOptionDetails": {
                    "ContainerImages": [
                        "123456789012.dkr.ecr.eu-west-1.amazonaws.com/product@sha256:0123456789abcdef"
                    ],
                    "UsageInstructions": "helm install product ./chart",
                }
            }
        }),
        _ => json!({
            "Details": {
                "AmiDeliveryOptionDetails": {
                    "AmiSource": {
                        "AmiId": "ami-0abcdef1234567890",
                        "AccessRoleArn": "arn:aws:iam::123456789012:role/MarketplaceScan",
                        "UserName": "ec2-user",
                    },
                    "SecurityGroups": [{
                        "IpProtocol": "tcp",
                        "IpRanges": ["10.0.0.0/16"],
                        "FromPort": 22,
                        "ToPort": 22,
                    }],
                    "UsageInstructions": "Connect over SSH and run /opt/product/start.",
                }
            }
        }),
    };
    json!({
        "Version": {"VersionTitle": "1.0", "ReleaseNotes": "first release"},
        "DeliveryOptions": [option],
    })
}

/// One entity per published framework, created through ONE change set, answered in the
/// order [`PUBLISHED_FRAMEWORKS`] gives — so each framework has an entity of the type it
/// assesses to start an assessment of.
async fn entity_per_framework(router: &MultiServiceRouter) -> Vec<String> {
    let changes: Vec<Value> = PUBLISHED_FRAMEWORKS
        .iter()
        .map(|(_, entity_type)| {
            json!({
                "ChangeType": "AddDeliveryOptions",
                "Entity": {"Type": format!("{entity_type}@1.0")},
                "DetailsDocument": submitted_version(entity_type),
            })
        })
        .collect();
    let started = call(
        router,
        "/StartChangeSet",
        json!({"Catalog": CATALOG, "ChangeSet": changes}),
    )
    .await;
    assert_eq!(
        started.status, 200,
        "the fixture's change set must be accepted, got {} with {:?}",
        started.status, started.body
    );
    let change_set_id = started.text("/ChangeSetId");

    // The change set is asynchronous, so the fixture waits for the CONDITION it needs —
    // the change set having succeeded, which is what makes its entities exist.
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let listed = call(
            router,
            "/ListChangeSets",
            json!({"Catalog": CATALOG, "MaxResults": 20}),
        )
        .await;
        let summary = listed
            .list("/ChangeSetSummaryList")
            .into_iter()
            .find(|item| item["ChangeSetId"].as_str() == Some(change_set_id.as_str()))
            .unwrap_or_else(|| {
                panic!(
                    "the fixture's change set {change_set_id} must be listed, got {:?}",
                    listed.body
                )
            });
        let status = summary["Status"].as_str().unwrap_or_default().to_string();
        if status == "SUCCEEDED" {
            let ids: Vec<String> = summary["EntityIdList"]
                .as_array()
                .map(|ids| {
                    ids.iter()
                        .map(|id| id.as_str().unwrap_or_default().to_string())
                        .collect()
                })
                .unwrap_or_default();
            assert_eq!(
                ids.len(),
                PUBLISHED_FRAMEWORKS.len(),
                "the fixture must create one entity per published framework, got {summary:?}"
            );
            return ids;
        }
        assert!(
            status != "FAILED" && Instant::now() < deadline,
            "the fixture's change set must succeed, got {status:?} with {summary:?}"
        );
        std::thread::sleep(POLL_INTERVAL);
    }
}

/// A `StartAssessment` of `entity_id` against `framework_id`, judged by the caller.
async fn try_start(router: &MultiServiceRouter, entity_id: &str, framework_id: &str) -> Answer {
    call(
        router,
        "/StartAssessment",
        json!({
            "Catalog": CATALOG,
            "EntityId": entity_id,
            "FrameworkId": framework_id,
        }),
    )
    .await
}

/// The assessments this catalog holds of `entity_id`, however many.
async fn assessments_of(router: &MultiServiceRouter, entity_id: &str) -> Vec<Value> {
    let listed = call(
        router,
        "/ListAssessments",
        json!({
            "Catalog": CATALOG,
            "MaxResults": 100,
            "AssessmentTargetFilter": {"EntityId": entity_id},
        }),
    )
    .await;
    assert_eq!(
        listed.status, 200,
        "listing the assessments of {entity_id} must answer 200, got {} with {:?}",
        listed.status, listed.body
    );
    listed.list("/AssessmentSummaryList")
}

/// A start whose `FrameworkId` names a framework at a version this catalog does not
/// evaluate is refused with the modelled `ValidationException` and its 422, and starts
/// nothing — never a 200 recording the run under the version this catalog does evaluate.
///
/// The rows differ along what the rule generalises over: which published framework is
/// named, and how the version it is named at misses the evaluated one (lower, higher, far
/// higher, a date, a letter in it, another separator, and the two malformed version runs
/// the member's `@pattern` still admits).
#[tokio::test]
async fn a_start_against_a_version_this_catalog_does_not_evaluate_is_refused() {
    let router = emulator();
    let entities = entity_per_framework(&router).await;

    // (case, the FrameworkId to send, the entity to assess)
    let mut rows: Vec<(String, String, String)> = Vec::new();
    for ((framework, _), entity_id) in PUBLISHED_FRAMEWORKS.iter().zip(entities.iter()) {
        for version in UNEVALUATED_VERSIONS {
            assert_ne!(
                *version, EVALUATED_VERSION,
                "a row must name a version other than the evaluated one, or it would \
                 prove nothing"
            );
            rows.push((
                format!("{framework} at version {version}"),
                format!("{framework}@{version}"),
                entity_id.clone(),
            ));
        }
        rows.push((
            format!("{framework} with no version after the separator"),
            format!("{framework}@"),
            entity_id.clone(),
        ));
        rows.push((
            format!("{framework} at an empty version run"),
            format!("{framework}@@1"),
            entity_id.clone(),
        ));
    }

    // What the fixture's own change set already recorded: applying a change that submits
    // a delivery option records an assessment of it, so "started nothing" is a claim
    // about what these calls ADD.
    let mut before: Vec<(String, usize)> = Vec::new();
    for entity_id in &entities {
        before.push((entity_id.clone(), assessments_of(&router, entity_id).await.len()));
    }

    for (case, framework_id, entity_id) in rows {
        let held_before = before
            .iter()
            .find(|(id, _)| *id == entity_id)
            .map(|(_, count)| *count)
            .unwrap_or_default();
        let refused = try_start(&router, &entity_id, &framework_id).await;
        assert_eq!(
            (refused.status, refused.error_code()),
            (422, "ValidationException"),
            "case {case:?}: a FrameworkId of {framework_id:?} defines no controls to run \
             and must be refused 422 ValidationException, got {} {:?} with {:?}",
            refused.status,
            refused.error_code(),
            refused.body
        );
        let message = refused.message();
        assert!(
            message.contains(&framework_id),
            "case {case:?}: the fault must name the rejected value {framework_id:?}, \
             got {message:?}"
        );
        for (published, _) in PUBLISHED_FRAMEWORKS {
            assert!(
                message.contains(published),
                "case {case:?}: the fault must name the framework ids a start accepts, \
                 {published} among them, got {message:?}"
            );
        }
        assert_eq!(
            refused.body.pointer("/AssessmentId"),
            None,
            "case {case:?}: a refused start names no assessment, got {:?}",
            refused.body
        );
        let held = assessments_of(&router, &entity_id).await;
        assert_eq!(
            held.len(),
            held_before,
            "case {case:?}: a refused start must leave the assessments of {entity_id} \
             alone, got {} where {held_before} were held",
            held.len()
        );
        // The read side of the very same value selects nothing — whether it serves the
        // empty page or refuses the value outright — so a start answered 200 here would
        // have recorded an assessment no caller could find by the id it was started with.
        let selected = call(
            &router,
            "/ListAssessments",
            json!({"Catalog": CATALOG, "MaxResults": 100, "FrameworkId": framework_id}),
        )
        .await;
        assert_eq!(
            selected.list("/AssessmentSummaryList").len(),
            0,
            "case {case:?}: selecting by {framework_id:?} must select nothing, got {:?}",
            selected.body
        );
    }

    // Every refusal together left the catalog as the fixture made it.
    for (entity_id, count) in before {
        let held = assessments_of(&router, &entity_id).await;
        assert_eq!(
            held.len(),
            count,
            "the refusals must leave the assessments of {entity_id} alone, got {held:?}"
        );
    }
}

/// A start whose `FrameworkId` names a published framework at the version this catalog
/// evaluates is served, reports that version back, and is found again by the very value
/// the start was given.
///
/// The rows differ along which published framework — and so which product type and which
/// set of controls — is named.
#[tokio::test]
async fn a_served_start_reports_the_evaluated_version_and_is_found_by_the_id_it_was_given() {
    let router = emulator();
    let entities = entity_per_framework(&router).await;

    for ((framework, entity_type), entity_id) in PUBLISHED_FRAMEWORKS.iter().zip(entities.iter()) {
        // The unversioned form `FrameworkId`'s own documentation gives ("For example,
        // AMISecurity") names the version this catalog evaluates.
        let case = format!("{framework} unversioned, over a {entity_type}");
        let started = try_start(&router, entity_id, framework).await;
        assert_eq!(
            started.status, 200,
            "case {case:?}: a framework at the version this catalog evaluates must be \
             served, got {} with {:?}",
            started.status, started.body
        );
        let assessment_id = started.text("/AssessmentId");
        assert!(
            assessment_id.starts_with("assessment-"),
            "case {case:?}: the start must answer the id of the assessment it started, \
             got {:?}",
            started.body
        );

        let described = call(
            &router,
            "/DescribeAssessment",
            json!({"Catalog": CATALOG, "AssessmentIdentifier": assessment_id}),
        )
        .await;
        assert_eq!(
            (described.status, described.text("/FrameworkId")),
            (200, format!("{framework}@{EVALUATED_VERSION}")),
            "case {case:?}: the assessment must report the framework version it ran, \
             got {} with {:?}",
            described.status,
            described.body
        );

        // Found again by the value the start was given: the write side and the read side
        // read one `FrameworkId` the same way.
        let selected = call(
            &router,
            "/ListAssessments",
            json!({"Catalog": CATALOG, "MaxResults": 100, "FrameworkId": framework}),
        )
        .await;
        let found: Vec<String> = selected
            .list("/AssessmentSummaryList")
            .iter()
            .map(|summary| {
                summary["AssessmentId"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string()
            })
            .collect();
        assert!(
            found.contains(&assessment_id),
            "case {case:?}: the assessment started with {framework:?} must be selected \
             by {framework:?}, got {found:?}"
        );
    }
}

/// The versioned form of the version this catalog evaluates carries a dot, which
/// `StartAssessmentRequest$FrameworkId`'s `@pattern` (`^[\w\-@]+$`) admits no more than it
/// admits a space: such a value is refused before the handler runs, and starts nothing.
///
/// So the framework ids a start accepts are exactly the unversioned ones, which is the set
/// the refusals above quote.
#[tokio::test]
async fn a_framework_id_outside_the_member_pattern_starts_nothing() {
    let router = emulator();
    let entities = entity_per_framework(&router).await;

    for ((framework, _), entity_id) in PUBLISHED_FRAMEWORKS.iter().zip(entities.iter()) {
        for framework_id in [
            format!("{framework}@{EVALUATED_VERSION}"),
            format!("{framework} @ {EVALUATED_VERSION}"),
        ] {
            let case = format!("{framework_id:?}, outside the member's pattern");
            let refused = try_start(&router, entity_id, &framework_id).await;
            assert_ne!(
                refused.status, 200,
                "case {case:?}: a value outside the member's own pattern must be refused, \
                 got {} with {:?}",
                refused.status, refused.body
            );
            assert_eq!(
                refused.body.pointer("/AssessmentId"),
                None,
                "case {case:?}: a refused start names no assessment, got {:?}",
                refused.body
            );
            let held = assessments_of(&router, entity_id).await;
            assert!(
                held.iter().all(|summary| summary["AssessmentTargetSummary"]
                    ["ChangeSetId"]
                    .is_string()),
                "case {case:?}: a refused start must record no assessment of {entity_id}, \
                 so every one held is the fixture change set's own, got {held:?}"
            );
        }
    }
}
