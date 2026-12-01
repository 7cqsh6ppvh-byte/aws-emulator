// SPDX-License-Identifier: CC0-1.0

//! How a `TransactWriteItems` write is weighed against the documented item-size quota does not
//! depend on HOW the request spells it or on WHICH tables its slots address, driven over the
//! wire (`POST /` with `X-Amz-Target: DynamoDB_20120810.<Operation>`).
//!
//! RULE: an `Update` is weighed over the bytes the item it leaves STORES plus what the update
//! path charges the REQUEST for its own shape — the part of the item its clauses leave alone
//! charged at a floor however few bytes it holds — and WHO answers for a crossing follows which
//! of those two ceilings bound the request: a request charged nothing of its own was held to the
//! quota's own count, so a crossing is the item having become too large ("an item size becomes
//! too large (larger than 400 KB) [...] or a similar validation error occurs because of changes
//! made by the transaction") and the transaction is CANCELLED, every `TransactItems` slot graded
//! in request order whichever table it addresses — "an ordered list of errors for each item in
//! the request" — while a request charged a ceiling of its own, below the quota and liftable by
//! no stored item, crosses it as the request it is and the CALL is refused. Neither the
//! attribute names being spelled in the expression or bound through
//! `ExpressionAttributeNames`, nor the number of tables the transaction spans, moves either
//! boundary or the class that answers for it: a placeholder stands for the attribute it names,
//! so the item the change addresses — and therefore the part of it charged at the floor — is the
//! same either way.
//!
//! The rows span what the rule generalises over: the SPELLING of the assignment (the attribute
//! named in the expression, and the same attribute reached through a placeholder), which of the
//! two ceilings bounds the request (a key portion past the floor, and one below it), and the
//! tables a cancelled transaction's slots address (the offending slot in one table, its
//! blameless `Put`, `Delete` and `ConditionCheck` siblings in another). Every boundary is driven
//! from both sides, so each refusal is the ceiling and not a blanket refusal.
//!
//! Source of the quota: "Service, Account, and Table Quotas" in the Amazon DynamoDB Developer
//! Guide ("The maximum item size in DynamoDB is 400 KB"), counted the way the guide counts an
//! item: "the lengths of its attribute names and values". Source of the cancel circumstance and
//! of the ordered reason list: `TransactWriteItems`' own `TransactionCanceledException` and
//! `CancellationReason`.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::emulator::{call, describe_when_active, emulator, error_code, error_type, message, ok};

/// The documented item quota, 400 KB, in the bytes an item stores.
const MAX_ITEM_BYTES: usize = 400 * 1024;

/// The least the part of an item a change leaves alone is charged against that quota, as the
/// service states it (`state::UNTOUCHED_PORTION_FLOOR_BYTES`).
const UNTOUCHED_PORTION_FLOOR: usize = 22;

/// The table whose key portion is PAST that floor, so the ceiling its rows drive is the quota
/// itself.
const QUOTA_TABLE: &str = "TxnSpelledQuota";

/// The table whose key portion holds the fewest bytes an item can — a one-byte attribute name
/// beside a one-byte value — so the part of the item a change leaves alone sits below the floor
/// it is charged at and the request is held to a ceiling of its own.
const SHORT_TABLE: &str = "TxnSpelledShortKey";

/// The second table a cancelled transaction's blameless slots address, keyed on two attributes
/// so the slots of the two tables are not even keyed alike.
const SORTED_TABLE: &str = "TxnSpelledSorted";

/// The partition key of [`QUOTA_TABLE`] and [`SORTED_TABLE`], the sort key of the latter, and
/// how many bytes every one of their key VALUES holds.
const PARTITION: &str = "pk";
const SORT: &str = "sk";
const KEY_VALUE_BYTES: usize = 20;

/// The partition key of [`SHORT_TABLE`]: one byte of name, and one byte of value per row.
const SHORT_PARTITION: &str = "k";

/// The attribute every seeded item carries and no change below names, and what it holds.
const HELD: &str = "held";
const HELD_VALUE: &str = "start";

/// The attribute every change writes.
const GROWN: &str = "grow";

/// AWS's fixed sentence for a change that would leave the item past the quota.
const UPDATE_TOO_BIG: &str = "Item size to update has exceeded the maximum allowed size";

/// The whole shape id the wire carries for the validation class, and for the cancellation —
/// what a client branching on the error class matches.
const VALIDATION_SHAPE_ID: &str = "com.amazon.coral.validate#ValidationException";
const CANCELLED_TYPE: &str = "com.amazonaws.dynamodb.v20120810#TransactionCanceledException";

/// The `CancellationReason$Code` a slot that broke a rule of the service reports, and the one a
/// slot nothing was wrong with reports.
const VALIDATION_ERROR_CODE: &str = "ValidationError";
const NO_REASON_CODE: &str = "None";

/// One way of spelling the same assignment: the `UpdateExpression`, and the placeholder the
/// request binds to [`GROWN`] where it names the attribute through one.
struct Spelling {
    case: &'static str,
    /// The tag this row's keys are built from, so every row addresses its own items.
    tag: &'static str,
    /// The one-byte key value this row addresses in [`SHORT_TABLE`].
    short_key: &'static str,
    expression: &'static str,
    placeholder: Option<&'static str>,
}

/// The two spellings of one assignment, which the item-size accounting must not tell apart.
const SPELLINGS: &[Spelling] = &[
    Spelling {
        case: "the attribute named in the expression",
        tag: "direct",
        short_key: "1",
        expression: "SET grow = :v",
        placeholder: None,
    },
    Spelling {
        case: "the attribute reached through an ExpressionAttributeNames placeholder",
        tag: "placeheld",
        short_key: "2",
        expression: "SET #g = :v",
        placeholder: Some("#g"),
    },
];

impl Spelling {
    /// The `Update` action this spelling states against `table` over `key`, with an operand of
    /// `operand` single-byte characters.
    fn update(&self, table: &str, key: Value, operand: usize) -> Value {
        let mut action = json!({
            "TableName": table,
            "Key": key,
            "UpdateExpression": self.expression,
            "ExpressionAttributeValues": {":v": {"S": "x".repeat(operand)}},
        });
        if let Some(placeholder) = self.placeholder {
            action["ExpressionAttributeNames"] = json!({placeholder: GROWN});
        }
        action
    }
}

/// `text` as a [`KEY_VALUE_BYTES`]-byte key value, so every key attribute of the two padded
/// tables holds the same number of bytes whatever a row calls it.
fn padded(text: &str) -> String {
    assert!(
        text.len() <= KEY_VALUE_BYTES,
        "case {text:?}: a key value this suite pads is at most {KEY_VALUE_BYTES} bytes long"
    );
    let mut value = text.to_string();
    while value.len() < KEY_VALUE_BYTES {
        value.push('0');
    }
    value
}

/// The key map addressing `tag` in [`QUOTA_TABLE`].
fn quota_key(tag: &str) -> Value {
    json!({PARTITION: {"S": padded(tag)}})
}

/// The key map addressing `tag` in [`SORTED_TABLE`].
fn sorted_key(tag: &str) -> Value {
    json!({PARTITION: {"S": padded(tag)}, SORT: {"S": padded("sort")}})
}

/// The bytes the key portion of a [`QUOTA_TABLE`] item stores, and of a [`SHORT_TABLE`] one.
fn quota_key_bytes() -> usize {
    PARTITION.len() + KEY_VALUE_BYTES
}

fn short_key_bytes() -> usize {
    SHORT_PARTITION.len() + 1
}

/// The operand that leaves a seeded [`QUOTA_TABLE`] item holding `total` bytes: the total less
/// its key portion, the attribute it was seeded with, and the name the change writes at.
fn quota_operand(total: usize) -> usize {
    total - quota_key_bytes() - HELD.len() - HELD_VALUE.len() - GROWN.len()
}

/// The ceiling a [`SHORT_TABLE`] update is held to — the quota less what its key portion is
/// short of the floor it is charged at — and the longest operand that fills it.
fn short_ceiling() -> usize {
    MAX_ITEM_BYTES - (UNTOUCHED_PORTION_FLOOR - short_key_bytes())
}

fn short_operand() -> usize {
    short_ceiling() - short_key_bytes() - GROWN.len()
}

/// An emulator holding the three tables the rows are driven against, each waited out through
/// the harness's bounded poll for the documented `CREATING` -> `ACTIVE` transition. Every
/// create is submitted before the first poll, so the three settle over one span.
async fn tables() -> MultiServiceRouter {
    let router = emulator();
    let declared = [
        (
            QUOTA_TABLE,
            json!([{"AttributeName": PARTITION, "KeyType": "HASH"}]),
            json!([{"AttributeName": PARTITION, "AttributeType": "S"}]),
        ),
        (
            SHORT_TABLE,
            json!([{"AttributeName": SHORT_PARTITION, "KeyType": "HASH"}]),
            json!([{"AttributeName": SHORT_PARTITION, "AttributeType": "S"}]),
        ),
        (
            SORTED_TABLE,
            json!([{"AttributeName": PARTITION, "KeyType": "HASH"},
                   {"AttributeName": SORT, "KeyType": "RANGE"}]),
            json!([{"AttributeName": PARTITION, "AttributeType": "S"},
                   {"AttributeName": SORT, "AttributeType": "S"}]),
        ),
    ];
    for (name, schema, definitions) in &declared {
        ok(
            &router,
            "CreateTable",
            json!({
                "TableName": name,
                "KeySchema": schema,
                "AttributeDefinitions": definitions,
                "BillingMode": "PAY_PER_REQUEST",
            }),
        )
        .await;
    }
    for (name, _, _) in &declared {
        describe_when_active(&router, name, name).await;
    }
    router
}

/// `PutItem` the key map `key` into `table`, carrying [`HELD`] where `holds` says so.
async fn seed(router: &MultiServiceRouter, table: &str, key: &Value, holds: bool) {
    let mut item = key.clone();
    if holds {
        item[HELD] = json!({"S": HELD_VALUE});
    }
    ok(router, "PutItem", json!({"TableName": table, "Item": item})).await;
}

/// What the item under `key` holds at `attribute`, as a `ConsistentRead` reports it, and
/// `Value::Null` where the item — or the attribute — is not there.
async fn stored(
    router: &MultiServiceRouter,
    table: &str,
    key: &Value,
    attribute: &str,
) -> Value {
    let read = ok(
        router,
        "GetItem",
        json!({"TableName": table, "Key": key.clone(), "ConsistentRead": true}),
    )
    .await;
    read["Item"][attribute].clone()
}

/// The length of the string the item under `key` holds at `attribute`, or `None` where it holds
/// no such string.
async fn stored_length(
    router: &MultiServiceRouter,
    table: &str,
    key: &Value,
    attribute: &str,
) -> Option<usize> {
    stored(router, table, key, attribute).await["S"]
        .as_str()
        .map(str::len)
}

/// What a cancelled transaction answers, read as a client reads it: the status, the error class,
/// the top-level sentence over the per-slot codes in request order, and one reason per slot —
/// `messages` is the sentence each slot reports, `None` for a slot nothing was wrong with,
/// which carries no `Message` member at all.
fn assert_cancelled(
    case: &str,
    status: u16,
    body: &Value,
    codes: &[&str],
    messages: &[Option<&str>],
) {
    let sentence = format!(
        "Transaction cancelled, please refer cancellation reasons for specific reasons [{}]",
        codes.join(", ")
    );
    assert_eq!(
        (status, error_type(body).as_str(), message(body).as_str()),
        (400, CANCELLED_TYPE, sentence.as_str()),
        "case {case:?}: expected 400 {CANCELLED_TYPE} {sentence:?}, got {status} with {body}"
    );
    let reported: Vec<(Option<&str>, Option<&str>)> = body["CancellationReasons"]
        .as_array()
        .map(|reasons| {
            reasons
                .iter()
                .map(|reason| {
                    (
                        reason["Code"].as_str(),
                        reason.get("Message").and_then(Value::as_str),
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    let expected: Vec<(Option<&str>, Option<&str>)> = codes
        .iter()
        .zip(messages)
        .map(|(code, sentence)| (Some(*code), *sentence))
        .collect();
    assert_eq!(
        reported, expected,
        "case {case:?}: expected the ordered reason list {expected:?}, got {reported:?} in \
         {body}"
    );
}

/// RULE: a change that leaves the item past the quota over bytes the stored item already held
/// cancels the transaction, with the quota's sentence against that slot — and the change that
/// fills the quota exactly commits — however the attribute it writes is spelled.
#[tokio::test]
async fn a_growth_over_stored_bytes_cancels_whatever_the_attribute_is_called() {
    let router = tables().await;

    for spelling in SPELLINGS {
        // The change that fills the quota exactly, which must commit and read back whole: the
        // served side of the boundary the row below crosses.
        let fits = quota_key(&format!("{}-fits", spelling.tag));
        seed(&router, QUOTA_TABLE, &fits, true).await;
        let operand = quota_operand(MAX_ITEM_BYTES);
        ok(
            &router,
            "TransactWriteItems",
            json!({"TransactItems": [
                {"Update": spelling.update(QUOTA_TABLE, fits.clone(), operand)}
            ]}),
        )
        .await;
        let grown = stored_length(&router, QUOTA_TABLE, &fits, GROWN).await;
        assert_eq!(
            grown,
            Some(operand),
            "case {:?}: expected the change filling the quota to read back whole, {operand} \
             byte(s) of {GROWN}, got {grown:?}",
            spelling.case
        );

        // One byte past it the transaction is CANCELLED over that slot, and the stored item is
        // left exactly as it was.
        let over = quota_key(&format!("{}-over", spelling.tag));
        seed(&router, QUOTA_TABLE, &over, true).await;
        let (status, body) = call(
            &router,
            "TransactWriteItems",
            json!({"TransactItems": [
                {"Update": spelling.update(QUOTA_TABLE, over.clone(), operand + 1)}
            ]}),
        )
        .await;
        assert_cancelled(
            spelling.case,
            status,
            &body,
            &[VALIDATION_ERROR_CODE],
            &[Some(UPDATE_TOO_BIG)],
        );
        let held = stored(&router, QUOTA_TABLE, &over, HELD).await;
        assert_eq!(
            held,
            json!({"S": HELD_VALUE}),
            "case {:?}: a cancelled transaction leaves {HELD} where it was, got {held:?}",
            spelling.case
        );
        let grown = stored(&router, QUOTA_TABLE, &over, GROWN).await;
        assert_eq!(
            grown,
            Value::Null,
            "case {:?}: a cancelled transaction writes nothing, got {grown:?} at {GROWN}",
            spelling.case
        );
    }
}

/// RULE, the request's own side: where the part of the item the change leaves alone is below the
/// floor it is charged at, the request was held to a ceiling UNDER the quota that no stored item
/// can lift, so a statement crossing it refuses the CALL — the validation class, the update
/// path's sentence and no reason list at all, exactly as the single-item `UpdateItem` of the
/// same statement is refused — and the spelling of the attribute moves that ceiling no more than
/// it moves the quota's.
#[tokio::test]
async fn a_request_held_to_its_own_ceiling_refuses_the_call_whatever_the_attribute_is_called() {
    let router = tables().await;

    for spelling in SPELLINGS {
        let key = json!({SHORT_PARTITION: {"S": spelling.short_key}});
        seed(&router, SHORT_TABLE, &key, false).await;

        // At that ceiling the change is served and reads back whole.
        let largest = short_operand();
        ok(
            &router,
            "TransactWriteItems",
            json!({"TransactItems": [
                {"Update": spelling.update(SHORT_TABLE, key.clone(), largest)}
            ]}),
        )
        .await;
        let grown = stored_length(&router, SHORT_TABLE, &key, GROWN).await;
        assert_eq!(
            grown,
            Some(largest),
            "case {:?}: expected the largest change the request's own ceiling admits to read \
             back whole, {largest} byte(s), got {grown:?}",
            spelling.case
        );

        // One byte past it the CALL is refused — the item it would leave still fits the quota's
        // own count, so nothing became too large — and the same statement is refused the same
        // way through the single-item surface.
        let action = spelling.update(SHORT_TABLE, key.clone(), largest + 1);
        let (status, body) = call(
            &router,
            "TransactWriteItems",
            json!({"TransactItems": [{"Update": action.clone()}]}),
        )
        .await;
        assert_eq!(
            (status, error_type(&body).as_str(), message(&body).as_str()),
            (400, VALIDATION_SHAPE_ID, UPDATE_TOO_BIG),
            "case {:?}: expected 400 {VALIDATION_SHAPE_ID} {UPDATE_TOO_BIG:?}, got {status} with \
             {body}",
            spelling.case
        );
        assert!(
            body.get("CancellationReasons").is_none(),
            "case {:?}: a refused call grades no slot, so it reports no reason list, got {body}",
            spelling.case
        );
        let (status, body) = call(&router, "UpdateItem", action).await;
        assert_eq!(
            (status, error_code(&body).as_str(), message(&body).as_str()),
            (400, "ValidationException", UPDATE_TOO_BIG),
            "case {:?}: expected UpdateItem to refuse the same statement, got {status} with \
             {body}",
            spelling.case
        );

        // Neither refusal was applied: the item still holds what the served change left it.
        let grown = stored_length(&router, SHORT_TABLE, &key, GROWN).await;
        assert_eq!(
            grown,
            Some(largest),
            "case {:?}: a refused change leaves the stored item where it was, expected \
             {largest} byte(s), got {grown:?}",
            spelling.case
        );
    }
}

/// RULE: the reason list is "an ordered list of errors for each item in the request [...]
/// ordered according to the ordering of the TransactItems request parameter", whichever table
/// each slot addresses — so a transaction spanning two tables grades the offending slot where
/// the request put it and reports the null code with no message for every blameless sibling,
/// and nothing it carried is applied in EITHER table.
#[tokio::test]
async fn every_slot_of_a_cancelled_two_table_transaction_is_graded_in_request_order() {
    let router = tables().await;

    // The slots of the cancelled transaction: a `Put` whose key must still hold nothing, the
    // offending `Update`, a `Delete` whose item must still be there, and a `ConditionCheck`
    // that holds.
    let written = sorted_key("written");
    let deleted = sorted_key("deleted");
    let checked = quota_key("checked");
    let grows = quota_key("grows");
    seed(&router, SORTED_TABLE, &deleted, true).await;
    seed(&router, QUOTA_TABLE, &checked, false).await;
    seed(&router, QUOTA_TABLE, &grows, true).await;

    let spelling = &SPELLINGS[0];
    let slots = |operand: usize, put: &Value, delete: &Value, update: &Value| {
        json!({"TransactItems": [
            {"Put": {"TableName": SORTED_TABLE, "Item": put.clone()}},
            {"Update": spelling.update(QUOTA_TABLE, update.clone(), operand)},
            {"Delete": {"TableName": SORTED_TABLE, "Key": delete.clone()}},
            {"ConditionCheck": {"TableName": QUOTA_TABLE, "Key": checked.clone(),
                                "ConditionExpression": format!("attribute_exists({PARTITION})")}},
        ]})
    };

    let case = "the offending slot of one table among three blameless slots of another";
    let operand = quota_operand(MAX_ITEM_BYTES);
    let (status, body) = call(
        &router,
        "TransactWriteItems",
        slots(operand + 1, &written, &deleted, &grows),
    )
    .await;
    assert_cancelled(
        case,
        status,
        &body,
        &[
            NO_REASON_CODE,
            VALIDATION_ERROR_CODE,
            NO_REASON_CODE,
            NO_REASON_CODE,
        ],
        &[None, Some(UPDATE_TOO_BIG), None, None],
    );

    // Nothing the cancelled transaction carried landed, in either table.
    let put = stored(&router, SORTED_TABLE, &written, PARTITION).await;
    assert_eq!(
        put,
        Value::Null,
        "case {case:?}: a cancelled transaction writes nothing, got {put:?} under the key its \
         Put addressed"
    );
    let kept = stored(&router, SORTED_TABLE, &deleted, HELD).await;
    assert_eq!(
        kept,
        json!({"S": HELD_VALUE}),
        "case {case:?}: a cancelled transaction deletes nothing, got {kept:?} under the key its \
         Delete addressed"
    );
    let grown = stored(&router, QUOTA_TABLE, &grows, GROWN).await;
    assert_eq!(
        grown,
        Value::Null,
        "case {case:?}: a cancelled transaction applies no change, got {grown:?} at {GROWN}"
    );

    // The same four slots with the change that fills the quota exactly commit as one: the
    // cancellation above is the quota and not the shape of a two-table transaction.
    let case = "the same four slots inside the quota";
    let committed = sorted_key("committed");
    let removed = sorted_key("removed");
    let fits = quota_key("fits");
    seed(&router, SORTED_TABLE, &removed, true).await;
    seed(&router, QUOTA_TABLE, &fits, true).await;
    ok(
        &router,
        "TransactWriteItems",
        slots(operand, &committed, &removed, &fits),
    )
    .await;
    let put = stored(&router, SORTED_TABLE, &committed, PARTITION).await;
    assert_eq!(
        put,
        json!({"S": padded("committed")}),
        "case {case:?}: expected the committed Put stored, got {put:?}"
    );
    let gone = stored(&router, SORTED_TABLE, &removed, PARTITION).await;
    assert_eq!(
        gone,
        Value::Null,
        "case {case:?}: expected the committed Delete to have removed the item, got {gone:?}"
    );
    let grown = stored_length(&router, QUOTA_TABLE, &fits, GROWN).await;
    assert_eq!(
        grown,
        Some(operand),
        "case {case:?}: expected the committed change to read back whole, {operand} byte(s), got \
         {grown:?}"
    );
}
