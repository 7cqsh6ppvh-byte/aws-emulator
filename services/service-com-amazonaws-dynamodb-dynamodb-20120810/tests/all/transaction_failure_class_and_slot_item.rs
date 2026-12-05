// SPDX-License-Identifier: CC0-1.0

//! WHICH error class a transactional failure takes, and WHICH member a transactional read's
//! per-slot answer carries — both driven end to end over the wire through the same
//! `MultiServiceRouter` the emulator's front doors use.
//!
//! RULE 1 — a transactional element whose key the TABLE's key schema does not admit is a
//! failure of THAT ELEMENT, so the transaction is cancelled rather than the request refused:
//! `TransactionCanceledException` (`errorKind` client, `httpError` 400 — the error both
//! `TransactGetItems` and `TransactWriteItems` model) carrying one `CancellationReasons`
//! entry per element in request order, the offending one under the `ValidationError` code
//! with the sentence that defect earns and every other under the `None` code with no
//! message, and a top-level `Message` whose bracketed list is those codes in that same
//! order. A `Key` member carrying NO attribute at all gives no value for any key element
//! the schema declares, which is that schema's to decide, so it cancels like every other
//! key the schema turns down. The rows span the defect form, the action the key arrived in,
//! both transactional surfaces, and the number and position of the elements, so what is
//! asserted is the rule and not one request.
//!
//! RULE 2 — the `Item` member of the `ItemResponse` a transactional read reports per slot is
//! the MAP that slot's read projected to, and WHEN it is there is each reader's own rule. On
//! `TransactGetItems` the member is there only where the get came to at least one PAIR: "If a
//! requested item could not be retrieved, the corresponding ItemResponse object is Null, or if
//! the requested item has no projected attributes, the corresponding ItemResponse object is an
//! empty Map" (`TransactGetItems$Responses`) names the `ItemResponse` OBJECT in both halves, so a
//! key that held no item and a found item whose projection named nothing of it are alike the slot
//! with nothing in it. The PartiQL read transaction instead carries the member wherever its
//! statement MATCHED a row — the map with nothing in it included — and omits it only where it
//! matched none.
//! The rows span the slot outcome, the form of a projection that comes to nothing, the
//! position of such a slot, and both readers that answer in that envelope
//! (`TransactGetItems` and the PartiQL read transaction), each read beside the single-item
//! `GetItem`, which states the absence in its own `Item` member instead.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::emulator::{call, emulator, error_code, error_type, message, ok};
use crate::table_items::create_active_table;

/// The table RULE 1 reads its keys against: a composite primary key, so a `Key` can leave
/// an element out as well as name one the schema declares no key for.
const KEYED: &str = "TxnFailureClass";

/// The table RULE 2 reads its items from, named in lower case so a PartiQL statement can
/// address it unquoted.
const READ: &str = "txnslotitem";

/// The one sentence a key that is not the table's primary key is refused with.
const KEY_SCHEMA_MISMATCH: &str = "The provided key element does not match the schema";

/// The `CancellationReason$Code` of the element a transaction was cancelled for, and the one
/// every blameless element carries beside it ("Cancellation reason codes and possible error
/// messages" in the `TransactWriteItems` doc).
const VALIDATION_ERROR: &str = "ValidationError";
const NONE: &str = "None";

/// The `__type` the cancellation is reported under, namespace included.
const CANCELED_TYPE: &str = "com.amazonaws.dynamodb.v20120810#TransactionCanceledException";

/// One row of RULE 1: the whole transaction, the operation that carries it, the per-element
/// reason codes it must report in order, and the sentence the offending element states.
struct Cancelling {
    case: &'static str,
    operation: &'static str,
    request: Value,
    codes: Vec<&'static str>,
    detail: &'static str,
}

/// A `Get` of [`KEYED`] under `key`.
fn get(key: Value) -> Value {
    json!({"Get": {"TableName": KEYED, "Key": key}})
}

/// A `Delete` of [`KEYED`] under `key`.
fn delete(key: Value) -> Value {
    json!({"Delete": {"TableName": KEYED, "Key": key}})
}

/// A whole primary key of [`KEYED`] no rule objects to, for the elements a row reads
/// beside the offending one.
fn whole_key(partition: &str) -> Value {
    json!({"pk": {"S": partition}, "sk": {"S": "s"}})
}

#[tokio::test]
async fn a_key_the_schema_does_not_admit_cancels_the_transaction_over_every_slot() {
    let router = emulator();
    create_active_table(&router, KEYED, &[("pk", "HASH", "S"), ("sk", "RANGE", "S")]).await;
    // "The maximum length of any partition key value is 2048 bytes" ("Service, Account, and
    // Table Quotas" in the Amazon DynamoDB Developer Guide), so this is one byte past it.
    let oversize = "x".repeat(2049);

    let rows: Vec<Cancelling> = vec![
        Cancelling {
            case: "a get whose key carries no attribute at all",
            operation: "TransactGetItems",
            request: json!({"TransactItems": [get(json!({}))]}),
            codes: vec![VALIDATION_ERROR],
            detail: KEY_SCHEMA_MISMATCH,
        },
        Cancelling {
            case: "a delete whose key carries no attribute at all",
            operation: "TransactWriteItems",
            request: json!({"TransactItems": [delete(json!({}))]}),
            codes: vec![VALIDATION_ERROR],
            detail: KEY_SCHEMA_MISMATCH,
        },
        Cancelling {
            case: "a get whose key leaves the sort key out, second of two",
            operation: "TransactGetItems",
            request: json!({"TransactItems": [
                get(whole_key("first")),
                get(json!({"pk": {"S": "second"}})),
            ]}),
            codes: vec![NONE, VALIDATION_ERROR],
            detail: KEY_SCHEMA_MISMATCH,
        },
        Cancelling {
            case: "a get whose empty key is the first of three",
            operation: "TransactGetItems",
            request: json!({"TransactItems": [
                get(json!({})),
                get(whole_key("second")),
                get(whole_key("third")),
            ]}),
            codes: vec![VALIDATION_ERROR, NONE, NONE],
            detail: KEY_SCHEMA_MISMATCH,
        },
        Cancelling {
            case: "a get naming an attribute the schema declares no key for",
            operation: "TransactGetItems",
            request: json!({"TransactItems": [get(json!({"other": {"S": "x"}}))]}),
            codes: vec![VALIDATION_ERROR],
            detail: KEY_SCHEMA_MISMATCH,
        },
        Cancelling {
            case: "a condition check whose sort key has a type the schema does not declare",
            operation: "TransactWriteItems",
            request: json!({"TransactItems": [{"ConditionCheck": {
                "TableName": KEYED,
                "Key": {"pk": {"S": "k"}, "sk": {"N": "1"}},
                "ConditionExpression": "attribute_exists(pk)"}}]}),
            codes: vec![VALIDATION_ERROR],
            detail: KEY_SCHEMA_MISMATCH,
        },
        Cancelling {
            case: "an update whose empty key is the last of two",
            operation: "TransactWriteItems",
            request: json!({"TransactItems": [
                {"Put": {"TableName": KEYED, "Item": whole_key("kept")}},
                {"Update": {"TableName": KEYED, "Key": {},
                            "UpdateExpression": "SET note = :v",
                            "ExpressionAttributeValues": {":v": {"S": "x"}}}},
            ]}),
            codes: vec![NONE, VALIDATION_ERROR],
            detail: KEY_SCHEMA_MISMATCH,
        },
        Cancelling {
            case: "a delete whose partition key is past the size limit of its role",
            operation: "TransactWriteItems",
            request: json!({"TransactItems": [delete(json!({"pk": {"S": oversize},
                                                            "sk": {"S": "s"}}))]}),
            codes: vec![VALIDATION_ERROR],
            // The size sentence is itself a refusal of a parameter value, so it carries the
            // clause the documented reason opens with.
            detail: "One or more parameter values were invalid: Size of hashkey has exceeded \
                     the maximum size limit of2048 bytes",
        },
    ];

    for row in rows {
        let (status, answered) = call(&router, row.operation, row.request.clone()).await;
        assert_eq!(
            (status, error_code(&answered).as_str()),
            (400, "TransactionCanceledException"),
            "case {:?} ({}): expected the transaction cancelled, got {status} with {answered}",
            row.case,
            row.operation
        );
        assert_eq!(
            error_type(&answered),
            CANCELED_TYPE,
            "case {:?} ({}): expected the modelled error shape, got {answered}",
            row.case,
            row.operation
        );
        let expected_message = format!(
            "Transaction cancelled, please refer cancellation reasons for specific reasons [{}]",
            row.codes.join(", ")
        );
        assert_eq!(
            message(&answered),
            expected_message,
            "case {:?} ({}): expected {expected_message:?}, got {answered}",
            row.case,
            row.operation
        );
        let reasons = answered["CancellationReasons"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        assert_eq!(
            reasons.len(),
            row.codes.len(),
            "case {:?} ({}): expected one reason per element, got {answered}",
            row.case,
            row.operation
        );
        for (at, code) in row.codes.iter().enumerate() {
            assert_eq!(
                reasons[at]["Code"],
                json!(code),
                "case {:?} ({}): expected element {at} under {code:?}, got {answered}",
                row.case,
                row.operation
            );
            let stated = reasons[at].get("Message").cloned();
            let expected = (*code == VALIDATION_ERROR).then(|| json!(row.detail));
            assert_eq!(
                stated, expected,
                "case {:?} ({}): expected element {at} to state {expected:?}, got {answered}",
                row.case,
                row.operation
            );
        }
    }

    // Every transaction above was cancelled as a unit, so the `Put` one of them carried
    // wrote nothing: a cancelled transaction leaves the store where it was.
    let read = ok(
        &router,
        "GetItem",
        json!({"TableName": KEYED, "Key": whole_key("kept")}),
    )
    .await;
    assert!(
        read.get("Item").is_none(),
        "a cancelled transaction writes nothing, got {read}"
    );
}

/// One row of RULE 2: the slot outcome, the key it addresses, the attributes it projects,
/// and the `Item` member the SINGLE-ITEM reader of it reports (`None` where that member must
/// be absent altogether, which for `GetItem` is a key holding no item).
struct Slot {
    case: &'static str,
    partition: &'static str,
    projection: &'static str,
    reported: Option<Value>,
}

impl Slot {
    /// The `Item` member the PartiQL read transaction reports for this slot: the map the read
    /// projected to wherever the statement MATCHED a row — the map with nothing in it included —
    /// and no member at all where it matched none, the slot of such a read being the
    /// `ItemResponse` with nothing in it.
    fn in_envelope(&self) -> Option<Value> {
        self.reported.clone()
    }

    /// The same member as `TransactGetItems` reports it, under that reader's own rule: there only
    /// where the get came to at least one PAIR, so a found item whose projection named nothing of
    /// it is the slot with nothing in it, exactly as a key that held no item is.
    fn in_get_envelope(&self) -> Option<Value> {
        self.in_envelope()
            .filter(|map| map.as_object().is_some_and(|pairs| !pairs.is_empty()))
    }
}

/// The rows, over the three outcomes a slot can have and the forms a projection that comes
/// to nothing can take.
fn slots() -> Vec<Slot> {
    vec![
        Slot {
            case: "a projection naming an attribute the item does not hold",
            partition: "seed",
            projection: "absent",
            reported: Some(json!({})),
        },
        Slot {
            case: "a projection naming two such attributes",
            partition: "seed",
            projection: "absent, vanished",
            reported: Some(json!({})),
        },
        Slot {
            case: "a projection that does name a stored attribute",
            partition: "seed",
            projection: "note",
            reported: Some(json!({"note": {"S": "hello"}})),
        },
        Slot {
            case: "a projection naming one stored attribute beside one that is not there",
            partition: "seed",
            projection: "note, absent",
            reported: Some(json!({"note": {"S": "hello"}})),
        },
        Slot {
            case: "a key that holds no item",
            partition: "nothing",
            projection: "note",
            reported: None,
        },
        Slot {
            case: "a key that holds no item, projected on an attribute no item holds",
            partition: "nothing",
            projection: "absent",
            reported: None,
        },
    ]
}

/// The emulator RULE 2 reads from: one table holding two items, so a slot can be read
/// beside another one — "Transaction requests cannot include multiple operations on one
/// item".
async fn seeded() -> MultiServiceRouter {
    let router = emulator();
    create_active_table(&router, READ, &[("pk", "HASH", "S")]).await;
    for item in [
        json!({"pk": {"S": "seed"}, "note": {"S": "hello"}}),
        json!({"pk": {"S": "other"}, "note": {"S": "hello"}}),
    ] {
        ok(&router, "PutItem", json!({"TableName": READ, "Item": item})).await;
    }
    router
}

#[tokio::test]
async fn a_transactional_slot_reports_the_item_member_its_pairs_decide() {
    let router = seeded().await;

    for slot in slots() {
        let key = json!({"pk": {"S": slot.partition}});
        // The single-item reader of the same key and the same projection: the contrast its
        // own envelope draws, where the empty map is the member's value.
        let single = ok(
            &router,
            "GetItem",
            json!({"TableName": READ, "Key": key.clone(),
                   "ProjectionExpression": slot.projection}),
        )
        .await;
        assert_eq!(
            single.get("Item").cloned(),
            slot.reported,
            "case {:?} (GetItem): expected Item {:?}, got {single}",
            slot.case,
            slot.reported
        );

        let transacted = ok(
            &router,
            "TransactGetItems",
            json!({"TransactItems": [{"Get": {
                "TableName": READ, "Key": key.clone(),
                "ProjectionExpression": slot.projection}}]}),
        )
        .await;
        let partiql = ok(
            &router,
            "ExecuteTransaction",
            json!({"TransactStatements": [{"Statement": format!(
                "SELECT {} FROM {READ} WHERE pk = '{}'",
                slot.projection, slot.partition
            )}]}),
        )
        .await;
        for (reader, answered, envelope) in [
            ("TransactGetItems", &transacted, slot.in_get_envelope()),
            ("ExecuteTransaction", &partiql, slot.in_envelope()),
        ] {
            assert_eq!(
                answered["Responses"][0].get("Item"),
                envelope.as_ref(),
                "case {:?} ({reader}): expected Item {envelope:?}, got {answered}",
                slot.case
            );
            // An `ItemResponse` carries that one member and nothing else, and carries it
            // only where that reader's own rule calls for it.
            assert_eq!(
                answered["Responses"][0]
                    .as_object()
                    .map(serde_json::Map::len),
                Some(usize::from(envelope.is_some())),
                "case {:?} ({reader}): expected the ItemResponse to carry {} member(s), got \
                 {answered}",
                slot.case,
                usize::from(envelope.is_some()),
            );
        }
    }
}

#[tokio::test]
async fn each_slot_of_a_transactional_read_reports_its_own_member() {
    let router = seeded().await;

    // Each row read BESIDE a slot that projects a stored attribute, in both orders: an
    // `ItemResponse` "corresponds to the TransactGetItem object in the same position", so
    // what one slot reports changes nothing about its neighbour's member.
    let neighbour = json!({"Get": {"TableName": READ, "Key": {"pk": {"S": "other"}},
                                   "ProjectionExpression": "note"}});
    for slot in slots() {
        let element = json!({"Get": {"TableName": READ, "Key": {"pk": {"S": slot.partition}},
                                     "ProjectionExpression": slot.projection}});
        for (case, elements, at, other) in [
            (
                format!("{} first", slot.case),
                vec![element.clone(), neighbour.clone()],
                0usize,
                1usize,
            ),
            (
                format!("{} last", slot.case),
                vec![neighbour.clone(), element.clone()],
                1,
                0,
            ),
        ] {
            let answered = ok(
                &router,
                "TransactGetItems",
                json!({"TransactItems": elements}),
            )
            .await;
            assert_eq!(
                answered["Responses"].as_array().map(Vec::len),
                Some(2),
                "case {case:?}: one ItemResponse per element, got {answered}"
            );
            assert_eq!(
                answered["Responses"][at].get("Item"),
                slot.in_get_envelope().as_ref(),
                "case {case:?}: expected Item {:?} at {at}, got {answered}",
                slot.in_get_envelope()
            );
            assert_eq!(
                answered["Responses"][other]["Item"],
                json!({"note": {"S": "hello"}}),
                "case {case:?}: the neighbouring slot reports its own projection, got \
                 {answered}"
            );
        }
    }

    // The reads above reported projections; none of them narrowed what the store holds.
    let whole = ok(
        &router,
        "GetItem",
        json!({"TableName": READ, "Key": {"pk": {"S": "seed"}}}),
    )
    .await;
    assert_eq!(
        whole["Item"],
        json!({"pk": {"S": "seed"}, "note": {"S": "hello"}}),
        "the projected reads must leave the stored item whole, got {whole}"
    );
}
