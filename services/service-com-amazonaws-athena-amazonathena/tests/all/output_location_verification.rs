// SPDX-License-Identifier: CC0-1.0

//! The results LOCATION a submission resolves, verified — or CREATED — before the submission
//! is accepted.
//!
//! The rule under test: Athena writes a query's results into a bucket of the caller's own
//! account, so it resolves the location a submission runs under — the one the request names,
//! or the workgroup's where the request names none — and makes the bucket that location names
//! available before it queues the query. "Verify/create" is two halves, and both are served:
//!
//! * a bucket the account already holds is taken as it stands;
//! * a name NOBODY has claimed is CREATED in the account, the submission is accepted, and the
//!   results land at `<prefix>/<QueryExecutionId>.csv` inside that new bucket;
//! * only a bucket the account can do NEITHER with is refused — a name the shared Amazon S3
//!   namespace already holds outside this account (Amazon S3's namespace "is shared by all
//!   users of the system", so such a name is nobody else's to adopt or to mint), or a name
//!   Amazon S3 holds no bucket under at all — with `InvalidRequestException` and the message
//!   `Unable to verify/create output bucket <bucket>`, recording no query execution.
//!
//! Athena and Amazon S3 are mounted on ONE shared engine and driven over the wire the
//! production front door uses, so the bucket Athena claims is the one S3's own `HeadBucket`
//! and `ListBuckets` report, and the result object is the one its data plane serves.
//!
//! Each suite is a table: the rows differ along where the resolved location came from, the
//! prefix under its bucket, and what the shared namespace says about that bucket.

use serde_json::{json, Value};
use service_com_amazonaws_athena_amazonathena::state::{
    DEFAULT_WORK_GROUP, RESULT_OBJECT_ROWS_SUFFIX,
};
use service_com_amazonaws_s3_amazons3::state::aws_published::SAGEMAKER_SAMPLE_FILES;
use service_com_amazonaws_s3_amazons3::state::shared_namespace::BUCKETS_HELD_OUTSIDE_THE_ACCOUNT;
use smithy_server_runtime::MultiServiceRouter;

use super::query_result_objects::{
    athena, create_bucket, create_work_group, emulator, listed_keys, object, s3_served, succeeded,
};

/// The statement every row submits: the smallest one whose result is a row set, so the
/// results object every accepted row leaves behind is a `.csv`.
const STATEMENT: &str = "SELECT 1 AS n";

/// The bucket the account HOLDS before any query runs, for the row whose location needs no
/// creating.
const HELD_BUCKET: &str = "athena-verified-results";

/// The unclaimed names the accepted rows point their locations at: nothing has created them
/// and the shared namespace does not hold them, so each one is Athena's to claim.
const UNCLAIMED_BUCKET: &str = "athena-claimed-results";
const UNCLAIMED_DEEP_BUCKET: &str = "athena-claimed-partitioned-results";
const UNCLAIMED_BARE_BUCKET: &str = "athena-claimed-bare-results";
const UNCLAIMED_WORK_GROUP_BUCKET: &str = "athena-claimed-work-group-results";

/// The workgroup whose own result configuration names an unclaimed bucket, for the row whose
/// location the WORKGROUP supplies.
const CLAIMING_WORK_GROUP: &str = "claims-its-results-bucket";

/// The workgroup whose own result configuration names a bucket held outside this account.
const FOREIGN_WORK_GROUP: &str = "results-in-a-foreign-bucket";

/// `HEAD /<bucket>` — `HeadBucket`: whether the object store resolves a bucket of that name
/// at all, which is how a client sees that Athena created one.
async fn holds_bucket(router: &MultiServiceRouter, bucket: &str) -> bool {
    let (status, _, _) = s3_served(router, "HEAD", &format!("/{bucket}")).await;
    status == 200
}

/// Whether `ListBuckets` names `bucket` among the buckets of the caller's own account.
async fn listed_in_the_account(router: &MultiServiceRouter, bucket: &str) -> bool {
    let (status, _, body) = s3_served(router, "GET", "/?x-id=ListBuckets").await;
    assert_eq!(
        status, 200,
        "ListBuckets must answer 200, got {status} with {body}"
    );
    body.contains(&format!("<Name>{bucket}</Name>"))
}

/// The ids `work_group`'s query history holds, which is what a refused submission may not
/// grow.
async fn history(router: &MultiServiceRouter, work_group: &str) -> Vec<String> {
    let (status, listed) = athena(
        router,
        "ListQueryExecutions",
        &json!({ "WorkGroup": work_group, "MaxResults": 50 }),
    )
    .await;
    assert_eq!(
        status, 200,
        "ListQueryExecutions({work_group}) must answer 200, got {status} with {listed:?}"
    );
    listed["QueryExecutionIds"]
        .as_array()
        .unwrap_or(&Vec::new())
        .iter()
        .filter_map(|id| id.as_str().map(str::to_string))
        .collect()
}

/// One submission the account's own results bucket is, or becomes, the destination of.
struct Accepted {
    /// What the row is.
    case: &'static str,
    /// The `StartQueryExecution` request, less the statement.
    request: Value,
    /// The workgroup the execution is recorded in.
    work_group: &'static str,
    /// The bucket the resolved location names.
    bucket: &'static str,
    /// The key prefix under it, with no trailing separator — empty for a location that names
    /// the bucket alone.
    prefix: &'static str,
    /// Whether Athena had to CREATE that bucket for this submission.
    claimed: bool,
}

/// RULE: a submission whose resolved location names an unclaimed bucket is ACCEPTED — the
/// bucket is created in the caller's account and the results land under the prefix the
/// location named — and one naming a bucket the account already holds is accepted as it
/// stands.
///
/// The rows differ along where the resolved location came from (the request, the workgroup
/// behind a request that names none), the prefix under its bucket (one segment, several,
/// none at all) and whether the bucket was there to begin with.
#[tokio::test]
async fn an_unclaimed_results_bucket_is_created_and_the_results_land_in_it() {
    let router = emulator();
    create_bucket(&router, HELD_BUCKET).await;
    create_work_group(
        &router,
        CLAIMING_WORK_GROUP,
        json!({
            "ResultConfiguration": {
                "OutputLocation": format!("s3://{UNCLAIMED_WORK_GROUP_BUCKET}/from-the-work-group/")
            }
        }),
    )
    .await;

    let rows: Vec<Accepted> = vec![
        Accepted {
            case: "a location in the bucket this account already holds",
            request: json!({
                "ResultConfiguration": { "OutputLocation": format!("s3://{HELD_BUCKET}/results/") }
            }),
            work_group: DEFAULT_WORK_GROUP,
            bucket: HELD_BUCKET,
            prefix: "results",
            claimed: false,
        },
        Accepted {
            case: "a location the request names, in a bucket nobody has claimed",
            request: json!({
                "ResultConfiguration": {
                    "OutputLocation": format!("s3://{UNCLAIMED_BUCKET}/athena-results/")
                }
            }),
            work_group: DEFAULT_WORK_GROUP,
            bucket: UNCLAIMED_BUCKET,
            prefix: "athena-results",
            claimed: true,
        },
        Accepted {
            case: "an unclaimed bucket under a prefix of several parts",
            request: json!({
                "ResultConfiguration": {
                    "OutputLocation": format!("s3://{UNCLAIMED_DEEP_BUCKET}/year/2026/month/01/")
                }
            }),
            work_group: DEFAULT_WORK_GROUP,
            bucket: UNCLAIMED_DEEP_BUCKET,
            prefix: "year/2026/month/01",
            claimed: true,
        },
        Accepted {
            case: "an unclaimed bucket named with no prefix and no trailing separator",
            request: json!({
                "ResultConfiguration": { "OutputLocation": format!("s3://{UNCLAIMED_BARE_BUCKET}") }
            }),
            work_group: DEFAULT_WORK_GROUP,
            bucket: UNCLAIMED_BARE_BUCKET,
            prefix: "",
            claimed: true,
        },
        Accepted {
            case: "a location the workgroup supplies, in a bucket nobody has claimed",
            request: json!({ "WorkGroup": CLAIMING_WORK_GROUP }),
            work_group: CLAIMING_WORK_GROUP,
            bucket: UNCLAIMED_WORK_GROUP_BUCKET,
            prefix: "from-the-work-group",
            claimed: true,
        },
    ];

    // Every row is SUBMITTED first and read back afterwards, so the span a completion is due
    // after elapses once for the whole table rather than once per row.
    let mut started: Vec<(&Accepted, String)> = Vec::new();
    for row in &rows {
        assert_eq!(
            holds_bucket(&router, row.bucket).await,
            !row.claimed,
            "case {:?}: before the submission the bucket {:?} must be there only if the \
             account already held it",
            row.case,
            row.bucket
        );
        let before = history(&router, row.work_group).await;

        let mut request = row.request.clone();
        request["QueryString"] = json!(STATEMENT);
        let (status, answer) = athena(&router, "StartQueryExecution", &request).await;
        assert_eq!(
            status, 200,
            "case {:?}: the submission must be accepted, got {status} with {answer}",
            row.case
        );
        let id = answer["QueryExecutionId"]
            .as_str()
            .unwrap_or_else(|| {
                panic!(
                    "case {:?}: an accepted submission answers with an id, got {answer}",
                    row.case
                )
            })
            .to_string();

        // The bucket is THERE now, whether the account held it or Athena claimed it for the
        // account — and a bucket Athena claimed is one of the account's own, so the account's
        // own listing names it.
        assert!(
            holds_bucket(&router, row.bucket).await,
            "case {:?}: the bucket {:?} must be there once the submission is accepted",
            row.case,
            row.bucket
        );
        assert!(
            listed_in_the_account(&router, row.bucket).await,
            "case {:?}: the bucket {:?} must be one of the account's own",
            row.case,
            row.bucket
        );
        let after = history(&router, row.work_group).await;
        assert!(
            after.contains(&id) && after.len() == before.len() + 1,
            "case {:?}: the accepted submission must be the one execution added to {:?}, \
             had {before:?} and got {after:?}",
            row.case,
            row.work_group
        );
        started.push((row, id));
    }

    for (row, id) in &started {
        succeeded(&router, row.case, id).await;
        let key = if row.prefix.is_empty() {
            format!("{id}{RESULT_OBJECT_ROWS_SUFFIX}")
        } else {
            format!("{}/{id}{RESULT_OBJECT_ROWS_SUFFIX}", row.prefix)
        };
        let listed = listed_keys(&router, row.bucket, row.prefix).await;
        assert!(
            listed.contains(&key),
            "case {:?}: the results object {key:?} must be listable in s3://{}, got {listed:?}",
            row.case,
            row.bucket
        );
        let (status, body) = object(&router, row.bucket, &key).await;
        assert_eq!(
            status, 200,
            "case {:?}: the results object {key:?} must be served, got {status} with {body}",
            row.case
        );
        assert!(
            body.contains('n') && body.contains('1'),
            "case {:?}: the results object must carry the row the statement produced, got \
             {body:?}",
            row.case
        );
    }
}

/// One submission whose resolved location names a bucket this account can neither verify nor
/// create.
struct Refused {
    /// What the row is.
    case: String,
    /// The `StartQueryExecution` request, less the statement.
    request: Value,
    /// The workgroup the refused submission may not be recorded in.
    work_group: String,
    /// The bucket the refusal must name.
    bucket: String,
}

/// A refused row whose location the REQUEST names, in `bucket`.
fn refused_in(case: &str, bucket: &str) -> Refused {
    Refused {
        case: case.to_string(),
        request: json!({
            "ResultConfiguration": { "OutputLocation": format!("s3://{bucket}/athena-results/") }
        }),
        work_group: DEFAULT_WORK_GROUP.to_string(),
        bucket: bucket.to_string(),
    }
}

/// RULE: a submission whose resolved location names a bucket the account can neither verify
/// nor create is refused `InvalidRequestException` naming that bucket, records no execution,
/// and leaves the object store exactly as it was.
///
/// The rows differ along WHY the name is not the account's: the shared namespace holds it in
/// another account (every entry of that catalog, so an entry added to it is covered here), it
/// is a bucket AWS publishes, Amazon S3 holds no bucket under a name of that spelling at all,
/// or the location the WORKGROUP supplies names such a bucket.
#[tokio::test]
async fn a_results_bucket_the_account_cannot_claim_is_refused_and_records_no_execution() {
    let router = emulator();
    create_work_group(
        &router,
        FOREIGN_WORK_GROUP,
        json!({
            "ResultConfiguration": {
                "OutputLocation": format!(
                    "s3://{}/from-the-work-group/",
                    BUCKETS_HELD_OUTSIDE_THE_ACCOUNT[0]
                )
            }
        }),
    )
    .await;

    let mut rows: Vec<Refused> = BUCKETS_HELD_OUTSIDE_THE_ACCOUNT
        .iter()
        .map(|bucket| {
            refused_in(
                &format!("{bucket}, which the shared namespace holds in another account"),
                bucket,
            )
        })
        .collect();
    rows.push(refused_in(
        "a bucket AWS publishes, which is AWS's own rather than this account's",
        SAGEMAKER_SAMPLE_FILES,
    ));
    // Names Amazon S3 holds no general purpose bucket under, one per published naming rule
    // (`service_common::s3_bucket_name`: the character set, the length bounds, adjacent
    // periods, the reserved prefixes and the reserved suffixes): there is nothing to create
    // under such a name, so the destination can never be written.
    for (case, bucket) in [
        ("a name carrying uppercase letters", "Athena-Results".to_string()),
        ("a name under the shortest a bucket may have", "ab".to_string()),
        (
            "a name over the longest a bucket may have",
            format!("athena-{}", "x".repeat(57)),
        ),
        ("a name with two adjacent periods", "athena..results".to_string()),
        ("a name with a reserved prefix", "sthree-athena-results".to_string()),
        ("a name with a reserved suffix", "athena-results-s3alias".to_string()),
    ] {
        rows.push(refused_in(case, &bucket));
    }
    rows.push(Refused {
        case: "a location the workgroup supplies, in a bucket held outside this account"
            .to_string(),
        request: json!({ "WorkGroup": FOREIGN_WORK_GROUP }),
        work_group: FOREIGN_WORK_GROUP.to_string(),
        bucket: BUCKETS_HELD_OUTSIDE_THE_ACCOUNT[0].to_string(),
    });

    for row in &rows {
        let case = &row.case;
        let before = history(&router, &row.work_group).await;
        let mut request = row.request.clone();
        request["QueryString"] = json!(STATEMENT);
        let (status, answer) = athena(&router, "StartQueryExecution", &request).await;

        assert_eq!(
            status, 400,
            "case {case:?}: the submission must be refused, got {status} with {answer}"
        );
        let expected = format!("Unable to verify/create output bucket {}", row.bucket);
        assert_eq!(
            answer["Message"].as_str(),
            Some(expected.as_str()),
            "case {case:?}: expected the message {expected:?}, got {answer}"
        );
        assert!(
            answer["__type"]
                .as_str()
                .unwrap_or_default()
                .contains("InvalidRequestException"),
            "case {case:?}: expected InvalidRequestException, got {answer}"
        );

        let after = history(&router, &row.work_group).await;
        assert_eq!(
            after, before,
            "case {case:?}: a refused submission records no execution, had {before:?} and got \
             {after:?}"
        );
        assert!(
            !listed_in_the_account(&router, &row.bucket).await,
            "case {case:?}: the refused submission must create no bucket named {:?}",
            row.bucket
        );
    }

    // And the one thing a name held elsewhere is NOT: unavailable for ever. The same
    // submission in a bucket of the account's own is accepted, so what the refusal rests on
    // is the name, not the statement.
    let mut request = json!({
        "ResultConfiguration": { "OutputLocation": format!("s3://{HELD_BUCKET}/results/") }
    });
    request["QueryString"] = json!(STATEMENT);
    create_bucket(&router, HELD_BUCKET).await;
    let (status, answer) = athena(&router, "StartQueryExecution", &request).await;
    assert_eq!(
        status, 200,
        "case \"the control, in a bucket of the account's own\": the submission must be \
         accepted, got {status} with {answer}"
    );
}
