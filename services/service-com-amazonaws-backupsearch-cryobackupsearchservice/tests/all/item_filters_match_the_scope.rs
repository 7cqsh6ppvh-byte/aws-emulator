// SPDX-License-Identifier: CC0-1.0

//! How `StartSearchJob`'s `ItemFilters` and its `SearchScope` have to agree, driven over
//! HTTP exactly as a client drives it: `StartSearchJob`, then `ListSearchJobs` to show a
//! refused call left nothing behind and `GetSearchJob` to show an accepted one kept what it
//! was sent.
//!
//! The rule under test: `ItemFilters` holds one filter list per item type and
//! "Contains either EBSItemFilters or S3ItemFilters", while a `SearchScope` names exactly
//! one `BackupResourceTypes` value — so the scope's resource type decides which of the two
//! lists the search can filter with, and a request carrying item filters but none for the
//! type its scope names is refused as invalid input (HTTP 400 `ValidationException`) and
//! starts no search job.
//!
//! Every assertion is made over a TABLE whose rows differ in what the rule generalises
//! over — which resource type the scope names, which filter list the request carries, which
//! property inside that list is filtered on, how many filter objects it holds, and the
//! signing region — so neither direction of the mismatch is a special case.
//!
//! The HTTP harness (`emulator`, `call`, `Answer`) and the seeding helpers are the
//! search-job suite's: every suite drives the same emulator the same way.

use serde_json::{json, Value};

use crate::search_jobs::{call, emulator};

/// The values `BackupResourceTypes` admits, as the model's `ResourceType` enum spells them
/// (`smithy_query(query="shape", shape="ResourceTypeList")`). Written out here rather than
/// read off the implementation, so a row's expectation is the model's and not the code's.
const S3: &str = "S3";

/// See [`S3`].
const EBS: &str = "EBS";

/// The `ItemFilters` members, as that shape spells them
/// (`smithy_query(query="shape", shape="ItemFilters")`).
const S3_ITEM_FILTERS: &str = "S3ItemFilters";

/// See [`S3_ITEM_FILTERS`].
const EBS_ITEM_FILTERS: &str = "EBSItemFilters";

/// The region most calls in this suite are signed for.
const REGION: &str = "us-west-2";

/// One row of the mismatch table: the scope's resource type, the `ItemFilters` the request
/// carries, and the `ItemFilters` member the refusal names as missing.
struct Mismatch {
    case: &'static str,
    region: &'static str,
    resource_type: &'static str,
    filters: Value,
    missing_member: &'static str,
}

fn mismatched_rows() -> Vec<Mismatch> {
    vec![
        Mismatch {
            case: "an S3 scope filtered on an EBS file path",
            region: REGION,
            resource_type: S3,
            filters: json!({"EBSItemFilters": [{
                "FilePaths": [{"Value": "invoices/", "Operator": "BEGINS_WITH"}]
            }]}),
            missing_member: S3_ITEM_FILTERS,
        },
        Mismatch {
            case: "an S3 scope filtered on an EBS size, over two filter objects",
            region: "eu-west-1",
            resource_type: S3,
            filters: json!({"EBSItemFilters": [
                {"Sizes": [{"Value": 1024, "Operator": "GREATER_THAN_EQUAL_TO"}]},
                {"LastModificationTimes": [{"Value": 1_760_000_000}]}
            ]}),
            missing_member: S3_ITEM_FILTERS,
        },
        Mismatch {
            case: "an S3 scope carrying an EBS list beside an EMPTY S3 list",
            region: REGION,
            resource_type: S3,
            filters: json!({
                "S3ItemFilters": [],
                "EBSItemFilters": [{
                    "FilePaths": [{"Value": "/var/log/syslog"}]
                }]
            }),
            missing_member: S3_ITEM_FILTERS,
        },
        Mismatch {
            case: "an EBS scope filtered on an S3 object key",
            region: REGION,
            resource_type: EBS,
            filters: json!({"S3ItemFilters": [{
                "ObjectKeys": [{"Value": "reports/", "Operator": "BEGINS_WITH"}]
            }]}),
            missing_member: EBS_ITEM_FILTERS,
        },
        Mismatch {
            case: "an EBS scope filtered on an S3 ETag, in a third region",
            region: "ap-southeast-2",
            resource_type: EBS,
            filters: json!({"S3ItemFilters": [{
                "ETags": [{"Value": "d41d8cd98f00b204e9800998ecf8427e"}]
            }]}),
            missing_member: EBS_ITEM_FILTERS,
        },
    ]
}

#[tokio::test]
async fn item_filters_for_another_resource_type_are_refused_and_create_nothing() {
    let emulator = emulator();
    for row in mismatched_rows() {
        let answer = call(
            &emulator,
            row.region,
            "PUT",
            "/search-jobs",
            Some(json!({
                "Name": "mismatched-filters",
                "SearchScope": {"BackupResourceTypes": [row.resource_type]},
                "ItemFilters": row.filters
            })),
        )
        .await;
        assert_eq!(
            answer.status, 400,
            "case {:?}: filters for the other resource type are refused, got {} ({:?})",
            row.case, answer.status, answer.body
        );
        assert_eq!(
            answer.error_code.as_deref(),
            Some("ValidationException"),
            "case {:?}: the refusal carries ValidationException, got {:?}",
            row.case,
            answer.error_code
        );
        assert_eq!(
            answer.string("message"),
            format!(
                "Invalid ItemFilters. {} resource type specified but no {} provided",
                row.resource_type, row.missing_member
            ),
            "case {:?}: the refusal names the scope's resource type and the missing member, got {:?}",
            row.case,
            answer.get("message")
        );
    }

    // Nothing any of those calls asked for was created: the cross-check is taken before a
    // job is minted, so a later caller's listing is the one it was.
    let listed = call(&emulator, REGION, "GET", "/search-jobs", None).await;
    assert_eq!(
        listed.get("SearchJobs").as_array().map(Vec::len),
        Some(0),
        "a refused StartSearchJob creates nothing, got {:?}",
        listed.body
    );
}

/// One row of the accepted table: a scope and the `ItemFilters` member it admits, or no
/// `ItemFilters` at all.
struct Accepted {
    case: &'static str,
    resource_type: &'static str,
    filters: Option<Value>,
}

fn accepted_rows() -> Vec<Accepted> {
    vec![
        Accepted {
            case: "an S3 scope filtered on an object key, the same filter as the refused row",
            resource_type: S3,
            filters: Some(json!({"S3ItemFilters": [{
                "ObjectKeys": [{"Value": "invoices/", "Operator": "BEGINS_WITH"}]
            }]})),
        },
        Accepted {
            case: "an EBS scope filtered on a file path",
            resource_type: EBS,
            filters: Some(json!({"EBSItemFilters": [{
                "FilePaths": [{"Value": "/var/log/", "Operator": "BEGINS_WITH"}]
            }]})),
        },
        Accepted {
            case: "an S3 scope carrying ItemFilters holding no filter at all",
            resource_type: S3,
            filters: Some(json!({})),
        },
        Accepted {
            case: "an EBS scope carrying both lists, with its own holding a filter",
            resource_type: EBS,
            filters: Some(json!({
                "S3ItemFilters": [{"ObjectKeys": [{"Value": "reports/", "Operator": "EQUALS_TO"}]}],
                "EBSItemFilters": [{"FilePaths": [{"Value": "/etc/hosts", "Operator": "EQUALS_TO"}]}]
            })),
        },
        Accepted {
            case: "an S3 scope carrying both lists, both empty",
            resource_type: S3,
            filters: Some(json!({"S3ItemFilters": [], "EBSItemFilters": []})),
        },
        Accepted {
            case: "an S3 scope carrying no ItemFilters member",
            resource_type: S3,
            filters: None,
        },
        Accepted {
            case: "an EBS scope carrying no ItemFilters member",
            resource_type: EBS,
            filters: None,
        },
    ]
}

#[tokio::test]
async fn item_filters_the_scope_admits_are_accepted_and_kept_as_sent() {
    let emulator = emulator();
    for row in accepted_rows() {
        let mut body = json!({
            "Name": "matched-filters",
            "SearchScope": {"BackupResourceTypes": [row.resource_type]}
        });
        if let Some(filters) = row.filters.clone() {
            body["ItemFilters"] = filters;
        }
        let started = call(&emulator, REGION, "PUT", "/search-jobs", Some(body)).await;
        assert_eq!(
            started.status, 200,
            "case {:?}: filters the scope admits are accepted, got {} ({:?})",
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
        // `ItemFilters` is `@required` on `GetSearchJob`'s output, so a job started with
        // none reports an object holding no filter.
        let expected = row.filters.unwrap_or_else(|| json!({}));
        assert_eq!(
            fetched.get("ItemFilters"),
            &expected,
            "case {:?}: the stored filters are the submitted ones, got {:?}",
            row.case,
            fetched.get("ItemFilters")
        );
    }
}
