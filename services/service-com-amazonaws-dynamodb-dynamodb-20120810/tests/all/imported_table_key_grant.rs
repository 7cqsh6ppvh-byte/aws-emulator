// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the KMS grant a table an IMPORT creates holds on the key its items
//! are encrypted under.
//!
//! THE RULE: the grant a table holds on its KMS key is a fact about the TABLE, so every call
//! that CREATES a table under a server-side-encryption specification naming a KMS key leaves
//! exactly one grant on the key that specification resolves to — for this service's own
//! service principal, constrained by an encryption-context subset naming that table and the
//! account it belongs to — whatever the call was and however the work it started turned out;
//! a table whose encryption names no key of the account's holds none, and a table that goes
//! away takes its grant with it. `ImportTable` creates a table exactly as `CreateTable` does
//! ([`table_key_grant`] drives the same rule over the create and the calls that move it), so
//! an imported table is bound to its key the same way and `ListGrants` on that key reports
//! the binding while the table exists.
//!
//! Every call is driven over the wire through one `MultiServiceRouter` holding DynamoDB,
//! Amazon S3 and AWS KMS on ONE engine, exactly as `core/router` assembles them: the source
//! objects are S3's own resources and the grants are KMS's own, so the import really reads
//! what a client stored and the grant asserted is the one KMS reports.
//!
//! The rows differ along what the rule generalises over: the FORM the specification names
//! the key in (key ARN, bare key id, alias name), WHICH key it names (two different customer
//! managed keys, and this service's Amazon Web Services managed key for a specification that
//! names none), whether the specification enables encryption at all (disabled with a key
//! named beside it, and no specification), and how the import TASK turned out (a source the
//! object store holds, and one it holds nothing of, which fails the task). The second test
//! drives the calls that MOVE the grant of an imported table: a second import onto the same
//! key, an update that moves the table onto another key, and the delete that takes it away.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_dynamodb_dynamodb_20120810::state;
use smithy_server_runtime::MultiServiceRouter;

use crate::emulator::{
    call_in, create_bucket, describe_when_active, ok, put_object, ACTIVE_DEADLINE, POLL_INTERVAL,
    REGION,
};
use crate::table_key_grant::{
    assert_grant_placement, assert_table_grant, encrypted_with, for_table, grants_on, kms_key,
    managed_key_arn,
};

/// The bucket every source of this suite is read from.
const BUCKET: &str = "imported-table-key-grant";

/// A bucket the object store holds none of, which is a source nothing can be read from — the
/// import is accepted, creates its table and the TASK fails.
const MISSING_BUCKET: &str = "imported-table-key-grant-absent";

/// The alias a row names its key through, created over KMS's own `CreateAlias`.
const KEY_ALIAS: &str = "alias/imported-table-grant-key";

/// One emulator holding this service, Amazon S3 and AWS KMS, over ONE shared engine.
fn emulator_with_s3_and_kms() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_dynamodb_dynamodb_20120810::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(service_com_amazonaws_kms_trentservice::EmulatedService::new(
        engine,
    ));
    router
}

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

/// One `ImportTable` request: the source it reads and the table it creates, with the members
/// `extra` adds to that table's declaration (an `SSESpecification`, where a row names one).
fn import_request(table: &str, bucket: &str, prefix: &str, extra: Value) -> Value {
    let mut parameters = json!({
        "TableName": table,
        "KeySchema": [{"AttributeName": "Part", "KeyType": "HASH"}],
        "AttributeDefinitions": [{"AttributeName": "Part", "AttributeType": "S"}],
        "BillingMode": "PAY_PER_REQUEST",
    });
    for (member, value) in extra.as_object().cloned().unwrap_or_default() {
        parameters[member] = value;
    }
    json!({
        "S3BucketSource": {"S3Bucket": bucket, "S3KeyPrefix": prefix},
        "InputFormat": "DYNAMODB_JSON",
        "TableCreationParameters": parameters,
    })
}

/// Start one import and answer the `ImportArn` it reported, asserting the call was served
/// and the table it creates is reported `CREATING` — so a row that goes on to read grants
/// for that table knows the import really created one.
async fn started_import(router: &MultiServiceRouter, case: &str, request: Value) -> String {
    let started = ok(router, "ImportTable", request).await["ImportTableDescription"].clone();
    assert_eq!(
        started["ImportStatus"],
        json!(state::IMPORT_STATUS_IN_PROGRESS),
        "case {case}: expected the import to be started, got {started}"
    );
    started["ImportArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case}: expected the import's ARN, got {started}"))
        .to_string()
}

/// Poll `DescribeImport` until the task has settled, answering the description it reported
/// then.
///
/// A poll rather than a wait: the `IN_PROGRESS` -> terminal transition is due whether or not
/// anybody looked, and the loop ends on the CONDITION — within a deadline generous enough
/// that a loaded machine is not a failure.
async fn import_when_settled(router: &MultiServiceRouter, case: &str, arn: &str) -> Value {
    let started = std::time::Instant::now();
    let mut last = Value::Null;
    while started.elapsed() < ACTIVE_DEADLINE {
        let (status, body) = call_in(
            router,
            REGION,
            "DescribeImport",
            json!({"ImportArn": arn.to_string()}),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case}: DescribeImport must resolve an import the start accepted, got {status} \
             with {body}"
        );
        let described = body["ImportTableDescription"].clone();
        if described["ImportStatus"] != json!(state::IMPORT_STATUS_IN_PROGRESS) {
            return described;
        }
        last = body;
        tokio::time::sleep(POLL_INTERVAL).await;
    }
    panic!("case {case}: the import never settled within {ACTIVE_DEADLINE:?}, last read was {last}")
}

/// The `SSEDescription` the imported table `table` reports, read back through
/// `DescribeTable` — the other half of the binding: the TABLE names the key its items are
/// encrypted under, and the KEY carries the grant constrained to that table.
async fn described_encryption(router: &MultiServiceRouter, table: &str) -> Value {
    ok(router, "DescribeTable", json!({"TableName": table})).await["Table"]["SSEDescription"]
        .clone()
}

/// Which key a row expects the imported table's grant on.
#[derive(Debug)]
enum Expected {
    /// That key ARN, named here because the row created the key.
    Key(String),
    /// This service's Amazon Web Services managed key, whose ARN is read from KMS at assert
    /// time: the predefined alias names no key until the first call that needs one.
    ManagedKey,
    /// No grant anywhere: the table's items are encrypted with the Amazon Web Services owned
    /// key, which is no key of the account's.
    NoGrant,
}

/// One row of the import table: what the import asks for, and what the key must then hold.
struct Row {
    case: &'static str,
    table: &'static str,
    /// The members the table's declaration carries beside its schema.
    extra: Value,
    expected: Expected,
    /// Whether the source bucket is one the object store holds, which decides whether the
    /// TASK completes or fails — and which the rule is indifferent to.
    readable: bool,
}

#[tokio::test]
async fn an_imported_table_holds_one_kms_grant_on_the_key_its_items_are_encrypted_under() {
    let router = emulator_with_s3_and_kms();
    create_bucket(&router, BUCKET).await;
    let (first_id, first) = kms_key(&router).await;
    let (_, second) = kms_key(&router).await;
    ok_kms_alias(&router, &first_id).await;

    let rows = vec![
        Row {
            case: "the key named by its key ARN",
            table: "ImportedGrantByArn",
            extra: encrypted_with(&first),
            expected: Expected::Key(first.clone()),
            readable: true,
        },
        Row {
            case: "the same key named by its bare key id",
            table: "ImportedGrantById",
            extra: encrypted_with(&first_id),
            expected: Expected::Key(first.clone()),
            readable: true,
        },
        Row {
            case: "the same key named by an alias",
            table: "ImportedGrantByAlias",
            extra: encrypted_with(KEY_ALIAS),
            expected: Expected::Key(first.clone()),
            readable: true,
        },
        Row {
            case: "another key entirely",
            table: "ImportedGrantOtherKey",
            extra: encrypted_with(&second),
            expected: Expected::Key(second.clone()),
            readable: true,
        },
        Row {
            case: "encryption enabled naming no key of its own",
            table: "ImportedGrantManagedKey",
            extra: json!({"SSESpecification": {"Enabled": true}}),
            expected: Expected::ManagedKey,
            readable: true,
        },
        Row {
            case: "encryption disabled, with a key named beside it",
            table: "ImportedGrantDisabled",
            extra: json!({"SSESpecification": {"Enabled": false, "KMSMasterKeyId": first.clone()}}),
            expected: Expected::NoGrant,
            readable: true,
        },
        Row {
            case: "no SSESpecification at all",
            table: "ImportedGrantUnencrypted",
            extra: Value::Null,
            expected: Expected::NoGrant,
            readable: true,
        },
        Row {
            case: "a source the object store holds nothing of, which fails the task",
            table: "ImportedGrantFailedTask",
            extra: encrypted_with(&first),
            expected: Expected::Key(first.clone()),
            readable: false,
        },
    ];

    // Every import is started first and polled afterwards, so the one transition span the
    // clock owes them all runs once rather than once per row.
    let mut started: Vec<(&Row, String, Option<String>)> = Vec::new();
    for row in &rows {
        let prefix = format!("{}/", row.table);
        if row.readable {
            put_object(
                &router,
                BUCKET,
                &format!("{prefix}source.json"),
                dynamodb_json_lines(2),
            )
            .await;
        }
        let bucket = if row.readable { BUCKET } else { MISSING_BUCKET };
        let arn = started_import(
            &router,
            row.case,
            import_request(row.table, bucket, &prefix, row.extra.clone()),
        )
        .await;
        let expected_key = match &row.expected {
            Expected::Key(arn) => Some(arn.clone()),
            Expected::ManagedKey => Some(managed_key_arn(&router, row.case).await),
            Expected::NoGrant => None,
        };
        // The grant is in force from the table's first instant, while the import that fills
        // it is still running: the table exists, so the permission its items need does.
        assert_grant_placement(
            &router,
            row.case,
            row.table,
            expected_key.as_deref(),
            &keys_under_test(&[first.clone(), second.clone()], expected_key.as_deref()),
        )
        .await;
        started.push((row, arn, expected_key));
    }

    for (row, arn, expected_key) in &started {
        let keys = keys_under_test(&[first.clone(), second.clone()], expected_key.as_deref());
        // However the task turned out — the source read, or a source nothing holds, which
        // fails it — the table it created holds the grant its encryption calls for.
        let settled = import_when_settled(&router, row.case, arn).await;
        assert_eq!(
            settled["ImportStatus"],
            json!(if row.readable {
                state::IMPORT_STATUS_COMPLETED
            } else {
                state::IMPORT_STATUS_FAILED
            }),
            "case {}: expected the task to settle as the source allows, got {settled}",
            row.case
        );
        let described = describe_when_active(&router, row.case, row.table).await;
        assert_eq!(
            described["TableStatus"],
            json!("ACTIVE"),
            "case {}: expected the imported table to settle ACTIVE, got {described}",
            row.case
        );
        // The table names the key its items are encrypted under, and the key carries the
        // grant constrained to that table: the two halves of one binding.
        let encryption = described_encryption(&router, row.table).await;
        assert_eq!(
            encryption
                .get("KMSMasterKeyArn")
                .cloned()
                .unwrap_or(Value::Null),
            expected_key
                .as_deref()
                .map_or(Value::Null, |key| json!(key)),
            "case {}: expected the table to report the key it is encrypted under, got \
             {encryption}",
            row.case
        );
        assert_grant_placement(
            &router,
            &format!("{}, once the imported table is ACTIVE", row.case),
            row.table,
            expected_key.as_deref(),
            &keys,
        )
        .await;
    }
}

/// Every key a row asserts against: the two keys this suite created, plus the key the row
/// expects its grant on where that is neither of them — so a row asserts not only where its
/// grant IS but that the table holds none anywhere else.
fn keys_under_test(created: &[String], expected: Option<&str>) -> Vec<String> {
    let mut keys = created.to_vec();
    if let Some(expected) = expected {
        if !keys.iter().any(|held| held == expected) {
            keys.push(expected.to_string());
        }
    }
    keys
}

/// Point [`KEY_ALIAS`] at the key `key_id` through KMS's own `CreateAlias`, which is what
/// lets a row name that key by an alias.
async fn ok_kms_alias(router: &MultiServiceRouter, key_id: &str) {
    crate::emulator::ok_kms(
        router,
        "CreateAlias",
        json!({"AliasName": KEY_ALIAS, "TargetKeyId": key_id.to_string()}),
    )
    .await;
}

#[tokio::test]
async fn the_grant_of_an_imported_table_follows_its_key_and_is_retired_with_the_table() {
    let router = emulator_with_s3_and_kms();
    create_bucket(&router, BUCKET).await;
    let (_, first) = kms_key(&router).await;
    let (_, second) = kms_key(&router).await;
    let keys = vec![first.clone(), second.clone()];

    // Two tables imported under the SAME key: the key carries one grant per table, each
    // constrained to its own table, so a client reads off a key exactly which tables depend
    // on it.
    let mut arns = Vec::new();
    for table in ["ImportedShareOne", "ImportedShareTwo"] {
        let prefix = format!("{table}/");
        put_object(
            &router,
            BUCKET,
            &format!("{prefix}source.json"),
            dynamodb_json_lines(1),
        )
        .await;
        arns.push((
            table,
            started_import(
                &router,
                table,
                import_request(table, BUCKET, &prefix, encrypted_with(&first)),
            )
            .await,
        ));
    }
    for (table, arn) in &arns {
        let settled = import_when_settled(&router, table, arn).await;
        assert_eq!(
            settled["ImportStatus"],
            json!(state::IMPORT_STATUS_COMPLETED),
            "case {table}: expected the import of a source S3 holds to complete, got {settled}"
        );
        assert_grant_placement(&router, table, table, Some(first.as_str()), &keys).await;
    }

    // The import really filled the table it created, so the imported item is readable
    // through the table whose key carries that grant.
    describe_when_active(&router, "ImportedShareOne", "ImportedShareOne").await;
    let read = ok(
        &router,
        "GetItem",
        json!({
            "TableName": "ImportedShareOne",
            "Key": {"Part": {"S": "item-0"}},
            "ConsistentRead": true,
        }),
    )
    .await;
    assert_eq!(
        read["Item"]["Part"],
        json!({"S": "item-0"}),
        "case the imported item: expected the item the source carried, got {read}"
    );

    // An update that moves the imported table onto ANOTHER key moves the permission with it,
    // and the other table on the first key keeps the permission its items still need.
    let mut moved = encrypted_with(&second);
    moved["TableName"] = json!("ImportedShareOne");
    ok(&router, "UpdateTable", moved).await;
    assert_grant_placement(
        &router,
        "after the imported table's key was changed",
        "ImportedShareOne",
        Some(second.as_str()),
        &keys,
    )
    .await;
    assert_grant_placement(
        &router,
        "the other imported table on the first key",
        "ImportedShareTwo",
        Some(first.as_str()),
        &keys,
    )
    .await;

    // The items go with the table, so the grant of an imported table is retired when that
    // table is deleted — and only its own.
    describe_when_active(&router, "ImportedShareTwo", "ImportedShareTwo").await;
    ok(
        &router,
        "DeleteTable",
        json!({"TableName": "ImportedShareTwo"}),
    )
    .await;
    assert_grant_placement(
        &router,
        "after the imported table was deleted",
        "ImportedShareTwo",
        None,
        &keys,
    )
    .await;
    assert_grant_placement(
        &router,
        "the moved table after the other delete",
        "ImportedShareOne",
        Some(second.as_str()),
        &keys,
    )
    .await;

    // And the grant the surviving table holds is the whole grant the rule states: whose it
    // is, who may retire it, what it permits and which data it permits it for.
    let case = "the grant the imported table still holds";
    let held = for_table(&grants_on(&router, &second, case).await, "ImportedShareOne");
    assert_eq!(
        held.len(),
        1,
        "case {case}: expected exactly one grant on {second}, got {held:?}"
    );
    assert_table_grant(&held[0], &second, "ImportedShareOne", case);
}
