// SPDX-License-Identifier: CC0-1.0

//! How `DescribeIpamResourceDiscoveries` words an `IpamResourceDiscoveryId` the account holds
//! no discovery for, over the wire this service speaks (`ec2Query`, through the crate's shared
//! [`super::ec2_query`] harness).
//!
//! RULE: which sentence an `Invalid<Kind>.NotFound` refusal carries is a fact of the OPERATION
//! that raises it, not of the id kind it resolved: the DESCRIBE of the IPAM resource
//! discoveries names the resource in prose with the id parenthesised and the sentence closed by
//! a period — `The IPAM resource discovery (<id>) does not exist.` — while the operations that
//! mutate a discovery or read THROUGH one quote the id after its id-type token — `The
//! ipam-resource-discovery ID '<id>' does not exist`. Both carry the code
//! `InvalidIpamResourceDiscoveryId.NotFound` at HTTP 400, and neither refusal writes anything.
//!
//! The rows differ along what the rule generalises over: the id's digit count (the length EC2
//! mints at, longer, and shorter), its digits (all-zero and mixed), and how many ids one
//! request names — crossed, for each id, with the sibling operation that words the same absence
//! its own way.

use ec2::state::INVALID_IPAM_RESOURCE_DISCOVERY_ID_NOT_FOUND;
use service_com_amazonaws_ec2_amazonec2 as ec2;

use super::ec2_query::{call, element, error_code, error_message};
use super::wire::param;

/// The Region every call here is signed for; the IPAM store is per account, so the Region only
/// selects the ec2Query envelope.
const REGION: &str = "us-east-1";

/// Well-formed `ipam-res-disco-` ids the account holds no discovery for: the 17-hex-digit
/// length EC2 mints at, a shorter run, a longer run, and the all-zero one — the digit count is
/// not part of what makes a value readable on this surface, so each is looked up and each is
/// absent.
const ABSENT: [&str; 4] = [
    "ipam-res-disco-0a1b2c3d4e5f60718",
    "ipam-res-disco-0a1b2c3d",
    "ipam-res-disco-0a1b2c3d4e5f607182a3b",
    "ipam-res-disco-0000000000000000",
];

/// The sentence the DESCRIBE words an absent discovery with, spelled out here rather than taken
/// from the crate, so a changed rule fails this suite.
fn described(id: &str) -> String {
    format!("The IPAM resource discovery ({id}) does not exist.")
}

/// The sentence the operations that MUTATE a discovery word the same absence with.
fn mutated(id: &str) -> String {
    format!("The ipam-resource-discovery ID '{id}' does not exist")
}

#[tokio::test]
async fn the_describe_words_an_absent_discovery_in_its_own_sentence() {
    let (router, _engine) = super::ec2_query::emulator();

    // A discovery the account really holds, so what the rows below name is ABSENCE rather than
    // a surface that resolves nothing at all.
    let (status, body) = call(&router, REGION, "CreateIpamResourceDiscovery", &[]).await;
    assert_eq!(
        status, 200,
        "the create must be served, got {status} with body {body}"
    );
    let held = element(&body, "ipamResourceDiscoveryId")
        .unwrap_or_else(|| panic!("the create must report the discovery it minted, got {body}"));

    for absent in ABSENT {
        let case = format!("DescribeIpamResourceDiscoveries over {absent}");
        let (status, body) = call(
            &router,
            REGION,
            "DescribeIpamResourceDiscoveries",
            &[param("IpamResourceDiscoveryId.1", absent)],
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with body {body}"
        );
        let code = error_code(&body);
        assert_eq!(
            code, INVALID_IPAM_RESOURCE_DISCOVERY_ID_NOT_FOUND,
            "case {case:?}: expected {INVALID_IPAM_RESOURCE_DISCOVERY_ID_NOT_FOUND:?}, got \
             {code:?} in {body}"
        );
        let message = error_message(&body);
        assert_eq!(
            message,
            described(absent),
            "case {case:?}: expected the refusal {:?}, got {message:?}",
            described(absent)
        );

        // The id named BESIDE one the account holds is refused the same way: the describe is
        // not narrowed to the rows it could resolve.
        let case = format!("DescribeIpamResourceDiscoveries over {absent} beside {held}");
        let (status, body) = call(
            &router,
            REGION,
            "DescribeIpamResourceDiscoveries",
            &[
                param("IpamResourceDiscoveryId.1", &held),
                param("IpamResourceDiscoveryId.2", absent),
            ],
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with body {body}"
        );
        let message = error_message(&body);
        assert_eq!(
            message,
            described(absent),
            "case {case:?}: expected the refusal {:?}, got {message:?}",
            described(absent)
        );

        // And the sibling operations keep their own wording for the SAME absent id, which is
        // what scopes the rule to the operation rather than to the id kind.
        for action in ["ModifyIpamResourceDiscovery", "DeleteIpamResourceDiscovery"] {
            let case = format!("{action} over {absent}");
            let (status, body) = call(
                &router,
                REGION,
                action,
                &[param("IpamResourceDiscoveryId", absent)],
            )
            .await;
            assert_eq!(
                status, 400,
                "case {case:?}: expected HTTP 400, got {status} with body {body}"
            );
            let code = error_code(&body);
            assert_eq!(
                code, INVALID_IPAM_RESOURCE_DISCOVERY_ID_NOT_FOUND,
                "case {case:?}: expected {INVALID_IPAM_RESOURCE_DISCOVERY_ID_NOT_FOUND:?}, got \
                 {code:?} in {body}"
            );
            let message = error_message(&body);
            assert_eq!(
                message,
                mutated(absent),
                "case {case:?}: expected the refusal {:?}, got {message:?}",
                mutated(absent)
            );
        }
    }

    // The discovery the account holds is still reported: every refusal above wrote nothing.
    let (status, body) = call(
        &router,
        REGION,
        "DescribeIpamResourceDiscoveries",
        &[param("IpamResourceDiscoveryId.1", &held)],
    )
    .await;
    assert_eq!(
        status, 200,
        "the discovery the account holds must still be reported, got {status} with body {body}"
    );
    assert_eq!(
        element(&body, "ipamResourceDiscoveryId").as_deref(),
        Some(held.as_str()),
        "the discovery the account holds must still be reported, got {body}"
    );
}
