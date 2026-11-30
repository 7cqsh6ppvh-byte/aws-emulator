// SPDX-License-Identifier: CC0-1.0

//! The status of the table an `ImportTable` creates, while the import that fills it runs.
//!
//! RULE: an import CREATES the table its `TableCreationParameters` declare and loads the
//! source into it, so that table is `CREATING` for as long as the import has not reached a
//! terminal status — and "you can perform read and write operations only on an ACTIVE
//! table" (the `CreateTable` doc), so until then every data-plane request on it is answered
//! as a table that is not there. Only once the import has settled is the table `ACTIVE` and
//! serving the items the task loaded.
//!
//! The rows differ along what the rule generalises over: how much the source carries (one
//! item, several, none at all) and whether the task could read it, since a terminal status
//! is a terminal status whether the import COMPLETED or FAILED — and, for the refusals,
//! which data-plane operation is attempted on the table while it is still being filled.
//!
//! Every call is driven over the wire through one `MultiServiceRouter` holding DynamoDB,
//! Amazon S3 and CloudWatch Logs on ONE engine, exactly as `core/router` assembles them: the
//! source objects are S3's own, and recording an import makes a log group CloudWatch Logs
//! holds.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::emulator::{
    call, create_bucket, emulator_with_s3_and_logs, error_code, ok, ok_case, put_object,
    table_when, POLL_INTERVAL, REGION,
};

/// The bucket every source of this suite is read from.
const BUCKET: &str = "import-target-table-status";

/// A bucket the object store holds none of, which is a source the task cannot read.
const MISSING_BUCKET: &str = "import-target-table-status-absent";

/// How long a poll for the transition the clock owes a started import may take before this
/// suite calls it a hang — generous slack over the emulator's own span, since a loaded
/// machine is not a defect and what the bound is for is that the wait ENDS.
const SETTLED_DEADLINE: Duration = Duration::from_secs(30);

/// One source object's bytes in the DynamoDB JSON form a table export writes: one item per
/// line, each under the `Item` member.
fn dynamodb_json_lines(items: usize) -> Vec<u8> {
    (0..items)
        .map(|index| {
            format!(
                "{}\n",
                json!({"Item": {"Part": {"S": format!("item-{index}")}}})
            )
        })
        .collect::<String>()
        .into_bytes()
}

/// One import: the source it reads and the table it creates.
fn import_request(table: &str, bucket: &str) -> Value {
    json!({
        "S3BucketSource": {"S3Bucket": bucket},
        "InputFormat": "DYNAMODB_JSON",
        "TableCreationParameters": {
            "TableName": table,
            "KeySchema": [{"AttributeName": "Part", "KeyType": "HASH"}],
            "AttributeDefinitions": [{"AttributeName": "Part", "AttributeType": "S"}],
            "BillingMode": "PAY_PER_REQUEST",
        },
    })
}

/// One row: what the import reads, and what it leaves in the table it created.
struct Case {
    /// What this row is about, named in every assertion it raises.
    case: &'static str,
    /// The table the import creates.
    table: &'static str,
    /// The bucket its source is read from.
    bucket: &'static str,
    /// How many items the source object carries.
    items: usize,
    /// Whether the source could be read at all, which is what decides the terminal status
    /// the import reaches.
    readable: bool,
}

fn cases() -> Vec<Case> {
    vec![
        Case {
            case: "an import of one item",
            table: "ImportStatus.one",
            bucket: BUCKET,
            items: 1,
            readable: true,
        },
        Case {
            case: "an import of several items",
            table: "ImportStatus.several",
            bucket: BUCKET,
            items: 5,
            readable: true,
        },
        Case {
            case: "an import of a source carrying no item",
            table: "ImportStatus.empty",
            bucket: BUCKET,
            items: 0,
            readable: true,
        },
        Case {
            case: "an import of a source nothing holds",
            table: "ImportStatus.unreadable",
            bucket: MISSING_BUCKET,
            items: 0,
            readable: false,
        },
    ]
}

/// The data-plane requests attempted on a table an import is still filling, each named by
/// the operation that carries it: a read, the three single-item writes and a walk, so the
/// rule is asserted over the plane rather than over one call.
fn data_plane(table: &str) -> Vec<(&'static str, Value)> {
    vec![
        (
            "PutItem",
            json!({"TableName": table, "Item": {"Part": {"S": "written-during-the-import"}}}),
        ),
        (
            "GetItem",
            json!({"TableName": table, "Key": {"Part": {"S": "item-0"}}}),
        ),
        (
            "UpdateItem",
            json!({
                "TableName": table,
                "Key": {"Part": {"S": "item-0"}},
                "UpdateExpression": "SET Loaded = :flag",
                "ExpressionAttributeValues": {":flag": {"BOOL": true}},
            }),
        ),
        (
            "DeleteItem",
            json!({"TableName": table, "Key": {"Part": {"S": "item-0"}}}),
        ),
        ("Scan", json!({"TableName": table})),
    ]
}

/// Poll `DescribeImport` until the import reports a status that is not `IN_PROGRESS`,
/// answering the description it reported then — bounded by [`SETTLED_DEADLINE`], so an
/// import that never settles fails naming its last description rather than hanging.
async fn import_when_settled(router: &MultiServiceRouter, case: &str, arn: &str) -> Value {
    let deadline = Instant::now() + SETTLED_DEADLINE;
    let mut last = Value::Null;
    while Instant::now() < deadline {
        let described = ok_case(router, case, "DescribeImport", json!({"ImportArn": arn})).await;
        last = described["ImportTableDescription"].clone();
        if last["ImportStatus"] != json!("IN_PROGRESS") {
            return last;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
    panic!("case {case:?}: the import never left IN_PROGRESS, last description {last}");
}

#[tokio::test]
async fn an_imports_target_table_is_creating_and_unwritable_until_the_import_ends() {
    let router = emulator_with_s3_and_logs();
    create_bucket(&router, BUCKET).await;

    for row in cases() {
        let case = row.case;
        if row.readable {
            put_object(
                &router,
                row.bucket,
                "source.json",
                dynamodb_json_lines(row.items),
            )
            .await;
        }
        let started = ok(&router, "ImportTable", import_request(row.table, row.bucket)).await
            ["ImportTableDescription"]
            .clone();
        let arn = started["ImportArn"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        assert_eq!(
            started["ImportStatus"],
            json!("IN_PROGRESS"),
            "case {case:?}: an accepted import is reported running, got {started}"
        );

        // While the task runs, the table it creates is the task's: `CREATING`, and serving
        // no data-plane request.
        let running = ok_case(&router, case, "DescribeImport", json!({"ImportArn": &arn})).await
            ["ImportTableDescription"]
            .clone();
        assert_eq!(
            running["ImportStatus"],
            json!("IN_PROGRESS"),
            "case {case:?}: the import runs for the span the emulator compresses it into, \
             got {running}"
        );
        let described =
            ok_case(&router, case, "DescribeTable", json!({"TableName": row.table})).await;
        assert_eq!(
            described["Table"]["TableStatus"],
            json!("CREATING"),
            "case {case:?}: expected the target table to be CREATING while the import runs, \
             got {described}"
        );
        for (operation, request) in data_plane(row.table) {
            let (status, body) = call(&router, operation, request).await;
            assert_eq!(
                (status, error_code(&body).as_str()),
                (400, "ResourceNotFoundException"),
                "case {case:?}: expected {operation} on a table being filled to be refused, \
                 got {status} with {body}"
            );
        }

        // Once the task has settled, the table is the account's: `ACTIVE`, holding what the
        // import loaded, and serving writes.
        let settled = import_when_settled(&router, case, &arn).await;
        let expected = if row.readable { "COMPLETED" } else { "FAILED" };
        assert_eq!(
            settled["ImportStatus"],
            json!(expected),
            "case {case:?}: expected the import to reach {expected}, got {settled}"
        );
        let table = table_when(&router, case, REGION, row.table, |table| {
            table["TableStatus"] == json!("ACTIVE")
        })
        .await;
        assert_eq!(
            table["TableStatus"],
            json!("ACTIVE"),
            "case {case:?}: expected the table to be ACTIVE once the import ended, got {table}"
        );
        assert_eq!(
            table["ItemCount"],
            json!(row.items),
            "case {case:?}: expected the table to hold the {} items imported, got {table}",
            row.items
        );
        // The items the task loaded are the table's own, read back through the data plane
        // the refusals above protected.
        for index in 0..row.items {
            let read = ok_case(
                &router,
                case,
                "GetItem",
                json!({
                    "TableName": row.table,
                    "Key": {"Part": {"S": format!("item-{index}")}},
                }),
            )
            .await;
            assert_eq!(
                read["Item"]["Part"],
                json!({"S": format!("item-{index}")}),
                "case {case:?}: expected the imported item {index}, got {read}"
            );
        }
        ok_case(
            &router,
            case,
            "PutItem",
            json!({"TableName": row.table, "Item": {"Part": {"S": "written-after-the-import"}}}),
        )
        .await;
    }
}
