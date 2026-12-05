// SPDX-License-Identifier: CC0-1.0

//! The id of a delivery option a change submits, as the catalog adopts, judges and
//! reports it — end to end over HTTP.
//!
//! Every assertion here goes through the router, so each case exercises routing,
//! deserialization, the handler, the persisted state and serialization — the same path a
//! client takes. Only the last case seeds the store, and it says why.
//!
//! The rule under test: a value the catalog reads out of a change's opaque details in
//! order to REPORT it on a modelled member is held to the contract that member declares
//! for it — on the write path, where the change set fails with an `INVALID_VALUE`
//! `ErrorDetail` naming the member and what it accepts, and at report time, where a
//! value such a member cannot hold is reported by no projection of the record. A
//! delivery option's id is one of those values: `AMISecuritySummary$DeliveryOptionId`
//! and `ContainerSecuritySummary$DeliveryOptionId` report it and
//! `AMISecurityFilters$DeliveryOptionId` selects by it, all four targeting `ResourceId`
//! (`@length(min: 1, max: 255)` with `@pattern("^[\w\-]+$")`), so an id outside that
//! shape is neither adopted nor answered — and an option carrying no id of its own is
//! assigned one inside it.
//!
//! Nothing here waits a fixed span or asserts on the wall clock: each wait polls the
//! service until the condition it waits for holds, under a generous deadline.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_marketplacecatalog_awsmpseymour::ops::types::ControlAssessment;
use service_com_amazonaws_marketplacecatalog_awsmpseymour::state::{
    assessment_arn, service_state, AssessmentRecord,
};
use service_com_amazonaws_marketplacecatalog_awsmpseymour::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The catalog every operation's `Catalog` member documents as its fixed value.
const CATALOG: &str = "AWSMarketplace";

/// A SigV4 credential scope naming this service's signing name (`aws-marketplace`), which
/// is what routes a request here.
const SIGNED_FOR_EU_WEST_1: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEXAMPLE/20260101/eu-west-1/aws-marketplace/aws4_request, \
     SignedHeaders=host, Signature=abc";

/// `ResourceId`'s `@pattern`, as the model writes it — quoted in the refusal of a value
/// outside it. Spelled out here rather than imported from the crate, so a service that
/// states a different form fails this test instead of following it.
const RESOURCE_ID_PATTERN: &str = r"^[\w\-]+$";

/// `ResourceId`'s `@length(max)`.
const RESOURCE_ID_MAX: usize = 255;

/// `ResourceId`'s `@length(min)`.
const RESOURCE_ID_MIN: usize = 1;

/// The `ErrorDetail$ErrorCode` the catalog reports for a details value its own reporting
/// member cannot hold.
const INVALID_VALUE: &str = "INVALID_VALUE";

/// How long a poll waits for a condition the clock owes before giving up: far longer than
/// any span this service schedules, so a loaded host waits rather than failing.
const POLL_DEADLINE: Duration = Duration::from_secs(60);

/// How long a poll sleeps between looks. Only ever awaited INSIDE a poll loop.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// Whether `value` is one `ResourceId` admits: one to [`RESOURCE_ID_MAX`] characters,
/// each a word character or a hyphen, which is [`RESOURCE_ID_PATTERN`] spelled out
/// (`\w` is an ASCII letter, digit or underscore).
fn is_resource_id(value: &str) -> bool {
    let length = value.chars().count();
    (RESOURCE_ID_MIN..=RESOURCE_ID_MAX).contains(&length)
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
}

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
    fn error_code(&self) -> String {
        let raw = self.body["__type"].as_str().unwrap_or_default();
        raw.rsplit('#').next().unwrap_or(raw).to_string()
    }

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

/// The two product types this catalog's frameworks cover, each with the framework that
/// covers it, the `FrameworkSummary` member reporting its assessments and the
/// `FrameworkFilters` member selecting by their delivery option.
///
/// Written out here rather than imported, so a pairing the service invents fails this
/// test instead of following it (`smithy_query(query="shape",
/// shape="FrameworkSummary,FrameworkFilters")`).
struct Framework {
    entity_type: &'static str,
    summary_member: &'static str,
    filters_member: &'static str,
}

/// The AMI products this catalog assesses against AMI Security.
const AMI: Framework = Framework {
    entity_type: "AmiProduct",
    summary_member: "AMISecuritySummary",
    filters_member: "AMISecurityFilters",
};

/// The container products it assesses against Container Security.
const CONTAINER: Framework = Framework {
    entity_type: "ContainerProduct",
    summary_member: "ContainerSecuritySummary",
    filters_member: "ContainerSecurityFilters",
};

/// One delivery option of `framework`, carrying every member that framework's controls
/// read and the `Id` member `id` gives it — a change submits an option with an id to
/// update the option that id names, and an option carrying no id there is one the
/// catalog assigns an id to.
fn option_of(framework: &Framework, id: Option<Value>) -> Value {
    let mut option = if framework.entity_type == CONTAINER.entity_type {
        json!({"Details": {"EcrDeliveryOptionDetails": {
            "ContainerImages": ["registry.example/product@sha256:abc"],
            "UsageInstructions": "helm install product ./chart",
        }}})
    } else {
        json!({"Details": {"AmiDeliveryOptionDetails": {
            "AmiSource": {
                "AmiId": "ami-0abcdef1234567890",
                "AccessRoleArn": "arn:aws:iam::123456789012:role/MarketplaceScan",
                "UserName": "ec2-user",
            },
            "SecurityGroups": [{"IpProtocol": "tcp", "IpRanges": ["10.0.0.0/16"]}],
            "UsageInstructions": "Connect over SSH.",
        }}})
    };
    if let Some(id) = id {
        option["Id"] = id;
    }
    option
}

/// Start an `APPLY` change set of ONE change creating a product of `framework` that
/// submits one delivery option carrying `id`, and answer the change set's id without
/// waiting for it.
async fn start_product(
    router: &MultiServiceRouter,
    framework: &Framework,
    id: Option<Value>,
) -> String {
    let started = call(
        router,
        "POST",
        "/StartChangeSet",
        Some(json!({
            "Catalog": CATALOG,
            "ChangeSet": [{
                "ChangeType": "AddDeliveryOptions",
                "Entity": {"Type": format!("{}@1.0", framework.entity_type)},
                "DetailsDocument": {
                    "Version": {"VersionTitle": "1.0"},
                    "DeliveryOptions": [option_of(framework, id)],
                },
            }],
        })),
    )
    .await;
    assert_eq!(
        started.status, 200,
        "a change set whose details only applying can judge must be ACCEPTED, \
         got {} with {:?}",
        started.status, started.body
    );
    started.text("/ChangeSetId")
}

/// Wait until change set `change_set_id` has ended its run, and answer what
/// `DescribeChangeSet` then reports. The wait is for the CONDITION — the status the
/// service reports — under a deadline generous enough for a loaded host.
async fn poll_until_terminal(
    router: &MultiServiceRouter,
    case: &str,
    change_set_id: &str,
) -> Answer {
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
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
        let status = described.text("/Status");
        if ["SUCCEEDED", "FAILED", "CANCELLED"].contains(&status.as_str()) {
            return described;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the change set {change_set_id} must end its run, \
             got {status:?} with {:?}",
            described.body
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The entity id change set `change_set_id` names, read through `ListChangeSets`.
async fn entity_of(router: &MultiServiceRouter, case: &str, change_set_id: &str) -> String {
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
        .find(|item| item["ChangeSetId"].as_str() == Some(change_set_id))
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: the change set {change_set_id} must be listed, got {:?}",
                listed.body
            )
        });
    let entity_id = summary["EntityIdList"][0]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert!(
        !entity_id.is_empty(),
        "case {case:?}: the change set {change_set_id} must name its entity, got {summary:?}"
    );
    entity_id
}

/// The delivery-option ids the entity `entity_id` carries, in the order its details hold
/// them — what `DescribeEntity` reports a caller.
async fn carried_option_ids(
    router: &MultiServiceRouter,
    case: &str,
    entity_id: &str,
) -> Vec<String> {
    let entity = call(
        router,
        "GET",
        &format!("/DescribeEntity?catalog={CATALOG}&entityId={entity_id}"),
        None,
    )
    .await;
    assert_eq!(
        entity.status, 200,
        "case {case:?}: the entity {entity_id} must be readable, got {} with {:?}",
        entity.status, entity.body
    );
    let details: Value = serde_json::from_str(&entity.text("/Details")).unwrap_or_else(|error| {
        panic!(
            "case {case:?}: the Details of {entity_id} must be the JSON document the change \
             submitted ({error}): {:?}",
            entity.body
        )
    });
    details["DeliveryOptions"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|option| option["Id"].as_str().unwrap_or_default().to_string())
        .collect()
}

/// The assessment summaries of change set `change_set_id`, through the target filter the
/// model declares for exactly this.
async fn assessments_of(
    router: &MultiServiceRouter,
    case: &str,
    change_set_id: &str,
) -> Vec<Value> {
    let listed = call(
        router,
        "POST",
        "/ListAssessments",
        Some(json!({
            "Catalog": CATALOG,
            "MaxResults": 100,
            "AssessmentTargetFilter": {"ChangeSetId": change_set_id},
        })),
    )
    .await;
    assert_eq!(
        listed.status, 200,
        "case {case:?}: listing the assessments of {change_set_id} must answer 200, \
         got {} with {:?}",
        listed.status, listed.body
    );
    listed.list("/AssessmentSummaryList")
}

/// The `ErrorDetail`s the change at index 0 of change set `described` reports.
fn change_errors(described: &Answer) -> Vec<Value> {
    described.list("/ChangeSet")[0]["ErrorDetailList"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// A delivery-option id a reporting member cannot hold fails the change set at the end of
/// its run, with an `INVALID_VALUE` `ErrorDetail` naming the member and what it accepts —
/// so no entity carries that id and no assessment answers it.
///
/// The rows differ along what the rule generalises over: which character outside the
/// pattern the id carries and where, whether it is past the length max instead, whether
/// its characters are ASCII at all, and which product type — and so which reporting
/// member — the change submits it for.
#[tokio::test]
async fn a_delivery_option_id_outside_the_reporting_members_shape_fails_the_change_set() {
    let router = emulator();

    let too_long = "a".repeat(RESOURCE_ID_MAX + 1);
    // (case, the submitted Id, the product type the change creates)
    let rows: Vec<(&str, String, &Framework)> = vec![
        ("a space and an exclamation mark", "option one!".to_string(), &AMI),
        ("one character past the length max", too_long.clone(), &AMI),
        ("letters outside ASCII", "идентификатор".to_string(), &AMI),
        ("a dot, which the pattern admits nowhere", "do.1".to_string(), &AMI),
        ("a slash", "do/1".to_string(), &AMI),
        ("a leading space", " do-1".to_string(), &AMI),
        ("a plus sign, on a container product", "ecr+1".to_string(), &CONTAINER),
        ("a colon, on a container product", "ecr:1".to_string(), &CONTAINER),
    ];

    // Every run is started before any is waited on, so the cases share one wait.
    let mut started: Vec<(&str, String, String)> = Vec::with_capacity(rows.len());
    for (case, id, framework) in &rows {
        let change_set_id = start_product(&router, framework, Some(json!(id))).await;
        started.push((case, id.clone(), change_set_id));
    }

    for (case, id, change_set_id) in &started {
        let described = poll_until_terminal(&router, case, change_set_id).await;
        assert_eq!(
            described.text("/Status"),
            "FAILED",
            "case {case:?}: a change submitting an id {id:?} the reporting member cannot \
             hold must fail its change set, got {:?}",
            described.body
        );
        assert_eq!(
            described.text("/FailureCode"),
            "CLIENT_ERROR",
            "case {case:?}: a defect in the request is reported as CLIENT_ERROR, got {:?}",
            described.body
        );

        let errors = change_errors(&described);
        assert_eq!(
            errors.len(),
            1,
            "case {case:?}: the change reports one error for the one id it cannot report, \
             got {:?}",
            described.body
        );
        assert_eq!(
            errors[0]["ErrorCode"].as_str().unwrap_or_default(),
            INVALID_VALUE,
            "case {case:?}: an unreportable value is an INVALID_VALUE, got {:?}",
            errors[0]
        );
        let message = errors[0]["ErrorMessage"].as_str().unwrap_or_default();
        assert!(
            message.contains("DeliveryOptions[0].Id"),
            "case {case:?}: the error must name the member at fault, got {message:?}"
        );
        assert!(
            message.contains(RESOURCE_ID_PATTERN),
            "case {case:?}: the error must state the form that member accepts, \
             got {message:?}"
        );

        // A failed change set applies nothing, so nothing was evaluated either.
        let assessed = assessments_of(&router, case, change_set_id).await;
        assert!(
            assessed.is_empty(),
            "case {case:?}: a change set that failed produced no assessment, got {assessed:?}"
        );

        // And the value is one no caller can select such a record back by: the filter
        // the model declares for that member targets the same shape, so it either
        // refuses the value or selects nothing with it.
        let filtered = call(
            &router,
            "POST",
            "/ListAssessments",
            Some(json!({
                "Catalog": CATALOG,
                "FrameworkFilters": {AMI.filters_member: {"DeliveryOptionId": id}},
            })),
        )
        .await;
        if filtered.status == 200 {
            assert_eq!(
                filtered.body.pointer("/AssessmentSummaryList"),
                Some(&json!([])),
                "case {case:?}: no assessment is selected by {id:?}, got {:?}",
                filtered.body
            );
        } else {
            assert!(
                [400, 422].contains(&filtered.status)
                    && filtered.error_code() == "ValidationException",
                "case {case:?}: the filter targeting the same shape refuses {id:?} as a \
                 ValidationException, got {} with {:?}",
                filtered.status,
                filtered.body
            );
        }
    }

    // Nothing of this catalog was assessed at all: no projection reports such an id.
    let everything = call(
        &router,
        "POST",
        "/ListAssessments",
        Some(json!({"Catalog": CATALOG, "MaxResults": 100})),
    )
    .await;
    assert_eq!(
        everything.body.pointer("/AssessmentSummaryList"),
        Some(&json!([])),
        "no change set above was applied, so this catalog holds no assessment, got {:?}",
        everything.body
    );
}

/// An id inside the shape of the members reporting it is ADOPTED: the entity carries it,
/// every projection of the assessment of that option reports it, and the framework filter
/// declared for that member selects that assessment by it.
///
/// The rows differ along what the rule generalises over: which admitted characters the id
/// is made of, its length at each published bound, and which product type — and so which
/// reporting and filtering member — the change submits it for.
#[tokio::test]
async fn a_delivery_option_id_inside_the_reporting_members_shape_is_adopted_and_reported() {
    let router = emulator();

    let longest = "a".repeat(RESOURCE_ID_MAX);
    let shortest = "x".repeat(RESOURCE_ID_MIN);
    // (case, the submitted Id, the product type the change creates)
    let rows: Vec<(&str, String, &Framework)> = vec![
        ("hyphens and digits", "do-submitted-by-the-caller-2".to_string(), &AMI),
        ("an underscore and mixed case", "Option_2A".to_string(), &AMI),
        ("the length min", shortest.clone(), &AMI),
        ("the length max", longest.clone(), &AMI),
        ("a container option", "ecr_option-1".to_string(), &CONTAINER),
    ];

    let mut started: Vec<(&str, String, &Framework, String)> = Vec::with_capacity(rows.len());
    for (case, id, framework) in &rows {
        let change_set_id = start_product(&router, framework, Some(json!(id))).await;
        started.push((case, id.clone(), framework, change_set_id));
    }

    for (case, id, framework, change_set_id) in &started {
        let described = poll_until_terminal(&router, case, change_set_id).await;
        assert_eq!(
            described.text("/Status"),
            "SUCCEEDED",
            "case {case:?}: an id the reporting member can hold is applicable, got {:?}",
            described.body
        );

        let entity_id = entity_of(&router, case, change_set_id).await;
        assert_eq!(
            carried_option_ids(&router, case, &entity_id).await,
            vec![id.clone()],
            "case {case:?}: an option submitted with an id the catalog can report keeps it"
        );

        let summaries = assessments_of(&router, case, change_set_id).await;
        assert_eq!(
            summaries.len(),
            1,
            "case {case:?}: the one delivery option submitted was assessed once, \
             got {summaries:?}"
        );
        let pointer = format!("/FrameworkSummary/{}/DeliveryOptionId", framework.summary_member);
        let reported = summaries[0]
            .pointer(&pointer)
            .and_then(Value::as_str)
            .unwrap_or_default();
        assert_eq!(
            reported, id,
            "case {case:?}: the summary names the option that was evaluated, \
             got {:?}",
            summaries[0]
        );

        // The same value through the record's own report.
        let assessment_id = summaries[0]["AssessmentId"].as_str().unwrap_or_default();
        let detailed = call(
            &router,
            "POST",
            "/DescribeAssessment",
            Some(json!({"Catalog": CATALOG, "AssessmentIdentifier": assessment_id})),
        )
        .await;
        assert_eq!(
            detailed.status, 200,
            "case {case:?}: the assessment {assessment_id} must be readable, got {} with {:?}",
            detailed.status, detailed.body
        );
        assert_eq!(
            detailed.text(&pointer),
            *id,
            "case {case:?}: DescribeAssessment reports the same delivery option, got {:?}",
            detailed.body
        );

        // And the record is reachable by the filter the model declares for that member.
        let filtered = call(
            &router,
            "POST",
            "/ListAssessments",
            Some(json!({
                "Catalog": CATALOG,
                "MaxResults": 100,
                "FrameworkFilters": {framework.filters_member: {"DeliveryOptionId": id}},
            })),
        )
        .await;
        assert_eq!(
            filtered.status, 200,
            "case {case:?}: the filter must accept an id inside the shape it targets, \
             got {} with {:?}",
            filtered.status, filtered.body
        );
        let selected: Vec<String> = filtered
            .list("/AssessmentSummaryList")
            .iter()
            .map(|summary| summary["AssessmentId"].as_str().unwrap_or_default().to_string())
            .collect();
        assert_eq!(
            selected,
            vec![assessment_id.to_string()],
            "case {case:?}: the delivery-option filter selects the assessment reporting \
             that id, got {:?}",
            filtered.body
        );
    }
}

/// An option carrying no id of its own is ASSIGNED one the reporting member can hold,
/// whatever the change put at that member.
///
/// The rows differ along what the rule generalises over: whether the member is absent,
/// empty or of a JSON type that is no id at all.
#[tokio::test]
async fn an_option_carrying_no_id_is_assigned_one_the_reporting_member_can_hold() {
    let router = emulator();

    // (case, what the change carries at the option's Id member)
    let rows: Vec<(&str, Option<Value>)> = vec![
        ("no Id member at all", None),
        ("an empty Id", Some(json!(""))),
        ("an Id that is a number", Some(json!(7))),
        ("an Id that is null", Some(json!(null))),
        ("an Id that is a list", Some(json!(["do-1"]))),
    ];

    let mut started: Vec<(&str, String)> = Vec::with_capacity(rows.len());
    for (case, id) in &rows {
        let change_set_id = start_product(&router, &AMI, id.clone()).await;
        started.push((case, change_set_id));
    }

    for (case, change_set_id) in &started {
        let described = poll_until_terminal(&router, case, change_set_id).await;
        assert_eq!(
            described.text("/Status"),
            "SUCCEEDED",
            "case {case:?}: an option the catalog names itself is applicable, got {:?}",
            described.body
        );

        let entity_id = entity_of(&router, case, change_set_id).await;
        let carried = carried_option_ids(&router, case, &entity_id).await;
        assert_eq!(
            carried.len(),
            1,
            "case {case:?}: the entity carries the one option submitted, got {carried:?}"
        );
        assert!(
            is_resource_id(&carried[0]),
            "case {case:?}: an assigned id is one the reporting member can hold \
             ({RESOURCE_ID_PATTERN}), got {:?}",
            carried[0]
        );

        let summaries = assessments_of(&router, case, change_set_id).await;
        assert_eq!(
            summaries.len(),
            1,
            "case {case:?}: the one delivery option submitted was assessed once, \
             got {summaries:?}"
        );
        assert_eq!(
            summaries[0]
                .pointer(&format!(
                    "/FrameworkSummary/{}/DeliveryOptionId",
                    AMI.summary_member
                ))
                .and_then(Value::as_str)
                .unwrap_or_default(),
            carried[0],
            "case {case:?}: the summary names the id the entity carries, got {:?}",
            summaries[0]
        );
    }
}

/// One assessment record of `framework`, carrying `delivery_option_id`.
fn record(id: &str, framework: &str, delivery_option_id: &str) -> AssessmentRecord {
    AssessmentRecord {
        id: id.to_string(),
        arn: assessment_arn("eu-west-1", id),
        framework_id: format!("{framework}@1"),
        framework: framework.to_string(),
        delivery_option_id: Some(delivery_option_id.to_string()),
        entity_id: Some("ent-1".to_string()),
        change_set_id: None,
        result: "PASS".to_string(),
        created_at: "2026-01-01T00:00:00Z".to_string(),
        expires_at: "2026-04-01T00:00:00Z".to_string(),
        controls: vec![ControlAssessment {
            control_id: Some("control-1".to_string()),
            control_assessment_result: Some("PASS".to_string()),
            verification_source: Some("AWS_VERIFIED".to_string()),
            errors: None,
            control_summary: None,
        }],
        runs_until: None,
        tags: Vec::new(),
    }
}

/// A record holding a delivery-option id its reporting member cannot hold is reported by
/// NO projection of that record: neither `DescribeAssessment` nor the `ListAssessments`
/// summary answers the value, while the record beside it, holding one the member admits,
/// answers it through both.
///
/// The write path above is what keeps such a value out of the store; this case is the
/// report-time half of the same rule, so it is the one that seeds the store directly —
/// there is no request that can put such an id there.
#[tokio::test]
async fn no_projection_reports_a_delivery_option_id_the_summary_member_cannot_hold() {
    // (case, the id the held record carries, whether a report may answer it)
    let rows: Vec<(&str, String, bool)> = vec![
        ("a space and an exclamation mark", "option one!".to_string(), false),
        ("past the length max", "a".repeat(RESOURCE_ID_MAX + 1), false),
        ("empty", String::new(), false),
        ("letters outside ASCII", "идентификатор".to_string(), false),
        ("inside the shape", "do-held-1".to_string(), true),
        ("inside the shape, at the length max", "b".repeat(RESOURCE_ID_MAX), true),
    ];

    for (index, (case, held, reportable)) in rows.iter().enumerate() {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let assessment_id = format!("assessment-{index:012x}");
        {
            let state = service_state(&*engine).expect("the marketplace catalog store");
            let mut store = state.lock();
            let seeded = record(&assessment_id, "AMISecurity", held);
            store.assessments.insert(seeded.id.clone(), seeded);
        }
        let mut router = MultiServiceRouter::new();
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(engine));

        let pointer = format!(
            "/FrameworkSummary/{}/DeliveryOptionId",
            AMI.summary_member
        );
        let detailed = call(
            &router,
            "POST",
            "/DescribeAssessment",
            Some(json!({"Catalog": CATALOG, "AssessmentIdentifier": assessment_id})),
        )
        .await;
        assert_eq!(
            detailed.status, 200,
            "case {case:?}: the held assessment must be readable, got {} with {:?}",
            detailed.status, detailed.body
        );
        let listed = call(
            &router,
            "POST",
            "/ListAssessments",
            Some(json!({"Catalog": CATALOG, "MaxResults": 100})),
        )
        .await;
        let summaries = listed.list("/AssessmentSummaryList");
        assert_eq!(
            summaries.len(),
            1,
            "case {case:?}: the held assessment is listed whatever its delivery option, \
             got {:?}",
            listed.body
        );

        let expected = reportable.then(|| Value::String(held.clone()));
        assert_eq!(
            detailed.body.pointer(&pointer).cloned(),
            expected,
            "case {case:?}: DescribeAssessment must report {:?} for the held id {held:?}, \
             got {:?}",
            expected,
            detailed.body
        );
        assert_eq!(
            summaries[0].pointer(&pointer).cloned(),
            expected,
            "case {case:?}: the summary must report {:?} for the held id {held:?}, \
             got {:?}",
            expected,
            summaries[0]
        );
    }
}
