// SPDX-License-Identifier: CC0-1.0

//! The entity an assessment is still running over, as `StartChangeSet` answers it, end to end
//! over HTTP.
//!
//! RULE: an entity is in use while work this catalog runs over it is still in flight, of either
//! kind it runs — a change set targeting the entity, or an assessment of the entity — so a start
//! that would write that entity is refused `ResourceInUseException` (423), naming the entity and
//! the run that holds it, and writes nothing. `StartChangeSet` documents the change-set half
//! ("when a `ChangeSet` is running, all the entities targeted by the different changes are locked
//! until the change set has completed … If you try to start a change set containing a change
//! against an entity that is already locked, you will receive a `ResourceInUseException` error")
//! and `StartAssessment` is a run over ONE entity, which is why a second assessment of the same
//! entity is refused the same way: being in use is a property of the ENTITY, not of the operation
//! asking about it. Once the run that holds the entity has finished, the start is served and its
//! changes reach the entity.
//!
//! Both starts ask that one question at one point — where the entity the request names is
//! resolved, before the catalog is read — so the last test here pins it for `StartAssessment` too:
//! an entity under assessment is in use whatever framework the start names.
//!
//! The rows differ along what the rule generalises over: the change type the refused change
//! carries, the entity type (and so the framework the assessment names), which published form the
//! change names the entity through (an id, or an id at a revision), where in the change set the
//! change naming the entity sits, the change set's `Intent`, and what the start itself carries
//! beside its changes (a name, tags, a client request token). The complementary rows hold the
//! other side of the rule: an entity no assessment runs over is startable while another entity's
//! assessment runs, and the start held off is served once the run has finished.
//!
//! Every assertion goes through the router, so each case exercises routing, deserialization, the
//! handler, the persisted state and serialization — the same path a client takes. Nothing seeds
//! the store: the entities are the ones the change sets started here created.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_marketplacecatalog_awsmpseymour::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The catalog every operation's `Catalog` member documents as its fixed value.
const CATALOG: &str = "AWSMarketplace";

/// A SigV4 credential scope naming this service's signing name (`aws-marketplace`), which is what
/// routes a request here.
const SIGNED_FOR_EU_WEST_1: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEXAMPLE/20260101/eu-west-1/aws-marketplace/aws4_request, \
     SignedHeaders=host, Signature=abc";

/// The restJson1 document media type: `application/json`, for answers and refusals alike.
const JSON: &str = "application/json";

/// How long a poll waits for a condition the clock owes before giving up: far longer than any span
/// this service schedules, so a loaded host waits rather than failing.
const POLL_DEADLINE: Duration = Duration::from_secs(120);

/// How long a poll waits between looks.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// One emulator: a router carrying only this service, over one shared engine.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(engine));
    router
}

/// What the emulator answered: the status, the JSON body and the headers a restJson1 client reads
/// a media type and an error code from.
struct Answer {
    status: u16,
    body: Value,
    content_type: String,
    errortype: String,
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

    /// The fault message, however the envelope spells the member.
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

async fn call(router: &MultiServiceRouter, method: &str, uri: &str, body: Option<Value>) -> Answer {
    let payload = body.map(|value| value.to_string()).unwrap_or_default();
    let mut builder = ::http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", "catalog.marketplace.eu-west-1.amazonaws.com")
        .header("authorization", SIGNED_FOR_EU_WEST_1);
    if !payload.is_empty() {
        builder = builder.header("content-type", JSON);
    }
    let request = builder
        .body(Bytes::from(payload))
        .expect("the test request is well formed");

    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let header = |name: &str| {
        response
            .headers()
            .get(name)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_string()
    };
    let content_type = header("content-type");
    let errortype = header("x-amzn-errortype");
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
    Answer {
        status,
        body,
        content_type,
        errortype,
    }
}

/// One delivery option's details, in the form a change submits them: the delivery form's own
/// members wrapped in the member naming that form.
fn delivery_option(form: &str, details: Value) -> Value {
    json!({"Details": {form: details}})
}

/// An AMI delivery option whose login user is `user_name`, with every other member a satisfied
/// control reads.
fn ami_option(user_name: &str) -> Value {
    delivery_option(
        "AmiDeliveryOptionDetails",
        json!({
            "AmiSource": {
                "AmiId": "ami-0abcdef1234567890",
                "AccessRoleArn": "arn:aws:iam::123456789012:role/MarketplaceScan",
                "UserName": user_name,
            },
            "SecurityGroups": [{
                "IpProtocol": "tcp",
                "IpRanges": ["10.0.0.0/16"],
                "FromPort": 22,
                "ToPort": 22,
            }],
            "UsageInstructions": "Connect over SSH and run /opt/product/start.",
        }),
    )
}

/// A container delivery option delivering the one image reference `image`.
fn container_option(image: &str) -> Value {
    delivery_option(
        "EcrDeliveryOptionDetails",
        json!({
            "ContainerImages": [image],
            "UsageInstructions": "helm install product ./chart",
        }),
    )
}

/// The delivery option an entity of `entity_type` is created with: the form the framework that
/// assesses that product type reads (`smithy_query(query="shape", shape="FrameworkSummary")` pairs
/// each framework with the delivery form it summarises).
fn option_for(entity_type: &str) -> Value {
    match entity_type {
        "ContainerProduct" => container_option("registry.example/product@sha256:abc"),
        _ => ami_option("ec2-user"),
    }
}

/// The details of a change that submits `option` as the product's delivery option.
fn version_with(option: Value) -> Value {
    json!({
        "Version": {"VersionTitle": "1.0", "ReleaseNotes": "a release"},
        "DeliveryOptions": [option],
    })
}

/// One change: a change type, the entity type it acts under, the identifier it names (none for a
/// change that creates an entity of its own) and the details it submits.
fn change(change_type: &str, entity_type: &str, identifier: Option<&str>, details: Value) -> Value {
    let mut entity = json!({"Type": format!("{entity_type}@1.0")});
    if let Some(identifier) = identifier {
        entity["Identifier"] = json!(identifier);
    }
    json!({
        "ChangeType": change_type,
        "Entity": entity,
        "DetailsDocument": details,
    })
}

/// `POST /StartChangeSet` with `changes` as the whole `ChangeSet`, under `intent` when one is
/// named, with `extra`'s members merged into the request.
async fn start_change_set(
    router: &MultiServiceRouter,
    changes: Value,
    intent: Option<&str>,
    extra: Value,
) -> Answer {
    let mut request = json!({"Catalog": CATALOG, "ChangeSet": changes});
    if let Some(intent) = intent {
        request["Intent"] = json!(intent);
    }
    if let (Value::Object(into), Value::Object(members)) = (&mut request, extra) {
        for (key, value) in members {
            into.insert(key, value);
        }
    }
    call(router, "POST", "/StartChangeSet", Some(request)).await
}

/// Start `changes` and answer the change set id, failing the case if the start was refused.
async fn started_change_set(router: &MultiServiceRouter, case: &str, changes: Value) -> String {
    let started = start_change_set(router, changes, None, json!({})).await;
    assert_eq!(
        started.status, 200,
        "case {case:?}: the change set must be started, got {} with {:?}",
        started.status, started.body
    );
    started.text("/ChangeSetId")
}

/// The `ChangeSetSummaryListItem`s `ListChangeSets` reports, newest first — the documented place a
/// caller reads what change sets this catalog holds.
async fn change_sets(router: &MultiServiceRouter, case: &str) -> Vec<Value> {
    let listed = call(
        router,
        "POST",
        "/ListChangeSets",
        Some(json!({"Catalog": CATALOG, "MaxResults": 20})),
    )
    .await;
    assert_eq!(
        listed.status, 200,
        "case {case:?}: listing the change sets must answer 200, got {} with {:?}",
        listed.status, listed.body
    );
    listed.list("/ChangeSetSummaryList")
}

/// The ids of the change sets this catalog holds, sorted so two reads compare as sets.
async fn change_set_ids(router: &MultiServiceRouter, case: &str) -> Vec<String> {
    let mut ids: Vec<String> = change_sets(router, case)
        .await
        .iter()
        .map(|item| item["ChangeSetId"].as_str().unwrap_or_default().to_string())
        .collect();
    ids.sort();
    ids
}

/// Wait for `change_set_id` to have SUCCEEDED and answer the entity ids it held.
async fn succeeded_change_set(
    router: &MultiServiceRouter,
    case: &str,
    change_set_id: &str,
) -> Vec<String> {
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let item = change_sets(router, case)
            .await
            .into_iter()
            .find(|item| item["ChangeSetId"].as_str() == Some(change_set_id))
            .unwrap_or_else(|| {
                panic!("case {case:?}: the change set {change_set_id} must be listed")
            });
        let status = item["Status"].as_str().unwrap_or_default().to_string();
        if status == "SUCCEEDED" {
            return item["EntityIdList"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .iter()
                .map(|id| id.as_str().unwrap_or_default().to_string())
                .collect();
        }
        assert!(
            status != "FAILED" && Instant::now() < deadline,
            "case {case:?}: the change set {change_set_id} must succeed, got {status:?} with \
             {item:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Create one entity of `entity_type` carrying the delivery option its framework reads, waiting
/// for the change set that creates it to succeed so the entity is held and nothing holds it.
async fn created_entity(router: &MultiServiceRouter, case: &str, entity_type: &str) -> String {
    let creator = started_change_set(
        router,
        case,
        json!([change(
            "CreateProduct",
            entity_type,
            None,
            version_with(option_for(entity_type))
        )]),
    )
    .await;
    let held = succeeded_change_set(router, case, &creator).await;
    assert_eq!(
        held.len(),
        1,
        "case {case:?}: the change set {creator} must have created one entity, got {held:?}"
    );
    held[0].clone()
}

/// `POST /StartAssessment` of `entity_id` against `framework`, however it answers.
async fn try_start_assessment(
    router: &MultiServiceRouter,
    entity_id: &str,
    framework: &str,
) -> Answer {
    call(
        router,
        "POST",
        "/StartAssessment",
        Some(json!({
            "Catalog": CATALOG,
            "EntityId": entity_id,
            "FrameworkId": framework,
        })),
    )
    .await
}

/// `POST /StartAssessment` of `entity_id` against `framework`, answering the id of the assessment
/// it started and failing the case if the start was refused.
async fn started_assessment(
    router: &MultiServiceRouter,
    case: &str,
    entity_id: &str,
    framework: &str,
) -> String {
    let started = try_start_assessment(router, entity_id, framework).await;
    assert_eq!(
        started.status, 200,
        "case {case:?}: an assessment of the free entity {entity_id} must be started, got {} with \
         {:?}",
        started.status, started.body
    );
    let id = started.text("/AssessmentId");
    assert!(
        !id.is_empty(),
        "case {case:?}: the start must answer the id of the assessment it started, got {:?}",
        started.body
    );
    id
}

/// Wait for the assessment `assessment_id` to have finished: `DescribeAssessment` reports an
/// `AssessmentResult` only once its run has.
async fn finished_assessment(router: &MultiServiceRouter, case: &str, assessment_id: &str) {
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let answer = call(
            router,
            "POST",
            "/DescribeAssessment",
            Some(json!({"Catalog": CATALOG, "AssessmentIdentifier": assessment_id})),
        )
        .await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: describing the assessment {assessment_id} must answer 200, got {} with \
             {:?}",
            answer.status, answer.body
        );
        if !answer.text("/AssessmentResult").is_empty() {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the assessment {assessment_id} must finish and report a result, got \
             {:?}",
            answer.body
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// What `DescribeEntity` reports for `entity_id`: the details document it holds and the revision
/// it is at, which is what a change applied to it would move.
async fn described_entity(
    router: &MultiServiceRouter,
    case: &str,
    entity_id: &str,
) -> (Value, String) {
    let described = call(
        router,
        "GET",
        &format!("/DescribeEntity?catalog={CATALOG}&entityId={entity_id}"),
        None,
    )
    .await;
    assert_eq!(
        described.status, 200,
        "case {case:?}: the entity {entity_id} must be readable, got {} with {:?}",
        described.status, described.body
    );
    let details = described
        .body
        .pointer("/DetailsDocument")
        .cloned()
        .unwrap_or(Value::Null);
    (details, described.text("/EntityIdentifier"))
}

/// Which published form the refused change names the assessed entity through.
#[derive(Clone, Copy, Debug)]
enum Named {
    /// The entity id alone.
    ById,
    /// The entity id at a revision (`<id>@<revision>`), the second form `Entity$Identifier`
    /// publishes.
    AtRevision(u32),
}

/// One row of the table the rule is asserted over.
#[derive(Clone, Debug)]
struct Case {
    /// What the row is, named in every assertion.
    name: &'static str,
    /// The entity type the change acts under. Source: `smithy_query(query="shape",
    /// shape="Entity")` leaves `Entity$Type` a string and points at the per-product reference
    /// pages for the values; these are types this catalog serves.
    entity_type: &'static str,
    /// The framework the assessment names — the one this catalog assesses that product type
    /// against.
    framework: &'static str,
    /// The change type the refused change carries, one of the set `StartChangeSet` accepts
    /// ("single string values that describe your intention for the change").
    change_type: &'static str,
    /// How the refused change names the assessed entity.
    named: Named,
    /// The details that change submits.
    details: Value,
    /// Whether a change creating an entity of its own precedes it, so the change naming the
    /// assessed entity is not the first of the set.
    leading_create: bool,
    /// The change set's `Intent`, or `None` for the default (`APPLY`): the entity is in use
    /// whatever the change set intends to write, since a validation has to reach the verdict
    /// applying the same request reaches.
    intent: Option<&'static str>,
    /// What the start carries beside its catalog and its changes.
    extra: Value,
}

/// RULE: while an assessment of an entity is still running, a change set whose change names that
/// entity is refused 423 `ResourceInUseException` naming the entity and the assessment holding it,
/// and starts nothing.
#[tokio::test]
async fn a_change_set_against_an_entity_under_assessment_is_refused_as_in_use() {
    let rows = vec![
        Case {
            name: "an update of the entity, named by its id",
            entity_type: "AmiProduct",
            framework: "AMISecurity",
            change_type: "UpdateInformation",
            named: Named::ById,
            details: json!({"ProductTitle": "renamed while assessed"}),
            leading_create: false,
            intent: None,
            extra: json!({}),
        },
        Case {
            name: "a delivery option added to the entity, named at a revision",
            entity_type: "AmiProduct",
            framework: "AMISecurity",
            change_type: "AddDeliveryOptions",
            named: Named::AtRevision(1),
            details: version_with(ami_option("ec2-user")),
            leading_create: false,
            intent: None,
            extra: json!({}),
        },
        Case {
            name: "a container entity the change set updates",
            entity_type: "ContainerProduct",
            framework: "ContainerSecurity",
            change_type: "UpdateInformation",
            named: Named::ById,
            details: json!({"ProductTitle": "renamed while assessed"}),
            leading_create: false,
            intent: None,
            extra: json!({}),
        },
        Case {
            name: "the change naming the assessed entity is the second of the set",
            entity_type: "AmiProduct",
            framework: "AMISecurity",
            change_type: "ReleaseProduct",
            named: Named::ById,
            details: json!({"ProductTitle": "released while assessed"}),
            leading_create: true,
            intent: None,
            extra: json!({}),
        },
        Case {
            name: "a change set that intends only to validate",
            entity_type: "AmiProduct",
            framework: "AMISecurity",
            change_type: "UpdateInformation",
            named: Named::ById,
            details: json!({"ProductTitle": "validated while assessed"}),
            leading_create: false,
            intent: Some("VALIDATE"),
            extra: json!({}),
        },
        Case {
            name: "a change set carrying a name, tags and a client request token",
            entity_type: "AmiProduct",
            framework: "AMISecurity",
            change_type: "RestrictDeliveryOptions",
            named: Named::ById,
            details: version_with(ami_option("ec2-user")),
            leading_create: false,
            intent: None,
            extra: json!({
                "ChangeSetName": "started-against-an-assessed-entity",
                "ChangeSetTags": [{"Key": "owner", "Value": "the test"}],
                "ClientRequestToken": "in-use-under-assessment-1",
            }),
        },
    ];

    for case in rows {
        // Each row runs on its own emulator, so the run it measures is its own assessment's and
        // the attempt lands inside that run however many rows ran before it.
        let router = emulator();
        let name = case.name;
        let entity_id = created_entity(&router, name, case.entity_type).await;

        // Everything the row needs before the window opens, so the refused start is the first call
        // after the assessment starts.
        let before_ids = change_set_ids(&router, name).await;
        let before_entity = described_entity(&router, name, &entity_id).await;
        let assessment = started_assessment(&router, name, &entity_id, case.framework).await;

        let identifier = match case.named {
            Named::ById => entity_id.clone(),
            Named::AtRevision(revision) => format!("{entity_id}@{revision}"),
        };
        let mut changes = Vec::new();
        if case.leading_create {
            changes.push(change(
                "CreateProduct",
                case.entity_type,
                None,
                version_with(option_for(case.entity_type)),
            ));
        }
        changes.push(change(
            case.change_type,
            case.entity_type,
            Some(&identifier),
            case.details.clone(),
        ));

        let refused =
            start_change_set(&router, json!(changes), case.intent, case.extra.clone()).await;
        assert_eq!(
            (
                refused.status,
                refused.error_code(),
                refused.content_type.as_str(),
                refused.errortype.as_str(),
            ),
            (423, "ResourceInUseException", JSON, "ResourceInUseException"),
            "case {name:?}: a change set against the entity {entity_id} the assessment \
             {assessment} is running over must be refused 423 ResourceInUseException as \
             application/json, got {} {:?} with {:?}",
            refused.status,
            refused.error_code(),
            refused.body
        );
        let message = refused.message();
        assert!(
            message.contains(&entity_id) && message.contains(&assessment),
            "case {name:?}: the refusal must name the entity in use {entity_id:?} and the \
             assessment {assessment:?} holding it, got {message:?}"
        );
        assert!(
            refused.text("/ChangeSetId").is_empty() && refused.text("/ChangeSetArn").is_empty(),
            "case {name:?}: the refused start must name no change set, got {:?}",
            refused.body
        );

        // The refused start left nothing behind: no change set of its own, and an entity whose
        // details and revision are the ones it carried before the attempt.
        let after_ids = change_set_ids(&router, name).await;
        assert_eq!(
            after_ids, before_ids,
            "case {name:?}: the refused start must have started no change set, got {after_ids:?} \
             beside the {before_ids:?} the catalog already held"
        );
        let after_entity = described_entity(&router, name, &entity_id).await;
        assert_eq!(
            after_entity, before_entity,
            "case {name:?}: the refused start must have rewritten nothing of the entity \
             {entity_id}, got {after_entity:?} where it held {before_entity:?}"
        );
    }
}

/// RULE, the end of the hold: once the assessment run has finished the entity is free, so the
/// change set then started is served and its changes reach the entity.
#[tokio::test]
async fn a_change_set_is_served_once_the_assessment_run_has_finished() {
    for (case, entity_type, framework, title) in [
        (
            "an AMI product the framework assessed",
            "AmiProduct",
            "AMISecurity",
            "renamed after the run",
        ),
        (
            "a container product the framework assessed",
            "ContainerProduct",
            "ContainerSecurity",
            "renamed after the container run",
        ),
    ] {
        let router = emulator();
        let entity_id = created_entity(&router, case, entity_type).await;
        let (created_details, _) = described_entity(&router, case, &entity_id).await;
        let assessment = started_assessment(&router, case, &entity_id, framework).await;

        let changes = json!([change(
            "UpdateInformation",
            entity_type,
            Some(&entity_id),
            json!({"ProductTitle": title})
        )]);
        let refused = start_change_set(&router, changes.clone(), None, json!({})).await;
        assert_eq!(
            (refused.status, refused.error_code()),
            (423, "ResourceInUseException"),
            "case {case:?}: while the assessment {assessment} runs the entity {entity_id} is in \
             use, got {} {:?} with {:?}",
            refused.status,
            refused.error_code(),
            refused.body
        );

        finished_assessment(&router, case, &assessment).await;

        let served = start_change_set(&router, changes, None, json!({})).await;
        assert_eq!(
            served.status, 200,
            "case {case:?}: once the assessment {assessment} has finished, a change set against \
             {entity_id} must be served, got {} with {:?}",
            served.status, served.body
        );
        let change_set_id = served.text("/ChangeSetId");
        let held = succeeded_change_set(&router, case, &change_set_id).await;
        assert!(
            held.contains(&entity_id),
            "case {case:?}: the change set {change_set_id} must have held the entity {entity_id}, \
             got {held:?}"
        );

        // The change reached the entity: the title it submitted is the one the catalog now holds,
        // read back through `DescribeEntity`.
        let (details, _) = described_entity(&router, case, &entity_id).await;
        assert_eq!(
            details.get("ProductTitle").cloned().unwrap_or(Value::Null),
            json!(title),
            "case {case:?}: the change set served after the run must have rewritten the title of \
             {entity_id}, got {details:?} where it held {created_details:?}"
        );
    }
}

/// RULE, the other side of it: the hold covers the entity the assessment runs OVER and nothing
/// else, so a change set against an entity no assessment runs over is served while another
/// entity's assessment runs — and so is one that creates an entity of its own.
#[tokio::test]
async fn a_change_set_against_an_entity_no_assessment_runs_over_is_served() {
    let case = "an entity beside the assessed one";
    let router = emulator();

    let assessed = created_entity(&router, case, "AmiProduct").await;
    let untouched = created_entity(&router, case, "AmiProduct").await;
    let assessment = started_assessment(&router, case, &assessed, "AMISecurity").await;

    // The entity the assessment does NOT run over is startable while that run lasts.
    let served = start_change_set(
        &router,
        json!([change(
            "UpdateInformation",
            "AmiProduct",
            Some(&untouched),
            json!({"ProductTitle": "beside the assessed entity"})
        )]),
        None,
        json!({}),
    )
    .await;
    assert_eq!(
        served.status, 200,
        "case {case:?}: a change set against {untouched}, which the assessment {assessment} does \
         not run over, must be served while that run lasts, got {} with {:?}",
        served.status, served.body
    );

    // So is a change set creating an entity of its own: the id it reserves is one no assessment
    // can name.
    let creating = start_change_set(
        &router,
        json!([change(
            "CreateProduct",
            "AmiProduct",
            None,
            version_with(ami_option("ec2-user"))
        )]),
        None,
        json!({}),
    )
    .await;
    assert_eq!(
        creating.status, 200,
        "case {case:?}: a change set creating an entity of its own must be served while the \
         assessment {assessment} runs, got {} with {:?}",
        creating.status, creating.body
    );

    // And the entity under assessment is in use in the same store, so the two answers differ by
    // the entity named and nothing else.
    let refused = start_change_set(
        &router,
        json!([change(
            "UpdateInformation",
            "AmiProduct",
            Some(&assessed),
            json!({"ProductTitle": "the assessed entity"})
        )]),
        None,
        json!({}),
    )
    .await;
    assert_eq!(
        (refused.status, refused.error_code()),
        (423, "ResourceInUseException"),
        "case {case:?}: a change set against the assessed entity {assessed} must be refused 423 \
         ResourceInUseException, got {} {:?} with {:?}",
        refused.status,
        refused.error_code(),
        refused.body
    );

    // An id no run holds and no entity answers is absent, not in use.
    for (missing_case, missing) in [
        (
            "an id in the minted form that was never minted",
            "ent-ffffffffffff",
        ),
        ("an id of another shape entirely", "no-such-entity"),
    ] {
        let absent = start_change_set(
            &router,
            json!([change(
                "UpdateInformation",
                "AmiProduct",
                Some(missing),
                json!({"ProductTitle": "nothing holds it"})
            )]),
            None,
            json!({}),
        )
        .await;
        assert_eq!(
            (absent.status, absent.error_code()),
            (404, "ResourceNotFoundException"),
            "case {missing_case:?}: a change set against {missing} must be refused 404 \
             ResourceNotFoundException, got {} {:?} with {:?}",
            absent.status,
            absent.error_code(),
            absent.body
        );
    }

    let _ = succeeded_change_set(&router, case, &served.text("/ChangeSetId")).await;
}

/// RULE, asked at one point for both starts: the entity is in use before the request's framework
/// pairing is judged, so `StartAssessment` of an entity already under assessment is refused 423
/// `ResourceInUseException` naming the run that holds it whichever framework the start names — the
/// one that assesses that product type, or the one that assesses another.
#[tokio::test]
async fn an_entity_under_assessment_is_in_use_whichever_framework_the_start_names() {
    let case = "an entity already under assessment";
    let router = emulator();
    let entity_id = created_entity(&router, case, "AmiProduct").await;
    let assessment = started_assessment(&router, case, &entity_id, "AMISecurity").await;

    // The frameworks this catalog publishes (`smithy_query(query="shape",
    // shape="FrameworkSummary")` names one member per framework): the one that assesses this
    // entity's type, and the one that assesses the other product type.
    for (row, framework) in [
        (
            "the framework that assesses this entity's type",
            "AMISecurity",
        ),
        (
            "a framework that assesses another product type",
            "ContainerSecurity",
        ),
    ] {
        let refused = try_start_assessment(&router, &entity_id, framework).await;
        assert_eq!(
            (refused.status, refused.error_code()),
            (423, "ResourceInUseException"),
            "case {row:?}: a start against the entity {entity_id} the assessment {assessment} is \
             running over must be refused 423 ResourceInUseException, got {} {:?} with {:?}",
            refused.status,
            refused.error_code(),
            refused.body
        );
        let message = refused.message();
        assert!(
            message.contains(&entity_id) && message.contains(&assessment),
            "case {row:?}: the refusal must name the entity in use {entity_id:?} and the \
             assessment {assessment:?} holding it, got {message:?}"
        );
        assert!(
            refused.text("/AssessmentId").is_empty(),
            "case {row:?}: the refused start must name no assessment, got {:?}",
            refused.body
        );
    }

    // The framework pairing is judged again once the entity is free, so the refusal above is the
    // entity being in use and not the pairing being wrong.
    finished_assessment(&router, case, &assessment).await;
    let mismatched = try_start_assessment(&router, &entity_id, "ContainerSecurity").await;
    assert_eq!(
        (mismatched.status, mismatched.error_code()),
        (422, "ValidationException"),
        "case {case:?}: once no run holds {entity_id}, a framework that does not assess its type \
         must be refused 422 ValidationException, got {} {:?} with {:?}",
        mismatched.status,
        mismatched.error_code(),
        mismatched.body
    );
}
