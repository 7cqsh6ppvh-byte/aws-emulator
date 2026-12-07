// SPDX-License-Identifier: CC0-1.0

//! WHERE in a service-last-accessed report each covered prefix is reported, read at several
//! page sizes and across the pages a `Marker` reaches.
//!
//! RULE: a report enumerates one entry per published prefix last-accessed data COVERS,
//! ascending by namespace ("by default, the list is sorted by service namespace"), so the
//! entry at a position is the service AWS reports there — a published prefix the data does not
//! cover is enumerated nowhere, and enumerating one anyway pushes every later entry one place
//! along. The POSITION is what this suite is about, because a client that correlates an index
//! across pages reads the wrong service entirely when it moves.
//!
//! The suite is a TABLE whose rows differ along what the rule generalises over: where in the
//! ascending order the run sits (four neighbourhoods, each straddling a prefix the data does
//! not cover), the page size the report is read at, and whether the run falls inside the first
//! page or inside one reached through a `Marker`.
//!
//! What the sibling suites own and this one does not repeat: WHICH prefixes the data covers,
//! the display name bound to each and the whole covered subset
//! (`tests/all/access_advisor_covered_services.rs`, whose `COVERED` and `UNCOVERED` tables
//! carry the rows this suite's runs straddle), the App* neighbourhood
//! (`tests/all/access_advisor_service_names.rs`) and the report's job lifecycle and its paging
//! rules (`tests/all/service_last_accessed_details.rs`).
//!
//! The awsQuery harness (`router`, `call`, `element`, `await_completed_report`,
//! `read_report_page`) is the one `tests/all/user_lifecycle.rs` owns and every suite in this
//! crate shares.

use service_com_amazonaws_iam_awsidentitymanagementv20100508::state;
use smithy_server_runtime::MultiServiceRouter;

use crate::user_lifecycle::{await_completed_report, call, element, read_report_page, router};

/// A grant reaching every service, so the report about the principal carrying it enumerates
/// every service last-accessed data covers.
const EVERY_ACTION: &str =
    r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Action":"*","Resource":"*"}]}"#;

/// Page sizes the report is read at, each small enough that the runs below span several pages.
const PAGE_SIZES: &[usize] = &[10, 37, 200];

/// Runs of prefixes whose entries are CONSECUTIVE in the report, in this order.
///
/// SOURCE: the published namespace order, with the prefixes last-accessed data does not cover
/// left out (the sibling suite's `UNCOVERED` table names each). Each run straddles the place
/// such a prefix sits — `aws-marketplace` between `autoscaling-plans` and `aws-portal` and
/// `b2bi` between `aws-portal` and `backup` in the first run, `arsenal` between
/// `arc-zonal-shift` and `artifact` in the second, `ds-data` between `ds` and `dsql`, `ebs`
/// between `dynamodb` and `ec2` and `ec2-instance-connect` between `ec2` and `ec2messages` in
/// the third, and `eks-auth` between `eks` and `elasticache` in the fourth — so an entry
/// enumerated for a prefix the data does not cover is caught here as the shift it is rather
/// than being read as the service at the next position.
const CONSECUTIVE_RUNS: &[&[&str]] = &[
    &[
        "autoscaling",
        "autoscaling-plans",
        "aws-portal",
        "backup",
        "backup-gateway",
        "batch",
        "bedrock",
    ],
    &["arc-region-switch", "arc-zonal-shift", "artifact", "athena"],
    &["drs", "ds", "dsql", "dynamodb", "ec2", "ec2messages", "ecr"],
    &["ecs", "eks", "elasticache", "elasticbeanstalk"],
];

/// Create the principal the report is about, holding [`EVERY_ACTION`], and answer its ARN.
async fn principal(router: &MultiServiceRouter, user_name: &str) -> String {
    let (status, body) = call(router, "CreateUser", &[("UserName", user_name)]).await;
    assert_eq!(status, 200, "CreateUser must succeed, got {status}: {body}");
    let arn = element(&body, "Arn");
    let (status, body) = call(
        router,
        "PutUserPolicy",
        &[
            ("UserName", user_name),
            ("PolicyName", "reaches-everything"),
            ("PolicyDocument", EVERY_ACTION),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "PutUserPolicy must succeed, got {status}: {body}"
    );
    arn
}

/// The report job about `arn`, once the generation the clock owes it is due.
async fn completed_report(router: &MultiServiceRouter, case: &str, arn: &str) -> String {
    let (status, body) = call(router, "GenerateServiceLastAccessedDetails", &[("Arn", arn)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: GenerateServiceLastAccessedDetails must succeed, got {status}: {body}"
    );
    let job_id = element(&body, "JobId");
    await_completed_report(router, case, &job_id).await;
    job_id
}

/// Every namespace the report `job_id` names enumerates, read at pages of `size` and
/// concatenated in the order the pages hand them over.
async fn namespaces_at_page_size(
    router: &MultiServiceRouter,
    case: &str,
    job_id: &str,
    size: usize,
) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    let mut marker: Option<String> = None;
    // The catalog is finite, so the walk terminates; the cap only keeps a broken `Marker`
    // from looping forever.
    for page in 0..1_000 {
        let read = read_report_page(router, case, job_id, Some(size), marker.as_deref()).await;
        assert!(
            read.namespaces.len() <= size,
            "case {case:?} page {page}: a page carries at most the size asked for, got {}",
            read.namespaces.len()
        );
        found.extend(read.namespaces);
        if read.is_truncated {
            marker = Some(read.marker.unwrap_or_else(|| {
                panic!("case {case:?} page {page}: a truncated page must carry a Marker")
            }));
        } else {
            break;
        }
    }
    found
}

/// Where `run` sits inside `namespaces`, as the consecutive run it must be.
fn consecutive_run<'a>(case: &str, namespaces: &'a [String], run: &[&str]) -> &'a [String] {
    let first = namespaces
        .iter()
        .position(|reported| reported == run[0])
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: the report must enumerate {:?}, got {} entries",
                run[0],
                namespaces.len()
            )
        });
    let end = (first + run.len()).min(namespaces.len());
    &namespaces[first..end]
}

/// RULE: the entries of a run straddling a prefix the data does not cover are CONSECUTIVE and
/// ascending, and each one sits at the index that prefix has in the covered subset — at every
/// page size, and whether the run falls in the first page or in one reached through a `Marker`.
#[tokio::test]
async fn the_runs_straddling_an_uncovered_prefix_hold_their_positions_across_pages() {
    let router = router();
    let arn = principal(&router, "advisor-membership-runs").await;
    let job_id = completed_report(&router, "the straddling runs", &arn).await;
    let covered: Vec<&str> = state::last_accessed_services()
        .map(|service| service.service_namespace)
        .collect();

    for size in PAGE_SIZES {
        let case = format!("the report at MaxItems={size}");
        let namespaces = namespaces_at_page_size(&router, &case, &job_id, *size).await;
        for run in CONSECUTIVE_RUNS {
            let found = consecutive_run(&case, &namespaces, run);
            assert_eq!(
                found, *run,
                "case {case:?}: expected the consecutive run {run:?}, got {found:?}"
            );
            // The index a run's prefix is reported at is its index in the covered subset: an
            // entry enumerated for an uncovered prefix would move every later one, which a
            // walk that crosses several pages would otherwise hide.
            for namespace in *run {
                let reported = namespaces
                    .iter()
                    .position(|found| found == namespace)
                    .unwrap_or_else(|| {
                        panic!("case {case:?}: the report must enumerate {namespace:?}")
                    });
                let expected = covered
                    .iter()
                    .position(|found| found == namespace)
                    .unwrap_or_else(|| {
                        panic!("case {case:?}: the catalog must cover {namespace:?}")
                    });
                assert_eq!(
                    reported, expected,
                    "case {case:?}: expected {namespace:?} at the catalog's position \
                     {expected}, got {reported}"
                );
            }
        }

        // One ascending enumeration, each prefix once, whichever size the pages were read at.
        for pair in namespaces.windows(2) {
            assert!(
                pair[0] < pair[1],
                "case {case:?}: expected ascending namespaces, got {:?} before {:?}",
                pair[0],
                pair[1]
            );
        }
    }
}
