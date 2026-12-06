// SPDX-License-Identifier: CC0-1.0

//! `ListAssessments` filtered by `AssessmentTargetFilter$EntityIds` answers the latest
//! assessment of each entity that has PUBLISHED a finding, end to end over HTTP.
//!
//! Every assertion here goes through the router, so each case exercises routing,
//! deserialization, the handler, the persisted state and serialization. Nothing seeds the
//! store: the assessments read back are the ones a change set produced and the ones
//! `StartAssessment` started over the same entities.
//!
//! The rule under test is the member's own contract — `EntityIds`: "the response includes
//! only the latest published assessment of each entity"
//! (`smithy_query(query="doc", shape="AssessmentTargetFilter", member="EntityIds")`). An
//! assessment whose run has not finished has published nothing: it reports no
//! `AssessmentResult` and no `ControlAssessments`, so it is neither what this member
//! selects nor something that can stand in front of the assessment the entity HAS
//! published. The rows below differ along how many published assessments an entity holds,
//! whether a run of it is still in flight, and how many entities one request names.

use std::collections::HashMap;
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

/// The framework an AMI product is assessed against.
const FRAMEWORK: &str = "AMISecurity";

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
    /// The string at `pointer`, or the empty string.
    fn text(&self, pointer: &str) -> String {
        self.body
            .pointer(pointer)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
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

async fn call(router: &MultiServiceRouter, method: &str, uri: &str, body: Option<Value>) -> Answer {
    let payload = body.map(|value| value.to_string()).unwrap_or_default();
    let mut builder = ::http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", "catalog.marketplace.eu-west-1.amazonaws.com")
        .header("authorization", SIGNED_FOR_EU_WEST_1);
    if !payload.is_empty() {
        builder = builder.header("content-type", "application/json");
    }
    let request = builder
        .body(Bytes::from(payload))
        .expect("the test request is well formed");

    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or_else(|error| {
            panic!(
                "{method} {uri} answered a body that is not JSON ({error}): {:?}",
                String::from_utf8_lossy(&bytes)
            )
        })
    };
    Answer { status, body }
}

/// The details of a change that submits one AMI delivery option as a product version.
fn ami_version() -> Value {
    json!({
        "Version": {"VersionTitle": "1.0"},
        "DeliveryOptions": [{
            "Details": {"AmiDeliveryOptionDetails": {
                "AmiSource": {
                    "AmiId": "ami-0abcdef1234567890",
                    "AccessRoleArn": "arn:aws:iam::123456789012:role/MarketplaceScan",
                    "UserName": "ec2-user",
                },
                "SecurityGroups": [{"IpProtocol": "tcp", "IpRanges": ["10.0.0.0/16"]}],
                "UsageInstructions": "Connect over SSH.",
            }},
        }],
    })
}

/// Apply ONE change set carrying the single change `change`, and answer the id of the one
/// entity it created once that change set has succeeded.
async fn created_entity(router: &MultiServiceRouter, change: Value) -> String {
    let started = call(
        router,
        "POST",
        "/StartChangeSet",
        Some(json!({"Catalog": CATALOG, "ChangeSet": [change]})),
    )
    .await;
    assert_eq!(
        started.status, 200,
        "the fixture's change set must be accepted, got {} with {:?}",
        started.status, started.body
    );
    let change_set_id = started.text("/ChangeSetId");

    // The entity a change set created is named by its summary's `EntityIdList`, so the
    // wait is for the CONDITION that summary reports, bounded by a generous deadline.
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let listed = call(
            router,
            "POST",
            "/ListChangeSets",
            Some(json!({"Catalog": CATALOG, "MaxResults": 20})),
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
            let ids = summary["EntityIdList"].as_array().cloned().unwrap_or_default();
            assert_eq!(
                ids.len(),
                1,
                "the fixture's change set must report the one entity it created, got {summary:?}"
            );
            return ids[0].as_str().unwrap_or_default().to_string();
        }
        assert!(
            status != "FAILED" && Instant::now() < deadline,
            "the fixture's change set must succeed, got {status:?} with {summary:?}"
        );
        std::thread::sleep(POLL_INTERVAL);
    }
}

/// One AMI product delivering one delivery option, so the change set that created it
/// produced a finished assessment of it.
async fn product_with_delivery_option(router: &MultiServiceRouter) -> String {
    created_entity(
        router,
        json!({
            "ChangeType": "AddDeliveryOptions",
            "Entity": {"Type": "AmiProduct@1.0"},
            "DetailsDocument": ami_version(),
        }),
    )
    .await
}

/// One AMI product delivering nothing, so the change set that created it submitted no
/// delivery option for a framework to assess and produced no assessment.
async fn product_without_delivery_option(router: &MultiServiceRouter) -> String {
    created_entity(
        router,
        json!({
            "ChangeType": "CreateProduct",
            "Entity": {"Type": "AmiProduct@1.0"},
            "DetailsDocument": {"ProductTitle": "no delivery option yet"},
        }),
    )
    .await
}

/// Start an assessment of `entity_id` and answer its id. The run is still in flight when
/// this answers: the start "returns the ID of the assessment immediately".
async fn start_assessment(router: &MultiServiceRouter, entity_id: &str) -> String {
    let started = call(
        router,
        "POST",
        "/StartAssessment",
        Some(json!({
            "Catalog": CATALOG,
            "EntityId": entity_id,
            "FrameworkId": FRAMEWORK,
        })),
    )
    .await;
    assert_eq!(
        started.status, 200,
        "starting an assessment of {entity_id} must be accepted, got {} with {:?}",
        started.status, started.body
    );
    started.text("/AssessmentId")
}

/// The `AssessmentResult` `DescribeAssessment` reports for `assessment_id` — empty while
/// the run has not finished, which is how a reader tells a published assessment from one
/// still running.
async fn described_result(router: &MultiServiceRouter, assessment_id: &str) -> String {
    let described = call(
        router,
        "POST",
        "/DescribeAssessment",
        Some(json!({"Catalog": CATALOG, "AssessmentIdentifier": assessment_id})),
    )
    .await;
    assert_eq!(
        described.status, 200,
        "describing {assessment_id} must be served, got {} with {:?}",
        described.status, described.body
    );
    described.text("/AssessmentResult")
}

/// Wait until the assessment `assessment_id` has published its finding.
async fn published(router: &MultiServiceRouter, assessment_id: &str) {
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        if !described_result(router, assessment_id).await.is_empty() {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "the assessment {assessment_id} must finish and report a result"
        );
        std::thread::sleep(POLL_INTERVAL);
    }
}

/// Every assessment of the one entity `entity_id`, newest first — the singular `EntityId`
/// filter applies no per-entity dedup, so this is what the entity holds.
async fn assessments_of(router: &MultiServiceRouter, entity_id: &str) -> Vec<String> {
    let listed = call(
        router,
        "POST",
        "/ListAssessments",
        Some(json!({
            "Catalog": CATALOG,
            "MaxResults": 100,
            "AssessmentTargetFilter": {"EntityId": entity_id},
        })),
    )
    .await;
    assert_eq!(
        listed.status, 200,
        "listing the assessments of {entity_id} must be served, got {} with {:?}",
        listed.status, listed.body
    );
    listed
        .list("/AssessmentSummaryList")
        .iter()
        .map(|summary| {
            summary["AssessmentId"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        })
        .collect()
}

/// The one assessment the change set that created `entity_id` produced.
async fn produced_assessment_of(router: &MultiServiceRouter, entity_id: &str) -> String {
    let held = assessments_of(router, entity_id).await;
    assert_eq!(
        held.len(),
        1,
        "the change set that created {entity_id} must have produced its one assessment, \
         got {held:?}"
    );
    held[0].clone()
}

/// `ListAssessments` filtered by `EntityIds`, beside the `FrameworkId` the member requires.
async fn list_by_entity_ids(router: &MultiServiceRouter, asked: &[&str]) -> Answer {
    call(
        router,
        "POST",
        "/ListAssessments",
        Some(json!({
            "Catalog": CATALOG,
            "MaxResults": 100,
            "FrameworkId": FRAMEWORK,
            "AssessmentTargetFilter": {"EntityIds": asked},
        })),
    )
    .await
}

/// The summaries a page carries for the entity `entity_id`.
fn summaries_of_entity(answer: &Answer, entity_id: &str) -> Vec<Value> {
    answer
        .list("/AssessmentSummaryList")
        .into_iter()
        .filter(|summary| {
            summary
                .pointer("/AssessmentTargetSummary/EntityId")
                .and_then(Value::as_str)
                == Some(entity_id)
        })
        .collect()
}

/// What one entity of the fixture holds.
struct Held {
    /// The entity's id.
    entity_id: String,
    /// The entity's latest assessment that has published a finding, if it has one.
    latest_published: Option<String>,
    /// The assessment of the entity whose run was still in flight when the fixture
    /// finished, if one was started.
    in_flight: Option<String>,
}

/// A request filtering by `EntityIds` answers the latest PUBLISHED assessment of each
/// entity it names: an assessment still running neither is reported nor hides the one the
/// entity has published, and an entity with no published assessment contributes none.
#[tokio::test]
async fn entity_ids_reports_only_the_latest_published_assessment_of_each_entity() {
    let router = emulator();

    // Four entities, each created by its own change set so each id is unambiguous. They
    // differ along how many published assessments the entity holds (two, one, none) and
    // whether a run of it is still in flight.
    let two_published = product_with_delivery_option(&router).await;
    let one_published = product_with_delivery_option(&router).await;
    let only_in_flight = product_without_delivery_option(&router).await;
    let nothing_in_flight = product_with_delivery_option(&router).await;

    let produced_of_two = produced_assessment_of(&router, &two_published).await;
    let produced_of_one = produced_assessment_of(&router, &one_published).await;
    let produced_of_quiet = produced_assessment_of(&router, &nothing_in_flight).await;
    assert!(
        assessments_of(&router, &only_in_flight).await.is_empty(),
        "an entity delivering nothing holds no produced assessment"
    );

    // A second, LATER published assessment of the first entity, so "the latest published"
    // is not merely "the oldest" or "the produced one".
    let later_of_two = start_assessment(&router, &two_published).await;
    published(&router, &later_of_two).await;
    assert_ne!(
        later_of_two, produced_of_two,
        "a start adds an assessment beside the produced one"
    );

    // One run per entity still in flight, started last so the runs are as fresh as
    // possible when the pages below are read.
    let flight_of_two = start_assessment(&router, &two_published).await;
    let flight_of_one = start_assessment(&router, &one_published).await;
    let flight_of_only = start_assessment(&router, &only_in_flight).await;

    let held: Vec<Held> = vec![
        Held {
            entity_id: two_published.clone(),
            latest_published: Some(later_of_two.clone()),
            in_flight: Some(flight_of_two.clone()),
        },
        Held {
            entity_id: one_published.clone(),
            latest_published: Some(produced_of_one.clone()),
            in_flight: Some(flight_of_one.clone()),
        },
        Held {
            entity_id: only_in_flight.clone(),
            latest_published: None,
            in_flight: Some(flight_of_only.clone()),
        },
        Held {
            entity_id: nothing_in_flight.clone(),
            latest_published: Some(produced_of_quiet.clone()),
            in_flight: None,
        },
    ];
    let by_id: HashMap<&str, &Held> = held
        .iter()
        .map(|entry| (entry.entity_id.as_str(), entry))
        .collect();

    // (case, the entities the request names)
    let rows: Vec<(&str, Vec<&str>)> = vec![
        (
            "an entity whose latest run is still in flight",
            vec![one_published.as_str()],
        ),
        (
            "an entity with two published assessments and a run in flight",
            vec![two_published.as_str()],
        ),
        (
            "an entity whose only assessment is a run in flight",
            vec![only_in_flight.as_str()],
        ),
        (
            "an entity with nothing in flight",
            vec![nothing_in_flight.as_str()],
        ),
        (
            "an entity in flight beside one that is not",
            vec![two_published.as_str(), nothing_in_flight.as_str()],
        ),
        (
            "every entity at once",
            vec![
                two_published.as_str(),
                one_published.as_str(),
                only_in_flight.as_str(),
                nothing_in_flight.as_str(),
            ],
        ),
    ];

    for (case, asked) in rows {
        // Whether each in-flight run had already published BEFORE and AFTER the page was
        // read: a run finishes on the clock, so a run still unpublished afterwards was
        // unpublished while the page was computed, and one already published before it was
        // published then too. Only a run that crossed the instant in between leaves the
        // answer free to be either.
        let mut before: HashMap<&str, bool> = HashMap::new();
        for &entity_id in &asked {
            let entry = by_id[entity_id];
            if let Some(flight) = entry.in_flight.as_deref() {
                before.insert(
                    entity_id,
                    !described_result(&router, flight).await.is_empty(),
                );
            }
        }

        let answer = list_by_entity_ids(&router, &asked).await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: a request inside the contract must be served, got {} with {:?}",
            answer.status, answer.body
        );

        let mut after: HashMap<&str, bool> = HashMap::new();
        for &entity_id in &asked {
            let entry = by_id[entity_id];
            if let Some(flight) = entry.in_flight.as_deref() {
                after.insert(
                    entity_id,
                    !described_result(&router, flight).await.is_empty(),
                );
            }
        }

        let mut expected_total = 0usize;
        for &entity_id in &asked {
            let entry = by_id[entity_id];
            let mut acceptable: Vec<&str> = Vec::new();
            match entry.in_flight.as_deref() {
                // Nothing of this entity was running: its latest published assessment is
                // the only answer.
                None => acceptable.extend(entry.latest_published.as_deref()),
                Some(flight) => {
                    if before[entity_id] {
                        // The run had finished before the page was read, so it IS the
                        // entity's latest published assessment.
                        acceptable.push(flight);
                    } else if after[entity_id] {
                        // The run finished while the page was being read.
                        acceptable.push(flight);
                        acceptable.extend(entry.latest_published.as_deref());
                    } else {
                        // Still unpublished afterwards, so unpublished when the page was
                        // computed: it is not what this member selects.
                        acceptable.extend(entry.latest_published.as_deref());
                    }
                }
            }

            let reported = summaries_of_entity(&answer, entity_id);
            let wanted = usize::from(!acceptable.is_empty());
            expected_total += wanted;
            assert_eq!(
                reported.len(),
                wanted,
                "case {case:?}: the page must carry {wanted} summary for {entity_id}, \
                 one of {acceptable:?}, got {reported:?}"
            );
            if let Some(summary) = reported.first() {
                let reported_id = summary["AssessmentId"].as_str().unwrap_or_default();
                assert!(
                    acceptable.contains(&reported_id),
                    "case {case:?}: {entity_id} must be answered with its latest published \
                     assessment, one of {acceptable:?}, got {reported_id:?} in {summary:?}"
                );
                let result = summary["AssessmentResult"].as_str().unwrap_or_default();
                assert!(
                    !result.is_empty(),
                    "case {case:?}: an assessment this member reports has published its \
                     finding, so it carries an AssessmentResult, got {summary:?}"
                );
            }
        }

        assert_eq!(
            answer.list("/AssessmentSummaryList").len(),
            expected_total,
            "case {case:?}: the page carries nothing beyond the entities named, got {:?}",
            answer.body
        );
    }
}

/// Once an in-flight run has published, it becomes the entity's latest published
/// assessment and the page moves to it — the window the run opens is bounded by the run
/// and loses nothing.
#[tokio::test]
async fn a_finished_run_becomes_the_latest_published_assessment() {
    let router = emulator();
    let entity_id = product_with_delivery_option(&router).await;
    let produced = produced_assessment_of(&router, &entity_id).await;

    let started = start_assessment(&router, &entity_id).await;
    published(&router, &started).await;

    let answer = list_by_entity_ids(&router, &[entity_id.as_str()]).await;
    let reported = summaries_of_entity(&answer, &entity_id);
    assert_eq!(
        reported.len(),
        1,
        "the entity must be answered with one assessment, got {:?}",
        answer.body
    );
    let reported_id = reported[0]["AssessmentId"].as_str().unwrap_or_default();
    assert_eq!(
        reported_id, started,
        "the finished run is the entity's latest published assessment, not {produced:?}, \
         got {:?}",
        reported[0]
    );
    assert!(
        !reported[0]["AssessmentResult"]
            .as_str()
            .unwrap_or_default()
            .is_empty(),
        "the assessment reported carries the result it published, got {:?}",
        reported[0]
    );
}
