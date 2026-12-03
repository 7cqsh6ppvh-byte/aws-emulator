// SPDX-License-Identifier: CC0-1.0

//! The sentences this service refuses a RESOURCE IDENTIFIER, a pagination TOKEN and the key
//! access insights `IndexName` with.
//!
//! THE RULES pinned here, each asserted over a SET of inputs rather than over one recorded
//! value:
//!
//! 1. A member whose value this service RESOLVES as an ARN of one resource kind (a backup, an
//!    export, a table) is refused `ValidationException` (HTTP 400) with that resolution's own
//!    FIXED sentence — `Invalid Backup ARN`, `Invalid Export ARN`, and `Invalid TableArn:
//!    Invalid Table ARN` for the member that takes a table's ARN alone — whatever way the
//!    value failed: at every length, the `@length` bound the model declares on the member
//!    included, and however the value fails to name a resource of this endpoint. No `<N>
//!    validation error(s) detected: ` envelope, no member path, nothing of the value echoed.
//!    A WELL-FORMED, in-scope ARN naming nothing is the lookup miss each operation models
//!    instead, so the sentence is about the value's FORM and nothing else.
//! 2. The last segment of a backup's ARN is a backup ID — the instant the backup was
//!    requested, a hyphen and a hexadecimal suffix, the form `CreateBackup` mints — so a
//!    value of any other shape names no backup that could ever exist and earns rule 1's
//!    sentence rather than a report that the backup is absent.
//! 3. An import listing's `NextToken` that satisfies the member's own constraints and stands
//!    for no page is refused `Invalid Request: Provided nextToken is invalid: <token>`, naming
//!    the token the request sent; a value outside the member's declared bounds keeps the
//!    validating walk's clause about those bounds (the token a listing MINTS is pinned,
//!    beside the paging it drives, in `tests/all/list_imports.rs`).
//! 4. The two KEY ACCESS INSIGHTS operations state ONE sentence for both ends of the
//!    `IndexName` bound — `IndexName must be at least 3 characters long and at most 255
//!    characters long`, the limits as the model declares them — while a READ that narrows its
//!    result by an index states the walk's clause about the end that was broken, which is the
//!    difference this suite reads back side by side.

use serde_json::{json, Value};

use service_com_amazonaws_dynamodb_dynamodb_20120810::state;

use crate::emulator::{call, emulator, error_code, message, ok, REGION};
use crate::table_items::create_active_table;

/// A table of this endpoint, so a row that addresses a real table differs from its
/// neighbours only in the value under test.
const TABLE: &str = "ArnSentences";

/// Another Region, for the rows whose ARN is well formed and out of this endpoint's scope.
const OTHER_REGION: &str = "eu-west-1";

/// The destination an export request names, which every export row carries unchanged
/// (`ExportTableToPointInTime$S3Bucket` is `@required`).
const BUCKET: &str = "exports";

/// AWS's fixed sentence for a `BackupArn` this endpoint cannot read as a backup ARN.
const INVALID_BACKUP_ARN: &str = "Invalid Backup ARN";

/// The same for an `ExportArn`.
const INVALID_EXPORT_ARN: &str = "Invalid Export ARN";

/// The same for the member that takes a TABLE's ARN alone: the class sentence of the member
/// the ARN was stated in, then the reason.
const INVALID_TABLE_ARN: &str = "Invalid TableArn: Invalid Table ARN";

/// The sentence the key access insights surface states for an `IndexName` outside the bounds
/// the model declares on it (`smithy_query(query="shape",
/// shape="com.amazonaws.dynamodb#IndexName")` gives `@length` 3..255).
const INDEX_NAME_BOUNDS: &str =
    "IndexName must be at least 3 characters long and at most 255 characters long";

/// The operations that address a BACKUP by its ARN.
const BACKUP_ADDRESSED: &[&str] = &["DescribeBackup", "DeleteBackup", "RestoreTableFromBackup"];

/// The operation that addresses an EXPORT by its ARN.
const EXPORT_ADDRESSED: &[&str] = &["DescribeExport"];

/// The operations whose member takes a TABLE's ARN and nothing else.
const TABLE_ARN_ADDRESSED: &[&str] = &["ExportTableToPointInTime", "ListExports", "ListImports"];

/// The two operations that address a table's key access insights.
const INSIGHTS_OPERATIONS: &[&str] = &["UpdateContributorInsights", "DescribeContributorInsights"];

/// One request of `operation` whose addressed value is `value` and whose every other member
/// is one this endpoint serves, so the value under test is the only thing a row varies.
fn addressing(operation: &str, value: &str) -> Value {
    match operation {
        "DescribeBackup" | "DeleteBackup" => json!({"BackupArn": value}),
        "RestoreTableFromBackup" => {
            json!({"TargetTableName": "RestoredFromArn", "BackupArn": value})
        }
        "DescribeExport" => json!({"ExportArn": value}),
        "ExportTableToPointInTime" => {
            json!({"TableArn": value, "S3Bucket": BUCKET, "ClientToken": "arn-sentences"})
        }
        "ListExports" | "ListImports" => json!({"TableArn": value}),
        "UpdateContributorInsights" => {
            json!({"TableName": TABLE, "IndexName": value, "ContributorInsightsAction": "ENABLE"})
        }
        "DescribeContributorInsights" => json!({"TableName": TABLE, "IndexName": value}),
        other => panic!("case {other}: this suite builds no request for that operation"),
    }
}

/// Call `operation`, require 400 `ValidationException`, and answer the message.
async fn refusal(
    router: &smithy_server_runtime::MultiServiceRouter,
    case: &str,
    operation: &str,
    request: Value,
) -> String {
    let (status, body) = call(router, operation, request).await;
    assert_eq!(
        (status, error_code(&body).as_str()),
        (400, "ValidationException"),
        "case {case:?} ({operation}): expected 400 ValidationException, got {status} with {body}"
    );
    message(&body)
}

/// A string of `length` copies of `filler`.
fn filled(filler: char, length: usize) -> String {
    std::iter::repeat_n(filler, length).collect()
}

/// The head of a value, for an assertion message no panic should print a kilobyte of.
fn head_of(value: &str) -> String {
    let head: String = value.chars().take(80).collect();
    if head.len() < value.len() {
        format!("{head}… [{} characters]", value.chars().count())
    } else {
        head
    }
}

// ===========================================================================
// RULE 1. An ARN-addressed member is refused by its resolution's own sentence
// ===========================================================================

#[tokio::test]
async fn an_arn_addressed_member_is_refused_by_its_own_sentence_at_every_length() {
    let router = emulator();

    // Rows differ in the member kind and in the LENGTH of a value that is no ARN at all:
    // below the modelled minimum, the minimum itself, a value inside the bound, the maximum
    // and one past it — every one of them refused by the same sentence
    // (`smithy_query(query="shape", shape="com.amazonaws.dynamodb#BackupArn,
    // com.amazonaws.dynamodb#ExportArn")` gives `@length` 37..1024 for both, and
    // `com.amazonaws.dynamodb#TableArn` 1..1024).
    let cases: [(&str, &[&str], &str, &[usize]); 3] = [
        (
            "a BackupArn",
            BACKUP_ADDRESSED,
            INVALID_BACKUP_ARN,
            &[1, 36, 37, 500, 1024, 1025],
        ),
        (
            "an ExportArn",
            EXPORT_ADDRESSED,
            INVALID_EXPORT_ARN,
            &[1, 36, 37, 500, 1024, 1025],
        ),
        (
            "a TableArn",
            TABLE_ARN_ADDRESSED,
            INVALID_TABLE_ARN,
            &[0, 1, 2, 500, 1024, 1025],
        ),
    ];

    for (member, operations, expected, lengths) in cases {
        for length in lengths {
            let value = filled('z', *length);
            for operation in operations {
                let case = format!("{member} of {length} characters");
                let stated = refusal(&router, &case, operation, addressing(operation, &value)).await;
                assert_eq!(
                    stated, expected,
                    "case {case:?} ({operation}): expected {expected:?}, got {stated:?}"
                );
            }
        }
    }
}

#[tokio::test]
async fn an_arn_that_addresses_nothing_of_this_endpoint_earns_the_same_sentence() {
    let router = emulator();
    create_active_table(&router, TABLE, &[("pk", "HASH", "S")]).await;

    let table = state::table_arn(REGION, TABLE);
    let elsewhere = state::table_arn(OTHER_REGION, TABLE);
    // Rows differ in HOW a value inside the member's declared bound fails to name the
    // resource kind the member takes: a bare name, an ARN of another service, an ARN of
    // another Region, an ARN naming another kind of resource of this table, and an ARN whose
    // resource field carries no path at all.
    let rows: [(&str, &[&str], &str, Vec<String>); 3] = [
        (
            "a BackupArn",
            BACKUP_ADDRESSED,
            INVALID_BACKUP_ARN,
            vec![
                TABLE.to_string(),
                table.clone(),
                format!("{table}/backup/"),
                format!("{elsewhere}/backup/01700000000000-abcdef12"),
                format!("{}/backup/01700000000000-abcdef12", engine::emulator_arn("s3", REGION, TABLE)),
                format!("{table}/export/01700000000000-abcdef12"),
            ],
        ),
        (
            "an ExportArn",
            EXPORT_ADDRESSED,
            INVALID_EXPORT_ARN,
            vec![
                filled('e', 40),
                table.clone(),
                format!("{table}/export/"),
                format!("{elsewhere}/export/01700000000000-abcdef12"),
                format!("{}/export/01700000000000-abcdef12", engine::emulator_arn("s3", REGION, TABLE)),
                format!("{table}/backup/01700000000000-abcdef12"),
            ],
        ),
        (
            "a TableArn",
            TABLE_ARN_ADDRESSED,
            INVALID_TABLE_ARN,
            vec![
                TABLE.to_string(),
                engine::emulator_arn("s3", REGION, TABLE),
                elsewhere.clone(),
                format!("{table}/index/ByPart"),
                format!("{table}/stream/2026-01-01T00:00:00.000"),
                format!(
                    "arn:aws:dynamodb:{REGION}:{}:{TABLE}",
                    engine::emulator_account_id()
                ),
            ],
        ),
    ];

    for (member, operations, expected, values) in rows {
        for value in values {
            for operation in operations {
                let case = format!("{member} spelled {}", head_of(&value));
                let stated = refusal(&router, &case, operation, addressing(operation, &value)).await;
                assert_eq!(
                    stated, expected,
                    "case {case:?} ({operation}): expected {expected:?}, got {stated:?}"
                );
            }
        }
    }
}

#[tokio::test]
async fn a_well_formed_arn_naming_nothing_is_the_lookup_miss_rather_than_the_sentence() {
    let router = emulator();
    create_active_table(&router, TABLE, &[("pk", "HASH", "S")]).await;

    let table = state::table_arn(REGION, TABLE);
    // Rows differ in the member kind: each value is an ARN of this endpoint naming a
    // resource of the right kind that was never catalogued, which is the miss the operation
    // models rather than an input failure.
    let cases: [(&str, &[&str], String, &str); 3] = [
        (
            "a backup that was never taken",
            BACKUP_ADDRESSED,
            format!("{table}/backup/01700000000000-abcdef12"),
            "BackupNotFoundException",
        ),
        (
            "an export that was never started",
            EXPORT_ADDRESSED,
            format!("{table}/export/01700000000000-abcdef12"),
            "ExportNotFoundException",
        ),
        (
            "a table this endpoint does not hold",
            &["ExportTableToPointInTime"],
            state::table_arn(REGION, "NeverCreated"),
            "TableNotFoundException",
        ),
    ];

    for (case, operations, value, expected) in cases {
        for operation in operations {
            let (status, body) = call(&router, operation, addressing(operation, &value)).await;
            assert_eq!(
                (status, error_code(&body).as_str()),
                (400, expected),
                "case {case:?} ({operation}): expected 400 {expected}, got {status} with {body}"
            );
        }
    }
}

// ===========================================================================
// RULE 2. A backup ARN's last segment is a backup id
// ===========================================================================

#[tokio::test]
async fn a_backup_arn_whose_last_segment_is_no_backup_id_is_refused_as_the_arn_it_is_not() {
    let router = emulator();
    create_active_table(&router, TABLE, &[("pk", "HASH", "S")]).await;
    let table = state::table_arn(REGION, TABLE);

    // Rows differ in how the last segment fails to be a backup id — the instant the backup
    // was requested, a hyphen, and the hexadecimal suffix `CreateBackup` mints: no
    // separator at all (whatever its length), neither half present, a non-decimal instant,
    // and a non-hexadecimal suffix.
    for segment in [
        filled('0', 70),
        filled('0', 14),
        "abcdef12".to_string(),
        "01700000000000".to_string(),
        "01700000000000-".to_string(),
        "-abcdef12".to_string(),
        "0170000000000x-abcdef12".to_string(),
        "01700000000000-abcdefgh".to_string(),
        "01700000000000-abcdef12-extra".to_string(),
    ] {
        let value = format!("{table}/backup/{segment}");
        for operation in BACKUP_ADDRESSED {
            let case = format!("a backup segment spelled {}", head_of(&segment));
            let stated = refusal(&router, &case, operation, addressing(operation, &value)).await;
            assert_eq!(
                stated, INVALID_BACKUP_ARN,
                "case {case:?} ({operation}): expected {INVALID_BACKUP_ARN:?}, got {stated:?}"
            );
        }
    }

    // Rows that DO take that form name a backup that could exist, so each is the lookup
    // miss instead — including the shorter instant AWS's own documented example carries
    // (`arn:aws:dynamodb:us-east-1:<account>:table/<table>/backup/01489602797149-73d8d5bc`).
    for segment in ["01700000000000-abcdef12", "1489602797149-73d8d5bc", "0-a"] {
        let value = format!("{table}/backup/{segment}");
        for operation in BACKUP_ADDRESSED {
            let (status, body) = call(&router, operation, addressing(operation, &value)).await;
            assert_eq!(
                (status, error_code(&body).as_str()),
                (400, "BackupNotFoundException"),
                "case a backup id {segment:?} ({operation}): expected the lookup miss, got \
                 {status} with {body}"
            );
        }
    }
}

#[tokio::test]
async fn the_arn_a_backup_is_catalogued_under_is_one_its_readers_accept() {
    let router = emulator();
    create_active_table(&router, TABLE, &[("pk", "HASH", "S")]).await;

    // The form the rule above admits is the form this service MINTS: a backup taken through
    // the API is read back through its own ARN, so the check cannot refuse what the
    // catalogue holds.
    let created = ok(
        &router,
        "CreateBackup",
        json!({"TableName": TABLE, "BackupName": "nightly"}),
    )
    .await;
    let arn = created["BackupDetails"]["BackupArn"]
        .as_str()
        .unwrap_or_else(|| panic!("the create reports the minted ARN, got {created}"))
        .to_string();
    let described = ok(&router, "DescribeBackup", json!({"BackupArn": &arn})).await;
    assert_eq!(
        described["BackupDescription"]["BackupDetails"]["BackupArn"]
            .as_str()
            .unwrap_or_default(),
        arn,
        "case a catalogued backup: the read reports the ARN it was addressed by, got {described}"
    );
}

// ===========================================================================
// RULE 3. A pagination token that stands for no page names itself
// ===========================================================================

#[tokio::test]
async fn an_import_listings_undecodable_token_is_refused_with_the_token_it_refused() {
    let router = emulator();

    // Rows differ in the token: every one satisfies the member's own constraints
    // (`smithy_query(query="operation", operation="ListImports")` gives `NextToken` target
    // `ImportNextToken`, `@length` 112..1024, pattern `^([0-9a-f]{16})+$`) and none of them
    // stands for a page — all-zero padding, bytes that are no text, and the longest token
    // the member admits.
    for token in [
        filled('0', 112),
        "0123456789abcdef".repeat(7),
        "ff".repeat(56),
        "0123456789abcdef".repeat(64),
    ] {
        let case = format!("a {}-character token", token.len());
        let stated = refusal(
            &router,
            &case,
            "ListImports",
            json!({"NextToken": token.clone()}),
        )
        .await;
        assert_eq!(
            stated,
            format!("Invalid Request: Provided nextToken is invalid: {token}"),
            "case {case:?}: expected the sentence naming the token, got {stated:?}"
        );
    }

    // A value OUTSIDE the member's declared bounds is refused by those bounds instead: the
    // sentence above is about a token the member admits and this operation did not mint.
    let short = filled('0', 96);
    let stated = refusal(
        &router,
        "a token under the member's floor",
        "ListImports",
        json!({"NextToken": short.clone()}),
    )
    .await;
    assert_eq!(
        stated,
        format!(
            "1 validation error detected: Value '{short}' at 'nextToken' failed to satisfy \
             constraint: Member must have length greater than or equal to 112"
        ),
        "case a token under the member's floor: expected the bound's own clause, got {stated:?}"
    );
}

// ===========================================================================
// RULE 4. The key access insights IndexName bound is one sentence
// ===========================================================================

#[tokio::test]
async fn an_index_name_outside_its_bounds_is_refused_by_one_sentence_covering_both() {
    let router = emulator();
    create_active_table(&router, TABLE, &[("pk", "HASH", "S")]).await;

    // Rows differ in the length of the name and in the end of the bound it breaks: well
    // below the minimum, one below it, one past the maximum, and far past it.
    for length in [1, 2, 256, 1024] {
        let name = filled('g', length);
        for operation in INSIGHTS_OPERATIONS {
            let case = format!("an IndexName of {length} characters");
            let stated = refusal(&router, &case, operation, addressing(operation, &name)).await;
            assert_eq!(
                stated, INDEX_NAME_BOUNDS,
                "case {case:?} ({operation}): expected {INDEX_NAME_BOUNDS:?}, got {stated:?}"
            );
        }
    }

    // A name INSIDE the bound is not refused by that sentence at either end of it: the
    // request is answered about the index it names instead.
    for length in [3, 255] {
        let name = filled('g', length);
        for operation in INSIGHTS_OPERATIONS {
            let (status, body) = call(&router, operation, addressing(operation, &name)).await;
            assert_ne!(
                message(&body),
                INDEX_NAME_BOUNDS,
                "case an IndexName of {length} characters ({operation}): a name inside the \
                 bound is not refused by the bound, got {status} with {body}"
            );
        }
    }

    // The same member name under the same trait on a READ that narrows its result by an
    // index keeps the validating walk's own clause about the end that was broken, which is
    // the difference this row reads back beside the sentence above.
    let stated = refusal(
        &router,
        "an IndexName under the bound on a keyed read",
        "Query",
        json!({"TableName": TABLE, "IndexName": "ab", "KeyConditionExpression": "pk = :p",
               "ExpressionAttributeValues": {":p": {"S": "a"}}}),
    )
    .await;
    assert_eq!(
        stated,
        "1 validation error detected: Value at 'IndexName' failed to satisfy constraint: \
         Member must have length greater than or equal to 3",
        "case an IndexName under the bound on a keyed read: expected the walk's clause, got \
         {stated:?}"
    );
}
