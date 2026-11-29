// SPDX-License-Identifier: CC0-1.0

//! `StopApplication$IncludeEc2InstanceShutdown` reaches the instances the REGISTRATION
//! associated with the application, whether or not the service's discovery of that
//! application has completed.
//!
//! RULE under test: the Amazon EC2 instances associated with an application are the ones
//! its registration DECLARED — the `Instances` the SAP system runs on and the
//! `Ec2InstanceId` of each declared component — so a call that acts on "the associated
//! Amazon EC2 instance"
//! (`smithy_query(query="doc",shape="StopApplicationInput",
//! member="IncludeEc2InstanceShutdown")`) acts on all of them from the instant the
//! registration named them, and reaches the same set before and after discovery settles.
//!
//! The sibling suite `tests/all/ec2_instance_shutdown.rs` drives the shutdown of an
//! application whose registration has SETTLED; every case here stops the application
//! while its registration is still running — a state this service serves a stop in
//! (`service_com_amazonaws_ssmsap_ssmsap::state::application_control_available`) and in
//! which the application has no discovered component at all. Each case proves it was in
//! that state by reading the application back: its `DiscoveryStatus` is still
//! `REGISTERING` and it reports no `Components`.
//!
//! The rows span what the rule generalises over: the number of declared component
//! instances (none, one, several), an instance a single registration names twice (one
//! instance, so one shutdown), and the flag set to false and omitted, which reach no
//! instance at all. An instance of the account no registration named is the control.
//!
//! Nothing here waits for a fixed time: every case that waits for the clock polls for the
//! condition it waits on.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_ssmsap_ssmsap::state::ec2_instance_arn;

use crate::application_lifecycle::REGION;
use crate::ec2_instance_shutdown::{registration, stop, Emulator};

/// How long a condition the emulator's clock owes is given to come about. Generous on
/// purpose: it bounds a poll loop, so a slow host costs the loop another turn rather than
/// the test its verdict.
const SETTLE_BUDGET: Duration = Duration::from_secs(30);

/// How long the poll loop waits between looks.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// The `Application` of `id`, as `GetApplication` reports it.
async fn application(emulator: &Emulator, id: &str) -> Value {
    let reply = emulator
        .ssm_sap("/get-application", json!({"ApplicationId": id}))
        .await;
    reply
        .get("Application")
        .cloned()
        .unwrap_or_else(|| panic!("case {id}: expected an Application, got {reply}"))
}

/// A string member of the `Application` of `id`, treating JSON `null` as absent.
async fn application_member(emulator: &Emulator, id: &str, name: &str) -> String {
    let application = application(emulator, id).await;
    application
        .get(name)
        .filter(|value| !value.is_null())
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// Look for the `Application$Status` of `id` to become `expected`, until it does or
/// [`SETTLE_BUDGET`] has passed.
async fn await_application_status(emulator: &Emulator, id: &str, expected: &str) {
    let deadline = Instant::now() + SETTLE_BUDGET;
    loop {
        let status = application_member(emulator, id, "Status").await;
        if status == expected {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {id}: expected the application to reach {expected}, it is {status}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Look for every one of `ids` to reach the `InstanceState$Name` `expected`, until they
/// all do or [`SETTLE_BUDGET`] has passed.
async fn await_instance_states(
    emulator: &Emulator,
    case: &str,
    ids: &[String],
    expected: &str,
) -> BTreeMap<String, String> {
    let deadline = Instant::now() + SETTLE_BUDGET;
    loop {
        let states = emulator.instance_states(ids).await;
        if states.values().all(|state| state == expected) {
            return states;
        }
        assert!(
            Instant::now() < deadline,
            "case {case}: expected every instance {expected}, got {states:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The `ResourceArn` of every Amazon EC2 instance milestone of `operation_id`, in listing
/// order.
///
/// Read off the listing's own members, which is where a milestone names the resource it is
/// about; the suite that pins the SHAPE of those milestones is
/// `tests/all/operation_event_resources.rs`.
async fn instance_milestone_arns(emulator: &Emulator, operation_id: &str) -> Vec<String> {
    let reply = emulator
        .ssm_sap(
            "/list-operation-events",
            json!({"OperationId": operation_id}),
        )
        .await;
    let events = reply
        .get("OperationEvents")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_else(|| panic!("case {operation_id}: expected OperationEvents, got {reply}"));
    events
        .iter()
        .filter_map(|event| {
            let resource = event.get("Resource")?;
            let resource_type = resource.get("ResourceType")?.as_str()?;
            if resource_type != "AWS::EC2::Instance" {
                return None;
            }
            Some(resource.get("ResourceArn")?.as_str()?.to_string())
        })
        .collect()
}

/// Register `id` and answer at once, WITHOUT waiting for the registration to settle: the
/// application is `REGISTERING` and has discovered nothing.
async fn register(emulator: &Emulator, id: &str, instance: &str, components: &[(&str, &str)]) {
    emulator
        .ssm_sap(
            "/register-application",
            registration(id, instance, components),
        )
        .await;
}

/// Assert, of the application `id` a stop has just been served for, that the stop was
/// served while its registration was still running: the discovery result the registration
/// owed has not reached the application, so it reports no component at all.
async fn assert_stopped_before_discovery(emulator: &Emulator, case: &str, id: &str) {
    let application = application(emulator, id).await;
    let discovery_status = application
        .get("DiscoveryStatus")
        .and_then(Value::as_str)
        .unwrap_or_default();
    assert_eq!(
        discovery_status, "REGISTERING",
        "case {case}: the stop must be served while the registration runs, got {application}"
    );
    let components = application
        .get("Components")
        .filter(|value| !value.is_null())
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    assert!(
        components.is_empty(),
        "case {case}: an application whose discovery has not completed has no component, got {application}"
    );
    let status = application
        .get("Status")
        .and_then(Value::as_str)
        .unwrap_or_default();
    assert_eq!(
        status, "STOPPING",
        "case {case}: the stop must have been served, got {application}"
    );
}

/// One row of the table: a registration, the stop it is asked to make, and whether the
/// instances that registration declared are therefore shut down.
#[derive(Debug)]
struct Row {
    /// The application id the row registers.
    id: &'static str,
    /// Components declared on instances of their OWN, one `ComponentType` per entry.
    component_types: &'static [&'static str],
    /// Whether a component is declared on the SAME instance the SAP system runs on, so
    /// one registration names that id twice.
    repeats_instance: bool,
    /// The `IncludeEc2InstanceShutdown` the stop carries; `None` omits the member.
    flag: Option<bool>,
    /// Whether the row's instances must be shut down.
    shuts_down: bool,
}

/// The flag reaches every instance the registration declared even though the registration
/// is still running — and records a milestone for each of them.
#[tokio::test]
async fn the_flag_reaches_the_declared_instances_before_discovery_completes() {
    let rows: &[Row] = &[
        Row {
            id: "pre-one-instance",
            component_types: &[],
            repeats_instance: false,
            flag: Some(true),
            shuts_down: true,
        },
        Row {
            id: "pre-two-instances",
            component_types: &["WD"],
            repeats_instance: false,
            flag: Some(true),
            shuts_down: true,
        },
        Row {
            id: "pre-four-instances",
            component_types: &["WD", "ASCS", "ERS"],
            repeats_instance: false,
            flag: Some(true),
            shuts_down: true,
        },
        Row {
            id: "pre-instance-named-twice",
            component_types: &[],
            repeats_instance: true,
            flag: Some(true),
            shuts_down: true,
        },
        Row {
            id: "pre-flag-false",
            component_types: &["WD"],
            repeats_instance: false,
            flag: Some(false),
            shuts_down: false,
        },
        Row {
            id: "pre-flag-omitted",
            component_types: &["WD"],
            repeats_instance: false,
            flag: None,
            shuts_down: false,
        },
    ];

    let emulator = Emulator::new();
    // The control: an instance of the account no registration names. Nothing may stop it.
    let bystander = emulator.launch_running(1).await;

    for row in rows {
        let case = format!("{row:?}");
        let launched = emulator
            .launch_running(1 + i32::try_from(row.component_types.len()).expect("a small count"))
            .await;
        let system_instance = launched[0].clone();
        let mut components: Vec<(&str, &str)> = row
            .component_types
            .iter()
            .zip(launched.iter().skip(1))
            .map(|(component_type, instance)| (*component_type, instance.as_str()))
            .collect();
        if row.repeats_instance {
            components.push(("WD", system_instance.as_str()));
        }

        // Registered and stopped straight away: no wait, so the registration this stop is
        // served beside is still running.
        register(&emulator, row.id, &system_instance, &components).await;
        let operation_id = stop(&emulator, row.id, row.flag).await;
        assert_stopped_before_discovery(&emulator, &case, row.id).await;

        // The shutdown is asked for as part of the stop, so by the time the call has
        // answered no instance the registration declared is running any more.
        let during = emulator.instance_states(&launched).await;
        if row.shuts_down {
            assert!(
                during.values().all(|state| state != "running"),
                "case {case}: every declared instance must be shutting down, got {during:?}"
            );
        } else {
            assert!(
                during.values().all(|state| state == "running"),
                "case {case}: a stop that asked for no shutdown leaves them running, got {during:?}"
            );
        }

        // One milestone per DISTINCT instance the registration declared, each naming that
        // instance's own ARN, in the order the registration named them.
        let mut expected_arns: Vec<String> = Vec::new();
        if row.shuts_down {
            for instance in &launched {
                let arn = ec2_instance_arn(REGION, instance);
                if !expected_arns.contains(&arn) {
                    expected_arns.push(arn);
                }
            }
        }
        let milestones = instance_milestone_arns(&emulator, &operation_id).await;
        assert_eq!(
            milestones, expected_arns,
            "case {case}: expected a milestone per declared instance the stop reached"
        );

        await_application_status(&emulator, row.id, "STOPPED").await;
        let expected_after = if row.shuts_down { "stopped" } else { "running" };
        await_instance_states(&emulator, &case, &launched, expected_after).await;

        let control = emulator.instance_states(&bystander).await;
        assert!(
            control.values().all(|state| state == "running"),
            "case {case}: an instance no registration named must keep running, got {control:?}"
        );
    }
}

/// The set of instances the shutdown reaches does not depend on whether discovery has
/// completed: the identical registration stopped inside the registration window and
/// stopped after it reaches the same instances.
#[tokio::test]
async fn the_same_instances_are_reached_before_and_after_discovery_completes() {
    let emulator = Emulator::new();
    // Two identical registrations, each on its own instances: one SAP system instance and
    // one declared component instance.
    let declared_components: &[&str] = &["WD"];

    let mut reached: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    for case in ["while the registration runs", "once it has settled"] {
        let launched = emulator.launch_running(2).await;
        let id = if case == "while the registration runs" {
            "stopped-early"
        } else {
            "stopped-late"
        };
        let components: Vec<(&str, &str)> = declared_components
            .iter()
            .zip(launched.iter().skip(1))
            .map(|(component_type, instance)| (*component_type, instance.as_str()))
            .collect();
        register(&emulator, id, &launched[0], &components).await;

        if case == "once it has settled" {
            await_application_status(&emulator, id, "ACTIVATED").await;
            let discovery = application_member(&emulator, id, "DiscoveryStatus").await;
            assert_eq!(
                discovery, "SUCCESS",
                "case {case}: a settled registration has discovered the application, got {discovery}"
            );
        }

        let operation_id = stop(&emulator, id, Some(true)).await;
        let milestones = instance_milestone_arns(&emulator, &operation_id).await;
        // Named relative to the row's OWN instances, so the two rows compare: the SAP
        // system's instance first, then the declared component's.
        let positions: Vec<String> = milestones
            .iter()
            .map(|arn| {
                let position = launched
                    .iter()
                    .position(|instance| arn == &ec2_instance_arn(REGION, instance));
                match position {
                    Some(index) => format!("instance {index}"),
                    None => format!("an instance of no registration: {arn}"),
                }
            })
            .collect();
        await_instance_states(&emulator, case, &launched, "stopped").await;
        reached.insert(case, positions);
    }

    let early = reached
        .get("while the registration runs")
        .expect("the early row ran");
    let late = reached
        .get("once it has settled")
        .expect("the late row ran");
    assert_eq!(
        early,
        &::std::vec!["instance 0".to_string(), "instance 1".to_string()],
        "case stopped while the registration runs: both declared instances are reached, got {early:?}"
    );
    assert_eq!(
        early, late,
        "the shutdown must reach the same instances whether or not discovery completed: \
         early {early:?}, settled {late:?}"
    );
}
