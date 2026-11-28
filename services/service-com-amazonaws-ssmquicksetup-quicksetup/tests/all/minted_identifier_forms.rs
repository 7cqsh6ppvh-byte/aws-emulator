// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the identifiers this service MINTS: a configuration
//! definition's `Id` and a deployed configuration's `Id`.
//!
//! Every case drives the real wire path — the production `MultiServiceRouter`, restJson1
//! serialization, the modelled-constraint walk and the handlers — so what is asserted is
//! what a signed AWS SDK request observes.
//!
//! The two rules under test:
//!
//! * a configuration definition's `Id` is an OPAQUE service token — a fixed-length
//!   lowercase-alphanumeric value, inside the `^[a-z0-9-]{1,20}$` pattern the model
//!   states where that id is accepted back as input
//!   (`smithy_query(query="operation", operation="ListConfigurations")`) — so it names
//!   one definition and carries nothing of the store it was minted from: not how many
//!   definitions came before it, and not which of two managers was created first;
//! * a deployed configuration's `Id` is the deployment's own ADDRESS: the uuid of the
//!   manager that owns it, the id of the definition it deploys, and the base64 of
//!   `<account>:<region>` of the target it was deployed into, in that order and
//!   separated by `:`. `ConfigurationSummary$Id` is "a service generated identifier for
//!   the configuration" (`smithy_query(query="shape", shape="ConfigurationSummary")`)
//!   with no `@pattern` anywhere, so a client reads the manager, the definition and the
//!   account and Region of a deployment back off the row that reports it, and the same
//!   deployment is always named by the same id.
//!
//! The rows span what the rules generalise over: how many definitions a manager carries,
//! how far each one fans out (one target, several Regions, several accounts, both), which
//! configuration type is deployed, and which of two managers created in turn owns the
//! deployment — plus the round trip of both minted ids back into the operations that take
//! them.

use std::collections::BTreeSet;

use serde_json::{json, Value};
use service_com_amazonaws_ssmquicksetup_quicksetup::state::{
    is_configuration_id, is_definition_id, is_uuid, DEFINITION_ID_LENGTH,
    MANAGER_ARN_RESOURCE_PREFIX,
};
use smithy_server_runtime::MultiServiceRouter;

// The harness the suites beside this one already carry: one emulator mounted the way the
// router mounts it with the administration role a LOCAL deployment names already in the
// account, and one call signed for `ssm-quicksetup` in that suite's Region.
use super::local_deployment_roles::emulator;
use super::reserved_tag_keys::call;

/// The Region every request below signs for, which is the Region
/// [`super::reserved_tag_keys::call`] signs for.
const REGION: &str = "us-west-2";

/// Percent-encode a value for use as ONE `@httpLabel` path segment, which is what an AWS
/// SDK does: every byte outside RFC 3986's unreserved set travels as `%XX`, the `:` of a
/// composite configuration id included.
fn label(value: &str) -> String {
    let mut encoded = String::new();
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                encoded.push(char::from(byte));
            }
            other => encoded.push_str(&format!("%{other:02X}")),
        }
    }
    encoded
}

/// One configuration definition of a create: a type the service publishes, with the
/// parameters that type requires completed and the deployment target this row names.
fn definition(type_: &str, parameters: Value) -> Value {
    json!({
        "Type": type_,
        "Parameters": super::type_parameter_fixtures::with_required_parameters(type_, parameters),
        "LocalDeploymentAdministrationRoleArn":
            super::local_deployment_roles::administration_role_arn(),
    })
}

/// Create a manager that must succeed, answering its ARN.
///
/// `name` is what the create names the manager, which the modelled `Name` pattern
/// `[ A-Za-z0-9._-]{0,120}` bounds; the row's own case label is prose, so it is not it.
async fn create_ok(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    definitions: Vec<Value>,
) -> String {
    let (status, answer) = call(
        router,
        "POST",
        "/configurationManager",
        Some(&json!({ "Name": name, "ConfigurationDefinitions": definitions })),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case}: CreateConfigurationManager must succeed, got {status} / {answer:?}"
    );
    answer
        .get("ManagerArn")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case}: expected a ManagerArn, got {answer:?}"))
        .to_string()
}

/// The definition ids `GetConfigurationManager` reports for one manager, in the order the
/// create submitted the definitions.
async fn definition_ids(router: &MultiServiceRouter, case: &str, manager_arn: &str) -> Vec<String> {
    let (status, answer) = call(
        router,
        "GET",
        &format!("/configurationManager/{}", label(manager_arn)),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case}: GetConfigurationManager must succeed, got {status} / {answer:?}"
    );
    answer
        .get("ConfigurationDefinitions")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("case {case}: expected ConfigurationDefinitions, got {answer:?}"))
        .iter()
        .map(|definition| {
            definition
                .get("Id")
                .and_then(Value::as_str)
                .unwrap_or_else(|| {
                    panic!("case {case}: a stored definition carries its Id, got {definition:?}")
                })
                .to_string()
        })
        .collect()
}

/// The `ConfigurationSummary` rows `ListConfigurations` reports for one manager.
async fn listed_configurations(
    router: &MultiServiceRouter,
    case: &str,
    manager_arn: &str,
) -> Vec<Value> {
    let (status, answer) = call(
        router,
        "POST",
        "/listConfigurations",
        Some(&json!({ "ManagerArn": manager_arn })),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case}: ListConfigurations must succeed, got {status} / {answer:?}"
    );
    answer
        .get("ConfigurationsList")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("case {case}: expected a ConfigurationsList, got {answer:?}"))
        .clone()
}

/// The text member `member` of one reported record.
fn text(case: &str, record: &Value, member: &str) -> String {
    record
        .get(member)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case}: expected {member}, got {record:?}"))
        .to_string()
}

/// The uuid a configuration-manager ARN carries after its resource prefix.
fn manager_uuid(case: &str, manager_arn: &str) -> String {
    manager_arn
        .rsplit_once(MANAGER_ARN_RESOURCE_PREFIX)
        .map(|(_, uuid)| uuid.to_string())
        .unwrap_or_else(|| panic!("case {case}: {manager_arn:?} carries no manager uuid"))
}

/// What the last segment of a configuration id decodes to.
///
/// The segment is unpadded base64, so the padding a decoder wants is put back before
/// `aws_smithy_types::base64` — the decoder this emulator reads every other base64 value
/// with — is asked to invert it.
fn decoded_target(case: &str, segment: &str) -> String {
    let mut padded = segment.to_string();
    while !padded.len().is_multiple_of(4) {
        padded.push('=');
    }
    let bytes = aws_smithy_types::base64::decode(&padded)
        .unwrap_or_else(|e| panic!("case {case}: {segment:?} is not base64: {e}"));
    String::from_utf8(bytes)
        .unwrap_or_else(|e| panic!("case {case}: {segment:?} does not decode to text: {e}"))
}

/// Assert one reported configuration's `Id` is the address of the deployment it reports:
/// the owning manager's uuid, the definition it deploys, and the account and Region it
/// was deployed into — every segment read off the row itself rather than written out.
fn assert_composite_id(case: &str, manager_arn: &str, row: &Value) -> String {
    let id = text(case, row, "Id");
    let segments: Vec<&str> = id.split(':').collect();
    assert_eq!(
        segments.len(),
        3,
        "case {case}: a configuration id carries the manager uuid, the definition id and \
         the encoded target, got {id:?}"
    );
    assert_eq!(
        segments[0],
        manager_uuid(case, manager_arn),
        "case {case}: the first segment must be the owning manager's uuid, got {id:?}"
    );
    assert!(
        is_uuid(segments[0]),
        "case {case}: the first segment must be a uuid, got {id:?}"
    );
    assert_eq!(
        segments[1],
        text(case, row, "ConfigurationDefinitionId"),
        "case {case}: the second segment must be the definition this configuration \
         deploys, got {id:?}"
    );
    let target = format!(
        "{}:{}",
        text(case, row, "Account"),
        text(case, row, "Region")
    );
    assert_eq!(
        decoded_target(case, segments[2]),
        target,
        "case {case}: the third segment must decode to the account and Region this \
         configuration was deployed into, got {id:?}"
    );
    assert!(
        is_configuration_id(&id),
        "case {case}: the id the service handed out must be in the form it accepts back, \
         got {id:?}"
    );
    id
}

/// One row: the definitions one manager is created with, the name that manager takes, and
/// how many configurations it therefore deploys.
struct Row {
    case: &'static str,
    name: &'static str,
    definitions: Vec<Value>,
    deployments: usize,
}

/// The table: managers whose definitions fan out differently, created in turn against one
/// store so a later manager's ids are judged beside an earlier one's.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "one definition deployed into one Region",
            name: "one-target",
            definitions: vec![definition(
                "AWSQuickSetupType-SSMHostMgmt",
                json!({ "TargetRegions": REGION, "TargetOrganizationalUnits": "ou-1" }),
            )],
            deployments: 1,
        },
        Row {
            case: "one definition fanning out over three Regions",
            name: "three-regions",
            definitions: vec![definition(
                "AWSQuickSetupType-PatchPolicy",
                json!({
                    "TargetRegions": "us-east-1,us-west-2,eu-west-1",
                    "TargetOrganizationalUnits": "ou-1",
                }),
            )],
            deployments: 3,
        },
        Row {
            case: "one definition fanning out over two accounts and two Regions",
            name: "four-targets",
            definitions: vec![definition(
                "AWSQuickSetupType-SSMOpsCenter",
                json!({
                    "TargetAccounts": "000000000000,111111111111",
                    "TargetRegions": "us-east-2,eu-central-1",
                }),
            )],
            deployments: 4,
        },
        Row {
            case: "three definitions of three types, each targeted differently",
            name: "three-definitions",
            definitions: vec![
                definition(
                    "AWSQuickSetupType-DHMC",
                    json!({ "TargetRegions": "us-east-1", "TargetOrganizationalUnits": "ou-1" }),
                ),
                definition(
                    "AWSQuickSetupType-Scheduler",
                    json!({
                        "TargetRegions": "us-west-2,ap-south-1",
                        "TargetOrganizationalUnits": "ou-1",
                    }),
                ),
                definition(
                    "AWSQuickSetupType-ResourceExplorer",
                    json!({ "TargetAccounts": "000000000000", "TargetRegions": "us-west-2" }),
                ),
            ],
            deployments: 4,
        },
    ]
}

/// Every id this service mints is in the form it mints: a definition's id is an opaque
/// token of one fixed length, and a configuration's id is the three-segment address of
/// the deployment it names.
#[tokio::test]
async fn every_minted_identifier_is_in_the_form_the_service_mints() {
    let router = emulator();
    // Every definition id the whole store handed out, in the order the creates asked for
    // them, so the tokens are judged across managers and not only inside one.
    let mut minted_in_order: Vec<String> = Vec::new();

    for row in rows() {
        let case = row.case;
        let manager_arn = create_ok(&router, case, row.name, row.definitions).await;
        let ids = definition_ids(&router, case, &manager_arn).await;

        for id in &ids {
            assert_eq!(
                id.chars().count(),
                DEFINITION_ID_LENGTH,
                "case {case}: a definition id is a token of one fixed length, got {id:?}"
            );
            assert!(
                is_definition_id(id),
                "case {case}: a definition id must be in the form the service mints, got \
                 {id:?}"
            );
            // The form the modelled pattern states where this id is taken back as input.
            assert!(
                (1..=20).contains(&id.len())
                    && id
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'),
                "case {case}: a definition id must match ^[a-z0-9-]{{1,20}}$, got {id:?}"
            );
            minted_in_order.push(id.clone());
        }

        let listed = listed_configurations(&router, case, &manager_arn).await;
        assert_eq!(
            listed.len(),
            row.deployments,
            "case {case}: one configuration per targeted account and Region, got {listed:?}"
        );
        for configuration in &listed {
            let id = assert_composite_id(case, &manager_arn, configuration);
            assert!(
                ids.contains(&text(case, configuration, "ConfigurationDefinitionId")),
                "case {case}: a configuration names one of its manager's definitions, got \
                 {configuration:?}"
            );
            // The composite id is the address a later request addresses the deployment
            // by: what the service handed out, it takes back.
            let (status, got) =
                call(&router, "GET", &format!("/getConfiguration/{}", label(&id)), None).await;
            assert_eq!(
                status, 200,
                "case {case}: GetConfiguration({id}) must succeed, got {status} / {got:?}"
            );
            assert_eq!(
                text(case, &got, "Id"),
                id,
                "case {case}: the read must report the id it was asked for, got {got:?}"
            );
        }
    }

    let distinct: BTreeSet<&String> = minted_in_order.iter().collect();
    assert_eq!(
        distinct.len(),
        minted_in_order.len(),
        "two definitions must never share one id, got {minted_in_order:?}"
    );

    // An ordinal is read off the store it was minted from, so the FIRST definition of a
    // fresh store would be named by the same id in every store there has ever been. An
    // opaque token is not: a second store, created the same way, names its first
    // definition something else. (Two draws from the token space this width admits
    // colliding is not something a run can observe.)
    let second_store = emulator();
    let manager_arn = create_ok(
        &second_store,
        "a second store",
        "second-store",
        vec![definition(
            "AWSQuickSetupType-SSMHostMgmt",
            json!({ "TargetRegions": REGION, "TargetOrganizationalUnits": "ou-1" }),
        )],
    )
    .await;
    let first_of_the_second = definition_ids(&second_store, "a second store", &manager_arn).await;
    assert_ne!(
        first_of_the_second.first(),
        minted_in_order.first(),
        "a definition id must carry nothing of the store it was minted from, got the same \
         first id {first_of_the_second:?} in two stores"
    );
}

/// The id of a deployment is STABLE: deploying one definition into one target again — the
/// re-deployment an update of that definition submits — reports the same configuration id,
/// while a target the definition gains is a new configuration with its own address.
#[tokio::test]
async fn a_deployments_address_is_stable_across_re_deployment() {
    let case = "stable";
    let router = emulator();
    let manager_arn = create_ok(
        &router,
        case,
        "stable-address",
        vec![definition(
            "AWSQuickSetupType-CFGRecording",
            json!({ "TargetRegions": "us-east-1", "TargetOrganizationalUnits": "ou-1" }),
        )],
    )
    .await;
    let definition_id = definition_ids(&router, case, &manager_arn).await[0].clone();
    let before: Vec<String> = listed_configurations(&router, case, &manager_arn)
        .await
        .iter()
        .map(|row| assert_composite_id(case, &manager_arn, row))
        .collect();
    assert_eq!(
        before.len(),
        1,
        "case {case}: one target, one configuration, got {before:?}"
    );

    // An update that changes what the definition deploys: the same Region, plus one more.
    let (status, answer) = call(
        &router,
        "PUT",
        &format!(
            "/configurationDefinition/{}/{}",
            label(&manager_arn),
            label(&definition_id)
        ),
        Some(&json!({ "Parameters": {
            "TargetRegions": "us-east-1,eu-west-1",
            "TargetOrganizationalUnits": "ou-1",
            "TargetType": "*",
        } })),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case}: UpdateConfigurationDefinition must succeed, got {status} / {answer:?}"
    );

    let after: Vec<String> = listed_configurations(&router, case, &manager_arn)
        .await
        .iter()
        .map(|row| assert_composite_id(case, &manager_arn, row))
        .collect();
    assert_eq!(
        after.len(),
        2,
        "case {case}: the definition now deploys into two Regions, got {after:?}"
    );
    assert!(
        after.contains(&before[0]),
        "case {case}: the deployment that was kept must keep its address, expected \
         {before:?} among {after:?}"
    );
    let gained: Vec<&String> = after.iter().filter(|id| **id != before[0]).collect();
    assert_eq!(
        gained.len(),
        1,
        "case {case}: exactly one target was gained, got {after:?}"
    );
    // The definition is the same one, so only the encoded target differs between the two
    // addresses.
    let segments = |id: &str| -> Vec<String> { id.split(':').map(str::to_string).collect() };
    let kept = segments(&before[0]);
    let fresh = segments(gained[0]);
    assert_eq!(
        (&kept[0], &kept[1]),
        (&fresh[0], &fresh[1]),
        "case {case}: both deployments of one definition of one manager must share the \
         first two segments, got {kept:?} and {fresh:?}"
    );
    assert_ne!(
        kept[2], fresh[2],
        "case {case}: the two deployments must differ in the target they encode, got \
         {kept:?} and {fresh:?}"
    );
}
