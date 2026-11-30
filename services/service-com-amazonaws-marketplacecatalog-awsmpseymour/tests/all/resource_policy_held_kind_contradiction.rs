// SPDX-License-Identifier: CC0-1.0

//! Which ids the resource-policy operations of the AWS Marketplace Catalog accept as
//! naming an ENTITY resource, end to end over HTTP.
//!
//! Every assertion here goes through the router, so each case exercises routing,
//! deserialization, the boundary validator, the handler, the persisted state and
//! serialization — the same path a client takes. Nothing seeds the store: the entities,
//! the change set and the assessment addressed below are the ones the calls here created.
//!
//! The rule under test: a resource-based policy is attached to, reported for and cleared on
//! an ENTITY resource, so a resource ARN of this catalog whose id the catalog holds a record
//! of under a DIFFERENT resource kind — a change set, an assessment — or under a different
//! entity type contradicts that record and names no entity resource, and every one of the
//! three resource-policy operations refuses it alike with the modelled
//! `ResourceNotFoundException` (HTTP 404) naming the id asked for. An id the catalog holds
//! NO record of contradicts nothing — these records are the resources this run created, not
//! every resource an account holds — so it is still served, whatever form that id has.
//!
//! The rows differ along the resource kind the held id is held as (entity, change set,
//! assessment), the resource type the ARN names it under (its own type, another entity type,
//! another kind's type), the entity type, and whether the id is held at all.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_marketplacecatalog_awsmpseymour::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The catalog every operation's `Catalog` member documents as its fixed value.
const CATALOG: &str = "AWSMarketplace";

/// A SigV4 credential scope naming this service's signing name (`aws-marketplace`), which
/// is what routes a request here. Its region is the one the ARNs this service mints name.
const SIGNED_FOR_EU_WEST_1: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEXAMPLE/20260101/eu-west-1/aws-marketplace/aws4_request, \
     SignedHeaders=host, Signature=abc";

/// The region [`SIGNED_FOR_EU_WEST_1`] signs for.
const REGION: &str = "eu-west-1";

/// The account every emulated ARN carries.
const ACCOUNT: &str = "000000000000";

/// The restJson1 document media type: `application/json`, for answers and refusals alike.
const JSON: &str = "application/json";

/// The resource type segment a change set's ARN carries, as this service mints it.
const CHANGE_SET_RESOURCE_TYPE: &str = "ChangeSet";

/// The resource type segment an assessment's ARN carries, as `AssessmentIdentifier`'s ARN
/// form spells it (`smithy_query(query="shape", shape="AssessmentIdentifier")`).
const ASSESSMENT_RESOURCE_TYPE: &str = "Assessment";

/// The framework an `AmiProduct` is assessed against
/// (`smithy_query(query="doc", shape="StartAssessmentRequest", member="FrameworkId")`).
const AMI_FRAMEWORK: &str = "AMISecurity";

/// The smallest document `PutResourcePolicy` accepts: one statement stating its effect, its
/// action and the principal it is granted to, inside `ResourcePolicyJson`'s
/// `@length(min: 1, max: 10240)`
/// (`smithy_query(query="operation", operation="PutResourcePolicy")`).
const MINIMAL_POLICY_DOCUMENT: &str = "{\"Version\":\"2012-10-17\",\"Statement\":\
     [{\"Effect\":\"Allow\",\"Principal\":\"*\",\"Action\":\"aws-marketplace:DescribeEntity\"}]}";

/// The document a resource carrying no resource-based policy reports: the empty JSON policy
/// document, which states no `Statement` and so grants what no attached policy grants.
const EMPTY_POLICY_DOCUMENT: &str = "{}";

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

/// What the emulator answered: the status, the JSON body and the two headers a restJson1
/// client reads an error from.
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

    /// The `Message` of a refusal, under either casing a protocol spells it.
    fn message(&self) -> String {
        let lower = self.text("/message");
        if lower.is_empty() {
            self.text("/Message")
        } else {
            lower
        }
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

async fn get_resource_policy(router: &MultiServiceRouter, resource_arn: &str) -> Answer {
    call(
        router,
        "GET",
        &format!("/GetResourcePolicy?resourceArn={resource_arn}"),
        None,
    )
    .await
}

async fn put_resource_policy(
    router: &MultiServiceRouter,
    resource_arn: &str,
    policy: &str,
) -> Answer {
    call(
        router,
        "POST",
        "/PutResourcePolicy",
        Some(json!({"ResourceArn": resource_arn, "Policy": policy})),
    )
    .await
}

async fn delete_resource_policy(router: &MultiServiceRouter, resource_arn: &str) -> Answer {
    call(
        router,
        "DELETE",
        &format!("/DeleteResourcePolicy?resourceArn={resource_arn}"),
        None,
    )
    .await
}

/// Every resource-policy operation, invoked against one ARN: the three the model binds a
/// `ResourceArn` of an entity resource to.
async fn policy_operations(router: &MultiServiceRouter, arn: &str) -> Vec<(&'static str, Answer)> {
    vec![
        (
            "PutResourcePolicy",
            put_resource_policy(router, arn, MINIMAL_POLICY_DOCUMENT).await,
        ),
        ("GetResourcePolicy", get_resource_policy(router, arn).await),
        (
            "DeleteResourcePolicy",
            delete_resource_policy(router, arn).await,
        ),
    ]
}

/// An AMI delivery option an assessment of the product can read, with every member a
/// satisfied control reads.
fn ami_version() -> Value {
    json!({
        "Version": {"VersionTitle": "1.0", "ReleaseNotes": "first release"},
        "DeliveryOptions": [{"Details": {"AmiDeliveryOptionDetails": {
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
        }}}],
    })
}

/// Create one entity per `(entity_type, details)` through ONE change set and answer the
/// entity ids in the order asked for, beside the id of the change set that created them.
async fn created_entities(
    router: &MultiServiceRouter,
    specs: &[(&str, Value)],
) -> (Vec<String>, String) {
    let changes: Vec<Value> = specs
        .iter()
        .map(|(entity_type, details)| {
            json!({
                "ChangeType": "AddDeliveryOptions",
                "Entity": {"Type": format!("{entity_type}@1.0")},
                "DetailsDocument": details,
            })
        })
        .collect();
    let started = call(
        router,
        "POST",
        "/StartChangeSet",
        Some(json!({"Catalog": CATALOG, "ChangeSet": changes})),
    )
    .await;
    assert_eq!(
        started.status, 200,
        "the fixture's change set must be accepted, got {} with {:?}",
        started.status, started.body
    );
    let change_set_id = started.text("/ChangeSetId");

    // The change set is asynchronous, so the fixture waits for the CONDITION it needs —
    // the change set having succeeded, which is what makes its entities exist — and reads
    // the entities it created off its own summary.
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
                specs.len(),
                "the fixture's change set must report one entity per change, got {summary:?}"
            );
            return (ids, change_set_id);
        }
        assert!(
            status != "FAILED" && Instant::now() < deadline,
            "the fixture's change set must succeed, got {status:?} with {summary:?}"
        );
        std::thread::sleep(POLL_INTERVAL);
    }
}

/// The ARN the service minted for the entity it holds under `entity_id`.
async fn entity_arn(router: &MultiServiceRouter, entity_id: &str) -> String {
    let described = call(
        router,
        "GET",
        &format!("/DescribeEntity?catalog={CATALOG}&entityId={entity_id}"),
        None,
    )
    .await;
    assert_eq!(
        described.status, 200,
        "the created entity {entity_id} must be readable, got {} with {:?}",
        described.status, described.body
    );
    described.text("/EntityArn")
}

/// Start an assessment of `entity_id` and answer the id and the ARN of the assessment the
/// catalog now holds, read back off the assessment's own describe.
async fn started_assessment(router: &MultiServiceRouter, entity_id: &str) -> (String, String) {
    let started = call(
        router,
        "POST",
        "/StartAssessment",
        Some(json!({
            "Catalog": CATALOG,
            "EntityId": entity_id,
            "FrameworkId": AMI_FRAMEWORK,
        })),
    )
    .await;
    assert_eq!(
        started.status, 200,
        "starting the fixture's assessment must be accepted, got {} with {:?}",
        started.status, started.body
    );
    let assessment_id = started.text("/AssessmentId");

    let described = call(
        router,
        "POST",
        "/DescribeAssessment",
        Some(json!({"Catalog": CATALOG, "AssessmentIdentifier": assessment_id})),
    )
    .await;
    assert_eq!(
        described.status, 200,
        "the started assessment {assessment_id} must be held by the catalog, got {} with {:?}",
        described.status, described.body
    );
    let arn = described.text("/AssessmentArn");
    assert!(
        !assessment_id.is_empty() && !arn.is_empty(),
        "the started assessment must be named by an id and an ARN, got {assessment_id:?} \
         and {arn:?}"
    );
    (assessment_id, arn)
}

/// An ARN of this catalog's own form, naming `id` under `resource_type`.
fn catalog_arn(resource_type: &str, id: &str) -> String {
    format!("arn:aws:aws-marketplace:{REGION}:{ACCOUNT}:{CATALOG}/{resource_type}/{id}")
}

/// The id portion of a resource ARN: the last `/`-separated segment of its resource field,
/// which is what a refusal naming the resource names.
fn resource_id_of(arn: &str) -> String {
    arn.rsplit('/').next().unwrap_or(arn).to_string()
}

/// The sentence this service states a missing entity in, naming the id that was asked for —
/// the one form every "does not exist" refusal of this service follows.
fn entity_missing(id: &str) -> String {
    format!("Requested entity '{id}' does not exist.")
}

/// Every resource-policy operation refuses, alike and with the same sentence, a resource ARN
/// whose id this catalog holds under another resource KIND or another entity type — an
/// assessment id and a change set id addressed under an entity type, an entity id addressed
/// under another entity type and under each other kind's type, and each held id under its own
/// non-entity kind — and such a refusal leaves the held entity's policy and the held
/// resources themselves exactly as they were.
///
/// The rows differ along the kind the id is held as, the resource type the ARN names it
/// under, and the entity type.
#[tokio::test]
async fn the_resource_policy_operations_refuse_an_id_held_under_another_kind() {
    let router = emulator();
    let (entity_ids, change_set_id) = created_entities(
        &router,
        &[
            ("AmiProduct", ami_version()),
            ("Offer", json!({"Name": "an offer", "ProductId": "prod-1"})),
        ],
    )
    .await;
    let (product_id, offer_id) = (entity_ids[0].clone(), entity_ids[1].clone());
    let product_arn = entity_arn(&router, &product_id).await;
    let offer_arn = entity_arn(&router, &offer_id).await;
    let (assessment_id, assessment_arn) = started_assessment(&router, &product_id).await;

    // A resource that IS held under the type its ARN names, carrying a policy, so each
    // refusal below is shown to be about the ARN rather than about the operation — and to
    // leave that policy alone.
    let attached = put_resource_policy(&router, &product_arn, MINIMAL_POLICY_DOCUMENT).await;
    assert_eq!(
        attached.status, 200,
        "attaching a policy to the held entity must answer 200, got {} with {:?}",
        attached.status, attached.body
    );

    // (case, the ARN). The entity types are ones this catalog has
    // (`smithy_query(query="doc", shape="ListEntitiesRequest", member="EntityType")`).
    let rows: Vec<(String, String)> = vec![
        (
            "the held assessment's id under the entity type it assesses".to_string(),
            catalog_arn("AmiProduct", &assessment_id),
        ),
        (
            "the held assessment's id under another entity type".to_string(),
            catalog_arn("SaaSProduct", &assessment_id),
        ),
        (
            "the held assessment's id under a further entity type".to_string(),
            catalog_arn("Solution", &assessment_id),
        ),
        (
            "the held assessment's id as a change set".to_string(),
            catalog_arn(CHANGE_SET_RESOURCE_TYPE, &assessment_id),
        ),
        (
            "the held assessment's own ARN".to_string(),
            assessment_arn.clone(),
        ),
        (
            "the held change set's id under an entity type".to_string(),
            catalog_arn("AmiProduct", &change_set_id),
        ),
        (
            "the held change set's id under another entity type".to_string(),
            catalog_arn("Offer", &change_set_id),
        ),
        (
            "the held change set's id as an assessment".to_string(),
            catalog_arn(ASSESSMENT_RESOURCE_TYPE, &change_set_id),
        ),
        (
            "the held product's id under another entity type".to_string(),
            catalog_arn("SaaSProduct", &product_id),
        ),
        (
            "the held product's id as a change set".to_string(),
            catalog_arn(CHANGE_SET_RESOURCE_TYPE, &product_id),
        ),
        (
            "the held product's id as an assessment".to_string(),
            catalog_arn(ASSESSMENT_RESOURCE_TYPE, &product_id),
        ),
        (
            "the held offer's id under another entity type".to_string(),
            catalog_arn("AmiProduct", &offer_id),
        ),
        (
            "the held offer's id as an assessment".to_string(),
            catalog_arn(ASSESSMENT_RESOURCE_TYPE, &offer_id),
        ),
    ];

    for (case, arn) in rows {
        let missing = entity_missing(&resource_id_of(&arn));
        // Twice, so a refusal is shown to leave nothing behind that a second call reads
        // differently.
        for round in 0..2 {
            for (operation, refused) in policy_operations(&router, &arn).await {
                assert_eq!(
                    (
                        refused.status,
                        refused.error_code().to_string(),
                        refused.content_type.clone(),
                        refused.errortype.clone(),
                        refused.message(),
                    ),
                    (
                        404,
                        "ResourceNotFoundException".to_string(),
                        JSON.to_string(),
                        "ResourceNotFoundException".to_string(),
                        missing.clone(),
                    ),
                    "case {case:?}/{operation} round {round} on {arn:?}: an ARN whose id this \
                     catalog holds under another kind or type names no entity resource and \
                     must be refused 404 ResourceNotFoundException naming the id asked for, \
                     got {} {:?} with {:?}",
                    refused.status,
                    refused.error_code(),
                    refused.body
                );
            }
        }

        // Nothing the refused calls touched: the entity still carries exactly the document
        // that was attached to it.
        let held = get_resource_policy(&router, &product_arn).await;
        assert_eq!(
            (held.status, held.text("/Policy")),
            (200, MINIMAL_POLICY_DOCUMENT.to_string()),
            "case {case:?}: a refused call must leave the held entity's policy alone, got {} \
             with {:?}",
            held.status,
            held.body
        );
    }

    // And the other entity, held under the type ITS ARN names, is served throughout: what
    // the refusals above answered is the contradiction between the ARN and the record, not
    // the entity type the ARN carries.
    let served = get_resource_policy(&router, &offer_arn).await;
    assert_eq!(
        (served.status, served.text("/Policy")),
        (200, EMPTY_POLICY_DOCUMENT.to_string()),
        "the held Offer entity must still be reported for, got {} with {:?}",
        served.status,
        served.body
    );

    // The resources the refused ARNs named ids of are still what the catalog holds them as:
    // a policy call neither created nor removed a resource. The assessment is reported
    // through the resource-ARN surface it DOES carry — its tags — which is what makes the
    // refusals above about the KIND rather than about a resource the catalog lacks.
    let listed = call(
        &router,
        "POST",
        "/ListTagsForResource",
        Some(json!({"ResourceArn": assessment_arn})),
    )
    .await;
    assert_eq!(
        (listed.status, listed.text("/ResourceArn")),
        (200, assessment_arn.clone()),
        "the assessment must still be held under the ARN the service minted, got {} with {:?}",
        listed.status,
        listed.body
    );
    let described = call(
        &router,
        "GET",
        &format!("/DescribeChangeSet?catalog={CATALOG}&changeSetId={change_set_id}"),
        None,
    )
    .await;
    assert_eq!(
        described.status, 200,
        "the change set must still be held after the refusals, got {} with {:?}",
        described.status, described.body
    );
}

/// The ids the catalog holds NO record of contradict nothing, so every resource-policy
/// operation still serves them whatever form the id has — including the form this catalog
/// mints its assessment and change set ids in, since what refuses an ARN is the RECORD the
/// catalog holds under that id and not the id's spelling — and an ARN naming a held entity
/// under its own type is served as well.
///
/// The rows differ along the entity type, the form of the id, and whether the id is held.
#[tokio::test]
async fn the_resource_policy_operations_serve_an_id_no_record_contradicts() {
    let router = emulator();
    let (entity_ids, _) = created_entities(
        &router,
        &[
            ("AmiProduct", ami_version()),
            ("Offer", json!({"Name": "an offer", "ProductId": "prod-1"})),
        ],
    )
    .await;
    let product_arn = entity_arn(&router, &entity_ids[0]).await;
    let offer_arn = entity_arn(&router, &entity_ids[1]).await;
    // The assessment is started so that an unheld id in the very same FORM is shown to be
    // served while the held one is refused.
    let (assessment_id, _) = started_assessment(&router, &entity_ids[0]).await;

    // (case, the ARN): the two entities the catalog holds under their own types, and ids of
    // several forms the catalog holds no record of.
    let rows: Vec<(String, String)> = vec![
        ("the held AmiProduct entity".to_string(), product_arn.clone()),
        ("the held Offer entity".to_string(), offer_arn.clone()),
        (
            "an AmiProduct id nothing created".to_string(),
            catalog_arn("AmiProduct", "prod-b2c3d4e5f6g7h"),
        ),
        (
            "a SaaSProduct id nothing created".to_string(),
            catalog_arn("SaaSProduct", "ent-000000009999"),
        ),
        (
            "an entity id in the assessment id form that nothing started".to_string(),
            catalog_arn("AmiProduct", "assessment-000000009999"),
        ),
        (
            "an entity id in the change set id form that nothing started".to_string(),
            catalog_arn("Solution", "cs-000000009999"),
        ),
    ];

    assert!(
        !rows
            .iter()
            .any(|(_, arn)| resource_id_of(arn) == assessment_id),
        "no row may name the assessment the catalog does hold, got {assessment_id:?}"
    );

    for (case, arn) in rows {
        let fresh = get_resource_policy(&router, &arn).await;
        assert_eq!(
            (fresh.status, fresh.text("/Policy")),
            (200, EMPTY_POLICY_DOCUMENT.to_string()),
            "case {case:?}: an ARN no record of this catalog contradicts must report the \
             empty policy document, got {} with {:?}",
            fresh.status,
            fresh.body
        );

        let attached = put_resource_policy(&router, &arn, MINIMAL_POLICY_DOCUMENT).await;
        let read = get_resource_policy(&router, &arn).await;
        // An attach writes state, so it is served only for a resource this catalog really
        // holds; the report and the clear are served for either.
        let holds = arn == product_arn || arn == offer_arn;
        if holds {
            assert_eq!(
                (attached.status, attached.content_type.as_str()),
                (200, JSON),
                "case {case:?}: attaching to a held entity must answer 200 application/json, \
                 got {} {:?} with {:?}",
                attached.status,
                attached.content_type,
                attached.body
            );
            assert_eq!(
                (read.status, read.text("/Policy")),
                (200, MINIMAL_POLICY_DOCUMENT.to_string()),
                "case {case:?}: the report must be the document that was attached, got {} \
                 with {:?}",
                read.status,
                read.body
            );
        } else {
            assert_eq!(
                (attached.status, attached.error_code()),
                (404, "ResourceNotFoundException"),
                "case {case:?}: attaching to an entity this catalog does not hold must be \
                 refused 404 ResourceNotFoundException, got {} {:?} with {:?}",
                attached.status,
                attached.error_code(),
                attached.body
            );
            assert_eq!(
                (read.status, read.text("/Policy")),
                (200, EMPTY_POLICY_DOCUMENT.to_string()),
                "case {case:?}: the report of an unheld entity must stay the empty policy \
                 document, got {} with {:?}",
                read.status,
                read.body
            );
        }

        let cleared = delete_resource_policy(&router, &arn).await;
        assert_eq!(
            (cleared.status, cleared.content_type.as_str(), &cleared.body),
            (200, JSON, &json!({})),
            "case {case:?}: clearing must answer 200 application/json with an empty document, \
             got {} {:?} with {:?}",
            cleared.status,
            cleared.content_type,
            cleared.body
        );

        let after_clear = get_resource_policy(&router, &arn).await;
        assert_eq!(
            (after_clear.status, after_clear.text("/Policy")),
            (200, EMPTY_POLICY_DOCUMENT.to_string()),
            "case {case:?}: a cleared resource must report the empty policy document again, \
             got {} with {:?}",
            after_clear.status,
            after_clear.body
        );
    }
}
