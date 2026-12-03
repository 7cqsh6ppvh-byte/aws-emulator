// SPDX-License-Identifier: CC0-1.0

//! The REACH of the entity lock a running change set holds, as `StartAssessment` answers it, end
//! to end over HTTP.
//!
//! RULE: a running change set locks EVERY entity id its changes target — "when a `ChangeSet` is
//! running, all the entities targeted by the different changes are locked until the change set
//! has completed (either succeeded, cancelled, or failed)" — so an assessment of ANY of the ids
//! that holder reports in `ChangeSetSummaryListItem$EntityIdList` is refused
//! `ResourceInUseException` (423) naming that entity and that holder, the id of an entity the
//! holder is still CREATING included: such an id names an entity being worked on, not a missing
//! one, so the lock is answered in preference to the absence refusal the catalog would otherwise
//! give an id it holds no entity for. A refused start records nothing, so the `ClientToken` it
//! carried is still free to name the assessment started once the lock is gone.
//!
//! The rows differ along what the rule generalises over: how MANY entities one holder targets,
//! how each of those ids came to be held (reserved for an entity the holder is creating, or
//! carried by one the catalog already holds), the change type each target carries, and the
//! product type — and so the framework — of each. The existing lock suites cover a holder of a
//! single change; these cover the plural the rule is stated in.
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

/// A SigV4 credential scope naming this service's signing name (`aws-marketplace`), which is
/// what routes a request here.
const SIGNED_FOR_EU_WEST_1: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEXAMPLE/20260101/eu-west-1/aws-marketplace/aws4_request, \
     SignedHeaders=host, Signature=abc";

/// The restJson1 document media type: `application/json`, for answers and refusals alike.
const JSON: &str = "application/json";

/// How long a poll waits for a condition the clock owes before giving up: far longer than any
/// span this service schedules, so a loaded host waits rather than failing.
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

/// The delivery option a change submits for a product of `entity_type`, with every member a
/// satisfied control of that product's framework reads.
fn option_for(entity_type: &str) -> Value {
    match entity_type {
        "ContainerProduct" => json!({"Details": {"EcrDeliveryOptionDetails": {
            "ContainerImages": ["registry.example/product@sha256:abc"],
            "UsageInstructions": "helm install product ./chart",
        }}}),
        _ => json!({"Details": {"AmiDeliveryOptionDetails": {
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
        }}}),
    }
}

/// The framework this catalog assesses a product of `entity_type` against. Source: the model
/// pairs each framework with the delivery form it summarises
/// (`smithy_query(query="shape", shape="FrameworkSummary")` — `AMISecuritySummary` for an AMI
/// product's delivery option, `ContainerSecuritySummary` for a container product's).
fn framework_for(entity_type: &str) -> &'static str {
    match entity_type {
        "ContainerProduct" => "ContainerSecurity",
        _ => "AMISecurity",
    }
}

/// The details of a change that submits the delivery option of `entity_type` as the product's.
fn version_for(entity_type: &str) -> Value {
    json!({
        "Version": {"VersionTitle": "1.0", "ReleaseNotes": "a release"},
        "DeliveryOptions": [option_for(entity_type)],
    })
}

/// One change: a change type, the entity type it acts under, the identifier it names (none for a
/// change that creates an entity of its own) and the details it submits.
fn change(change_type: &str, entity_type: &str, identifier: Option<&str>) -> Value {
    let mut entity = json!({"Type": format!("{entity_type}@1.0")});
    if let Some(identifier) = identifier {
        entity["Identifier"] = json!(identifier);
    }
    json!({
        "ChangeType": change_type,
        "Entity": entity,
        "DetailsDocument": version_for(entity_type),
    })
}

/// Start `changes` as one change set and answer its id, failing the case if the start was refused.
async fn started_holder(router: &MultiServiceRouter, case: &str, changes: Value) -> String {
    let started = call(
        router,
        "POST",
        "/StartChangeSet",
        Some(json!({"Catalog": CATALOG, "ChangeSet": changes})),
    )
    .await;
    assert_eq!(
        started.status, 200,
        "case {case:?}: the holding change set must be started, got {} with {:?}",
        started.status, started.body
    );
    started.text("/ChangeSetId")
}

/// The `ChangeSetSummaryListItem` `ListChangeSets` reports for `change_set_id`.
async fn summary(router: &MultiServiceRouter, case: &str, change_set_id: &str) -> Value {
    let listed = call(
        router,
        "POST",
        "/ListChangeSets",
        Some(json!({"Catalog": CATALOG, "MaxResults": 20})),
    )
    .await;
    listed
        .list("/ChangeSetSummaryList")
        .into_iter()
        .find(|item| item["ChangeSetId"].as_str() == Some(change_set_id))
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: the change set {change_set_id} must be listed, got {:?}",
                listed.body
            )
        })
}

/// The entity ids a change set holds, as `ChangeSetSummaryListItem$EntityIdList` reports them —
/// "the entities this change set acts on, in submission order", and the documented place a caller
/// reads the id of an entity still being created.
async fn held_entity_ids(router: &MultiServiceRouter, case: &str, change_set_id: &str) -> Vec<String> {
    let item = summary(router, case, change_set_id).await;
    let ids: Vec<String> = item["EntityIdList"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|id| id.as_str().unwrap_or_default().to_string())
        .collect();
    assert!(
        !ids.is_empty(),
        "case {case:?}: the change set {change_set_id} must report the entity ids it holds, got \
         {item:?}"
    );
    ids
}

/// Wait for `change_set_id` to have COMPLETED — the condition the lock's end follows from — and
/// answer the entity ids it held.
async fn completed_holder(router: &MultiServiceRouter, case: &str, change_set_id: &str) -> Vec<String> {
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let item = summary(router, case, change_set_id).await;
        let status = item["Status"].as_str().unwrap_or_default().to_string();
        if status == "SUCCEEDED" {
            return held_entity_ids(router, case, change_set_id).await;
        }
        assert!(
            status != "FAILED" && Instant::now() < deadline,
            "case {case:?}: the change set {change_set_id} must succeed, got {status:?} with \
             {item:?}"
        );
        std::thread::sleep(POLL_INTERVAL);
    }
}

/// Create one entity of `entity_type`, waiting for the change set that creates it to succeed so
/// the entity is held and nothing locks it.
async fn created_entity(router: &MultiServiceRouter, case: &str, entity_type: &str) -> String {
    let holder = started_holder(
        router,
        case,
        json!([change("AddDeliveryOptions", entity_type, None)]),
    )
    .await;
    completed_holder(router, case, &holder).await[0].clone()
}

/// `POST /StartAssessment` of `entity_id` against `framework`, with `extra`'s members merged in.
async fn try_start_assessment(
    router: &MultiServiceRouter,
    entity_id: &str,
    framework: &str,
    extra: Value,
) -> Answer {
    let mut request = json!({
        "Catalog": CATALOG,
        "EntityId": entity_id,
        "FrameworkId": framework,
    });
    if let (Value::Object(into), Value::Object(members)) = (&mut request, extra) {
        for (key, value) in members {
            into.insert(key, value);
        }
    }
    call(router, "POST", "/StartAssessment", Some(request)).await
}

/// The `(AssessmentId, AssessmentTargetSummary$ChangeSetId)` pairs this catalog holds for
/// `entity_id`: an assessment a change set PRODUCED names the change set that submitted it, and
/// one a start produced names none — which is how a case tells what a refused start left behind.
async fn assessments_of(router: &MultiServiceRouter, case: &str, entity_id: &str) -> Vec<(String, String)> {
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
        "case {case:?}: listing the assessments of {entity_id} must answer 200, got {} with {:?}",
        listed.status, listed.body
    );
    listed
        .list("/AssessmentSummaryList")
        .iter()
        .map(|item| {
            (
                item["AssessmentId"].as_str().unwrap_or_default().to_string(),
                item.pointer("/AssessmentTargetSummary/ChangeSetId")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
            )
        })
        .collect()
}

/// How one of the holder's targets came to be held.
#[derive(Clone, Copy, Debug)]
enum Target {
    /// The holder creates the entity under this type, so the id it holds is reserved and no
    /// entity answers it until the holder succeeds.
    Reserved(&'static str),
    /// The holder changes an entity of this type the catalog already holds, under this change
    /// type.
    Held(&'static str, &'static str),
}

impl Target {
    /// The product type the target is of, which decides the framework an assessment of it names.
    fn entity_type(self) -> &'static str {
        match self {
            Self::Reserved(entity_type) => entity_type,
            Self::Held(entity_type, _) => entity_type,
        }
    }

    /// The change type the holder carries for this target.
    fn change_type(self) -> &'static str {
        match self {
            Self::Reserved(_) => "CreateProduct",
            Self::Held(_, change_type) => change_type,
        }
    }
}

/// One row of the table the lock's reach is asserted over: the targets of ONE holder.
#[derive(Clone, Debug)]
struct Case {
    /// What the row is, named in every assertion.
    name: &'static str,
    /// The entities that holder's changes target, in submission order.
    targets: &'static [Target],
}

/// RULE: a running change set locks every entity id its changes target, so an assessment of each
/// of the ids it reports is refused 423 `ResourceInUseException` naming that entity and that
/// holder — an id reserved for an entity still being created included — and starts nothing.
#[tokio::test]
async fn every_entity_a_running_change_set_targets_is_refused_as_in_use() {
    let rows = vec![
        Case {
            name: "one holder creating two products of different types",
            targets: &[Target::Reserved("AmiProduct"), Target::Reserved("ContainerProduct")],
        },
        Case {
            name: "one holder creating one product beside one it changes",
            targets: &[
                Target::Held("AmiProduct", "AddDeliveryOptions"),
                Target::Reserved("ContainerProduct"),
            ],
        },
        Case {
            name: "one holder changing three products it found",
            targets: &[
                Target::Held("AmiProduct", "AddDeliveryOptions"),
                Target::Held("ContainerProduct", "UpdateInformation"),
                Target::Held("AmiProduct", "RestrictDeliveryOptions"),
            ],
        },
    ];

    for case in rows {
        // Each row runs on its own emulator, so the lock it measures is its own holder's and the
        // attempts land inside that holder's run however many rows ran before it.
        let router = emulator();
        let name = case.name;

        // Everything the row needs before the lock window opens: the entities the holder will
        // CHANGE are created first, so the only calls inside the window are the refused starts.
        let mut existing: Vec<Option<String>> = Vec::with_capacity(case.targets.len());
        for target in case.targets {
            existing.push(match target {
                Target::Reserved(_) => None,
                Target::Held(entity_type, _) => {
                    Some(created_entity(&router, name, entity_type).await)
                }
            });
        }
        let changes: Vec<Value> = case
            .targets
            .iter()
            .zip(existing.iter())
            .map(|(target, identifier)| {
                change(
                    target.change_type(),
                    target.entity_type(),
                    identifier.as_deref(),
                )
            })
            .collect();

        let holder_id = started_holder(&router, name, json!(changes)).await;
        let held = held_entity_ids(&router, name, &holder_id).await;
        assert_eq!(
            held.len(),
            case.targets.len(),
            "case {name:?}: the holder {holder_id} must hold one id per target, got {held:?}"
        );

        for (index, target) in case.targets.iter().enumerate() {
            // `EntityIdList` is the entities the change set acts on in submission order, so the
            // id at this index is this target's — and for a target the catalog already held, it
            // is that entity's own id.
            let entity_id = held[index].clone();
            if let Some(created) = existing[index].as_deref() {
                assert_eq!(
                    entity_id, created,
                    "case {name:?}: the holder must hold the entity {created} this row created at \
                     index {index}, got {held:?}"
                );
            }

            let framework = framework_for(target.entity_type());
            let refused = try_start_assessment(&router, &entity_id, framework, json!({})).await;
            assert_eq!(
                (
                    refused.status,
                    refused.error_code(),
                    refused.content_type.as_str(),
                    refused.errortype.as_str(),
                ),
                (423, "ResourceInUseException", JSON, "ResourceInUseException"),
                "case {name:?}: an assessment of the entity {entity_id} ({target:?}) the change \
                 set {holder_id} holds must be refused 423 ResourceInUseException as \
                 application/json, got {} {:?} with {:?}",
                refused.status,
                refused.error_code(),
                refused.body
            );
            let message = refused.message();
            assert!(
                message.contains(&entity_id) && message.contains(&holder_id),
                "case {name:?}: the refusal for {target:?} must name the locked entity \
                 {entity_id:?} and the change set {holder_id:?} holding it, got {message:?}"
            );
            assert!(
                refused.text("/AssessmentId").is_empty(),
                "case {name:?}: the refused start of {entity_id} must name no assessment, got {:?}",
                refused.body
            );
        }

        // Once the holder has completed it still reports the same ids, and every assessment the
        // catalog holds of each of them is one the HOLDER produced — so the refused starts
        // recorded nothing.
        let completed = completed_holder(&router, name, &holder_id).await;
        assert_eq!(
            completed, held,
            "case {name:?}: the completed holder {holder_id} must report the ids it held, got \
             {completed:?}"
        );
        for entity_id in &completed {
            let assessments = assessments_of(&router, name, entity_id).await;
            let started: Vec<&(String, String)> = assessments
                .iter()
                .filter(|(_, change_set_id)| change_set_id.is_empty())
                .collect();
            assert!(
                started.is_empty(),
                "case {name:?}: no assessment of {entity_id} may have been started while the \
                 change set {holder_id} held it, got {started:?} among {assessments:?}"
            );
        }
    }
}

/// RULE, the part of it about what a refusal records: a start the lock refused stored no
/// assessment, so the `ClientToken` it carried is unused — once the holder has completed, the
/// same token starts an assessment and from then on names that one.
#[tokio::test]
async fn a_start_the_lock_refused_leaves_its_client_token_unused() {
    let case = "the client token a refused start carried";
    let router = emulator();
    let framework = framework_for("AmiProduct");
    let entity_id = created_entity(&router, case, "AmiProduct").await;

    let holder_id = started_holder(
        &router,
        case,
        json!([change("AddDeliveryOptions", "AmiProduct", Some(&entity_id))]),
    )
    .await;
    let token = "lock-refused-client-token";
    let refused =
        try_start_assessment(&router, &entity_id, framework, json!({"ClientToken": token})).await;
    assert_eq!(
        (refused.status, refused.error_code()),
        (423, "ResourceInUseException"),
        "case {case:?}: the start of the locked entity {entity_id} must be refused 423 \
         ResourceInUseException, got {} {:?} with {:?}",
        refused.status,
        refused.error_code(),
        refused.body
    );

    completed_holder(&router, case, &holder_id).await;

    let started =
        try_start_assessment(&router, &entity_id, framework, json!({"ClientToken": token})).await;
    let assessment_id = started.text("/AssessmentId");
    assert_eq!(
        started.status, 200,
        "case {case:?}: once the change set {holder_id} has completed, the same token must start \
         an assessment of {entity_id}, got {} with {:?}",
        started.status, started.body
    );
    assert!(
        !assessment_id.is_empty(),
        "case {case:?}: the started assessment must be named, got {:?}",
        started.body
    );

    let retried =
        try_start_assessment(&router, &entity_id, framework, json!({"ClientToken": token})).await;
    assert_eq!(
        (retried.status, retried.text("/AssessmentId")),
        (200, assessment_id.clone()),
        "case {case:?}: the token must name the assessment {assessment_id} it started from then \
         on, got {} with {:?}",
        retried.status,
        retried.body
    );

    let assessments = assessments_of(&router, case, &entity_id).await;
    let started_by_token: Vec<&(String, String)> = assessments
        .iter()
        .filter(|(_, change_set_id)| change_set_id.is_empty())
        .collect();
    assert_eq!(
        started_by_token.len(),
        1,
        "case {case:?}: exactly one assessment of {entity_id} was started — the one the token \
         names — got {started_by_token:?} among {assessments:?}"
    );
    assert_eq!(
        started_by_token[0].0, assessment_id,
        "case {case:?}: the started assessment the catalog holds must be {assessment_id}, got \
         {started_by_token:?}"
    );
}
