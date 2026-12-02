// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the security groups a mount target's NETWORK INTERFACE carries: how
//! many of them one interface may carry, and that each one is a group the account's network
//! really has in that mount target's VPC.
//!
//! Every case drives the real wire path — a `restJson1` HTTP request through the
//! multi-service router into the mounted service — so what is asserted is what a client
//! sees. The harness, the subnets Amazon EC2 answers for, the security groups it mints and
//! the `available` file system come from [`super::harness`]; this suite adds no second copy
//! of any of them.
//!
//! The rules under test:
//!
//! * The groups a request names for a mount target are attached to the ONE elastic network
//!   interface it is reached through, so how many of them a request may name is the value the
//!   account's "Security groups per network interface" quota is in force at — not the
//!   modelled `SecurityGroups` list ceiling. A request naming more is refused with
//!   `SecurityGroupLimitExceeded` (HTTP 400) and writes nothing: the set in effect stays the
//!   one the last ACCEPTED request left, and a refused create mints no mount target. The same
//!   request is served once the account raises that quota.
//! * A security group is Amazon EC2's resource, so a request naming one the account has no
//!   group for in the mount target's VPC is refused with `SecurityGroupNotFound` (HTTP 400),
//!   naming the identifier it could not resolve, and writes nothing either.
//!
//! The rows differ along what the rules generalise over: how many groups are named (every
//! count from none up to the quota, and several past it, including the modelled list
//! ceiling), WHICH call names them (the create of a mount target and the modification of its
//! groups), which of the named groups the account does not have (one alone, one among
//! several, one of another VPC), and what the account's quota is in force at.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::harness::{Emulator, Reply};

/// AWS's published DEFAULT value for the account quota this ceiling is: "Security groups
/// per network interface", `L-2AFB9258` of the `vpc` service code, whose default value is 5
/// and which is adjustable (what `service-quotas list-aws-default-service-quotas
/// --service-code vpc` reports). Stated here rather than read from the crate, so a change
/// to either side fails this suite.
const DEFAULT_GROUPS_PER_INTERFACE: usize = 5;

/// The Service Quotas identifiers of that quota, which the increase below is asked for.
const QUOTA_SERVICE_CODE: &str = "vpc";
const QUOTA_CODE: &str = "L-2AFB9258";

/// The modelled upper bound of the `SecurityGroups` list itself
/// (`smithy_query(query="operation",operation="ModifyMountTargetSecurityGroups")` ->
/// `SecurityGroups` `@length 0..100`). It is the API ceiling, far above the quota, so a list
/// this long is refused by the QUOTA rather than by the request walk.
const MODELLED_LIST_CEILING: usize = 100;

/// The sentence AWS answers `SecurityGroupLimitExceeded` with. The whole statement is fixed
/// text: it carries no id, count or limit from the request or from state.
const LIMIT_MESSAGE: &str = "The maximum number of security groups per interface has been reached.";

/// The sentence `SecurityGroupNotFound` carries, whose one variable part is the identifier
/// the request named.
fn not_found_message(group_id: &str) -> String {
    format!("The security group '{group_id}' does not exist")
}

/// The first `how_many` of `pool`, for a case that names part of what the account has.
fn first(pool: &[String], how_many: usize) -> Vec<String> {
    pool[..how_many].to_vec()
}

/// A `SecurityGroups` request body naming `groups`.
fn groups_body(groups: &[String]) -> Value {
    json!({ "SecurityGroups": groups })
}

/// The security groups `DescribeMountTargetSecurityGroups` reports for one mount target —
/// the STORED set, which is what a refused write must leave alone.
async fn stored_groups(efs: &Emulator, mount_target_id: &str, case: &str) -> Vec<String> {
    let read = efs
        .describe_mount_target_security_groups(mount_target_id)
        .await;
    assert_eq!(
        read.status, 200,
        "case {case:?}: reading the groups in effect must be served, got {} {:?}",
        read.status, read.body
    );
    read.get("SecurityGroups")
        .as_array()
        .map(|groups| {
            groups
                .iter()
                .map(|group| group.as_str().unwrap_or_default().to_string())
                .collect()
        })
        .unwrap_or_default()
}

/// Assert `reply` is a modelled refusal of a security-group list: HTTP 400, the error shape
/// named in `x-amzn-errortype` and in `ErrorCode`, and the sentence that error states.
fn assert_refused(reply: &Reply, case: &str, error: &str, message: &str) {
    assert_eq!(
        reply.status, 400,
        "case {case:?}: expected HTTP 400, got {} {:?}",
        reply.status, reply.body
    );
    assert_eq!(
        reply.error_type.as_deref(),
        Some(error),
        "case {case:?}: expected the error type to name {error}, got {:?}",
        reply.error_type
    );
    assert_eq!(
        reply.string("ErrorCode"),
        error,
        "case {case:?}: expected ErrorCode {error}, got {:?}",
        reply.body
    );
    assert_eq!(
        reply.string("Message"),
        message,
        "case {case:?}: expected {message:?}, got {:?}",
        reply.get("Message")
    );
    assert!(
        reply.body_len > 0,
        "case {case:?}: a refusal carries a body, got {} byte(s)",
        reply.body_len
    );
}

/// Assert `reply` is the refusal of a list longer than one interface carries.
fn assert_over_quota(reply: &Reply, case: &str) {
    assert_refused(reply, case, "SecurityGroupLimitExceeded", LIMIT_MESSAGE);
}

/// One mount target of a fresh `available` file system, placed in a subnet the account has
/// and carrying `groups`, answering with its id.
async fn mount_target_with(efs: &Emulator, token: &str, groups: &[String]) -> String {
    let file_system_id = efs.available_file_system(token).await;
    let subnet = efs.account_subnet(0).await;
    let created = efs
        .create_mount_target(json!({
            "FileSystemId": file_system_id,
            "SubnetId": subnet.subnet_id,
            "SecurityGroups": groups,
        }))
        .await;
    assert_eq!(
        created.status, 200,
        "creating the mount target for {token}: expected 200, got {} {:?}",
        created.status, created.body
    );
    created.string("MountTargetId")
}

#[tokio::test]
async fn modifying_more_groups_than_one_interface_carries_is_refused_and_writes_nothing() {
    let efs = Emulator::new();
    let subnet = efs.account_subnet(0).await;
    // Every group named below is one Amazon EC2 minted in the VPC the mount target is placed
    // in, so what the cases vary is the COUNT and nothing else.
    let pool = efs
        .account_security_groups(&subnet.vpc_id, "efs-quota-modify", MODELLED_LIST_CEILING)
        .await;
    let mount_target_id = mount_target_with(&efs, "sg-quota-modify", &first(&pool, 1)).await;

    // Every count from none up to the quota is served, and the read answers exactly that
    // set, element for element and in order.
    for how_many in 0..=DEFAULT_GROUPS_PER_INTERFACE {
        let case = format!("a modify naming {how_many} security group(s)");
        let named = first(&pool, how_many);
        let modified = efs
            .modify_mount_target_security_groups(&mount_target_id, groups_body(&named))
            .await;
        assert_eq!(
            modified.status, 204,
            "case {case:?}: expected 204, got {} {:?}",
            modified.status, modified.body
        );
        assert_eq!(
            modified.body_len, 0,
            "case {case:?}: expected an empty body, got {} byte(s)",
            modified.body_len
        );
        assert_eq!(
            stored_groups(&efs, &mount_target_id, &case).await,
            named,
            "case {case:?}: the read must answer exactly the set the modify named"
        );
    }

    // The set the last ACCEPTED request left, which every refusal below must preserve.
    let in_effect = first(&pool, DEFAULT_GROUPS_PER_INTERFACE);

    // One past the quota, well past it, and at the modelled list ceiling: each is refused
    // and the set in effect is unchanged, read back through the operation that reports it.
    for how_many in [
        DEFAULT_GROUPS_PER_INTERFACE + 1,
        DEFAULT_GROUPS_PER_INTERFACE + 2,
        DEFAULT_GROUPS_PER_INTERFACE + 10,
        MODELLED_LIST_CEILING,
    ] {
        let case = format!("a modify naming {how_many} security groups");
        let refused = efs
            .modify_mount_target_security_groups(&mount_target_id, groups_body(&first(&pool, how_many)))
            .await;
        assert_over_quota(&refused, &case);
        assert_eq!(
            stored_groups(&efs, &mount_target_id, &case).await,
            in_effect,
            "case {case:?}: a refused modify must leave the set in effect as it was"
        );
    }

    // And the mount target can still be changed after the refusals: a request back inside
    // the quota is served and is what the read then reports.
    let case = "a modify back inside the quota";
    let after = first(&pool, 2);
    let served = efs
        .modify_mount_target_security_groups(&mount_target_id, groups_body(&after))
        .await;
    assert_eq!(
        served.status, 204,
        "case {case:?}: expected 204, got {} {:?}",
        served.status, served.body
    );
    assert_eq!(
        stored_groups(&efs, &mount_target_id, case).await,
        after,
        "case {case:?}: expected the groups it named"
    );
}

#[tokio::test]
async fn creating_a_mount_target_with_more_groups_than_one_interface_carries_mints_nothing() {
    let efs = Emulator::new();
    let file_system_id = efs.available_file_system("sg-quota-create").await;
    let subnet = efs.account_subnet(0).await;
    let pool = efs
        .account_security_groups(&subnet.vpc_id, "efs-quota-create", MODELLED_LIST_CEILING)
        .await;

    // Past the quota: each create is refused and mints no mount target at all, which the
    // file system's own listing is what says.
    for how_many in [
        DEFAULT_GROUPS_PER_INTERFACE + 1,
        DEFAULT_GROUPS_PER_INTERFACE + 7,
        MODELLED_LIST_CEILING,
    ] {
        let case = format!("a create naming {how_many} security groups");
        let refused = efs
            .create_mount_target(json!({
                "FileSystemId": file_system_id,
                "SubnetId": subnet.subnet_id,
                "SecurityGroups": first(&pool, how_many),
            }))
            .await;
        assert_over_quota(&refused, &case);
        let listed = efs
            .describe_mount_targets(&format!("FileSystemId={file_system_id}"))
            .await;
        assert_eq!(
            listed.get("MountTargets"),
            &json!([]),
            "case {case:?}: a refused create must mint no mount target, got {:?}",
            listed.body
        );
    }

    // Inside the quota the create is served and the mount target carries exactly the groups
    // it named — one mount target per Availability Zone, so each count is a file system of
    // its own.
    for how_many in 0..=DEFAULT_GROUPS_PER_INTERFACE {
        let case = format!("a create naming {how_many} security group(s)");
        let named = first(&pool, how_many);
        let mount_target_id =
            mount_target_with(&efs, &format!("sg-quota-create-{how_many}"), &named).await;
        assert_eq!(
            stored_groups(&efs, &mount_target_id, &case).await,
            named,
            "case {case:?}: expected the mount target to carry the groups the create named"
        );
    }
}

/// RULE: a security group is Amazon EC2's resource, so the groups a mount target's interface
/// may carry are the ones the account has in that mount target's VPC: a request naming any
/// other is refused with `SecurityGroupNotFound`, naming the identifier it could not resolve,
/// and leaves the set in effect alone.
#[tokio::test]
async fn a_security_group_the_account_does_not_have_is_refused() {
    let efs = Emulator::new();
    let subnet = efs.account_subnet(0).await;
    let held = efs
        .account_security_groups(&subnet.vpc_id, "efs-sg-held", 2)
        .await;
    // A group of ANOTHER VPC of the same account: it exists, but not in the network the
    // mount target's interface stands in.
    let other_vpc = efs
        .ec2()
        .create_vpc()
        .cidr_block("10.199.0.0/16")
        .send()
        .await
        .expect("EC2 must create the VPC");
    let other_vpc_id = other_vpc
        .vpc()
        .and_then(|vpc| vpc.vpc_id())
        .expect("EC2 must mint a VPC id")
        .to_string();
    let elsewhere = efs
        .account_security_groups(&other_vpc_id, "efs-sg-elsewhere", 1)
        .await;

    // A well-formed id no group of this account was ever minted under.
    let absent = "sg-0ffffffffffffffff".to_string();

    let mount_target_id = mount_target_with(&efs, "sg-not-found", &held).await;
    let rows: Vec<(String, Vec<String>, String)> = vec![
        (
            "the only group named is one the account does not have".to_string(),
            vec![absent.clone()],
            absent.clone(),
        ),
        (
            "one of several named groups is one the account does not have".to_string(),
            vec![held[0].clone(), absent.clone(), held[1].clone()],
            absent.clone(),
        ),
        (
            "a group of another VPC of the same account".to_string(),
            vec![held[0].clone(), elsewhere[0].clone()],
            elsewhere[0].clone(),
        ),
    ];

    for (case, named, unresolved) in rows {
        let refused = efs
            .modify_mount_target_security_groups(&mount_target_id, groups_body(&named))
            .await;
        assert_refused(
            &refused,
            &case,
            "SecurityGroupNotFound",
            &not_found_message(&unresolved),
        );
        assert_eq!(
            stored_groups(&efs, &mount_target_id, &case).await,
            held,
            "case {case:?}: a refused modify must leave the set in effect as it was"
        );

        // The create of a mount target resolves them the same way, and mints nothing.
        let file_system_id = efs
            .available_file_system(&format!("sg-not-found-{}", case.len()))
            .await;
        let create_refused = efs
            .create_mount_target(json!({
                "FileSystemId": file_system_id,
                "SubnetId": subnet.subnet_id,
                "SecurityGroups": named,
            }))
            .await;
        assert_refused(
            &create_refused,
            &format!("{case}, on the create"),
            "SecurityGroupNotFound",
            &not_found_message(&unresolved),
        );
        let listed = efs
            .describe_mount_targets(&format!("FileSystemId={file_system_id}"))
            .await;
        assert_eq!(
            listed.get("MountTargets"),
            &json!([]),
            "case {case:?}: a refused create must mint no mount target, got {:?}",
            listed.body
        );
    }
}

/// RULE: the ceiling is the ACCOUNT's quota rather than a number this service fixes, so
/// raising "Security groups per network interface" through Service Quotas' own
/// `RequestServiceQuotaIncrease` — the operation an account raises it with — makes the very
/// list that was refused acceptable, and a list past the RAISED value is still refused.
#[tokio::test]
async fn the_ceiling_is_the_account_quota_in_force() {
    let efs = Emulator::with_service_quotas();
    let subnet = efs.account_subnet(0).await;
    let raised = DEFAULT_GROUPS_PER_INTERFACE + 2;
    let pool = efs
        .account_security_groups(&subnet.vpc_id, "efs-quota-account", raised + 1)
        .await;
    let mount_target_id = mount_target_with(&efs, "sg-quota-account", &first(&pool, 1)).await;
    // The quota's own `Value` is a number rather than a count.
    let raised_value = f64::from(u32::try_from(raised).expect("the ceiling fits"));

    // While the published default is in force, a list past it is refused.
    let refused = efs
        .modify_mount_target_security_groups(&mount_target_id, groups_body(&first(&pool, raised)))
        .await;
    assert_over_quota(
        &refused,
        &format!("a modify naming {raised} groups while the default is in force"),
    );

    // The account raises the quota, through the service that owns it.
    let asked = efs
        .quotas_call(
            "RequestServiceQuotaIncrease",
            json!({
                "ServiceCode": QUOTA_SERVICE_CODE,
                "QuotaCode": QUOTA_CODE,
                "DesiredValue": raised,
            }),
        )
        .await;
    assert_eq!(
        asked.status, 200,
        "case the quota increase request: expected 200, got {} {:?}",
        asked.status, asked.body
    );
    // The decision the clock owes that request falls due on its own: the case looks again
    // until the raised value is IN FORCE, read through the operation that reports it.
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let read = efs
            .quotas_call(
                "GetServiceQuota",
                json!({ "ServiceCode": QUOTA_SERVICE_CODE, "QuotaCode": QUOTA_CODE }),
            )
            .await;
        if read.body["Quota"]["Value"].as_f64() == Some(raised_value) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the quota increase was never decided, last read {:?}",
            read.body
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    // ... and the SAME modify is now served, while one past the raised value is not.
    let case = format!("a modify naming {raised} groups under the raised quota");
    let under_raised = first(&pool, raised);
    let served = efs
        .modify_mount_target_security_groups(&mount_target_id, groups_body(&under_raised))
        .await;
    assert_eq!(
        served.status, 204,
        "case {case:?}: expected 204, got {} {:?}",
        served.status, served.body
    );
    assert_eq!(
        stored_groups(&efs, &mount_target_id, &case).await,
        under_raised,
        "case {case:?}: expected the groups it named"
    );

    let past_the_raised = efs
        .modify_mount_target_security_groups(&mount_target_id, groups_body(&first(&pool, raised + 1)))
        .await;
    assert_over_quota(
        &past_the_raised,
        &format!("a modify naming {} groups under the raised quota", raised + 1),
    );
    assert_eq!(
        stored_groups(&efs, &mount_target_id, "the refusal under the raised quota").await,
        under_raised,
        "a refused modify under the raised quota must leave the set in effect as it was"
    );

    // The create of a mount target reads the same raised quota: a list the default would
    // have refused is served, for a file system of its own.
    let created_under_raised =
        mount_target_with(&efs, "sg-quota-account-create", &under_raised).await;
    assert_eq!(
        stored_groups(&efs, &created_under_raised, "a create under the raised quota").await,
        under_raised,
        "a create under the raised quota must carry the groups it named"
    );
}
