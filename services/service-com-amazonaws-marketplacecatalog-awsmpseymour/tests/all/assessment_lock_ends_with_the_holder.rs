// SPDX-License-Identifier: CC0-1.0

//! The END of the entity lock a change set holds, as `StartAssessment` answers it, end to end
//! over HTTP.
//!
//! RULE: a running change set locks every entity id its changes target — "when a `ChangeSet` is
//! running, all the entities targeted by the different changes are locked until the change set
//! has completed (either succeeded, cancelled, or failed)" — so an assessment of such an entity
//! is refused `ResourceInUseException` (423) while the holder runs, and is served as soon as the
//! holder has reached ANY of those three completions, over the delivery option the catalog holds
//! then: the one a succeeded holder wrote, or the one the entity still carries after a holder
//! that applied nothing.
//!
//! The rows differ along what the rule generalises over: which completion ends the lock
//! (`SUCCEEDED`, `CANCELLED` after a cancel, `FAILED` on a detail the catalog cannot read) and
//! therefore whether the option the assessment then reads is the one the holder submitted or the
//! one the entity was created with. The second case holds the other half of the same rule for an
//! id a holder merely RESERVED: in use while that holder runs, and absent once a cancelled
//! holder has made sure no entity will ever carry it.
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

/// The framework this catalog assesses an AMI product against.
const AMI_SECURITY: &str = "AMISecurity";

/// The control of that framework whose result tells the two delivery options of a row apart.
const LOGIN_USER_CONTROL: &str = "AmiSourceLoginUserIsNotSuperuser";

/// The login user an assessed image may not offer, so the control above reports `FAIL` over the
/// option the entity is created with.
const SUPERUSER: &str = "root";

/// The login user the holder's option offers instead, which that control reports `PASS` over.
const ORDINARY_USER: &str = "ec2-user";

/// A `Visibility` no `Visibility` enum of the model publishes — `smithy_query(query="shape",
/// shape="AmiProductVisibilityString")` lists `Limited`, `Public`, `Restricted` and `Draft` — so
/// a change carrying it is one applying has to judge inapplicable.
const UNREADABLE_VISIBILITY: &str = "Sideways";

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

/// An AMI delivery option whose login user is `user_name`, with every other member a satisfied
/// control reads, in the form a change submits it.
fn ami_option(user_name: &str) -> Value {
    json!({"Details": {"AmiDeliveryOptionDetails": {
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
    }}})
}

/// The details of a change that submits the option an AMI product delivers.
fn version_with(option: Value) -> Value {
    json!({
        "Version": {"VersionTitle": "1.0", "ReleaseNotes": "a release"},
        "DeliveryOptions": [option],
    })
}

/// One change over an AMI product: a change type, the identifier it names (none for a change
/// that creates an entity of its own) and the details it submits.
fn change(change_type: &str, identifier: Option<&str>, details: Value) -> Value {
    let mut entity = json!({"Type": "AmiProduct@1.0"});
    if let Some(identifier) = identifier {
        entity["Identifier"] = json!(identifier);
    }
    json!({
        "ChangeType": change_type,
        "Entity": entity,
        "DetailsDocument": details,
    })
}

/// Start `changes` as a whole change set and answer its id, failing the case if the start was
/// refused.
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

/// `DescribeChangeSet` of `change_set_id`.
async fn describe_change_set(router: &MultiServiceRouter, case: &str, change_set_id: &str) -> Answer {
    let described = call(
        router,
        "GET",
        &format!("/DescribeChangeSet?catalog={CATALOG}&changeSetId={change_set_id}"),
        None,
    )
    .await;
    assert_eq!(
        described.status, 200,
        "case {case:?}: the change set {change_set_id} must be readable, got {} with {:?}",
        described.status, described.body
    );
    described
}

/// `PATCH /CancelChangeSet` of `change_set_id`.
async fn cancel_change_set(router: &MultiServiceRouter, change_set_id: &str) -> Answer {
    call(
        router,
        "PATCH",
        &format!("/CancelChangeSet?catalog={CATALOG}&changeSetId={change_set_id}"),
        None,
    )
    .await
}

/// Wait for `change_set_id` to have COMPLETED — the condition the lock's end follows from — and
/// answer the terminal `ChangeStatus` it completed in.
async fn completion_of(router: &MultiServiceRouter, case: &str, change_set_id: &str) -> String {
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let described = describe_change_set(router, case, change_set_id).await;
        let status = described.text("/Status");
        if ["SUCCEEDED", "CANCELLED", "FAILED"].contains(&status.as_str()) {
            return status;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the change set {change_set_id} must complete, got {status:?} with \
             {:?}",
            described.body
        );
        std::thread::sleep(POLL_INTERVAL);
    }
}

/// The entity ids a change set holds, as `ChangeSetSummaryListItem$EntityIdList` reports them —
/// the documented place a caller reads the id of an entity still being created.
async fn held_entity_ids(router: &MultiServiceRouter, case: &str, change_set_id: &str) -> Vec<String> {
    let listed = call(
        router,
        "POST",
        "/ListChangeSets",
        Some(json!({"Catalog": CATALOG, "MaxResults": 20})),
    )
    .await;
    let item = listed
        .list("/ChangeSetSummaryList")
        .into_iter()
        .find(|item| item["ChangeSetId"].as_str() == Some(change_set_id))
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: the change set {change_set_id} must be listed, got {:?}",
                listed.body
            )
        });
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

/// Create one AMI product carrying `option`, waiting for the change set that creates it to
/// succeed so the entity is held and nothing locks it.
async fn created_entity(router: &MultiServiceRouter, case: &str, option: Value) -> String {
    let creator = started_holder(
        router,
        case,
        json!([change("AddDeliveryOptions", None, version_with(option))]),
    )
    .await;
    let status = completion_of(router, case, &creator).await;
    assert_eq!(
        status, "SUCCEEDED",
        "case {case:?}: the change set {creator} creating the entity must succeed"
    );
    held_entity_ids(router, case, &creator).await[0].clone()
}

/// `POST /StartAssessment` of `entity_id` against the AMI framework.
async fn try_start_assessment(router: &MultiServiceRouter, entity_id: &str) -> Answer {
    call(
        router,
        "POST",
        "/StartAssessment",
        Some(json!({
            "Catalog": CATALOG,
            "EntityId": entity_id,
            "FrameworkId": AMI_SECURITY,
        })),
    )
    .await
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

/// How the holder of a row reaches its completion.
#[derive(Clone, Copy, Debug)]
enum Completion {
    /// It runs to the end and writes the option it submitted.
    Succeeds,
    /// It is cancelled while its request is still open, so it writes nothing.
    Cancelled,
    /// It carries a detail the catalog cannot read, so its run ends inapplicable and it writes
    /// nothing.
    Fails,
}

/// One row of the table the end of the lock is asserted over.
#[derive(Clone, Copy, Debug)]
struct Case {
    /// What the row is, named in every assertion.
    name: &'static str,
    /// How the holder completes.
    completion: Completion,
    /// The `ChangeStatus` it completes in — one of the three the lock's documentation names.
    terminal: &'static str,
    /// What the login-user control reports over the option the catalog holds once it has: `PASS`
    /// for the option a succeeded holder wrote, `FAIL` for the one the entity still carries
    /// after a holder that applied nothing.
    result_after: &'static str,
}

/// RULE: the lock ends when the holder COMPLETES, whichever of the three completions it reaches,
/// and the assessment then served is a run over the delivery option the catalog holds at that
/// point.
#[tokio::test]
async fn the_lock_ends_with_every_completion_the_holder_can_reach() {
    let rows = [
        Case {
            name: "a holder that succeeds and writes the option it submitted",
            completion: Completion::Succeeds,
            terminal: "SUCCEEDED",
            result_after: "PASS",
        },
        Case {
            name: "a holder cancelled while its request is still open",
            completion: Completion::Cancelled,
            terminal: "CANCELLED",
            result_after: "FAIL",
        },
        Case {
            name: "a holder that fails on a detail the catalog cannot read",
            completion: Completion::Fails,
            terminal: "FAILED",
            result_after: "FAIL",
        },
    ];

    for case in rows {
        // Each row runs on its own emulator, so the lock it measures is its own holder's.
        let router = emulator();
        let name = case.name;
        let entity_id = created_entity(&router, name, ami_option(SUPERUSER)).await;

        // The holder rewrites the option the entity delivers to one the login-user control
        // passes; the failing row submits the same rewrite PLUS a visibility applying cannot
        // read, so what ends its run is the judgement of the change and not its shape.
        let mut details = version_with(ami_option(ORDINARY_USER));
        if matches!(case.completion, Completion::Fails) {
            details["Visibility"] = json!(UNREADABLE_VISIBILITY);
        }
        let holder = started_holder(
            &router,
            name,
            json!([change("AddDeliveryOptions", Some(&entity_id), details)]),
        )
        .await;

        // While the holder runs, the entity it targets is locked and an assessment of it is
        // refused as in use, naming the entity and the change set holding it.
        let locked = try_start_assessment(&router, &entity_id).await;
        assert_eq!(
            (
                locked.status,
                locked.error_code(),
                locked.content_type.as_str(),
                locked.errortype.as_str(),
            ),
            (423, "ResourceInUseException", JSON, "ResourceInUseException"),
            "case {name:?}: an assessment of the entity {entity_id} the change set {holder} holds \
             must be refused 423 ResourceInUseException as application/json, got {} {:?} with \
             {:?}",
            locked.status,
            locked.error_code(),
            locked.body
        );
        let message = locked.message();
        assert!(
            message.contains(&entity_id) && message.contains(&holder),
            "case {name:?}: the refusal must name the locked entity {entity_id:?} and the change \
             set {holder:?} holding it, got {message:?}"
        );

        if matches!(case.completion, Completion::Cancelled) {
            let cancelled = cancel_change_set(&router, &holder).await;
            assert_eq!(
                cancelled.status, 200,
                "case {name:?}: cancelling the open change set {holder} must answer 200, got {} \
                 with {:?}",
                cancelled.status, cancelled.body
            );
        }

        let terminal = completion_of(&router, name, &holder).await;
        assert_eq!(
            terminal, case.terminal,
            "case {name:?}: the holder {holder} must complete in {}, got {terminal:?}",
            case.terminal
        );

        // The holder has completed, so the lock is gone however it completed: the start is
        // served, and what it assessed is the option the catalog holds now.
        let served = try_start_assessment(&router, &entity_id).await;
        assert_eq!(
            served.status, 200,
            "case {name:?}: once the change set {holder} has completed {terminal}, an assessment \
             of {entity_id} must be served, got {} with {:?}",
            served.status, served.body
        );
        let assessment_id = served.text("/AssessmentId");
        assert!(
            assessment_id.starts_with("assessment-"),
            "case {name:?}: the served start must answer the id of the assessment it started, got \
             {:?}",
            served.body
        );
        let report = finished_assessment(&router, name, &assessment_id).await;
        let results = control_results(&report);
        assert!(
            results.contains(&(LOGIN_USER_CONTROL.to_string(), case.result_after.to_string())),
            "case {name:?}: the assessment started after the {terminal} holder must report \
             {LOGIN_USER_CONTROL} {}, what the option the catalog holds carries, got {results:?}",
            case.result_after
        );
        assert_eq!(
            report.text("/AssessmentTargetSummary/EntityId"),
            entity_id,
            "case {name:?}: the report must name the entity it assessed, got {:?}",
            report.body
        );
    }
}

/// RULE, for an id a holder merely RESERVED: it is in use while that holder runs, and absent once
/// the holder has completed without writing anything, since no entity will ever carry it.
#[tokio::test]
async fn an_id_a_cancelled_holder_reserved_is_in_use_and_then_absent() {
    let case = "an id a cancelled creating change set reserved";
    let router = emulator();

    let holder = started_holder(
        &router,
        case,
        json!([change(
            "CreateProduct",
            None,
            version_with(ami_option(ORDINARY_USER))
        )]),
    )
    .await;
    let reserved = held_entity_ids(&router, case, &holder).await[0].clone();

    // An id the holder is still creating names an entity being worked on, not a missing one.
    let locked = try_start_assessment(&router, &reserved).await;
    assert_eq!(
        (locked.status, locked.error_code()),
        (423, "ResourceInUseException"),
        "case {case:?}: an assessment of the id {reserved} the change set {holder} is creating \
         must be refused 423 ResourceInUseException, got {} {:?} with {:?}",
        locked.status,
        locked.error_code(),
        locked.body
    );

    let cancelled = cancel_change_set(&router, &holder).await;
    assert_eq!(
        cancelled.status, 200,
        "case {case:?}: cancelling the open change set {holder} must answer 200, got {} with {:?}",
        cancelled.status, cancelled.body
    );
    let terminal = completion_of(&router, case, &holder).await;
    assert_eq!(
        terminal, "CANCELLED",
        "case {case:?}: the cancelled holder {holder} must complete CANCELLED, got {terminal:?}"
    );

    // The cancelled holder wrote nothing, so the id it reserved is carried by no entity and the
    // assessment of it is reported absent rather than in use.
    let absent = try_start_assessment(&router, &reserved).await;
    assert_eq!(
        (absent.status, absent.error_code()),
        (404, "ResourceNotFoundException"),
        "case {case:?}: an assessment of the id {reserved} no entity carries must be refused 404 \
         ResourceNotFoundException, got {} {:?} with {:?}",
        absent.status,
        absent.error_code(),
        absent.body
    );
    assert!(
        absent.message().contains(&reserved),
        "case {case:?}: the refusal must name the id {reserved:?} it reports absent, got {:?}",
        absent.message()
    );
}
