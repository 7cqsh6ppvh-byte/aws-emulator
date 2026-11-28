// SPDX-License-Identifier: CC0-1.0

//! Which refusal a change to a VPC endpoint earns when the id it ADDRESSES names no
//! endpoint of the account AND the change it asks for is itself bad.
//!
//! THE RULE: a call that addresses one resource resolves that resource before any member of
//! the change it asks for is judged, so an id the account holds no endpoint under is refused
//! with the modelled `ResourceNotFoundException` ("The VPC endpoint doesn't exist, or you
//! don't have access to it.") whatever else the request carries — a caller that names no
//! endpoint is told that, not which of its subnets or security groups would also have been
//! wrong. It is the order every other change to a resource of this service is judged in
//! (`UpdateDomainConfig` resolves its domain before the placement a change names).
//!
//! The rows span what the rule generalises over: WHICH member of the change is bad (an
//! unknown subnet, a malformed security-group id, a well-formed group id no account holds,
//! and several at once), and HOW the id names no endpoint (one nothing minted and one that
//! was released). The control is the change whose defect is a fact of the ID SPACE alone —
//! a value that is no security-group id at all — sent against an endpoint that DOES exist,
//! which is refused with a `ValidationException`: so what the rows pin is the ORDER the two
//! refusals are decided in and not that the members go unchecked. (A subnet or a group the
//! account's network has no record of is refused on what the service that OWNS them
//! ANSWERED, and this harness mounts no such service, so those members are judged against
//! silence here.)
//!
//! Every case drives the real wire path through the multi-service router, so what is
//! asserted is what a client sees.

use serde_json::{json, Value};
use service_com_amazonaws_opensearch_amazonopensearchservice::state::{
    ENDPOINT_INACCESSIBLE, VPC_ENDPOINT_STATUS_ACTIVE,
};

use super::domain_lifecycle::{error_code, poll_until, Emulator, RECORDED_NOT_FOUND_STATUS};
use super::vpc_endpoints::{create_endpoint, delete_endpoint, member, minted, vpc_domain};
use super::vpc_endpoint_updates::{read_endpoint, update_endpoint};

/// The subnets and security groups every endpoint here is created with, all of which the
/// account's network holds.
fn created_with() -> Value {
    json!({
        "SubnetIds": ["subnet-0aaa0000000000001"],
        "SecurityGroupIds": ["sg-0aaa0000000000001"],
    })
}

/// One endpoint on a VPC-provisioned domain, polled until the clock has settled its create,
/// answering its id — the state an update is served from.
async fn settled_endpoint(emulator: &Emulator, domain: &str) -> String {
    let arn = vpc_domain(emulator, domain).await;
    let case = "an endpoint created for an addressed update";
    let answer = create_endpoint(
        emulator,
        json!({ "DomainArn": arn, "VpcOptions": created_with() }),
    )
    .await;
    let id = member(&minted(&answer, case), "VpcEndpointId", case);
    // The create's own span falls due on its own: what the case waits for is the CONDITION
    // that the endpoint is idle again, never a fixed stretch of time.
    poll_until(&format!("the create of endpoint {id:?} settles"), || {
        let id = id.clone();
        async move { read_endpoint(emulator, &id).await["Status"] == json!(VPC_ENDPOINT_STATUS_ACTIVE) }
    })
    .await;
    id
}

/// The changes a row sends: a case name and the `VpcOptions` it carries, each of which names
/// a subnet or a security group a change cannot be applied with.
fn bad_changes() -> Vec<(&'static str, Value)> {
    vec![
        (
            "a subnet the account's network has no record of",
            json!({ "SubnetIds": ["subnet-00000000000000000"] }),
        ),
        (
            "a value that is no security-group id at all",
            json!({ "SecurityGroupIds": ["not-a-group"] }),
        ),
        (
            "a well-formed security-group id no account holds",
            json!({ "SecurityGroupIds": ["sg-00000000000000000"] }),
        ),
        (
            "a bad subnet and a bad group at once",
            json!({
                "SubnetIds": ["subnet-00000000000000000"],
                "SecurityGroupIds": ["not-a-group"],
            }),
        ),
    ]
}

#[tokio::test]
async fn an_unknown_endpoint_is_refused_before_the_change_it_asks_for_is_judged() {
    let emulator = Emulator::new();
    let present = settled_endpoint(&emulator, "endpoint-addressing-present").await;

    // The second way an id names no endpoint: one that was minted and then released.
    let released = settled_endpoint(&emulator, "endpoint-addressing-released").await;
    let gone = delete_endpoint(&emulator, &released).await;
    assert_eq!(
        gone.status, 200,
        "case DeleteVpcEndpoint({released:?}): expected 200, got {} with {:?}",
        gone.status, gone.body
    );

    let missing: Vec<(&str, String)> = vec![
        ("an id nothing minted", "aos-0123456789abcdef".to_owned()),
        ("an endpoint that was released", released),
    ];

    for (change_case, vpc_options) in bad_changes() {
        for (id_case, id) in &missing {
            let case = format!("{id_case} given {change_case}");
            let answer = update_endpoint(&emulator, id, &vpc_options).await;
            assert_eq!(
                (answer.status, error_code(&answer).as_str()),
                (RECORDED_NOT_FOUND_STATUS, "ResourceNotFoundException"),
                "case {case:?}: expected the missing-endpoint refusal, got {} with {:?}",
                answer.status,
                answer.body
            );
            assert_eq!(
                answer.body["message"].as_str(),
                Some(ENDPOINT_INACCESSIBLE),
                "case {case:?}: expected the sentence a call addressing one endpoint states, \
                 got {:?}",
                answer.body
            );
        }
    }

    // The control: the change whose defect rests on the id space alone, sent against the
    // endpoint that DOES exist, is refused for that member — so the rows above are about the
    // ORDER the two refusals are decided in and not about a member going unchecked.
    let malformed = json!({ "SecurityGroupIds": ["not-a-group"] });
    let answer = update_endpoint(&emulator, &present, &malformed).await;
    assert_eq!(
        (answer.status, error_code(&answer).as_str()),
        (400, "ValidationException"),
        "case a malformed group against an endpoint that exists: expected the member's own \
         refusal, got {} with {:?}",
        answer.status,
        answer.body
    );

    // Nothing any refused call asked for was applied: the endpoint that exists still carries
    // exactly the options it was created with.
    let read = read_endpoint(&emulator, &present).await;
    assert_eq!(
        (
            read["VpcOptions"]["SubnetIds"].clone(),
            read["VpcOptions"]["SecurityGroupIds"].clone(),
        ),
        (
            created_with()["SubnetIds"].clone(),
            created_with()["SecurityGroupIds"].clone(),
        ),
        "case an endpoint no refused call changed: expected the created options, got {read:?}"
    );
}
