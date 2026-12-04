// SPDX-License-Identifier: CC0-1.0

//! The request objects of the DynamoDB helpers that address MANY items at once: the two write
//! BATCHES and the read batch over the tables a payload names, and the two TRANSACTIONS over
//! the entries it states.
//!
//! One rule covers all five, and it is the rule the single-item helpers beside them follow
//! ([`super`]): the payload carries PLAIN values — the key of an item, the item itself — and
//! the request object carries DynamoDB's own attribute values, so each is marshalled through
//! the service's one reading of that conversion ([`super::attribute_of`]), while every other
//! member travels under the name the request object of that call already carries it under
//! (`crate::service::graphql_api::dynamodb` reads them). A projection is stated as a LIST and
//! travels as an expression, exactly as it does for a single-item read.
//!
//! What such a payload does NOT do is decide whether the call it builds is one DynamoDB
//! accepts: how many items one batch or one transaction may carry, whether each entry names a
//! table and whether a key matches the table's key schema are all facts of the CALL, answered
//! by the data source and the service it calls ([`super::super`]) — so an entry is carried as
//! the payload stated it and the answer is whatever that service makes of it.

use super::*;

/// `batchGet` — the `BatchGetItem` request reading, per table the payload names, the keys that
/// table states, read consistently where it asks for that and projected onto the attributes it
/// names.
pub(super) fn batch_get(payload: &Json) -> Result<Json, String> {
    let mut request = request_of(BATCH_GET_ITEM);
    let mut tables = JsonMap::new();
    for (name, held) in stated_tables(payload)? {
        // Each table of a read batch carries its OWN projection, so each is parameterised in
        // its own map and the placeholders of one table's expression are its own
        // ([`super::expressions::Minting`]).
        let mut minting = Minting::default();
        let mut per_table = JsonMap::new();
        if let Some(keys) = stated(&held, KEYS_MEMBER) {
            per_table.insert(KEYS_MEMBER.to_string(), marshalled_keys(keys, &name)?);
        }
        carry_flag(&mut per_table, &held, CONSISTENT_READ_MEMBER)?;
        carry_expression(
            &mut per_table,
            &held,
            PROJECTION_MEMBER,
            expressions::minted_projection,
            &mut minting,
        )?;
        tables.insert(name, Json::Object(per_table));
    }
    request.insert(TABLES_MEMBER.to_string(), Json::Object(tables));
    Ok(Json::Object(request))
}

/// `batchPut` and `batchDelete` — the write batch carrying, per table the payload names, the
/// items it writes there or the keys it removes there.
///
/// One reading for both, because one entry of such a table's list is one map either way: the
/// item a put writes, or the key a delete addresses.
pub(super) fn batch_written(helper: &str, payload: &Json) -> Result<Json, String> {
    let operation = match helper {
        BATCH_DELETE_HELPER => BATCH_DELETE_ITEM,
        _ => BATCH_PUT_ITEM,
    };
    let mut request = request_of(operation);
    let mut tables = JsonMap::new();
    for (name, held) in stated_tables(payload)? {
        tables.insert(name.clone(), marshalled_keys(&held, &name)?);
    }
    request.insert(TABLES_MEMBER.to_string(), Json::Object(tables));
    Ok(Json::Object(request))
}

/// `transactGet` — the `TransactGetItems` request reading one item per entry the payload
/// states, each from the table that entry names and through the projection it states.
pub(super) fn transact_get(payload: &Json) -> Result<Json, String> {
    let mut request = request_of(TRANSACT_GET_ITEMS);
    let mut built = Vec::new();
    for entry in stated_entries(payload)? {
        let mut minting = Minting::default();
        let mut action = JsonMap::new();
        carry_text(&mut action, &entry, TABLE_MEMBER)?;
        carry_key(&mut action, &entry)?;
        carry_expression(
            &mut action,
            &entry,
            PROJECTION_MEMBER,
            expressions::minted_projection,
            &mut minting,
        )?;
        built.push(Json::Object(action));
    }
    request.insert(TRANSACT_ITEMS_MEMBER.to_string(), Json::Array(built));
    Ok(Json::Object(request))
}

/// `transactWrite` — the `TransactWriteItems` request performing one action per entry the
/// payload states, of the kind that entry's own `operation` names and on the table it names.
///
/// Every action takes the key it addresses; a put carries the item it writes beside it, an
/// update the changes it makes, and any of them the condition it is held to.
pub(super) fn transact_write(payload: &Json) -> Result<Json, String> {
    let mut request = request_of(TRANSACT_WRITE_ITEMS);
    let mut built = Vec::new();
    for entry in stated_entries(payload)? {
        // An action and the condition it is held to share one map of each kind in the call the
        // entry becomes, so the two are minted together.
        let mut minting = Minting::default();
        let mut action = JsonMap::new();
        carry_text(&mut action, &entry, OPERATION_MEMBER)?;
        carry_text(&mut action, &entry, TABLE_MEMBER)?;
        carry_key(&mut action, &entry)?;
        if let Some(stated_item) = stated(&entry, ITEM_MEMBER) {
            let Json::Object(item) = stated_item else {
                return Err(format!("{A_MEMBER_IS_A_MAP} {ITEM_MEMBER}."));
            };
            action.insert(ATTRIBUTE_VALUES_MEMBER.to_string(), marshalled(item)?);
        }
        if let Some(stated_update) = stated(&entry, UPDATE_MEMBER) {
            action.insert(
                UPDATE_MEMBER.to_string(),
                expressions::minted_update(stated_update, UPDATE_MEMBER, &mut minting)?,
            );
        }
        carry_expression(
            &mut action,
            &entry,
            CONDITION_MEMBER,
            expressions::minted_predicate,
            &mut minting,
        )?;
        built.push(Json::Object(action));
    }
    request.insert(TRANSACT_ITEMS_MEMBER.to_string(), Json::Array(built));
    Ok(Json::Object(request))
}

/// The tables a BATCH payload names and what it states for each, in the order it wrote them.
///
/// "`tables`: the tables to … in" is where every batch call states what it addresses, so a
/// payload naming none is refused by that member: there is no table for the call to be made
/// against.
fn stated_tables(payload: &Json) -> Result<Vec<(String, Json)>, String> {
    match stated(payload, TABLES_MEMBER) {
        Some(Json::Object(tables)) if !tables.is_empty() => Ok(tables
            .iter()
            .map(|(name, held)| (name.clone(), held.clone()))
            .collect()),
        _ => Err(format!("{A_BATCH_STATES} {TABLES_MEMBER}.")),
    }
}

/// The entries a TRANSACTIONAL payload states, in the order it wrote them.
///
/// A transaction carries out the actions its entries state, so a payload stating none states no
/// transaction and is refused by the member they belong in.
fn stated_entries(payload: &Json) -> Result<Vec<Json>, String> {
    match stated(payload, ITEMS_MEMBER) {
        Some(Json::Array(entries)) if !entries.is_empty() => Ok(entries.clone()),
        _ => Err(format!("{A_TRANSACTION_STATES} {ITEMS_MEMBER}.")),
    }
}

/// The key one entry of a transaction addresses, where it states one: the attributes it names,
/// marshalled as DynamoDB holds them.
///
/// An entry stating NO key is carried as the entry it is, because what every action of a
/// transaction has to state is the call's own rule and the refusal for it is that service's
/// ([`super::super::transact`]).
fn carry_key(action: &mut JsonMap<String, Json>, entry: &Json) -> Result<(), String> {
    let Some(stated_key) = stated(entry, KEY_MEMBER) else {
        return Ok(());
    };
    let Json::Object(key) = stated_key else {
        return Err(format!("{A_MEMBER_IS_A_MAP} {KEY_MEMBER}."));
    };
    action.insert(KEY_MEMBER.to_string(), marshalled(key)?);
    Ok(())
}

/// A LIST of maps — the keys one table of a read batch states, the items one table of a write
/// batch writes, the keys one table of a delete batch removes — with every value of every one of
/// them marshalled.
fn marshalled_keys(stated: &Json, table: &str) -> Result<Json, String> {
    let Json::Array(entries) = stated else {
        return Err(format!("{A_BATCH_TABLE_IS_A_LIST} {TABLES_MEMBER}.{table}."));
    };
    let mut written = Vec::with_capacity(entries.len());
    for entry in entries {
        let Json::Object(values) = entry else {
            return Err(format!("{A_BATCH_ENTRY_IS_A_MAP} {TABLES_MEMBER}.{table}."));
        };
        written.push(marshalled(values)?);
    }
    Ok(Json::Array(written))
}

/// The members a batch and a transaction state what they address in: the tables of a batch —
/// the parent module's own name for it, so the module that BUILDS such a request and the one
/// that reads it cannot disagree — and the entries of a transaction, which the payload of a
/// helper states as the `items` it transacts.
const ITEMS_MEMBER: &str = "items";

/// The sentences a payload no batch and no transaction can be built from is refused with,
/// written as every other refusal of this data source is: each names the rule the payload broke
/// and ends in the member a client has to correct.
const A_BATCH_STATES: &str =
    "This DynamoDB helper addresses the items of one or more tables, and no table is named in";
const A_TRANSACTION_STATES: &str =
    "This DynamoDB helper transacts one or more entries, and no entry is stated in";
const A_BATCH_TABLE_IS_A_LIST: &str =
    "What one table of a batch carries is a list, which is not what is carried at";
const A_BATCH_ENTRY_IS_A_MAP: &str =
    "One entry of a batch is a map of attributes, which is not what is carried at";

#[cfg(test)]
mod tests {
    use ::serde_json::json;

    use super::*;

    /// RULE: a batch and a transaction build the request object of their own call, with every
    /// plain value the payload carried marshalled as the attribute value DynamoDB holds it as
    /// and every entry carried in the order the payload stated it.
    #[test]
    fn each_batch_and_transaction_builds_the_request_object_of_its_call() {
        // The rows differ along the helper, along how many tables and entries the payload
        // states, along the TYPES its values carry and along which optional members it states.
        let rows: &[(&str, &str, Json, Json)] = &[
            (
                "a read batch over two tables, one projected",
                "batchGet",
                json!({
                    "tables": {
                        "notes": {"keys": [{"id": "N-1"}, {"id": "N-2"}], "consistentRead": true},
                        "boards": {"keys": [{"id": 7}], "projection": ["id", "title"]},
                    },
                }),
                json!({
                    "operation": "BatchGetItem",
                    "tables": {
                        "boards": {
                            "keys": [{"id": {"N": 7}}],
                            "projection": {
                                "expression": "#n0, #n1",
                                "expressionNames": {"#n0": "id", "#n1": "title"},
                            },
                        },
                        "notes": {
                            "keys": [{"id": {"S": "N-1"}}, {"id": {"S": "N-2"}}],
                            "consistentRead": true,
                        },
                    },
                }),
            ),
            (
                "a write batch of two items",
                "batchPut",
                json!({
                    "tables": {
                        "notes": [
                            {"id": "N-1", "votes": 2, "tags": ["red"]},
                            {"id": "N-2", "pinned": false},
                        ],
                    },
                }),
                json!({
                    "operation": "BatchPutItem",
                    "tables": {
                        "notes": [
                            {
                                "id": {"S": "N-1"},
                                "votes": {"N": 2},
                                "tags": {"L": [{"S": "red"}]},
                            },
                            {"id": {"S": "N-2"}, "pinned": {"BOOL": false}},
                        ],
                    },
                }),
            ),
            (
                "a delete batch of one key",
                "batchDelete",
                json!({"tables": {"notes": [{"id": "N-1"}]}}),
                json!({
                    "operation": "BatchDeleteItem",
                    "tables": {"notes": [{"id": {"S": "N-1"}}]},
                }),
            ),
            (
                "a read transaction over two tables, in the order it was stated",
                "transactGet",
                json!({
                    "items": [
                        {"table": "notes", "key": {"id": "N-2"}},
                        {"table": "boards", "key": {"id": "B-1"}, "projection": ["title"]},
                    ],
                }),
                json!({
                    "operation": "TransactGetItems",
                    "transactItems": [
                        {"table": "notes", "key": {"id": {"S": "N-2"}}},
                        {
                            "table": "boards",
                            "key": {"id": {"S": "B-1"}},
                            "projection": {
                                "expression": "#n0",
                                "expressionNames": {"#n0": "title"},
                            },
                        },
                    ],
                }),
            ),
            (
                "a write transaction of one action per kind",
                "transactWrite",
                json!({
                    "items": [
                        {
                            "table": "notes",
                            "operation": "PutItem",
                            "key": {"id": "N-1"},
                            "item": {"board": "ideas"},
                        },
                        {
                            "table": "notes",
                            "operation": "UpdateItem",
                            "key": {"id": "N-2"},
                            "update": {"board": "todo"},
                            "condition": {"owner": {"eq": "ann"}},
                        },
                        {"table": "notes", "operation": "DeleteItem", "key": {"id": "N-3"}},
                        {
                            "table": "boards",
                            "operation": "ConditionCheck",
                            "key": {"id": "B-1"},
                            "condition": {"id": {"attributeExists": true}},
                        },
                    ],
                }),
                json!({
                    "operation": "TransactWriteItems",
                    "transactItems": [
                        {
                            "operation": "PutItem",
                            "table": "notes",
                            "key": {"id": {"S": "N-1"}},
                            "attributeValues": {"board": {"S": "ideas"}},
                        },
                        {
                            "operation": "UpdateItem",
                            "table": "notes",
                            "key": {"id": {"S": "N-2"}},
                            "update": {
                                "expression": "SET #n0 = :v0",
                                "expressionNames": {"#n0": "board"},
                                "expressionValues": {":v0": {"S": "todo"}},
                            },
                            // The condition's placeholders carry on from the update's, because
                            // the call carries ONE map of each for the whole action.
                            "condition": {
                                "expression": "#n1 = :v1",
                                "expressionNames": {"#n1": "owner"},
                                "expressionValues": {":v1": {"S": "ann"}},
                            },
                        },
                        {
                            "operation": "DeleteItem",
                            "table": "notes",
                            "key": {"id": {"S": "N-3"}},
                        },
                        {
                            "operation": "ConditionCheck",
                            "table": "boards",
                            "key": {"id": {"S": "B-1"}},
                            "condition": {
                                "expression": "attribute_exists(#n0)",
                                "expressionNames": {"#n0": "id"},
                            },
                        },
                    ],
                }),
            ),
        ];
        for (case, helper, payload, expected) in rows {
            let actual = call(helper, ::std::slice::from_ref(payload));
            assert_eq!(
                actual.as_ref(),
                Ok(&Some(expected.clone())),
                "case {case:?}: expected {expected}, got {actual:?}"
            );
        }
    }

    /// RULE: a payload no such request can be built from is refused by the member to correct —
    /// and an entry that states no table, or one more than the call accepts, is NOT such a
    /// payload: those are facts of the call, which the data source and DynamoDB answer.
    #[test]
    fn a_batch_or_transaction_no_request_can_be_built_from_is_refused() {
        let refused: &[(&str, &str, Json)] = &[
            ("a batch naming no table", "batchGet", json!({})),
            (
                "a batch whose tables are empty",
                "batchPut",
                json!({"tables": {}}),
            ),
            (
                "a batch whose table carries one map rather than a list",
                "batchPut",
                json!({"tables": {"notes": {"id": "N-1"}}}),
            ),
            (
                "a batch whose entry is not a map",
                "batchDelete",
                json!({"tables": {"notes": ["N-1"]}}),
            ),
            (
                "a batch whose keys are not a list",
                "batchGet",
                json!({"tables": {"notes": {"keys": {"id": "N-1"}}}}),
            ),
            ("a transaction stating no entry", "transactGet", json!({})),
            (
                "a transaction whose entries are empty",
                "transactWrite",
                json!({"items": []}),
            ),
            (
                "a transactional entry whose key is not a map",
                "transactGet",
                json!({"items": [{"table": "notes", "key": "N-1"}]}),
            ),
        ];
        for (case, helper, payload) in refused {
            let actual = call(helper, ::std::slice::from_ref(payload));
            assert!(
                actual.is_err(),
                "case {case:?}: expected the payload to be refused, got {actual:?}"
            );
        }
        // An entry naming no table, and a batch past what one call carries, are carried as the
        // payload stated them: the call says what it accepts.
        let carried: &[(&str, &str, Json)] = &[
            (
                "a transactional entry naming no table",
                "transactGet",
                json!({"items": [{"key": {"id": "N-1"}}]}),
            ),
            (
                "a write transaction whose entry names no action",
                "transactWrite",
                json!({"items": [{"table": "notes", "key": {"id": "N-1"}}]}),
            ),
        ];
        for (case, helper, payload) in carried {
            let actual = call(helper, ::std::slice::from_ref(payload));
            assert!(
                matches!(actual, Ok(Some(_))),
                "case {case:?}: expected the entry to be carried to the call, got {actual:?}"
            );
        }
    }
}
