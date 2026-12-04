// SPDX-License-Identifier: CC0-1.0

//! What a `@length` violation on a LIST member quotes as the rejected value, driven over
//! HTTP exactly as a client drives it: `StartSearchJob`, the one operation of this service
//! whose input declares a bounded collection member.
//!
//! The rule under test: a constraint refusal states the value it rejected, and for a list
//! member that value is the WHOLE submitted list, quoted inside square brackets with its
//! elements comma-and-space separated — a list of strings as those strings, a list of
//! structures as `<ShapeName>(<member>=<value>, …)` — never a summary of how many elements
//! it held, which is no value any caller sent.
//!
//! Every assertion is made over a TABLE whose rows differ in what the rule generalises
//! over — which list member is out of bounds, whether its elements are scalars or
//! structures, whether the member sits at the top of the input or inside a nested
//! structure, which end of the declared range was broken, and the signing region — and the
//! legal neighbour at each published bound is asserted accepted, so the quoting cannot be
//! bought by refusing more.
//!
//! The HTTP harness (`emulator`, `call`, `Answer`) is the search-job suite's: every suite
//! drives the same emulator the same way.

use serde_json::{json, Value};

use crate::search_jobs::{call, emulator};

/// The region every call in this suite is signed for, except the row that varies it.
const REGION: &str = "us-west-2";

/// A recovery-point ARN, as `RecoveryPointArnList`'s element (`RecoveryPoint`, an
/// `@arnReference` to `AWS::Backup::RecoveryPoint`) is spelled.
fn backup_arn(index: usize) -> String {
    format!("arn:aws:backup:{REGION}:000000000000:recovery-point:rp-{index:04}")
}

/// A source-resource ARN, as `ResourceArnList`'s element (a plain string) is spelled.
fn source_arn(index: usize) -> String {
    format!("arn:aws:s3:::bucket-{index:04}")
}

/// One `StringCondition` as the request carries it.
fn string_condition(index: usize) -> Value {
    json!({"Value": format!("prefix-{index:02}/"), "Operator": "BEGINS_WITH"})
}

/// The same `StringCondition` as a clause quotes it: the shape name, then every member the
/// request set, in the order the shape declares them
/// (`smithy_query(query="shape", shape="StringCondition")`).
fn rendered_string_condition(index: usize) -> String {
    format!("StringCondition(value=prefix-{index:02}/, operator=BEGINS_WITH)")
}

/// One `LongCondition` as the request carries it.
fn long_condition(index: usize) -> Value {
    json!({"Value": index, "Operator": "GREATER_THAN_EQUAL_TO"})
}

/// The same `LongCondition` as a clause quotes it.
fn rendered_long_condition(index: usize) -> String {
    format!("LongCondition(value={index}, operator=GREATER_THAN_EQUAL_TO)")
}

/// One row of the refusal table: the body to send, the member path the clause names, the
/// requirement it states and the elements it has to quote.
struct OverBound {
    case: &'static str,
    region: &'static str,
    body: Value,
    path: &'static str,
    requirement: &'static str,
    elements: Vec<String>,
}

/// The maxima and minima the model declares for the lists below, each named with the shape
/// that declares it (`smithy_query(query="shape",
/// shape="RecoveryPointArnList,ResourceArnList,ResourceTypeList,StringConditionList,LongConditionList,S3ItemFilters")`):
/// `RecoveryPointArnList`/`ResourceArnList` `@length 0..50`, `ResourceTypeList`
/// `@length 1..1`, `StringConditionList`/`LongConditionList` `@length 1..10`,
/// `S3ItemFilters`/`EBSItemFilters` `@length 0..10`.
const ARN_LIST_MAXIMUM: usize = 50;

/// See [`ARN_LIST_MAXIMUM`].
const CONDITION_LIST_MAXIMUM: usize = 10;

fn over_bound_rows() -> Vec<OverBound> {
    let arns: Vec<String> = (0..=ARN_LIST_MAXIMUM).map(backup_arn).collect();
    let sources: Vec<String> = (0..=ARN_LIST_MAXIMUM).map(source_arn).collect();
    let keys: Vec<Value> = (0..=CONDITION_LIST_MAXIMUM).map(string_condition).collect();
    let sizes: Vec<Value> = (0..=CONDITION_LIST_MAXIMUM).map(long_condition).collect();
    vec![
        OverBound {
            case: "one recovery-point ARN past the scope's ARN-list maximum",
            region: REGION,
            body: json!({
                "Name": "over-the-arn-bound",
                "SearchScope": {"BackupResourceTypes": ["S3"], "BackupResourceArns": arns}
            }),
            path: "searchScope.backupResourceArns",
            requirement: "less than or equal to 50",
            elements: (0..=ARN_LIST_MAXIMUM).map(backup_arn).collect(),
        },
        OverBound {
            case: "one source-resource ARN past the same maximum, in another region",
            region: "eu-west-1",
            body: json!({
                "SearchScope": {"BackupResourceTypes": ["EBS"], "SourceResourceArns": sources}
            }),
            path: "searchScope.sourceResourceArns",
            requirement: "less than or equal to 50",
            elements: (0..=ARN_LIST_MAXIMUM).map(source_arn).collect(),
        },
        OverBound {
            case: "two resource types where the scope admits exactly one",
            region: REGION,
            body: json!({"SearchScope": {"BackupResourceTypes": ["S3", "EBS"]}}),
            path: "searchScope.backupResourceTypes",
            requirement: "less than or equal to 1",
            elements: vec!["S3".to_string(), "EBS".to_string()],
        },
        OverBound {
            case: "one ObjectKeys condition past the condition-list maximum",
            region: REGION,
            body: json!({
                "SearchScope": {"BackupResourceTypes": ["S3"]},
                "ItemFilters": {"S3ItemFilters": [{"ObjectKeys": keys.clone()}]}
            }),
            path: "itemFilters.s3ItemFilters.1.member.objectKeys",
            requirement: "less than or equal to 10",
            elements: (0..=CONDITION_LIST_MAXIMUM)
                .map(rendered_string_condition)
                .collect(),
        },
        OverBound {
            case: "one Sizes condition past the same maximum, on a long-valued condition list",
            region: "ap-southeast-2",
            body: json!({
                "SearchScope": {"BackupResourceTypes": ["S3"]},
                "ItemFilters": {"S3ItemFilters": [{"ObjectKeys": [string_condition(0)], "Sizes": sizes}]}
            }),
            path: "itemFilters.s3ItemFilters.1.member.sizes",
            requirement: "less than or equal to 10",
            elements: (0..=CONDITION_LIST_MAXIMUM)
                .map(rendered_long_condition)
                .collect(),
        },
        OverBound {
            case: "one FilePaths condition past the same maximum, on the EBS filter list",
            region: REGION,
            body: json!({
                "SearchScope": {"BackupResourceTypes": ["EBS"]},
                "ItemFilters": {"EBSItemFilters": [{"FilePaths": keys}]}
            }),
            // The member path is the framework's own rendering of the member name, which
            // lowercases its first character only: `EBSItemFilters` -> `eBSItemFilters`.
            // This suite asserts the VALUE half of the clause; the path is unchanged by it.
            path: "itemFilters.eBSItemFilters.1.member.filePaths",
            requirement: "less than or equal to 10",
            elements: (0..=CONDITION_LIST_MAXIMUM)
                .map(rendered_string_condition)
                .collect(),
        },
        OverBound {
            case: "an EMPTY ObjectKeys list, which is one element short of the minimum",
            region: REGION,
            body: json!({
                "SearchScope": {"BackupResourceTypes": ["S3"]},
                "ItemFilters": {"S3ItemFilters": [{"ObjectKeys": []}]}
            }),
            path: "itemFilters.s3ItemFilters.1.member.objectKeys",
            requirement: "greater than or equal to 1",
            elements: Vec::new(),
        },
        OverBound {
            case: "an EMPTY resource-type list, which is one element short of the minimum",
            region: "eu-west-1",
            body: json!({"SearchScope": {"BackupResourceTypes": []}}),
            path: "searchScope.backupResourceTypes",
            requirement: "greater than or equal to 1",
            elements: Vec::new(),
        },
    ]
}

#[tokio::test]
async fn a_length_violation_on_a_list_quotes_the_whole_submitted_list() {
    let emulator = emulator();
    for row in over_bound_rows() {
        let answer = call(&emulator, row.region, "PUT", "/search-jobs", Some(row.body)).await;
        assert_eq!(
            answer.status, 400,
            "case {:?}: a list outside its declared bound is refused, got {} ({:?})",
            row.case, answer.status, answer.body
        );
        assert_eq!(
            answer.error_code.as_deref(),
            Some("ValidationException"),
            "case {:?}: the refusal carries ValidationException, got {:?}",
            row.case,
            answer.error_code
        );
        let expected = format!(
            "1 validation error detected: Value '[{}]' at '{}' failed to satisfy constraint: \
             Member must have length {}",
            row.elements.join(", "),
            row.path,
            row.requirement
        );
        assert_eq!(
            answer.string("message"),
            expected,
            "case {:?}: the clause quotes the whole submitted list, got {:?}",
            row.case,
            answer.get("message")
        );
    }
}

#[tokio::test]
async fn a_refused_list_leaves_no_search_job_behind() {
    // The refusal is taken before anything is minted, so the store a later caller reads is
    // the one it was: the listing stays empty however many refused calls were made.
    let emulator = emulator();
    for row in over_bound_rows() {
        let answer = call(&emulator, row.region, "PUT", "/search-jobs", Some(row.body)).await;
        assert_eq!(
            answer.status, 400,
            "case {:?}: a list outside its declared bound is refused, got {} ({:?})",
            row.case, answer.status, answer.body
        );
    }
    let listed = call(&emulator, REGION, "GET", "/search-jobs", None).await;
    assert_eq!(
        listed.get("SearchJobs").as_array().map(Vec::len),
        Some(0),
        "a refused StartSearchJob creates nothing, got {:?}",
        listed.body
    );
}

/// One row of the accepted table: a body whose lists sit exactly ON a published bound.
struct OnBound {
    case: &'static str,
    body: Value,
}

fn on_bound_rows() -> Vec<OnBound> {
    let arns: Vec<String> = (0..ARN_LIST_MAXIMUM).map(backup_arn).collect();
    let sources: Vec<String> = (0..ARN_LIST_MAXIMUM).map(source_arn).collect();
    let keys: Vec<Value> = (0..CONDITION_LIST_MAXIMUM).map(string_condition).collect();
    vec![
        OnBound {
            case: "exactly the maximum number of recovery-point ARNs",
            body: json!({
                "Name": "on-the-arn-bound",
                "SearchScope": {"BackupResourceTypes": ["S3"], "BackupResourceArns": arns}
            }),
        },
        OnBound {
            case: "exactly the maximum number of source-resource ARNs",
            body: json!({
                "SearchScope": {"BackupResourceTypes": ["S3"], "SourceResourceArns": sources}
            }),
        },
        OnBound {
            case: "an empty ARN list, which is the minimum that list declares",
            body: json!({
                "SearchScope": {"BackupResourceTypes": ["S3"], "BackupResourceArns": []}
            }),
        },
        OnBound {
            case: "exactly the maximum number of ObjectKeys conditions",
            body: json!({
                "SearchScope": {"BackupResourceTypes": ["S3"]},
                "ItemFilters": {"S3ItemFilters": [{"ObjectKeys": keys}]}
            }),
        },
        OnBound {
            case: "exactly one resource type, which is both bounds of that list",
            body: json!({"SearchScope": {"BackupResourceTypes": ["EBS"]}}),
        },
    ]
}

#[tokio::test]
async fn a_list_on_its_published_bound_is_still_accepted_and_kept() {
    let emulator = emulator();
    for row in on_bound_rows() {
        let started = call(
            &emulator,
            REGION,
            "PUT",
            "/search-jobs",
            Some(row.body.clone()),
        )
        .await;
        assert_eq!(
            started.status, 200,
            "case {:?}: a list on its published bound is accepted, got {} ({:?})",
            row.case, started.status, started.body
        );
        let identifier = started.string("SearchJobIdentifier");
        let fetched = call(
            &emulator,
            REGION,
            "GET",
            &format!("/search-jobs/{identifier}"),
            None,
        )
        .await;
        assert_eq!(
            fetched.status, 200,
            "case {:?}: the accepted job reads back, got {} ({:?})",
            row.case, fetched.status, fetched.body
        );
        assert_eq!(
            fetched.get("SearchScope"),
            &row.body["SearchScope"],
            "case {:?}: the stored scope is the submitted one, got {:?}",
            row.case,
            fetched.get("SearchScope")
        );
    }
}
