// SPDX-License-Identifier: CC0-1.0

//! The id the catalog ASSIGNS a delivery option submitted without one, end to end over
//! HTTP.
//!
//! Every assertion here goes through the router, so each case exercises routing,
//! deserialization, the handler, the persisted state and serialization — the same path a
//! client takes. Nothing seeds the store: every id read back is one a change set
//! submitted or the catalog assigned.
//!
//! The rule under test: an id this catalog assigns a resource is never an id already in
//! play — one a record it holds carries, or one a run still in flight submitted — so each
//! assigned delivery-option id names exactly ONE delivery option. A delivery-option id is
//! documented unique on the members that report and select by it
//! (`AMISecuritySummary$DeliveryOptionId` is "The unique ID of the delivery option that
//! was evaluated", `AMISecurityFilters$DeliveryOptionId` "The unique ID of the delivery
//! option whose AMI Security assessments you want to list"), while a change's details are
//! opaque JSON, so a caller may submit an option whose own id lies anywhere inside the
//! form the catalog assigns from — and what it assigns next has to step past it.
//!
//! Nothing here waits a fixed span or asserts on the wall clock: each wait polls the
//! service until the condition it waits for holds, under a generous deadline.

use std::collections::BTreeSet;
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

/// The prefix of every delivery-option id this catalog assigns, as its minter spells one
/// (`mint_delivery_option_id` in the service's `state.rs`). Spelled out here rather than
/// imported, so a changed form fails this test instead of following it; the ids the cases
/// submit are then counted on from an id the catalog itself assigned, never written out.
const ASSIGNED_ID_PREFIX: &str = "do-";

/// How long a poll waits for a condition the clock owes before giving up: far longer than
/// any span this service schedules, so a loaded host waits rather than failing.
const POLL_DEADLINE: Duration = Duration::from_secs(60);

/// How long a poll sleeps between looks. Only ever slept INSIDE a poll loop.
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

/// One AMI delivery option carrying every member the framework's controls read, and the
/// id `id` when one is given — a change submits an option with an id to update the option
/// that id names, and without one to have the catalog assign it an id.
fn ami_option(id: Option<&str>) -> Value {
    let mut option = json!({
        "Details": {"AmiDeliveryOptionDetails": {
            "AmiSource": {
                "AmiId": "ami-0abcdef1234567890",
                "AccessRoleArn": "arn:aws:iam::123456789012:role/MarketplaceScan",
                "UserName": "ec2-user",
            },
            "SecurityGroups": [{"IpProtocol": "tcp", "IpRanges": ["10.0.0.0/16"]}],
            "UsageInstructions": "Connect over SSH.",
        }},
    });
    if let Some(id) = id {
        option["Id"] = json!(id);
    }
    option
}

/// The details of a change submitting `options` as a product version.
fn version_with(options: Vec<Value>) -> Value {
    json!({
        "Version": {"VersionTitle": "1.0"},
        "DeliveryOptions": options,
    })
}

/// Start an `APPLY` change set of ONE change creating an AMI product that submits
/// `options`, and answer the change set's id without waiting for it.
async fn start_product(router: &MultiServiceRouter, options: Vec<Value>) -> String {
    let started = call(
        router,
        "POST",
        "/StartChangeSet",
        Some(json!({
            "Catalog": CATALOG,
            "ChangeSet": [{
                "ChangeType": "AddDeliveryOptions",
                "Entity": {"Type": "AmiProduct@1.0"},
                "DetailsDocument": version_with(options),
            }],
        })),
    )
    .await;
    assert_eq!(
        started.status, 200,
        "starting the change set must be accepted, got {} with {:?}",
        started.status, started.body
    );
    started.text("/ChangeSetId")
}

/// Wait until change set `change_set_id` has succeeded, and answer the id of the entity
/// it created. The wait is for the CONDITION — the status the service reports — under a
/// deadline generous enough for a loaded host.
async fn succeeded_entity(router: &MultiServiceRouter, change_set_id: &str) -> String {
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
            .find(|item| item["ChangeSetId"].as_str() == Some(change_set_id))
            .unwrap_or_else(|| {
                panic!(
                    "the change set {change_set_id} must be listed, got {:?}",
                    listed.body
                )
            });
        let status = summary["Status"].as_str().unwrap_or_default().to_string();
        if status == "SUCCEEDED" {
            let entity_id = summary["EntityIdList"][0]
                .as_str()
                .unwrap_or_default()
                .to_string();
            assert!(
                !entity_id.is_empty(),
                "the change set {change_set_id} must name the entity it created, \
                 got {summary:?}"
            );
            return entity_id;
        }
        assert!(
            status != "FAILED" && Instant::now() < deadline,
            "the change set {change_set_id} must succeed, got {status:?} with {summary:?}"
        );
        std::thread::sleep(POLL_INTERVAL);
    }
}

/// Create one AMI product submitting `options`, and answer the entity's id.
async fn created_product(router: &MultiServiceRouter, options: Vec<Value>) -> String {
    let change_set_id = start_product(router, options).await;
    succeeded_entity(router, &change_set_id).await
}

/// The delivery-option ids the entity `entity_id` carries, in the order its details hold
/// them — what `DescribeEntity` reports a caller.
async fn carried_option_ids(router: &MultiServiceRouter, entity_id: &str) -> Vec<String> {
    let entity = call(
        router,
        "GET",
        &format!("/DescribeEntity?catalog={CATALOG}&entityId={entity_id}"),
        None,
    )
    .await;
    assert_eq!(
        entity.status, 200,
        "the entity {entity_id} must be readable, got {} with {:?}",
        entity.status, entity.body
    );
    let details: Value = serde_json::from_str(&entity.text("/Details")).unwrap_or_else(|error| {
        panic!(
            "the Details of {entity_id} must be the JSON document the change submitted \
             ({error}): {:?}",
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

/// The `(AssessmentId, EntityId)` pairs `ListAssessments` selects for the delivery option
/// `option_id`, through the framework filter documented for exactly this.
async fn assessments_of_option(
    router: &MultiServiceRouter,
    option_id: &str,
) -> Vec<(String, String)> {
    let listed = call(
        router,
        "POST",
        "/ListAssessments",
        Some(json!({
            "Catalog": CATALOG,
            "MaxResults": 100,
            "FrameworkFilters": {"AMISecurityFilters": {"DeliveryOptionId": option_id}},
        })),
    )
    .await;
    assert_eq!(
        listed.status, 200,
        "listing the assessments of delivery option {option_id} must answer 200, \
         got {} with {:?}",
        listed.status, listed.body
    );
    listed
        .list("/AssessmentSummaryList")
        .iter()
        .map(|summary| {
            (
                summary["AssessmentId"].as_str().unwrap_or_default().to_string(),
                summary
                    .pointer("/AssessmentTargetSummary/EntityId")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
            )
        })
        .collect()
}

/// The id the catalog assigns `ahead` options after it assigned `id`.
///
/// An assigned id is [`ASSIGNED_ID_PREFIX`] and a fixed-width hexadecimal counter that
/// advances by one per option the catalog names, so counting on from an id it assigned
/// itself lands on the ids it is ABOUT to assign, wherever its counter stands — which is
/// how the cases below submit an id inside the catalog's own namespace without writing
/// one out.
fn next_assigned(id: &str, ahead: u64) -> String {
    let digits = id.strip_prefix(ASSIGNED_ID_PREFIX).unwrap_or_else(|| {
        panic!("an assigned delivery-option id starts with {ASSIGNED_ID_PREFIX:?}, got {id:?}")
    });
    let seq = u64::from_str_radix(digits, 16).unwrap_or_else(|error| {
        panic!("an assigned delivery-option id ends in hex digits ({error}), got {id:?}")
    });
    let width = digits.len();
    format!(
        "{ASSIGNED_ID_PREFIX}{:0width$x}",
        seq + ahead,
        width = width
    )
}

/// Every id the catalog assigned or a change submitted, beside the entity carrying it,
/// addresses exactly ONE delivery option: the filter selects one assessment for it, of
/// that entity.
async fn assert_each_id_names_one_option(
    router: &MultiServiceRouter,
    case: &str,
    in_play: &[(String, String)],
) {
    let distinct: BTreeSet<&String> = in_play.iter().map(|(id, _)| id).collect();
    assert_eq!(
        distinct.len(),
        in_play.len(),
        "case {case:?}: every delivery option of this catalog carries its own id, \
         got {in_play:?}"
    );
    for (option_id, entity_id) in in_play {
        let selected = assessments_of_option(router, option_id).await;
        assert_eq!(
            selected.len(),
            1,
            "case {case:?}: the delivery-option filter for {option_id:?} selects that \
             option's assessment alone, got {selected:?}"
        );
        assert_eq!(
            selected[0].1,
            *entity_id,
            "case {case:?}: the assessment selected for {option_id:?} is the one of the \
             entity carrying that option, got {selected:?}"
        );
    }
}

/// An id the catalog ASSIGNS a delivery option is never an id already in play, so it names
/// one option however far ahead of the counter a change submitted an id of the catalog's
/// own form.
///
/// The rows differ along what the rule generalises over: how far past the counter the
/// submitted ids lie, how many consecutive candidates they block, and how many options the
/// following change leaves for the catalog to name.
#[tokio::test]
async fn an_assigned_delivery_option_id_is_never_one_already_in_play() {
    let rows: &[(&str, &[u64], usize)] = &[
        ("the very next id the catalog would assign", &[1], 1),
        ("an id two ahead, leaving the one between free", &[2], 2),
        ("a run of three consecutive ids ahead", &[1, 2, 3], 2),
        ("one id far ahead of the counter", &[9], 3),
    ];

    for (case, ahead, to_assign) in rows {
        let router = emulator();

        // One option submitted without an id, so the catalog assigns one: its spelling
        // and the position of the counter are READ from what the catalog answered.
        let seed_entity = created_product(&router, vec![ami_option(None)]).await;
        let seed_ids = carried_option_ids(&router, &seed_entity).await;
        assert_eq!(
            seed_ids.len(),
            1,
            "case {case:?}: the first entity carries the one option it submitted, \
             got {seed_ids:?}"
        );
        let seed_id = seed_ids[0].clone();
        assert!(
            seed_id.starts_with(ASSIGNED_ID_PREFIX),
            "case {case:?}: an assigned id carries the catalog's prefix, got {seed_id:?}"
        );

        // A second product whose options submit ids the counter has not reached yet,
        // which they keep — the change is naming the options itself.
        let submitted: Vec<String> = ahead
            .iter()
            .map(|step| next_assigned(&seed_id, *step))
            .collect();
        let submitting_entity = created_product(
            &router,
            submitted
                .iter()
                .map(|id| ami_option(Some(id.as_str())))
                .collect(),
        )
        .await;
        assert_eq!(
            carried_option_ids(&router, &submitting_entity).await,
            submitted,
            "case {case:?}: an option submitted with an id keeps it"
        );

        // A third product leaving every option for the catalog to name: the ids it
        // assigns step past the ones already in play.
        let assigned_entity =
            created_product(&router, (0..*to_assign).map(|_| ami_option(None)).collect()).await;
        let assigned = carried_option_ids(&router, &assigned_entity).await;
        assert_eq!(
            assigned.len(),
            *to_assign,
            "case {case:?}: the catalog names every option submitted without an id, \
             got {assigned:?}"
        );
        for id in &assigned {
            assert!(
                !id.is_empty() && id != &seed_id && !submitted.contains(id),
                "case {case:?}: the assigned id {id:?} is none of the ids already in play \
                 ({seed_id:?}, {submitted:?})"
            );
        }

        let mut in_play: Vec<(String, String)> = vec![(seed_id.clone(), seed_entity.clone())];
        in_play.extend(
            submitted
                .iter()
                .map(|id| (id.clone(), submitting_entity.clone())),
        );
        in_play.extend(
            assigned
                .iter()
                .map(|id| (id.clone(), assigned_entity.clone())),
        );
        assert_each_id_names_one_option(&router, case, &in_play).await;
    }
}

/// The ids a run still IN FLIGHT submitted are in play as well: a change set started
/// while another is still running is assigned no id that other one named, so the two runs
/// never name one delivery option.
#[tokio::test]
async fn two_runs_in_flight_never_name_one_delivery_option() {
    let router = emulator();

    let seed_entity = created_product(&router, vec![ami_option(None)]).await;
    let seed_ids = carried_option_ids(&router, &seed_entity).await;
    let seed_id = seed_ids
        .first()
        .cloned()
        .unwrap_or_else(|| panic!("the first entity carries one option, got {seed_ids:?}"));

    // Both change sets are started before either has settled: the first submits the ids
    // the catalog is about to reach, the second leaves its options for the catalog to
    // name.
    let submitted = [next_assigned(&seed_id, 1), next_assigned(&seed_id, 2)];
    let submitting_run = start_product(
        &router,
        submitted
            .iter()
            .map(|id| ami_option(Some(id.as_str())))
            .collect(),
    )
    .await;
    let assigning_run =
        start_product(&router, vec![ami_option(None), ami_option(None)]).await;

    let submitting_entity = succeeded_entity(&router, &submitting_run).await;
    let assigning_entity = succeeded_entity(&router, &assigning_run).await;
    assert_eq!(
        carried_option_ids(&router, &submitting_entity).await,
        submitted.to_vec(),
        "the run that named its own options keeps those ids"
    );
    let assigned = carried_option_ids(&router, &assigning_entity).await;
    for id in &assigned {
        assert!(
            !id.is_empty() && id != &seed_id && !submitted.contains(id),
            "the id {id:?} assigned while another run was in flight is none of the ids \
             that run had in play ({seed_id:?}, {submitted:?})"
        );
    }

    let mut in_play: Vec<(String, String)> = vec![(seed_id, seed_entity)];
    in_play.extend(
        submitted
            .iter()
            .map(|id| (id.clone(), submitting_entity.clone())),
    );
    in_play.extend(
        assigned
            .iter()
            .map(|id| (id.clone(), assigning_entity.clone())),
    );
    assert_each_id_names_one_option(&router, "two runs in flight at once", &in_play).await;
}
