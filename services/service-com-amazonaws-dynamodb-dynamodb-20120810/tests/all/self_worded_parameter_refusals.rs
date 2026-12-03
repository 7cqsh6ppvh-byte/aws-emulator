// SPDX-License-Identifier: CC0-1.0

//! WHICH WORDS a `ValidationException` of this service carries, over the three rules this
//! suite is about. Every row is a request driven end to end through the real router, and
//! every assertion names its case and the message the emulator actually answered.
//!
//! Not to be confused with `self_worded_member_refusals.rs` beside it: that suite is about the
//! members whose VALUE this service resolves itself (an ARN it parses, a tag the account will
//! carry), keyed by the member path alone. The parameters here are keyed by the OPERATION as
//! well, because the same member is worded by its own check on one operation and by the
//! validating walk on another.
//!
//! RULE 1 — a PARAMETER this service's own request code checks is refused in that check's own
//! SENTENCE, stated alone: the table CREATE's table class is refused by naming the classes it
//! accepts and nothing of the value it refused, whatever was wrong with that value, while the
//! same member on the table UPDATE keeps the validating walk's enum clause inside the
//! `<N> validation error(s) detected: ` envelope that counts that walk's findings. The rows
//! span the FORM of the rejected value — a value of the right family, a declared value in the
//! wrong case, a value belonging to another enum, an empty string, a long value and a value
//! carrying punctuation — and the controls are the two classes the model declares, which are
//! accepted and reported back.
//!
//! RULE 2 — which envelope a refusal of the CAPACITY-REPORT member carries follows the
//! OPERATION that was served: the single-item UPDATE and the vector SEARCH state the clause
//! alone, while the single-item PUT and DELETE, the keyed read, the table walk, the batched
//! write and the transactional write state the same clause inside that envelope. The rows
//! span the operation and the form of the rejected value, and the control is the same member
//! carrying a declared value, which is served.
//!
//! RULE 3 — a clause about a VALUE one ENTRY of a batched write carried is stated ALONE,
//! because the value is a member of that entry rather than of the request the validator was
//! handed — the same split the batched write's nesting ceiling and every transactional
//! element's refusal already follow — while the single-item write states the clause for the
//! same value inside the envelope. The rows span the documented value rule the value broke
//! (each end of the numeric magnitude range, the precision ceiling, a text that is no number,
//! the one value a `NULL` takes, an empty set and a set listing one member twice) and the
//! surface the value arrived through (an item of a single-item put, an item of a batched put,
//! a key of a batched delete, an item of a transactional put). The controls are the same
//! surfaces carrying values every one of those rules admits, which are stored.

use serde_json::{json, Value};

use crate::emulator::{call, describe_when_active, emulator, error_code, message, ok};

/// The envelope that counts the validating walk's findings, which the clauses of ONE violated
/// member are stated inside.
const ENVELOPE: &str = "1 validation error detected: ";

/// The classes `TableClass` names, in the order the model declares them
/// (`smithy_query(query="shape", shape="com.amazonaws.dynamodb#TableClass")` gives
/// `STANDARD STANDARD_INFREQUENT_ACCESS`).
const TABLE_CLASSES: [&str; 2] = ["STANDARD", "STANDARD_INFREQUENT_ACCESS"];

/// The values `ReturnConsumedCapacity` names, in the order the model declares them
/// (`smithy_query(query="shape", shape="com.amazonaws.dynamodb#ReturnConsumedCapacity")` gives
/// `INDEXES TOTAL NONE`).
const CAPACITY_REPORTS: [&str; 3] = ["INDEXES", "TOTAL", "NONE"];

/// How many significant digits a `Number` may carry: "Number: ... can have up to 38 digits of
/// precision" ("Service, Account, and Table Quotas" in the Amazon DynamoDB Developer Guide).
const MAX_SIGNIFICANT_DIGITS: usize = 38;

/// Create `name` with a string partition key and a NUMBER sort key, and wait out the
/// `CREATING` -> `ACTIVE` transition the clock owes it by POLLING the description.
async fn seeded(router: &smithy_server_runtime::MultiServiceRouter, name: &str) {
    ok(
        router,
        "CreateTable",
        json!({
            "TableName": name,
            "KeySchema": [
                {"AttributeName": "pk", "KeyType": "HASH"},
                {"AttributeName": "sk", "KeyType": "RANGE"},
            ],
            "AttributeDefinitions": [
                {"AttributeName": "pk", "AttributeType": "S"},
                {"AttributeName": "sk", "AttributeType": "N"},
            ],
            "BillingMode": "PAY_PER_REQUEST",
        }),
    )
    .await;
    describe_when_active(router, "the table the rows address", name).await;
}

/// The whole message `operation` answered `body` with, asserted to be a 400
/// `ValidationException` first so a row that is served at all names what it answered.
async fn refusal(
    router: &smithy_server_runtime::MultiServiceRouter,
    case: &str,
    operation: &str,
    body: Value,
) -> String {
    let (status, answered) = call(router, operation, body).await;
    assert_eq!(
        (status, error_code(&answered).as_str()),
        (400, "ValidationException"),
        "case {case:?} ({operation}): expected a 400 ValidationException, got {status} with \
         {answered}"
    );
    message(&answered)
}

// ===========================================================================
// RULE 1. The table class is refused in its own check's sentence
// ===========================================================================

/// The sentence that check states, naming the classes it accepts.
fn invalid_table_class() -> String {
    format!(
        "Invalid table-class parameter provided. Please try again with a valid table-class \
         value: [{}].",
        TABLE_CLASSES.join(", ")
    )
}

/// The clause the validating walk states about a member outside its declared set.
fn enum_clause(value: &str, path: &str, set: &[&str]) -> String {
    format!(
        "Value '{value}' at '{path}' failed to satisfy constraint: Member must satisfy enum \
         value set: [{}]",
        set.join(", ")
    )
}

/// A `CreateTable` body naming `name`, with `extra` merged over it.
fn create_body(name: &str, extra: Value) -> Value {
    let mut body = json!({
        "TableName": name,
        "KeySchema": [{"AttributeName": "pk", "KeyType": "HASH"}],
        "AttributeDefinitions": [{"AttributeName": "pk", "AttributeType": "S"}],
        "BillingMode": "PAY_PER_REQUEST",
    });
    for (member, value) in extra.as_object().expect("the extra members are an object") {
        body[member] = value.clone();
    }
    body
}

/// The table-class values outside the set, spanning the forms a rejected value takes.
fn rejected_table_classes() -> Vec<(&'static str, String)> {
    vec![
        (
            "a value of the right family the service does not know",
            "FREQUENT_ACCESS".to_string(),
        ),
        (
            "the abbreviation a console user writes",
            "STANDARD_IA".to_string(),
        ),
        (
            "a declared class in the wrong case",
            "standard".to_string(),
        ),
        (
            "a value belonging to another enum",
            "PAY_PER_REQUEST".to_string(),
        ),
        ("an empty value", String::new()),
        ("a long value", "S".repeat(64)),
        (
            "a value carrying punctuation",
            "STANDARD-INFREQUENT ACCESS!".to_string(),
        ),
    ]
}

#[tokio::test]
async fn a_table_class_outside_its_set_is_refused_by_the_checks_own_sentence() {
    let router = emulator();

    for (case, value) in rejected_table_classes() {
        let stated = refusal(
            &router,
            case,
            "CreateTable",
            create_body("ClassOnCreate", json!({"TableClass": value})),
        )
        .await;
        let expected = invalid_table_class();
        assert_eq!(
            stated, expected,
            "case {case:?}: expected {expected:?}, got {stated:?}"
        );
        // The sentence is the check's own: it states neither the rejected value, nor the
        // member path the validating walk would have named, nor that walk's envelope.
        for absent in [ENVELOPE, "tableClass", "failed to satisfy constraint"] {
            assert!(
                !stated.contains(absent),
                "case {case:?}: the sentence must not state {absent:?}, got {stated:?}"
            );
        }
    }
}

#[tokio::test]
async fn the_table_update_keeps_the_walks_clause_for_the_same_member() {
    let router = emulator();
    seeded(&router, "ClassOnUpdate").await;

    // The SAME member, the same trait and the same rejected values, on the operation that is
    // observed to state the validating walk's own clause for it: inside the envelope, with the
    // value echoed, the member named by the path that walk builds and the whole admissible set.
    for (case, value) in rejected_table_classes() {
        let stated = refusal(
            &router,
            case,
            "UpdateTable",
            json!({"TableName": "ClassOnUpdate", "TableClass": value}),
        )
        .await;
        let expected = format!(
            "{ENVELOPE}{}",
            enum_clause(&value, "tableClass", &TABLE_CLASSES)
        );
        assert_eq!(
            stated, expected,
            "case {case:?}: expected {expected:?}, got {stated:?}"
        );
    }
}

#[tokio::test]
async fn every_declared_table_class_is_still_served_on_both_operations() {
    let router = emulator();

    // The control the rows above are a boundary of: each class the model declares is accepted
    // by the create and reported back, and the update moves a table to it.
    for class in TABLE_CLASSES {
        let name = format!("Class{class}");
        let created = ok(
            &router,
            "CreateTable",
            create_body(&name, json!({"TableClass": class})),
        )
        .await;
        assert_eq!(
            created["TableDescription"]["TableClassSummary"]["TableClass"],
            json!(class),
            "case {class:?}: a declared class is accepted and reported, got {created}"
        );
        describe_when_active(&router, class, &name).await;
        let moved = ok(
            &router,
            "UpdateTable",
            json!({"TableName": name, "TableClass": class}),
        )
        .await;
        assert_eq!(
            moved["TableDescription"]["TableClassSummary"]["TableClass"],
            json!(class),
            "case {class:?}: the update states the same class, got {moved}"
        );
    }
}

// ===========================================================================
// RULE 2. Which envelope the capacity-report member's clause carries
// ===========================================================================

/// The table the capacity rows address.
const CAPACITY_TABLE: &str = "CapacityReport";

/// One operation carrying `ReturnConsumedCapacity`: the request built around the value, and
/// whether that operation states the clause inside the counting envelope.
struct CapacityCarrier {
    case: &'static str,
    operation: &'static str,
    request: fn(&str) -> Value,
    enveloped: bool,
}

/// The surfaces that carry the member, both sides of the split.
fn capacity_carriers() -> Vec<CapacityCarrier> {
    vec![
        CapacityCarrier {
            case: "a single-item update",
            operation: "UpdateItem",
            request: |value| {
                json!({
                    "TableName": CAPACITY_TABLE,
                    "Key": {"pk": {"S": "one"}, "sk": {"N": "1"}},
                    "UpdateExpression": "SET v = :v",
                    "ExpressionAttributeValues": {":v": {"S": "x"}},
                    "ReturnConsumedCapacity": value,
                })
            },
            enveloped: false,
        },
        CapacityCarrier {
            case: "the vector search",
            operation: "SearchVectors",
            request: |value| {
                json!({
                    "TableName": CAPACITY_TABLE,
                    "IndexName": "by-vector",
                    "SearchVector": [{"N": "0.5"}],
                    "TopK": 1,
                    "ReturnConsumedCapacity": value,
                })
            },
            enveloped: false,
        },
        CapacityCarrier {
            case: "a single-item put",
            operation: "PutItem",
            request: |value| {
                json!({
                    "TableName": CAPACITY_TABLE,
                    "Item": {"pk": {"S": "one"}, "sk": {"N": "1"}},
                    "ReturnConsumedCapacity": value,
                })
            },
            enveloped: true,
        },
        CapacityCarrier {
            case: "a single-item delete",
            operation: "DeleteItem",
            request: |value| {
                json!({
                    "TableName": CAPACITY_TABLE,
                    "Key": {"pk": {"S": "one"}, "sk": {"N": "1"}},
                    "ReturnConsumedCapacity": value,
                })
            },
            enveloped: true,
        },
        CapacityCarrier {
            case: "a keyed read",
            operation: "GetItem",
            request: |value| {
                json!({
                    "TableName": CAPACITY_TABLE,
                    "Key": {"pk": {"S": "one"}, "sk": {"N": "1"}},
                    "ReturnConsumedCapacity": value,
                })
            },
            enveloped: true,
        },
        CapacityCarrier {
            case: "a table walk",
            operation: "Scan",
            request: |value| {
                json!({"TableName": CAPACITY_TABLE, "ReturnConsumedCapacity": value})
            },
            enveloped: true,
        },
        CapacityCarrier {
            case: "a batched write",
            operation: "BatchWriteItem",
            request: |value| {
                json!({
                    "RequestItems": {
                        CAPACITY_TABLE: [
                            {"PutRequest": {"Item": {"pk": {"S": "one"}, "sk": {"N": "1"}}}}
                        ],
                    },
                    "ReturnConsumedCapacity": value,
                })
            },
            enveloped: true,
        },
        CapacityCarrier {
            case: "a transactional write",
            operation: "TransactWriteItems",
            request: |value| {
                json!({
                    "TransactItems": [
                        {"Put": {"TableName": CAPACITY_TABLE,
                                 "Item": {"pk": {"S": "one"}, "sk": {"N": "1"}}}}
                    ],
                    "ReturnConsumedCapacity": value,
                })
            },
            enveloped: true,
        },
    ]
}

/// The values outside the set, spanning the forms a rejected value takes.
fn rejected_capacity_reports() -> [(&'static str, &'static str); 4] {
    [
        ("a value the service does not know", "BOGUS"),
        ("a declared value in the wrong case", "total"),
        ("a value belonging to another enum", "ALL_OLD"),
        ("a value carrying a space", "NOT A REPORT"),
    ]
}

#[tokio::test]
async fn the_capacity_report_members_envelope_follows_the_served_operation() {
    let router = emulator();
    seeded(&router, CAPACITY_TABLE).await;

    for carrier in capacity_carriers() {
        for (form, value) in rejected_capacity_reports() {
            let case = format!("{} with {form}", carrier.case);
            let stated = refusal(
                &router,
                &case,
                carrier.operation,
                (carrier.request)(value),
            )
            .await;
            let clause = enum_clause(value, "returnConsumedCapacity", &CAPACITY_REPORTS);
            let expected = if carrier.enveloped {
                format!("{ENVELOPE}{clause}")
            } else {
                clause
            };
            assert_eq!(
                stated, expected,
                "case {case:?}: expected {expected:?}, got {stated:?}"
            );
        }
    }
}

#[tokio::test]
async fn a_declared_capacity_report_is_no_constraint_violation_on_any_surface() {
    let router = emulator();
    seeded(&router, CAPACITY_TABLE).await;

    // The control: the same member carrying a value the model declares is SERVED on every
    // surface that addresses the seeded table, so the rows above are the SET and not the member
    // being read. The vector search is the one exception and is asserted separately below: the
    // table carries no vector index for it to search.
    for carrier in capacity_carriers() {
        if carrier.operation == "SearchVectors" {
            continue;
        }
        for report in CAPACITY_REPORTS {
            let case = format!("{} reporting {report}", carrier.case);
            let (status, answered) =
                call(&router, carrier.operation, (carrier.request)(report)).await;
            assert_eq!(
                status, 200,
                "case {case:?}: a declared value is served, got {status} with {answered}"
            );
        }
    }

    // The vector search cannot be served against a table with no vector index, so what the
    // control asserts there is that the refusal is about the INDEX and not about this member.
    for report in CAPACITY_REPORTS {
        let case = format!("the vector search reporting {report}");
        let (_, answered) = call(
            &router,
            "SearchVectors",
            json!({
                "TableName": CAPACITY_TABLE,
                "IndexName": "by-vector",
                "SearchVector": [{"N": "0.5"}],
                "TopK": 1,
                "ReturnConsumedCapacity": report,
            }),
        )
        .await;
        let stated = message(&answered);
        assert!(
            !stated.contains("returnConsumedCapacity") && stated.contains("by-vector"),
            "case {case:?}: a declared value breaks no constraint and the refusal names the \
             index, got {answered}"
        );
    }
}

// ===========================================================================
// RULE 3. A value one entry of a batched write carried states its clause alone
// ===========================================================================

/// The table the value rows address.
const VALUE_TABLE: &str = "BatchedValues";

/// One documented value rule, the attribute value that breaks it and the sentence it earns.
struct ValueDefect {
    case: &'static str,
    value: Value,
    clause: String,
}

/// The value rules, each broken by a value of its own.
fn value_defects() -> Vec<ValueDefect> {
    vec![
        ValueDefect {
            case: "a magnitude below the documented range",
            value: json!({"N": "1e-131"}),
            clause: "Number underflow. Attempting to store a number with magnitude smaller \
                     than supported range"
                .to_string(),
        },
        ValueDefect {
            case: "a magnitude above it",
            value: json!({"N": "1e126"}),
            clause: "Number overflow. Attempting to store a number with magnitude larger than \
                     supported range"
                .to_string(),
        },
        ValueDefect {
            case: "one significant digit past the precision ceiling",
            value: json!({"N": "1".repeat(MAX_SIGNIFICANT_DIGITS + 1)}),
            clause: format!(
                "Attempting to store more than {MAX_SIGNIFICANT_DIGITS} significant digits in \
                 a Number"
            ),
        },
        ValueDefect {
            case: "a text that is no number at all",
            value: json!({"N": "abc"}),
            clause: "The parameter cannot be converted to a numeric value: abc".to_string(),
        },
        ValueDefect {
            case: "a NULL stating the value it cannot state",
            value: json!({"NULL": false}),
            clause: "One or more parameter values were invalid: Null attribute value types \
                     must have the value of true"
                .to_string(),
        },
        ValueDefect {
            case: "a string set with no member",
            value: json!({"SS": []}),
            clause: "One or more parameter values were invalid: An string set  may not be \
                     empty"
                .to_string(),
        },
        ValueDefect {
            case: "a string set listing one member twice",
            value: json!({"SS": ["a", "a"]}),
            // An ITEM names a refused set's collection with its members plain; a value the
            // request only compares with quotes each member
            // (`tests/all/duplicate_set_member_collections.rs`).
            clause: "One or more parameter values were invalid: Input collection [a, a] \
                     contains duplicates."
                .to_string(),
        },
    ]
}

/// One surface a value arrives through: the operation, the request built around the value, and
/// whether that surface states the clause inside the counting envelope.
struct ValueSurface {
    case: &'static str,
    operation: &'static str,
    request: fn(&Value) -> Value,
    enveloped: bool,
}

/// The surfaces: a single-item put's item, a batched put's item and a transactional put's
/// item, which is the split this rule is about.
fn value_surfaces() -> Vec<ValueSurface> {
    vec![
        ValueSurface {
            case: "an item of a single-item put",
            operation: "PutItem",
            request: |value| {
                json!({
                    "TableName": VALUE_TABLE,
                    "Item": {"pk": {"S": "one"}, "sk": {"N": "1"}, "v": value},
                })
            },
            enveloped: true,
        },
        ValueSurface {
            case: "an item of a batched put",
            operation: "BatchWriteItem",
            request: |value| {
                json!({
                    "RequestItems": {
                        VALUE_TABLE: [{"PutRequest": {"Item": {
                            "pk": {"S": "one"},
                            "sk": {"N": "1"},
                            "v": value,
                        }}}],
                    },
                })
            },
            enveloped: false,
        },
        ValueSurface {
            case: "an item of a transactional put",
            operation: "TransactWriteItems",
            request: |value| {
                json!({
                    "TransactItems": [{"Put": {
                        "TableName": VALUE_TABLE,
                        "Item": {"pk": {"S": "one"}, "sk": {"N": "1"}, "v": value},
                    }}],
                })
            },
            enveloped: false,
        },
    ]
}

#[tokio::test]
async fn a_value_one_batched_entry_carried_states_its_clause_alone() {
    let router = emulator();
    seeded(&router, VALUE_TABLE).await;

    for surface in value_surfaces() {
        for defect in value_defects() {
            let case = format!("{} carrying {}", surface.case, defect.case);
            let stated = refusal(
                &router,
                &case,
                surface.operation,
                (surface.request)(&defect.value),
            )
            .await;
            let expected = if surface.enveloped {
                format!("{ENVELOPE}{}", defect.clause)
            } else {
                defect.clause.clone()
            };
            assert_eq!(
                stated, expected,
                "case {case:?}: expected {expected:?}, got {stated:?}"
            );
        }
    }
}

#[tokio::test]
async fn a_key_one_batched_delete_addressed_states_its_clause_alone_too() {
    let router = emulator();
    seeded(&router, VALUE_TABLE).await;

    // The other half of one batched entry: the KEY a delete addresses is that entry's member
    // as much as a put's item is, so a value rule broken inside it is stated the same way.
    let stated = refusal(
        &router,
        "a key of a batched delete stating a NULL that is not true",
        "BatchWriteItem",
        json!({
            "RequestItems": {
                VALUE_TABLE: [{"DeleteRequest": {"Key": {
                    "pk": {"NULL": false},
                    "sk": {"N": "1"},
                }}}],
            },
        }),
    )
    .await;
    let expected = "One or more parameter values were invalid: Null attribute value types must \
                    have the value of true";
    assert_eq!(
        stated, expected,
        "case a key of a batched delete: expected {expected:?}, got {stated:?}"
    );
}

#[tokio::test]
async fn a_value_every_rule_admits_is_stored_through_every_surface() {
    let router = emulator();
    seeded(&router, VALUE_TABLE).await;

    // The control: the same surfaces carrying values every rule above admits store the item,
    // so the rows above are the rules and not the surfaces refusing whatever they are sent.
    let admitted = json!({"M": {
        "n": {"N": "1e125"},
        "small": {"N": "1e-130"},
        "digits": {"N": "1".repeat(MAX_SIGNIFICANT_DIGITS)},
        "flag": {"NULL": true},
        "set": {"SS": ["a", "b"]},
    }});
    for (case, operation, body) in [
        (
            "a single-item put",
            "PutItem",
            json!({
                "TableName": VALUE_TABLE,
                "Item": {"pk": {"S": "ok-put"}, "sk": {"N": "1"}, "v": admitted.clone()},
            }),
        ),
        (
            "a batched put",
            "BatchWriteItem",
            json!({
                "RequestItems": {
                    VALUE_TABLE: [{"PutRequest": {"Item": {
                        "pk": {"S": "ok-batch"},
                        "sk": {"N": "1"},
                        "v": admitted.clone(),
                    }}}],
                },
            }),
        ),
        (
            "a transactional put",
            "TransactWriteItems",
            json!({
                "TransactItems": [{"Put": {
                    "TableName": VALUE_TABLE,
                    "Item": {"pk": {"S": "ok-transact"}, "sk": {"N": "1"},
                             "v": admitted.clone()},
                }}],
            }),
        ),
    ] {
        ok(&router, operation, body).await;
        let key = match case {
            "a single-item put" => "ok-put",
            "a batched put" => "ok-batch",
            _ => "ok-transact",
        };
        let read = ok(
            &router,
            "GetItem",
            json!({"TableName": VALUE_TABLE, "Key": {"pk": {"S": key}, "sk": {"N": "1"}}}),
        )
        .await;
        assert_eq!(
            read["Item"]["v"]["M"]["flag"],
            json!({"NULL": true}),
            "case {case:?}: an admitted value is stored and read back, got {read}"
        );
    }
}
