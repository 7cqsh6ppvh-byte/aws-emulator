// SPDX-License-Identifier: CC0-1.0

//! What the changes of ONE change set claim about ONE entity, end to end over HTTP.
//!
//! The rule under test: a change's details member is a CLAIM on an attribute of its entity
//! only where the entity's own type reads that attribute from that member — its name from
//! the member its own type names a name under (`ProductTitle` on the five product
//! summaries, `Name` on the summaries beside them) and its visibility from `Visibility` —
//! so two changes giving one attribute of one entity two different values cannot both be
//! applied and fail the change set, while two changes giving a different value at any
//! member no attribute of that type is read from are MERGED, the last one standing. Which
//! of the two name spellings a change happens to use decides nothing: what decides is
//! whether the entity's own type reads its name from that member.
//!
//! Every assertion goes through the router, so each case exercises routing,
//! deserialization, the handler, the persisted state and serialization.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Map, Value};
use service_com_amazonaws_marketplacecatalog_awsmpseymour::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The catalog every operation's `Catalog` member documents as its fixed value.
const CATALOG: &str = "AWSMarketplace";

/// A SigV4 credential scope naming this service's signing name (`aws-marketplace`).
const SIGNED_FOR_EU_WEST_1: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEXAMPLE/20260101/eu-west-1/aws-marketplace/aws4_request, \
     SignedHeaders=host, Signature=abc";

/// The details member the five product types name an entity's name under, read off
/// `AmiProductSummary$ProductTitle` and the four product summaries beside it
/// (`smithy_query(query="shape", shape="AmiProductSummary")`).
const PRODUCT_TITLE: &str = "ProductTitle";

/// The details member every other type names it under, read off `OfferSummary$Name`,
/// `OfferSetSummary$Name` and `ResaleAuthorizationSummary$Name`
/// (`smithy_query(query="shape", shape="OfferSummary,OfferSetSummary,\
/// ResaleAuthorizationSummary")`) — the member `EntitySummary$Name` itself carries.
const NAME: &str = "Name";

/// The details member every type's summary and `*VisibilityFilter` names an entity's
/// visibility under (`AmiProductSummary$Visibility`, `AmiProductVisibilityFilter`).
const VISIBILITY: &str = "Visibility";

/// The entity types whose per-type summary names the entity's name `ProductTitle`: the
/// five `*ProductSummary` members of `EntitySummary` (`smithy_query(query="shape",
/// shape="EntitySummary")`). Every other type's summary names it `Name`, which is also the
/// member `EntitySummary$Name` carries for a type whose summary names neither.
const PRODUCT_TITLE_TYPES: &[&str] = &[
    "AmiProduct",
    "ContainerProduct",
    "DataProduct",
    "MachineLearningProduct",
    "SaaSProduct",
];

/// How long a poll may keep looking before the test gives up. Generous on purpose: the
/// condition is what is waited for, never a span.
const POLL_DEADLINE: Duration = Duration::from_secs(60);

/// How long a poll waits between two looks. Only ever slept INSIDE a poll loop.
const POLL_PAUSE: Duration = Duration::from_millis(20);

/// The details member an entity of `entity_type` carries its name in, under the rule the
/// model's summaries state.
fn name_member(entity_type: &str) -> &'static str {
    if PRODUCT_TITLE_TYPES.contains(&entity_type) {
        PRODUCT_TITLE
    } else {
        NAME
    }
}

/// The change type that creates an entity of `entity_type`, as this catalog's change-type
/// catalogue names them.
fn create_change_type(entity_type: &str) -> &'static str {
    match entity_type {
        "Offer" | "OfferSet" => "CreateOffer",
        "ResaleAuthorization" => "CreateResaleAuthorization",
        _ => "CreateProduct",
    }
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
    /// The string at `pointer`, or the empty string.
    fn text(&self, pointer: &str) -> String {
        self.body
            .pointer(pointer)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }

    /// The array at `pointer`, or an empty one.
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

async fn start_change_set(router: &MultiServiceRouter, request: Value) -> Answer {
    call(router, "POST", "/StartChangeSet", Some(request)).await
}

async fn describe_change_set(router: &MultiServiceRouter, id: &str) -> Answer {
    call(
        router,
        "GET",
        &format!("/DescribeChangeSet?catalog={CATALOG}&changeSetId={id}"),
        None,
    )
    .await
}

async fn describe_entity(router: &MultiServiceRouter, entity_id: &str) -> Answer {
    call(
        router,
        "GET",
        &format!("/DescribeEntity?catalog={CATALOG}&entityId={entity_id}"),
        None,
    )
    .await
}

async fn list_entities(router: &MultiServiceRouter, request: Value) -> Answer {
    call(router, "POST", "/ListEntities", Some(request)).await
}

/// Read change set `id` until the clock has carried it to a terminal status, and answer
/// what `DescribeChangeSet` then reports. The wait is for the CONDITION, bounded by a
/// deadline generous enough for a loaded machine.
async fn described_once_terminal(router: &MultiServiceRouter, case: &str, id: &str) -> Answer {
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let described = describe_change_set(router, id).await;
        let status = described.text("/Status");
        if ["SUCCEEDED", "FAILED", "CANCELLED"].contains(&status.as_str()) {
            return described;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: change set {id} must reach a terminal status, last reported \
             {status:?} with {:?}",
            described.body
        );
        std::thread::sleep(POLL_PAUSE);
    }
}

/// Start one change set, wait for the end of its run, and answer what
/// `DescribeChangeSet` reports about it.
async fn run_change_set(router: &MultiServiceRouter, case: &str, request: Value) -> Answer {
    let started = start_change_set(router, request).await;
    assert_eq!(
        started.status, 200,
        "case {case:?}: a change set whose content only applying can judge must be accepted, \
         got {} with {:?}",
        started.status, started.body
    );
    described_once_terminal(router, case, &started.text("/ChangeSetId")).await
}

/// Create one entity of `entity_type` whose name member carries `name`, and answer its id.
async fn created_entity(router: &MultiServiceRouter, case: &str, entity_type: &str, name: &str) -> String {
    let described = run_change_set(
        router,
        case,
        json!({
            "Catalog": CATALOG,
            "ChangeSet": [{
                "ChangeType": create_change_type(entity_type),
                "Entity": {"Type": format!("{entity_type}@1.0")},
                "DetailsDocument": {name_member(entity_type): name},
            }],
        }),
    )
    .await;
    assert_eq!(
        described.text("/Status"),
        "SUCCEEDED",
        "case {case:?}: the fixture's entity must be created, got {:?}",
        described.body
    );
    // The one entity of its type the catalog now holds is the one that change created.
    let listed = list_entities(
        router,
        json!({"Catalog": CATALOG, "EntityType": entity_type, "MaxResults": 50}),
    )
    .await;
    let summaries = listed.list("/EntitySummaryList");
    assert_eq!(
        (listed.status, summaries.len()),
        (200, 1),
        "case {case:?}: the created entity must be listed, got {} with {:?}",
        listed.status,
        listed.body
    );
    let entity_id = summaries[0]["EntityId"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert!(
        !entity_id.is_empty(),
        "case {case:?}: the created entity must carry an id, got {:?}",
        summaries[0]
    );
    entity_id
}

/// The two changes a case submits against one entity, each carrying its own details.
fn two_changes(entity_type: &str, entity_id: &str, first: &Value, second: &Value) -> Value {
    json!({
        "Catalog": CATALOG,
        "ChangeSet": [
            {
                "ChangeType": "UpdateInformation",
                "Entity": {"Type": format!("{entity_type}@1.0"), "Identifier": entity_id},
                "DetailsDocument": first,
            },
            {
                "ChangeType": "UpdateDeliveryOptions",
                "Entity": {"Type": format!("{entity_type}@1.0"), "Identifier": entity_id},
                "DetailsDocument": second,
            },
        ],
    })
}

/// What the catalog does with the pair of changes a row submits.
#[derive(Debug, Clone, Copy)]
enum Outcome {
    /// The two changes claim one attribute of the entity twice, so the change set fails
    /// with a `FailureDescription` naming the member that attribute is read from.
    Contradicts(&'static str),
    /// The pair is applicable: the details are merged, the last change to name a member
    /// being the one that stands.
    Merges,
}

/// The members of `details`, as a map.
fn members(details: &Value) -> Map<String, Value> {
    details
        .as_object()
        .cloned()
        .expect("every row's details are a JSON object")
}

/// `ExceptionMessageContent`'s `@length(min: 1, max: 2048)` and `^(.)+$`.
fn is_message(value: &str) -> bool {
    !value.is_empty() && value.chars().count() <= 2048 && !value.contains('\n')
}

/// Two changes of one change set giving ONE attribute of one entity two different values
/// fail the change set, and two changes giving a different value at a member no attribute
/// of that entity's type is read from are merged instead.
///
/// The rows differ along what the rule generalises over: the attribute claimed (name,
/// visibility), the member spelling each change uses, whether the entity's own type reads
/// its name from that spelling, whether the two values agree, whether the two changes
/// claim the same attribute at all, and the entity type (a type whose summary names its
/// name `ProductTitle` and types whose summary names it `Name`).
#[tokio::test]
async fn two_changes_claiming_one_attribute_of_one_entity_fail_the_change_set() {
    // (case, entity type, the first change's details, the second change's details, outcome)
    let rows: Vec<(&str, &str, Value, Value, Outcome)> = vec![
        (
            "the name claimed twice, at the member a product type reads it from",
            "AmiProduct",
            json!({PRODUCT_TITLE: "left"}),
            json!({PRODUCT_TITLE: "right"}),
            Outcome::Contradicts(PRODUCT_TITLE),
        ),
        (
            "the name claimed twice, at the member an offer reads it from",
            "Offer",
            json!({NAME: "left"}),
            json!({NAME: "right"}),
            Outcome::Contradicts(NAME),
        ),
        (
            "the name claimed twice on a type whose summary names neither spelling",
            "Solution",
            json!({NAME: "left"}),
            json!({NAME: "right"}),
            Outcome::Contradicts(NAME),
        ),
        (
            "the visibility claimed twice, with a merged member beside it",
            "DataProduct",
            json!({VISIBILITY: "Draft", "Support": "email"}),
            json!({VISIBILITY: "Public", "Support": "phone"}),
            Outcome::Contradicts(VISIBILITY),
        ),
        (
            "a product given a different value at the member another type reads a name from",
            "SaaSProduct",
            json!({NAME: "left"}),
            json!({NAME: "right"}),
            Outcome::Merges,
        ),
        (
            "an offer given a different value at the member a product type reads a name from",
            "Offer",
            json!({PRODUCT_TITLE: "left"}),
            json!({PRODUCT_TITLE: "right"}),
            Outcome::Merges,
        ),
        (
            "a product's name claimed once, the other spelling given another value",
            "AmiProduct",
            json!({PRODUCT_TITLE: "left"}),
            json!({NAME: "right"}),
            Outcome::Merges,
        ),
        (
            "a resale authorization's name claimed once, the other spelling given another \
             value",
            "ResaleAuthorization",
            json!({PRODUCT_TITLE: "left"}),
            json!({NAME: "right"}),
            Outcome::Merges,
        ),
        (
            "the name claimed twice with the same value",
            "MachineLearningProduct",
            json!({PRODUCT_TITLE: "agreed"}),
            json!({PRODUCT_TITLE: "agreed"}),
            Outcome::Merges,
        ),
        (
            "two different attributes of the one entity",
            "ContainerProduct",
            json!({PRODUCT_TITLE: "titled"}),
            json!({VISIBILITY: "Public"}),
            Outcome::Merges,
        ),
        (
            "a member no attribute of the entity is read from, given different values",
            "OfferSet",
            json!({"Support": "email"}),
            json!({"Support": "phone"}),
            Outcome::Merges,
        ),
    ];

    for (case, entity_type, first, second, outcome) in rows {
        let router = emulator();
        let entity_id = created_entity(&router, case, entity_type, "the name it was created with").await;
        let before = describe_entity(&router, &entity_id).await;

        let described = run_change_set(
            &router,
            case,
            two_changes(entity_type, &entity_id, &first, &second),
        )
        .await;

        match outcome {
            Outcome::Contradicts(member) => {
                assert_eq!(
                    described.text("/Status"),
                    "FAILED",
                    "case {case:?}: a change set claiming one attribute twice must fail, got \
                     {:?}",
                    described.body
                );
                assert_eq!(
                    described.text("/FailureCode"),
                    "CLIENT_ERROR",
                    "case {case:?}: the contradiction is in the request, got {:?}",
                    described.body
                );
                let description = described.text("/FailureDescription");
                assert!(
                    is_message(&description),
                    "case {case:?}: a failure belonging to no one change must be described on \
                     the change set, got {description:?}"
                );
                for named in [member, entity_id.as_str()] {
                    assert!(
                        description.contains(named),
                        "case {case:?}: the description must name {named:?}, got \
                         {description:?}"
                    );
                }
                for value in [&first, &second] {
                    let claimed = members(value)[member].to_string();
                    assert!(
                        description.contains(&claimed),
                        "case {case:?}: the description must carry the claimed value \
                         {claimed:?}, got {description:?}"
                    );
                }
                for summary in described.list("/ChangeSet") {
                    assert_eq!(
                        summary.get("ErrorDetailList"),
                        None,
                        "case {case:?}: each change is applicable on its own, so none carries \
                         an error, got {summary:?}"
                    );
                }
                let after = describe_entity(&router, &entity_id).await;
                assert_eq!(
                    after.body, before.body,
                    "case {case:?}: a failed change set must leave the entity it named alone"
                );
            }
            Outcome::Merges => {
                assert_eq!(
                    described.text("/Status"),
                    "SUCCEEDED",
                    "case {case:?}: changes the catalog can apply together must be applied, \
                     got {:?}",
                    described.body
                );
                assert_eq!(
                    described.body.pointer("/FailureDescription"),
                    None,
                    "case {case:?}: an applied change set describes no failure, got {:?}",
                    described.body
                );

                // The merge: the entity holds the value of the LAST change to name each
                // member, over the details it was created with.
                let mut expected = Map::new();
                expected.insert(
                    name_member(entity_type).to_string(),
                    json!("the name it was created with"),
                );
                for change in [&first, &second] {
                    for (member, value) in members(change) {
                        expected.insert(member, value);
                    }
                }
                let applied = describe_entity(&router, &entity_id).await;
                for (member, value) in &expected {
                    assert_eq!(
                        applied.body.pointer(&format!("/DetailsDocument/{member}")),
                        Some(value),
                        "case {case:?}: the last change to name {member} is the one that \
                         stands, got {:?}",
                        applied.body
                    );
                }

                // And the name the catalog reports is the value at the member this
                // entity's own type reads its name from, whatever the other spelling holds.
                let listed = list_entities(
                    &router,
                    json!({"Catalog": CATALOG, "EntityType": entity_type, "MaxResults": 50}),
                )
                .await;
                let summaries = listed.list("/EntitySummaryList");
                assert_eq!(
                    (listed.status, summaries.len()),
                    (200, 1),
                    "case {case:?}: the one entity of the type must be served, got {} with {:?}",
                    listed.status,
                    listed.body
                );
                assert_eq!(
                    summaries[0]["Name"],
                    expected[name_member(entity_type)],
                    "case {case:?}: the reported name must be the value at {}, got {:?}",
                    name_member(entity_type),
                    summaries[0]
                );
            }
        }
    }
}

/// The record a merged change set leaves is self-consistent: the name its page REPORTS is
/// the value its own type's name filter selects on, while the value held at the member
/// another type reads a name from selects nothing — so an entity whose two changes gave
/// the two spellings different values is reported and filtered on ONE name.
///
/// The rows span the two directions: the type that reads its name from `ProductTitle` and
/// the one that reads it from `Name`, each given the other spelling by the second change
/// of the same change set.
#[tokio::test]
async fn a_merged_entity_reports_and_filters_the_name_its_own_type_reads() {
    // (entity type, the ProductTitle one change gives, the Name the other gives)
    let rows: &[(&str, &str, &str)] = &[
        ("AmiProduct", "the product title", "the other spelling"),
        ("Offer", "the other spelling", "the offer name"),
    ];

    for (entity_type, product_title, name) in rows {
        let case = format!("{entity_type} given both name spellings by one change set");
        let case = case.as_str();
        let router = emulator();
        let entity_id = created_entity(&router, case, entity_type, "the name it was created with").await;
        let described = run_change_set(
            &router,
            case,
            two_changes(
                entity_type,
                &entity_id,
                &json!({PRODUCT_TITLE: product_title}),
                &json!({NAME: name}),
            ),
        )
        .await;
        assert_eq!(
            described.text("/Status"),
            "SUCCEEDED",
            "case {case:?}: the two spellings name one attribute once each, so the change \
             set must be applied, got {:?}",
            described.body
        );

        let member = name_member(entity_type);
        let (reported, unreported) = if member == PRODUCT_TITLE {
            (*product_title, *name)
        } else {
            (*name, *product_title)
        };
        for (selected, served) in [(reported, 1), (unreported, 0)] {
            let answer = list_entities(
                &router,
                json!({
                    "Catalog": CATALOG,
                    "EntityType": entity_type,
                    "EntityTypeFilters": {
                        format!("{entity_type}Filters"): {member: {"ValueList": [selected]}},
                    },
                }),
            )
            .await;
            let summaries = answer.list("/EntitySummaryList");
            assert_eq!(
                (answer.status, summaries.len()),
                (200, served),
                "case {case:?}: filtering {member} by {selected:?} must serve {served} \
                 entities, got {} with {:?}",
                answer.status,
                answer.body
            );
            for summary in &summaries {
                assert_eq!(
                    summary["Name"],
                    json!(reported),
                    "case {case:?}: the served entity must report the name selected on, got \
                     {summary:?}"
                );
            }
        }
    }
}
