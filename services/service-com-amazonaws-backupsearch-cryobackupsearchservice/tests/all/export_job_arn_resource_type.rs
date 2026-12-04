// SPDX-License-Identifier: CC0-1.0

//! The ARN an export job is addressed by, driven over HTTP exactly as a client drives it:
//! `StartSearchResultExportJob`, then `GetSearchResultExportJob` and
//! `ListSearchResultExportJobs` to show the same value is reported everywhere, and
//! `TagResource` / `ListTagsForResource` to show that value is the handle the tag APIs
//! take.
//!
//! The rule under test: every resource this service mints is addressed by
//! `arn:aws:backup-search:<region>:<account-id>:<resource type>/<identifier>`, where the
//! resource type is the one the service publishes for that kind of record — `search-job`
//! for a search job and `search-export-job` for an export job — the region and account
//! come from the request's own credential scope and the emulator's account, and the
//! trailing segment is the identifier the call minted. The ARN is the handle the tag APIs
//! resolve a record by, so the value a create reports is the value they accept.
//!
//! Every assertion is made over a TABLE whose rows differ in what the rule generalises over
//! — the signing region, the status the exported search job settled to, and whether the
//! export carried a destination prefix — rather than over the one request a recording used.
//!
//! The HTTP harness and the exportable-search-job helper are the search-job and export-job
//! suites': every suite drives the same emulator the same way.

use serde_json::{json, Value};

use crate::export_jobs::{settled_search_job, Settled};
use crate::search_jobs::{call, create_bucket, emulator_with_engine, percent_encode};

/// The resource type an export job's ARN carries, as the service's recordings spell it.
/// Written out here rather than read off the implementation, so the suite would fail
/// against a service that spelled it any other way.
const EXPORT_JOB_RESOURCE: &str = "search-export-job";

/// The resource type a SEARCH job's ARN carries, the sibling the rule is read against.
const SEARCH_JOB_RESOURCE: &str = "search-job";

/// One row of the ARN table: the region the calls are signed for, the status the exported
/// search job settled to, and the export specification sent.
struct ArnCase {
    case: &'static str,
    region: &'static str,
    settled: Settled,
    specification: Value,
}

fn arn_cases() -> Vec<ArnCase> {
    vec![
        ArnCase {
            case: "a completed job exported to a bucket, us-west-2",
            region: "us-west-2",
            settled: Settled::Completed,
            specification: json!({
                "s3ExportSpecification": {"DestinationBucket": "arn-exports"}
            }),
        },
        ArnCase {
            case: "a stopped job exported under a prefix, eu-west-1",
            region: "eu-west-1",
            settled: Settled::Stopped,
            specification: json!({
                "s3ExportSpecification": {
                    "DestinationBucket": "arn-exports",
                    "DestinationPrefix": "results/"
                }
            }),
        },
        ArnCase {
            case: "a completed job exported under a nested prefix, ap-southeast-2",
            region: "ap-southeast-2",
            settled: Settled::Completed,
            specification: json!({
                "s3ExportSpecification": {
                    "DestinationBucket": "arn-exports",
                    "DestinationPrefix": "exports/2026/"
                }
            }),
        },
    ]
}

/// The ARN this service publishes for the record `resource_type` names, in `region`, with
/// `identifier` as its trailing segment.
fn expected_arn(resource_type: &str, region: &str, identifier: &str) -> String {
    format!(
        "arn:aws:backup-search:{region}:{}:{resource_type}/{identifier}",
        engine::emulator_account_id()
    )
}

#[tokio::test]
async fn an_export_jobs_arn_carries_the_published_export_resource_type_everywhere() {
    for row in arn_cases() {
        let (emulator, engine) = emulator_with_engine();
        create_bucket(&emulator, row.region, "arn-exports").await;
        let (search_identifier, search_arn) =
            settled_search_job(&emulator, &engine, row.region, row.case, row.settled).await;

        // The search job's own ARN is the sibling the rule is read against: both resources
        // of this service are addressed the same way, differing only in the resource type.
        assert_eq!(
            search_arn,
            expected_arn(SEARCH_JOB_RESOURCE, row.region, &search_identifier),
            "case {:?}: the search job's ARN carries the search-job resource type",
            row.case
        );

        let started = call(
            &emulator,
            row.region,
            "PUT",
            "/export-search-jobs",
            Some(json!({
                "SearchJobIdentifier": search_identifier,
                "ExportSpecification": row.specification,
                "Tags": {"owner": "arn-suite"}
            })),
        )
        .await;
        assert_eq!(
            started.status, 200,
            "case {:?}: StartSearchResultExportJob must be accepted, got {} ({:?})",
            row.case, started.status, started.body
        );
        let identifier = started.string("ExportJobIdentifier");
        let arn = expected_arn(EXPORT_JOB_RESOURCE, row.region, &identifier);
        assert_eq!(
            started.string("ExportJobArn"),
            arn,
            "case {:?}: the minted ARN carries the export-job resource type, got {:?}",
            row.case,
            started.get("ExportJobArn")
        );

        // The same value, read back out of the record by each operation that reports it.
        let fetched = call(
            &emulator,
            row.region,
            "GET",
            &format!("/export-search-jobs/{identifier}"),
            None,
        )
        .await;
        assert_eq!(
            fetched.string("ExportJobArn"),
            arn,
            "case {:?}: GetSearchResultExportJob reports the same ARN, got {:?}",
            row.case,
            fetched.get("ExportJobArn")
        );
        let listed = call(&emulator, row.region, "GET", "/export-search-jobs", None).await;
        let listed_arns: Vec<String> = listed
            .get("ExportJobs")
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .map(|entry| entry["ExportJobArn"].as_str().unwrap_or_default().to_string())
            .collect();
        assert_eq!(
            listed_arns,
            vec![arn.clone()],
            "case {:?}: ListSearchResultExportJobs reports the same ARN, got {:?}",
            row.case,
            listed.body
        );
    }
}

#[tokio::test]
async fn the_arn_an_export_job_reports_is_the_handle_the_tag_apis_take() {
    for row in arn_cases() {
        let (emulator, engine) = emulator_with_engine();
        create_bucket(&emulator, row.region, "arn-exports").await;
        let (search_identifier, _) =
            settled_search_job(&emulator, &engine, row.region, row.case, row.settled).await;
        let started = call(
            &emulator,
            row.region,
            "PUT",
            "/export-search-jobs",
            Some(json!({
                "SearchJobIdentifier": search_identifier,
                "ExportSpecification": row.specification,
                "Tags": {"owner": "arn-suite"}
            })),
        )
        .await;
        assert_eq!(
            started.status, 200,
            "case {:?}: StartSearchResultExportJob must be accepted, got {} ({:?})",
            row.case, started.status, started.body
        );
        let arn = started.string("ExportJobArn");

        // The ARN the create reported, passed straight back as `ResourceArn`: the tag APIs
        // resolve a record by exactly that string.
        let read = call(
            &emulator,
            row.region,
            "GET",
            &format!("/tags/{}", percent_encode(&arn)),
            None,
        )
        .await;
        assert_eq!(
            read.status, 200,
            "case {:?}: ListTagsForResource must resolve the reported ARN, got {} ({:?})",
            row.case, read.status, read.body
        );
        assert_eq!(
            read.get("Tags"),
            &json!({"owner": "arn-suite"}),
            "case {:?}: the tags are the ones the export was created with, got {:?}",
            row.case,
            read.get("Tags")
        );

        let tagged = call(
            &emulator,
            row.region,
            "POST",
            &format!("/tags/{}", percent_encode(&arn)),
            Some(json!({"Tags": {"team": "search"}})),
        )
        .await;
        assert!(
            (200..300).contains(&tagged.status),
            "case {:?}: TagResource must accept the reported ARN, got {} ({:?})",
            row.case,
            tagged.status,
            tagged.body
        );
        let merged = call(
            &emulator,
            row.region,
            "GET",
            &format!("/tags/{}", percent_encode(&arn)),
            None,
        )
        .await;
        assert_eq!(
            merged.get("Tags"),
            &json!({"owner": "arn-suite", "team": "search"}),
            "case {:?}: the write landed on the record the ARN names, got {:?}",
            row.case,
            merged.get("Tags")
        );
    }
}
