// SPDX-License-Identifier: CC0-1.0

//! End-to-end suite for an `entityList` that names one `identifier` more than
//! once.
//!
//! `EntitiesDefinition$entityList` makes that a SUCCESS path, keyed by the
//! identifier: "If you include multiple entities with the same `identifier`, only
//! the last one is processed in the request"
//! (`smithy_query(query="shape", shape="EntitiesDefinition")`, member
//! `entityList`). So the list is a mapping from identifier to entity, built in
//! order with the later entry replacing the earlier: the repeat is neither
//! refused nor merged with what came before it, and an identifier that differs in
//! EITHER of its two parts (`entityType`, `entityId`) is a different entity that
//! survives beside it.
//!
//! The same rule decides what an operation's `entities` CAPACITY is weighed
//! against: the bound is stated over the entity store the member builds, so a list
//! is measured by the distinct identifiers it names and the elements its repeats
//! supersede are not charged against it —
//! [`the_entities_capacity_weighs_the_collapsed_store_and_not_the_elements_sent`]
//! and [`a_token_calls_capacity_is_weighed_against_its_collapsed_store`] pin that
//! over every operation carrying the member, each with its own capacity.
//!
//! Every assertion goes over the wire through the same router the emulator binary
//! serves, reusing the shared harness in [`crate::harness`].

use serde_json::{json, Value};
use service_com_amazonaws_verifiedpermissions_verifiedpermissions::state::cedar::{
    MAX_ENTITIES_PER_BATCH, MAX_ENTITIES_PER_REQUEST, MAX_ENTITIES_PER_TOKEN_BATCH,
};

use crate::harness::{self, call, error_code, field_list, ok, router, store_with_validation_off};
use crate::is_authorized_with_token::{app_client, identity_source, sign_in};

/// Permit on an ATTRIBUTE of the principal entity, so which `User` entity the
/// request's entity list ends up holding decides the call.
const PERMIT_ADMIN_ATTRIBUTE: &str =
    "permit(principal, action, resource) when { principal has level && principal.level == \"admin\" };";

/// Permit on the principal's PARENTS, so which hierarchy the surviving `User`
/// entity carries decides the call.
const PERMIT_ADMIN_GROUP: &str = "permit(principal in Group::\"admins\", action, resource);";

/// Permit on an attribute of the RESOURCE entity, so the rule is exercised on an
/// entity that is not the principal too.
const PERMIT_PUBLIC_RESOURCE: &str =
    "permit(principal, action, resource) when { resource has visibility && resource.visibility == \"public\" };";

/// One `EntityItem` with a single string attribute.
fn with_attribute(entity_type: &str, entity_id: &str, key: &str, value: &str) -> Value {
    json!({
        "identifier": { "entityType": entity_type, "entityId": entity_id },
        "attributes": { key: { "string": value } },
    })
}

/// One `EntityItem` carrying nothing but its identifier.
fn bare(entity_type: &str, entity_id: &str) -> Value {
    json!({ "identifier": { "entityType": entity_type, "entityId": entity_id } })
}

/// One `EntityItem` whose only description is its parent entity.
fn with_parent(entity_type: &str, entity_id: &str, parent_id: &str) -> Value {
    json!({
        "identifier": { "entityType": entity_type, "entityId": entity_id },
        "parents": [{ "entityType": "Group", "entityId": parent_id }],
    })
}

/// A store holding the three permits above, each deciding on a different part of
/// the entity slice.
async fn store(router: &smithy_server_runtime::MultiServiceRouter) -> String {
    let store_id = store_with_validation_off(router).await;
    for statement in [
        PERMIT_ADMIN_ATTRIBUTE,
        PERMIT_ADMIN_GROUP,
        PERMIT_PUBLIC_RESOURCE,
    ] {
        ok(
            router,
            "CreatePolicy",
            &json!({
                "policyStoreId": store_id,
                "definition": { "static": { "statement": statement } },
            }),
        )
        .await;
    }
    store_id
}

/// One row of the table: the entity list sent, the triple's principal and
/// resource ids, and the decision the surviving entities produce.
struct Case {
    /// What makes this row different from the others.
    name: &'static str,
    /// `entityId` of the `User` the request authorizes.
    principal_id: &'static str,
    /// `entityId` of the `Photo` the request authorizes.
    resource_id: &'static str,
    /// The `entityList` the request carries, in the order it is sent.
    entities: Vec<Value>,
    /// `ALLOW` only when the LAST entity for each repeated identifier is the one
    /// evaluated.
    decision: &'static str,
}

/// A repeated `identifier` is accepted and only the LAST entity given for it is
/// processed — on either side of the triple, however many times it repeats, and
/// whatever it describes.
///
/// The rows differ along what the repeat changes (a string attribute, a parent
/// entity, an attribute DROPPED by the later entry), how many times the
/// identifier repeats, which member of the triple the repeated entity is, and —
/// as the control rows — which PART of the identifier differs when two entities
/// are not the same entity at all.
#[tokio::test]
async fn a_repeated_entity_identifier_keeps_the_last_entity() {
    let router = router();
    let store_id = store(&router).await;

    let cases = vec![
        Case {
            name: "two entities for one identifier, the admin one last",
            principal_id: "alice",
            resource_id: "p",
            entities: vec![
                with_attribute("User", "alice", "level", "guest"),
                with_attribute("User", "alice", "level", "admin"),
            ],
            decision: "ALLOW",
        },
        Case {
            name: "the same two entities in the other order",
            principal_id: "alice",
            resource_id: "p",
            entities: vec![
                with_attribute("User", "alice", "level", "admin"),
                with_attribute("User", "alice", "level", "guest"),
            ],
            decision: "DENY",
        },
        Case {
            name: "three entities for one identifier, the admin one last",
            principal_id: "alice",
            resource_id: "p",
            entities: vec![
                with_attribute("User", "alice", "level", "admin"),
                with_attribute("User", "alice", "level", "guest"),
                with_attribute("User", "alice", "level", "admin"),
            ],
            decision: "ALLOW",
        },
        Case {
            name: "three entities for one identifier, the guest one last",
            principal_id: "alice",
            resource_id: "p",
            entities: vec![
                with_attribute("User", "alice", "level", "admin"),
                with_attribute("User", "alice", "level", "admin"),
                with_attribute("User", "alice", "level", "guest"),
            ],
            decision: "DENY",
        },
        Case {
            name: "the last entity drops the attribute, so it is not merged in",
            principal_id: "alice",
            resource_id: "p",
            entities: vec![
                with_attribute("User", "alice", "level", "admin"),
                bare("User", "alice"),
            ],
            decision: "DENY",
        },
        Case {
            name: "the repeat changes the parent entity, the admin group last",
            principal_id: "alice",
            resource_id: "p",
            entities: vec![
                with_parent("User", "alice", "guests"),
                with_parent("User", "alice", "admins"),
            ],
            decision: "ALLOW",
        },
        Case {
            name: "the repeat changes the parent entity, another group last",
            principal_id: "alice",
            resource_id: "p",
            entities: vec![
                with_parent("User", "alice", "admins"),
                with_parent("User", "alice", "guests"),
            ],
            decision: "DENY",
        },
        Case {
            name: "the repeated entity is the resource, the public one last",
            principal_id: "alice",
            resource_id: "p",
            entities: vec![
                with_attribute("Photo", "p", "visibility", "private"),
                with_attribute("Photo", "p", "visibility", "public"),
            ],
            decision: "ALLOW",
        },
        Case {
            name: "the repeated entity is the resource, the private one last",
            principal_id: "alice",
            resource_id: "p",
            entities: vec![
                with_attribute("Photo", "p", "visibility", "public"),
                with_attribute("Photo", "p", "visibility", "private"),
            ],
            decision: "DENY",
        },
        Case {
            name: "a repeat between two entities of the same identifier only",
            principal_id: "alice",
            resource_id: "p",
            entities: vec![
                with_attribute("User", "bob", "level", "admin"),
                with_attribute("User", "alice", "level", "guest"),
                with_attribute("User", "alice", "level", "admin"),
                with_attribute("User", "bob", "level", "guest"),
            ],
            decision: "ALLOW",
        },
        Case {
            name: "a different entityId is a different entity, kept beside it",
            principal_id: "alice",
            resource_id: "p",
            entities: vec![
                with_attribute("User", "alice", "level", "admin"),
                with_attribute("User", "bob", "level", "guest"),
            ],
            decision: "ALLOW",
        },
        Case {
            name: "a different entityType is a different entity, kept beside it",
            principal_id: "alice",
            resource_id: "alice",
            entities: vec![
                with_attribute("Photo", "alice", "visibility", "public"),
                with_attribute("User", "alice", "level", "guest"),
            ],
            decision: "ALLOW",
        },
        Case {
            name: "no repeat at all still decides on the one entity sent",
            principal_id: "alice",
            resource_id: "p",
            entities: vec![with_attribute("User", "alice", "level", "guest")],
            decision: "DENY",
        },
    ];

    for case in &cases {
        let answer = ok(
            &router,
            "IsAuthorized",
            &json!({
                "policyStoreId": store_id,
                "principal": { "entityType": "User", "entityId": case.principal_id },
                "action": { "actionType": "Action", "actionId": "view" },
                "resource": { "entityType": "Photo", "entityId": case.resource_id },
                "entities": { "entityList": case.entities.clone() },
            }),
        )
        .await;
        assert_eq!(
            answer["decision"].as_str().unwrap_or_default(),
            case.decision,
            "case {:?}: expected decision {}, got {answer}",
            case.name,
            case.decision
        );
        assert!(
            answer["errors"]
                .as_array()
                .is_some_and(|errors| errors.is_empty()),
            "case {:?}: expected no evaluation errors, got {answer}",
            case.name
        );
    }

    // The same list, evaluated by the batch operation against the same store: the
    // entity slice a batch shares is read the same way, so the repeat decides the
    // batch's results and not a request-level refusal.
    let answer = ok(
        &router,
        "BatchIsAuthorized",
        &json!({
            "policyStoreId": store_id,
            "requests": [
                {
                    "principal": { "entityType": "User", "entityId": "alice" },
                    "action": { "actionType": "Action", "actionId": "view" },
                    "resource": { "entityType": "Photo", "entityId": "p" },
                },
                {
                    "principal": { "entityType": "User", "entityId": "bob" },
                    "action": { "actionType": "Action", "actionId": "view" },
                    "resource": { "entityType": "Photo", "entityId": "p" },
                },
            ],
            "entities": { "entityList": [
                with_attribute("User", "alice", "level", "guest"),
                with_attribute("User", "alice", "level", "admin"),
            ] },
        }),
    )
    .await;
    let decisions: Vec<String> = answer["results"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|result| {
            result["decision"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        })
        .collect();
    assert_eq!(
        decisions,
        vec!["ALLOW".to_string(), "DENY".to_string()],
        "case \"batch sharing a repeated identifier\": expected the last entity to decide, got {answer}"
    );
}

/// The entity whose two descriptions decide a capacity row: the identifier the
/// list repeats, the attribute a policy in the store reads off it, and the two
/// values — the one the FIRST element gives it, which denies, and the one the
/// first REPEAT gives it, which permits.
struct Deciding {
    entity_type: &'static str,
    entity_id: &'static str,
    attribute: &'static str,
    denied: &'static str,
    permitted: &'static str,
}

/// The deciding entity of the rows sent to the calls that name their principal:
/// the principal itself, read by [`PERMIT_ADMIN_ATTRIBUTE`].
const DECIDING_PRINCIPAL: Deciding = Deciding {
    entity_type: "User",
    entity_id: "alice",
    attribute: "level",
    denied: "guest",
    permitted: "admin",
};

/// The deciding entity of the rows sent to the calls that take their principal
/// from a TOKEN: the RESOURCE, read by [`PERMIT_PUBLIC_RESOURCE`], because such a
/// call's `entities` carries no principal entity of the identity source's own
/// type.
const DECIDING_RESOURCE: Deciding = Deciding {
    entity_type: "App::Doc",
    entity_id: "doc-1",
    attribute: "visibility",
    denied: "private",
    permitted: "public",
};

/// One row's `entityList`: `distinct` distinct identifiers, followed by `repeats`
/// further elements each repeating an identifier the list already names.
///
/// The first element describes `deciding` the way that DENIES, and the first
/// repeat describes it the way that PERMITS, so the entity store the list
/// collapses to holds exactly `distinct` entities however many elements it took to
/// write them, and the decision says which element for the repeated identifier
/// survived. The fillers are bare entities of the same type, which no policy in
/// the store reads anything off.
fn capacity_list(deciding: &Deciding, distinct: usize, repeats: usize) -> Vec<Value> {
    assert!(
        distinct >= 2,
        "a capacity row needs the deciding entity and at least one filler"
    );
    let filler = |n: usize| format!("filler{n}");
    let mut list = vec![with_attribute(
        deciding.entity_type,
        deciding.entity_id,
        deciding.attribute,
        deciding.denied,
    )];
    list.extend((1..distinct).map(|n| bare(deciding.entity_type, &filler(n))));
    for n in 0..repeats {
        if n == 0 {
            list.push(with_attribute(
                deciding.entity_type,
                deciding.entity_id,
                deciding.attribute,
                deciding.permitted,
            ));
        } else {
            list.push(bare(
                deciding.entity_type,
                &filler(1 + (n - 1) % (distinct - 1)),
            ));
        }
    }
    list
}

/// One row of the capacity table, stated relative to the capacity of whichever
/// operation it is sent to rather than as a literal, so the same row spans the
/// three different capacities the four operations carry.
struct CapacityCase {
    /// What makes this row different from the others.
    name: &'static str,
    /// How many DISTINCT identifiers the list names, from that capacity.
    distinct: fn(usize) -> usize,
    /// How many further elements repeat an identifier the list already names.
    repeats: fn(usize) -> usize,
}

/// The rows of the capacity table: the list's length and the number of identifiers
/// it collapses to vary independently, around and across the bound.
const CAPACITY_CASES: [CapacityCase; 7] = [
    CapacityCase {
        name: "exactly the capacity, no identifier repeated",
        distinct: |capacity| capacity,
        repeats: |_| 0,
    },
    CapacityCase {
        name: "one element past the capacity, the last repeating the first identifier",
        distinct: |capacity| capacity,
        repeats: |_| 1,
    },
    CapacityCase {
        name: "half the capacity again in repeats",
        distinct: |capacity| capacity,
        repeats: |capacity| capacity / 2,
    },
    CapacityCase {
        name: "every identifier named twice, so twice the capacity in elements",
        distinct: |capacity| capacity,
        repeats: |capacity| capacity,
    },
    CapacityCase {
        name: "one identifier under the capacity, with the capacity again in repeats",
        distinct: |capacity| capacity - 1,
        repeats: |capacity| capacity,
    },
    CapacityCase {
        name: "one identifier past the capacity, nothing repeated",
        distinct: |capacity| capacity + 1,
        repeats: |_| 0,
    },
    CapacityCase {
        name: "one identifier past the capacity, with repeats on top",
        distinct: |capacity| capacity + 1,
        repeats: |_| 10,
    },
];

/// The reason this service states for an `entities` member past the capacity of
/// the operation that carries it, whose count is the number of entities the store
/// holds.
fn too_many_entities(count: usize, capacity: usize) -> String {
    format!(
        "it carries {count} entities, more than the {capacity} an authorization request \
         may carry"
    )
}

/// The decision one call answered, read from wherever that operation reports it: a
/// batch reports one result per request.
pub(crate) fn answered_decision(operation: &str, answered: &Value) -> String {
    let decision = if operation.starts_with("Batch") {
        &answered["results"][0]["decision"]
    } else {
        &answered["decision"]
    };
    decision.as_str().unwrap_or_default().to_string()
}

/// One capacity row as it was SENT: the operation and its capacity, what the list
/// carried, and the request body.
struct Sent<'a> {
    /// The operation the row was sent to.
    operation: &'a str,
    /// The capacity that operation's `entities` member carries.
    capacity: usize,
    /// What makes the row different from the others.
    name: &'a str,
    /// How many entities the store the list collapses to holds.
    distinct: usize,
    /// How many of the list's elements repeated an identifier already named.
    repeats: usize,
    /// How many elements the list carried.
    elements: usize,
    /// The request body, ready to send.
    body: Value,
}

/// Send one capacity row and assert what the row expects of it: a list whose
/// collapsed store is within the capacity is evaluated (and the surviving element
/// decides), and one past it is refused 400 for the number of entities that store
/// would hold.
async fn assert_capacity_row(
    router: &smithy_server_runtime::MultiServiceRouter,
    sent: &Sent<'_>,
) {
    let Sent {
        operation,
        capacity,
        name,
        distinct,
        repeats,
        elements,
        body,
    } = sent;
    let (capacity, distinct, repeats, elements) = (*capacity, *distinct, *repeats, *elements);
    let (status, answered) = call(router, operation, body).await;
    if distinct <= capacity {
        assert_eq!(
            status, 200,
            "case {name:?} on {operation}: expected the {elements}-element list naming \
             {distinct} entities to be evaluated, got {status} {answered}"
        );
        let expected = if repeats == 0 { "DENY" } else { "ALLOW" };
        let decision = answered_decision(operation, &answered);
        assert_eq!(
            decision, expected,
            "case {name:?} on {operation}: expected the surviving element to decide \
             {expected}, got {decision:?} in {answered}"
        );
    } else {
        assert_eq!(
            status, 400,
            "case {name:?} on {operation}: expected the {distinct}-entity store to be \
             refused, got {status} {answered}"
        );
        assert_eq!(
            error_code(&answered),
            "ValidationException",
            "case {name:?} on {operation}: expected the ValidationException code, got \
             {answered}"
        );
        let fields = field_list(&answered);
        assert_eq!(
            fields.len(),
            1,
            "case {name:?} on {operation}: expected one fieldList entry, got {fields:?}"
        );
        let (path, reason) = &fields[0];
        assert_eq!(
            path, "/entities",
            "case {name:?} on {operation}: expected the refusal to name /entities, got \
             {path:?}"
        );
        let expected = too_many_entities(distinct, capacity);
        assert!(
            reason.contains(&expected),
            "case {name:?} on {operation}: expected the reason to state {expected:?}, got \
             {reason:?}"
        );
        if elements != distinct {
            assert!(
                !reason.contains(&format!("it carries {elements} entities")),
                "case {name:?} on {operation}: the refusal counts the {elements} elements \
                 sent instead of the {distinct} entities the store holds, in {reason:?}"
            );
        }
    }
}

/// RULE: the capacity an authorization operation's `entities` member carries is
/// weighed against the entity STORE the member builds — for the `entityList` arm
/// the distinct identifiers it names — so the elements a repeated identifier
/// supersedes are not charged against it, and a refusal past the bound reports the
/// number of entities that store would hold.
///
/// The rows vary the list's length and the store's size independently: at the
/// capacity with nothing repeated, one element past it with one repeat (so the
/// store is exactly full), twice the capacity in elements collapsing onto a full
/// store, a store one under the capacity written with the capacity again in
/// repeats, and — the refusals — one identifier past the capacity with and without
/// repeats on top of it. Each row is sent to both operations that name their own
/// principal, whose capacities differ.
#[tokio::test]
async fn the_entities_capacity_weighs_the_collapsed_store_and_not_the_elements_sent() {
    let router = router();
    let store_id = store(&router).await;

    for (operation, capacity) in [
        ("IsAuthorized", MAX_ENTITIES_PER_REQUEST),
        ("BatchIsAuthorized", MAX_ENTITIES_PER_BATCH),
    ] {
        for case in &CAPACITY_CASES {
            let distinct = (case.distinct)(capacity);
            let repeats = (case.repeats)(capacity);
            let entities = capacity_list(&DECIDING_PRINCIPAL, distinct, repeats);
            let elements = entities.len();
            let principal = json!({ "entityType": "User", "entityId": "alice" });
            let action = json!({ "actionType": "Action", "actionId": "view" });
            let resource = json!({ "entityType": "Photo", "entityId": "p" });
            let entities = json!({ "entityList": entities });
            let body = if operation == "BatchIsAuthorized" {
                json!({
                    "policyStoreId": store_id,
                    "requests": [{
                        "principal": principal,
                        "action": action,
                        "resource": resource,
                    }],
                    "entities": entities,
                })
            } else {
                json!({
                    "policyStoreId": store_id,
                    "principal": principal,
                    "action": action,
                    "resource": resource,
                    "entities": entities,
                })
            };
            assert_capacity_row(
                &router,
                &Sent {
                    operation,
                    capacity,
                    name: case.name,
                    distinct,
                    repeats,
                    elements,
                    body,
                },
            )
            .await;
        }
    }
}

/// The same rule on the two calls that take their principal from a TOKEN, each
/// with its own capacity: their `entities` carries resource entities only, so the
/// repeated identifier is the resource the decision reads an attribute off.
#[tokio::test]
async fn a_token_calls_capacity_is_weighed_against_its_collapsed_store() {
    let router = router();
    let pool = harness::user_pool(&router, "entity-capacity-pool").await;
    let client = app_client(&router, &pool, "entity-capacity-client").await;
    let member = sign_in(&router, &pool, &client, "alice", &[], &json!([])).await;
    let store_id = store_with_validation_off(&router).await;
    identity_source(&router, &store_id, &pool, &[&client], None).await;
    ok(
        &router,
        "CreatePolicy",
        &json!({
            "policyStoreId": store_id,
            "definition": { "static": { "statement": PERMIT_PUBLIC_RESOURCE } },
        }),
    )
    .await;

    for (operation, capacity) in [
        ("IsAuthorizedWithToken", MAX_ENTITIES_PER_REQUEST),
        ("BatchIsAuthorizedWithToken", MAX_ENTITIES_PER_TOKEN_BATCH),
    ] {
        for case in &CAPACITY_CASES {
            let distinct = (case.distinct)(capacity);
            let repeats = (case.repeats)(capacity);
            let entities = capacity_list(&DECIDING_RESOURCE, distinct, repeats);
            let elements = entities.len();
            let action = json!({ "actionType": "App::Action", "actionId": "read" });
            let resource = json!({
                "entityType": DECIDING_RESOURCE.entity_type,
                "entityId": DECIDING_RESOURCE.entity_id,
            });
            let entities = json!({ "entityList": entities });
            let body = if operation == "BatchIsAuthorizedWithToken" {
                json!({
                    "policyStoreId": store_id,
                    "accessToken": member.access_token,
                    "requests": [{ "action": action, "resource": resource }],
                    "entities": entities,
                })
            } else {
                json!({
                    "policyStoreId": store_id,
                    "accessToken": member.access_token,
                    "action": action,
                    "resource": resource,
                    "entities": entities,
                })
            };
            assert_capacity_row(
                &router,
                &Sent {
                    operation,
                    capacity,
                    name: case.name,
                    distinct,
                    repeats,
                    elements,
                    body,
                },
            )
            .await;
        }
    }
}
