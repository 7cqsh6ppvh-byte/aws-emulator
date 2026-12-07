// SPDX-License-Identifier: CC0-1.0

//! What `ModifyInstanceProfile` writes, and what it refuses — end to end over the real
//! request path (`POST /` with `X-Amz-Target: AmazonDMSv20160101.<Op>` and an awsJson1_1
//! body), so the protocol codec takes part exactly as it does for an SDK client.
//!
//! The rules under test:
//!
//! 1. A modify applies every member the request NAMES to the profile and leaves every member
//!    it does not name as the profile holds it. The answer is the profile as it stands after
//!    the call, and `DescribeInstanceProfiles` reports exactly that same record afterwards:
//!    the handle the profile was minted with (its ARN) and the instant it was created never
//!    move.
//! 2. The identifier it resolves is the same "instance profile name or ARN" handle every
//!    other operation naming a profile resolves, so a modify addressed by either handle
//!    reaches the same profile, a rename makes the NEW name the handle, and an identifier
//!    that resolves to no profile is refused as a resource DMS could not find.
//! 3. A value the service will not accept is refused and writes nothing: a name outside the
//!    identifier grammar, a name another profile of the account already holds, a
//!    `NetworkType` outside the three values its doc publishes, a subnet group the account
//!    does not hold, and a profile a migration project still runs in ("All migration projects
//!    associated with the instance profile must be deleted or modified before you can modify
//!    the instance profile").
//!
//! What a create persists and what a describe reports is `tests/all/instance_profiles.rs`;
//! the two refusals the create and the describe answer, and what the delete takes out of the
//! account, are `tests/all/instance_profile_errors.rs`.

use serde_json::{json, Value};

use crate::migration_task_slice::{error_code, text, Emulator, ACCOUNT, REGION};
use crate::subnet_group_handle::{create_group, create_network};

/// The error code the framework answers a request that breaks a rule the model does not
/// express with.
const VALIDATION: &str = "ValidationException";

/// The error code DMS answers a parameter whose value it will not accept with.
const INVALID_PARAMETER_VALUE: &str = "InvalidParameterValueException";

/// The fixed sentence a `ModifyInstanceProfile` whose identifier names no instance profile
/// the account holds is refused with: it names the resource KIND, not the identifier.
const NOT_FOUND: &str =
    "DMS can't find the instance profile. Check that it exists in your AWS Region or choose \
     another instance profile.";

/// The profiles a describe reported, in the order it reported them.
fn profiles(response: &Value) -> Vec<Value> {
    response
        .pointer("/InstanceProfiles")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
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

/// Modify a profile, asserting a 200, and answer the profile the modify reports.
async fn modify(emulator: &Emulator, case: &str, body: &Value) -> Value {
    emulator
        .ok(case, "ModifyInstanceProfile", body)
        .await
        .pointer("/InstanceProfile")
        .cloned()
        .unwrap_or(Value::Null)
}

/// The one profile a filter on `identifier` selects, asserting the filter selects exactly
/// one.
async fn described(emulator: &Emulator, case: &str, identifier: &str) -> Value {
    let response = emulator
        .ok(
            case,
            "DescribeInstanceProfiles",
            &json!({
                "Filters": [{
                    "Name": "instance-profile-identifier",
                    "Values": [identifier],
                }],
            }),
        )
        .await;
    let reported = profiles(&response);
    assert_eq!(
        reported.len(),
        1,
        "case {case:?}: expected the filter {identifier:?} to select exactly one profile, got \
         {response}"
    );
    reported[0].clone()
}

/// The body of the profile every row starts from: every member a create takes without
/// naming another resource, so each row can be asserted to have changed only what it named.
fn baseline(name: &str) -> Value {
    json!({
        "InstanceProfileName": name,
        "Description": "the profile a modify row starts from",
        "NetworkType": "IPV4",
        "PubliclyAccessible": true,
        "KmsKeyArn": format!("arn:aws:kms:{REGION}:{ACCOUNT}:key/11111111-2222-3333-4444-555555555555"),
        "VpcSecurityGroups": ["sg-11111111"],
    })
}

/// One modify the rule is asserted over: the members the request names, and the members the
/// profile must report differently afterwards.
struct Row {
    /// What this row varies.
    case: &'static str,
    /// The members the modify names, beside the identifier.
    names: Value,
    /// The members whose reported value the modify must have changed, as pointer and value.
    changed: Vec<(&'static str, Value)>,
}

/// The rows: each names a different subset of the members `ModifyInstanceProfile` takes —
/// one member, several at once, and a value equal to the one the profile already holds.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "the description alone",
            names: json!({ "Description": "a description the modify wrote" }),
            changed: vec![(
                "/Description",
                json!("a description the modify wrote"),
            )],
        },
        Row {
            case: "the addressing alone",
            names: json!({ "NetworkType": "DUAL" }),
            changed: vec![("/NetworkType", json!("DUAL"))],
        },
        Row {
            case: "accessibility alone, turned off",
            names: json!({ "PubliclyAccessible": false }),
            changed: vec![("/PubliclyAccessible", json!(false))],
        },
        Row {
            case: "the zone alone",
            names: json!({ "AvailabilityZone": format!("{REGION}c") }),
            changed: vec![("/AvailabilityZone", json!(format!("{REGION}c")))],
        },
        Row {
            case: "the key alone",
            names: json!({
                "KmsKeyArn": format!(
                    "arn:aws:kms:{REGION}:{ACCOUNT}:key/99999999-8888-7777-6666-555555555555"
                ),
            }),
            changed: vec![(
                "/KmsKeyArn",
                json!(format!(
                    "arn:aws:kms:{REGION}:{ACCOUNT}:key/99999999-8888-7777-6666-555555555555"
                )),
            )],
        },
        Row {
            case: "a longer list of VPC security groups, in the order the request named them",
            names: json!({ "VpcSecurityGroups": ["sg-33333333", "sg-22222222"] }),
            changed: vec![(
                "/VpcSecurityGroups",
                json!(["sg-33333333", "sg-22222222"]),
            )],
        },
        Row {
            case: "several members at once",
            names: json!({
                "Description": "several members at once",
                "NetworkType": "IPV6",
                "PubliclyAccessible": false,
            }),
            changed: vec![
                ("/Description", json!("several members at once")),
                ("/NetworkType", json!("IPV6")),
                ("/PubliclyAccessible", json!(false)),
            ],
        },
        Row {
            case: "a value the profile already holds",
            names: json!({ "NetworkType": "IPV4" }),
            changed: vec![],
        },
        Row {
            case: "nothing but the identifier",
            names: json!({}),
            changed: vec![],
        },
    ]
}

#[tokio::test]
async fn a_modify_writes_what_it_names_and_leaves_the_rest_as_the_profile_holds_it() {
    let emulator = Emulator::new();

    for (index, row) in rows().into_iter().enumerate() {
        let name = format!("ip-modified-{index}");
        let created = create(&emulator, row.case, &baseline(&name)).await;
        let arn = text(&created, "/InstanceProfileArn");

        // Addressed by the ARN on even rows and by the name on odd ones: the identifier is
        // "the instance profile name or ARN", so both reach the same profile.
        let identifier = if index % 2 == 0 {
            arn.clone()
        } else {
            name.clone()
        };
        let mut body = row.names.clone();
        body["InstanceProfileIdentifier"] = json!(identifier);

        let modified = modify(&emulator, row.case, &body).await;

        // What the row named is what changed; everything else is the profile as the create
        // answered it, the ARN and the creation instant included.
        let mut expected = created.clone();
        for (pointer, value) in &row.changed {
            let member = pointer.trim_start_matches('/');
            expected[member] = value.clone();
        }
        assert_eq!(
            modified, expected,
            "case {:?}: expected the modify to answer the profile with only what it named \
             changed, got {modified}",
            row.case
        );

        // And the store holds that same record: a later reading reports it unchanged.
        let read = described(&emulator, row.case, &arn).await;
        assert_eq!(
            read, modified,
            "case {:?}: expected a later reading to report what the modify answered, got \
             {read}",
            row.case
        );
    }
}

#[tokio::test]
async fn a_rename_moves_the_handle_the_profile_answers_to() {
    let emulator = Emulator::new();

    let created = create(&emulator, "a renamed profile", &baseline("ip-before")).await;
    let arn = text(&created, "/InstanceProfileArn");

    let renamed = modify(
        &emulator,
        "a renamed profile",
        &json!({
            "InstanceProfileIdentifier": "ip-before",
            "InstanceProfileName": "ip-after",
        }),
    )
    .await;
    assert_eq!(
        text(&renamed, "/InstanceProfileName"),
        "ip-after",
        "case \"a renamed profile\": expected the name the modify named, got {renamed}"
    );
    assert_eq!(
        text(&renamed, "/InstanceProfileArn"),
        arn,
        "case \"a renamed profile\": expected the ARN the create minted to be unchanged, got \
         {renamed}"
    );

    // The NEW name is the handle from now on, beside the ARN, which never moves.
    for (case, identifier) in [("by the new name", "ip-after"), ("by the ARN", arn.as_str())] {
        let read = described(&emulator, case, identifier).await;
        assert_eq!(
            read, renamed,
            "case {case:?}: expected the renamed profile, got {read}"
        );
    }

    // And the old name names nothing: a filter on it selects no profile, and a modify
    // addressed by it resolves nothing.
    let (status, response) = emulator
        .call(
            "ModifyInstanceProfile",
            &json!({ "InstanceProfileIdentifier": "ip-before", "Description": "too late" }),
        )
        .await;
    assert_eq!(
        (status, error_code(&response), text(&response, "/message")),
        (400, "ResourceNotFoundFault".to_string(), NOT_FOUND.to_string()),
        "case \"by the old name\": expected the modify to be refused as not found, got {status} \
         {response}"
    );

    // Renaming a profile to the name it already carries is not a collision with itself.
    let again = modify(
        &emulator,
        "renamed to the name it holds",
        &json!({
            "InstanceProfileIdentifier": "ip-after",
            "InstanceProfileName": "ip-after",
        }),
    )
    .await;
    assert_eq!(
        again, renamed,
        "case \"renamed to the name it holds\": expected the profile unchanged, got {again}"
    );
}

#[tokio::test]
async fn a_modify_the_service_cannot_accept_writes_nothing() {
    let (emulator, ec2, _iam) = Emulator::with_network();
    let network = create_network(&ec2).await;
    let subnet_ids: Vec<String> = network
        .ipv4_only
        .iter()
        .take(2)
        .map(|subnet| subnet.id.clone())
        .collect();
    create_group(&emulator, "modify refusals", "IP-MODIFY-SUBNETS", &subnet_ids).await;

    let created = create(&emulator, "the profile a refusal leaves alone", &baseline("ip-refuse")).await;
    let arn = text(&created, "/InstanceProfileArn");
    create(&emulator, "a profile holding another name", &baseline("ip-other")).await;

    // The grammar is the one this model publishes for the identifier a later operation names
    // a profile by: "Identifiers must begin with a letter and must contain only ASCII
    // letters, digits, and hyphens. They can't end with a hyphen, or contain two consecutive
    // hyphens" (`ModifyInstanceProfile$InstanceProfileIdentifier`).
    let absent_arn =
        format!("arn:aws:dms:{REGION}:{ACCOUNT}:instance-profile:ABSENTABSENTABSENTABSENTABSE");
    let rows: Vec<(&str, Value, &str, String)> = vec![
        (
            "a new name with an underscore",
            json!({ "InstanceProfileName": "ip_underscore" }),
            VALIDATION,
            "InstanceProfileName must contain only ASCII letters, digits and hyphens: \
             ip_underscore"
                .to_string(),
        ),
        (
            "a new name beginning with a digit",
            json!({ "InstanceProfileName": "1-profile" }),
            VALIDATION,
            "InstanceProfileName must begin with a letter: 1-profile".to_string(),
        ),
        (
            "a new name ending with a hyphen",
            json!({ "InstanceProfileName": "ip-trailing-" }),
            VALIDATION,
            "InstanceProfileName must not end with a hyphen: ip-trailing-".to_string(),
        ),
        (
            "a new name another profile of the account already holds",
            json!({ "InstanceProfileName": "ip-other" }),
            INVALID_PARAMETER_VALUE,
            "An instance profile with the provided name already exists. Enter a different name."
                .to_string(),
        ),
        (
            "an addressing outside the published values",
            json!({ "NetworkType": "IPV5" }),
            INVALID_PARAMETER_VALUE,
            "Invalid value IPV5 for NetworkType".to_string(),
        ),
        (
            "a documented addressing in lower case",
            json!({ "NetworkType": "dual" }),
            INVALID_PARAMETER_VALUE,
            "Invalid value dual for NetworkType".to_string(),
        ),
        (
            "a subnet group the account does not hold",
            json!({ "SubnetGroupIdentifier": "ip-absent-group" }),
            "ResourceNotFoundFault",
            "Replication Subnet Group 'ip-absent-group' does not exist.".to_string(),
        ),
    ];

    for (case, names, code, message) in rows {
        let mut body = names.clone();
        body["InstanceProfileIdentifier"] = json!(arn);
        let (status, response) = emulator.call("ModifyInstanceProfile", &body).await;
        assert_eq!(
            (status, error_code(&response), text(&response, "/message")),
            (400, code.to_string(), message.clone()),
            "case {case:?}: expected the modify to be refused with {code} {message:?}, got \
             {status} {response}"
        );
    }

    // An identifier that resolves to no profile at all, whichever handle it is written as.
    for (case, identifier) in [
        ("a name nobody holds", "ip-nobody-holds"),
        ("an ARN nobody holds", absent_arn.as_str()),
    ] {
        let (status, response) = emulator
            .call(
                "ModifyInstanceProfile",
                &json!({
                    "InstanceProfileIdentifier": identifier,
                    "Description": "a description nothing holds",
                }),
            )
            .await;
        assert_eq!(
            (status, error_code(&response), text(&response, "/message")),
            (400, "ResourceNotFoundFault".to_string(), NOT_FOUND.to_string()),
            "case {case:?}: expected the modify to be refused as not found, got {status} \
             {response}"
        );
    }

    // Every refusal wrote nothing: the profile is still the one the create answered.
    let read = described(&emulator, "after the refusals", &arn).await;
    assert_eq!(
        read, created,
        "case \"after the refusals\": expected the profile to be unchanged, got {read}"
    );

    // A subnet group the account DOES hold is applied, and the profile then runs in a zone
    // that group covers, since that is the network it was moved into.
    let moved = modify(
        &emulator,
        "moved into a subnet group",
        &json!({
            "InstanceProfileIdentifier": arn,
            "SubnetGroupIdentifier": "IP-MODIFY-SUBNETS",
        }),
    )
    .await;
    assert_eq!(
        text(&moved, "/SubnetGroupIdentifier"),
        "ip-modify-subnets",
        "case \"moved into a subnet group\": expected the identifier as the group is stored, \
         got {moved}"
    );
    let group_zones: Vec<String> = network
        .ipv4_only
        .iter()
        .take(2)
        .map(|subnet| subnet.zone.clone())
        .collect();
    let zone = text(&moved, "/AvailabilityZone");
    assert!(
        group_zones.contains(&zone),
        "case \"moved into a subnet group\": expected a zone the group covers ({group_zones:?}), \
         got {zone:?}"
    );
}

#[tokio::test]
async fn a_profile_a_migration_project_runs_in_is_not_modified() {
    let emulator = Emulator::new();

    let created = create(&emulator, "a profile a project runs in", &baseline("ip-held-by-mp")).await;
    let arn = text(&created, "/InstanceProfileArn");

    for side in ["source", "target"] {
        emulator
            .ok(
                "the project's data providers",
                "CreateDataProvider",
                &json!({
                    "DataProviderName": format!("ip-held-{side}"),
                    "Engine": "postgres",
                    "Settings": {
                        "PostgreSqlSettings": {
                            "ServerName": format!("{side}.data.example.com"),
                            "Port": 5432,
                            "DatabaseName": "appdb",
                        },
                    },
                }),
            )
            .await;
    }
    emulator
        .ok(
            "the project that runs in the profile",
            "CreateMigrationProject",
            &json!({
                "MigrationProjectName": "mp-holding-the-profile",
                "InstanceProfileIdentifier": "ip-held-by-mp",
                "SourceDataProviderDescriptors": [
                    { "DataProviderIdentifier": "ip-held-source" },
                ],
                "TargetDataProviderDescriptors": [
                    { "DataProviderIdentifier": "ip-held-target" },
                ],
            }),
        )
        .await;

    // The verdict is about the PROFILE, so it holds whichever handle addresses it and
    // whatever the modify would have written.
    for (case, identifier, names) in [
        (
            "the held profile by name",
            "ip-held-by-mp".to_string(),
            json!({ "Description": "a description a held profile does not take" }),
        ),
        (
            "the held profile by ARN",
            arn.clone(),
            json!({ "NetworkType": "DUAL" }),
        ),
    ] {
        let mut body = names.clone();
        body["InstanceProfileIdentifier"] = json!(identifier);
        let (status, response) = emulator.call("ModifyInstanceProfile", &body).await;
        assert_eq!(
            (status, error_code(&response), text(&response, "/message")),
            (
                400,
                "InvalidResourceStateFault".to_string(),
                "All migration projects associated with the instance profile must be deleted \
                 or modified before you can modify the instance profile."
                    .to_string()
            ),
            "case {case:?}: expected the modify to be refused as an invalid resource state, \
             got {status} {response}"
        );
    }

    // The refused modifies wrote nothing.
    let read = described(&emulator, "after the refusals", &arn).await;
    assert_eq!(
        read, created,
        "case \"after the refusals\": expected the held profile to be unchanged, got {read}"
    );
}
