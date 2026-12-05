// SPDX-License-Identifier: CC0-1.0

//! WHICH refusal class an unresolvable `ResourceArn` gets, on the emulator as it is
//! ASSEMBLED.
//!
//! RULE: **`AssociateWebACL` models two refusals for a protected resource it cannot act on —
//! `WAFNonexistentItemException` ("WAF couldn't perform the operation because your resource
//! doesn't exist") and `WAFUnavailableEntityException` ("WAF couldn't retrieve a resource
//! that you specified for this operation … you might just need to wait a few minutes … for
//! changes to propagate"), both HTTP 400 — and which one an ARN whose owning service holds no
//! such resource gets is a property of the KIND of resource the ARN names, not of the
//! request: the catalogue of protected-resource forms carries it per kind, so the SAME class
//! and the same fixed sentence come back for every ARN of one kind, however that resource
//! came not to exist and however often the call is made. The reads addressed by a protected
//! resource's ARN (`GetWebACLForResource`, `DisassociateWebACL`) report the absence of the
//! binding they are about, which is `WAFNonexistentItemException` for every kind.**
//!
//! The two classes drive opposite client behaviour — the retrieval class is the documented
//! "verify and retry" signal, the other is terminal — so these rows assert the class, its
//! whole sentence and its stability across repeated calls, not merely that the call fails.
//!
//! Existence is the OWNING service's answer and nobody else's, so only a cross-service suite
//! can drive this: the web ACL is WAFv2's record, while the load balancer is Elastic Load
//! Balancing's and the user pool Amazon Cognito's — each created, and where a row asks for it
//! DELETED, through its own API over the wire, so every ARN below is one the owning service
//! minted and every refusal is about a resource that service really does not hold.
//!
//! The rows differ along what the rule generalises over: the KIND of resource (two of the
//! forms `AssociateWebACLRequest$ResourceArn` documents, owned by different services,
//! addressed by different ARN layouts and carrying different refusal classes), the WAY the
//! resource fails to be there (an identifier no create ever minted, an ARN one identifier
//! away from a held resource, and a resource that existed and was deleted) and the operation
//! called. The controls are the resources their owners really hold, which bind through the
//! same call.
//!
//! The harness is the one in [`crate::wafv2_association_with_a_resource_no_owner_holds`], so
//! every call goes through the router's front door with the owning services mounted on the
//! same engine.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::elbv2_zonal_shift_managed_resource::elbv2_ok;
use crate::wafv2_association_with_a_resource_no_owner_holds::{
    emulator, given_load_balancer, given_user_pool, given_web_acl, json_rpc, listed_resources,
    refused_as, sibling_arn, waf_ok, NONEXISTENT_ITEM, REGION, UNAVAILABLE_ENTITY,
};

/// One protected resource that is not there, the kind it would have been, and the class the
/// association refuses that kind's unresolvable ARNs with.
struct Absent {
    case: &'static str,
    /// The `ResourceType` the kind is listed under (`ResourceType`'s own value set).
    resource_type: &'static str,
    /// The class `AssociateWebACL` answers for an unresolvable ARN of this kind.
    absent_association: &'static str,
    /// A well-formed ARN of that kind whose owning service holds no such resource.
    arn: String,
}

/// The id of the user pool the ARN `arn` names: the last field of
/// `arn:<partition>:cognito-idp:<region>:<account>:userpool/<user-pool-id>`.
fn user_pool_id(arn: &str) -> String {
    arn.rsplit('/')
        .next()
        .unwrap_or_else(|| panic!("{arn} must name a user pool"))
        .to_string()
}

/// Delete the load balancer `arn` through the API of the service that owns it, so its ARN
/// stays well formed and names nothing.
async fn delete_load_balancer(router: &MultiServiceRouter, case: &str, arn: &str) {
    elbv2_ok(
        router,
        case,
        "DeleteLoadBalancer",
        &[("LoadBalancerArn", arn)],
    )
    .await;
}

/// Delete the user pool `id` through the API of the service that owns it.
async fn delete_user_pool(router: &MultiServiceRouter, case: &str, id: &str) {
    let (status, body) = json_rpc(
        router,
        "cognito-idp",
        "AWSCognitoIdentityProviderService.DeleteUserPool",
        json!({ "UserPoolId": id }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the setup DeleteUserPool must answer 200, got {status} with {body}"
    );
}

/// Every operation of the association surface addressed by a protected resource's ARN, the
/// body it takes for one, and the class it refuses an ARN nobody holds with: the association's
/// class is the one the resource KIND carries, while the reads report the binding's own
/// absence for every kind alike.
fn addressed_by_resource(
    web_acl_arn: &str,
    resource_arn: &str,
    absent_association: &'static str,
) -> Vec<(&'static str, Value, &'static str)> {
    vec![
        (
            "AssociateWebACL",
            json!({ "ResourceArn": resource_arn, "WebACLArn": web_acl_arn }),
            absent_association,
        ),
        (
            "GetWebACLForResource",
            json!({ "ResourceArn": resource_arn }),
            NONEXISTENT_ITEM,
        ),
        (
            "DisassociateWebACL",
            json!({ "ResourceArn": resource_arn }),
            NONEXISTENT_ITEM,
        ),
    ]
}

/// A resource nobody holds is refused in the class its KIND carries, by every operation
/// addressed by its ARN, however the resource came not to exist — and the refusal does not
/// change class, become a success or leave a binding when the call is made again.
#[tokio::test]
async fn the_refusal_class_for_an_absent_resource_follows_its_kind_and_not_the_request() {
    let router = emulator();
    let web_acl = given_web_acl(&router, "class-acl").await;

    // The controls: one resource per kind that its owner really holds, bound through the very
    // call every row below is refused by.
    let held_balancer =
        given_load_balancer(&router, "a held Application Load Balancer", "class-alb", 93).await;
    let held_pool = given_user_pool(&router, "class-pool").await;
    for (case, resource_arn) in [
        ("a held Application Load Balancer", &held_balancer),
        ("a held Amazon Cognito user pool", &held_pool),
    ] {
        waf_ok(
            &router,
            "AssociateWebACL",
            json!({ "ResourceArn": resource_arn, "WebACLArn": &web_acl }),
        )
        .await;
        let reported = waf_ok(
            &router,
            "GetWebACLForResource",
            json!({ "ResourceArn": resource_arn }),
        )
        .await;
        assert_eq!(
            reported["WebACL"]["ARN"].as_str(),
            Some(web_acl.as_str()),
            "case {case:?}: the held resource must report the web ACL {web_acl}, got {reported}"
        );
    }

    // A load balancer and a user pool that existed and were deleted: their ARNs are the ones
    // their owners minted, and nothing holds the resources any more.
    let deleted_balancer =
        given_load_balancer(&router, "a deleted Application Load Balancer", "gone-alb", 94).await;
    delete_load_balancer(
        &router,
        "a deleted Application Load Balancer",
        &deleted_balancer,
    )
    .await;
    let deleted_pool = given_user_pool(&router, "gone-pool").await;
    delete_user_pool(
        &router,
        "a deleted Amazon Cognito user pool",
        &user_pool_id(&deleted_pool),
    )
    .await;

    let absent = [
        Absent {
            case: "a load balancer no create ever minted",
            resource_type: "APPLICATION_LOAD_BALANCER",
            absent_association: NONEXISTENT_ITEM,
            arn: sibling_arn(
                &held_balancer,
                "loadbalancer/app/never-made-alb/0f1e2d3c4b5a6978",
            ),
        },
        Absent {
            case: "a load balancer ARN one identifier away from a held one",
            resource_type: "APPLICATION_LOAD_BALANCER",
            absent_association: NONEXISTENT_ITEM,
            // The held load balancer's own resource field with its id replaced by one of the
            // same 16 hexadecimal digits Elastic Load Balancing mints ids in.
            arn: format!(
                "{}/{}",
                held_balancer
                    .rsplit_once('/')
                    .expect("a load balancer ARN carries its id after its name")
                    .0,
                "89abcdef01234567"
            ),
        },
        Absent {
            case: "a load balancer that was deleted",
            resource_type: "APPLICATION_LOAD_BALANCER",
            absent_association: NONEXISTENT_ITEM,
            arn: deleted_balancer.clone(),
        },
        Absent {
            case: "a user pool no create ever minted",
            resource_type: "COGNITO_USER_POOL",
            absent_association: UNAVAILABLE_ENTITY,
            // A pool id of the layout Amazon Cognito mints them in, `<region>_<suffix>`.
            arn: sibling_arn(&held_pool, &format!("userpool/{REGION}_neverMade1")),
        },
        Absent {
            case: "a user pool that was deleted",
            resource_type: "COGNITO_USER_POOL",
            absent_association: UNAVAILABLE_ENTITY,
            arn: deleted_pool.clone(),
        },
    ];

    let held_of = |resource_type: &str| -> String {
        match resource_type {
            "APPLICATION_LOAD_BALANCER" => held_balancer.clone(),
            _ => held_pool.clone(),
        }
    };

    for row in &absent {
        let case = row.case;
        assert_ne!(
            row.arn,
            held_of(row.resource_type),
            "case {case:?}: the absent ARN must name another resource than the held one"
        );

        // Every operation addressed by this ARN, and each of them TWICE: the class an absent
        // resource is refused in is a property of its kind, so a client that calls again
        // gets the same answer rather than another class or a success.
        for (operation, body, expected) in
            addressed_by_resource(&web_acl, &row.arn, row.absent_association)
        {
            for attempt in ["the first call", "the call repeated"] {
                let case = format!("{case}, {attempt}");
                refused_as(&router, &case, operation, body.clone(), expected).await;
            }
        }

        // None of those refusals bound anything: the web ACL is in front of exactly the
        // resource of this kind that really exists.
        let listed = listed_resources(&router, &web_acl, row.resource_type).await;
        assert_eq!(
            listed,
            vec![held_of(row.resource_type)],
            "case {case:?}: the web ACL must be in front of only the held resource, \
             got {listed:?}"
        );
    }
}
