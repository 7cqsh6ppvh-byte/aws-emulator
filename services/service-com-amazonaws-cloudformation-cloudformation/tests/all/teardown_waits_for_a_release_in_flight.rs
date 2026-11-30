// SPDX-License-Identifier: CC0-1.0

//! What a stack's DELETION does with a resource the owning service refuses to delete because
//! something ELSE still holds it — and that holder is itself on its way out.
//!
//! **The rule under test.** The service that owns a resource refuses to delete it while
//! something of its own still holds it: "if you attempt to delete a security group that is
//! associated with an instance or network interface, is referenced by another security group in
//! the same VPC, or has a VPC association, the operation fails with `DependencyViolation`"
//! (`DeleteSecurityGroup`), and "you must terminate all running instances in the subnet before
//! you can delete the subnet" (`DeleteSubnet`). A holder can itself be GOING AWAY — an instance
//! a caller has just terminated holds its subnet and its groups until the service that owns it
//! has finished releasing it — and a deletion is not finished while that is going on:
//! `DELETE_IN_PROGRESS` is the status a stack's deletion sits in until its resources are gone.
//! So a deletion ASKS AGAIN while that refusal stands, and `DELETE_FAILED` is left for a
//! refusal that OUTLIVES the release: a resource the owning service would not delete, not one
//! it had not let go of yet.
//!
//! The rows differ along what the rule generalises over: whether the holder is on its way out
//! (a terminated instance, whose release lands inside the deletion) or STAYING (a running one,
//! where the same refusal stands however often it is asked and the stack reports it) — and, for
//! the staying one, that the deletion a client retries once the holder is gone goes through,
//! which is what says the re-asking did not paper the dependency over.
//!
//! A refusal about the resource's OWN state is a different class and is not re-asked at all —
//! `cloudformation_provisions_stack_resources.rs` (in the router's own suites) pins that a
//! stream the owning service will not delete while it is still creating fails the stack on the
//! spot.
//!
//! Everything goes through the one router `stack_lifecycle.rs` builds: CloudFormation over
//! awsQuery, Amazon EC2 over its own ec2Query wire.

use std::time::{Duration, Instant};

use smithy_server_runtime::MultiServiceRouter;

use crate::stack_lifecycle::{
    call, create_stack, ec2, member, output_value, router, settled_stack, xml_text,
};

/// The zone the stack's subnet is placed in, and the image and type the instance that holds it
/// is launched with.
const ZONE: &str = "us-east-1a";
const IMAGE_ID: &str = "ami-0abcdef1234567890";
const INSTANCE_TYPE: &str = "t3.micro";

/// The code Amazon EC2 answers a delete with when something else still holds the resource.
const DEPENDENCY_VIOLATION: &str = "DependencyViolation";

/// The `InstanceState$Name` of an instance Amazon EC2 has finished releasing.
const TERMINATED: &str = "terminated";

/// How long a look for a clock-owed move keeps looking, and how often it looks. Generous and
/// only here so a failure is a failure rather than a hang: every wait below looks for its
/// CONDITION, so a loaded host delays a row instead of breaking it.
const DEADLINE: Duration = Duration::from_secs(120);
const POLL: Duration = Duration::from_millis(50);

/// The network stack every row deploys: a VPC, one subnet of it and one security group — the
/// resources an instance launched into them HOLDS.
const NETWORK: &str = r#"{"Resources":{
  "Vpc":{"Type":"AWS::EC2::VPC","Properties":{"CidrBlock":"10.70.0.0/16"}},
  "Subnet":{"Type":"AWS::EC2::Subnet","Properties":{
    "VpcId":{"Ref":"Vpc"},"CidrBlock":"10.70.1.0/24","AvailabilityZone":"us-east-1a"}},
  "Sg":{"Type":"AWS::EC2::SecurityGroup","Properties":{
    "GroupDescription":"the instances of the network","VpcId":{"Ref":"Vpc"}}}},
  "Outputs":{
    "VpcId":{"Value":{"Ref":"Vpc"}},
    "SubnetId":{"Value":{"Ref":"Subnet"}},
    "SgId":{"Value":{"Ref":"Sg"}}}}"#;

/// One row: the stack it deploys and whether the instance holding the stack's network is
/// RELEASED before the deletion, with the status that deletion must then settle in.
struct Row {
    case: &'static str,
    stack: &'static str,
    /// Whether the instance is terminated before `DeleteStack` — the holder on its way out.
    released: bool,
    settles: &'static str,
}

/// One awsQuery call to CloudFormation that must be served.
async fn cfn(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    params: &[(String, String)],
) -> String {
    let (code, body) = call(router, action, params).await;
    assert_eq!(
        code, 200,
        "case {case:?}: {action} must answer 200, got {code} {body}"
    );
    body
}

/// One ec2Query call that must be served.
async fn ec2_ok(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    params: &[(&str, &str)],
) -> String {
    let (code, body) = ec2(router, action, params).await;
    assert_eq!(
        code, 200,
        "case {case:?}: {action} must answer 200, got {code} {body}"
    );
    body
}

/// Launch one instance into `subnet_id` behind `group_id`, answering the id Amazon EC2 minted
/// for it — the resource that then HOLDS both.
async fn instance_in(
    router: &MultiServiceRouter,
    case: &str,
    subnet_id: &str,
    group_id: &str,
) -> String {
    let body = ec2_ok(
        router,
        case,
        "RunInstances",
        &[
            ("ImageId", IMAGE_ID),
            ("InstanceType", INSTANCE_TYPE),
            ("MinCount", "1"),
            ("MaxCount", "1"),
            ("SubnetId", subnet_id),
            ("SecurityGroupId.1", group_id),
            ("Placement.AvailabilityZone", ZONE),
        ],
    )
    .await;
    xml_text(&body, "instanceId")
        .unwrap_or_else(|| panic!("case {case:?}: RunInstances reports the instance it launched"))
}

/// The `InstanceState$Name` Amazon EC2 reports for `instance_id`.
async fn instance_state(router: &MultiServiceRouter, case: &str, instance_id: &str) -> String {
    let body = ec2_ok(
        router,
        case,
        "DescribeInstances",
        &[("InstanceId.1", instance_id)],
    )
    .await;
    crate::stack_lifecycle::xml_blocks(&body, "instanceState")
        .first()
        .and_then(|state| xml_text(state, "name"))
        .unwrap_or_default()
}

/// Whether Amazon EC2 still holds the security group `group_id`.
async fn group_is_held(router: &MultiServiceRouter, group_id: &str) -> bool {
    let (code, _) = ec2(
        router,
        "DescribeSecurityGroups",
        &[("GroupId.1", group_id)],
    )
    .await;
    code == 200
}

/// Read the stack until it reports a status no operation is in flight in, answering that body.
/// By STACK ID, which is how a stack whose deletion completed is read at all.
async fn settled(router: &MultiServiceRouter, case: &str, stack_id: &str) -> String {
    settled_stack(router, case, stack_id).await
}

/// Every `ResourceStatusReason` the stack's event stream carries.
async fn reasons(router: &MultiServiceRouter, case: &str, stack_id: &str) -> Vec<String> {
    let body = cfn(
        router,
        case,
        "DescribeStackEvents",
        &[member("StackName", stack_id)],
    )
    .await;
    crate::stack_lifecycle::xml_texts(&body, "ResourceStatusReason")
}

/// Deploy the network, put an instance behind it, and delete the stack once — with the instance
/// released first or left running, as the row says.
async fn teardown(row: &Row) {
    let case = row.case;
    let router = router();
    let (code, created) = create_stack(&router, row.stack, NETWORK, &[]).await;
    assert_eq!(
        code, 200,
        "case {case:?}: CreateStack must be accepted, got {code} {created}"
    );
    // Addressed by stack ID from here on: a deletion that completes takes the stack out of the
    // live set a name resolves against.
    let stack_id = xml_text(&created, "StackId")
        .unwrap_or_else(|| panic!("case {case:?}: CreateStack reports the stack id"));
    let described = settled(&router, case, &stack_id).await;
    assert_eq!(
        xml_text(&described, "StackStatus").as_deref(),
        Some("CREATE_COMPLETE"),
        "case {case:?}: the network must be created; the stack recorded {:?}",
        reasons(&router, case, &stack_id).await
    );
    let subnet_id = output_value(&described, "SubnetId")
        .unwrap_or_else(|| panic!("case {case:?}: no SubnetId output in {described}"));
    let group_id = output_value(&described, "SgId")
        .unwrap_or_else(|| panic!("case {case:?}: no SgId output in {described}"));

    let instance_id = instance_in(&router, case, &subnet_id, &group_id).await;
    if row.released {
        // The holder is on its way OUT: the terminate is asked for and the release itself is a
        // move the clock owes, so it lands while the deletion below is asking.
        ec2_ok(
            &router,
            case,
            "TerminateInstances",
            &[("InstanceId.1", &instance_id)],
        )
        .await;
    }

    cfn(
        &router,
        case,
        "DeleteStack",
        &[member("StackName", row.stack)],
    )
    .await;
    let described = settled(&router, case, &stack_id).await;
    assert_eq!(
        xml_text(&described, "StackStatus").as_deref(),
        Some(row.settles),
        "case {case:?}: the deletion must settle in {:?}; the stack recorded {:?}",
        row.settles,
        reasons(&router, case, &stack_id).await
    );

    if row.released {
        // The deletion went through, so the service that owned the resources no longer holds
        // them.
        assert!(
            !group_is_held(&router, &group_id).await,
            "case {case:?}: Amazon EC2 must no longer hold {group_id} once the stack is gone"
        );
        return;
    }

    // The refusal OUTLIVED the re-asking, so it is the stack's failure — reported with the
    // owning service's own refusal — and the resources are all still there.
    let recorded = reasons(&router, case, &stack_id).await;
    assert!(
        recorded
            .iter()
            .any(|reason| reason.contains(DEPENDENCY_VIOLATION)),
        "case {case:?}: the refused resource's event must carry Amazon EC2's own refusal, got \
         {recorded:?}"
    );
    assert!(
        group_is_held(&router, &group_id).await,
        "case {case:?}: {group_id} must survive the refused deletion"
    );

    // ...and once the holder really is gone, the deletion a client retries goes through: the
    // re-asking above papered nothing over.
    ec2_ok(
        &router,
        case,
        "TerminateInstances",
        &[("InstanceId.1", &instance_id)],
    )
    .await;
    let deadline = Instant::now() + DEADLINE;
    loop {
        let state = instance_state(&router, case, &instance_id).await;
        if state == TERMINATED {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: Amazon EC2 must release {instance_id}, which reports {state:?}"
        );
        tokio::time::sleep(POLL).await;
    }
    cfn(
        &router,
        case,
        "DeleteStack",
        &[member("StackName", &stack_id)],
    )
    .await;
    let described = settled(&router, case, &stack_id).await;
    assert_eq!(
        xml_text(&described, "StackStatus").as_deref(),
        Some("DELETE_COMPLETE"),
        "case {case:?}: the retried deletion must complete; the stack recorded {:?}",
        reasons(&router, case, &stack_id).await
    );
    assert!(
        !group_is_held(&router, &group_id).await,
        "case {case:?}: Amazon EC2 must no longer hold {group_id} once the stack is gone"
    );
}

/// The holder is on its way out: the deletion waits for the release and completes.
#[tokio::test]
async fn a_deletion_waits_for_the_release_of_what_still_holds_a_resource() {
    teardown(&Row {
        case: "the instance holding the network was terminated first",
        stack: "teardown-released-holder",
        released: true,
        settles: "DELETE_COMPLETE",
    })
    .await;
}

/// The holder is STAYING: the same refusal stands however often it is asked, so the stack
/// reports it — and the deletion retried once the holder is gone completes.
#[tokio::test]
async fn a_refusal_that_outlives_the_re_asking_is_the_stacks_failure() {
    teardown(&Row {
        case: "the instance holding the network is still running",
        stack: "teardown-staying-holder",
        released: false,
        settles: "DELETE_FAILED",
    })
    .await;
}
