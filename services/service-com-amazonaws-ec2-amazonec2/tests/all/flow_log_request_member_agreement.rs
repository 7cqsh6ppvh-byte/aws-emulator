// SPDX-License-Identifier: CC0-1.0

//! When a `CreateFlowLogs` request's own members DISAGREE with each other — driven over the
//! wire the service speaks (`ec2Query`, an `application/x-www-form-urlencoded` POST whose body
//! carries `Action=<Operation>`, answered with XML; README.md / OPERATIONS.md "Wire protocol").
//!
//! Two rules are under test, both decided from the REQUEST alone and therefore before the
//! store is reached:
//!
//! * A `ResourceIds` entry and `ResourceType` describe ONE resource together: "the IDs of the
//!   resources to monitor" (`CreateFlowLogsRequest$ResourceIds`) are ids of "the type of
//!   resource to monitor" (`$ResourceType`), so an entry carrying an id of another kind
//!   describes no resource at all and is refused `InvalidParameter` — not as a resource of the
//!   named kind that is merely absent, which is what a well-formed id of that kind the account
//!   holds nothing for is (`Invalid<Kind>Id.NotFound`). The two classes are asserted against
//!   each other, over every `FlowLogsResourceType` member whose id form EC2 publishes.
//! * `LogGroupName` and `LogDestination` are two ways of naming the ONE destination a flow log
//!   publishes to — "specify the ARN of a CloudWatch Logs log group … Alternatively, use the
//!   LogGroupName parameter" (`$LogDestination`) — so a request that carries both is refused
//!   `InvalidParameter` with the one sentence AWS words for it, whichever destination type is
//!   in force, while either member on its own is served.

use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use ec2::state::{ComAmazonawsEc2Amazonec2State as Ec2State, FLOW_LOG_ID_PREFIX};

use super::ec2_query::{element, elements, error_code, error_message};

/// The Region every call here is signed for — the flow log store holds the account's flow
/// logs, and the resources these calls monitor are created in the emulator's default Region.
const REGION: &str = "us-east-1";

/// The IAM role a CloudWatch Logs flow log publishes under: "This parameter is required if the
/// destination type is cloud-watch-logs" (`CreateFlowLogsRequest$DeliverLogsPermissionArn`).
const DELIVER_LOGS_ROLE_ARN: &str = "arn:aws:iam::000000000000:role/flow-logs-delivery";

/// The log group every create here publishes to, named the way `$LogGroupName` names one.
const LOG_GROUP: &str = "/aws/vpc/member-agreement";

/// The same log group named the other documented way: "specify the ARN of a CloudWatch Logs
/// log group. For example: arn:aws:logs:region:account_id:log-group:my_group"
/// (`CreateFlowLogsRequest$LogDestination`).
const LOG_GROUP_ARN: &str =
    "arn:aws:logs:us-east-1:000000000000:log-group:/aws/vpc/member-agreement";

/// An Amazon S3 destination, bucket and subfolder, as that same member documents one.
const BUCKET_ARN: &str = "arn:aws:s3:::member-agreement-bucket/vpc/";

/// A Kinesis Data Firehose destination, as that same member documents one.
const STREAM_ARN: &str = "arn:aws:firehose:us-east-1:000000000000:deliverystream:member-agreement";

/// The `FlowLogsResourceType` members that monitor a transit gateway, which takes no
/// `TrafficType` ("this parameter is not supported for transit gateway resource types",
/// `CreateFlowLogsRequest$TrafficType`). Written out here rather than read from the crate, so a
/// reader that changed its mind about which types those are still fails.
const TRANSIT_GATEWAY_RESOURCE_TYPES: [&str; 2] = ["TransitGateway", "TransitGatewayAttachment"];

/// One form field.
fn param(name: &str, value: &str) -> (String, String) {
    (name.to_string(), value.to_string())
}

/// A VPC created over the wire, by id.
async fn create_vpc(router: &MultiServiceRouter, cidr_block: &str) -> String {
    let params = [param("CidrBlock", cidr_block)];
    let (status, body) = super::ec2_query::call(router, REGION, "CreateVpc", &params).await;
    assert_eq!(
        status, 200,
        "CreateVpc {cidr_block}: expected HTTP 200, got {status} with body {body}"
    );
    element(&body, "vpcId").unwrap_or_else(|| panic!("CreateVpc answered no vpcId: {body}"))
}

/// A subnet of `vpc_id` created over the wire, by id.
async fn create_subnet(router: &MultiServiceRouter, vpc_id: &str, cidr_block: &str) -> String {
    let params = [param("VpcId", vpc_id), param("CidrBlock", cidr_block)];
    let (status, body) = super::ec2_query::call(router, REGION, "CreateSubnet", &params).await;
    assert_eq!(
        status, 200,
        "CreateSubnet {cidr_block}: expected HTTP 200, got {status} with body {body}"
    );
    element(&body, "subnetId")
        .unwrap_or_else(|| panic!("CreateSubnet answered no subnetId: {body}"))
}

/// A network interface in `subnet_id` created over the wire, by id.
async fn create_network_interface(router: &MultiServiceRouter, subnet_id: &str) -> String {
    let params = [param("SubnetId", subnet_id)];
    let (status, body) =
        super::ec2_query::call(router, REGION, "CreateNetworkInterface", &params).await;
    assert_eq!(
        status, 200,
        "CreateNetworkInterface in {subnet_id}: expected HTTP 200, got {status} with body {body}"
    );
    element(&body, "networkInterfaceId")
        .unwrap_or_else(|| panic!("CreateNetworkInterface answered no networkInterfaceId: {body}"))
}

/// The members a CloudWatch Logs create carries for the resource kind `resource_type`, with one
/// entry per id in `resource_ids`: everything that destination type requires, and the
/// `TrafficType` every resource kind but the transit gateway ones requires.
fn create_params(resource_type: &str, resource_ids: &[&str]) -> Vec<(String, String)> {
    let mut params = vec![
        param("ResourceType", resource_type),
        param("LogDestinationType", "cloud-watch-logs"),
        param("LogGroupName", LOG_GROUP),
        param("DeliverLogsPermissionArn", DELIVER_LOGS_ROLE_ARN),
    ];
    if !TRANSIT_GATEWAY_RESOURCE_TYPES.contains(&resource_type) {
        params.push(param("TrafficType", "ALL"));
    }
    for (index, resource_id) in resource_ids.iter().enumerate() {
        params.push(param(&format!("ResourceId.{}", index + 1), resource_id));
    }
    params
}

/// One `CreateFlowLogs`, as its HTTP status and XML body.
async fn create_flow_logs(
    router: &MultiServiceRouter,
    params: &[(String, String)],
) -> (u16, String) {
    super::ec2_query::call(router, REGION, "CreateFlowLogs", params).await
}

// ---------------------------------------------------------------------------
// RULE 1: a monitored resource id is read against the type the request asked for
// ---------------------------------------------------------------------------

/// One row of the mismatched-id table: the case, the resource type the request names, the ids
/// it lists under that type, and the entry the refusal must name.
struct MismatchCase<'row> {
    name: &'row str,
    resource_type: &'row str,
    resource_ids: Vec<&'row str>,
    /// The first entry that is no id of [`MismatchCase::resource_type`] — the one at fault.
    mismatched: &'row str,
}

/// A `ResourceIds` entry that is no id of the kind `ResourceType` names is refused as a
/// request whose members cannot be honoured together — `InvalidParameter`, naming the entry
/// and the type — and nothing is stored.
///
/// The rows differ in the resource KIND named (every `FlowLogsResourceType` member whose id
/// form EC2 publishes), in the kind the id actually belongs to, in how the value leaves the id
/// form altogether, and in where in the batch the faulty entry sits.
#[tokio::test]
async fn a_monitored_resource_id_of_another_kind_is_refused_as_a_parameter_fault() {
    let (router, engine) = super::ec2_query::emulator();
    let vpc_id = create_vpc(&router, "10.230.0.0/16").await;
    let subnet_id = create_subnet(&router, &vpc_id, "10.230.1.0/24").await;

    let case = |name, resource_type, resource_ids: Vec<&'static str>, mismatched| MismatchCase {
        name,
        resource_type,
        resource_ids,
        mismatched,
    };
    // The ids below carry the prefixes EC2 mints each resource with (`vpc-`, `subnet-`, `eni-`,
    // `tgw-`, `tgw-attach-`, `nat-`) and one of the two issued forms (8 or 17 lowercase
    // hexadecimal digits).
    let cases: Vec<MismatchCase> = vec![
        case(
            "a subnet id under VPC",
            "VPC",
            vec!["subnet-0123456789abcdef0"],
            "subnet-0123456789abcdef0",
        ),
        MismatchCase {
            name: "a STORED subnet id under VPC",
            resource_type: "VPC",
            resource_ids: vec![subnet_id.as_str()],
            mismatched: subnet_id.as_str(),
        },
        MismatchCase {
            name: "a stored VPC id under Subnet",
            resource_type: "Subnet",
            resource_ids: vec![vpc_id.as_str()],
            mismatched: vpc_id.as_str(),
        },
        case(
            "a network interface id under Subnet",
            "Subnet",
            vec!["eni-0123456789abcdef0"],
            "eni-0123456789abcdef0",
        ),
        case(
            "a short-form VPC id under NetworkInterface",
            "NetworkInterface",
            vec!["vpc-01234567"],
            "vpc-01234567",
        ),
        case(
            "a transit gateway attachment id under TransitGateway",
            "TransitGateway",
            vec!["tgw-attach-0123456789abcdef0"],
            "tgw-attach-0123456789abcdef0",
        ),
        case(
            "a transit gateway id under TransitGatewayAttachment",
            "TransitGatewayAttachment",
            vec!["tgw-0123456789abcdef0"],
            "tgw-0123456789abcdef0",
        ),
        case(
            "a VPC id under RegionalNatGateway",
            "RegionalNatGateway",
            vec!["vpc-0123456789abcdef0"],
            "vpc-0123456789abcdef0",
        ),
        // Values that are no resource id at all: the kind's own prefix with a suffix outside
        // the issued forms, no prefix, and nothing whatever.
        case(
            "a word for a suffix under VPC",
            "VPC",
            vec!["vpc-bogus"],
            "vpc-bogus",
        ),
        case(
            "upper-case hexadecimal digits under VPC",
            "VPC",
            vec!["vpc-0123456789ABCDEF0"],
            "vpc-0123456789ABCDEF0",
        ),
        case(
            "no prefix at all under VPC",
            "VPC",
            vec!["0123456789abcdef0"],
            "0123456789abcdef0",
        ),
        case("an empty value under VPC", "VPC", vec![""], ""),
        // The faulty entry after, and before, an entry of the right kind: the whole call is
        // refused either way.
        MismatchCase {
            name: "a stored VPC, then a subnet id, under VPC",
            resource_type: "VPC",
            resource_ids: vec![vpc_id.as_str(), "subnet-0123456789abcdef0"],
            mismatched: "subnet-0123456789abcdef0",
        },
        MismatchCase {
            name: "a subnet id, then a stored VPC, under VPC",
            resource_type: "VPC",
            resource_ids: vec!["subnet-0123456789abcdef0", vpc_id.as_str()],
            mismatched: "subnet-0123456789abcdef0",
        },
    ];

    for MismatchCase {
        name: case,
        resource_type,
        resource_ids,
        mismatched,
    } in &cases
    {
        let params = create_params(resource_type, resource_ids);
        let (status, body) = create_flow_logs(&router, &params).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with body {body}"
        );
        assert_eq!(
            error_code(&body),
            "InvalidParameter",
            "case {case:?}: expected InvalidParameter, got {body}"
        );
        let expected = format!(
            "Invalid Resource id {mismatched} for resource-type {resource_type}"
        );
        assert_eq!(
            error_message(&body),
            expected,
            "case {case:?}: expected the message {expected:?}, got {body}"
        );
        assert!(
            engine.state::<Ec2State>().lock().flow_logs.is_empty(),
            "case {case:?}: a refused create must store nothing"
        );
    }
}

/// The other side of that rule: an id that IS of the kind the request named, but which the
/// account holds no resource for, is a LOOKUP MISS — that resource kind's own not-found code —
/// so the refusal above is about the disagreement between the two members and not about the
/// resource being absent.
///
/// One row per `FlowLogsResourceType` member whose id form EC2 publishes, each naming a
/// well-formed id of that kind.
#[tokio::test]
async fn an_id_of_the_named_kind_the_account_does_not_hold_is_a_lookup_miss() {
    let (router, engine) = super::ec2_query::emulator();

    // Each row: the resource type, an absent id of that very kind, and the code EC2's flow-log
    // family refuses it with.
    let cases: [(&str, &str, &str); 6] = [
        ("VPC", "vpc-0123456789abcdef0", "InvalidVpcId.NotFound"),
        (
            "Subnet",
            "subnet-0123456789abcdef0",
            "InvalidSubnetId.NotFound",
        ),
        (
            "NetworkInterface",
            "eni-0123456789abcdef0",
            "InvalidNetworkInterfaceId.NotFound",
        ),
        (
            "TransitGateway",
            "tgw-0123456789abcdef0",
            "InvalidTransitGatewayId.NotFound",
        ),
        (
            "TransitGatewayAttachment",
            "tgw-attach-0123456789abcdef0",
            "InvalidTransitGatewayAttachmentId.NotFound",
        ),
        (
            "RegionalNatGateway",
            "nat-0123456789abcdef0",
            "NatGatewayNotFound",
        ),
    ];

    for (resource_type, resource_id, expected_code) in cases {
        let params = create_params(resource_type, &[resource_id]);
        let (status, body) = create_flow_logs(&router, &params).await;
        assert_eq!(
            status, 400,
            "case {resource_type:?}: expected HTTP 400, got {status} with body {body}"
        );
        assert_eq!(
            error_code(&body),
            expected_code,
            "case {resource_type:?}: expected {expected_code}, got {body}"
        );
        let expected = format!("Unknown resource {resource_id}");
        assert_eq!(
            error_message(&body),
            expected,
            "case {resource_type:?}: expected the message {expected:?}, got {body}"
        );
        assert!(
            engine.state::<Ec2State>().lock().flow_logs.is_empty(),
            "case {resource_type:?}: a refused create must store nothing"
        );
    }
}

/// The served control for both classes above: an id of the kind the request named, which the
/// account really holds, mints a flow log. The rows differ in the resource kind.
#[tokio::test]
async fn an_id_of_the_named_kind_the_account_holds_is_served() {
    let (router, _engine) = super::ec2_query::emulator();
    let vpc_id = create_vpc(&router, "10.231.0.0/16").await;
    let subnet_id = create_subnet(&router, &vpc_id, "10.231.1.0/24").await;
    let interface_id = create_network_interface(&router, &subnet_id).await;

    let cases: [(&str, &str); 3] = [
        ("VPC", vpc_id.as_str()),
        ("Subnet", subnet_id.as_str()),
        ("NetworkInterface", interface_id.as_str()),
    ];

    for (resource_type, resource_id) in cases {
        let params = create_params(resource_type, &[resource_id]);
        let (status, body) = create_flow_logs(&router, &params).await;
        assert_eq!(
            status, 200,
            "case {resource_type:?}: expected HTTP 200, got {status} with body {body}"
        );
        let ids = elements(&body, "item");
        assert_eq!(
            ids.len(),
            1,
            "case {resource_type:?}: expected exactly one flow log id, got {ids:?} in {body}"
        );
        assert!(
            ids[0].starts_with(&format!("{FLOW_LOG_ID_PREFIX}-")),
            "case {resource_type:?}: expected a {FLOW_LOG_ID_PREFIX}- prefixed id, got {ids:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// RULE 2: one destination is named ONCE
// ---------------------------------------------------------------------------

/// A create that names its destination TWICE — `LogGroupName` beside `LogDestination` — is
/// refused `InvalidParameter` with the one sentence that names both members, and nothing is
/// stored.
///
/// The rows differ in the destination type in force (each of the three the model admits, and
/// the one left to its documented default) and in which destination the ARN names, so neither
/// the type nor the kind of ARN changes the answer.
#[tokio::test]
async fn a_destination_named_twice_is_refused_naming_both_members() {
    let (router, engine) = super::ec2_query::emulator();
    let vpc_id = create_vpc(&router, "10.232.0.0/16").await;

    // The sentence AWS words for this class: wholly fixed text naming both members.
    const EXPECTED_MESSAGE: &str =
        "Please only provide LogGroupName or only provide LogDestination.";

    // Each row: the destination type the request names (or none, for the member's documented
    // default), and the ARN it names beside the log group name.
    let cases: [(&str, Option<&str>, &str); 5] = [
        (
            "a log group name and a log group ARN",
            Some("cloud-watch-logs"),
            LOG_GROUP_ARN,
        ),
        (
            "a log group name and a log group ARN under the default destination type",
            None,
            LOG_GROUP_ARN,
        ),
        ("a log group name and a bucket ARN", Some("s3"), BUCKET_ARN),
        (
            "a log group name and a delivery stream ARN",
            Some("kinesis-data-firehose"),
            STREAM_ARN,
        ),
        (
            "a log group name and a bucket ARN under the default destination type",
            None,
            BUCKET_ARN,
        ),
    ];

    for (case, log_destination_type, log_destination) in cases {
        let mut params = vec![
            param("ResourceType", "VPC"),
            param("ResourceId.1", &vpc_id),
            param("TrafficType", "ALL"),
            param("LogGroupName", LOG_GROUP),
            param("LogDestination", log_destination),
            param("DeliverLogsPermissionArn", DELIVER_LOGS_ROLE_ARN),
        ];
        if let Some(log_destination_type) = log_destination_type {
            params.push(param("LogDestinationType", log_destination_type));
        }

        let (status, body) = create_flow_logs(&router, &params).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with body {body}"
        );
        assert_eq!(
            error_code(&body),
            "InvalidParameter",
            "case {case:?}: expected InvalidParameter, got {body}"
        );
        assert_eq!(
            error_message(&body),
            EXPECTED_MESSAGE,
            "case {case:?}: expected the message {EXPECTED_MESSAGE:?}, got {body}"
        );
        assert!(
            engine.state::<Ec2State>().lock().flow_logs.is_empty(),
            "case {case:?}: a refused create must store nothing"
        );
    }
}

/// The other side of that rule: EITHER member on its own names the destination and is served,
/// so the refusal above is about naming the destination twice and not about either member.
///
/// The rows differ in which member named the destination and in the destination type it named,
/// and each monitors a resource of its own — one resource carries one flow log of a given
/// configuration and destination.
#[tokio::test]
async fn either_destination_member_on_its_own_is_served() {
    let (router, _engine) = super::ec2_query::emulator();

    // Each row: the destination type the request names (or none, for the default), and the one
    // member that names the destination.
    let cases: [(&str, Option<&str>, (&str, &str)); 4] = [
        (
            "a log group by name",
            Some("cloud-watch-logs"),
            ("LogGroupName", LOG_GROUP),
        ),
        (
            "a log group by name under the default destination type",
            None,
            ("LogGroupName", LOG_GROUP),
        ),
        (
            "a log group by ARN",
            Some("cloud-watch-logs"),
            ("LogDestination", LOG_GROUP_ARN),
        ),
        (
            "a delivery stream by ARN",
            Some("kinesis-data-firehose"),
            ("LogDestination", STREAM_ARN),
        ),
    ];

    for (index, (case, log_destination_type, (member, value))) in cases.into_iter().enumerate() {
        let vpc_id = create_vpc(&router, &format!("10.{}.0.0/16", 233 + index)).await;
        let mut params = vec![
            param("ResourceType", "VPC"),
            param("ResourceId.1", &vpc_id),
            param("TrafficType", "ALL"),
            param(member, value),
        ];
        if let Some(log_destination_type) = log_destination_type {
            params.push(param("LogDestinationType", log_destination_type));
        }
        // The delivery role a CloudWatch Logs destination requires; under the other types that
        // member is half of a cross-account pair, so those rows carry neither half.
        if log_destination_type.unwrap_or("cloud-watch-logs") == "cloud-watch-logs" {
            params.push(param("DeliverLogsPermissionArn", DELIVER_LOGS_ROLE_ARN));
        }

        let (status, body) = create_flow_logs(&router, &params).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200, got {status} with body {body}"
        );
        let ids = elements(&body, "item");
        assert_eq!(
            ids.len(),
            1,
            "case {case:?}: expected exactly one flow log id, got {ids:?} in {body}"
        );
    }
}
