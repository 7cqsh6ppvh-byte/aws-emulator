// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for `GetImageFindings`, driven over the wire the service actually speaks
//! — `ec2Query`, through the crate's shared [`super::ec2_query`] harness.
//!
//! The rule under test is that A REPORT OF AN AMI'S INSPECTOR FINDINGS RESOLVES THE AMI FIRST
//! AND THEN REPORTS WHAT IS RECORDED AGAINST IT: a value this service could never have issued
//! as an AMI id is `InvalidAMIID.Malformed` before anything is looked up, a readable id the
//! account can see no image for is `InvalidAMIID.NotFound`, and an AMI the account can see
//! reports the findings held for it — "Amazon Inspector returns findings only for AMIs that it
//! has scanned", and this emulator records no Inspector scan, so that report is an EMPTY
//! finding set with no further page rather than an invented one.
//!
//! Each table row is a distinct input along what the rule generalises over — which way a value
//! fails to be an id this service issued, the id form, and which AMI of the account is asked
//! about — so no single call is the specification.

use super::ec2_query::{call, element, elements, error_code};
use super::wire::{param, Param};

use smithy_server_runtime::MultiServiceRouter;

/// The Region every call here is signed for.
const REGION: &str = "us-east-1";

/// EC2's code for a value it cannot read as an AMI id at all.
const INVALID_AMI_ID_MALFORMED: &str = "InvalidAMIID.Malformed";

/// EC2's code for a readable AMI id the account can see no image for.
const INVALID_AMI_ID_NOT_FOUND: &str = "InvalidAMIID.NotFound";

/// One `action` call carrying `params`, as its HTTP status and XML body.
async fn op(router: &MultiServiceRouter, action: &str, params: &[Param]) -> (u16, String) {
    call(router, REGION, action, params).await
}

/// One `action` call that has to succeed, and the body it answered.
async fn ok(case: &str, router: &MultiServiceRouter, action: &str, params: &[Param]) -> String {
    let (status, body) = op(router, action, params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {action}, got {status} with body {body}"
    );
    body
}

/// THE RULE: an AMI the account can see reports the findings recorded against it, which is
/// none at all until something scans it — and the report carries no further page.
#[tokio::test]
async fn an_ami_the_account_can_see_reports_the_findings_held_for_it() {
    let (router, _engine) = super::ec2_query::emulator();
    // The AMIs the account can see, read off the catalogue rather than written here, so the
    // rows below ask about images this emulator really holds.
    let described = ok("the account's images", &router, "DescribeImages", &[]).await;
    let image_ids = elements(&described, "imageId");
    assert!(
        image_ids.len() >= 2,
        "this suite asks about several AMIs of the account, got {image_ids:?}"
    );

    // Several AMIs, and the same AMI asked about twice: a report is a READ, so two calls
    // answer the same thing.
    for image_id in image_ids.iter().take(3).chain(image_ids.first()) {
        let body = ok(
            image_id,
            &router,
            "GetImageFindings",
            &[param("ImageId", image_id)],
        )
        .await;
        assert!(
            elements(&body, "item").is_empty(),
            "case {image_id:?}: no Inspector scan is recorded, so the finding set is empty, \
             got {body}"
        );
        assert_eq!(
            element(&body, "nextToken"),
            None,
            "case {image_id:?}: an empty page has no successor, got {body}"
        );
    }

    // The page size the member publishes is served, and so is a request that names none.
    for (case, members) in [
        ("the largest page the member publishes", vec![param("MaxResults", "1000")]),
        ("the smallest page it publishes", vec![param("MaxResults", "1")]),
        ("no page size at all", Vec::new()),
    ] {
        let mut params = vec![param("ImageId", &image_ids[0])];
        params.extend(members);
        let body = ok(case, &router, "GetImageFindings", &params).await;
        assert!(
            elements(&body, "item").is_empty(),
            "case {case:?}: expected an empty finding set, got {body}"
        );
    }
}

/// THE OTHER HALF OF THE RULE: every way an `ImageId` can fail to name an AMI the account can
/// be asked about, each with the code EC2 answers for that cause.
#[tokio::test]
async fn an_image_id_the_account_cannot_resolve_is_refused() {
    let (router, _engine) = super::ec2_query::emulator();

    // (case, the value sent as ImageId, the code the refusal carries)
    let rows: Vec<(&str, &str, &str)> = vec![
        (
            "a value that is no id at all",
            "ami-bad",
            INVALID_AMI_ID_MALFORMED,
        ),
        (
            "the retired short id form",
            "ami-12345678",
            INVALID_AMI_ID_MALFORMED,
        ),
        (
            "a hand-written long-form id",
            "ami-0123456789abcdef0",
            INVALID_AMI_ID_MALFORMED,
        ),
        (
            "the all-zero placeholder",
            "ami-00000000000000000",
            INVALID_AMI_ID_MALFORMED,
        ),
        (
            "a long-form id outside the form the service issues",
            "ami-f123456789abcdef0",
            INVALID_AMI_ID_MALFORMED,
        ),
        (
            "an id of another resource kind",
            "snap-0123456789abcdef0",
            INVALID_AMI_ID_MALFORMED,
        ),
        ("no value at all", "", INVALID_AMI_ID_MALFORMED),
        (
            "an id this service could have issued but has not",
            "ami-0ffffffffffffffff",
            INVALID_AMI_ID_MALFORMED,
        ),
    ];

    for (case, image_id, expected) in rows {
        let (status, body) = op(&router, "GetImageFindings", &[param("ImageId", image_id)]).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with body {body}"
        );
        assert_eq!(
            error_code(&body).as_str(),
            expected,
            "case {case:?}: expected the code {expected:?}, got {body}"
        );
    }

    // The not-found half of the pair: an id this service DID issue, for a resource that is no
    // AMI the account can see. The ids the mint has reached are the ones of the resources it
    // has created, so one is taken from a resource of another kind rather than written here.
    let created = ok(
        "an id the mint has issued",
        &router,
        "CreateVpc",
        &[param("CidrBlock", "10.170.0.0/16")],
    )
    .await;
    let vpc_id = element(&created, "vpcId").expect("the create answers a vpcId");
    let issued = vpc_id.replace("vpc-", "ami-");
    let (status, body) = op(&router, "GetImageFindings", &[param("ImageId", &issued)]).await;
    assert_eq!(
        (status, error_code(&body).as_str()),
        (400, INVALID_AMI_ID_NOT_FOUND),
        "an id the service issued for no AMI of the account is not found rather than \
         malformed, got {status} with body {body}"
    );
}

/// "Checks whether you have the required permissions for the action, without actually making
/// the request": the flag is answered before the AMI is resolved, so a dry run of a report
/// about an id the account cannot see still answers the dry-run outcome.
#[tokio::test]
async fn a_dry_run_reports_the_permission_outcome() {
    let (router, _engine) = super::ec2_query::emulator();
    for (case, image_id) in [
        ("an id that is no AMI id", "ami-bad"),
        ("an id no AMI of the account has", "ami-0123456789abcdef0"),
    ] {
        let (status, body) = op(
            &router,
            "GetImageFindings",
            &[param("ImageId", image_id), param("DryRun", "true")],
        )
        .await;
        assert_eq!(
            status, 412,
            "case {case:?}: expected the dry-run status, got {status} with body {body}"
        );
        assert_eq!(
            error_code(&body).as_str(),
            "DryRunOperation",
            "case {case:?}: expected the dry-run outcome, got {body}"
        );
    }
}
