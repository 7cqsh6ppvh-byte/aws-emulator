// SPDX-License-Identifier: CC0-1.0

//! The entity lock a running change set holds, as `StartAssessment` answers it, end to end
//! over HTTP.
//!
//! RULE: a running change set locks every entity id its changes target — "when a `ChangeSet`
//! is running, all the entities targeted by the different changes are locked until the change
//! set has completed (either succeeded, cancelled, or failed)" — so work this catalog starts
//! AGAINST such an entity is refused `ResourceInUseException` (423) naming the entity and the
//! change set holding it, not just another change set against it: an assessment is a run over
//! the delivery option the entity delivers, which the holder is still rewriting. Once the
//! holder has completed the lock is gone, and the assessment then started reads the entity the
//! catalog now holds.
//!
//! The rows differ along what the rule generalises over: how the holder came to hold the id
//! (it is creating the entity, or it is changing one the catalog already holds), the change
//! type it carries, the entity type and so the framework the assessment names, the holder's
//! `Intent`, and what the refused start itself carries (control input, a client token). The
//! complementary rows hold the other side of the same rule: an entity NO running change set
//! targets is assessable while another entity's holder runs, and an id nothing holds and no
//! entity answers is still reported absent.
//!
//! Every assertion goes through the router, so each case exercises routing, deserialization,
//! the handler, the persisted state and serialization — the same path a client takes. Nothing
//! seeds the store: the entities are the ones the change sets started here created.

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

/// What the emulator answered: the status, the JSON body and the headers a restJson1 client
/// reads a media type and an error code from.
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

/// The details of a change that submits `option` as the product's delivery option.
fn version_with(option: Value) -> Value {
    json!({
        "Version": {"VersionTitle": "1.0", "ReleaseNotes": "a release"},
        "DeliveryOptions": [option],
    })
}

/// One change: a change type, the entity type it acts under, the identifier it names (none for
/// a change that creates an entity of its own) and the details it submits.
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
/// named.
async fn start_change_set(
    router: &MultiServiceRouter,
    changes: Value,
    intent: Option<&str>,
) -> Answer {
    let mut request = json!({"Catalog": CATALOG, "ChangeSet": changes});
    if let Some(intent) = intent {
        request["Intent"] = json!(intent);
    }
    call(router, "POST", "/StartChangeSet", Some(request)).await
}

/// Start `changes` and answer the change set id, failing the case if the start was refused.
async fn started_holder(
    router: &MultiServiceRouter,
    case: &str,
    changes: Value,
    intent: Option<&str>,
) -> String {
    let started = start_change_set(router, changes, intent).await;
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
/// the documented place a caller reads the id of an entity still being created.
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

/// Wait for `change_set_id` to have COMPLETED — the condition the lock's end follows from —
/// and answer the entity ids it held.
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

/// Create one entity of `entity_type` carrying `option`, waiting for the change set that
/// creates it to succeed so the entity is held and nothing locks it.
async fn created_entity(
    router: &MultiServiceRouter,
    case: &str,
    entity_type: &str,
    option: Value,
) -> String {
    let holder = started_holder(
        router,
        case,
        json!([change(
            "AddDeliveryOptions",
            entity_type,
            None,
            version_with(option)
        )]),
        None,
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

/// The assessments this catalog holds of `entity_id`, so a case can assert that a refused start
/// started nothing.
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
        "listing the assessments of {entity_id} must answer 200, got {} with {:?}",
        listed.status, listed.body
    );
    listed
        .list("/AssessmentSummaryList")
        .iter()
        .map(|item| item["AssessmentId"].as_str().unwrap_or_default().to_string())
        .collect()
}

/// `DescribeAssessment` of `assessment_id` once its run has finished: the report that carries an
/// `AssessmentResult`.
async fn finished_assessment(router: &MultiServiceRouter, case: &str, assessment_id: &str) -> Answer {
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
            "case {case:?}: describing the assessment {assessment_id} must answer 200, got {} \
             with {:?}",
            answer.status, answer.body
        );
        if !answer.text("/AssessmentResult").is_empty() {
            return answer;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the assessment {assessment_id} must finish and report a result, got \
             {:?}",
            answer.body
        );
        std::thread::sleep(POLL_INTERVAL);
    }
}

/// The `(ControlId, ControlAssessmentResult)` pairs a finished report carried.
fn control_results(answer: &Answer) -> Vec<(String, String)> {
    answer
        .list("/ControlAssessments")
        .iter()
        .map(|control| {
            (
                control["ControlId"].as_str().unwrap_or_default().to_string(),
                control["ControlAssessmentResult"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
            )
        })
        .collect()
}

/// The id of the delivery option the entity `entity_id` delivers NOW, read off the details
/// `DescribeEntity` reports: the catalog assigns each option it stores an `Id`, and the option
/// the entity delivers is the last of them.
async fn current_delivery_option_id(router: &MultiServiceRouter, case: &str, entity_id: &str) -> String {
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
    // `DescribeEntityResponse$DetailsDocument` carries the entity's own document, so the option
    // list is read from it rather than from anything this test remembers.
    let details = described
        .body
        .pointer("/DetailsDocument")
        .cloned()
        .unwrap_or(Value::Null);
    let option = details
        .get("DeliveryOptions")
        .and_then(Value::as_array)
        .and_then(|options| options.last())
        .cloned()
        .unwrap_or(Value::Null);
    let id = option
        .get("Id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    assert!(
        !id.is_empty(),
        "case {case:?}: the option the entity {entity_id} delivers must carry the id the catalog \
         assigned it, got {option:?}"
    );
    id
}

/// How the row's holder change set came to hold the entity id the assessment then names.
#[derive(Clone, Copy, Debug)]
enum Holder {
    /// The holder is CREATING the entity, so the id it holds is reserved and no entity record
    /// exists for it until the holder succeeds.
    Creating,
    /// The holder is changing an entity the catalog already holds, under this change type.
    Changing(&'static str),
}

/// One row of the table the lock is asserted over.
#[derive(Clone, Debug)]
struct Case {
    /// What the row is, named in every assertion.
    name: &'static str,
    /// The entity type the holder acts under. Source: `smithy_query(query="shape",
    /// shape="Entity")` leaves `Entity$Type` a string and points at the per-product reference
    /// pages for the values; these are types this catalog serves.
    entity_type: &'static str,
    /// The framework the assessment names — the one this catalog assesses that product type
    /// against (`smithy_query(query="shape", shape="FrameworkSummary")` pairs a framework with
    /// the delivery form it summarises).
    framework: &'static str,
    /// How the holder holds the id.
    holder: Holder,
    /// The holder's `Intent`, or `None` for the default one: the lock is held for as long as the
    /// change set RUNS, whatever it intends to write.
    intent: Option<&'static str>,
    /// What the refused start itself carries beside the catalog, the entity and the framework.
    extra: Value,
}

/// RULE: while a change set that targets an entity is still running, an assessment of that
/// entity is refused 423 `ResourceInUseException` naming the entity and the change set holding
/// it, and starts nothing.
#[tokio::test]
async fn an_assessment_of_an_entity_a_running_change_set_holds_is_refused_as_in_use() {
    let rows = vec![
        Case {
            name: "an entity the holder is still creating",
            entity_type: "AmiProduct",
            framework: "AMISecurity",
            holder: Holder::Creating,
            intent: None,
            extra: json!({}),
        },
        Case {
            name: "an entity the holder is adding a delivery option to",
            entity_type: "AmiProduct",
            framework: "AMISecurity",
            holder: Holder::Changing("AddDeliveryOptions"),
            intent: None,
            extra: json!({}),
        },
        Case {
            name: "a container entity the holder is updating",
            entity_type: "ContainerProduct",
            framework: "ContainerSecurity",
            holder: Holder::Changing("UpdateInformation"),
            intent: None,
            extra: json!({}),
        },
        Case {
            name: "an entity a holder intending only to validate targets",
            entity_type: "AmiProduct",
            framework: "AMISecurity",
            holder: Holder::Changing("AddDeliveryOptions"),
            intent: Some("VALIDATE"),
            extra: json!({}),
        },
        Case {
            name: "an entity the holder restricts, the start supplying control input",
            entity_type: "AmiProduct",
            framework: "AMISecurity",
            holder: Holder::Changing("RestrictDeliveryOptions"),
            intent: None,
            extra: json!({"Controls": [{
                "ControlId": "AmiUsageInstructionsDeclared",
                "Input": {"UsageInstructions": "Launch and connect."},
            }]}),
        },
        Case {
            name: "an entity the holder is releasing, the start carrying a client token",
            entity_type: "AmiProduct",
            framework: "AMISecurity",
            holder: Holder::Changing("ReleaseProduct"),
            intent: None,
            extra: json!({"ClientToken": "lock-token-1"}),
        },
    ];

    for case in rows {
        // Each row runs on its own emulator, so the lock it measures is its own holder's and the
        // attempt lands inside that holder's run however many rows ran before it.
        let router = emulator();
        let name = case.name;
        let option = match case.entity_type {
            "ContainerProduct" => container_option("registry.example/product@sha256:abc"),
            _ => ami_option("ec2-user"),
        };

        // Everything the row needs before the lock window opens, so the refused start is the
        // first call after the holder starts.
        let (holder_id, entity_id, started_before) = match case.holder {
            Holder::Creating => {
                let holder_id = started_holder(
                    &router,
                    name,
                    json!([change(
                        "CreateProduct",
                        case.entity_type,
                        None,
                        version_with(option)
                    )]),
                    case.intent,
                )
                .await;
                let reserved = held_entity_ids(&router, name, &holder_id).await[0].clone();
                (holder_id, reserved, Vec::new())
            }
            Holder::Changing(change_type) => {
                let entity_id = created_entity(&router, name, case.entity_type, option.clone()).await;
                let started_before = assessments_of(&router, &entity_id).await;
                let holder_id = started_holder(
                    &router,
                    name,
                    json!([change(
                        change_type,
                        case.entity_type,
                        Some(&entity_id),
                        version_with(option)
                    )]),
                    case.intent,
                )
                .await;
                (holder_id, entity_id, started_before)
            }
        };

        let refused =
            try_start_assessment(&router, &entity_id, case.framework, case.extra.clone()).await;
        assert_eq!(
            (
                refused.status,
                refused.error_code(),
                refused.content_type.as_str(),
                refused.errortype.as_str(),
            ),
            (423, "ResourceInUseException", JSON, "ResourceInUseException"),
            "case {name:?}: an assessment of the entity {entity_id} the change set {holder_id} \
             holds must be refused 423 ResourceInUseException as application/json, got {} {:?} \
             with {:?}",
            refused.status,
            refused.error_code(),
            refused.body
        );
        let message = refused.message();
        assert!(
            message.contains(&entity_id) && message.contains(&holder_id),
            "case {name:?}: the refusal must name the locked entity {entity_id:?} and the change \
             set {holder_id:?} holding it, got {message:?}"
        );
        assert!(
            refused.text("/AssessmentId").is_empty(),
            "case {name:?}: the refused start must name no assessment, got {:?}",
            refused.body
        );

        // The refused start left nothing behind: once the holder has completed, the only
        // assessment of the entity that was not there before the attempt is the one applying the
        // holder's own change recorded — none at all when the holder only validated, since a
        // validation writes nothing.
        let held_ids = completed_holder(&router, name, &holder_id).await;
        assert!(
            held_ids.contains(&entity_id),
            "case {name:?}: the holder {holder_id} must have held the entity {entity_id}, got \
             {held_ids:?}"
        );
        let expected = usize::from(case.intent != Some("VALIDATE"));
        let after: Vec<String> = assessments_of(&router, &entity_id)
            .await
            .into_iter()
            .filter(|id| !started_before.contains(id))
            .collect();
        assert_eq!(
            after.len(),
            expected,
            "case {name:?}: the refused start must have started no assessment of {entity_id}, so \
             only the {expected} the holder itself recorded is new, got {after:?} beside the {} \
             the entity already carried",
            started_before.len()
        );
    }
}

/// RULE, the other side of it: the lock covers the entities the holder TARGETS and nothing else,
/// so an entity no running change set targets is assessed while another entity's holder runs,
/// and an id nothing holds and no entity answers is still reported absent.
#[tokio::test]
async fn an_entity_no_running_change_set_targets_is_not_locked() {
    let router = emulator();

    let untouched = created_entity(&router, "the untouched entity", "AmiProduct", ami_option("ec2-user"))
        .await;
    let targeted = created_entity(&router, "the targeted entity", "AmiProduct", ami_option("ec2-user"))
        .await;

    let holder = started_holder(
        &router,
        "another entity's holder",
        json!([change(
            "AddDeliveryOptions",
            "AmiProduct",
            Some(&targeted),
            version_with(ami_option("ec2-user"))
        )]),
        None,
    )
    .await;

    // The entity the holder does NOT target is startable while that holder runs.
    let served = try_start_assessment(&router, &untouched, "AMISecurity", json!({})).await;
    assert_eq!(
        served.status, 200,
        "an assessment of {untouched}, which the change set {holder} does not target, must be \
         served while that change set runs, got {} with {:?}",
        served.status, served.body
    );
    assert!(
        served.text("/AssessmentId").starts_with("assessment-"),
        "the served start must answer the id of the assessment it started, got {:?}",
        served.body
    );

    // An id no running change set holds and no entity answers is absent, not in use. The rows
    // span the forms such an id takes: one in the minted shape, one of another shape entirely.
    for (case, missing) in [
        ("an id in the minted form that was never minted", "ent-ffffffffffff"),
        ("an id of another shape entirely", "no-such-entity"),
    ] {
        let absent = try_start_assessment(&router, missing, "AMISecurity", json!({})).await;
        assert_eq!(
            (absent.status, absent.error_code()),
            (404, "ResourceNotFoundException"),
            "case {case:?}: an assessment of {missing} must be refused 404 \
             ResourceNotFoundException, got {} {:?} with {:?}",
            absent.status,
            absent.error_code(),
            absent.body
        );
    }

    let _ = completed_holder(&router, "another entity's holder", &holder).await;
}

/// One row of the table the end of the lock is asserted over: the option the entity is created
/// with, the one the holder rewrites it to, and the control that tells the two apart.
#[derive(Clone, Debug)]
struct Rewrite {
    /// What the row is, named in every assertion.
    name: &'static str,
    /// The entity type the holder acts under.
    entity_type: &'static str,
    /// The framework this catalog assesses that product type against.
    framework: &'static str,
    /// The delivery option the entity is created with.
    before: Value,
    /// The delivery option the holder rewrites it to.
    after: Value,
    /// The control whose result differs between the two options.
    control: &'static str,
    /// That control's result over `before`, and over `after`.
    before_result: &'static str,
    after_result: &'static str,
}

/// RULE, the end of the lock: once the holder has completed, the entity is free and the
/// assessment then started is a run over the delivery option that holder WROTE — the option the
/// catalog now holds, not the one the entity carried before it.
#[tokio::test]
async fn an_assessment_started_after_the_lock_reads_the_option_the_change_set_wrote() {
    let rows = vec![
        Rewrite {
            name: "an AMI option whose login user stops being the superuser",
            entity_type: "AmiProduct",
            framework: "AMISecurity",
            before: ami_option("root"),
            after: ami_option("ec2-user"),
            control: "AmiSourceLoginUserIsNotSuperuser",
            before_result: "FAIL",
            after_result: "PASS",
        },
        Rewrite {
            name: "a container option whose floating image reference gets pinned",
            entity_type: "ContainerProduct",
            framework: "ContainerSecurity",
            before: container_option("registry.example/product:latest"),
            after: container_option("registry.example/product@sha256:feedface"),
            control: "ContainerImagesArePinned",
            before_result: "FAIL",
            after_result: "PASS",
        },
    ];

    for row in rows {
        let Rewrite {
            name: case,
            entity_type,
            framework,
            before,
            after,
            control,
            before_result,
            after_result,
        } = row;
        let router = emulator();
        let entity_id = created_entity(&router, case, entity_type, before).await;

        // What the entity delivered BEFORE the change set: the assessment of it finds the fault
        // the row names.
        let pre = try_start_assessment(&router, &entity_id, framework, json!({})).await;
        assert_eq!(
            pre.status, 200,
            "case {case:?}: an assessment of the free entity {entity_id} must be served, got {} \
             with {:?}",
            pre.status, pre.body
        );
        let pre_id = pre.text("/AssessmentId");
        let pre_report = finished_assessment(&router, case, &pre_id).await;
        let pre_results = control_results(&pre_report);
        assert!(
            pre_results.contains(&(control.to_string(), before_result.to_string())),
            "case {case:?}: the assessment of the entity as created must report {control} \
             {before_result}, got {pre_results:?}"
        );

        // The holder rewrites the option the entity delivers. While it runs the entity is locked,
        // so no assessment of the half-changed entity can be started at all.
        let holder = started_holder(
            &router,
            case,
            json!([change(
                "AddDeliveryOptions",
                entity_type,
                Some(&entity_id),
                version_with(after)
            )]),
            None,
        )
        .await;
        let locked = try_start_assessment(&router, &entity_id, framework, json!({})).await;
        assert_eq!(
            (locked.status, locked.error_code()),
            (423, "ResourceInUseException"),
            "case {case:?}: while the change set {holder} runs, the entity {entity_id} is locked, \
             got {} {:?} with {:?}",
            locked.status,
            locked.error_code(),
            locked.body
        );

        let _ = completed_holder(&router, case, &holder).await;

        // The lock has ended: the start is served, and what it assessed is the option the holder
        // wrote — the one the entity delivers now, named by the id the catalog gave it.
        let post = try_start_assessment(&router, &entity_id, framework, json!({})).await;
        assert_eq!(
            post.status, 200,
            "case {case:?}: once the change set {holder} has completed, an assessment of \
             {entity_id} must be served, got {} with {:?}",
            post.status, post.body
        );
        let post_id = post.text("/AssessmentId");
        assert_ne!(
            post_id, pre_id,
            "case {case:?}: the start after the lock must start an assessment of its own"
        );
        let post_report = finished_assessment(&router, case, &post_id).await;
        let post_results = control_results(&post_report);
        assert!(
            post_results.contains(&(control.to_string(), after_result.to_string())),
            "case {case:?}: the assessment started after the change set must report {control} \
             {after_result}, what the option the catalog now holds carries, got {post_results:?}"
        );
        let delivered = current_delivery_option_id(&router, case, &entity_id).await;
        let summarised = post_report
            .body
            .pointer("/FrameworkSummary")
            .and_then(Value::as_object)
            .and_then(|members| members.values().next())
            .and_then(|summary| summary.get("DeliveryOptionId"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        assert_eq!(
            summarised, delivered,
            "case {case:?}: the report must name the delivery option the entity {entity_id} \
             delivers now, got {:?}",
            post_report.body
        );
    }
}
