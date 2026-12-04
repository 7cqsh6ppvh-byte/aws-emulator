// SPDX-License-Identifier: CC0-1.0

//! What a TRANSACTIONAL call of an `AMAZON_DYNAMODB` data source does: the ONE DynamoDB call
//! that carries every action the request object's `transactItems` states, so either all of them
//! are applied or none is.
//!
//! The request object of such a call carries no `key`, `attributeValues` or `condition` of its
//! own: each ENTRY of `transactItems` names the `table` it addresses and — for a write — the
//! `operation` it performs there, beside the members that operation takes. Each entry becomes
//! one element of the call's own `TransactItems`, in the order the request wrote them:
//!
//! * `TransactGetItems` carries one `Get` per entry (the key it reads and the projection it
//!   reads it through), and answers one slot per entry in that same order — `null` where the
//!   table held no item for that entry's key, which is what keeps every later slot attributed
//!   to the entry that asked for it;
//! * `TransactWriteItems` carries the action each entry's own `operation` names — `Put`,
//!   `Update`, `Delete` or `ConditionCheck` — and answers the `keys` the entries addressed,
//!   because a transaction that was applied carries nothing else back.
//!
//! A transaction DynamoDB cancelled is reported as that service's own
//! `TransactionCanceledException`, whose sentence lists one reason code per entry in the same
//! order; the reasons themselves are carried on to the resolver's response half beside the
//! keys, each with the item that caused it where the action asked for that item
//! ([`reasons`]). An action stating a condition asks for it by default, which is what lets a
//! response half report the row that already stood where a write was refused.
//!
//! Nothing is read or written here: this module turns one request object into one call and one
//! answer into one result.

use super::*;

/// The `TransactGetItems` call the request object asks for: one `Get` per entry of
/// `transactItems`, in the order the request wrote them.
pub(super) fn get_request(requested: &Json) -> Result<Json, Refused> {
    let stated = entries(requested, Call::TransactGetItems)?;
    let mut built = Vec::with_capacity(stated.len());
    for (at, entry) in stated.iter().enumerate() {
        let mut get = JsonMap::new();
        get.insert(
            TABLE_NAME_INPUT.to_string(),
            addressed_table(entry, at, GET_ENTRY)?,
        );
        get.insert(KEY_INPUT.to_string(), addressed_key(entry, GET_ENTRY)?);
        expression(entry, PROJECTION_MEMBER)?.carry(&mut get, PROJECTION_EXPRESSION_INPUT);
        built.push(json!({GET_ACTION_INPUT: Json::Object(get)}));
    }
    Ok(json!({TRANSACT_ITEMS_INPUT: Json::Array(built)}))
}

/// The `TransactWriteItems` call the request object asks for: one action per entry of
/// `transactItems`, of the kind that entry's own `operation` names.
pub(super) fn write_request(requested: &Json) -> Result<Json, Refused> {
    let stated = entries(requested, Call::TransactWriteItems)?;
    let mut built = Vec::with_capacity(stated.len());
    for (at, entry) in stated.iter().enumerate() {
        let mut action = JsonMap::new();
        let performed = performed(entry, at)?;
        action.insert(
            TABLE_NAME_INPUT.to_string(),
            addressed_table(entry, at, performed.label())?,
        );
        match performed {
            // A put carries the item it writes, which is the key the entry addresses and the
            // values it states beside it — the same one item an unbatched `PutItem` describes.
            Action::Put => {
                action.insert(ITEM_INPUT.to_string(), written_item(entry, performed.label())?);
            }
            Action::Update => {
                action.insert(KEY_INPUT.to_string(), addressed_key(entry, performed.label())?);
                let update = expression(entry, UPDATE_MEMBER)?;
                if update.expression.is_none() {
                    return Err(Refused::request(requires_an_update(performed.label())));
                }
                update.carry(&mut action, UPDATE_EXPRESSION_INPUT);
            }
            Action::Delete | Action::Check => {
                action.insert(KEY_INPUT.to_string(), addressed_key(entry, performed.label())?);
            }
        }
        let condition = expression(entry, CONDITION_MEMBER)?;
        // A check performs nothing BUT its condition, so an entry that states none states no
        // check at all.
        if performed == Action::Check && condition.expression.is_none() {
            return Err(Refused::request(requires_a_condition(performed.label())));
        }
        let asks_for_the_item = condition.expression.is_some();
        condition.carry(&mut action, CONDITION_EXPRESSION_INPUT);
        // "Use `ReturnValuesOnConditionCheckFailure` to get the item attributes if the
        // condition fails": an action held to a condition asks for them unless its own
        // `returnValuesOnConditionCheckFailure` says otherwise, which is what carries the row
        // that already stood there into the cancellation reason a resolver reads.
        if asks_for_the_item {
            action.insert(
                RETURN_VALUES_ON_CONDITION_CHECK_FAILURE_INPUT.to_string(),
                Json::String(
                    if returns_the_item(entry) {
                        ALL_OLD
                    } else {
                        NONE_RETURNED
                    }
                    .to_string(),
                ),
            );
        }
        let member = performed.input();
        built.push(json!({member: Json::Object(action)}));
    }
    Ok(json!({TRANSACT_ITEMS_INPUT: Json::Array(built)}))
}

/// The result a `TransactGetItems` answers: one slot per entry of the request, in that order,
/// and the EMPTY item where the table held none for the entry's key.
///
/// A transactional read answers one `ItemResponse` per entry and "if the requested item could
/// not be retrieved, the ItemResponse object is empty" (`ItemResponse$Item`), so the slot of an
/// entry whose key stood at no item is the empty item that response carries rather than no value
/// at all: every slot of the list is an item, which is what lets a resolver read
/// `items[i]` for the entry at `i` without first asking whether anything stood there.
pub(super) fn get_result(answered: &Json) -> Json {
    let items: Vec<Json> = answered
        .get(RESPONSES_OUTPUT)
        .and_then(Json::as_array)
        .map(|responses| {
            responses
                .iter()
                .map(|response| match plain_member(response, ITEM_OUTPUT) {
                    Json::Null => Json::Object(JsonMap::new()),
                    held => held,
                })
                .collect()
        })
        .unwrap_or_default();
    json!({
        ITEMS_MEMBER: Json::Array(items),
        CANCELLATION_REASONS_MEMBER: Json::Null,
    })
}

/// The result a `TransactWriteItems` answers: the keys its entries addressed, in the order the
/// request wrote them, and no cancellation at all — a transaction that was applied was
/// cancelled for no entry.
pub(super) fn write_result(requested: &Json) -> Json {
    json!({
        KEYS_MEMBER_RESULT: Json::Array(addressed_keys(requested)),
        CANCELLATION_REASONS_MEMBER: Json::Null,
    })
}

/// What a CANCELLED transaction carries beside its sentence, which is the step's own
/// `ctx.result` while the response half runs over the failure: one reason per entry, and NO
/// keys or items at all — a cancelled transaction applied no entry, so it addressed nothing
/// and read nothing.
///
/// The reasons are the called service's own `CancellationReasons`, read in the order it
/// answered them: the `Code` an entry was cancelled under, the sentence stating it, and the
/// item that caused it where the action asked for that item — unmarshalled, as every other
/// value a resolver is handed is.
pub(super) fn cancelled(call: Call, document: &Json) -> Option<Json> {
    let reasons = reasons(document)?;
    let mut result = JsonMap::new();
    let addressed = if call == Call::TransactGetItems {
        ITEMS_MEMBER
    } else {
        KEYS_MEMBER_RESULT
    };
    result.insert(addressed.to_string(), Json::Null);
    result.insert(CANCELLATION_REASONS_MEMBER.to_string(), reasons);
    Some(Json::Object(result))
}

/// The reasons the called service answered, or `None` for a refusal that named none — which is
/// every refusal that is not a cancellation.
///
/// EVERY entry of the transaction has a reason and every reason carries the same three members,
/// because what a response half does with them is walk the list and compare each entry's own:
///
/// * `type` — the `Code` the entry was cancelled under;
/// * `message` — the sentence stating it;
/// * `item` — the item the entry's condition was weighed against, where its action asked for
///   that item ("use `ReturnValuesOnConditionCheckFailure` to get the item attributes if the
///   condition fails"), and `null` where it did not.
///
/// An entry nothing was wrong with is answered no sentence of its own and the code that says
/// exactly that — "if no error occurred for the associated item an error with a Null code and
/// Null message will be present" — so BOTH of its first two members state that code
/// ([`NO_CANCELLATION_REASON`]): a slot stating nothing at all could not be told from one no
/// reason was reported for.
fn reasons(document: &Json) -> Option<Json> {
    let answered = document
        .get(CANCELLATION_REASONS_OUTPUT)
        .and_then(Json::as_array)?;
    let read: Vec<Json> = answered
        .iter()
        .map(|reason| {
            let stated = |member: &str| {
                reason
                    .get(member)
                    .filter(|held| !held.is_null())
                    .cloned()
                    .unwrap_or_else(|| Json::String(NO_CANCELLATION_REASON.to_string()))
            };
            let mut carried = JsonMap::new();
            carried.insert(
                CANCELLATION_TYPE_MEMBER.to_string(),
                stated(CANCELLATION_CODE_OUTPUT),
            );
            carried.insert(
                CANCELLATION_MESSAGE_MEMBER.to_string(),
                stated(CANCELLATION_MESSAGE_OUTPUT),
            );
            carried.insert(
                CANCELLATION_ITEM_MEMBER.to_string(),
                plain_member(reason, ITEM_OUTPUT),
            );
            Json::Object(carried)
        })
        .collect();
    Some(Json::Array(read))
}

/// The tables this transaction addresses and the action each entry performs on one, which is
/// what the permissions in force are weighed over: every entry is an item the call reads or
/// writes, so every one of them is weighed.
///
/// One pair per DISTINCT action and table, in the order the entries first state them: a
/// permission is a fact about an action on a table rather than about one entry, so a
/// transaction stating the same pair again is weighed once — which is also what keeps the
/// weighing bounded by the tables the request names rather than by how many entries it chose
/// to carry. The pairs already weighed are held in a SET, so the walk costs one lookup per
/// entry however many of them there are.
pub(super) fn weighed(call: Call, requested: &Json) -> Vec<(String, String)> {
    let Some(stated) = requested
        .get(TRANSACT_ITEMS_MEMBER)
        .and_then(Json::as_array)
    else {
        return Vec::new();
    };
    let mut seen: ::std::collections::BTreeSet<(String, String)> =
        ::std::collections::BTreeSet::new();
    let mut weighed: Vec<(String, String)> = Vec::new();
    for entry in stated {
        let Some(table) = entry.get(TABLE_MEMBER).and_then(Json::as_str) else {
            continue;
        };
        let action = match call {
            Call::TransactGetItems => GET_ITEM.to_string(),
            _ => match performed(entry, 0) {
                Ok(performed) => performed.action().to_string(),
                Err(_) => continue,
            },
        };
        let pair = (format!("{ACTION_NAMESPACE}:{action}"), table.to_string());
        if seen.insert(pair.clone()) {
            weighed.push(pair);
        }
    }
    weighed
}

/// The entries of `transactItems`, or the refusal for a request stating none at all — or more
/// than the number of actions one transaction carries, which is refused BEFORE any action is
/// built, so neither the permissions weighed below nor the call itself can be multiplied by an
/// entry count the request chose.
fn entries(requested: &Json, call: Call) -> Result<Vec<Json>, Refused> {
    match requested.get(TRANSACT_ITEMS_MEMBER) {
        Some(Json::Array(stated)) if stated.len() > MAX_TRANSACT_ACTIONS => Err(
            too_many_elements(TRANSACT_ITEMS_INPUT, MAX_TRANSACT_ACTIONS),
        ),
        Some(Json::Array(stated)) if !stated.is_empty() => Ok(stated.clone()),
        Some(Json::Array(_)) | None | Some(Json::Null) => Err(Refused::request(
            requires_transact_items(call.named_as(), entry_kind(call)),
        )),
        Some(_) => Err(Refused::request(value_not_found(&[TRANSACT_ITEMS_MEMBER]))),
    }
}

/// What one entry of this transaction IS, as a refusal about a transaction stating none names
/// it.
fn entry_kind(call: Call) -> &'static str {
    if call == Call::TransactGetItems {
        GET_ENTRY_KIND
    } else {
        WRITE_ENTRY_KIND
    }
}

/// The table one entry addresses, as the call's own input carries it.
fn addressed_table(entry: &Json, at: usize, performed: &str) -> Result<Json, Refused> {
    match entry.get(TABLE_MEMBER) {
        Some(Json::String(named)) if !named.trim().is_empty() => {
            Ok(Json::String(named.to_string()))
        }
        Some(Json::String(_)) | None | Some(Json::Null) => {
            Err(Refused::request(requires_a_table(performed)))
        }
        Some(_) => Err(Refused::request(unsupported_element(&[
            TRANSACT_ITEMS_MEMBER,
            &at.to_string(),
            TABLE_MEMBER,
        ]))),
    }
}

/// The key one entry addresses, which every entry of either transaction states.
fn addressed_key(entry: &Json, performed: &str) -> Result<Json, Refused> {
    match entry.get(KEY_MEMBER) {
        Some(Json::Object(members)) if !members.is_empty() => Ok(Json::Object(members.clone())),
        _ => Err(Refused::request(transact_requires_a_key(performed))),
    }
}

/// The keys the entries of this request addressed, in the order it wrote them, unmarshalled —
/// the result a write transaction answers, and the keys a cancelled one reports beside its
/// reasons.
fn addressed_keys(requested: &Json) -> Vec<Json> {
    requested
        .get(TRANSACT_ITEMS_MEMBER)
        .and_then(Json::as_array)
        .map(|stated| {
            stated
                .iter()
                .map(|entry| entry.get(KEY_MEMBER).map_or(Json::Null, plain_value))
                .collect()
        })
        .unwrap_or_default()
}

/// Whether one entry asks for the item its condition was weighed against, which an entry
/// stating a condition does unless its own member says otherwise.
fn returns_the_item(entry: &Json) -> bool {
    entry
        .get(CONDITION_MEMBER)
        .and_then(|condition| condition.get(RETURN_VALUES_ON_CONDITION_CHECK_FAILURE_MEMBER))
        .and_then(Json::as_bool)
        .unwrap_or(true)
}

/// The action one entry of a write transaction performs, as its own `operation` names it.
///
/// An entry naming NO action states none of the members any action takes, so there is no
/// action to read it under — not even the table every one of them states, which is what the
/// recorded refusal for such an entry names ("TransactWriteItem requires a DynamoDB table to
/// be provided.", answered for an entry that DID name its table). It is refused as the bare
/// transactional entry it is, by the first thing every action reads.
fn performed(entry: &Json, at: usize) -> Result<Action, Refused> {
    let named = entry
        .get(OPERATION_MEMBER)
        .and_then(Json::as_str)
        .unwrap_or_default();
    // An entry naming no action at all states none of the members any action takes, so there
    // is no action to read it as: it is refused as the bare transactional entry it is, by the
    // first thing every one of them states.
    if named.is_empty() {
        return Err(Refused::request(requires_a_table(WRITE_ENTRY)));
    }    // A value no entry of a transaction performs is an ELEMENT of the request this operation
    // does not take, named by the entry that carried it — which is what tells an author WHICH
    // entry of a transaction to correct.
    Action::named(named).ok_or_else(|| {
        Refused::request(unsupported_element(&[
            TRANSACT_ITEMS_MEMBER,
            &at.to_string(),
            OPERATION_MEMBER,
        ]))
    })
}

/// One action a write transaction's entry performs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Action {
    Put,
    Update,
    Delete,
    Check,
}

impl Action {
    /// The action `named` performs, or `None` for a value no entry of a write transaction
    /// states — the names are the request's own, so they are the operation names an unbatched
    /// call of the same kind states, beside the check a transaction alone performs.
    fn named(named: &str) -> Option<Self> {
        match named {
            PUT_ITEM => Some(Self::Put),
            UPDATE_ITEM => Some(Self::Update),
            DELETE_ITEM => Some(Self::Delete),
            CONDITION_CHECK => Some(Self::Check),
            _ => None,
        }
    }

    /// The member of `TransactWriteItem` this action is carried in.
    fn input(self) -> &'static str {
        match self {
            Self::Put => PUT_ACTION_INPUT,
            Self::Update => UPDATE_ACTION_INPUT,
            Self::Delete => DELETE_ACTION_INPUT,
            Self::Check => CONDITION_CHECK_ACTION_INPUT,
        }
    }

    /// The DynamoDB action that admits this one ("Actions defined by Amazon DynamoDB"): the
    /// operation it performs on the item, and the check's own action for a check.
    fn action(self) -> &'static str {
        match self {
            Self::Put => PUT_ITEM,
            Self::Update => UPDATE_ITEM,
            Self::Delete => DELETE_ITEM,
            Self::Check => CONDITION_CHECK_ACTION,
        }
    }

    /// What a refusal about one entry CALLS that entry: the action it performs, as part of the
    /// transaction it performs it in.
    fn label(self) -> &'static str {
        match self {
            Self::Put => "TransactPutItem",
            Self::Update => "TransactUpdateItem",
            Self::Delete => "TransactDeleteItem",
            Self::Check => "TransactConditionCheck",
        }
    }
}

/// What a refusal about one entry of a READ transaction calls that entry, and what one of a
/// WRITE transaction whose own action is not known is called.
const GET_ENTRY: &str = "TransactGetItem";
const WRITE_ENTRY: &str = "TransactWriteItem";

/// What one entry of each transaction IS, as a refusal about a transaction stating none names
/// it.
const WRITE_ENTRY_KIND: &str = "transact write item";
const GET_ENTRY_KIND: &str = "transact get item";

/// The member a transactional request object states its actions in, and the members one entry
/// of it carries.
pub(super) const TRANSACT_ITEMS_MEMBER: &str = "transactItems";
pub(super) const TABLE_MEMBER: &str = "table";
const RETURN_VALUES_ON_CONDITION_CHECK_FAILURE_MEMBER: &str =
    "returnValuesOnConditionCheckFailure";

/// The `operation` an entry of a write transaction names, which are the operation names an
/// unbatched call of the same kind states and the check a transaction alone performs.
const PUT_ITEM: &str = "PutItem";
const UPDATE_ITEM: &str = "UpdateItem";
const DELETE_ITEM: &str = "DeleteItem";
const CONDITION_CHECK: &str = "ConditionCheck";

/// The members of the result a transaction answers: the keys a write addressed, the items a
/// read answered, and the reasons a cancelled transaction reports per entry.
const KEYS_MEMBER_RESULT: &str = "keys";
const CANCELLATION_REASONS_MEMBER: &str = "cancellationReasons";
const CANCELLATION_TYPE_MEMBER: &str = "type";
const CANCELLATION_MESSAGE_MEMBER: &str = "message";
const CANCELLATION_ITEM_MEMBER: &str = "item";

/// The members of the DynamoDB input a transaction is made with, and of what it answers, as
/// that service's model names them (`TransactWriteItem`, `TransactGetItem`, `ItemResponse`,
/// `TransactionCanceledException`).
const TRANSACT_ITEMS_INPUT: &str = "TransactItems";
const GET_ACTION_INPUT: &str = "Get";
const PUT_ACTION_INPUT: &str = "Put";
const UPDATE_ACTION_INPUT: &str = "Update";
const DELETE_ACTION_INPUT: &str = "Delete";
const CONDITION_CHECK_ACTION_INPUT: &str = "ConditionCheck";
const RETURN_VALUES_ON_CONDITION_CHECK_FAILURE_INPUT: &str =
    "ReturnValuesOnConditionCheckFailure";
const CANCELLATION_REASONS_OUTPUT: &str = "CancellationReasons";
const CANCELLATION_CODE_OUTPUT: &str = "Code";
const CANCELLATION_MESSAGE_OUTPUT: &str = "Message";

/// The value BOTH the code and the sentence of an entry nothing was wrong with state: "if no
/// error occurred for the associated item an error with a Null code and Null message will be
/// present", and that is how such an entry's reason names itself ([`reasons`]).
const NO_CANCELLATION_REASON: &str = "None";

/// The value `ReturnValuesOnConditionCheckFailure` takes for an action that asks for NO item:
/// "the valid values are: NONE and ALL_OLD".
const NONE_RETURNED: &str = "NONE";

/// The DynamoDB action that admits a check, which performs no read and no write of its own.
const CONDITION_CHECK_ACTION: &str = "ConditionCheckItem";

/// The action a `TransactGetItems` performs on every table it names.
const GET_ITEM: &str = "GetItem";

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: every entry of `transactItems` becomes one element of the call's own
    /// `TransactItems`, of the kind its `operation` names, in the order the request wrote them.
    /// The rows span the four actions a write transaction performs.
    #[test]
    fn each_entry_becomes_the_action_its_operation_names() {
        let key = |id: &str| json!({"id": {"S": id}});
        let requested = json!({
            "operation": "TransactWriteItems",
            "transactItems": [
                {
                    "table": "items",
                    "operation": "PutItem",
                    "key": key("A-1"),
                    "attributeValues": {"n": {"N": 2}},
                },
                {
                    "table": "others",
                    "operation": "UpdateItem",
                    "key": key("A-2"),
                    "update": {"expression": "SET #n = :n", "expressionNames": {"#n": "n"},
                               "expressionValues": {":n": {"N": 3}}},
                },
                {"table": "items", "operation": "DeleteItem", "key": key("A-3")},
                {
                    "table": "items",
                    "operation": "ConditionCheck",
                    "key": key("A-4"),
                    "condition": {"expression": "attribute_exists(id)"},
                },
            ],
        });
        let built = write_request(&requested).expect("the transaction must build");
        let expected = json!({"TransactItems": [
            {"Put": {"TableName": "items", "Item": {"id": {"S": "A-1"}, "n": {"N": 2}}}},
            {"Update": {
                "TableName": "others",
                "Key": {"id": {"S": "A-2"}},
                "UpdateExpression": "SET #n = :n",
                "ExpressionAttributeNames": {"#n": "n"},
                "ExpressionAttributeValues": {":n": {"N": 3}},
            }},
            {"Delete": {"TableName": "items", "Key": {"id": {"S": "A-3"}}}},
            {"ConditionCheck": {
                "TableName": "items",
                "Key": {"id": {"S": "A-4"}},
                "ConditionExpression": "attribute_exists(id)",
                "ReturnValuesOnConditionCheckFailure": "ALL_OLD",
            }},
        ]});
        assert_eq!(
            built, expected,
            "case \"one entry per action\": expected {expected}, got {built}"
        );
        // And what a transaction that was applied answers is the keys its entries addressed,
        // in that same order.
        let result = write_result(&requested);
        assert_eq!(
            result,
            json!({
                "keys": [{"id": "A-1"}, {"id": "A-2"}, {"id": "A-3"}, {"id": "A-4"}],
                "cancellationReasons": Json::Null,
            }),
            "case \"the keys a write answers\": got {result}"
        );
    }

    /// RULE: a read transaction carries one `Get` per entry and answers one slot per entry in
    /// the request's own order — the EMPTY item where the table held none for that entry's key,
    /// so a hole keeps its position and every slot is still an item.
    #[test]
    fn a_read_transaction_answers_one_slot_per_entry_in_request_order() {
        let requested = json!({
            "operation": "TransactGetItems",
            "transactItems": [
                {"table": "items", "key": {"id": {"S": "A-1"}}},
                {"table": "others", "key": {"id": {"S": "B-1"}}},
                {"table": "items", "key": {"id": {"S": "A-2"}},
                 "projection": {"expression": "id"}},
            ],
        });
        let built = get_request(&requested).expect("the read transaction must build");
        assert_eq!(
            built,
            json!({"TransactItems": [
                {"Get": {"TableName": "items", "Key": {"id": {"S": "A-1"}}}},
                {"Get": {"TableName": "others", "Key": {"id": {"S": "B-1"}}}},
                {"Get": {
                    "TableName": "items",
                    "Key": {"id": {"S": "A-2"}},
                    "ProjectionExpression": "id",
                }},
            ]}),
            "case \"one Get per entry\": got {built}"
        );
        let read = get_result(&json!({"Responses": [
            {"Item": {"id": {"S": "A-1"}, "n": {"N": "2"}}},
            {},
            {"Item": {"id": {"S": "A-2"}}},
        ]}));
        assert_eq!(
            read,
            json!({
                "items": [{"id": "A-1", "n": 2}, {}, {"id": "A-2"}],
                "cancellationReasons": Json::Null,
            }),
            "case \"a missing middle item\": got {read}"
        );
    }

    /// RULE: an entry missing what its action takes is refused BEFORE the call, naming the
    /// field of the request object to correct; a cancelled transaction's reasons are carried
    /// on with the item each was weighed against.
    #[test]
    fn an_entry_missing_what_it_takes_is_refused_by_that_field() {
        let rows: &[(&str, Json, &str)] = &[
            (
                "an entry naming no table",
                json!({"transactItems": [{"operation": "PutItem", "key": {"id": {"S": "A"}}}]}),
                "TransactPutItem requires a DynamoDB table to be provided.",
            ),
            (
                "an entry naming no operation",
                json!({"transactItems": [{"table": "items", "key": {"id": {"S": "A"}}}]}),
                "TransactWriteItem requires a DynamoDB table to be provided.",
            ),
            (
                "an entry naming an operation no transaction performs",
                json!({"transactItems": [
                    {"table": "items", "operation": "updateItem", "key": {"id": {"S": "A"}}},
                ]}),
                "Unsupported element '$[transactItems][0][operation]'.",
            ),
            (
                "a delete addressing no key",
                json!({"transactItems": [{"table": "items", "operation": "DeleteItem"}]}),
                "TransactDeleteItem requires a key to be provided",
            ),
            (
                "an update stating no expression",
                json!({"transactItems": [
                    {"table": "items", "operation": "UpdateItem", "key": {"id": {"S": "A"}}},
                ]}),
                "TransactUpdateItem requires an update expression to be provided.",
            ),
            (
                "a check stating no condition",
                json!({"transactItems": [
                    {"table": "items", "operation": "ConditionCheck", "key": {"id": {"S": "A"}}},
                ]}),
                "TransactConditionCheck requires a condition to be provided.",
            ),
            (
                "a transaction stating no entry at all",
                json!({"transactItems": []}),
                "TransactWriteItems requires at least one transact write item to be provided.",
            ),
        ];
        for (case, requested, expected) in rows {
            let refused = write_request(requested);
            let refusal = refused
                .as_ref()
                .err()
                .unwrap_or_else(|| panic!("case {case:?}: expected a refusal, got {refused:?}"));
            assert_eq!(
                refusal.message, *expected,
                "case {case:?}: expected {expected:?}, got {:?}",
                refusal.message
            );
        }
        // A cancellation carries one reason per entry, with the row the condition was weighed
        // against where the action asked for it — and no keys at all, because a cancelled
        // transaction wrote nothing.
        let document = json!({
            "__type": "TransactionCanceledException",
            "CancellationReasons": [
                {"Code": "None"},
                {
                    "Code": "ConditionalCheckFailed",
                    "Message": "The conditional request failed",
                    "Item": {"id": {"S": "A-2"}, "n": {"N": "4"}},
                },
            ],
        });
        let carried = cancelled(Call::TransactWriteItems, &document)
            .expect("a cancellation carries its reasons");
        assert_eq!(
            carried,
            json!({
                "keys": Json::Null,
                "cancellationReasons": [
                    {"type": "None", "message": "None", "item": Json::Null},
                    {
                        "type": "ConditionalCheckFailed",
                        "message": "The conditional request failed",
                        "item": {"id": "A-2", "n": 4},
                    },
                ],
            }),
            "case \"a cancelled transaction\": got {carried}"
        );
        // And a refusal that is no cancellation carries nothing of its own.
        assert!(
            cancelled(Call::TransactWriteItems, &json!({"message": "no"})).is_none(),
            "case \"a refusal that named no reason\": expected nothing carried"
        );
    }
}
