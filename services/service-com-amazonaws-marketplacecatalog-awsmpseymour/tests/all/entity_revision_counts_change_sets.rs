// SPDX-License-Identifier: CC0-1.0

//! What an entity's revision COUNTS, end to end over HTTP.
//!
//! RULE: the revision an entity reports — the `@<revision>` of the
//! `EntityIdentifier` the entity reads hand back — counts the change SETS that have
//! applied a change to that entity, so one applied change set advances it by exactly
//! one however many of that set's changes reach the entity. A change set may carry
//! several changes against one entity, since what it may not carry twice is one
//! (entity, change type) PAIR, and applying it is still one application.
//!
//! Every assertion goes through the router, so each case exercises routing,
//! deserialization, the handler, the persisted state and serialization — the same path
//! a client takes. The rows differ along what the rule generalises over: how many
//! changes of one change set reach the entity, which change types they carry, how they
//! address it (its plain id, its id at a revision, the change name of another change of
//! the same set), whether the entity already existed or the change set creates it, and
//! how many change sets have been applied.

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_marketplacecatalog_awsmpseymour::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The catalog every operation's `Catalog` member documents as its fixed value.
const CATALOG: &str = "AWSMarketplace";

/// A SigV4 credential scope naming this service's signing name (`aws-marketplace`),
/// which is what routes a request here.
const SIGNED_FOR_EU_WEST_1: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEXAMPLE/20260101/eu-west-1/aws-marketplace/aws4_request, \
     SignedHeaders=host, Signature=abc";

/// The change types the rows carry against one entity.
///
/// Source: the change types this catalog performs, as `Change$ChangeType`'s reference
/// pages publish them (`smithy_query(query="doc", shape="Change", member="ChangeType")`
/// points at them); these include entries the issue never cited (`AddDimensions`,
/// `UpdateSupportTerms`, `UpdateTargeting`). They are written out here rather than read
/// from the crate so a wrong implementation cannot make this suite pass by quoting its
/// own catalogue.
const CHANGE_TYPES: &[&str] = &[
    "UpdateInformation",
    "AddRevisions",
    "AddDimensions",
    "UpdateSupportTerms",
    "UpdateTargeting",
];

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

async fn describe_change_set(router: &MultiServiceRouter, id: &str) -> Answer {
    call(
        router,
        "GET",
        &format!("/DescribeChangeSet?catalog={CATALOG}&changeSetId={id}"),
        None,
    )
    .await
}

async fn describe_entity(router: &MultiServiceRouter, id: &str) -> Answer {
    call(
        router,
        "GET",
        &format!("/DescribeEntity?catalog={CATALOG}&entityId={id}"),
        None,
    )
    .await
}

/// Start the change set `request` describes, wait until the clock has carried it to
/// `SUCCEEDED`, and answer the ids of the entities it applied changes to.
///
/// The wait is for the CONDITION — the status the reads report — bounded by a deadline
/// generous enough for a loaded machine, never by a fixed sleep.
async fn applied(router: &MultiServiceRouter, case: &str, request: Value) -> Vec<String> {
    let started = call(router, "POST", "/StartChangeSet", Some(request)).await;
    assert_eq!(
        started.status, 200,
        "case {case:?}: StartChangeSet must answer 200, got {} with {:?}",
        started.status, started.body
    );
    let id = started.text("/ChangeSetId");

    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    let mut status = String::new();
    while std::time::Instant::now() < deadline {
        status = describe_change_set(router, &id).await.text("/Status");
        if ["SUCCEEDED", "FAILED", "CANCELLED"].contains(&status.as_str()) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(
        status, "SUCCEEDED",
        "case {case:?}: change set {id} must succeed before its entity is read, last \
         reported {status:?} with {:?}",
        describe_change_set(router, &id).await.body
    );

    let listed = call(router, "POST", "/ListChangeSets", Some(json!({"Catalog": CATALOG}))).await;
    let summary = listed
        .list("/ChangeSetSummaryList")
        .into_iter()
        .find(|item| item["ChangeSetId"] == json!(id))
        .unwrap_or_else(|| {
            panic!("case {case:?}: change set {id} must be listed, got {:?}", listed.body)
        });
    summary["EntityIdList"]
        .as_array()
        .unwrap_or(&Vec::new())
        .iter()
        .filter_map(|value| value.as_str().map(str::to_string))
        .collect()
}

/// A details document carrying one member of its own, so changes of one change set
/// merge into the entity rather than claiming different values for one attribute.
fn member_details(index: usize) -> Value {
    let mut members = serde_json::Map::new();
    members.insert(format!("Member{index}"), Value::String(format!("value-{index}")));
    Value::Object(members)
}

/// A one-change change set creating an `AmiProduct`, whose entity the rows then change.
fn create_one_product(title: &str) -> Value {
    json!({
        "Catalog": CATALOG,
        "ChangeSet": [{
            "ChangeType": "CreateProduct",
            "Entity": {"Type": "AmiProduct@1.0"},
            "Details": json!({"ProductTitle": title}).to_string(),
        }],
    })
}

/// `count` changes of one change set against the entity `identifier` names, each under a
/// change type of its own (what a change set may not carry twice is one
/// (entity, change type) pair) and each submitting a member of its own, so the changes
/// merge rather than contradict one another.
fn changes_against(identifier: &str, count: usize) -> Value {
    let changes: Vec<Value> = CHANGE_TYPES
        .iter()
        .take(count)
        .enumerate()
        .map(|(index, change_type)| {
            json!({
                "ChangeType": change_type,
                "Entity": {"Type": "AmiProduct@1.0", "Identifier": identifier},
                "DetailsDocument": member_details(index),
            })
        })
        .collect();
    assert_eq!(
        changes.len(),
        count,
        "the catalogue above must publish at least {count} change types"
    );
    json!({"Catalog": CATALOG, "ChangeSet": changes})
}

/// The revision the entity reads report for `entity_id`, taken from the
/// `EntityIdentifier` (`<id>@<revision>`) the entity read hands back.
async fn reported_revision(router: &MultiServiceRouter, case: &str, entity_id: &str) -> u32 {
    let entity = describe_entity(router, entity_id).await;
    assert_eq!(
        entity.status, 200,
        "case {case:?}: DescribeEntity must answer 200, got {} with {:?}",
        entity.status, entity.body
    );
    let identifier = entity.text("/EntityIdentifier");
    let (id, revision) = identifier.split_once('@').unwrap_or_else(|| {
        panic!("case {case:?}: EntityIdentifier must be <id>@<revision>, got {identifier:?}")
    });
    assert_eq!(
        id, entity_id,
        "case {case:?}: EntityIdentifier must name the entity read, got {identifier:?}"
    );
    revision.parse().unwrap_or_else(|error| {
        panic!("case {case:?}: the revision must be a number ({error}), got {identifier:?}")
    })
}

/// How a row builds the change set it applies to the entity it is handed.
type FurtherChanges = fn(&str) -> Value;

/// RULE: one applied change set advances the entity's revision by exactly one, however
/// many of its changes reach that entity and however they address it.
#[tokio::test]
async fn one_change_set_advances_an_entity_one_revision() {
    // (case, how the second change set addresses the entity and what it carries)
    let cases: Vec<(&str, FurtherChanges)> = vec![
        ("one change, the entity's plain id", |id| changes_against(id, 1)),
        ("two changes, two change types", |id| changes_against(id, 2)),
        ("three changes, three change types", |id| changes_against(id, 3)),
        ("five changes, five change types", |id| changes_against(id, 5)),
        ("two changes addressing the entity at its revision", |id| {
            changes_against(&format!("{id}@1"), 2)
        }),
        (
            "two changes, the second reaching the entity through the first's change name",
            |id| {
                json!({
                    "Catalog": CATALOG,
                    "ChangeSet": [
                        {
                            "ChangeType": "UpdateInformation",
                            "ChangeName": "base",
                            "Entity": {"Type": "AmiProduct@1.0", "Identifier": id},
                            "DetailsDocument": {"Support": "email"},
                        },
                        {
                            "ChangeType": "AddRevisions",
                            "Entity": {
                                "Type": "AmiProduct@1.0",
                                "Identifier": "$base.Entity.Identifier",
                            },
                            "DetailsDocument": {"Versions": [{"Name": "v1"}]},
                        },
                    ],
                })
            },
        ),
    ];

    for (case, further) in cases {
        let router = emulator();
        let created = applied(&router, case, create_one_product("base")).await;
        let entity_id = created.first().cloned().unwrap_or_else(|| {
            panic!("case {case:?}: the creating change set must report its entity")
        });
        let after_create = reported_revision(&router, case, &entity_id).await;
        assert_eq!(
            after_create, 1,
            "case {case:?}: one applied change set leaves the entity at revision 1, got \
             {after_create}"
        );

        let touched = applied(&router, case, further(&entity_id)).await;
        assert!(
            touched.iter().all(|id| id == &entity_id),
            "case {case:?}: every change must act on the one entity {entity_id:?}, got \
             {touched:?}"
        );
        let after_update = reported_revision(&router, case, &entity_id).await;
        assert_eq!(
            after_update, 2,
            "case {case:?}: a second applied change set leaves the entity at revision 2, \
             got {after_update}"
        );
    }
}

/// RULE, at the other end of the same rule: an entity a change set CREATES and changes
/// again within that same change set has had one change set applied to it, so it is at
/// revision 1.
#[tokio::test]
async fn a_change_set_that_creates_and_changes_one_entity_leaves_it_at_revision_one() {
    for change_count in [2_usize, 3] {
        let case = format!("{change_count} changes, the first creating the entity");
        let router = emulator();
        let mut changes = vec![json!({
            "ChangeType": "CreateProduct",
            "ChangeName": "create",
            "Entity": {"Type": "AmiProduct@1.0"},
            "DetailsDocument": {"ProductTitle": "fresh"},
        })];
        for (index, change_type) in CHANGE_TYPES.iter().take(change_count - 1).enumerate() {
            changes.push(json!({
                "ChangeType": change_type,
                "Entity": {
                    "Type": "AmiProduct@1.0",
                    "Identifier": "$create.Entity.Identifier",
                },
                "DetailsDocument": member_details(index),
            }));
        }
        let entities = applied(
            &router,
            &case,
            json!({"Catalog": CATALOG, "ChangeSet": changes}),
        )
        .await;
        let entity_id = entities
            .first()
            .cloned()
            .unwrap_or_else(|| panic!("case {case:?}: the change set must report its entity"));
        assert_eq!(
            entities.iter().filter(|id| *id == &entity_id).count(),
            entities.len(),
            "case {case:?}: every change acts on the entity the first one created, got \
             {entities:?}"
        );
        let revision = reported_revision(&router, &case, &entity_id).await;
        assert_eq!(
            revision, 1,
            "case {case:?}: one change set applied means revision 1, got {revision}"
        );
    }
}

/// RULE over a sequence: after N change sets have applied changes to one entity its
/// revision is N, whatever number of changes each of them carried against it.
#[tokio::test]
async fn the_revision_equals_the_number_of_applied_change_sets() {
    let router = emulator();
    let case = "a sequence of change sets carrying 1, 3 and 2 changes";
    let created = applied(&router, case, create_one_product("sequence")).await;
    let entity_id = created
        .first()
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: the creating change set must report its entity"));

    // One change set applied so far: the one that created the entity.
    let mut applied_sets = 1_u32;
    assert_eq!(
        reported_revision(&router, case, &entity_id).await,
        applied_sets,
        "case {case:?}: the creating change set leaves the entity at revision 1"
    );

    for change_count in [1_usize, 3, 2] {
        applied(&router, case, changes_against(&entity_id, change_count)).await;
        applied_sets += 1;
        let revision = reported_revision(&router, case, &entity_id).await;
        assert_eq!(
            revision, applied_sets,
            "case {case:?}: after {applied_sets} applied change sets (the last carrying \
             {change_count} changes) the revision must be {applied_sets}, got {revision}"
        );
    }
}
