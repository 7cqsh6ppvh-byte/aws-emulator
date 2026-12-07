// SPDX-License-Identifier: CC0-1.0

//! Three refusal CLASSES of this service, each asserted over a set of inputs rather than one
//! request, driven over the wire the service speaks (`ec2Query`, through the crate's shared
//! [`super::ec2_query`] harness).
//!
//! The rules under test:
//!
//! 1. A filter carrying more values than EC2 evaluates on a single call
//!    ([`ec2::state::MAX_FILTER_VALUES`]) is refused with `FilterLimitExceeded` — the code a
//!    caller branches on to SPLIT a batch into smaller calls — and with AWS's fixed sentence
//!    for the class, which names only the ceiling: neither the filter nor how many values it
//!    carried. The rows differ in which operation is asked, which documented filter carries
//!    the values and how far past the ceiling the count is; a request AT the ceiling is
//!    served, so the refusal is pinned to the bound and not to "many values".
//! 2. A request that names a LIST of instance ids and resolves none of several is refused ONCE,
//!    naming EVERY id that resolved to nothing, in the order the request named them, with the
//!    noun and verb agreeing in number with that list. The rows differ in how many ids are
//!    unresolved, where they sit among ids the account does hold, and which operation of the
//!    instance-id family is asked.
//! 3. A `VpcId` the service cannot READ as a VPC id is refused as MALFORMED, before any VPC is
//!    reported absent: a value outside the id form, and a long-form id whose identifier the
//!    service never issued, name no VPC any later create could make exist, while a readable id
//!    the account holds no VPC for is the not-found half. The rows differ in the shape of the
//!    id and in which operation of the security-group/VPC pair is asked.

use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use ec2::state::MAX_FILTER_VALUES;

use super::ec2_query::{call, element, error_code, error_message, filters};
use super::wire::{Param, param};

/// The Region every call of this suite is signed for.
const REGION: &str = "us-west-2";

/// An AMI id of the published form, for the launch that puts one instance in the store.
const AMI: &str = "ami-0123456789abcdef0";

/// The code EC2 answers a filter past the per-call value ceiling with.
const FILTER_LIMIT_EXCEEDED: &str = "FilterLimitExceeded";

/// The code EC2 answers an instance id that resolves to no instance with.
const INSTANCE_ID_NOT_FOUND: &str = "InvalidInstanceID.NotFound";

/// The code EC2 answers a value it cannot read as a VPC id with.
const VPC_ID_MALFORMED: &str = "InvalidVpcId.Malformed";

/// The code EC2 answers a readable VPC id the account holds no VPC for with.
const VPC_ID_NOT_FOUND: &str = "InvalidVpcID.NotFound";

/// One `action` call carrying `params`, as its HTTP status and XML body.
async fn action(router: &MultiServiceRouter, name: &str, params: &[Param]) -> (u16, String) {
    call(router, REGION, name, params).await
}

/// `count` distinct values, so a filter's values are never collapsed into one.
fn many_values(count: usize) -> Vec<String> {
    (0..count).map(|index| format!("value-{index:05}")).collect()
}

/// `InstanceId.N` for each id, the way the wire names a list member.
fn instance_ids(ids: &[&str]) -> Vec<Param> {
    ids.iter()
        .enumerate()
        .map(|(index, id)| param(&format!("InstanceId.{}", index + 1), id))
        .collect()
}

/// Launch one instance, and answer the id it was minted with: the account has to hold an
/// instance for the rows that mix held ids with ids that resolve to nothing.
async fn launch(case: &str, router: &MultiServiceRouter) -> String {
    let (status, body) = action(
        router,
        "RunInstances",
        &[
            param("ImageId", AMI),
            param("MinCount", "1"),
            param("MaxCount", "1"),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the launch must be served, got {status} with body {body}"
    );
    element(&body, "instanceId")
        .unwrap_or_else(|| panic!("case {case:?}: expected an instanceId in {body}"))
}

/// Rule 1: the per-call filter-value ceiling is refused with EC2's own code and sentence,
/// whichever operation and whichever documented filter carries the values.
#[tokio::test]
async fn a_filter_past_the_per_call_value_ceiling_is_refused_with_ec2s_own_code() {
    let (router, _engine) = super::ec2_query::emulator();
    let _ = launch("the store's one instance", &router).await;

    // AWS's sentence for the class, formed from the ceiling the service publishes rather than
    // from a literal: fixed text end to end, naming neither the filter nor the count.
    let expected = format!(
        "The maximum number of filter values specified on a single call is {MAX_FILTER_VALUES}"
    );

    // (case, the operation, a filter name THAT operation documents, how many values it carries)
    let rows: [(&str, &str, &str, usize); 7] = [
        (
            "DescribeInstances, one value past the ceiling",
            "DescribeInstances",
            "vpc-id",
            MAX_FILTER_VALUES + 1,
        ),
        (
            "DescribeInstances, a tag filter far past the ceiling",
            "DescribeInstances",
            "tag:Name",
            MAX_FILTER_VALUES * 2,
        ),
        (
            "DescribeInstances, another documented filter past the ceiling",
            "DescribeInstances",
            "instance-type",
            MAX_FILTER_VALUES + 37,
        ),
        (
            "DescribeInstanceStatus, one value past the ceiling",
            "DescribeInstanceStatus",
            "instance-state-name",
            MAX_FILTER_VALUES + 1,
        ),
        (
            "DescribeTags, one value past the ceiling",
            "DescribeTags",
            "key",
            MAX_FILTER_VALUES + 1,
        ),
        (
            "DescribeVolumes, one value past the ceiling",
            "DescribeVolumes",
            "status",
            MAX_FILTER_VALUES + 2,
        ),
        (
            "DescribeSecurityGroups, one value past the ceiling",
            "DescribeSecurityGroups",
            "group-name",
            MAX_FILTER_VALUES + 1,
        ),
    ];
    for (case, operation, filter_name, count) in rows {
        let values = many_values(count);
        let values: Vec<&str> = values.iter().map(String::as_str).collect();
        let (status, body) = action(&router, operation, &filters(&[(filter_name, &values)])).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with body {body}"
        );
        assert_eq!(
            error_code(&body),
            FILTER_LIMIT_EXCEEDED,
            "case {case:?}: expected the code {FILTER_LIMIT_EXCEEDED:?}, got {body}"
        );
        assert_eq!(
            error_message(&body),
            expected,
            "case {case:?}: expected the message {expected:?}, got {body}"
        );
    }
}

/// The serving half of rule 1: a filter AT the ceiling is EVALUATED, so the refusal above is
/// the bound's and not "too many values" in general.
#[tokio::test]
async fn a_filter_at_the_per_call_value_ceiling_is_served() {
    let (router, _engine) = super::ec2_query::emulator();
    let _ = launch("the store's one instance", &router).await;

    for (case, operation, filter_name) in [
        ("DescribeInstances at the ceiling", "DescribeInstances", "vpc-id"),
        ("DescribeTags at the ceiling", "DescribeTags", "key"),
        ("DescribeVolumes at the ceiling", "DescribeVolumes", "status"),
    ] {
        let values = many_values(MAX_FILTER_VALUES);
        let values: Vec<&str> = values.iter().map(String::as_str).collect();
        let (status, body) = action(&router, operation, &filters(&[(filter_name, &values)])).await;
        assert_eq!(
            status, 200,
            "case {case:?}: a filter at the ceiling is evaluated, got {status} with body {body}"
        );
    }
}

/// Rule 2: one refusal names every instance id that resolved to nothing, in request order,
/// with the noun and verb agreeing in number.
#[tokio::test]
async fn an_id_list_refusal_names_every_instance_id_that_resolves_to_nothing() {
    let (router, _engine) = super::ec2_query::emulator();
    let held = launch("the instance the account holds", &router).await;

    // Ids of the SHORT published form the account holds no instance under: the short form
    // carries no identifier to decode, so it is the not-found half rather than the malformed
    // one. Deliberately not in sorted order, so the message's order is the REQUEST's.
    let absent = ["i-12345678", "i-87654321", "i-0a1b2c3d", "i-fedcba98"];

    // (case, the operation, the ids the request names, the ids the message must name)
    let rows: Vec<(&str, &str, Vec<&str>, Vec<&str>)> = vec![
        (
            "one id that resolves to nothing",
            "DescribeInstances",
            vec![absent[0]],
            vec![absent[0]],
        ),
        (
            "two ids that resolve to nothing",
            "DescribeInstances",
            vec![absent[0], absent[1]],
            vec![absent[0], absent[1]],
        ),
        (
            "four ids that resolve to nothing, in request order",
            "DescribeInstances",
            vec![absent[1], absent[3], absent[0], absent[2]],
            vec![absent[1], absent[3], absent[0], absent[2]],
        ),
        (
            "the held instance first, then two that resolve to nothing",
            "DescribeInstances",
            vec![held.as_str(), absent[2], absent[0]],
            vec![absent[2], absent[0]],
        ),
        (
            "an id that resolves to nothing between two held ones",
            "DescribeInstances",
            vec![held.as_str(), absent[3], held.as_str()],
            vec![absent[3]],
        ),
        (
            "the same absent id twice, named once in the message",
            "DescribeInstances",
            vec![absent[1], absent[1]],
            vec![absent[1]],
        ),
        (
            "two ids that resolve to nothing, on the status describe",
            "DescribeInstanceStatus",
            vec![absent[0], absent[2]],
            vec![absent[0], absent[2]],
        ),
        (
            "three ids that resolve to nothing, on the credit describe",
            "DescribeInstanceCreditSpecifications",
            vec![absent[2], absent[1], absent[0]],
            vec![absent[2], absent[1], absent[0]],
        ),
    ];
    for (case, operation, named, reported) in rows {
        let (status, body) = action(&router, operation, &instance_ids(&named)).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with body {body}"
        );
        assert_eq!(
            error_code(&body),
            INSTANCE_ID_NOT_FOUND,
            "case {case:?}: expected the code {INSTANCE_ID_NOT_FOUND:?}, got {body}"
        );
        // The sentence agrees in number with the list it names: "ID … does not exist" for one
        // id, "IDs … do not exist" for several.
        let expected = if reported.len() == 1 {
            format!("The instance ID '{}' does not exist", reported[0])
        } else {
            format!("The instance IDs '{}' do not exist", reported.join(", "))
        };
        assert_eq!(
            error_message(&body),
            expected,
            "case {case:?}: expected the message {expected:?}, got {body}"
        );
    }
}

/// Rule 2's other half: a value the service cannot READ as an instance id is still refused as
/// malformed, wherever it sits among ids that merely name nothing, so collecting the absent
/// ids has not swallowed the malformed class.
#[tokio::test]
async fn an_unreadable_instance_id_is_refused_as_malformed_among_absent_ids() {
    let (router, _engine) = super::ec2_query::emulator();
    let _ = launch("the instance the account holds", &router).await;

    for (case, named, unreadable) in [
        ("an unreadable id alone", vec!["i-not-an-id"], "i-not-an-id"),
        (
            "an unreadable id after two absent ones",
            vec!["i-12345678", "i-87654321", "i-0a1b2c"],
            "i-0a1b2c",
        ),
        (
            "an unreadable id before an absent one",
            vec!["instance", "i-12345678"],
            "instance",
        ),
    ] {
        let (status, body) = action(&router, "DescribeInstances", &instance_ids(&named)).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with body {body}"
        );
        assert_eq!(
            error_code(&body),
            "InvalidInstanceID.Malformed",
            "case {case:?}: expected the malformed code, got {body}"
        );
        let expected = format!("Invalid id: \"{unreadable}\"");
        assert_eq!(
            error_message(&body),
            expected,
            "case {case:?}: expected the message {expected:?}, got {body}"
        );
    }
}

/// Rule 3: the `VpcId` of the security-group/VPC pair is read for its SHAPE before any VPC is
/// reported absent, so a value that can never name a VPC is told apart from one that does not
/// name a VPC yet.
#[tokio::test]
async fn a_vpc_id_the_service_cannot_read_is_refused_as_malformed() {
    let (router, _engine) = super::ec2_query::emulator();

    // A VPC and a group of it, so every row below reaches the `VpcId` rather than being
    // refused for the group.
    let (status, body) = action(&router, "CreateVpc", &[param("CidrBlock", "10.41.0.0/16")]).await;
    assert_eq!(status, 200, "the VPC must be created, got {status}: {body}");
    let vpc = element(&body, "vpcId").unwrap_or_else(|| panic!("no vpcId in {body}"));
    let (status, body) = action(
        &router,
        "CreateSecurityGroup",
        &[
            param("GroupName", "the-group"),
            param("GroupDescription", "a group of the created VPC"),
            param("VpcId", &vpc),
        ],
    )
    .await;
    assert_eq!(status, 200, "the group must be created, got {status}: {body}");
    let group = element(&body, "groupId").unwrap_or_else(|| panic!("no groupId in {body}"));

    // (case, the VpcId the request names, the code, the message)
    let rows: [(&str, &str, &str, String); 6] = [
        (
            // The long form carries an identifier the service DECODES, so one above everything
            // its mint has issued names no VPC that could ever have existed.
            "a long id the service never issued",
            "vpc-0a1b2c3d4e5f60718",
            VPC_ID_MALFORMED,
            "The vpc ID 'vpc-0a1b2c3d4e5f60718' is malformed".to_string(),
        ),
        (
            "another long id the service never issued",
            "vpc-0123456789abcdef0",
            VPC_ID_MALFORMED,
            "The vpc ID 'vpc-0123456789abcdef0' is malformed".to_string(),
        ),
        (
            "a suffix of neither published length",
            "vpc-0a1b2c",
            VPC_ID_MALFORMED,
            "The vpc ID 'vpc-0a1b2c' is malformed".to_string(),
        ),
        (
            "the prefix with no digits",
            "vpc-",
            VPC_ID_MALFORMED,
            "The vpc ID 'vpc-' is malformed".to_string(),
        ),
        (
            "a value that is no resource id at all",
            "not-a-vpc-id",
            VPC_ID_MALFORMED,
            "The vpc ID 'not-a-vpc-id' is malformed".to_string(),
        ),
        (
            // The SHORT form carries no identifier to decode, so a readable id the account
            // holds no VPC for is the NOT-FOUND half — the class a caller may retry.
            "a readable short id no VPC has",
            "vpc-9f8e7d6c",
            VPC_ID_NOT_FOUND,
            "The vpc ID 'vpc-9f8e7d6c' does not exist".to_string(),
        ),
    ];
    for operation in ["AssociateSecurityGroupVpc", "DisassociateSecurityGroupVpc"] {
        for (case, vpc_id, code, message) in &rows {
            let (status, body) = action(
                &router,
                operation,
                &[param("GroupId", &group), param("VpcId", vpc_id)],
            )
            .await;
            assert_eq!(
                status, 400,
                "case {operation} {case:?}: expected HTTP 400, got {status} with body {body}"
            );
            assert_eq!(
                error_code(&body),
                *code,
                "case {operation} {case:?}: expected the code {code:?}, got {body}"
            );
            assert_eq!(
                error_message(&body),
                *message,
                "case {operation} {case:?}: expected the message {message:?}, got {body}"
            );
        }
    }
}
