// SPDX-License-Identifier: CC0-1.0

//! Which resource type NAMES a configuration recorder can be told to record, end to end
//! over the wire.
//!
//! The rule pinned here: **the resource types Config records are its PUBLISHED CATALOGUE,
//! which grows past the value set any model snapshot carries, so a member naming the types a
//! recorder records — the inclusion list of a recording group, the exclusion list, a
//! recording-mode override, and the lists `AssociateResourceTypes` and
//! `DisassociateResourceTypes` carry — admits a well-formed resource type name of a SERVICE
//! whose resources Config records even when the snapshot does not list that type itself, and
//! refuses with Config's own fixed sentence (400 `ValidationException`) only a value naming
//! no type Config records at all. A type the recorder cannot observe is still stored in the
//! recording group, and read back by `DescribeConfigurationRecorders`.**
//!
//! The rows differ along what the rule generalises over: whether the model's snapshot lists
//! the type itself, which service namespace the name carries, which member of the request
//! carries it (the inclusion list, the exclusion list, an override, and either association
//! operation), how many types one request names, and the ways a value names no recordable
//! type at all (an unknown service namespace, a namespace mis-cased, another organisation's
//! registry type, a name with characters no segment carries, too few segments, an empty
//! segment, the empty value).

use serde_json::{json, Value};
use service_com_amazonaws_configservice_starlingdoveservice::ops::types::RESOURCE_TYPE_VALUES;

use crate::config_setup_and_rule_loop::{recorder_request, Emulator, ROLE_ARN};

/// The sentence Config answers a value naming no resource type it records with, spelled out
/// here rather than read from the service's own constant so this suite pins the text.
const UNSUPPORTED_RESOURCE_TYPE: &str =
    "The resource type you specified is not supported by AWS Config. Verify the resource \
     type, and try again.";

/// The recording strategy an inclusion group records under, from `smithy_query(query="shape",
/// shape="RecordingStrategyType")`: `INCLUSION_BY_RESOURCE_TYPES`.
const INCLUSION_STRATEGY: &str = "INCLUSION_BY_RESOURCE_TYPES";

/// Resource types of services Config records that the model's snapshot of `ResourceType`
/// (`smithy_query(query="shape", shape="ResourceType")`) does NOT list — each asserted
/// absent from that snapshot below, so a snapshot that grows to carry one stops the row from
/// claiming what it no longer shows.
///
/// The first is the Systems Manager parameter the recorded bring-up names; the others are
/// types of two more services the snapshot already carries other types of.
const UNLISTED_TYPES: [&str; 3] = [
    "AWS::SSM::Parameter",
    "AWS::QLDB::Journal",
    "AWS::ECS::ContainerInstance",
];

/// Values naming no resource type Config records, in the ways a value can miss: a service
/// namespace the catalogue carries nothing of, a published namespace mis-cased, another
/// organisation's registry type name, characters no segment carries, too few segments, an
/// empty segment, and the empty value.
const UNRECORDABLE: [&str; 7] = [
    "AWS::NotAReal::ResourceType",
    "aws::s3::bucket",
    "Sim2Real::FidelityProbe::Widget",
    "not-a-resource-type",
    "AWS::S3",
    "AWS::::Bucket",
    "",
];

/// The error code and message a refusal carries.
fn refusal(body: &Value) -> (String, String) {
    let code = body["__type"]
        .as_str()
        .map(|wire| wire.rsplit('#').next().unwrap_or(wire).to_string())
        .unwrap_or_else(|| format!("<no __type in {body}>"));
    let message = body["message"]
        .as_str()
        .unwrap_or_else(|| panic!("a refusal must carry a message, got {body}"))
        .to_string();
    (code, message)
}

/// The names a reported recording-group list carries.
fn listed(group: &Value, member: &str) -> Vec<String> {
    group[member]
        .as_array()
        .map(|values| {
            values
                .iter()
                .filter_map(|value| value.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// The recorder `name` as `DescribeConfigurationRecorders` reports it.
async fn held_recorder(emulator: &Emulator, name: &str) -> Value {
    let read = emulator
        .ok(
            "DescribeConfigurationRecorders",
            &json!({ "ConfigurationRecorderNames": [name] }),
        )
        .await;
    read["ConfigurationRecorders"][0].clone()
}

/// A recording group may name a type of a service Config records whether the model's
/// snapshot lists that type or not, through every member of the request that names the types
/// a recorder records — and the group is read back carrying exactly what was stored.
#[tokio::test]
async fn a_recording_group_records_a_type_of_a_service_config_records() {
    // The premise of the UNLISTED rows: these names are not in the snapshot, so a row
    // admitting one is the catalogue rule and not the snapshot's own value set.
    for value in UNLISTED_TYPES {
        assert!(
            !RESOURCE_TYPE_VALUES.contains(&value),
            "case {value:?}: this row is about a type the model's snapshot does NOT list, \
             but the snapshot carries it"
        );
    }

    // (case, the recording group the put carries, the inclusion list expected back, the
    // exclusion list expected back)
    let listed_type = RESOURCE_TYPE_VALUES[0];
    let rows: Vec<(String, Value, Vec<&str>, Vec<&str>)> = vec![
        (
            format!("an inclusion group naming {:?} alone", UNLISTED_TYPES[0]),
            json!({ "allSupported": false, "resourceTypes": [UNLISTED_TYPES[0]] }),
            vec![UNLISTED_TYPES[0]],
            vec![],
        ),
        (
            "an inclusion group naming a listed type beside two unlisted ones".to_string(),
            json!({
                "allSupported": false,
                "resourceTypes": [listed_type, UNLISTED_TYPES[1], UNLISTED_TYPES[2]],
            }),
            vec![listed_type, UNLISTED_TYPES[1], UNLISTED_TYPES[2]],
            vec![],
        ),
        (
            "an exclusion group withholding an unlisted type".to_string(),
            json!({
                "exclusionByResourceTypes": { "resourceTypes": [UNLISTED_TYPES[2]] },
                "recordingStrategy": { "useOnly": "EXCLUSION_BY_RESOURCE_TYPES" },
            }),
            vec![],
            vec![UNLISTED_TYPES[2]],
        ),
        (
            "an inclusion group naming only types the snapshot lists".to_string(),
            json!({ "allSupported": false, "resourceTypes": [listed_type] }),
            vec![listed_type],
            vec![],
        ),
    ];

    for (index, (case, group, included, excluded)) in rows.into_iter().enumerate() {
        let emulator = Emulator::new();
        let name = format!("catalogue-recorder-{index}");
        let answered = emulator
            .ok(
                "PutConfigurationRecorder",
                &recorder_request(json!({
                    "name": &name,
                    "roleARN": ROLE_ARN,
                    "recordingGroup": group,
                })),
            )
            .await;
        assert_eq!(
            answered,
            json!({}),
            "case {case:?}: expected an empty body, got {answered}"
        );

        let held = held_recorder(&emulator, &name).await;
        let reported = &held["recordingGroup"];
        assert_eq!(
            (
                listed(reported, "resourceTypes"),
                listed(&reported["exclusionByResourceTypes"], "resourceTypes"),
            ),
            (
                included.iter().map(|t| (*t).to_string()).collect::<Vec<_>>(),
                excluded.iter().map(|t| (*t).to_string()).collect::<Vec<_>>(),
            ),
            "case {case:?}: expected the group stored as it was sent, got {held}"
        );
    }
}

/// A recording-mode override names the types recorded at its own frequency, which is the
/// same admission: a type of a service Config records is stored and read back.
#[tokio::test]
async fn a_recording_mode_override_records_a_type_of_a_service_config_records() {
    let emulator = Emulator::new();
    // The published `RecordingFrequency` values, from `smithy_query(query="shape",
    // shape="RecordingFrequency")`: CONTINUOUS and DAILY.
    let answered = emulator
        .ok(
            "PutConfigurationRecorder",
            &recorder_request(json!({
                "name": "override-recorder",
                "roleARN": ROLE_ARN,
                "recordingGroup": { "allSupported": true },
                "recordingMode": {
                    "recordingFrequency": "CONTINUOUS",
                    "recordingModeOverrides": [{
                        "description": "daily for the parameters",
                        "resourceTypes": [UNLISTED_TYPES[0]],
                        "recordingFrequency": "DAILY",
                    }],
                },
            })),
        )
        .await;
    assert_eq!(answered, json!({}), "expected an empty body, got {answered}");

    let held = held_recorder(&emulator, "override-recorder").await;
    assert_eq!(
        held["recordingMode"]["recordingModeOverrides"][0]["resourceTypes"],
        json!([UNLISTED_TYPES[0]]),
        "expected the override to carry the type it was sent, got {held}"
    );
}

/// The association operations admit the same names, and the recorder they change records
/// them afterwards: a type of a service Config records joins an inclusion group and leaves
/// it again.
#[tokio::test]
async fn an_association_changes_the_recorder_by_a_type_of_a_service_config_records() {
    let emulator = Emulator::new();
    let listed_type = RESOURCE_TYPE_VALUES[0];
    emulator
        .ok(
            "PutConfigurationRecorder",
            &recorder_request(json!({
                "name": "association-recorder",
                "roleARN": ROLE_ARN,
                "recordingGroup": {
                    "allSupported": false,
                    "resourceTypes": [listed_type],
                    "recordingStrategy": { "useOnly": INCLUSION_STRATEGY },
                },
            })),
        )
        .await;
    let arn = held_recorder(&emulator, "association-recorder").await["arn"]
        .as_str()
        .expect("the recorder carries an arn")
        .to_string();

    let added = emulator
        .ok(
            "AssociateResourceTypes",
            &json!({ "ConfigurationRecorderArn": &arn, "ResourceTypes": UNLISTED_TYPES }),
        )
        .await;
    let mut expected: Vec<&str> = vec![listed_type];
    expected.extend(UNLISTED_TYPES);
    assert_eq!(
        listed(
            &added["ConfigurationRecorder"]["recordingGroup"],
            "resourceTypes"
        ),
        expected.iter().map(|t| (*t).to_string()).collect::<Vec<_>>(),
        "expected the associated types in the group, got {added}"
    );

    let removed = emulator
        .ok(
            "DisassociateResourceTypes",
            &json!({
                "ConfigurationRecorderArn": &arn,
                "ResourceTypes": [UNLISTED_TYPES[0]],
            }),
        )
        .await;
    let left: Vec<String> = expected
        .iter()
        .filter(|value| **value != UNLISTED_TYPES[0])
        .map(|value| (*value).to_string())
        .collect();
    assert_eq!(
        listed(
            &removed["ConfigurationRecorder"]["recordingGroup"],
            "resourceTypes"
        ),
        left,
        "expected the disassociated type gone from the group, got {removed}"
    );

    // The change is what the recorder RECORDS from now on, so it is read back off the held
    // recorder and not only off the answer that reported it.
    let held = held_recorder(&emulator, "association-recorder").await;
    assert_eq!(
        listed(&held["recordingGroup"], "resourceTypes"),
        left,
        "expected the held recorder to carry the group the association left, got {held}"
    );
}

/// A recording group names types out of Config's published catalogue, so one of its lists
/// carries at most as many names as that catalogue has entries: a list AT that bound is
/// taken, and one past it is refused 400 `InvalidRecordingGroupException` with the sentence
/// the service states for a group that is not valid — through both lists a group carries.
#[tokio::test]
async fn a_recording_group_carries_at_most_the_catalogue_of_types_config_records() {
    let at_limit: Vec<&str> = RESOURCE_TYPE_VALUES.to_vec();
    let mut past_limit = at_limit.clone();
    past_limit.push(UNLISTED_TYPES[0]);

    // (case, the group, whether it is refused)
    let rows: [(&str, Value, bool); 4] = [
        (
            "an inclusion list at the bound",
            json!({ "allSupported": false, "resourceTypes": &at_limit }),
            false,
        ),
        (
            "an inclusion list one name past the bound",
            json!({ "allSupported": false, "resourceTypes": &past_limit }),
            true,
        ),
        (
            "an exclusion list at the bound",
            json!({
                "exclusionByResourceTypes": { "resourceTypes": &at_limit },
                "recordingStrategy": { "useOnly": "EXCLUSION_BY_RESOURCE_TYPES" },
            }),
            false,
        ),
        (
            "an exclusion list one name past the bound",
            json!({
                "exclusionByResourceTypes": { "resourceTypes": &past_limit },
                "recordingStrategy": { "useOnly": "EXCLUSION_BY_RESOURCE_TYPES" },
            }),
            true,
        ),
    ];

    for (index, (case, group, refused)) in rows.into_iter().enumerate() {
        let emulator = Emulator::new();
        let name = format!("bounded-recorder-{index}");
        let (status, answered) = emulator
            .call(
                "PutConfigurationRecorder",
                &recorder_request(json!({
                    "name": &name,
                    "roleARN": ROLE_ARN,
                    "recordingGroup": group,
                })),
            )
            .await;
        if refused {
            let (code, message) = refusal(&answered);
            assert_eq!(
                (status, code.as_str(), message.as_str()),
                (
                    400,
                    "InvalidRecordingGroupException",
                    "The recording group provided is not valid"
                ),
                "case {case:?}: expected the group past the bound refused, got {status} with \
                 {answered}"
            );
            continue;
        }
        assert_eq!(
            status, 200,
            "case {case:?}: expected the group at the bound to be taken, got {status} with \
             {answered}"
        );
    }
}

/// An association names at most as many types as the catalogue has entries, and cannot take
/// the recorder's group past that bound either: a list one name past it is refused 400
/// `ValidationException` about the member and the bound, the group is left as it was, and the
/// list that fills the group exactly is taken.
#[tokio::test]
async fn an_association_cannot_take_the_group_past_the_catalogue_of_types_config_records() {
    let emulator = Emulator::new();
    let first = RESOURCE_TYPE_VALUES[0];
    emulator
        .ok(
            "PutConfigurationRecorder",
            &recorder_request(json!({
                "name": "bounded-association-recorder",
                "roleARN": ROLE_ARN,
                "recordingGroup": {
                    "allSupported": false,
                    "resourceTypes": [first],
                    "recordingStrategy": { "useOnly": INCLUSION_STRATEGY },
                },
            })),
        )
        .await;
    let arn = held_recorder(&emulator, "bounded-association-recorder").await["arn"]
        .as_str()
        .expect("the recorder carries an arn")
        .to_string();

    // The rest of the catalogue plus two names more: one name past what the group may hold,
    // and one past what a single request may name.
    let rest: Vec<&str> = RESOURCE_TYPE_VALUES[1..].to_vec();
    let mut past_limit = rest.clone();
    past_limit.extend(UNLISTED_TYPES.iter().take(2));
    let (status, answered) = emulator
        .call(
            "AssociateResourceTypes",
            &json!({ "ConfigurationRecorderArn": &arn, "ResourceTypes": &past_limit }),
        )
        .await;
    let (code, message) = refusal(&answered);
    let expected = format!(
        "ResourceTypes must not name more than {} resource types",
        RESOURCE_TYPE_VALUES.len()
    );
    assert_eq!(
        (status, code.as_str(), message.as_str()),
        (400, "ValidationException", expected.as_str()),
        "expected the association past the bound refused, got {status} with {answered}"
    );
    let unchanged = held_recorder(&emulator, "bounded-association-recorder").await;
    assert_eq!(
        listed(&unchanged["recordingGroup"], "resourceTypes"),
        vec![first.to_string()],
        "expected the refused association to leave the group as it was, got {unchanged}"
    );

    // The list that fills the group exactly is taken.
    let added = emulator
        .ok(
            "AssociateResourceTypes",
            &json!({ "ConfigurationRecorderArn": &arn, "ResourceTypes": &rest }),
        )
        .await;
    assert_eq!(
        listed(
            &added["ConfigurationRecorder"]["recordingGroup"],
            "resourceTypes"
        )
        .len(),
        RESOURCE_TYPE_VALUES.len(),
        "expected the group filled to the bound, got {added}"
    );
}

/// A value naming no resource type Config records is refused 400 `ValidationException` with
/// Config's own fixed sentence, wherever the request carries it — and nothing is stored.
#[tokio::test]
async fn a_value_naming_no_type_config_records_is_refused_with_its_own_sentence() {
    for value in UNRECORDABLE {
        // (case, the operation, the body it is sent with)
        let rows: [(&str, &str, Value); 5] = [
            (
                "an inclusion list",
                "PutConfigurationRecorder",
                recorder_request(json!({
                    "name": "refused-recorder",
                    "roleARN": ROLE_ARN,
                    "recordingGroup": { "allSupported": false, "resourceTypes": [value] },
                })),
            ),
            (
                "an exclusion list, second element",
                "PutConfigurationRecorder",
                recorder_request(json!({
                    "name": "refused-recorder",
                    "roleARN": ROLE_ARN,
                    "recordingGroup": {
                        "exclusionByResourceTypes": {
                            "resourceTypes": [RESOURCE_TYPE_VALUES[0], value],
                        },
                        "recordingStrategy": { "useOnly": "EXCLUSION_BY_RESOURCE_TYPES" },
                    },
                })),
            ),
            (
                "a recording-mode override",
                "PutConfigurationRecorder",
                recorder_request(json!({
                    "name": "refused-recorder",
                    "roleARN": ROLE_ARN,
                    "recordingGroup": { "allSupported": true },
                    "recordingMode": {
                        "recordingFrequency": "CONTINUOUS",
                        "recordingModeOverrides": [{
                            "resourceTypes": [value],
                            "recordingFrequency": "DAILY",
                        }],
                    },
                })),
            ),
            (
                "an association list",
                "AssociateResourceTypes",
                json!({
                    "ConfigurationRecorderArn": "arn:aws:config:us-east-1:000000000000:\
                                                 configuration-recorder/default/cr-1",
                    "ResourceTypes": [value],
                }),
            ),
            (
                "a disassociation list, second element",
                "DisassociateResourceTypes",
                json!({
                    "ConfigurationRecorderArn": "arn:aws:config:us-east-1:000000000000:\
                                                 configuration-recorder/default/cr-1",
                    "ResourceTypes": [RESOURCE_TYPE_VALUES[0], value],
                }),
            ),
        ];

        for (position, operation, body) in rows {
            let case = format!("{position} carrying {value:?}");
            let emulator = Emulator::new();
            let (status, answered) = emulator.call(operation, &body).await;
            let (code, message) = refusal(&answered);
            assert_eq!(
                (status, code.as_str(), message.as_str()),
                (400, "ValidationException", UNSUPPORTED_RESOURCE_TYPE),
                "case {case:?}: expected HTTP 400 ValidationException and \
                 {UNSUPPORTED_RESOURCE_TYPE:?}, got {status} with {answered}"
            );
            assert!(
                value.is_empty() || !message.contains(value),
                "case {case:?}: the sentence quotes no part of the value, got {message:?}"
            );

            // Nothing is stored: the account holds no recorder the refused put named.
            let held = emulator
                .ok("DescribeConfigurationRecorders", &json!({}))
                .await;
            assert_eq!(
                held["ConfigurationRecorders"],
                json!([]),
                "case {case:?}: a refused request persists no recorder, got {held}"
            );
        }
    }
}
