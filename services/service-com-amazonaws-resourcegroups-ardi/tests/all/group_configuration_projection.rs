// SPDX-License-Identifier: CC0-1.0

//! The service-configuration projection every operation that reports one answers
//! with, end to end.
//!
//! Every request goes through the same `MultiServiceRouter::dispatch` the served
//! emulator uses (the harness is the lifecycle suite's `Emulator`), so these exercise
//! the whole restJson1 path: routing, boundary validation, the handler, and
//! serialization.
//!
//! The rules under test, each asserted over a TABLE of configuration documents whose
//! rows differ along the number of items, which item declares parameters, and how many
//! parameters and values each one carries:
//!
//! * a reported configuration document carries every item it holds with the parameters
//!   attached to that item, and the parameters in force for the group beside them, and
//!   carries only the members the model declares for it;
//! * an operation answers exactly the members its modelled output declares: a read of
//!   one group's configuration answers the document and the identifiers that address
//!   the group, and an accepted put answers the empty document;
//! * applying a configuration writes it, so the projection a later read reports is the
//!   one the put accepted rather than an empty document;
//! * the parameters a caller supplies belong to the STORED configuration: a read
//!   reports those of the document the last accepted write put in effect, and a write
//!   to another part of the group leaves them alone.

use serde_json::{json, Value};

use service_com_amazonaws_resourcegroups_ardi::state::{
    ALLOWED_RESOURCE_TYPES_PARAMETER, CONFIGURATION_IN_EFFECT, CONFIGURATION_UPDATING,
    DELETION_PROTECTION_PARAMETER, DELETION_PROTECTION_UNLESS_EMPTY,
};

use super::put_group_configuration::make_update_due;
use super::resource_group_lifecycle::Emulator;

/// One row: a `Configuration` document, exactly as a request carries it.
struct ConfigurationCase {
    label: &'static str,
    configuration: Value,
}

/// The members the modelled `GroupConfiguration` structure declares
/// (`smithy_query(query="shape",shape="GroupConfiguration",model_path="services/service-com-amazonaws-resourcegroups-ardi/smithy-model/com-amazonaws-resourcegroups-ardi.json")`).
///
/// `GroupParameters` is the member the shipped model slice omits and this service's own
/// `smithy-model/` copy declares, because every recorded response that carries a group
/// configuration reports the parameters in force beside the items that declare them.
const CONFIGURATION_MEMBERS: [&str; 5] = [
    "Configuration",
    "ProposedConfiguration",
    "Status",
    "FailureReason",
    "GroupParameters",
];

/// The members the modelled `GetGroupConfigurationOutput` declares
/// (`smithy_query(query="shape",shape="GetGroupConfigurationOutput",model_path="services/service-com-amazonaws-resourcegroups-ardi/smithy-model/com-amazonaws-resourcegroups-ardi.json")`),
/// `GroupIdentifier` being the second one this service's own model copy declares.
const GET_OUTPUT_MEMBERS: [&str; 2] = ["GroupConfiguration", "GroupIdentifier"];

/// Every configuration document the rules are asserted over.
///
/// The configuration item types and the parameter names are AWS service-configuration
/// vocabulary from the "Service configurations for resource groups" reference, which is
/// what `GroupConfigurationItem$Type` and `GroupConfigurationParameter$Name` are
/// documented against; two of the names are the ones this service already decides rules
/// by (`ALLOWED_RESOURCE_TYPES_PARAMETER`, `DELETION_PROTECTION_PARAMETER`), and
/// `allowed-host-families` is a third from the same reference. A document holds at most
/// two items (`smithy_query(query="shape",shape="GroupConfigurationList")`).
fn configuration_cases() -> Vec<ConfigurationCase> {
    let allowed = ALLOWED_RESOURCE_TYPES_PARAMETER;
    let protection = DELETION_PROTECTION_PARAMETER;
    let unless_empty = DELETION_PROTECTION_UNLESS_EMPTY;
    vec![
        ConfigurationCase {
            label: "one item, no parameters at all",
            configuration: json!([{ "Type": "AWS::EC2::CapacityReservationPool" }]),
        },
        ConfigurationCase {
            label: "one item, one parameter with one value",
            configuration: json!([{
                "Type": "AWS::ResourceGroups::Generic",
                "Parameters": [{ "Name": protection, "Values": [unless_empty] }]
            }]),
        },
        ConfigurationCase {
            label: "two items, the parameters on the second",
            configuration: json!([
                { "Type": "AWS::EC2::CapacityReservationPool" },
                {
                    "Type": "AWS::ResourceGroups::Generic",
                    "Parameters": [
                        { "Name": allowed, "Values": ["AWS::EC2::CapacityReservation"] }
                    ]
                }
            ]),
        },
        ConfigurationCase {
            label: "two items, the parameters on the first, two values",
            configuration: json!([
                {
                    "Type": "AWS::ResourceGroups::Generic",
                    "Parameters": [{
                        "Name": allowed,
                        "Values": ["AWS::EC2::CapacityReservation", "AWS::EC2::Instance"]
                    }]
                },
                { "Type": "AWS::EC2::CapacityReservationPool" }
            ]),
        },
        ConfigurationCase {
            label: "one item carrying two parameters",
            configuration: json!([{
                "Type": "AWS::ResourceGroups::Generic",
                "Parameters": [
                    { "Name": allowed, "Values": ["AWS::EC2::CapacityReservation"] },
                    { "Name": protection, "Values": [unless_empty] }
                ]
            }]),
        },
        ConfigurationCase {
            label: "both items carrying parameters",
            configuration: json!([
                {
                    "Type": "AWS::EC2::HostManagement",
                    "Parameters": [{ "Name": "allowed-host-families", "Values": ["c5", "m5"] }]
                },
                {
                    "Type": "AWS::ResourceGroups::Generic",
                    "Parameters": [{ "Name": protection, "Values": [unless_empty] }]
                }
            ]),
        },
        ConfigurationCase {
            label: "a parameter that names no value",
            configuration: json!([{
                "Type": "AWS::ResourceGroups::Generic",
                "Parameters": [{ "Name": allowed }]
            }]),
        },
        ConfigurationCase {
            label: "a parameter whose value list is empty",
            configuration: json!([{
                "Type": "AWS::ResourceGroups::Generic",
                "Parameters": [{ "Name": allowed, "Values": [] }]
            }]),
        },
    ]
}

/// Assert that the JSON object `document` carries only members in `modelled`, which is
/// the member list the model declares for the shape it is an instance of.
fn assert_only_modelled_members(case: &str, source: &str, modelled: &[&str], document: &Value) {
    let members = document.as_object().unwrap_or_else(|| {
        panic!("case {case:?}: expected {source} to answer a structure, got {document}")
    });
    let unmodelled: Vec<&str> = members
        .keys()
        .map(String::as_str)
        .filter(|member| !modelled.contains(member))
        .collect();
    assert!(
        unmodelled.is_empty(),
        "case {case:?}: {source} reported members the model does not declare \
         ({unmodelled:?}), got {document}",
    );
}

/// The parameters a configuration document sets, as the reported `GroupParameters`
/// member carries them: the parameters of every item together, in configuration order,
/// and absent altogether for a document that sets none.
fn parameters_in_force(configuration: &Value) -> Value {
    let parameters: Vec<Value> = configuration
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.get("Parameters"))
                .filter_map(Value::as_array)
                .flatten()
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    match parameters.is_empty() {
        true => Value::Null,
        false => Value::Array(parameters),
    }
}

/// The group a response created, and the ARN it was stored under.
async fn create(emulator: &Emulator, request: &Value) -> (Value, String) {
    let created = emulator.ok("/groups", request).await;
    let arn = created["Group"]["GroupArn"]
        .as_str()
        .unwrap_or_else(|| panic!("a created group reports its ARN, got {created}"))
        .to_string();
    (created, arn)
}

/// A create echoes the whole configuration document — every item with its own
/// parameters — and a read of that group answers the same document as the only member
/// its modelled output declares, whether the request addressed the group by name or by
/// ARN.
#[tokio::test]
async fn a_reported_configuration_carries_its_items_and_only_its_modelled_members() {
    for case in configuration_cases() {
        let label = case.label;
        let emulator = Emulator::new();
        let name = "configuration-projection";
        let (created, arn) = create(
            &emulator,
            &json!({ "Name": name, "Configuration": case.configuration }),
        )
        .await;
        let echoed = created["GroupConfiguration"].clone();
        assert_eq!(
            echoed["Configuration"], case.configuration,
            "case {label:?}: expected the create to echo every configuration item with its \
             own parameters, got {echoed}",
        );
        assert_only_modelled_members(
            label,
            "the GroupConfiguration a create reports",
            &CONFIGURATION_MEMBERS,
            &echoed,
        );
        assert_eq!(
            echoed["Status"],
            json!(CONFIGURATION_IN_EFFECT),
            "case {label:?}: the configuration a create stores is the one in effect, got \
             {echoed}",
        );

        // The parameters in force for the group are reported beside the items that
        // declare them: the same parameters, flattened across the document in
        // configuration order, and absent for a document that sets none.
        assert_eq!(
            echoed.get("GroupParameters").cloned().unwrap_or(Value::Null),
            parameters_in_force(&case.configuration),
            "case {label:?}: expected the parameters in force beside the items, got {echoed}",
        );

        // The same document on every read of it — whichever form the request
        // addressed the group in — and the identifiers that address the group beside
        // it, so a caller that read by one form learns the other.
        for (addressed, identifying) in [("by name", name), ("by ARN", arn.as_str())] {
            let read = emulator
                .ok("/get-group-configuration", &json!({ "Group": identifying }))
                .await;
            assert_only_modelled_members(
                label,
                &format!("GetGroupConfiguration {addressed}"),
                &GET_OUTPUT_MEMBERS,
                &read,
            );
            assert_eq!(
                read["GroupConfiguration"], echoed,
                "case {label:?} ({addressed}): expected the read to report the document the \
                 create reported, got {read}",
            );
            assert_eq!(
                read["GroupIdentifier"],
                json!({ "GroupName": name, "GroupArn": arn }),
                "case {label:?} ({addressed}): expected the read to name the group by the \
                 two identifiers that address it, got {read}",
            );
        }
    }
}

/// A put is accepted with the group it addressed and the document it took from the
/// request, and the projection it wrote is what a read then reports: the accepted
/// document as the proposed one while the update is in flight, and the one in effect
/// once the clock owes the update.
#[tokio::test]
async fn applying_a_configuration_answers_the_empty_document_and_writes_the_projection() {
    for case in configuration_cases() {
        let label = case.label;
        let emulator = Emulator::new();
        let name = "configuration-applied";
        // A group created with neither a configuration nor a query: it holds none in
        // effect until this row's put attaches one.
        let (_created, arn) = create(&emulator, &json!({ "Name": name })).await;

        let (status, answered) = emulator
            .call(
                "/put-group-configuration",
                &json!({ "Group": name, "Configuration": case.configuration }),
            )
            .await;
        assert_eq!(
            status, 202,
            "case {label:?}: expected an accepted put to answer 202, got {status} {answered}",
        );
        assert_eq!(
            answered["GroupConfiguration"]["Configuration"], case.configuration,
            "case {label:?}: expected the put to answer the document it took from the \
             request, got {answered}",
        );
        assert_eq!(
            answered["GroupIdentifier"],
            json!({ "GroupName": name, "GroupArn": arn }),
            "case {label:?}: expected the put to name the group it addressed, got \
             {answered}",
        );

        // While the update is in flight it is the proposed configuration, and the
        // read answers the document alone.
        let in_flight = emulator
            .ok("/get-group-configuration", &json!({ "Group": name }))
            .await;
        assert_only_modelled_members(
            label,
            "GetGroupConfiguration while the update is in flight",
            &GET_OUTPUT_MEMBERS,
            &in_flight,
        );
        let applied = in_flight["GroupConfiguration"].clone();
        assert_only_modelled_members(
            label,
            "the GroupConfiguration reported while the update is in flight",
            &CONFIGURATION_MEMBERS,
            &applied,
        );
        assert_eq!(
            applied["ProposedConfiguration"], case.configuration,
            "case {label:?}: expected the configuration the put accepted to be the proposed \
             one, got {applied}",
        );
        assert_eq!(
            applied["Status"],
            json!(CONFIGURATION_UPDATING),
            "case {label:?}: expected the update to be reported as in flight, got {applied}",
        );

        // Once the clock owes the update, the document it carried is the one in
        // effect — items and parameters as the put carried them.
        make_update_due(&emulator, name);
        let read = emulator
            .ok("/get-group-configuration", &json!({ "Group": name }))
            .await;
        assert_eq!(
            read["GroupConfiguration"]["Configuration"], case.configuration,
            "case {label:?}: expected the applied configuration in effect, got {read}",
        );
        assert_only_modelled_members(
            label,
            "the GroupConfiguration reported once the update is in effect",
            &CONFIGURATION_MEMBERS,
            &read["GroupConfiguration"],
        );
    }
}

/// One row: the configuration a group is created with, and the one a put then replaces
/// it with.
struct ReplacementCase {
    label: &'static str,
    initial: Value,
    replacement: Value,
}

/// The pairs the stored-parameters rule is asserted over, differing along what the rule
/// generalises over: whether each of the two documents sets parameters at all, how many
/// parameters and values each sets, and which item declares them.
///
/// The configuration item types and the parameter names are AWS service-configuration
/// vocabulary from the "Service configurations for resource groups" reference, which
/// `GroupConfigurationItem$Type` and `GroupConfigurationParameter$Name` are documented
/// against.
fn replacement_cases() -> Vec<ReplacementCase> {
    let allowed = ALLOWED_RESOURCE_TYPES_PARAMETER;
    let protection = DELETION_PROTECTION_PARAMETER;
    let unless_empty = DELETION_PROTECTION_UNLESS_EMPTY;
    vec![
        ReplacementCase {
            label: "one parameter's values replaced by others",
            initial: json!([{
                "Type": "AWS::ResourceGroups::Generic",
                "Parameters": [{ "Name": allowed, "Values": ["AWS::EC2::CapacityReservation"] }]
            }]),
            replacement: json!([{
                "Type": "AWS::ResourceGroups::Generic",
                "Parameters": [{
                    "Name": allowed,
                    "Values": ["AWS::EC2::Instance", "AWS::EC2::Volume"]
                }]
            }]),
        },
        ReplacementCase {
            label: "a document that sets parameters replaced by one that sets none",
            initial: json!([{
                "Type": "AWS::ResourceGroups::Generic",
                "Parameters": [{ "Name": protection, "Values": [unless_empty] }]
            }]),
            replacement: json!([{ "Type": "AWS::EC2::CapacityReservationPool" }]),
        },
        ReplacementCase {
            label: "a document that sets none replaced by one that sets two",
            initial: json!([{ "Type": "AWS::EC2::CapacityReservationPool" }]),
            replacement: json!([
                {
                    "Type": "AWS::EC2::HostManagement",
                    "Parameters": [{ "Name": "allowed-host-families", "Values": ["c5", "m5"] }]
                },
                {
                    "Type": "AWS::ResourceGroups::Generic",
                    "Parameters": [{ "Name": protection, "Values": [unless_empty] }]
                }
            ]),
        },
        ReplacementCase {
            label: "the parameters move from the second item to the first",
            initial: json!([
                { "Type": "AWS::EC2::CapacityReservationPool" },
                {
                    "Type": "AWS::ResourceGroups::Generic",
                    "Parameters": [{ "Name": allowed, "Values": ["AWS::EC2::CapacityReservation"] }]
                }
            ]),
            replacement: json!([
                {
                    "Type": "AWS::EC2::HostManagement",
                    "Parameters": [
                        { "Name": "allowed-host-families", "Values": ["m5"] },
                        { "Name": protection, "Values": [unless_empty] }
                    ]
                },
                { "Type": "AWS::EC2::CapacityReservationPool" }
            ]),
        },
    ]
}

/// The parameters a caller supplies belong to the group's STORED configuration, so the
/// document a read reports is the one the last accepted write put in effect — carrying
/// every item with its own parameters and the parameters in force across them — and
/// nothing a write to another part of the group does changes it.
#[tokio::test]
async fn the_reported_parameters_are_the_stored_ones_whatever_else_is_written() {
    for case in replacement_cases() {
        let label = case.label;
        let emulator = Emulator::new();
        let name = "configuration-parameters";
        let (created, arn) = create(
            &emulator,
            &json!({ "Name": name, "Configuration": case.initial }),
        )
        .await;
        let stored = created["GroupConfiguration"].clone();
        let identifier = json!({ "GroupName": name, "GroupArn": arn });
        assert_eq!(
            stored["Configuration"], case.initial,
            "case {label:?}: expected the create to store every item with its own \
             parameters, got {stored}",
        );
        assert_eq!(
            stored.get("GroupParameters").cloned().unwrap_or(Value::Null),
            parameters_in_force(&case.initial),
            "case {label:?}: expected the created group's parameters in force, got {stored}",
        );

        // A write to another part of the group touches no part of its configuration:
        // the document and the identifiers a read reports are the same afterwards.
        let elsewhere: Vec<(&str, (u16, Value))> = vec![
            (
                "after UpdateGroup",
                emulator
                    .call(
                        "/update-group",
                        &json!({ "Group": name, "Description": "written elsewhere" }),
                    )
                    .await,
            ),
            (
                "after Tag",
                super::group_tags::tag(&emulator, "us-east-1", &arn, &json!({ "Stage": "Test" }))
                    .await,
            ),
        ];
        for (written, (status, body)) in elsewhere {
            assert_eq!(
                status, 200,
                "case {label:?}: the write {written:?} expected 200, got {status} {body}",
            );
            let read = emulator
                .ok("/get-group-configuration", &json!({ "Group": name }))
                .await;
            assert_eq!(
                read["GroupConfiguration"], stored,
                "case {label:?}: expected the stored document unchanged {written}, got {read}",
            );
            assert_eq!(
                read["GroupIdentifier"], identifier,
                "case {label:?}: expected the group named by the two identifiers that \
                 address it {written}, got {read}",
            );
        }

        // The put REPLACES the stored configuration, so once the clock owes the
        // update the parameters in force are exactly the replacement's: a parameter
        // the superseded document set and this one does not is gone.
        let (status, answered) = emulator
            .call(
                "/put-group-configuration",
                &json!({ "Group": name, "Configuration": case.replacement }),
            )
            .await;
        assert_eq!(
            status, 202,
            "case {label:?}: expected an accepted put to answer 202, got {status} {answered}",
        );
        make_update_due(&emulator, name);
        let read = emulator
            .ok("/get-group-configuration", &json!({ "Group": name }))
            .await;
        let reported = read["GroupConfiguration"].clone();
        assert_eq!(
            reported["Configuration"], case.replacement,
            "case {label:?}: expected the replacement's items in effect, got {read}",
        );
        assert_eq!(
            reported
                .get("GroupParameters")
                .cloned()
                .unwrap_or(Value::Null),
            parameters_in_force(&case.replacement),
            "case {label:?}: expected the replacement's parameters in force, got {read}",
        );
        assert_eq!(
            reported["Status"],
            json!(CONFIGURATION_IN_EFFECT),
            "case {label:?}: expected the applied configuration to be the one in effect, \
             got {read}",
        );
        assert_eq!(
            read["GroupIdentifier"], identifier,
            "case {label:?}: expected the read to name the group it addressed, got {read}",
        );
    }
}

/// The parameters in force, written out in full rather than computed: a document whose
/// two items each declare parameters reports them as one list in configuration order,
/// so the expectation here is independent of how the service reads the document.
#[tokio::test]
async fn the_parameters_in_force_are_written_out_in_configuration_order() {
    let emulator = Emulator::new();
    let name = "configuration-parameters-literal";
    let case = "both items declare parameters";
    let configuration = json!([
        {
            "Type": "AWS::EC2::HostManagement",
            "Parameters": [{ "Name": "allowed-host-families", "Values": ["c5", "m5"] }]
        },
        {
            "Type": "AWS::ResourceGroups::Generic",
            "Parameters": [
                { "Name": "allowed-resource-types", "Values": ["AWS::EC2::Host"] },
                { "Name": "deletion-protection", "Values": ["UNLESS_EMPTY"] }
            ]
        }
    ]);
    let (created, _arn) =
        create(&emulator, &json!({ "Name": name, "Configuration": configuration })).await;
    let expected = json!([
        { "Name": "allowed-host-families", "Values": ["c5", "m5"] },
        { "Name": "allowed-resource-types", "Values": ["AWS::EC2::Host"] },
        { "Name": "deletion-protection", "Values": ["UNLESS_EMPTY"] }
    ]);
    assert_eq!(
        created["GroupConfiguration"]["GroupParameters"], expected,
        "case {case:?}: expected the three parameters in configuration order, got {created}",
    );
    let read = emulator
        .ok("/get-group-configuration", &json!({ "Group": name }))
        .await;
    assert_eq!(
        read["GroupConfiguration"]["GroupParameters"], expected,
        "case {case:?}: expected the stored parameters on a read of them, got {read}",
    );
}
