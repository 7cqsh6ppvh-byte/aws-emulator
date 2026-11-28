// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the MEMBERS a status summary and a configuration manager
//! report: the text members this service carries as the empty string, the per-target
//! counters every summary carries, and which kinds of work a record reports at all.
//!
//! Every case drives the real wire path — the production `MultiServiceRouter`, restJson1
//! serialization, the modelled-constraint walk and the handlers — so what is asserted is
//! what a signed AWS SDK request observes.
//!
//! The three rules under test:
//!
//! * an optional text member the service holds no text for is reported PRESENT and
//!   empty, not dropped: a manager created without a description reports `Description`
//!   as the empty string, and a summary with no informational message to add to its
//!   status — the member is carried "when applicable"
//!   (`smithy_query(query="doc", shape="StatusSummary", member="StatusMessage")`) —
//!   reports `StatusMessage` as the empty string. Present-and-empty and absent are
//!   different answers to a client;
//! * every summary carries `StatusDetails` with the three per-target counters `failed`,
//!   `pending` and `succeeded` — fixed keys around counts of the deployment targets that
//!   summary's own work covers, which for a manager are the configurations deployed from
//!   its definitions and for a configuration is the configuration itself. Work that has
//!   not run counts no target at all;
//! * a record reports a summary for each kind of work the service actually runs for it:
//!   a manager reports its deployment and the asynchronous executions of that deployment,
//!   which this service runs none of, so that summary rests in `NONE`; a deployed
//!   configuration reports its own deployment and nothing else.
//!
//! The rows span what the rules generalise over: how many definitions a manager carries
//! and how far each one fans out (one target, several Regions, several accounts and
//! Regions at once), whether the create named a description, where in the deployment's
//! lifecycle the record is read, and which of the four operations that report a record
//! answers it.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_ssmquicksetup_quicksetup::ops::types::STATUS_TYPE_VALUES;
use service_com_amazonaws_ssmquicksetup_quicksetup::state::{
    STATUS_DETAIL_FAILED, STATUS_DETAIL_PENDING, STATUS_DETAIL_SUCCEEDED, STATUS_NONE,
    STATUS_SUCCEEDED, STATUS_TYPE_ASYNC_EXECUTIONS, STATUS_TYPE_DEPLOYMENT, TRANSITION_SPAN,
};
use smithy_server_runtime::MultiServiceRouter;

// The harness the suites beside this one already carry.
use super::local_deployment_roles::emulator;
use super::reserved_tag_keys::call;

/// The Region every request below signs for, which is the Region
/// [`super::reserved_tag_keys::call`] signs for.
const REGION: &str = "us-west-2";

/// Percent-encode a value for use as ONE `@httpLabel` path segment, which is what an AWS
/// SDK does.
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

/// One configuration definition of a create: a type the service publishes, the parameters
/// that type requires, and the deployment target this row names.
fn definition(type_: &str, parameters: Value) -> Value {
    json!({
        "Type": type_,
        "Parameters": super::type_parameter_fixtures::with_required_parameters(type_, parameters),
        "LocalDeploymentAdministrationRoleArn":
            super::local_deployment_roles::administration_role_arn(),
    })
}

/// Create a manager that must succeed, answering its ARN.
async fn create_ok(router: &MultiServiceRouter, case: &str, body: &Value) -> String {
    let (status, answer) = call(router, "POST", "/configurationManager", Some(body)).await;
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

/// `GetConfigurationManager`.
async fn get_manager(router: &MultiServiceRouter, case: &str, manager_arn: &str) -> Value {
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
}

/// The `ConfigurationManagerSummary` `ListConfigurationManagers` reports for one ARN.
async fn listed_manager(router: &MultiServiceRouter, case: &str, manager_arn: &str) -> Value {
    let (status, answer) = call(router, "POST", "/listConfigurationManagers", Some(&json!({}))).await;
    assert_eq!(
        status, 200,
        "case {case}: ListConfigurationManagers must succeed, got {status} / {answer:?}"
    );
    answer
        .get("ConfigurationManagersList")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("case {case}: expected a list, got {answer:?}"))
        .iter()
        .find(|row| row.get("ManagerArn").and_then(Value::as_str) == Some(manager_arn))
        .unwrap_or_else(|| panic!("case {case}: expected a row for {manager_arn}, got {answer:?}"))
        .clone()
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

/// `GetConfiguration`.
async fn get_configuration(router: &MultiServiceRouter, case: &str, id: &str) -> Value {
    let (status, answer) = call(
        router,
        "GET",
        &format!("/getConfiguration/{}", label(id)),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case}: GetConfiguration must succeed, got {status} / {answer:?}"
    );
    answer
}

/// The summaries of one reported record, keyed by `StatusType`, with every member rule
/// that holds for EVERY summary asserted as they are read: a modelled `StatusType`, the
/// `@required` `LastUpdatedAt`, a present `StatusMessage`, and `StatusDetails` carrying
/// exactly the three per-target counters as decimal counts.
fn summaries_by_type(case: &str, record: &Value) -> BTreeMap<String, Value> {
    let list = record
        .get("StatusSummaries")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("case {case}: expected StatusSummaries, got {record:?}"));
    let mut by_type: BTreeMap<String, Value> = BTreeMap::new();
    for summary in list {
        let status_type = summary
            .get("StatusType")
            .and_then(Value::as_str)
            .unwrap_or_else(|| panic!("case {case}: StatusType is required, got {summary:?}"));
        assert!(
            STATUS_TYPE_VALUES.contains(&status_type),
            "case {case}: StatusType {status_type:?} is not in the modelled catalog \
             {STATUS_TYPE_VALUES:?}"
        );
        assert!(
            summary.get("LastUpdatedAt").is_some(),
            "case {case}: LastUpdatedAt is required, got {summary:?}"
        );
        assert_eq!(
            summary.get("StatusMessage").and_then(Value::as_str),
            Some(""),
            "case {case}: a summary with no message to add to its status must carry \
             StatusMessage as the empty string, got {summary:?}"
        );
        counters(case, summary);
        assert!(
            by_type
                .insert(status_type.to_string(), summary.clone())
                .is_none(),
            "case {case}: two summaries report the StatusType {status_type:?}, got {list:?}"
        );
    }
    by_type
}

/// The three per-target counters of one summary, asserting the member is present and
/// carries exactly those keys with decimal values.
fn counters(case: &str, summary: &Value) -> BTreeMap<String, u64> {
    let details = summary
        .get("StatusDetails")
        .and_then(Value::as_object)
        .unwrap_or_else(|| {
            panic!("case {case}: every summary must carry StatusDetails, got {summary:?}")
        });
    let reported: BTreeSet<&String> = details.keys().collect();
    let expected: BTreeSet<String> = [
        STATUS_DETAIL_FAILED,
        STATUS_DETAIL_PENDING,
        STATUS_DETAIL_SUCCEEDED,
    ]
    .iter()
    .map(|key| (*key).to_string())
    .collect();
    let expected_keys: BTreeSet<&String> = expected.iter().collect();
    assert_eq!(
        reported, expected_keys,
        "case {case}: StatusDetails must carry exactly the per-target counters, got \
         {summary:?}"
    );
    details
        .iter()
        .map(|(key, value)| {
            let text = value.as_str().unwrap_or_else(|| {
                panic!("case {case}: a counter is a string value, got {summary:?}")
            });
            let count = text.parse::<u64>().unwrap_or_else(|e| {
                panic!("case {case}: the counter {key} must be a decimal count, got {text:?}: {e}")
            });
            (key.clone(), count)
        })
        .collect()
}

/// The `Status` of the summary of `status_type` of one reported record.
fn status_of(case: &str, record: &Value, status_type: &str) -> String {
    summaries_by_type(case, record)
        .get(status_type)
        .and_then(|summary| summary.get("Status"))
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case}: expected a {status_type} summary, got {record:?}"))
        .to_string()
}

/// Assert the per-target counters of one record's `Deployment` summary agree with the
/// status that deployment reports over `targets` targets: every target counted under the
/// state the work has reached on it, and nothing counted twice.
fn assert_deployment_counters(case: &str, record: &Value, targets: u64) {
    let summaries = summaries_by_type(case, record);
    let summary = summaries
        .get(STATUS_TYPE_DEPLOYMENT)
        .unwrap_or_else(|| panic!("case {case}: expected a deployment summary, got {record:?}"));
    let counts = counters(case, summary);
    let status = summary
        .get("Status")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case}: expected a Status, got {summary:?}"));
    let total: u64 = counts.values().sum();
    assert_eq!(
        total, targets,
        "case {case}: the counters must account for every one of the {targets} targets \
         this deployment covers, got {summary:?}"
    );
    assert_eq!(
        counts.get(STATUS_DETAIL_FAILED).copied(),
        Some(0),
        "case {case}: this service deploys nothing that fails, got {summary:?}"
    );
    // A target is counted as succeeded exactly while the work on it has succeeded, and as
    // pending while it is still owed, so the counters follow the status the summary
    // reports whenever in the lifecycle it is read.
    let (succeeded, pending) = if status == STATUS_SUCCEEDED {
        (targets, 0)
    } else {
        (0, targets)
    };
    assert_eq!(
        counts.get(STATUS_DETAIL_SUCCEEDED).copied(),
        Some(succeeded),
        "case {case}: a deployment reporting {status} over {targets} targets must count \
         {succeeded} succeeded, got {summary:?}"
    );
    assert_eq!(
        counts.get(STATUS_DETAIL_PENDING).copied(),
        Some(pending),
        "case {case}: a deployment reporting {status} over {targets} targets must count \
         {pending} pending, got {summary:?}"
    );
}

/// Assert the asynchronous-execution summary of a manager rests where work that has not
/// run rests: the status for it, and no target counted in any state.
fn assert_async_executions_rest(case: &str, record: &Value) {
    let summaries = summaries_by_type(case, record);
    let summary = summaries.get(STATUS_TYPE_ASYNC_EXECUTIONS).unwrap_or_else(|| {
        panic!("case {case}: a manager reports the asynchronous executions of its deployment, got {record:?}")
    });
    assert_eq!(
        summary.get("Status").and_then(Value::as_str),
        Some(STATUS_NONE),
        "case {case}: this service runs no asynchronous execution, so that summary never \
         leaves {STATUS_NONE}, got {summary:?}"
    );
    assert_eq!(
        counters(case, summary).values().sum::<u64>(),
        0,
        "case {case}: work that has not run counts no target in any state, got {summary:?}"
    );
}

/// One row: the create to send, the description it must report back, and how many
/// configurations it deploys.
struct Row {
    case: &'static str,
    body: Value,
    description: &'static str,
    deployments: u64,
}

/// The table: managers whose deployments cover one target, several Regions, several
/// accounts and Regions, and several definitions at once — described, described with the
/// empty string, and not described at all.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "one target, no description at all",
            body: json!({
                "Name": "one-target",
                "ConfigurationDefinitions": [definition(
                    "AWSQuickSetupType-SSMHostMgmt",
                    json!({ "TargetRegions": REGION, "TargetOrganizationalUnits": "ou-1" }),
                )],
            }),
            description: "",
            deployments: 1,
        },
        Row {
            case: "three Regions, described",
            body: json!({
                "Name": "three-regions",
                "Description": "three Regions",
                "ConfigurationDefinitions": [definition(
                    "AWSQuickSetupType-PatchPolicy",
                    json!({
                        "TargetRegions": "us-east-1,us-west-2,eu-west-1",
                        "TargetOrganizationalUnits": "ou-1",
                    }),
                )],
            }),
            description: "three Regions",
            deployments: 3,
        },
        Row {
            case: "two accounts and two Regions, described with the empty string",
            body: json!({
                "Name": "four-targets",
                "Description": "",
                "ConfigurationDefinitions": [definition(
                    "AWSQuickSetupType-SSMOpsCenter",
                    json!({
                        "TargetAccounts": "000000000000,111111111111",
                        "TargetRegions": "us-east-2,eu-central-1",
                    }),
                )],
            }),
            description: "",
            deployments: 4,
        },
        Row {
            case: "three definitions fanning out differently, no description",
            body: json!({
                "ConfigurationDefinitions": [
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
            }),
            description: "",
            deployments: 4,
        },
    ]
}

/// Every operation that reports a manager or a configuration carries the members this
/// service reports as text it has none of, the per-target counters of every summary, and
/// exactly the kinds of work the record has — read while the deployment is still owed and
/// again once it has reported its outcome.
#[tokio::test]
async fn every_reported_record_carries_its_summary_members() {
    let router = emulator();
    for row in rows() {
        let case = row.case;
        let manager_arn = create_ok(&router, case, &row.body).await;

        // Read straight after the create, while the clock may still owe the deployment a
        // phase, and then once every phase it owes has come due. Both reads assert the
        // same rule: the counters agree with the status the summary reports.
        for stage in ["as submitted", "settled"] {
            let case = format!("{case} / {stage}");
            if stage == "settled" {
                poll_until_settled(&router, &case, &manager_arn).await;
            }

            let configurations = listed_configurations(&router, &case, &manager_arn).await;
            assert_eq!(
                configurations.len() as u64,
                row.deployments,
                "case {case}: one configuration per targeted account and Region, got \
                 {configurations:?}"
            );

            for (reader, manager) in [
                (
                    "GetConfigurationManager",
                    get_manager(&router, &case, &manager_arn).await,
                ),
                (
                    "ListConfigurationManagers",
                    listed_manager(&router, &case, &manager_arn).await,
                ),
            ] {
                let case = format!("{case} / {reader}");
                assert_eq!(
                    manager.get("Description").and_then(Value::as_str),
                    Some(row.description),
                    "case {case}: a manager's description is reported as the text it holds, \
                     empty where it has none, got {manager:?}"
                );
                // A manager reports its deployment and the asynchronous executions of
                // that deployment: one summary per kind of work the service runs for it.
                let kinds: Vec<String> = summaries_by_type(&case, &manager).into_keys().collect();
                assert_eq!(
                    kinds,
                    vec![
                        STATUS_TYPE_ASYNC_EXECUTIONS.to_string(),
                        STATUS_TYPE_DEPLOYMENT.to_string()
                    ],
                    "case {case}: expected the deployment and its asynchronous executions, \
                     got {manager:?}"
                );
                assert_deployment_counters(&case, &manager, row.deployments);
                assert_async_executions_rest(&case, &manager);
            }

            for listed in &configurations {
                let id = listed
                    .get("Id")
                    .and_then(Value::as_str)
                    .unwrap_or_else(|| panic!("case {case}: expected an Id, got {listed:?}"));
                for (reader, configuration) in [
                    ("ListConfigurations", listed.clone()),
                    (
                        "GetConfiguration",
                        get_configuration(&router, &case, id).await,
                    ),
                ] {
                    let case = format!("{case} / {reader} {id}");
                    // A deployed configuration reports the one kind of work the service
                    // runs for it: its own deployment, over the one target it is.
                    let kinds: Vec<String> =
                        summaries_by_type(&case, &configuration).into_keys().collect();
                    assert_eq!(
                        kinds,
                        vec![STATUS_TYPE_DEPLOYMENT.to_string()],
                        "case {case}: a deployed configuration reports only its own \
                         deployment, got {configuration:?}"
                    );
                    assert_deployment_counters(&case, &configuration, 1);
                }
            }
        }
    }
}

/// Poll until the manager's deployment reports its outcome, which is a transition the
/// clock owes it: the condition is waited FOR rather than slept past, with a deadline
/// generous beside the span the service owes so a deployment that never settles fails
/// loudly instead of hanging.
async fn poll_until_settled(router: &MultiServiceRouter, case: &str, manager_arn: &str) {
    let deadline = Instant::now() + TRANSITION_SPAN * 60 + Duration::from_secs(10);
    loop {
        let manager = get_manager(router, case, manager_arn).await;
        if status_of(case, &manager, STATUS_TYPE_DEPLOYMENT) == STATUS_SUCCEEDED {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case}: the deployment never reported its outcome, got {manager:?}"
        );
        tokio::time::sleep(TRANSITION_SPAN / 10).await;
    }
}

/// A manager's description is reported as whatever it HOLDS: an update that writes one
/// over a manager created without any is reported back, and the member is present
/// throughout.
#[tokio::test]
async fn a_description_written_later_is_reported_in_place_of_the_empty_one() {
    let case = "described later";
    let router = emulator();
    let manager_arn = create_ok(
        &router,
        case,
        &json!({
            "Name": "undescribed",
            "ConfigurationDefinitions": [definition(
                "AWSQuickSetupType-CFGRecording",
                json!({ "TargetRegions": "us-east-1", "TargetOrganizationalUnits": "ou-1" }),
            )],
        }),
    )
    .await;

    for (stage, write, expected) in [
        ("as created", None, ""),
        ("described", Some("now described"), "now described"),
        // The member is optional on the update, so an update naming none leaves what the
        // record holds exactly as it was.
        ("left alone", Some(""), "now described"),
        ("described again", Some("rewritten"), "rewritten"),
    ] {
        let case = format!("{case} / {stage}");
        if let Some(description) = write {
            let body = if description.is_empty() {
                json!({ "Name": "undescribed" })
            } else {
                json!({ "Description": description })
            };
            let (status, answer) = call(
                &router,
                "PUT",
                &format!("/configurationManager/{}", label(&manager_arn)),
                Some(&body),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case}: UpdateConfigurationManager must succeed, got {status} / {answer:?}"
            );
        }
        for (reader, manager) in [
            (
                "GetConfigurationManager",
                get_manager(&router, &case, &manager_arn).await,
            ),
            (
                "ListConfigurationManagers",
                listed_manager(&router, &case, &manager_arn).await,
            ),
        ] {
            assert_eq!(
                manager.get("Description").and_then(Value::as_str),
                Some(expected),
                "case {case} / {reader}: expected the description {expected:?}, got \
                 {manager:?}"
            );
        }
    }
}
