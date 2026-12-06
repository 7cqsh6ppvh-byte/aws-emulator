// SPDX-License-Identifier: CC0-1.0

//! What `DeleteTags` answers for a resource the account does NOT hold, end to end over the
//! wire the service speaks (`ec2Query`, through the shared [`super::ec2_query`] harness).
//!
//! The rule under test: "Deletes the specified set of tags from the specified set of
//! resources" (`DeleteTags`) is satisfied by removing nothing, so this call does not require
//! the resources it names to EXIST — a tag that is not there, on a resource that is not there,
//! leaves nothing to remove and the call is answered 200 with the `<return>true</return>`
//! envelope. `CreateTags`, which has to write its tags ONTO a resource, keeps refusing the
//! same id with that kind's own not-found refusal, so the two calls differ in what they
//! require rather than in how they READ an id: a value that is no resource id of a taggable
//! kind at all is refused by both, with EC2's `InvalidID`. What counts as an id of a kind is
//! one reading, shared by both calls, so neither reads a value the other does not.
//!
//! That is what a teardown needs: a convergence loop that removes the tags of an estate it is
//! destroying, or re-runs an idempotent cleanup, must not take a hard failure on a resource it
//! has already deleted.
//!
//! Each row is a distinct input along what the rule generalises over — the resource KIND the
//! id names (the three kinds below, plus a subnet, an instance and a security group), HOW the id
//! came to name nothing (never created, or created by this account and deleted), which of the
//! two published id FORMS it carries (8 and 17 hexadecimal digits), and how many ids one
//! request names (one, and a batch mixing a held resource with an absent one) — so no row is
//! the specification.

use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, element, error_code, tag_report, tagging};

/// The Region every call here is signed for.
const REGION: &str = "us-west-2";

/// The tag every row writes and removes.
const TAG: [(&str, &str); 1] = [("env", "prod")];

/// A `(key, value)` request parameter.
fn p(key: &str, value: impl Into<String>) -> (String, String) {
    (key.to_string(), value.into())
}

fn emulator() -> MultiServiceRouter {
    super::ec2_query::emulator().0
}

/// One `action` call signed for the Region the suite works in.
async fn api(
    router: &MultiServiceRouter,
    action: &str,
    params: &[(String, String)],
) -> (u16, String) {
    call(router, REGION, action, params).await
}

/// One `action` call that has to be served, as its body.
async fn ok(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    params: &[(String, String)],
) -> String {
    let (status, body) = api(router, action, params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: {action} must succeed, got {status} with body {body}"
    );
    body
}

/// A resource kind a row creates, tags and then deletes: the create and the delete EC2
/// publishes for it, the member each names it by, the element its create reports the id in, and
/// the not-found code `CreateTags` answers for an id of the kind that names nothing.
struct Kind {
    case: &'static str,
    create: &'static str,
    create_params: &'static [(&'static str, &'static str)],
    id_element: &'static str,
    delete: &'static str,
    delete_member: &'static str,
    create_tags_code: &'static str,
}

/// The kinds the round trip below drives: each is created over the wire, tagged, deleted, and
/// then named again by both tagging calls.
const KINDS: [Kind; 3] = [
    Kind {
        case: "a VPC the account deleted",
        create: "CreateVpc",
        create_params: &[("CidrBlock", "10.20.0.0/16")],
        id_element: "vpcId",
        delete: "DeleteVpc",
        delete_member: "VpcId",
        create_tags_code: "InvalidVpcID.NotFound",
    },
    Kind {
        case: "an internet gateway the account deleted",
        create: "CreateInternetGateway",
        create_params: &[],
        id_element: "internetGatewayId",
        delete: "DeleteInternetGateway",
        delete_member: "InternetGatewayId",
        create_tags_code: "InvalidInternetGatewayID.NotFound",
    },
    Kind {
        case: "a key pair the account deleted",
        create: "CreateKeyPair",
        create_params: &[("KeyName", "a-key-pair-for-the-tag-plane")],
        id_element: "keyPairId",
        delete: "DeleteKeyPair",
        delete_member: "KeyPairId",
        create_tags_code: "InvalidKeyPair.NotFound",
    },
];

/// RULE: a resource this account created, tagged and then DELETED is named again by both
/// tagging calls: the write is refused with the kind's own not-found code, while the delete has
/// nothing left to remove and is served.
#[tokio::test]
async fn delete_tags_is_served_for_a_resource_the_account_deleted() {
    for kind in &KINDS {
        let case = kind.case;
        let router = emulator();
        let params: Vec<(String, String)> = kind
            .create_params
            .iter()
            .map(|(key, value)| p(key, *value))
            .collect();
        let created = ok(&router, case, kind.create, &params).await;
        let resource_id = element(&created, kind.id_element).unwrap_or_else(|| {
            panic!("case {case:?}: {} must report the id it minted: {created}", kind.create)
        });

        // Tagged while it exists, so what follows is about the resource being gone rather
        // than about the request.
        ok(&router, case, "CreateTags", &tagging(&resource_id, &TAG)).await;
        let reported = tag_report(&router, REGION, case, &resource_id).await;
        assert!(
            !reported.is_empty(),
            "case {case:?}: the tag written while {resource_id} existed must be reported, got \
             {reported:?}"
        );

        ok(
            &router,
            case,
            kind.delete,
            &[p(kind.delete_member, resource_id.clone())],
        )
        .await;

        // The write has no resource to write onto: the kind's own not-found refusal.
        let (status, body) = api(&router, "CreateTags", &tagging(&resource_id, &TAG)).await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, kind.create_tags_code),
            "case {case:?}: expected CreateTags to answer 400 {} for the deleted \
             {resource_id}, got {status} with body {body}",
            kind.create_tags_code
        );

        // The delete has nothing to remove, which is what it was asked for.
        let (status, body) = api(&router, "DeleteTags", &tagging(&resource_id, &TAG)).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected DeleteTags to be served for the deleted {resource_id}, \
             got {status} with body {body}"
        );
        assert_eq!(
            element(&body, "return").as_deref(),
            Some("true"),
            "case {case:?}: expected the DeleteTags success envelope, got {body}"
        );
        assert_eq!(
            error_code(&body),
            "",
            "case {case:?}: a served DeleteTags carries no error code, got {body}"
        );
    }
}

/// RULE, the other half of "how the id came to name nothing": an id of a kind EC2 publishes
/// that NOTHING was ever created under is served by the delete too, in either published id
/// form, while the write is refused with that kind's own not-found code.
#[tokio::test]
async fn delete_tags_is_served_for_an_id_nothing_was_ever_created_under() {
    // (case, the id nothing holds, the code `CreateTags` answers for it)
    let rows: [(&str, &str, &str); 6] = [
        (
            "a long-form VPC id nothing was created under",
            "vpc-0a1b2c3d4e5f60718",
            "InvalidVpcID.NotFound",
        ),
        (
            "a short-form VPC id nothing was created under",
            "vpc-0a1b2c3d",
            "InvalidVpcID.NotFound",
        ),
        (
            "a long-form subnet id nothing was created under",
            "subnet-0123456789abcdef0",
            "InvalidSubnetID.NotFound",
        ),
        (
            "a short-form key pair id nothing was created under",
            "key-0a1b2c3d",
            "InvalidKeyPair.NotFound",
        ),
        (
            "a long-form instance id nothing was launched under",
            "i-00000000000000999",
            "InvalidInstanceID.NotFound",
        ),
        (
            "a long-form security group id nothing was created under",
            "sg-00000000000000999",
            "InvalidGroup.NotFound",
        ),
    ];

    // Nothing is created here, so one emulator serves every row.
    let router = emulator();
    for (case, resource_id, create_tags_code) in rows {
        let (status, body) = api(&router, "CreateTags", &tagging(resource_id, &TAG)).await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, create_tags_code),
            "case {case:?}: expected CreateTags to answer 400 {create_tags_code} for \
             {resource_id}, got {status} with body {body}"
        );

        let (status, body) = api(&router, "DeleteTags", &tagging(resource_id, &TAG)).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected DeleteTags to be served for {resource_id}, got {status} \
             with body {body}"
        );
        assert_eq!(
            element(&body, "return").as_deref(),
            Some("true"),
            "case {case:?}: expected the DeleteTags success envelope, got {body}"
        );
        // Nothing was removed and nothing was invented: the id still names no tag.
        let reported = tag_report(&router, REGION, case, resource_id).await;
        assert!(
            reported.is_empty(),
            "case {case:?}: expected no tag to be reported for {resource_id}, got {reported:?}"
        );
    }
}

/// RULE over a BATCH: an id naming nothing beside an id the account HOLDS no longer stops the
/// request — the resource that is there is untagged, which is what the caller asked for.
#[tokio::test]
async fn an_absent_id_in_a_batch_does_not_stop_the_resources_beside_it() {
    let case = "a batch naming one held VPC and two ids that name nothing";
    let router = emulator();
    let created = ok(&router, case, "CreateVpc", &[p("CidrBlock", "10.30.0.0/16")]).await;
    let held = element(&created, "vpcId")
        .unwrap_or_else(|| panic!("case {case:?}: CreateVpc must report its id: {created}"));
    ok(&router, case, "CreateTags", &tagging(&held, &TAG)).await;

    let mut params = vec![
        p("ResourceId.1", "vpc-0a1b2c3d4e5f60718"),
        p("ResourceId.2", &held),
        p("ResourceId.3", "subnet-0a1b2c3d"),
        p("Tag.1.Key", TAG[0].0),
    ];
    params.push(p("Tag.1.Value", TAG[0].1));
    let (status, body) = api(&router, "DeleteTags", &params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the batch to be served, got {status} with body {body}"
    );

    let reported = tag_report(&router, REGION, case, &held).await;
    assert!(
        reported.is_empty(),
        "case {case:?}: the held VPC {held} must have been untagged, got {reported:?}"
    );
}

/// The limit of the rule: a value the tag plane reads as no id of a kind it knows is refused
/// by BOTH tagging calls with EC2's `InvalidID`, and the refusal removes nothing — so "the
/// resource is not there" and "that is not a resource id" stay distinguishable, and neither
/// call reads a value the other does not.
#[tokio::test]
async fn a_value_that_is_no_resource_id_is_still_refused_by_the_delete() {
    // Each row leaves what the tag plane reads as an id a different way.
    let rows: [(&str, &str); 8] = [
        ("a value that is no resource id at all", "not-an-id"),
        ("a subnet id whose digits are not hexadecimal", "subnet-zzzzzzzz"),
        ("a VPC id shorter than either published form", "vpc-0a1b2c"),
        ("a prefix carrying no digits at all", "subnet-"),
        ("an id in upper-case hexadecimal", "vpc-0A1B2C3D"),
        (
            "a long form whose leading digit no issued id carries",
            "vpc-b1c2d3e4f5a697889",
        ),
        (
            // The digits are of the issued form, but the prefix is of no kind the tag plane
            // reads, so the value names no resource it could have tags for.
            "a well-formed suffix under a prefix EC2 publishes for nothing",
            "zzz-0a1b2c3d",
        ),
        (
            // An Elastic IP allocation is a taggable resource this crate words no tagging-call
            // not-found refusal for, so the tag plane reads its prefix as no kind it knows and
            // both calls refuse the value: that gap is the catalogue's
            // (`ec2::state::tagging_resource_id_reads_as_an_id` states it), not this rule's.
            "a long-form allocation id nothing was allocated under",
            "eipalloc-00000000000000999",
        ),
    ];

    let router = emulator();
    let created = ok(
        &router,
        "the held VPC",
        "CreateVpc",
        &[p("CidrBlock", "10.40.0.0/16")],
    )
    .await;
    let held = element(&created, "vpcId").unwrap_or_else(|| {
        panic!("the held VPC must be reported by its create: {created}")
    });
    ok(&router, "the held VPC", "CreateTags", &tagging(&held, &TAG)).await;

    for (case, value) in rows {
        for action in ["CreateTags", "DeleteTags"] {
            let (status, body) = api(&router, action, &tagging(value, &TAG)).await;
            assert_eq!(
                (status, error_code(&body).as_str()),
                (400, "InvalidID"),
                "case {case:?}: expected {action} to answer 400 InvalidID for {value:?}, got \
                 {status} with body {body}"
            );
        }
        // A request refused on its id removes nothing from the resources beside it: the VPC
        // the account holds keeps the tag it was given.
        let reported = tag_report(&router, REGION, case, &held).await;
        assert!(
            !reported.is_empty(),
            "case {case:?}: the held VPC must keep its tag through a refused call, got \
             {reported:?}"
        );
    }
}
