// SPDX-License-Identifier: CC0-1.0

//! The member a point-in-time restore addresses its SOURCE TABLE BY ARN is read as an ARN.
//!
//! One rule, asserted over a table of values rather than over one recorded request:
//!
//! > `RestoreTableToPointInTime$SourceTableArn` carries an ARN alone — "The DynamoDB table
//! > that will be restored. This value is an Amazon Resource Name (ARN)" — so the value is
//! > read as one and refused by the rule it broke as one: a value that does not begin with
//! > `arn:` is no ARN at all and is refused by THAT rule, over the value as the request
//! > spelled it, whatever its length; an ARN this endpoint cannot read as one of its own
//! > table ARNs is refused as the kind of ARN the member takes; and an ARN that does read as
//! > one names the TABLE, so a table the account does not hold is reported as that table.
//!
//! The first clause is what the length the model declares on the member never answers for:
//! no value short enough to break the `@length` minimum can be an ARN, so a caller that sent
//! the empty string (or a bare table name) is told what the member takes rather than how
//! long it has to be. A value that IS spelled as an ARN keeps the bound the model declares:
//! one past the maximum is the validator's own clause, which
//! `length_clause_quotes_the_whole_submitted_value` pins.
//!
//! The rows span what the rule generalises over: how a value fails to be an ARN (empty, a
//! bare name, one character, a resource path, the prefix mis-cased, a value past the member's
//! own maximum), which field of an ARN this endpoint cannot read (a missing field, another
//! service, another Region, another resource type, a table name outside the form a table name
//! takes), and whether the table an ARN that reads cleanly names is one the account holds.
//!
//! Every call goes over the wire (`POST /` with
//! `X-Amz-Target: DynamoDB_20120810.<OperationName>`) through the same `MultiServiceRouter`
//! the emulator's front doors use.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::emulator::{
    call, describe_when_active, emulator, error_code, message, ok, REGION,
};

/// The account id every generated emulator presents.
const ACCOUNT: &str = "000000000000";

/// The ARN this endpoint mints for `table`.
fn table_arn(table: &str) -> String {
    format!("arn:aws:dynamodb:{REGION}:{ACCOUNT}:table/{table}")
}

/// One restore addressing its source by `arn`, with everything else about the request valid.
async fn restore_from(
    router: &MultiServiceRouter,
    arn: &str,
    target: &str,
) -> (u16, Value) {
    call(
        router,
        "RestoreTableToPointInTime",
        json!({"SourceTableArn": arn, "TargetTableName": target,
               "UseLatestRestorableTime": true}),
    )
    .await
}

/// The sentence a value that is no ARN at all is refused with, over the value as the request
/// spelled it — the rule every ARN keeps, stated the same way on every ARN-addressed member
/// of this service.
fn not_an_arn(value: &str) -> String {
    format!("One or more parameter values were invalid: ARNs must start with 'arn:': {value}")
}

#[tokio::test]
async fn a_source_that_is_no_arn_at_all_is_refused_by_that_rule() {
    let router = emulator();
    // Each row is one way a value fails to be an ARN: the empty value the member's declared
    // minimum would otherwise answer for, a bare table name, a single character, a resource
    // path with no ARN around it, the prefix in the wrong case, and values at and past the
    // maximum the member declares (1024, `smithy_query(query="shape",
    // shape="com.amazonaws.dynamodb#TableArn")`), none of which is an ARN either.
    let values = [
        ("the empty value", String::new()),
        ("a bare table name", "Music".to_string()),
        ("one character", "x".to_string()),
        ("a resource path", "table/Music".to_string()),
        ("the prefix mis-cased", format!("ARN:aws:dynamodb:{REGION}:{ACCOUNT}:table/Music")),
        ("a value at the member's maximum", "z".repeat(1024)),
        ("a value past the member's maximum", "z".repeat(1025)),
    ];

    for (case, value) in values {
        let (status, answered) = restore_from(&router, &value, "Restored").await;
        let said = message(&answered);
        assert_eq!(
            (status, error_code(&answered).as_str()),
            (400, "ValidationException"),
            "case {case:?}: expected 400 ValidationException, got {status} with {said:?}"
        );
        assert_eq!(
            said,
            not_an_arn(&value),
            "case {case:?}: expected the ARN rule over the value as sent, got {said:?}"
        );
    }
}

#[tokio::test]
async fn an_arn_this_endpoint_cannot_read_as_a_table_arn_is_refused_as_that_kind_of_arn() {
    let router = emulator();
    // Each row is one field of an ARN this endpoint cannot read a table of its own out of:
    // too few fields, an empty field, another service, another Region, another partition,
    // another resource type, a sub-resource of a table, and a resource name outside the form
    // a table name takes (3..=255 of `[a-zA-Z0-9_.-]`).
    let arns = [
        ("an ARN with too few fields", "arn:aws:dynamodb".to_string()),
        ("an ARN with an empty Region", format!("arn:aws:dynamodb::{ACCOUNT}:table/Music")),
        (
            "another service's ARN",
            format!("arn:aws:kinesis:{REGION}:{ACCOUNT}:stream/Music"),
        ),
        (
            "another Region's table",
            format!("arn:aws:dynamodb:eu-west-1:{ACCOUNT}:table/Music"),
        ),
        (
            "another partition's table",
            format!("arn:aws-cn:dynamodb:{REGION}:{ACCOUNT}:table/Music"),
        ),
        (
            "another resource type",
            format!("arn:aws:dynamodb:{REGION}:{ACCOUNT}:backup/Music"),
        ),
        (
            "a stream of a table",
            format!("{}/stream/2026-01-01T00:00:00.000", table_arn("Music")),
        ),
        ("a table name too short", table_arn("ab")),
        ("a table name too long", table_arn(&"z".repeat(256))),
        ("a table name outside the pattern", table_arn("bad name!")),
    ];

    for (case, arn) in arns {
        let (status, answered) = restore_from(&router, &arn, "Restored").await;
        let said = message(&answered);
        assert_eq!(
            (status, error_code(&answered).as_str()),
            (400, "ValidationException"),
            "case {case:?}: expected 400 ValidationException, got {status} with {said:?}"
        );
        assert_eq!(
            said, "Invalid Request: Invalid TableArn: Invalid Table ARN",
            "case {case:?}: expected the kind of ARN the member takes, got {said:?}"
        );
    }
}

#[tokio::test]
async fn an_arn_that_reads_as_a_table_arn_names_the_table_it_addresses() {
    let router = emulator();
    // An ARN this endpoint reads cleanly addresses the TABLE its resource field names, so a
    // table the account does not hold is reported as that table — over several spellings of
    // the absent name, the longest a table may carry included.
    for name in ["Absent", "abc", "a.table-with_every.class-0", &"z".repeat(255)] {
        let (status, answered) = restore_from(&router, &table_arn(name), "Restored").await;
        let said = message(&answered);
        assert_eq!(
            (status, error_code(&answered).as_str()),
            (400, "TableNotFoundException"),
            "case the ARN of {name:?}: expected 400 TableNotFoundException, got {status} with \
             {said:?}"
        );
        assert_eq!(
            said,
            format!("Table not found: {name}"),
            "case the ARN of {name:?}: expected the table the ARN names, got {said:?}"
        );
    }
}

#[tokio::test]
async fn an_arn_naming_a_restorable_table_restores_it() {
    let router = emulator();
    ok(
        &router,
        "CreateTable",
        json!({
            "TableName": "Source",
            "KeySchema": [{"AttributeName": "pk", "KeyType": "HASH"}],
            "AttributeDefinitions": [{"AttributeName": "pk", "AttributeType": "S"}],
            "BillingMode": "PAY_PER_REQUEST",
        }),
    )
    .await;
    describe_when_active(&router, "the source table", "Source").await;
    ok(
        &router,
        "UpdateContinuousBackups",
        json!({
            "TableName": "Source",
            "PointInTimeRecoverySpecification": {"PointInTimeRecoveryEnabled": true},
        }),
    )
    .await;

    // The same member, carrying an ARN that reads as this endpoint's own table: the restore
    // is served, and the table it produced is readable back through `DescribeTable`.
    let (status, answered) = restore_from(&router, &table_arn("Source"), "Restored").await;
    assert_eq!(
        status, 200,
        "case a restorable source addressed by ARN: expected HTTP 200, got {status} with \
         {answered}"
    );
    assert_eq!(
        answered["TableDescription"]["RestoreSummary"]["SourceTableArn"],
        json!(table_arn("Source")),
        "case a restorable source addressed by ARN: expected the source ARN reported, got \
         {answered}"
    );
    let restored = describe_when_active(&router, "the restored table", "Restored").await;
    assert_eq!(
        restored["TableName"],
        json!("Restored"),
        "case a restorable source addressed by ARN: expected the restored table readable \
         back, got {restored}"
    );
}
