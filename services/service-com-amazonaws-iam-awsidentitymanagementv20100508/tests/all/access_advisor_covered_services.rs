// SPDX-License-Identifier: CC0-1.0

//! WHICH published service prefixes a service-last-accessed report enumerates, and under
//! WHICH display name each enumerated prefix is reported, read end to end over the awsQuery
//! wire.
//!
//! RULE: a service-last-accessed report enumerates one entry per service prefix
//! access-advisor data COVERS, ascending by namespace, each under the display name that data
//! publishes for the prefix — so a prefix IAM publishes that the data does not cover
//! (`ServiceLastAccessed$ServiceNamespace` is a published authorization prefix, while the
//! report is what the data holds) is enumerated nowhere, and the entry at a position is the
//! service AWS reports there rather than the one before it.
//!
//! Two halves of that one rule are what a consumer depends on, and this suite asserts both:
//! the NAME bound to a prefix, because a consumer matching on the display name has to find
//! AWS's wording, and the POSITION, because a prefix the data does not cover, enumerated
//! anyway, pushes every later entry one place along and makes a positional read name the
//! preceding service.
//!
//! The suite is a TABLE whose rows differ along what the rule generalises over: whether the
//! data covers the prefix, how the display name relates to the prefix (a name the prefix
//! spells, a name abbreviating the product, a name spelling the product out, a name of the
//! service that owns the capability), which of a product's several prefixes the row is, and
//! where in the ascending order the row sits — with rows from four letters of the order, not
//! one neighbourhood.
//!
//! What the sibling suites own and this one does not repeat: the report's job lifecycle and
//! its paging (`tests/all/service_last_accessed_details.rs`), the projection of the whole
//! catalog in order (`tests/all/aws_reference_catalog_metadata.rs`) and the enumerated run of
//! the App* neighbourhood (`tests/all/access_advisor_service_names.rs`).
//!
//! The awsQuery harness (`router`, `call`, `element`, `elements`, `await_completed_report`,
//! `read_report_page`) is the one `tests/all/user_lifecycle.rs` owns and every suite in this
//! crate shares.

use service_com_amazonaws_iam_awsidentitymanagementv20100508::state;
use smithy_server_runtime::MultiServiceRouter;

use crate::user_lifecycle::{
    await_completed_report, call, element, elements, read_report_page, router,
};

/// A grant reaching every service, so the report about the principal carrying it enumerates
/// every service access-advisor data covers.
const EVERY_ACTION: &str =
    r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Action":"*","Resource":"*"}]}"#;

/// `maxItemsType` admits a thousand, which the whole enumeration fits inside — so one read
/// carries it all and a position in the page is a position in the report.
const WHOLE_REPORT: usize = 1_000;

/// `(the prefix, the display name access-advisor data publishes for it)` for prefixes the
/// data COVERS.
///
/// SOURCE: the Service Authorization Reference's prefixes, as access-advisor data reports
/// them — `ServiceLastAccessed$ServiceNamespace` points at that reference to learn a
/// service's prefix, and `ServiceLastAccessed$ServiceName` is the name the data binds to it.
/// The rows span a name the prefix spells (`athena`, `artifact`), a name that abbreviates the
/// product (`arc-region-switch`), a name that spells the product out where the prefix
/// abbreviates it (`arc-zonal-shift`), a name belonging to the product that owns the
/// capability rather than to the prefix (`autoscaling`), the service whose AGENT prefix the
/// data does not cover (`discovery`), the two rows that show the name cannot be derived from
/// the prefix either way — the product's SHORT name where the prefix spells it out (`ec2`) and
/// its LONG one where the prefix abbreviates it (`elasticmapreduce`) — and two rows from far
/// later in the order (`mediatailor`, `xray`) so the rows are not one alphabetical
/// neighbourhood.
const COVERED: &[(&str, &str)] = &[
    ("arc-region-switch", "Amazon ARC Region switch"),
    (
        "arc-zonal-shift",
        "Amazon Application Recovery Controller - Zonal Shift",
    ),
    ("artifact", "AWS Artifact"),
    ("athena", "Amazon Athena"),
    ("auditmanager", "AWS Audit Manager"),
    ("autoscaling", "Amazon EC2 Auto Scaling"),
    ("discovery", "AWS Application Discovery Service"),
    ("ec2", "Amazon EC2"),
    ("elasticmapreduce", "Amazon Elastic MapReduce"),
    ("mediatailor", "AWS Elemental MediaTailor"),
    ("xray", "AWS X-Ray"),
];

/// Prefixes IAM publishes that access-advisor data reports NO entry for: a policy can name an
/// action of them, so a read taking a `ServiceNamespace` accepts them, and the report
/// enumerates nothing for them.
///
/// SOURCE: the Service Authorization Reference publishes a prefix for calls access-advisor
/// data does not report on — the prefix an Application Discovery agent's own calls are made
/// under (`arsenal`, beside the `discovery` prefix of the service itself, which IS covered),
/// the administrative prefixes of Amplify beside `amplify`, the prefix of a service whose
/// coverage ended (`application-cost-profiler`), one more capability prefix
/// (`appintegrations`), and six more each published beside the prefix of its own service,
/// which stays covered: the marketplace subscription prefix, the data-interchange prefix, the
/// directory-data prefix beside `ds`, the EBS direct-API prefix beside `ec2`, the
/// instance-connect prefix beside `ec2` and the EKS authentication prefix beside `eks`. That
/// is why the published set and the reported set are not one set.
const UNCOVERED: &[(&str, &str)] = &[
    ("amplifybackend", "AWS Amplify Admin"),
    ("amplifyuibuilder", "AWS Amplify UI Builder"),
    ("appintegrations", "Amazon AppIntegrations"),
    (
        "application-cost-profiler",
        "AWS Application Cost Profiler Service",
    ),
    ("arsenal", "Application Discovery Arsenal"),
    ("aws-marketplace", "AWS Marketplace"),
    ("b2bi", "AWS B2B Data Interchange"),
    ("ds-data", "AWS Directory Service Data"),
    ("ebs", "Amazon Elastic Block Store"),
    ("ec2-instance-connect", "Amazon EC2 Instance Connect"),
    ("eks-auth", "Amazon EKS Auth"),
];

/// A run of prefixes whose entries are CONSECUTIVE in the report, in this order.
///
/// The run straddles the place an uncovered prefix sits in the published order (`arsenal`,
/// between `arc-zonal-shift` and `artifact`), so an entry enumerated for a prefix the data
/// does not cover is caught here as the one-place shift it is, rather than being read as the
/// service at the next position.
const CONSECUTIVE: &[&str] = &[
    "arc-region-switch",
    "arc-zonal-shift",
    "artifact",
    "athena",
    "auditmanager",
    "autoscaling",
    "autoscaling-plans",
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

/// The whole report about `arn`, once the generation the clock owes it is due: the namespace
/// and the display name of every entry, in the order the report enumerates them.
async fn whole_report(
    router: &MultiServiceRouter,
    case: &str,
    arn: &str,
) -> (Vec<String>, Vec<String>) {
    let (status, body) = call(router, "GenerateServiceLastAccessedDetails", &[("Arn", arn)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: GenerateServiceLastAccessedDetails must succeed, got {status}: {body}"
    );
    let job_id = element(&body, "JobId");
    await_completed_report(router, case, &job_id).await;
    let page = read_report_page(router, case, &job_id, Some(WHOLE_REPORT), None).await;
    assert!(
        !page.is_truncated,
        "case {case:?}: the whole enumeration must fit in one page of {WHOLE_REPORT}"
    );
    assert_eq!(
        page.namespaces.len(),
        page.names.len(),
        "case {case:?}: every entry carries both members, got {} namespaces and {} names",
        page.namespaces.len(),
        page.names.len()
    );
    (page.namespaces, page.names)
}

/// RULE over the covered rows: a prefix access-advisor data covers is enumerated exactly
/// once, under the display name that data publishes for it.
#[tokio::test]
async fn a_covered_prefix_is_reported_under_the_published_display_name() {
    let router = router();
    let arn = principal(&router, "advisor-covered-names").await;
    let (namespaces, names) = whole_report(&router, "the covered prefixes", &arn).await;

    for (namespace, service_name) in COVERED {
        let positions: Vec<usize> = namespaces
            .iter()
            .enumerate()
            .filter(|(_, reported)| *reported == namespace)
            .map(|(at, _)| at)
            .collect();
        assert_eq!(
            positions.len(),
            1,
            "case {namespace:?}: expected the report to enumerate it exactly once, got it at \
             {positions:?}"
        );
        let at = positions[0];
        assert_eq!(
            names[at], *service_name,
            "case {namespace:?}: expected the published display name {service_name:?}, got {:?}",
            names[at]
        );
    }
}

/// RULE over the uncovered rows: a published prefix access-advisor data does not cover is
/// enumerated NOWHERE, while it still NAMES a service — the catalog publishes it under its
/// own name and a read that names it is accepted.
#[tokio::test]
async fn an_uncovered_prefix_is_enumerated_nowhere_but_still_names_a_service() {
    let router = router();
    let arn = principal(&router, "advisor-uncovered-prefixes").await;
    let (namespaces, _) = whole_report(&router, "the uncovered prefixes", &arn).await;

    for (namespace, service_name) in UNCOVERED {
        let published = state::published_service(namespace).unwrap_or_else(|| {
            panic!("case {namespace:?}: the catalog must publish this prefix")
        });
        assert_eq!(
            published.service_name, *service_name,
            "case {namespace:?}: expected the published name {service_name:?}, got {:?}",
            published.service_name
        );
        assert!(
            !namespaces.iter().any(|reported| reported == namespace),
            "case {namespace:?}: a prefix the data does not cover is enumerated nowhere, got it \
             among {} entries",
            namespaces.len()
        );

        let (status, body) = call(
            &router,
            "ListPoliciesGrantingServiceAccess",
            &[
                ("Arn", arn.as_str()),
                ("ServiceNamespaces.member.1", namespace),
            ],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {namespace:?}: a read naming the prefix must accept it, got {status}: {body}"
        );
        assert_eq!(
            elements(&body, "ServiceNamespace"),
            vec![(*namespace).to_string()],
            "case {namespace:?}: expected the namespace asked about, got {body}"
        );
    }
}

/// RULE, positionally: the entries of a run that straddles an uncovered prefix are
/// CONSECUTIVE and ascending, so a client reading the report by position finds the service
/// AWS reports there — and no entry is enumerated for a prefix the data does not cover.
#[tokio::test]
async fn the_run_straddling_an_uncovered_prefix_is_consecutive_and_ascending() {
    let router = router();
    let arn = principal(&router, "advisor-run-positions").await;
    let (namespaces, _) = whole_report(&router, "the straddling run", &arn).await;

    let first = namespaces
        .iter()
        .position(|reported| reported == CONSECUTIVE[0])
        .unwrap_or_else(|| {
            panic!(
                "case {:?}: the report must enumerate the run's first prefix, got {} entries",
                CONSECUTIVE[0],
                namespaces.len()
            )
        });
    let run: Vec<&str> = namespaces
        .iter()
        .skip(first)
        .take(CONSECUTIVE.len())
        .map(String::as_str)
        .collect();
    assert_eq!(
        run, *CONSECUTIVE,
        "case \"the run from {:?}\": expected the consecutive run {CONSECUTIVE:?}, got {run:?}",
        CONSECUTIVE[0]
    );

    // The whole enumeration ascends strictly — the order the positions above are decided by
    // ("by default, the list is sorted by service namespace") — and carries each prefix once.
    for pair in namespaces.windows(2) {
        assert!(
            pair[0] < pair[1],
            "case \"the whole enumeration\": expected ascending namespaces, got {:?} before {:?}",
            pair[0],
            pair[1]
        );
    }

    // And it is the catalog's covered subset, entry for entry: the report projects that
    // subset rather than a set of its own.
    let covered: Vec<String> = state::last_accessed_services()
        .map(|service| service.service_namespace.to_string())
        .collect();
    assert_eq!(
        namespaces, covered,
        "case \"the whole enumeration\": expected the prefixes the data covers, in the \
         catalog's order"
    );
}
