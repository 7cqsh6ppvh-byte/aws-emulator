// SPDX-License-Identifier: CC0-1.0

//! `CreateInstanceProfile`, and `DescribeInstanceProfiles` — the reader a created instance
//! profile is read back through.
//!
//! The rules under test:
//!
//! 1. A create persists ONE instance profile built from the request and answers with it:
//!    the minted `instance-profile` ARN that "uniquely identifies the instance profile",
//!    the instant it was created, the members the request carried, and a default for each
//!    member whose doc publishes one — `PubliclyAccessible` ("the default value is true"),
//!    `KmsKeyArn` ("if you don't specify a value ... DMS uses an Amazon Web Services owned
//!    encryption key") and `AvailabilityZone` ("a random, system-chosen Availability Zone
//!    in the ... Region"). A `SubnetGroupIdentifier` names a replication subnet group the
//!    account holds, and the profile then runs in a zone that group covers.
//! 2. Every later reading reports that same record: a describe answers exactly what the
//!    create answered, narrowed by the one filter name the `Filters` member doc publishes
//!    ("instance-profile-identifier – The instance profile name or ARN"), which therefore
//!    selects on either handle.
//! 3. A request DMS cannot accept persists nothing: a name outside the identifier grammar,
//!    a `NetworkType` outside the three values its doc publishes, a subnet group the
//!    account does not hold, and a name another profile already holds are each refused, and
//!    the profiles the account holds are unchanged afterwards.
//!
//! The rows span what the rules generalise over: which optional members a request carries
//! (none of them, one at a time, all at once), the three documented `NetworkType` values,
//! the case of a subnet-group identifier, how many VPC security groups are named, whether
//! the profile is public, and how many profiles the account holds (fewer and more than one
//! page). Nothing here reaches into either store: a subnet exists only because EC2 answered
//! for it, and a profile only because DMS did.

use std::collections::BTreeSet;

use serde_json::{json, Value};
use service_com_amazonaws_databasemigrationservice_amazondmsv20160101::state::{
    MAX_RECORDS_MAX, MAX_RECORDS_MIN,
};

use crate::migration_task_slice::{error_code, text, Emulator, ACCOUNT, REGION};
use crate::subnet_group_handle::{create_group, create_network};

/// Every member the model declares on the `InstanceProfile` shape.
///
/// The catalog's source is the shape itself:
/// `smithy_query(query="shape",shape="InstanceProfile",model_path="services/service-com-amazonaws-databasemigrationservice-amazondmsv20160101/smithy-model/com-amazonaws-databasemigrationservice-amazondmsv20160101.json")`.
/// It declares no status member and no tag list, so a profile reports neither.
const PROFILE_MEMBERS: &[&str] = &[
    "InstanceProfileArn",
    "AvailabilityZone",
    "KmsKeyArn",
    "PubliclyAccessible",
    "NetworkType",
    "InstanceProfileName",
    "Description",
    "InstanceProfileCreationTime",
    "SubnetGroupIdentifier",
    "VpcSecurityGroups",
];

/// The members every profile reports, whatever the request carried: its handle, the instant
/// it was created, and the three members DMS publishes a default for.
const ALWAYS_REPORTED: &[&str] = &[
    "InstanceProfileArn",
    "AvailabilityZone",
    "KmsKeyArn",
    "PubliclyAccessible",
    "InstanceProfileCreationTime",
];

/// The error code the framework answers a request that breaks a rule the model does not
/// express with.
const VALIDATION: &str = "ValidationException";

/// The error code DMS answers a parameter whose value it does not accept with.
const INVALID_PARAMETER_VALUE: &str = "InvalidParameterValueException";

/// The three values the `NetworkType` doc publishes: "A value of IPV4 ... A value of IPV6
/// ... A value of DUAL represents an instance profile with dual network type that supports
/// IPv4 and IPv6 addressing" (`CreateInstanceProfile$NetworkType`).
const IPV4: &str = "IPV4";
const IPV6: &str = "IPV6";
const DUAL: &str = "DUAL";

/// The identifier the suite's subnet group is created under, in the case the request names
/// it in.
const SUBNET_GROUP: &str = "IP-SUBNETS";

/// The member names of the JSON object `value`, or an empty set when it is not one.
fn member_names(value: &Value) -> BTreeSet<String> {
    value
        .as_object()
        .map(|object| object.keys().cloned().collect())
        .unwrap_or_default()
}

/// The names in `catalog`, as a set to compare a reported object against.
fn declared(catalog: &[&str]) -> BTreeSet<String> {
    catalog.iter().map(|name| (*name).to_string()).collect()
}

/// The profiles a describe reported, in the order it reported them.
fn profiles(response: &Value) -> Vec<Value> {
    response
        .pointer("/InstanceProfiles")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// How many profiles the account holds, read through the describe.
async fn held(emulator: &Emulator, case: &str) -> usize {
    profiles(
        &emulator
            .ok(case, "DescribeInstanceProfiles", &json!({}))
            .await,
    )
    .len()
}

/// Create a profile, asserting a 200, and answer the profile the create reports.
async fn create(emulator: &Emulator, case: &str, body: &Value) -> Value {
    emulator
        .ok(case, "CreateInstanceProfile", body)
        .await
        .pointer("/InstanceProfile")
        .cloned()
        .unwrap_or(Value::Null)
}

/// The zones of the Region, as EC2 reports them: the set the defaulted
/// `AvailabilityZone` has to come from, since that is where a profile can run.
async fn region_zones(ec2: &::aws_sdk_ec2::Client) -> Vec<String> {
    ec2.describe_availability_zones()
        .send()
        .await
        .unwrap_or_else(|error| panic!("setup: EC2 must report {REGION}'s zones: {error:?}"))
        .availability_zones()
        .iter()
        .filter_map(|zone| zone.zone_name().map(str::to_string))
        .collect()
}

/// What a profile must report for an optional member: the value, or that the member is
/// absent.
type Expected = Option<String>;

/// One request the create rule is asserted over, with what the profile it answers must
/// report.
struct Row {
    /// What this row varies.
    case: &'static str,
    /// The request body.
    body: Value,
    /// The name, description, addressing and subnet group the profile must report.
    name: Expected,
    description: Expected,
    network_type: Expected,
    subnet_group: Expected,
    /// The VPC security groups the profile must report, in order, or `None` for none.
    vpc_security_groups: Option<Vec<String>>,
    /// Whether the profile must report a public IP address.
    publicly_accessible: bool,
    /// The zone the profile must report, or `None` when the row leaves it to the default
    /// rule (checked against the zones EC2 reports instead).
    availability_zone: Expected,
    /// The key the profile must report, or `None` when the row leaves it to the default.
    kms_key_arn: Expected,
}

impl Row {
    /// A row carrying `body` and expecting every default.
    fn new(case: &'static str, body: Value) -> Self {
        Self {
            case,
            body,
            name: None,
            description: None,
            network_type: None,
            subnet_group: None,
            vpc_security_groups: None,
            publicly_accessible: true,
            availability_zone: None,
            kms_key_arn: None,
        }
    }

    /// The members this row's profile must report: the always-reported ones plus every
    /// optional member the row expects a value for.
    fn members(&self) -> BTreeSet<String> {
        let mut expected = declared(ALWAYS_REPORTED);
        for (member, value) in [
            ("InstanceProfileName", self.name.is_some()),
            ("Description", self.description.is_some()),
            ("NetworkType", self.network_type.is_some()),
            ("SubnetGroupIdentifier", self.subnet_group.is_some()),
            ("VpcSecurityGroups", self.vpc_security_groups.is_some()),
        ] {
            if value {
                expected.insert(member.to_string());
            }
        }
        expected
    }
}

/// A value as the `Expected` of a row.
fn some(value: &str) -> Expected {
    Some(value.to_string())
}

/// Every row, built from the network EC2 answered for and the group DMS holds over it.
fn rows(zones: &[String], group_zone: &str) -> Vec<Row> {
    let key = format!("arn:aws:kms:{REGION}:{ACCOUNT}:key/8f3b1c0e-0000-4a11-9b77-1e2d3c4b5a60");
    let named_zone = zones
        .get(2)
        .cloned()
        .unwrap_or_else(|| zones[0].clone());
    vec![
        Row::new("no optional member at all", json!({})),
        Row {
            name: some("ip-named"),
            description: some("the profile the handle rule is read over"),
            ..Row::new(
                "a name and a description",
                json!({
                    "InstanceProfileName": "ip-named",
                    "Description": "the profile the handle rule is read over",
                }),
            )
        },
        Row {
            name: some("a"),
            ..Row::new(
                "the narrowest name the grammar allows: one letter",
                json!({ "InstanceProfileName": "a" }),
            )
        },
        Row {
            name: some("ip-zoned"),
            availability_zone: Some(named_zone.clone()),
            ..Row::new(
                "a caller-named Availability Zone",
                json!({ "InstanceProfileName": "ip-zoned", "AvailabilityZone": named_zone }),
            )
        },
        Row {
            name: some("ip-keyed"),
            kms_key_arn: Some(key.clone()),
            ..Row::new(
                "a caller-named KMS key",
                json!({ "InstanceProfileName": "ip-keyed", "KmsKeyArn": key }),
            )
        },
        Row {
            name: some("ip-private"),
            publicly_accessible: false,
            ..Row::new(
                "a private IP address",
                json!({ "InstanceProfileName": "ip-private", "PubliclyAccessible": false }),
            )
        },
        Row {
            name: some("ip-ipv4"),
            network_type: some(IPV4),
            ..Row::new(
                "IPv4 addressing",
                json!({ "InstanceProfileName": "ip-ipv4", "NetworkType": IPV4 }),
            )
        },
        Row {
            name: some("ip-ipv6"),
            network_type: some(IPV6),
            ..Row::new(
                "IPv6 addressing",
                json!({ "InstanceProfileName": "ip-ipv6", "NetworkType": IPV6 }),
            )
        },
        Row {
            name: some("ip-dual"),
            network_type: some(DUAL),
            ..Row::new(
                "dual-stack addressing",
                json!({ "InstanceProfileName": "ip-dual", "NetworkType": DUAL }),
            )
        },
        Row {
            name: some("ip-grouped"),
            // "This value is stored as a lowercase string", so the group is reported under
            // the identifier it is held as, whatever case the request named it in.
            subnet_group: some(&SUBNET_GROUP.to_lowercase()),
            availability_zone: some(group_zone),
            ..Row::new(
                "a subnet group, named in upper case",
                json!({
                    "InstanceProfileName": "ip-grouped",
                    "SubnetGroupIdentifier": SUBNET_GROUP,
                }),
            )
        },
        Row {
            name: some("ip-one-group"),
            vpc_security_groups: Some(vec!["sg-0a1b2c3d".to_string()]),
            ..Row::new(
                "one VPC security group",
                json!({
                    "InstanceProfileName": "ip-one-group",
                    "VpcSecurityGroups": ["sg-0a1b2c3d"],
                }),
            )
        },
        Row {
            name: some("ip-three-groups"),
            vpc_security_groups: Some(
                ["sg-33333333", "sg-11111111", "sg-22222222"]
                    .iter()
                    .map(|id| (*id).to_string())
                    .collect(),
            ),
            ..Row::new(
                "three VPC security groups, in the order the request named them",
                json!({
                    "InstanceProfileName": "ip-three-groups",
                    "VpcSecurityGroups": ["sg-33333333", "sg-11111111", "sg-22222222"],
                }),
            )
        },
        Row {
            name: some("ip-tagged"),
            ..Row::new(
                "tags, which the InstanceProfile shape declares no member for",
                json!({
                    "InstanceProfileName": "ip-tagged",
                    "Tags": [{ "Key": "owner", "Value": "migration" }],
                }),
            )
        },
        Row {
            name: some("ip-everything"),
            description: some("every optional member at once"),
            network_type: some(DUAL),
            subnet_group: some(&SUBNET_GROUP.to_lowercase()),
            vpc_security_groups: Some(vec!["sg-44444444".to_string()]),
            publicly_accessible: false,
            availability_zone: Some(named_zone.clone()),
            kms_key_arn: Some(key.clone()),
            ..Row::new(
                "every optional member at once",
                json!({
                    "InstanceProfileName": "ip-everything",
                    "Description": "every optional member at once",
                    "NetworkType": DUAL,
                    "SubnetGroupIdentifier": SUBNET_GROUP,
                    "VpcSecurityGroups": ["sg-44444444"],
                    "PubliclyAccessible": false,
                    "AvailabilityZone": named_zone,
                    "KmsKeyArn": key,
                }),
            )
        },
    ]
}

/// Assert that `profile` is what `row` asked for.
fn assert_row(row: &Row, profile: &Value, zones: &[String]) {
    let case = row.case;
    assert_eq!(
        member_names(profile),
        row.members(),
        "case {case:?}: expected a profile to report the always-reported members plus the \
         ones the request carried, got {profile}"
    );
    for name in member_names(profile) {
        assert!(
            PROFILE_MEMBERS.contains(&name.as_str()),
            "case {case:?}: expected only members the model declares on the InstanceProfile \
             shape, got {name:?} in {profile}"
        );
    }

    let arn = text(profile, "/InstanceProfileArn");
    let prefix = format!("arn:aws:dms:{REGION}:{ACCOUNT}:instance-profile:");
    assert!(
        arn.starts_with(&prefix) && arn.len() > prefix.len(),
        "case {case:?}: expected an instance-profile ARN under {prefix:?}, got {arn:?}"
    );
    assert!(
        profile
            .get("InstanceProfileCreationTime")
            .and_then(Value::as_str)
            .and_then(|at| ::aws_smithy_types::DateTime::from_str(
                at,
                ::aws_smithy_types::date_time::Format::DateTime
            )
            .ok())
            .is_some_and(|at| at.secs() > 0),
        "case {case:?}: expected the instant the profile was created, as the ISO-8601 \
         date-time string the model declares for the member, got {profile}"
    );
    assert_eq!(
        profile.get("PubliclyAccessible").and_then(Value::as_bool),
        Some(row.publicly_accessible),
        "case {case:?}: expected PubliclyAccessible {}, got {profile}",
        row.publicly_accessible
    );

    for (member, expected) in [
        ("InstanceProfileName", &row.name),
        ("Description", &row.description),
        ("NetworkType", &row.network_type),
        ("SubnetGroupIdentifier", &row.subnet_group),
    ] {
        if let Some(expected) = expected {
            let reported = text(profile, &format!("/{member}"));
            assert_eq!(
                &reported, expected,
                "case {case:?}: expected {member} {expected:?}, got {reported:?}"
            );
        }
    }

    let zone = text(profile, "/AvailabilityZone");
    match &row.availability_zone {
        Some(expected) => assert_eq!(
            &zone, expected,
            "case {case:?}: expected the zone the profile runs in to be {expected:?}, got \
             {zone:?}"
        ),
        // The default is "a random, system-chosen Availability Zone in the ... Region", so
        // what it has to be is a zone the Region actually has.
        None => assert!(
            zones.contains(&zone),
            "case {case:?}: expected a zone of {REGION} ({zones:?}), got {zone:?}"
        ),
    }

    let key = text(profile, "/KmsKeyArn");
    match &row.kms_key_arn {
        Some(expected) => assert_eq!(
            &key, expected,
            "case {case:?}: expected the key the request named, got {key:?}"
        ),
        // "DMS uses an Amazon Web Services owned encryption key to encrypt your resources",
        // which is a key of the account in this Region.
        None => assert!(
            key.starts_with(&format!("arn:aws:kms:{REGION}:{ACCOUNT}:key/")),
            "case {case:?}: expected the account's DMS-owned key for {REGION}, got {key:?}"
        ),
    }

    if let Some(expected) = &row.vpc_security_groups {
        let reported: Vec<String> = profile
            .pointer("/VpcSecurityGroups")
            .and_then(Value::as_array)
            .map(|values| {
                values
                    .iter()
                    .map(|value| value.as_str().unwrap_or("<not a string>").to_string())
                    .collect()
            })
            .unwrap_or_default();
        assert_eq!(
            &reported, expected,
            "case {case:?}: expected the VPC security groups the request named, in that \
             order, got {reported:?}"
        );
    }
}

#[tokio::test]
async fn a_created_profile_reports_the_record_and_reads_back_identically() {
    let (emulator, ec2, _iam) = Emulator::with_network();
    let network = create_network(&ec2).await;
    let zones = region_zones(&ec2).await;
    let subnet_ids: Vec<String> = network
        .ipv4_only
        .iter()
        .take(2)
        .map(|subnet| subnet.id.clone())
        .collect();
    create_group(&emulator, "instance profiles", SUBNET_GROUP, &subnet_ids).await;
    let group_zone = network.ipv4_only[0].zone.clone();

    let mut created: Vec<Value> = Vec::new();
    let mut arns: BTreeSet<String> = BTreeSet::new();
    for row in rows(&zones, &group_zone) {
        let profile = create(&emulator, row.case, &row.body).await;
        assert_row(&row, &profile, &zones);

        let arn = text(&profile, "/InstanceProfileArn");
        assert!(
            arns.insert(arn.clone()),
            "case {:?}: expected an ARN no other profile holds, got {arn:?} twice",
            row.case
        );

        // The ROUND TRIP, over both handles the one documented filter name resolves: "the
        // instance profile name or ARN".
        let mut handles = vec![arn];
        handles.extend(row.name.clone());
        for handle in handles {
            let described = emulator
                .ok(
                    row.case,
                    "DescribeInstanceProfiles",
                    &json!({
                        "Filters": [{
                            "Name": "instance-profile-identifier",
                            "Values": [handle],
                        }],
                    }),
                )
                .await;
            assert_eq!(
                profiles(&described),
                vec![profile.clone()],
                "case {:?}: expected the filter {handle:?} to select the profile the \
                 create answered, got {described}",
                row.case
            );
        }

        created.push(profile);
    }

    // Every profile the account holds, in the order the describe reports them, each exactly
    // as its create answered.
    let described = emulator
        .ok("every profile", "DescribeInstanceProfiles", &json!({}))
        .await;
    assert_eq!(
        profiles(&described),
        created,
        "case \"every profile\": expected the describe to report every profile the account \
         holds as its create answered, got {described}"
    );
    assert!(
        described.get("Marker").is_none(),
        "case \"every profile\": expected no Marker when one page covers the account, got \
         {described}"
    );

    // The reading is stable: a second describe of an unchanged account answers identically.
    let again = emulator
        .ok("read twice", "DescribeInstanceProfiles", &json!({}))
        .await;
    assert_eq!(
        again, described,
        "case \"read twice\": expected an unchanged account to read back identically, got \
         {again}"
    );
}

#[tokio::test]
async fn a_request_dms_cannot_accept_persists_no_profile() {
    let (emulator, ec2, _iam) = Emulator::with_network();
    let network = create_network(&ec2).await;
    let subnet_ids: Vec<String> = network
        .ipv4_only
        .iter()
        .take(2)
        .map(|subnet| subnet.id.clone())
        .collect();
    create_group(&emulator, "refusals", SUBNET_GROUP, &subnet_ids).await;

    create(
        &emulator,
        "the name another profile holds",
        &json!({ "InstanceProfileName": "ip-taken" }),
    )
    .await;
    let before = held(&emulator, "before the refusals").await;

    // The grammar is the one this model publishes for the identifier a later operation
    // names a profile by: "Identifiers must begin with a letter and must contain only ASCII
    // letters, digits, and hyphens. They can't end with a hyphen, or contain two
    // consecutive hyphens" (`CreateMigrationProject$InstanceProfileIdentifier`).
    let rows: Vec<(&str, Value, &str, String)> = vec![
        (
            "a name with an underscore",
            json!({ "InstanceProfileName": "ip_underscore" }),
            VALIDATION,
            "InstanceProfileName must contain only ASCII letters, digits and hyphens: \
             ip_underscore"
                .to_string(),
        ),
        (
            "a name beginning with a digit",
            json!({ "InstanceProfileName": "1-profile" }),
            VALIDATION,
            "InstanceProfileName must begin with a letter: 1-profile".to_string(),
        ),
        (
            "a name ending with a hyphen",
            json!({ "InstanceProfileName": "ip-trailing-" }),
            VALIDATION,
            "InstanceProfileName must not end with a hyphen: ip-trailing-".to_string(),
        ),
        (
            "a name with two consecutive hyphens",
            json!({ "InstanceProfileName": "ip--double" }),
            VALIDATION,
            "InstanceProfileName must not contain two consecutive hyphens: ip--double"
                .to_string(),
        ),
        (
            "an empty name",
            json!({ "InstanceProfileName": "" }),
            VALIDATION,
            "InstanceProfileName must not be empty".to_string(),
        ),
        (
            "a documented NetworkType in lower case",
            json!({ "InstanceProfileName": "ip-lower", "NetworkType": "ipv4" }),
            INVALID_PARAMETER_VALUE,
            "Invalid value ipv4 for NetworkType".to_string(),
        ),
        (
            "a NetworkType outside the published values",
            json!({ "InstanceProfileName": "ip-ipv5", "NetworkType": "IPV5" }),
            INVALID_PARAMETER_VALUE,
            "Invalid value IPV5 for NetworkType".to_string(),
        ),
        (
            "a subnet group the account does not hold",
            json!({ "InstanceProfileName": "ip-no-group", "SubnetGroupIdentifier": "ip-absent" }),
            "ResourceNotFoundFault",
            "Replication Subnet Group 'ip-absent' does not exist.".to_string(),
        ),
        // A name another profile holds is a parameter VALUE DMS will not accept, and its
        // sentence states nothing about the profile that holds it; the rule and its rows are
        // `tests/all/instance_profile_errors.rs`.
        (
            "a name another profile of the account already holds",
            json!({ "InstanceProfileName": "ip-taken" }),
            INVALID_PARAMETER_VALUE,
            "An instance profile with the provided name already exists. Enter a different \
             name."
                .to_string(),
        ),
    ];

    for (case, body, code, message) in rows {
        let (status, response) = emulator.call("CreateInstanceProfile", &body).await;
        assert_eq!(
            (status, error_code(&response), text(&response, "/message")),
            (400, code.to_string(), message.clone()),
            "case {case:?}: expected the create to be refused with {code} {message:?}, got \
             {status} {response}"
        );
    }

    let after = held(&emulator, "after the refusals").await;
    assert_eq!(
        after, before,
        "expected a refused create to persist nothing, so the account still holds {before} \
         profile(s), got {after}"
    );
}

#[tokio::test]
async fn filters_and_pages_narrow_a_describe_to_the_profiles_the_caller_asked_for() {
    let (emulator, _ec2, _iam) = Emulator::with_network();

    // Each published bound of `MaxRecords` ("Default: 100", "Constraints: Minimum 20,
    // maximum 100"), and one value past each.
    for (case, max_records, expected) in [
        ("no MaxRecords", None, 200),
        ("one below the minimum", Some(MAX_RECORDS_MIN - 1), 400),
        ("the published minimum", Some(MAX_RECORDS_MIN), 200),
        ("the published maximum", Some(MAX_RECORDS_MAX), 200),
        ("one above the maximum", Some(MAX_RECORDS_MAX + 1), 400),
        ("zero", Some(0), 400),
        ("negative", Some(-1), 400),
    ] {
        let body = match max_records {
            Some(max_records) => json!({ "MaxRecords": max_records }),
            None => json!({}),
        };
        let (status, response) = emulator.call("DescribeInstanceProfiles", &body).await;
        assert_eq!(
            status, expected,
            "case {case:?}: expected {expected}, got {status} {response}"
        );
        if expected == 400 {
            assert_eq!(
                error_code(&response),
                VALIDATION,
                "case {case:?}: expected a ValidationException, got {response}"
            );
        }
    }

    // A filter name the operation does not document selects nothing it can narrow by, so
    // the request is refused rather than answered with profiles the caller excluded.
    for (case, name) in [
        ("a filter name from another describe", "replication-subnet-group-id"),
        ("the documented name in upper case", "INSTANCE-PROFILE-IDENTIFIER"),
    ] {
        let (status, response) = emulator
            .call(
                "DescribeInstanceProfiles",
                &json!({ "Filters": [{ "Name": name, "Values": ["ip-paged-000"] }] }),
            )
            .await;
        assert_eq!(
            (status, error_code(&response), text(&response, "/message")),
            (
                400,
                INVALID_PARAMETER_VALUE.to_string(),
                format!("Unrecognized filter name: {name}")
            ),
            "case {case:?}: expected the describe to be refused, got {status} {response}"
        );
    }

    // More profiles than a minimum-sized page holds, so the scan has to resume.
    let page = usize::try_from(MAX_RECORDS_MIN).expect("a positive page size");
    let total = page + 3;
    for index in 0..total {
        create(
            &emulator,
            "paged scan",
            &json!({ "InstanceProfileName": format!("ip-paged-{index:03}") }),
        )
        .await;
    }

    let whole = emulator
        .ok(
            "one page for the whole scan",
            "DescribeInstanceProfiles",
            &json!({ "MaxRecords": MAX_RECORDS_MAX }),
        )
        .await;
    let whole = profiles(&whole);
    assert_eq!(
        whole.len(),
        total,
        "case \"one page for the whole scan\": expected every profile, got {}",
        whole.len()
    );

    let first = emulator
        .ok(
            "first page",
            "DescribeInstanceProfiles",
            &json!({ "MaxRecords": MAX_RECORDS_MIN }),
        )
        .await;
    let first_page = profiles(&first);
    assert_eq!(
        first_page.len(),
        page,
        "case \"first page\": expected {page} profiles, got {first}"
    );
    let marker = first
        .get("Marker")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    assert!(
        !marker.is_empty(),
        "case \"first page\": expected a Marker when profiles remain, got {first}"
    );
    assert!(
        !marker.contains(':'),
        "case \"first page\": expected an opaque Marker, got {marker:?}"
    );

    let second = emulator
        .ok(
            "second page",
            "DescribeInstanceProfiles",
            &json!({ "MaxRecords": MAX_RECORDS_MIN, "Marker": marker }),
        )
        .await;
    let second_page = profiles(&second);
    assert_eq!(
        second_page.len(),
        total - page,
        "case \"second page\": expected the remaining {} profiles, got {second}",
        total - page
    );
    assert!(
        second.get("Marker").is_none(),
        "case \"second page\": expected no Marker on the final page, got {second}"
    );

    let paged: Vec<Value> = first_page.into_iter().chain(second_page).collect();
    assert_eq!(
        paged, whole,
        "case \"paged scan\": expected the pages to cover every profile exactly once, in \
         the order the describe reports them"
    );

    // A filter that selects no profile is a profile DMS could not find, not an empty answer;
    // the rule and its rows are `tests/all/instance_profile_errors.rs`.
    let (status, none) = emulator
        .call(
            "DescribeInstanceProfiles",
            &json!({
                "Filters": [{
                    "Name": "instance-profile-identifier",
                    "Values": ["ip-nobody-holds"],
                }],
            }),
        )
        .await;
    assert_eq!(
        (status, error_code(&none)),
        (400, "ResourceNotFoundFault".to_string()),
        "case \"a value naming no profile\": expected the describe to be refused as not found, \
         got {status} {none}"
    );

    // One filter naming two profiles selects both, in the describe's own order.
    let two = emulator
        .ok(
            "two values naming two profiles",
            "DescribeInstanceProfiles",
            &json!({
                "Filters": [{
                    "Name": "instance-profile-identifier",
                    "Values": ["ip-paged-004", "ip-paged-001"],
                }],
            }),
        )
        .await;
    let names: Vec<String> = profiles(&two)
        .iter()
        .map(|profile| text(profile, "/InstanceProfileName"))
        .collect();
    assert_eq!(
        names,
        vec!["ip-paged-001".to_string(), "ip-paged-004".to_string()],
        "case \"two values naming two profiles\": expected both profiles in creation order, \
         got {names:?}"
    );

    // A marker this emulator did not mint is refused rather than silently ignored.
    for (case, marker) in [
        ("not hex", "ip-paged-000"),
        ("hex that names nothing", "6e6f742d616e2d61726e"),
    ] {
        let (status, response) = emulator
            .call(
                "DescribeInstanceProfiles",
                &json!({ "MaxRecords": MAX_RECORDS_MIN, "Marker": marker }),
            )
            .await;
        assert_eq!(
            (status, error_code(&response).as_str()),
            (400, VALIDATION),
            "case {case:?}: expected the marker to be refused, got {status} {response}"
        );
    }
}
