// SPDX-License-Identifier: CC0-1.0

//! The capacity a BATCH of an `AutoScalingRollingUpdate` asks the group for when its
//! replacements are let launch.
//!
//! THE RULE: the capacity that step asks for is the one the group has to HOLD while the batch
//! in flight is replaced — the capacity the group was declared with, plus the instances the
//! policy's floor makes it borrow where it can spare none of its own ("this value must be less
//! than the `MaxSize` of the Auto Scaling group"), bounded by that `MaxSize` — and never less
//! than the capacity the owning service already reports.
//!
//! It is therefore DERIVED from the policy and the batch, not echoed from the group read that
//! the step was decided over: a read is one instant's account of the group, and a replacement
//! that borrowed capacity for the batch in flight would be shrunk again by an account taken
//! before the growth reached the group. That shrink takes a SECOND instance out of service —
//! below the floor the policy states — instead of launching the one the batch is waiting for,
//! which is exactly what the floor exists to prevent.
//!
//! The rows span what the rule generalises over: the capacity the group was declared with, the
//! floor it must keep in service (none, some, and all of it), how many instances one batch
//! takes, the room its `MaxSize` leaves, and what the read reports the group's capacity as —
//! the capacity in force, an account taken before a growth reached the group, and a capacity
//! something other than this replacement set.

use std::collections::BTreeSet;
use std::time::{Duration, SystemTime};

use service_com_amazonaws_cloudformation_cloudformation::state::rolling_update::{
    BatchStep, GroupReport, RecordedSignals, RollingUpdate, RollingUpdatePolicy,
    BATCH_REPLACEMENT,
};

/// The type and the ids the rows below use; none of them decides anything the rule is about.
const GROUP_TYPE: &str = "AWS::AutoScaling::AutoScalingGroup";
const GROUP_ID: &str = "rolling-capacity-group";
const LOGICAL_ID: &str = "Asg";

/// The lifecycle state the group reports a serving instance in (`Instance$LifecycleState`).
const IN_SERVICE: &str = "InService";

/// One row of the table.
struct Row {
    case: &'static str,
    /// `DesiredCapacity`: the capacity the group was declared with, which the replacement
    /// leaves it at.
    desired: usize,
    /// `MaxSize`, the ceiling on what a replacement that must launch ahead may borrow.
    max_size: usize,
    /// `MaxBatchSize` and `MinInstancesInService`.
    max_batch_size: usize,
    min_instances_in_service: usize,
    /// How many instances the batch in flight took out of service.
    batch: usize,
    /// What the group read reports as the group's own capacity when the step is decided.
    reported_capacity: usize,
    /// The capacity the step must ask for.
    expected: usize,
}

/// A replacement of `row` whose batch is in flight and whose replacements are due.
fn replacement(row: &Row, now: SystemTime) -> RollingUpdate {
    let batch: Vec<String> = (0..row.batch).map(|index| format!("i-old-{index}")).collect();
    let original: BTreeSet<String> = (0..row.desired)
        .map(|index| format!("i-old-{index}"))
        .collect();
    RollingUpdate {
        logical_id: LOGICAL_ID.to_string(),
        resource_type: GROUP_TYPE.to_string(),
        physical_resource_id: GROUP_ID.to_string(),
        policy: RollingUpdatePolicy {
            max_batch_size: row.max_batch_size,
            min_instances_in_service: row.min_instances_in_service,
            min_successful_instances_percent: 100,
            pause_time: Duration::from_secs(300),
            wait_on_resource_signals: true,
        },
        original,
        batch,
        // The span a batch's replacements take has passed, so the step is the one that lets the
        // group launch them. Derived from the emulator's own span rather than slept for.
        batch_started_at: now
            .checked_sub(BATCH_REPLACEMENT + Duration::from_secs(1))
            .expect("an instant one span back"),
        desired: row.desired,
        started: true,
        finished: false,
    }
}

/// What the group read answers: `held` instances in service, under the capacity the row states.
fn reported(row: &Row, held: &[String]) -> GroupReport {
    GroupReport {
        desired_capacity: row.reported_capacity,
        max_size: row.max_size,
        instances: held
            .iter()
            .map(|instance_id| (instance_id.clone(), IN_SERVICE.to_string()))
            .collect(),
    }
}

/// The instances the group still serves once the batch in flight has left service: the ones of
/// the earlier configuration the batch did not take, plus the replacements already brought up.
fn still_serving(row: &Row) -> Vec<String> {
    (row.batch..row.desired)
        .map(|index| format!("i-old-{index}"))
        .collect()
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a floor that leaves nothing to spare, read at the capacity in force",
            desired: 2,
            max_size: 3,
            max_batch_size: 1,
            min_instances_in_service: 2,
            batch: 1,
            reported_capacity: 3,
            expected: 3,
        },
        Row {
            // The same group, read BEFORE the growth reached it: the step must still ask for
            // the capacity the batch needs, not shrink the group back.
            case: "a floor that leaves nothing to spare, read before the growth reached the \
                   group",
            desired: 2,
            max_size: 3,
            max_batch_size: 1,
            min_instances_in_service: 2,
            batch: 1,
            reported_capacity: 2,
            expected: 3,
        },
        Row {
            case: "a floor that leaves nothing to spare and a batch of two, read before the \
                   growth, with room for one",
            desired: 3,
            max_size: 4,
            max_batch_size: 2,
            min_instances_in_service: 3,
            batch: 2,
            reported_capacity: 3,
            expected: 4,
        },
        Row {
            case: "a floor that leaves one to spare, so nothing is borrowed",
            desired: 3,
            max_size: 4,
            max_batch_size: 1,
            min_instances_in_service: 1,
            batch: 1,
            reported_capacity: 3,
            expected: 3,
        },
        Row {
            case: "no floor at all, so nothing is borrowed",
            desired: 1,
            max_size: 2,
            max_batch_size: 1,
            min_instances_in_service: 0,
            batch: 1,
            reported_capacity: 1,
            expected: 1,
        },
        Row {
            case: "a capacity something other than this replacement set, which is not taken \
                   back",
            desired: 3,
            max_size: 6,
            max_batch_size: 1,
            min_instances_in_service: 1,
            batch: 1,
            reported_capacity: 5,
            expected: 5,
        },
    ]
}

/// RULE: the launch step asks for the capacity the batch in flight needs the group to hold.
#[test]
fn the_launch_of_a_batch_asks_for_the_capacity_the_batch_needs() {
    let now = SystemTime::now();
    for row in rows() {
        let update = replacement(&row, now);
        let serving = still_serving(&row);
        let step = update.next_step(&reported(&row, &serving), &RecordedSignals::default(), true, now);
        assert_eq!(
            step,
            BatchStep::LaunchReplacements(row.expected),
            "case {:?}: expected the launch to ask the group for {} instance(s) — the {} it was \
             declared with plus what the floor of {} makes it borrow for a batch of {}, under a \
             MaxSize of {} and a read reporting {} — got {step:?}",
            row.case,
            row.expected,
            row.desired,
            row.min_instances_in_service,
            row.batch,
            row.max_size,
            row.reported_capacity
        );
    }
}

/// RULE (the other half): while the group still HOLDS an instance the batch took out of
/// service, nothing is launched — the batch is between its two halves, which is the dip a
/// reader of the group sees.
#[test]
fn nothing_is_launched_while_the_group_still_holds_the_batch() {
    let now = SystemTime::now();
    for row in rows() {
        let update = replacement(&row, now);
        // Every instance of the earlier configuration, the batch's included, is still held.
        let held: Vec<String> = (0..row.desired)
            .map(|index| format!("i-old-{index}"))
            .collect();
        let step = update.next_step(&reported(&row, &held), &RecordedSignals::default(), true, now);
        assert_eq!(
            step,
            BatchStep::Hold,
            "case {:?}: expected the batch to hold while the group still serves it, got {step:?}",
            row.case
        );
    }
}
