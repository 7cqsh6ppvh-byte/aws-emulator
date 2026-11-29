// SPDX-License-Identifier: CC0-1.0

//! The REFERENCES a function's `VpcConfig` names, resolved against the account's own Amazon
//! EC2 inventory before anything is attached.
//!
//! RULE: Lambda has to READ a subnet and a security group from EC2 — the service that owns
//! them — before it can create an elastic network interface in them, so a call that WRITES a
//! `VpcConfig` (`CreateFunction`, and `UpdateFunctionConfiguration` when it installs one)
//! resolves every id the configuration names through EC2 first and, when EC2 refuses that
//! read, answers the modelled `InvalidParameterValueException` (HTTP 400) stating EC2's own
//! fault whole:
//!
//! ```text
//! Error occurred while DescribeSubnets. EC2 Error Code: InvalidSubnetID.NotFound. \
//! EC2 Error Message: The subnet ID 'subnet-0123456789abcdef0' does not exist
//! ```
//!
//! Fixed text apart from the read Lambda made, the code EC2 answered and EC2's own sentence,
//! which names the value from the request. Nothing is persisted by such a call: the refused
//! configuration is not the function's, and a read-back reports the configuration it had.
//!
//! The rows span the classes a reference can fail in: a value EC2 cannot READ as a security
//! group id at all (each form that falls outside the id form it mints, including a long-form
//! id it never issued), a subnet the account does not have (in both id forms), and a group id
//! EC2 ISSUED and has since released. The controls keep the served case apart: a network EC2
//! minted is attached, reports the VPC its subnets belong to and reads back, and the empty
//! lists that remove the configuration are served.
//!
//! Every VPC, subnet and group below was minted by EC2 ITSELF through its own
//! `CreateVpc`/`CreateSubnet`/`CreateSecurityGroup`, on the one engine both services run on —
//! the harness `tests/all/vpc_attachment_interfaces.rs` stands up — so no id here is one this
//! suite made up.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::function_lifecycle::{
    create_function, json_call, make_update_due, package_bytes, zip_file, Answer, ROLE,
};
use crate::vpc_attachment_interfaces::{emulator, network, Emulator, Network};

/// The body of an answer as text, for an assertion that has to show what came back.
fn text(answer: &Answer) -> String {
    String::from_utf8_lossy(&answer.body).to_string()
}

/// The `message` member of a refusal, as this service spells it.
fn message(answer: &Answer) -> String {
    answer
        .string("message")
        .or_else(|| answer.string("Message"))
        .unwrap_or_default()
}

/// Where `CreateFunction` is bound, and the configuration operations under it.
const FUNCTIONS_URI: &str = "/2015-03-31/functions";

/// The modelled 400 a configuration whose references cannot be resolved earns.
const INVALID_PARAMETER: &str = "InvalidParameterValueException";

/// The EC2 read that resolves a configuration's subnets, as the relayed clause names it.
const DESCRIBE_SUBNETS: &str = "DescribeSubnets";

/// The EC2 read that resolves its security groups, as the relayed clause names it.
const DESCRIBE_SECURITY_GROUPS: &str = "DescribeSecurityGroups";

/// EC2's error code for a value that is no security group id at all (EC2 API error codes,
/// `InvalidGroupId.Malformed`).
const GROUP_ID_MALFORMED: &str = "InvalidGroupId.Malformed";

/// EC2's error code for a group id of the right form that names no group of the account.
const GROUP_NOT_FOUND: &str = "InvalidGroup.NotFound";

/// EC2's error code for a subnet id that names no subnet of the account.
const SUBNET_NOT_FOUND: &str = "InvalidSubnetID.NotFound";

/// The values a row names a security group by that EC2 mints no id in the form of, with the
/// model's own `SecurityGroupId` pattern (`^sg-[0-9a-zA-Z]*$`,
/// `smithy_query(query="shape",shape="SecurityGroupId")`) satisfied, so each reaches the
/// handler rather than the request boundary.
///
/// The form is EC2's: `sg-` followed by the 8 or 17 hexadecimal digits of its short and long
/// id forms, and a long-form id is the obfuscated identifier EC2 minted, so one it never
/// issued is no group id either. The rows differ in HOW each value falls outside that form.
const UNREADABLE_GROUPS: &[(&str, &str)] = &[
    ("a prefix with a non-hexadecimal suffix", "sg-bogus"),
    ("a prefix with no suffix", "sg-"),
    ("a suffix one digit short of the short form", "sg-1234567"),
    ("a suffix between the two forms", "sg-0123456789abcdef"),
    ("a suffix one digit past the long form", "sg-0123456789abcdef01"),
    (
        "a long-form id EC2 never issued",
        "sg-0123456789abcdef0",
    ),
];

/// A group id EC2 does not read as one of the identifiers it MINTED — it prints those in
/// lower case — so it is looked up in the account's groups and reported absent rather than
/// unreadable, which is the other half of EC2's answer about a group id.
const ABSENT_GROUP: (&str, &str) = (
    "a long-form id in upper case, which is none EC2 minted",
    "sg-0123456789ABCDEF0",
);

/// The subnet ids a row names that the account has no subnet under, one per id form EC2 has
/// minted: the long form it mints today and the retired short form.
const UNKNOWN_SUBNETS: &[(&str, &str)] = &[
    ("a long-form id of no subnet", "subnet-0123456789abcdef0"),
    ("a short-form id of no subnet", "subnet-10000000"),
];

/// What the relayed refusal reads: fixed text around the read, the code and EC2's sentence.
fn relayed(call: &str, code: &str, sentence: &str) -> String {
    format!("Error occurred while {call}. EC2 Error Code: {code}. EC2 Error Message: {sentence}")
}

/// EC2's sentence for a value it cannot read as a resource id: the fixed `Invalid id: ` and
/// the value the request sent, in double quotes.
fn malformed_sentence(value: &str) -> String {
    format!("Invalid id: \"{value}\"")
}

/// EC2's sentence for a subnet id that names no subnet of the account.
fn absent_subnet_sentence(subnet_id: &str) -> String {
    format!("The subnet ID '{subnet_id}' does not exist")
}

/// EC2's sentence for a group id that names no group of the account.
fn absent_group_sentence(group_id: &str) -> String {
    format!("The security group '{group_id}' does not exist")
}

/// `CreateFunction` for a function of `name` carrying `vpc_config`.
async fn create_with(
    router: &MultiServiceRouter,
    name: &str,
    vpc_config: &Value,
) -> Answer {
    create_function(
        router,
        &json!({
            "FunctionName": name,
            "Role": ROLE,
            "Runtime": "python3.12",
            "Handler": "index.handler",
            "Code": { "ZipFile": zip_file(&package_bytes(64)) },
            "VpcConfig": vpc_config.clone(),
        }),
    )
    .await
}

/// `UpdateFunctionConfiguration` installing `vpc_config` on the function `name`.
async fn update_with(
    router: &MultiServiceRouter,
    name: &str,
    vpc_config: &Value,
) -> Answer {
    json_call(
        router,
        "PUT",
        &format!("{FUNCTIONS_URI}/{name}/configuration"),
        &json!({ "VpcConfig": vpc_config.clone() }),
    )
    .await
}

/// The `VpcConfig` a read of the function `name` reports, or `Value::Null` for none.
async fn read_vpc_config(router: &MultiServiceRouter, name: &str) -> Value {
    let read = json_call(
        router,
        "GET",
        &format!("{FUNCTIONS_URI}/{name}/configuration"),
        &Value::Null,
    )
    .await;
    assert_eq!(
        read.status,
        200,
        "expected 200 from GetFunctionConfiguration for {name}, got {} {}",
        read.status,
        text(&read)
    );
    read.json()
        .get("VpcConfig")
        .cloned()
        .unwrap_or(Value::Null)
}

/// Create the function every update row runs against, attached to nothing, and settle it.
async fn given_unattached_function(emulator: &Emulator, name: &str) {
    let answer = create_function(
        &emulator.router,
        &json!({
            "FunctionName": name,
            "Role": ROLE,
            "Runtime": "python3.12",
            "Handler": "index.handler",
            "Code": { "ZipFile": zip_file(&package_bytes(64)) },
        }),
    )
    .await;
    assert_eq!(
        answer.status,
        201,
        "the function the rows update must be created, got {} {}",
        answer.status,
        text(&answer)
    );
    make_update_due(&emulator.engine);
}

/// One row of the refusal table: the case, the configuration the call writes, and the whole
/// sentence it must be refused with.
type Row = (String, Value, String);

/// The table: every class of unresolvable reference, as the configuration that names it and
/// the sentence it earns.
fn rows(network: &Network, released_group: &str) -> Vec<Row> {
    let mut rows: Vec<Row> = Vec::new();
    for (case, value) in UNREADABLE_GROUPS {
        rows.push((
            format!("a security group named by {case}"),
            json!({
                "SubnetIds": [network.subnet_ids[0].clone()],
                "SecurityGroupIds": [value],
            }),
            relayed(
                DESCRIBE_SECURITY_GROUPS,
                GROUP_ID_MALFORMED,
                &malformed_sentence(value),
            ),
        ));
    }
    for (case, value) in UNKNOWN_SUBNETS {
        rows.push((
            format!("a subnet named by {case}"),
            json!({
                "SubnetIds": [value],
                "SecurityGroupIds": [network.group_id.clone()],
            }),
            relayed(
                DESCRIBE_SUBNETS,
                SUBNET_NOT_FOUND,
                &absent_subnet_sentence(value),
            ),
        ));
    }
    // One good subnet beside an unknown one is refused for the unknown one, so a row also
    // covers a configuration whose other reference resolves.
    rows.push((
        "one subnet of the account beside one it does not have".to_string(),
        json!({
            "SubnetIds": [
                network.subnet_ids[0].clone(),
                UNKNOWN_SUBNETS[0].1.to_string(),
            ],
            "SecurityGroupIds": [network.group_id.clone()],
        }),
        relayed(
            DESCRIBE_SUBNETS,
            SUBNET_NOT_FOUND,
            &absent_subnet_sentence(UNKNOWN_SUBNETS[0].1),
        ),
    ));
    // A group id EC2 ISSUED and has since released: the account holds no group under it, and
    // EC2 reports it absent rather than unreadable, because the id decodes.
    for (case, value) in [
        (
            "a group id EC2 issued and has since released".to_string(),
            released_group.to_string(),
        ),
        (ABSENT_GROUP.0.to_string(), ABSENT_GROUP.1.to_string()),
    ] {
        rows.push((
            format!("a security group named by {case}"),
            json!({
                "SubnetIds": [network.subnet_ids[0].clone()],
                "SecurityGroupIds": [value.clone()],
            }),
            relayed(
                DESCRIBE_SECURITY_GROUPS,
                GROUP_NOT_FOUND,
                &absent_group_sentence(&value),
            ),
        ));
    }
    // Both halves unresolvable: EC2 refuses a value it cannot READ before it looks any id up,
    // so the group's fault is the one that reaches the caller.
    rows.push((
        "a group EC2 cannot read beside a subnet the account does not have".to_string(),
        json!({
            "SubnetIds": [UNKNOWN_SUBNETS[0].1.to_string()],
            "SecurityGroupIds": [UNREADABLE_GROUPS[0].1.to_string()],
        }),
        relayed(
            DESCRIBE_SECURITY_GROUPS,
            GROUP_ID_MALFORMED,
            &malformed_sentence(UNREADABLE_GROUPS[0].1),
        ),
    ));
    rows
}

/// One group of `vpc` that EC2 minted and then released, so its id is one of this account's
/// own naming no group now.
async fn released_group(ec2: &aws_sdk_ec2::Client, vpc_id: &str) -> String {
    let created = ec2
        .create_security_group()
        .vpc_id(vpc_id)
        .group_name("released-before-the-rows-run")
        .description("minted and released")
        .send()
        .await
        .expect("EC2 must create the group a row names");
    let group_id = created
        .group_id()
        .expect("CreateSecurityGroup must report the group it minted")
        .to_string();
    ec2.delete_security_group()
        .group_id(&group_id)
        .send()
        .await
        .expect("EC2 must release that group");
    group_id
}

#[tokio::test]
async fn a_configuration_naming_a_reference_ec2_cannot_resolve_is_refused_with_ec2s_fault() {
    let emulator = emulator();
    let held = network(&emulator.ec2, "the network the rows resolve against", 91, 2).await;
    let released = released_group(&emulator.ec2, &held.vpc_id).await;
    given_unattached_function(&emulator, "reference-probe").await;

    for (index, (case, vpc_config, expected)) in rows(&held, &released).into_iter().enumerate() {
        // The call that CREATES the configuration...
        let name = format!("reference-create-{index}");
        let created = create_with(&emulator.router, &name, &vpc_config).await;
        assert_eq!(
            (created.status, created.error_code(), message(&created)),
            (400, INVALID_PARAMETER.to_string(), expected.clone()),
            "case {case:?}: expected 400 {INVALID_PARAMETER} {expected:?} from CreateFunction, \
             got {} {}",
            created.status,
            text(&created)
        );
        // ...stored no function at all.
        let read = json_call(
            &emulator.router,
            "GET",
            &format!("{FUNCTIONS_URI}/{name}/configuration"),
            &Value::Null,
        )
        .await;
        assert_eq!(
            read.status,
            404,
            "case {case:?}: a refused create must store no function, got {} {}",
            read.status,
            text(&read)
        );

        // ...and the call that INSTALLS one on a function that exists.
        make_update_due(&emulator.engine);
        let updated = update_with(&emulator.router, "reference-probe", &vpc_config).await;
        assert_eq!(
            (updated.status, updated.error_code(), message(&updated)),
            (400, INVALID_PARAMETER.to_string(), expected.clone()),
            "case {case:?}: expected 400 {INVALID_PARAMETER} {expected:?} from \
             UpdateFunctionConfiguration, got {} {}",
            updated.status,
            text(&updated)
        );
        // The refusal is instead of the configuration, not beside it.
        let stored = read_vpc_config(&emulator.router, "reference-probe").await;
        assert_eq!(
            stored,
            Value::Null,
            "case {case:?}: a refused update must leave no VpcConfig behind, got {stored}"
        );
    }
}

#[tokio::test]
async fn a_configuration_whose_references_resolve_is_attached_and_reads_back() {
    let emulator = emulator();
    let held = network(&emulator.ec2, "the network the controls attach to", 92, 2).await;
    given_unattached_function(&emulator, "resolved-probe").await;

    // (case, the configuration, the VpcId the read must report)
    let controls: Vec<(&str, Value, Option<String>)> = vec![
        (
            "every reference of the account's own network",
            json!({
                "SubnetIds": held.subnet_ids.clone(),
                "SecurityGroupIds": [held.group_id.clone()],
            }),
            Some(held.vpc_id.clone()),
        ),
        (
            "one subnet of it and no group at all",
            json!({ "SubnetIds": [held.subnet_ids[1].clone()] }),
            Some(held.vpc_id.clone()),
        ),
        (
            "the empty lists that remove the configuration",
            json!({ "SubnetIds": [], "SecurityGroupIds": [] }),
            None,
        ),
    ];

    for (index, (case, vpc_config, expected_vpc)) in controls.into_iter().enumerate() {
        make_update_due(&emulator.engine);
        let updated = update_with(&emulator.router, "resolved-probe", &vpc_config).await;
        assert_eq!(
            updated.status,
            200,
            "case {case:?}: expected 200 from UpdateFunctionConfiguration, got {} {}",
            updated.status,
            text(&updated)
        );
        // The round trip: what the update answered is what a later read reports, with the VPC
        // resolved against EC2's record of the subnets rather than taken from the request.
        make_update_due(&emulator.engine);
        let stored = read_vpc_config(&emulator.router, "resolved-probe").await;
        let reported = stored
            .get("VpcId")
            .and_then(Value::as_str)
            .map(str::to_string);
        assert_eq!(
            reported, expected_vpc,
            "case {case:?}: expected VpcId {expected_vpc:?}, got {stored}"
        );
        for member in ["SubnetIds", "SecurityGroupIds"] {
            let asked = vpc_config.get(member).cloned().unwrap_or(json!([]));
            let held_member = stored.get(member).cloned().unwrap_or(json!([]));
            assert_eq!(
                held_member, asked,
                "case {case:?}: expected {member} to read back as {asked}, got {stored}"
            );
        }

        // And the same configuration on a create of its own, which resolves the references the
        // same way.
        let name = format!("resolved-create-{index}");
        let created = create_with(&emulator.router, &name, &vpc_config).await;
        assert_eq!(
            created.status,
            201,
            "case {case:?}: expected 201 from CreateFunction, got {} {}",
            created.status,
            text(&created)
        );
    }
}
