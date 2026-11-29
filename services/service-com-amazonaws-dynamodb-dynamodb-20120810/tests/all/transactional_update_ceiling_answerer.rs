// SPDX-License-Identifier: CC0-1.0

//! End-to-end suite for WHO answers for the documented item-size ceiling when a
//! `TransactWriteItems` `Update` crosses it, driven over the wire (`POST /` with
//! `X-Amz-Target: DynamoDB_20120810.<Operation>`) in more than one Region.
//!
//! RULE: an update is weighed over the bytes the item it leaves STORES plus what the update
//! path charges the REQUEST for its own shape — the part of the item its clauses leave alone
//! charged at a floor however few bytes it holds — and WHO answers for a crossing follows
//! WHICH of the two ceilings bound the request, nothing else. A request charged something of
//! its own was held to a ceiling UNDER the quota that no stored item can lift, so what crosses
//! it is the statement's own ask: the CALL is refused, HTTP 400 in the validation class with
//! the sentence the update path words that quota with and no reason list, exactly as the
//! single-item `UpdateItem` of the same statement is refused. A request charged nothing of its
//! own was held to the quota's own count, so a crossing is the item having become too large —
//! "an item size becomes too large (larger than 400 KB) [...] or a similar validation error
//! occurs because of changes made by the transaction", one of the circumstances
//! `TransactionCanceledException` documents — and the transaction is CANCELLED with that
//! action named in the ordered reason list. Neither answer applies anything, and neither
//! moves with the Region the call is signed for or with whether the addressed key holds an
//! item at all.
//!
//! The rows span what the rule generalises over: WHICH ceiling bound the request (a key
//! portion below the floor it is charged at, and one that fills it), the Region the call is
//! signed for, whether the addressed key HOLDS an item, and how far past the ceiling the
//! statement reaches (the byte after it, and twenty bytes past it). The boundary is driven
//! from the served side for each ceiling: the largest item that ceiling admits commits through
//! the transaction and reads back whole. The second test puts the two update surfaces side by
//! side on the same statement, so the ceiling is pinned as ONE byte count both of them stop
//! at, differing only in who answers for it.
//!
//! Source of the quota: "Service, Account, and Table Quotas" in the Amazon DynamoDB Developer
//! Guide ("The maximum item size in DynamoDB is 400 KB"), counted the way the guide counts an
//! item: "the lengths of its attribute names and values". Source of the cancel circumstance:
//! `TransactWriteItems`' own `TransactionCanceledException`.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::emulator::{call_in, emulator, error_code, error_type, message, ok_in, table_when};

/// The Regions every row is driven in. A table name resolves inside ONE Region, so each
/// holds its own table of the same name, and the answer to one statement must not depend on
/// which of them the call was signed for.
const REGIONS: [&str; 2] = ["us-east-1", "us-west-2"];

/// The documented item quota, 400 KB, in the bytes an item stores.
const MAX_ITEM_BYTES: usize = 400 * 1024;

/// The least the part of an item a change leaves alone is charged against that quota when the
/// change is stated as an expression, as the service states it
/// (`state::UNTOUCHED_PORTION_FLOOR_BYTES`).
const UNTOUCHED_PORTION_FLOOR: usize = 22;

/// The attribute every statement below writes, addressed through a substituted name so no
/// row depends on whether its spelling is a reserved word of the expression language.
const WRITTEN: &str = "v";

/// What a seeded item holds under that attribute before the statement runs — the bytes a
/// refused or cancelled statement must leave exactly as they were.
const SEED: &str = "start";

/// The byte every payload is filled with, so a committed statement can be read back as the
/// whole value it wrote rather than only as a byte count.
const FILLER: u8 = b'x';

/// AWS's fixed sentence for a change that would leave the item past the quota. The whole
/// sentence is fixed text: it carries no value from the request.
const UPDATE_TOO_BIG: &str = "Item size to update has exceeded the maximum allowed size";

/// The whole shape id the wire carries for the validation class, which is what a client
/// branching on `__type` matches.
const VALIDATION_SHAPE_ID: &str = "com.amazon.coral.validate#ValidationException";

/// The `CancellationReason$Code` an action that broke a rule of the service reports.
const VALIDATION_ERROR_CODE: &str = "ValidationError";

/// The whole top-level sentence a cancelled transaction carries over one offending slot: the
/// fixed sentence followed by the per-slot code list the request's own slots yield.
const CANCELLED_MESSAGE: &str = "Transaction cancelled, please refer cancellation reasons for \
                                 specific reasons [ValidationError]";

/// A table whose key portion decides WHICH ceiling a statement that leaves it alone is held
/// to: the bytes of its partition key's name and of every key value the rows address it by.
#[derive(Clone, Copy)]
struct Surface {
    /// What a panic calls this ceiling.
    name: &'static str,
    table: &'static str,
    partition: &'static str,
    /// The bytes every key value of this table holds, which the rows pad their tags to.
    key_bytes: usize,
}

/// The table whose key portion holds the FEWEST bytes an item can — one byte of name beside
/// one byte of value — so the part of the item a change leaves alone sits below the floor it
/// is charged at and the request is held to a ceiling of its own.
const FLOOR_BOUND: Surface = Surface {
    name: "a key portion below the floor",
    table: "TxnCeilingShortKey",
    partition: "k",
    key_bytes: 1,
};

/// The table whose key portion FILLS that floor, so the update path charges such a request
/// nothing of its own and the ceiling it is held to is the quota's own count.
const QUOTA_ITSELF: Surface = Surface {
    name: "a key portion that fills the floor",
    table: "TxnCeilingFilledKey",
    partition: "pk",
    key_bytes: 20,
};

impl Surface {
    /// The bytes of the part of the item a statement of these rows leaves alone: the key
    /// attribute, which no clause may address.
    fn untouched(self) -> usize {
        self.partition.len() + self.key_bytes
    }

    /// Whether the update path charges a request of this shape anything beyond the bytes the
    /// item it leaves stores — the part it leaves alone charged at its floor rather than at
    /// the bytes it holds — which is what tells the two ceilings apart.
    fn charges_its_own_ceiling(self) -> bool {
        self.untouched() < UNTOUCHED_PORTION_FLOOR
    }

    /// The largest item, in the bytes it STORES, a statement of these rows is admitted with
    /// here: the quota less whatever the floor charges over the bytes the key portion holds.
    fn ceiling(self) -> usize {
        MAX_ITEM_BYTES - UNTOUCHED_PORTION_FLOOR.saturating_sub(self.untouched())
    }

    /// The key value a row addresses, its tag padded to the bytes every key value of this
    /// table holds so the arithmetic above is the same for every row.
    fn key_value(self, tag: &str) -> String {
        assert!(
            tag.len() <= self.key_bytes,
            "case {tag:?}: the row tag must fit the {} key value of {}",
            self.key_bytes,
            self.table
        );
        let mut value = tag.to_string();
        while value.len() < self.key_bytes {
            value.push('0');
        }
        value
    }

    /// The payload a statement has to carry for the item it asks for to store `asks_for`
    /// bytes: those bytes less the key attribute and the written attribute's own name.
    fn payload_for(self, asks_for: usize) -> usize {
        asks_for - self.untouched() - WRITTEN.len()
    }
}

/// How one statement is answered.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Answer {
    /// The transaction commits and the item reads back whole.
    Committed,
    /// The CALL is refused, grading no action.
    RefusedCall,
    /// The transaction is CANCELLED, with the offending action named in the reason list.
    CancelledTransaction,
}

/// One row: a statement against one of the two ceilings, and the answer the rule gives it.
struct Row {
    case: &'static str,
    surface: Surface,
    /// The tag this row's key value is built from, so every row addresses its own item.
    tag: &'static str,
    /// Whether the addressed key holds an item before the statement runs.
    seeded: bool,
    /// The bytes the item the statement ASKS FOR stores.
    asks_for: usize,
    expect: Answer,
}

/// The rows, spanning which ceiling bound the request, whether the addressed key holds an
/// item, and how far past the ceiling the statement reaches — with the served side of each
/// ceiling beside them.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "the largest item the floor-bound ceiling admits",
            surface: FLOOR_BOUND,
            tag: "1",
            seeded: true,
            asks_for: FLOOR_BOUND.ceiling(),
            expect: Answer::Committed,
        },
        Row {
            case: "one byte past the floor-bound ceiling, on a key that holds an item",
            surface: FLOOR_BOUND,
            tag: "2",
            seeded: true,
            asks_for: FLOOR_BOUND.ceiling() + 1,
            expect: Answer::RefusedCall,
        },
        Row {
            case: "the flat quota itself, which the floor-bound ceiling sits under",
            surface: FLOOR_BOUND,
            tag: "3",
            seeded: true,
            asks_for: MAX_ITEM_BYTES,
            expect: Answer::RefusedCall,
        },
        Row {
            case: "one byte past the floor-bound ceiling, on a key that holds nothing",
            surface: FLOOR_BOUND,
            tag: "4",
            seeded: false,
            asks_for: FLOOR_BOUND.ceiling() + 1,
            expect: Answer::RefusedCall,
        },
        Row {
            case: "the largest item the quota's own count admits",
            surface: QUOTA_ITSELF,
            tag: "fits",
            seeded: true,
            asks_for: QUOTA_ITSELF.ceiling(),
            expect: Answer::Committed,
        },
        Row {
            case: "one byte past the quota, over bytes a stored item already held",
            surface: QUOTA_ITSELF,
            tag: "over",
            seeded: true,
            asks_for: QUOTA_ITSELF.ceiling() + 1,
            expect: Answer::CancelledTransaction,
        },
        Row {
            case: "one byte past the quota, on a key that holds nothing",
            surface: QUOTA_ITSELF,
            tag: "none",
            seeded: false,
            asks_for: QUOTA_ITSELF.ceiling() + 1,
            expect: Answer::CancelledTransaction,
        },
    ]
}

/// An emulator holding both tables in both Regions, each one `ACTIVE`.
///
/// Every create is issued first and only then waited out, so the transitions the clock owes
/// the four tables run together rather than one after another.
async fn ready() -> MultiServiceRouter {
    let router = emulator();
    for region in REGIONS {
        for surface in [FLOOR_BOUND, QUOTA_ITSELF] {
            let created = ok_in(
                &router,
                region,
                "CreateTable",
                json!({
                    "TableName": surface.table,
                    "KeySchema": [{"AttributeName": surface.partition, "KeyType": "HASH"}],
                    "AttributeDefinitions": [
                        {"AttributeName": surface.partition, "AttributeType": "S"}
                    ],
                    "BillingMode": "PAY_PER_REQUEST",
                }),
            )
            .await;
            assert_eq!(
                created["TableDescription"]["TableStatus"],
                json!("CREATING"),
                "case create {} in {region}: a new table is reported CREATING, got {created}",
                surface.table
            );
        }
    }
    for region in REGIONS {
        for surface in [FLOOR_BOUND, QUOTA_ITSELF] {
            table_when(&router, surface.name, region, surface.table, |table| {
                table["TableStatus"] == json!("ACTIVE")
            })
            .await;
        }
    }
    router
}

/// The `Key` map one statement addresses.
fn key_of(surface: Surface, key: &str) -> Value {
    let mut map = serde_json::Map::new();
    map.insert(surface.partition.to_string(), json!({"S": key}));
    Value::Object(map)
}

/// The `Update` request one statement makes: a single assignment of a payload of `payload`
/// bytes into the one attribute these rows write.
fn update_of(surface: Surface, key: &str, payload: usize) -> Value {
    json!({
        "TableName": surface.table,
        "Key": key_of(surface, key),
        "UpdateExpression": "SET #a = :v",
        "ExpressionAttributeNames": {"#a": WRITTEN},
        "ExpressionAttributeValues": {
            ":v": {"S": String::from_utf8(vec![FILLER; payload]).expect("ASCII filler")}
        },
    })
}

/// Store the seed item under `key`, which is what a row that addresses a key holding an item
/// starts from.
async fn seed(router: &MultiServiceRouter, region: &str, surface: Surface, key: &str) {
    let mut item = serde_json::Map::new();
    item.insert(surface.partition.to_string(), json!({"S": key}));
    item.insert(WRITTEN.to_string(), json!({"S": SEED}));
    ok_in(
        router,
        region,
        "PutItem",
        json!({"TableName": surface.table, "Item": Value::Object(item)}),
    )
    .await;
}

/// What the written attribute holds under `key` right now, or `None` where that key holds no
/// item at all.
async fn stored(
    router: &MultiServiceRouter,
    region: &str,
    surface: Surface,
    key: &str,
) -> Option<String> {
    let read = ok_in(
        router,
        region,
        "GetItem",
        json!({
            "TableName": surface.table,
            "Key": key_of(surface, key),
            "ConsistentRead": true,
        }),
    )
    .await;
    read["Item"][WRITTEN]["S"].as_str().map(ToString::to_string)
}

/// How the written attribute reads back, as the assertions below state it: its byte count,
/// and whether every byte of it is the filler a committed payload is made of.
fn reading(value: Option<&String>) -> Option<(usize, bool)> {
    value.map(|held| (held.len(), held.bytes().all(|byte| byte == FILLER)))
}

/// Assert the CALL was refused as the request it is: the status, the whole validation shape
/// id, the sentence, and no reason list — a refused call grades no action.
fn assert_refused(case: &str, status: u16, body: &Value) {
    assert_eq!(
        (status, error_type(body).as_str(), message(body).as_str()),
        (400, VALIDATION_SHAPE_ID, UPDATE_TOO_BIG),
        "case {case:?}: expected 400 {VALIDATION_SHAPE_ID} {UPDATE_TOO_BIG:?}, got {status} \
         with {body}"
    );
    assert!(
        body.get("CancellationReasons").is_none(),
        "case {case:?}: a refused call grades no action, so it reports no reason list, got \
         {body}"
    );
}

/// Assert the transaction was CANCELLED over the one action it carried: the status, the
/// cancellation class, the top-level sentence over the per-slot code list, and that action's
/// own reason.
fn assert_cancelled(case: &str, status: u16, body: &Value) {
    assert_eq!(
        (status, error_code(body).as_str(), message(body).as_str()),
        (400, "TransactionCanceledException", CANCELLED_MESSAGE),
        "case {case:?}: expected the transaction cancelled over that action, got {status} \
         with {body}"
    );
    assert_eq!(
        (
            body["CancellationReasons"][0]["Code"].as_str(),
            body["CancellationReasons"][0]["Message"].as_str(),
        ),
        (Some(VALIDATION_ERROR_CODE), Some(UPDATE_TOO_BIG)),
        "case {case:?}: expected that action's reason to word the quota, got {body}"
    );
}

#[tokio::test]
async fn who_answers_for_the_item_ceiling_follows_which_ceiling_bound_the_request() {
    let router = ready().await;

    for region in REGIONS {
        for row in rows() {
            let case = format!("{} ({}) in {region}", row.case, row.surface.name);
            let key = row.surface.key_value(row.tag);
            if row.seeded {
                seed(&router, region, row.surface, &key).await;
            }
            let payload = row.surface.payload_for(row.asks_for);
            let (status, body) = call_in(
                &router,
                region,
                "TransactWriteItems",
                json!({"TransactItems": [{"Update": update_of(row.surface, &key, payload)}]}),
            )
            .await;

            match row.expect {
                Answer::Committed => assert_eq!(
                    status, 200,
                    "case {case:?}: expected the statement the ceiling admits to commit, got \
                     {status} with {body}"
                ),
                Answer::RefusedCall => assert_refused(&case, status, &body),
                Answer::CancelledTransaction => assert_cancelled(&case, status, &body),
            }

            // What the addressed key holds afterwards: the payload a committed statement
            // wrote, read back whole, or exactly what the key held before — an absent key is
            // not created by a statement that was not applied.
            let held = stored(&router, region, row.surface, &key).await;
            let expected = match (row.expect, row.seeded) {
                (Answer::Committed, _) => Some((payload, true)),
                (_, true) => Some((SEED.len(), false)),
                (_, false) => None,
            };
            assert_eq!(
                reading(held.as_ref()),
                expected,
                "case {case:?}: expected the written attribute to read back as \
                 {expected:?} (byte count, all filler), got {:?}",
                reading(held.as_ref())
            );
        }
    }
}

#[tokio::test]
async fn both_update_surfaces_stop_at_the_same_byte_of_the_same_ceiling() {
    // One ceiling per table, driven through the single-item `UpdateItem` and through the
    // transactional `Update` of the SAME statement: both admit the item that fills it and
    // both stop at the byte after it, wording that quota with one sentence. What differs is
    // only WHO answers — a request charged a ceiling of its own refuses the call on either
    // surface, while one held to the quota's own count cancels the transaction and refuses
    // the single-item call, because a single-item call has no action to cancel.
    let router = ready().await;
    let region = REGIONS[0];

    for (surface, tag) in [(FLOOR_BOUND, "7"), (QUOTA_ITSELF, "pair")] {
        let case = format!("{} on both update surfaces", surface.name);
        let key = surface.key_value(tag);
        seed(&router, region, surface, &key).await;
        let admitted = surface.payload_for(surface.ceiling());
        let past = surface.payload_for(surface.ceiling() + 1);

        // The single-item surface: the item the ceiling admits is stored, and the byte past
        // it is refused in the validation class with the sentence.
        ok_in(
            &router,
            region,
            "UpdateItem",
            update_of(surface, &key, admitted),
        )
        .await;
        let held = stored(&router, region, surface, &key).await;
        assert_eq!(
            reading(held.as_ref()),
            Some((admitted, true)),
            "case {case:?}: expected UpdateItem to store the item the ceiling admits whole, \
             got {:?}",
            reading(held.as_ref())
        );
        let (status, single) =
            call_in(&router, region, "UpdateItem", update_of(surface, &key, past)).await;
        assert_eq!(
            (status, error_code(&single).as_str(), message(&single).as_str()),
            (400, "ValidationException", UPDATE_TOO_BIG),
            "case {case:?}: expected UpdateItem to refuse the byte past the ceiling, got \
             {status} with {single}"
        );

        // The transactional surface, on the same two statements.
        ok_in(
            &router,
            region,
            "TransactWriteItems",
            json!({"TransactItems": [{"Update": update_of(surface, &key, admitted)}]}),
        )
        .await;
        let held = stored(&router, region, surface, &key).await;
        assert_eq!(
            reading(held.as_ref()),
            Some((admitted, true)),
            "case {case:?}: expected the transaction to commit the item the ceiling admits \
             whole, got {:?}",
            reading(held.as_ref())
        );
        let (status, transactional) = call_in(
            &router,
            region,
            "TransactWriteItems",
            json!({"TransactItems": [{"Update": update_of(surface, &key, past)}]}),
        )
        .await;
        let stated = if surface.charges_its_own_ceiling() {
            assert_refused(&case, status, &transactional);
            message(&transactional)
        } else {
            assert_cancelled(&case, status, &transactional);
            transactional["CancellationReasons"][0]["Message"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        };
        assert_eq!(
            stated,
            message(&single),
            "case {case:?}: one quota is worded with one sentence on both surfaces, got \
             {stated:?} from the transaction and {:?} from UpdateItem",
            message(&single)
        );

        // Neither refusal applied anything: the item the ceiling admitted is still there.
        let held = stored(&router, region, surface, &key).await;
        assert_eq!(
            reading(held.as_ref()),
            Some((admitted, true)),
            "case {case:?}: a refused statement leaves the stored item where it was, got {:?}",
            reading(held.as_ref())
        );
    }
}
