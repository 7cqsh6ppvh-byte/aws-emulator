// SPDX-License-Identifier: CC0-1.0

//! How a FILTERED export refuses a `FilterExpression` that speaks of a primary-key attribute
//! of the exported table while a `KeyConditionExpression` selects by that key.
//!
//! RULE: "when you provide this parameter, `FilterExpression` can only reference non-key
//! attributes" (`FilterSpecification$KeyConditionExpression`), while a filtered export that
//! states no key condition "can also reference key attributes" (`$FilterExpression`) — and
//! the refusal is worded by the SURFACE that states it: a filtered export is refused with the
//! export surface's own `ValidationException` sentence, which names the member, the rule and
//! the offending key attribute, while a READ of the same table keeps the sentence the reads
//! state for the same rule. The attribute the sentence ends in is the one the request's own
//! criteria named, as its substitution tokens resolve it.
//!
//! The rows differ along what the rule generalises over: which key schema the table declares
//! (composite, a partition key alone), which element of it the filter names (partition key,
//! sort key, both), how the filter names it (a literal name, a substitution token), the FORM
//! the filter reads it in (an equality, a range, a function, a conjunction beside a non-key
//! attribute, a negation, a disjunction) — and, on the served side, the criteria the same rule
//! admits.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_dynamodb_dynamodb_20120810::state;

use crate::emulator::{
    call, create_bucket, describe_when_active, emulator, emulator_with_s3, error_code, export_arn,
    message, ok_case, REGION,
};

/// The destination bucket every export of this suite names.
const BUCKET: &str = "export-filter-key-attribute-wording";

/// The table with a COMPOSITE key schema, so the criteria can speak of a partition key, a
/// sort key, both, and attributes that are neither.
const COMPOSITE: &str = "ExportFilterKeyWording";

/// The table whose key schema is a partition key ALONE, named by a word an expression can
/// only reach through a substitution token.
const SIMPLE: &str = "ExportFilterKeyWordingSimple";

/// The partition key of [`SIMPLE`]: a DynamoDB reserved word, so every expression that speaks
/// of it must do so through a substitution token.
const SIMPLE_KEY: &str = "size";

/// AWS's sentence for a filtered export whose `FilterExpression` names a key attribute while
/// a `KeyConditionExpression` selects by the key — the EXPORT surface's own wording, ending in
/// the key attribute the criteria named. Spelled out here rather than called, so a change to
/// that wording fails this suite instead of passing with it.
fn export_refusal(attribute: &str) -> String {
    format!(
        "Invalid Request: Invalid FilterExpression: key attributes are not allowed in the \
         filter expression when a KeyConditionExpression is present: {attribute}"
    )
}

/// The sentence a READ of the same table states for the same rule — "a FilterExpression does
/// not allow key attributes" — which is the reads' own and not the export's.
fn read_refusal(attribute: &str) -> String {
    format!(
        "Filter Expression can only contain non-primary key attributes: Primary key \
         attribute: {attribute}"
    )
}

/// One row of criteria no export can be taken with: the table they are read against, the
/// `FilterSpecification` the request states, and the key attribute the refusal ends in.
struct Refused {
    case: &'static str,
    table: &'static str,
    filter: Value,
    named: &'static str,
}

fn refused() -> Vec<Refused> {
    vec![
        Refused {
            case: "an equality on the partition key beside a key condition",
            table: COMPOSITE,
            filter: json!({
                "KeyConditionExpression": "Part = :p",
                "FilterExpression": "Part = :p",
                "ExpressionAttributeValues": {":p": {"S": "alpha"}},
            }),
            named: "Part",
        },
        Refused {
            case: "an equality on the sort key beside a key condition",
            table: COMPOSITE,
            filter: json!({
                "KeyConditionExpression": "Part = :p",
                "FilterExpression": "Sort = :s",
                "ExpressionAttributeValues": {":p": {"S": "alpha"}, ":s": {"N": "1"}},
            }),
            named: "Sort",
        },
        Refused {
            // The sentence ends in the attribute the token stands for, not in the token.
            case: "the sort key reached through a substitution token",
            table: COMPOSITE,
            filter: json!({
                "KeyConditionExpression": "#part = :p",
                "FilterExpression": "#sort = :s",
                "ExpressionAttributeNames": {"#part": "Part", "#sort": "Sort"},
                "ExpressionAttributeValues": {":p": {"S": "alpha"}, ":s": {"N": "1"}},
            }),
            named: "Sort",
        },
        Refused {
            case: "a range over the sort key in the filter",
            table: COMPOSITE,
            filter: json!({
                "KeyConditionExpression": "Part = :p",
                "FilterExpression": "Sort BETWEEN :low AND :high",
                "ExpressionAttributeValues": {
                    ":p": {"S": "alpha"},
                    ":low": {"N": "1"},
                    ":high": {"N": "3"},
                },
            }),
            named: "Sort",
        },
        Refused {
            case: "a function reading the sort key",
            table: COMPOSITE,
            filter: json!({
                "KeyConditionExpression": "Part = :p",
                "FilterExpression": "attribute_exists(Sort)",
                "ExpressionAttributeValues": {":p": {"S": "alpha"}},
            }),
            named: "Sort",
        },
        Refused {
            case: "a key attribute beside a non-key attribute in the filter",
            table: COMPOSITE,
            filter: json!({
                "KeyConditionExpression": "Part = :p",
                "FilterExpression": "Colour = :c AND Sort = :s",
                "ExpressionAttributeValues": {
                    ":p": {"S": "alpha"},
                    ":c": {"S": "red"},
                    ":s": {"N": "1"},
                },
            }),
            named: "Sort",
        },
        Refused {
            case: "a negated read of the sort key",
            table: COMPOSITE,
            filter: json!({
                "KeyConditionExpression": "Part = :p",
                "FilterExpression": "NOT Sort = :s",
                "ExpressionAttributeValues": {":p": {"S": "alpha"}, ":s": {"N": "1"}},
            }),
            named: "Sort",
        },
        Refused {
            // Both key attributes are named, and the key schema's own order decides which the
            // sentence ends in: the partition key comes first, whichever order the filter
            // wrote the two.
            case: "both key attributes in one disjunction",
            table: COMPOSITE,
            filter: json!({
                "KeyConditionExpression": "Part = :p",
                "FilterExpression": "Sort = :s OR Part = :p",
                "ExpressionAttributeValues": {":p": {"S": "alpha"}, ":s": {"N": "1"}},
            }),
            named: "Part",
        },
        Refused {
            // A key schema of a partition key alone keeps the same rule, and the attribute
            // the sentence ends in is the name the token resolves to.
            case: "the only key attribute of a partition-key-alone table",
            table: SIMPLE,
            filter: json!({
                "KeyConditionExpression": "#k = :k",
                "FilterExpression": "#k = :k",
                "ExpressionAttributeNames": {"#k": SIMPLE_KEY},
                "ExpressionAttributeValues": {":k": {"S": "alpha"}},
            }),
            named: SIMPLE_KEY,
        },
    ]
}

/// One row of criteria the same rule ADMITS: an export is taken with them and reports them.
struct Served {
    case: &'static str,
    table: &'static str,
    filter: Value,
}

fn served() -> Vec<Served> {
    vec![
        Served {
            // "If you don't provide KeyConditionExpression, this expression can also
            // reference key attributes" (`$FilterExpression`).
            case: "a filter on both key attributes with no key condition beside it",
            table: COMPOSITE,
            filter: json!({
                "FilterExpression": "Part = :p AND Sort = :s",
                "ExpressionAttributeValues": {":p": {"S": "alpha"}, ":s": {"N": "1"}},
            }),
        },
        Served {
            case: "a key condition beside a filter on non-key attributes only",
            table: COMPOSITE,
            filter: json!({
                "KeyConditionExpression": "Part = :p",
                "FilterExpression": "Colour = :c AND #size > :min",
                "ExpressionAttributeNames": {"#size": "Size"},
                "ExpressionAttributeValues": {
                    ":p": {"S": "alpha"},
                    ":c": {"S": "red"},
                    ":min": {"N": "5"},
                },
            }),
        },
        Served {
            case: "a partition-key-alone key condition beside a filter on a non-key attribute",
            table: SIMPLE,
            filter: json!({
                "KeyConditionExpression": "#k = :k",
                "FilterExpression": "Colour = :c",
                "ExpressionAttributeNames": {"#k": SIMPLE_KEY},
                "ExpressionAttributeValues": {":k": {"S": "alpha"}, ":c": {"S": "red"}},
            }),
        },
    ]
}

/// Create both tables and turn continuous backups on — "the table must have point in time
/// recovery enabled" (the operation's doc).
async fn seeded(router: &MultiServiceRouter) {
    let schemas = [
        (
            COMPOSITE,
            json!([
                {"AttributeName": "Part", "KeyType": "HASH"},
                {"AttributeName": "Sort", "KeyType": "RANGE"},
            ]),
            json!([
                {"AttributeName": "Part", "AttributeType": "S"},
                {"AttributeName": "Sort", "AttributeType": "N"},
            ]),
        ),
        (
            SIMPLE,
            json!([{"AttributeName": SIMPLE_KEY, "KeyType": "HASH"}]),
            json!([{"AttributeName": SIMPLE_KEY, "AttributeType": "S"}]),
        ),
    ];
    for (name, key_schema, definitions) in schemas {
        ok_case(
            router,
            "seed the exported tables",
            "CreateTable",
            json!({
                "TableName": name,
                "KeySchema": key_schema,
                "AttributeDefinitions": definitions,
                "BillingMode": "PAY_PER_REQUEST",
            }),
        )
        .await;
        describe_when_active(router, "seed the exported tables", name).await;
        ok_case(
            router,
            "seed the exported tables",
            "UpdateContinuousBackups",
            json!({
                "TableName": name,
                "PointInTimeRecoverySpecification": {"PointInTimeRecoveryEnabled": true},
            }),
        )
        .await;
    }
}

#[tokio::test]
async fn a_filtered_export_refuses_a_key_attribute_in_its_filter_in_its_own_sentence() {
    let router = emulator_with_s3();
    create_bucket(&router, BUCKET).await;
    seeded(&router).await;

    for (at, row) in refused().into_iter().enumerate() {
        let case = row.case;
        let (status, body) = call(
            &router,
            "ExportTableToPointInTime",
            json!({
                "TableArn": state::table_arn(REGION, row.table),
                "S3Bucket": BUCKET,
                "S3Prefix": format!("refused-{at}"),
                "ExportFormat": "DYNAMODB_JSON",
                "FilterSpecification": row.filter,
                "ClientToken": format!("export-filter-key-wording-refused-{at}"),
            }),
        )
        .await;
        let stated = export_refusal(row.named);
        assert_eq!(
            (status, error_code(&body).as_str(), message(&body).as_str()),
            (400, "ValidationException", stated.as_str()),
            "case {case:?}: expected the refusal {stated:?}, got {status} with {body}"
        );
    }

    // A refused request takes no export: the catalogue holds nothing, so nothing was
    // recorded on the way to any of those refusals.
    let listed = ok_case(
        &router,
        "the refusals recorded nothing",
        "ListExports",
        json!({}),
    )
    .await;
    assert_eq!(
        listed["ExportSummaries"],
        json!([]),
        "case \"the refusals recorded nothing\": expected an empty catalogue, got {listed}"
    );
}

#[tokio::test]
async fn criteria_the_same_rule_admits_take_an_export_that_reports_them() {
    let router = emulator_with_s3();
    create_bucket(&router, BUCKET).await;
    seeded(&router).await;

    for (at, row) in served().into_iter().enumerate() {
        let case = row.case;
        let begun = ok_case(
            &router,
            case,
            "ExportTableToPointInTime",
            json!({
                "TableArn": state::table_arn(REGION, row.table),
                "S3Bucket": BUCKET,
                "S3Prefix": format!("served-{at}"),
                "ExportFormat": "DYNAMODB_JSON",
                "FilterSpecification": row.filter.clone(),
                "ClientToken": format!("export-filter-key-wording-served-{at}"),
            }),
        )
        .await;
        // Read the export back through the catalogue's own reader: the record keeps the
        // criteria the export was taken with, so they are reported rather than echoed.
        let arn = export_arn(&begun);
        let described = ok_case(&router, case, "DescribeExport", json!({"ExportArn": arn})).await;
        assert_eq!(
            described["ExportDescription"]["FilterSpecification"],
            row.filter,
            "case {case:?}: expected DescribeExport to report the criteria stated, got \
             {described}"
        );
    }
}

#[tokio::test]
async fn a_read_of_the_same_table_keeps_the_sentence_the_reads_state() {
    // No destination bucket: this row is about a READ of the table, which writes nowhere.
    let router = emulator();
    seeded(&router).await;

    // The same rule over the same two members, stated by a READ: the sentence is the reads'
    // own, so the export's wording did not reach them.
    let rows = [
        (
            "a query filtering on the partition key",
            "Part = :p",
            json!({":p": {"S": "alpha"}}),
            "Part",
        ),
        (
            "a query filtering on the sort key",
            "Sort = :s",
            json!({":p": {"S": "alpha"}, ":s": {"N": "1"}}),
            "Sort",
        ),
    ];
    for (case, filter, values, named) in rows {
        let (status, body) = call(
            &router,
            "Query",
            json!({
                "TableName": COMPOSITE,
                "KeyConditionExpression": "Part = :p",
                "FilterExpression": filter,
                "ExpressionAttributeValues": values,
            }),
        )
        .await;
        let stated = read_refusal(named);
        assert_eq!(
            (status, error_code(&body).as_str(), message(&body).as_str()),
            (400, "ValidationException", stated.as_str()),
            "case {case:?}: expected the read sentence {stated:?}, got {status} with {body}"
        );
    }
}
