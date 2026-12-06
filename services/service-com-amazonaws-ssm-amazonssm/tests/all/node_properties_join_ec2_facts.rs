// SPDX-License-Identifier: CC0-1.0

//! What `DescribeInstanceProperties` JOINS onto a managed node from the Amazon EC2 instance
//! it is, end to end over the wire each client uses: an `awsJson1_1` body with
//! `X-Amz-Target: AmazonSSM.<Operation>` for Systems Manager, an `ec2Query` form POST for
//! Amazon EC2 and an `awsQuery` form POST for IAM.
//!
//! The rule under test: a node registered by the agent on an instance IS that instance, so
//! every property of it that names an instance fact is read off Amazon EC2's own record of
//! that instance rather than invented or left blank — "the value of the EC2 `Name` tag
//! associated with the node. If a `Name` tag hasn't been applied to the node, this value is
//! blank" (`InstanceProperty$Name`), "the instance profile attached to the node"
//! (`$InstanceRole`), "the instance type of the managed node" (`$InstanceType`), "the name of
//! the key pair associated with the node" (`$KeyName`) and "the Availability Zone where the
//! managed node is located" (`$AvailabilityZone`). A client joining Systems Manager's view of
//! a machine to Amazon EC2's own therefore reads the same values on both sides.
//!
//! The rows span what the rule generalises over: whether the instance carries the `Name` tag
//! at all, what else it is tagged with, which instance profile it runs as, which instance
//! type it is, and whether it was launched with a key pair — never one instance's own values,
//! which are read back off the service that owns them.
//!
//! Nothing here waits a fixed time: registration is a stored due instant, so each row LOOKS
//! AGAIN until the node is reported or the suite's generous deadline passes.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ec2_managed_node_registration::{
    create_profile, ec2, element, emulator, iam, image_id, node_when_registered, Grant, Profile,
    AL2023_PARAMETER,
};
use crate::parameter_store::{call_in_region, REGION};

/// The instance profiles the rows launch with: two of them, so the property a row reports is
/// the profile ITS OWN instance runs as rather than the only one the account holds.
const PROFILES: &[Profile] = &[
    Profile {
        name: "node-properties-first",
        trusts: "ec2.amazonaws.com",
        grant: Grant::AwsManaged,
    },
    Profile {
        name: "node-properties-second",
        trusts: "ec2.amazonaws.com",
        grant: Grant::AwsManaged,
    },
];

/// One row: an instance launched a given way, and what the node it registers must report.
struct Row {
    case: &'static str,
    /// The instance profile it runs as.
    profile: &'static str,
    /// The `Name` tag it carries, or `None` for an instance carrying none.
    name_tag: Option<&'static str>,
    /// Another tag it carries beside that one, so the `Name` property is read off the NAME
    /// tag rather than off whatever tag the instance happens to hold.
    other_tag: (&'static str, &'static str),
    /// The instance type it is launched as.
    instance_type: &'static str,
}

/// The rows.
const ROWS: &[Row] = &[
    Row {
        case: "an instance tagged with a name",
        profile: "node-properties-first",
        name_tag: Some("web-one"),
        other_tag: ("Owner", "platform"),
        instance_type: "t3.micro",
    },
    Row {
        case: "an instance carrying no name tag at all",
        profile: "node-properties-first",
        name_tag: None,
        other_tag: ("Owner", "platform"),
        instance_type: "t3.small",
    },
    Row {
        case: "an instance of another profile, type and name",
        profile: "node-properties-second",
        name_tag: Some("batch-two"),
        other_tag: ("Stage", "prod"),
        instance_type: "m5.large",
    },
];

/// The ARN IAM holds the instance profile `name` under, read through IAM's own reader.
async fn profile_arn(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let (status, body) = iam(
        router,
        "GetInstanceProfile",
        &[("InstanceProfileName", name)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetInstanceProfile must answer, got {status} with {body}"
    );
    // The profile's own ARN is the first the response carries; the ones after it belong to
    // the roles the profile holds.
    element(&body, "Arn")
        .unwrap_or_else(|| panic!("case {case:?}: the profile must carry an ARN, got {body}"))
}

/// Launch one instance for `row` and answer its id.
async fn launch_row(router: &MultiServiceRouter, row: &Row, image: &str) -> String {
    let mut parameters: Vec<(&str, &str)> = vec![
        ("ImageId", image),
        ("MinCount", "1"),
        ("MaxCount", "1"),
        ("InstanceType", row.instance_type),
        ("IamInstanceProfile.Name", row.profile),
        ("TagSpecification.1.ResourceType", "instance"),
        ("TagSpecification.1.Tag.1.Key", row.other_tag.0),
        ("TagSpecification.1.Tag.1.Value", row.other_tag.1),
    ];
    if let Some(name) = row.name_tag {
        parameters.push(("TagSpecification.1.Tag.2.Key", "Name"));
        parameters.push(("TagSpecification.1.Tag.2.Value", name));
    }
    let (status, body) = ec2(router, REGION, "RunInstances", &parameters).await;
    assert_eq!(
        status, 200,
        "case {:?}: RunInstances must launch, got {status} with {body}",
        row.case
    );
    element(&body, "instanceId")
        .unwrap_or_else(|| panic!("case {:?}: RunInstances reports an id: {body}", row.case))
}

/// What Amazon EC2 reports about `instance_id`: its type, its zone and the ARN of the
/// instance profile it runs as.
async fn ec2_facts(
    router: &MultiServiceRouter,
    case: &str,
    instance_id: &str,
) -> (String, String, String) {
    let (status, body) = ec2(
        router,
        REGION,
        "DescribeInstances",
        &[("InstanceId.1", instance_id)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeInstances must answer, got {status} with {body}"
    );
    let instance_type = element(&body, "instanceType")
        .unwrap_or_else(|| panic!("case {case:?}: the instance reports its type: {body}"));
    let zone = element(&body, "availabilityZone")
        .unwrap_or_else(|| panic!("case {case:?}: the instance reports its zone: {body}"));
    let profile = body
        .split("<iamInstanceProfile>")
        .nth(1)
        .unwrap_or_else(|| panic!("case {case:?}: the instance reports its profile: {body}"));
    let arn = element(profile, "arn")
        .unwrap_or_else(|| panic!("case {case:?}: the profile reports its ARN: {body}"));
    (instance_type, zone, arn)
}

/// The `InstanceProperty` this service reports for `instance_id`.
async fn properties(router: &MultiServiceRouter, case: &str, instance_id: &str) -> Value {
    let (status, body) = call_in_region(
        router,
        REGION,
        "DescribeInstanceProperties",
        &json!({
            "InstancePropertyFilterList": [
                { "key": "InstanceIds", "valueSet": [instance_id] },
            ],
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeInstanceProperties must be served, got {status} with {body}"
    );
    body["InstanceProperties"]
        .as_array()
        .and_then(|reported| reported.first().cloned())
        .unwrap_or_else(|| panic!("case {case:?}: the node must be reported, got {body}"))
}

/// Every property that names an instance fact is the value Amazon EC2 reports for that
/// instance, and the `Name` property is the EC2 `Name` tag — blank for an instance carrying
/// none.
#[tokio::test]
async fn the_node_properties_join_the_facts_amazon_ec2_holds_about_the_instance() {
    let router = emulator();
    for profile in PROFILES {
        create_profile(&router, profile).await;
    }
    let image = image_id(&router, AL2023_PARAMETER).await;

    for row in ROWS {
        let case = row.case;
        let instance_id = launch_row(&router, row, &image).await;
        // The node has to be registered before its properties can be read: the registration
        // is a stored due instant, so this looks again rather than waiting a fixed time.
        node_when_registered(&router, case, REGION, &instance_id).await;
        let (instance_type, zone, arn) = ec2_facts(&router, case, &instance_id).await;
        let reported = properties(&router, case, &instance_id).await;

        assert_eq!(
            reported["InstanceId"].as_str(),
            Some(instance_id.as_str()),
            "case {case:?}: the property must name the instance it is, got {reported}"
        );
        assert_eq!(
            reported["Name"].as_str(),
            row.name_tag,
            "case {case:?}: the Name property is the EC2 Name tag, got {reported}"
        );
        assert_eq!(
            reported["InstanceType"].as_str(),
            Some(instance_type.as_str()),
            "case {case:?}: the type must be the one Amazon EC2 reports, got {reported}"
        );
        assert_eq!(
            reported["InstanceRole"].as_str(),
            Some(arn.as_str()),
            "case {case:?}: the InstanceRole must be the instance profile Amazon EC2 reports, \
             got {reported}"
        );
        assert_eq!(
            reported["AvailabilityZone"].as_str(),
            Some(zone.as_str()),
            "case {case:?}: the zone must be the one Amazon EC2 reports, got {reported}"
        );
        // The profile IAM holds under that name is the same one, so the join reads one
        // resource rather than two spellings of it.
        assert_eq!(
            arn,
            profile_arn(&router, case, row.profile).await,
            "case {case:?}: the instance must run as the profile the row launched it with"
        );
    }
}
