// SPDX-License-Identifier: CC0-1.0

//! What ONE scaling activity records: the step it reports, the milestone that step is at,
//! and the placement of the instance it moved.
//!
//! # The rules this module implements
//!
//! `Activity$Cause` is "the reason the activity began"
//! (`smithy_query(query="doc",shape="Activity",member="Cause")`), and Amazon EC2 Auto
//! Scaling words it as a sequence of TIMESTAMPED clauses, each `At <instant> <what
//! happened>`: the clause of the request that asked for the change, and — where the group's
//! own convergence on its desired capacity is what moved the instance the activity is about
//! — the clause naming that step as well. So an activity states both when a caller asked
//! and when the group acted, rather than one sentence of this emulator's own.
//!
//! `Activity$Details` is "the details about the activity"
//! (`smithy_query(query="doc",shape="Activity",member="Details")`), and for an activity
//! about ONE instance Amazon EC2 Auto Scaling states there WHERE that instance is: a JSON
//! document naming its Availability Zone id, the subnet it was placed in and the name of
//! that Availability Zone, read from the placement the instance actually has rather than
//! from what the group asked for. So every activity this service records for an instance
//! carries that document, and one that is about the group itself carries none — there is
//! no one placement for it to report.
//!
//! `Activity$StatusCode` is a value of `ScalingActivityStatusCode` and `Activity$Progress`
//! is the percentage of the way through
//! (`smithy_query(query="shape",shape="ScalingActivityStatusCode")`). The pair an activity
//! that is still running reports is the MILESTONE of the transition it records, not one
//! in-flight pair for every transition: an instance that already exists and is being
//! brought back into service has reached a step the vocabulary has its own value for
//! ([`ActivityMilestone::PreInService`]), and a step a lifecycle hook is holding is at
//! another ([`ActivityMilestone::MidLifecycleAction`]) — neither of which a generic
//! in-flight reading distinguishes. An activity the clock has completed is `Successful` at
//! 100 whichever milestone it passed through
//! ([`super::AutoScalingState::materialize_due`]).

use super::*;

/// How Amazon EC2 Auto Scaling separates the clauses of one cause.
const CLAUSE_SEPARATOR: &str = "  ";

/// One clause of a cause: the instant it happened at, and what happened then.
///
/// THE ONE place a cause states an instant, so every clause of every cause this service
/// records reads the same way.
fn clause(at: SystemTime, sentence: &str) -> String {
    format!("At {} {sentence}", super::whole_seconds_text(at))
}

/// `Availability Zone ID` — the first member of the placement document, naming the id of
/// the zone the instance is in.
const DETAILS_AVAILABILITY_ZONE_ID: &str = "Availability Zone ID";

/// `Subnet ID` — the subnet the instance was placed in.
const DETAILS_SUBNET_ID: &str = "Subnet ID";

/// `Availability Zone` — the NAME of the zone the instance is in, the same zone the id
/// above identifies.
const DETAILS_AVAILABILITY_ZONE: &str = "Availability Zone";

/// The move a termination a CALLER NAMED states: the instance the request named went out
/// of service at that caller's request.
///
/// Reads as the `moved` clause of [`user_requested_instance_move_cause`], beside the
/// standby moves that word the same class ([`super::standby`]).
pub const TAKEN_OUT_OF_SERVICE: &str = "was taken out of service";

/// The `Activity$Cause` of the activity ONE instance a CALLER NAMED records: when the move
/// began, which instance moved, that a user asked for it and — when the group's desired
/// capacity moved with the instance — the capacities it moved between.
///
/// THE ONE wording of this class in this crate. An instance a REQUEST named and a capacity
/// change the group chose for itself are different activities: the second states the
/// difference the group was closing ([`InstanceLifecycle::convergence_sentence`]), while
/// this one states the instance and the move the caller asked for. A park a caller asked
/// for ([`super::standby`]) and a termination a caller asked for
/// ([`AutoScalingState::terminate_instances_in_group`]) are both of this class, so they
/// read the same way and differ only in the move each names.
///
/// The fixed text states that a user asked for the move and the direction the capacity went
/// with it; the variable parts are the instant, the instance id from the request and the
/// two capacities from the group's own state. `moved` is the move itself, in the past tense
/// the sentence reads in (`was moved to standby`, [`TAKEN_OUT_OF_SERVICE`]). A move that
/// left the group's capacity where it was states no capacity clause: there is no change for
/// it to name. The instant is stated by [`clause`], the one place a cause states one.
#[must_use]
pub fn user_requested_instance_move_cause(
    at: SystemTime,
    instance_id: &str,
    moved: &str,
    from: i32,
    to: i32,
) -> String {
    let asked = format!("instance {instance_id} {moved} in response to a user request");
    if from == to {
        return clause(at, &format!("{asked}."));
    }
    let direction = if to > from { "increasing" } else { "shrinking" };
    clause(
        at,
        &format!("{asked}, {direction} the capacity from {from} to {to}."),
    )
}

/// The milestone a scaling activity that is still running has reached.
///
/// WHICH milestone is a fact of the transition the activity records, so the door that
/// records one states it: the `StatusCode` and `Progress` a reader sees are read off this
/// rather than off "has it finished" alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActivityMilestone {
    /// The step has BEGUN and nothing of the move it makes has been made yet — the
    /// milestone a termination a caller asked for is at when the call that asked for it is
    /// answered: the instance is still running, and what has happened is that the group has
    /// taken the step on.
    Begun,
    /// The transition is under way and the service reports no finer step than that.
    InProgress,
    /// The instance exists and is on its way into service, but is not in service yet —
    /// where a return from `Standby` is while the instance is coming back.
    PreInService,
    /// The step is PAUSED at a lifecycle hook: what it is waiting on is the hold that hook
    /// has taken on the instance, not the transition itself.
    MidLifecycleAction,
}

impl ActivityMilestone {
    /// The `ScalingActivityStatusCode` this milestone is reported under.
    ///
    /// A step that has begun and one that is under way are both `InProgress`: the
    /// vocabulary has one value for a transition that has started and not finished, and what
    /// tells the two apart is the `Progress` each reports ([`Self::progress`]).
    #[must_use]
    pub fn status_code(self) -> &'static str {
        match self {
            Self::Begun | Self::InProgress => ACTIVITY_IN_PROGRESS,
            Self::PreInService => ACTIVITY_PRE_IN_SERVICE,
            Self::MidLifecycleAction => ACTIVITY_MID_LIFECYCLE_ACTION,
        }
    }

    /// The `Progress` reading reported at this milestone: how far through the transition
    /// the step it names is, which is a property of the milestone and not of the clock.
    ///
    /// A step that has only BEGUN is nothing of the way through, which is the reading the
    /// call that began it is answered with; a transition under way is reported half made; and
    /// a milestone that names a step already reached reads the part of the way that step is.
    #[must_use]
    pub fn progress(self) -> i32 {
        match self {
            Self::Begun => 0,
            Self::InProgress | Self::MidLifecycleAction => 50,
            Self::PreInService => 30,
        }
    }
}

/// One scaling activity to record: what the group set out to do, why, when, the milestone
/// the step is at, and the instance whose placement the activity reports.
#[derive(Debug)]
pub struct ActivityRecord<'a> {
    /// The group the activity belongs to.
    pub group_name: &'a str,
    /// That group's ARN, which the activity reports it by.
    pub group_arn: &'a str,
    /// `Activity$Description`: what the group set out to do.
    pub description: String,
    /// `Activity$Cause`: the reason the activity began.
    pub cause: String,
    /// `Activity$StartTime`.
    pub start_time: SystemTime,
    /// When the activity completes, or `None` for one that is already finished.
    pub completes_at: Option<SystemTime>,
    /// The milestone it is at while it runs.
    pub milestone: ActivityMilestone,
    /// The instance the activity is about, whose placement its `Details` reports; `None`
    /// for an activity about the group itself.
    pub instance_id: Option<&'a str>,
}

impl AutoScalingState {
    /// The `Activity$AutoScalingGroupState` of the group one activity belongs to: "The
    /// state of the Auto Scaling group, which is either InService or Deleted"
    /// (`smithy_query(query="doc",shape="Activity",member="AutoScalingGroupState")`).
    ///
    /// Read off whether the account still holds the group, so the two values are both
    /// reachable: an activity of a group that has since been deleted reports it deleted
    /// however the group stood when the activity was written. THE ONE reading of that
    /// state, for the one read that reports it ([`StoredActivity::to_activity`]).
    #[must_use]
    pub fn activity_group_state(&self, group_name: &str) -> &'static str {
        if self.groups.contains_key(group_name) {
            GROUP_STATE_IN_SERVICE
        } else {
            GROUP_STATE_DELETED
        }
    }

    /// The cause a capacity change records: when it was asked for, what asked for it, and
    /// the capacities it moved between.
    ///
    /// ONE clause, the whole cause of an activity the request itself is the step of (a park,
    /// a detach, a termination a caller named); the activity of an instance the group's own
    /// convergence then moved carries this clause and the convergence's own
    /// ([`Self::convergence_cause`]).
    pub fn capacity_change_cause(at: SystemTime, reason: &str, from: i32, to: i32) -> String {
        clause(
            at,
            &format!("{reason} changing the desired capacity from {from} to {to}."),
        )
    }

    /// The cause a change of the group's own CONSTRAINTS records: the bounds and the
    /// capacity the request left the group with, and the capacities the group moved between.
    ///
    /// A change stated as constraints names them, because what asked for the capacity is the
    /// new bounds rather than a capacity on its own — and then states the capacity the group
    /// moved between in the ONE wording every cause of this service states it in
    /// ([`Self::capacity_change_cause`]): the bounds are part of WHAT asked for the change,
    /// not a second way of wording the change itself.
    pub fn constraints_change_cause(
        at: SystemTime,
        reason: &str,
        bounds: (i32, i32, i32),
        from: i32,
        to: i32,
    ) -> String {
        let (min_size, max_size, desired_capacity) = bounds;
        Self::capacity_change_cause(
            at,
            &format!(
                "{reason} to min: {min_size}, max: {max_size}, desired: {desired_capacity}"
            ),
            from,
            to,
        )
    }

    /// The cause of an activity the request or the condition itself is the step of, where
    /// the group's capacity did not move: when the step was asked for, and what asked for
    /// it.
    ///
    /// ONE clause, like [`Self::capacity_change_cause`], and without the capacity clause
    /// that one carries: there is no change of capacity for it to name.
    pub fn reason_cause(at: SystemTime, reason: &str) -> String {
        clause(at, &format!("{reason}."))
    }

    /// The cause the activity of ONE instance the group's own convergence moved records:
    /// the clause of the request that changed the capacity, and then the clause of the step
    /// the convergence took to meet it.
    pub(crate) fn convergence_cause(
        requested: &str,
        kind: InstanceLifecycle,
        at: SystemTime,
        from: i32,
        to: i32,
    ) -> String {
        format!(
            "{requested}{CLAUSE_SEPARATOR}{}",
            clause(at, &kind.convergence_sentence(from, to))
        )
    }

    /// The cause the activity of ONE instance the group's own scale-in CHOSE records: the
    /// clauses of [`Self::convergence_cause`], and then the clause naming the instance that
    /// choice fell on.
    ///
    /// A scale-in does two things a scale-out does not have to: it closes the difference
    /// between the capacity the group holds and the capacity it wants, and it picks WHICH
    /// member pays for it ([`super::termination_policies::scale_in_selection`]). Both are
    /// reasons the activity began, so the cause states both — the convergence clause and then
    /// the selection clause — while a launch, which selects nothing, states the convergence
    /// clause alone. A termination a CALLER named selects nothing either: its own clause names
    /// the instance the request named ([`user_requested_instance_move_cause`]).
    ///
    /// The fixed text states that the instance was selected to be terminated; the variable
    /// parts are the instant and the instance id, read from the selection itself. The instant
    /// is stated by [`clause`], the one place a cause states one.
    pub(crate) fn scale_in_selection_cause(
        requested: &str,
        at: SystemTime,
        from: i32,
        to: i32,
        instance_id: &str,
    ) -> String {
        format!(
            "{}{CLAUSE_SEPARATOR}{}",
            Self::convergence_cause(requested, InstanceLifecycle::Terminated, at, from, to),
            clause(at, &format!("instance {instance_id} was selected for termination."))
        )
    }

    /// Append a scaling activity that finishes at `completes_at`, answering its id.
    ///
    /// `engine` is the shared engine the caller holds: the subnet the activity's `Details`
    /// names is the one the account's own Amazon EC2 store placed the instance in, read
    /// from there rather than guessed from the group's `VPCZoneIdentifier`.
    pub fn record_activity<Eng: Send + Sync + 'static>(
        &mut self,
        engine: &Eng,
        record: &ActivityRecord<'_>,
    ) -> String {
        let finished = record.completes_at.is_none();
        let status_code = if finished {
            ACTIVITY_SUCCESSFUL
        } else {
            record.milestone.status_code()
        };
        // Where the instance this activity moved actually is, when it is about one
        // instance: read while the activity is written, so what a later read reports is the
        // placement the step happened at.
        let details = record.instance_id.and_then(|instance_id| {
            self.instance_placement_details(engine, record.group_name, instance_id)
        });
        self.push_activity(StoredActivity {
            activity_id: String::new(),
            auto_scaling_group_name: record.group_name.to_string(),
            auto_scaling_group_arn: Some(record.group_arn.to_string()),
            description: Some(record.description.clone()),
            cause: record.cause.clone(),
            start_time: record.start_time,
            end_time: if finished {
                Some(record.start_time)
            } else {
                None
            },
            status_code: status_code.to_string(),
            // An activity that did not fail carries no status message.
            status_message: None,
            progress: if finished {
                100
            } else {
                record.milestone.progress()
            },
            details,
            completes_at: record.completes_at,
            // A step that is under way is going to complete: a step that turns out not to
            // have is settled with the terminal code it ends in instead
            // ([`AutoScalingState::settle_held_step`]).
            completes_as: None,
        })
    }

    /// The activities that REPORT the terminations the group is already making for the
    /// instances `instance_ids` names — one per named instance it is taking out of service,
    /// in request order.
    ///
    /// `TerminateInstanceInAutoScalingGroup`'s only output is the activity of the
    /// termination it was asked for, so a call naming an instance whose termination is
    /// already under way is answered with the step it found rather than with nothing: what
    /// the caller asked for is already happening, and the answer says so — the activity of
    /// that step, by the id it was recorded under, at the milestone a step that has begun is
    /// at ([`ActivityMilestone::Begun`]) and stating where the instance it is taking out of
    /// service is.
    ///
    /// NOTHING IS RECORDED for it: the activity log holds the steps the group TOOK, and this
    /// call took none — the termination was started by an earlier call, which recorded it —
    /// so a later read of the log reports exactly the activities it did before. What this
    /// answers is a report OF that step: it carries the step's own identity, and no reason of
    /// its own, because nothing newly asked for a change of the group. An instance whose step
    /// this log no longer holds is left out of the answer rather than reported under an
    /// activity id that names nothing.
    pub(crate) fn restated_termination_activities(
        &self,
        group_name: &str,
        instance_ids: &[String],
    ) -> Vec<StoredActivity> {
        let Some(group) = self.groups.get(group_name) else {
            return Vec::new();
        };
        let mut reported: Vec<StoredActivity> = Vec::new();
        // Each named instance ONCE, in request order, and only the ones this group is
        // taking out of service: an instance it is detaching is leaving by another move,
        // and a RETAINED one is not leaving at all until a termination takes it.
        for instance_id in instance_ids {
            let description = description_of(instance_id);
            if reported
                .iter()
                .any(|activity| activity.description.as_deref() == Some(description.as_str()))
            {
                continue;
            }
            let Some(instance) = group
                .instances
                .iter()
                .find(|instance| instance.instance_id == *instance_id)
            else {
                continue;
            };
            if !instance.lifecycle_state.starts_with(LIFECYCLE_TERMINATING)
                || instance.is_retained()
            {
                continue;
            }
            // The step this reports is the one the group has under way for that instance:
            // the activity of its termination, which an earlier call recorded. Its id, the
            // instant it started and the placement it states are that activity's own, so the
            // caller is handed the step itself rather than a second name for it — and an
            // instance this log holds no such step for is left out, because there is no
            // activity for the caller to follow.
            let Some(recorded) = self.activities.iter().rev().find(|activity| {
                activity.auto_scaling_group_name == group_name
                    && activity.description.as_deref() == Some(description.as_str())
                    && activity.end_time.is_none()
            }) else {
                continue;
            };
            reported.push(StoredActivity {
                activity_id: recorded.activity_id.clone(),
                auto_scaling_group_name: group_name.to_string(),
                auto_scaling_group_arn: Some(group.arn.clone()),
                description: Some(description),
                // Nothing newly asked for a change of the group: the step this reports was
                // asked for by the call that started it.
                cause: String::new(),
                start_time: recorded.start_time,
                // The step has not finished — it is what this answer reports as begun.
                end_time: None,
                status_code: ActivityMilestone::Begun.status_code().to_string(),
                status_message: None,
                progress: ActivityMilestone::Begun.progress(),
                // Where the instance it is taking out of service is, as the activity of that
                // step recorded it — read from the step's own record, so the placement this
                // answers and the placement a read of the log reports are one value.
                details: recorded.details.clone(),
                completes_at: None,
                completes_as: None,
            });
        }
        reported
    }

    /// Append a scaling activity that placed NOTHING: the capacity change asked for an
    /// instance that was not placed, so the group reports no instance for it and the
    /// activity it recorded says so instead of claiming a launch that never happened.
    ///
    /// `description` is what the activity set out to do and `status_message` is why it
    /// did not — the two the API reports apart
    /// ([`StoredActivity::to_activity`]); [`failed_launch_description`] builds the one
    /// from the other for a launch. `status_code` is the terminal code the reason ends the
    /// activity in ([`BlockedLaunch`]), so the one recorder serves both of the two the
    /// operation documents for a launch that placed nothing.
    ///
    /// `details` is the placement the activity reports, read by the caller: an activity
    /// about an instance states WHERE that instance is — or, for a launch that placed
    /// nothing, where the group would have placed it
    /// ([`AutoScalingState::group_placement_details`]) — and one about the group itself
    /// states none.
    #[allow(clippy::too_many_arguments)]
    pub fn record_failed_activity(
        &mut self,
        group_name: &str,
        group_arn: &str,
        description: String,
        status_message: String,
        status_code: &str,
        cause: String,
        start_time: SystemTime,
        details: Option<String>,
    ) -> String {
        self.push_activity(StoredActivity {
            activity_id: String::new(),
            auto_scaling_group_name: group_name.to_string(),
            auto_scaling_group_arn: Some(group_arn.to_string()),
            description: Some(description),
            cause,
            start_time,
            // Nothing is owed on a launch that placed nothing: it ended when it did.
            end_time: Some(start_time),
            status_code: status_code.to_string(),
            status_message: Some(status_message),
            progress: 100,
            details,
            completes_at: None,
            // Nothing is owed on it, so there is no later completion to state a code for.
            completes_as: None,
        })
    }

    /// Store one activity under a freshly minted id, keeping the log bounded, and answer
    /// that id.
    ///
    /// The ONE writer of [`Self::activities`], so the id every activity carries comes
    /// from one minter and the retention bound is applied in one place however the
    /// activity ended: `activity_id` on the way in is ignored.
    pub(super) fn push_activity(&mut self, activity: StoredActivity) -> String {
        let activity_id = self.mint_activity_id();
        self.activities.push(StoredActivity {
            activity_id: activity_id.clone(),
            ..activity
        });
        // Keep the activity log bounded: the oldest activity is the first to go.
        if self.activities.len() > MAX_RETAINED_ACTIVITIES {
            let excess = self.activities.len() - MAX_RETAINED_ACTIVITIES;
            self.activities.drain(..excess);
        }
        activity_id
    }

    /// The placement document an activity about `instance_id` reports in
    /// `Activity$Details`, or `None` when nothing about the instance's placement is known
    /// — in which case the member is left out rather than filled with a placeholder.
    ///
    /// THE ONE reading of an instance's placement for an activity, so the activity an
    /// operation answers with, the one a later read reports and the lifecycle event the
    /// same step publishes all name one place.
    pub(crate) fn instance_placement_details<Eng: Send + Sync + 'static>(
        &self,
        engine: &Eng,
        group_name: &str,
        instance_id: &str,
    ) -> Option<String> {
        let zone = self.instance_zone(group_name, instance_id);
        // A zone has a name AND an id ([`super::availability_zone_ids`]): the document
        // states both, so neither reader has to resolve the other.
        let zone_id = zone
            .as_deref()
            .and_then(super::availability_zone_ids::zone_id_of);
        let subnet_id = super::ec2_instances::subnet_of(engine, instance_id);
        placement_details(zone_id.as_deref(), subnet_id.as_deref(), zone.as_deref())
    }

    /// The placement document an activity about an instance the group did NOT place
    /// reports in `Activity$Details`: where the group WOULD have placed it, read off the
    /// group's own configuration, or `None` when the group states no placement at all.
    ///
    /// A launch that placed nothing has no instance to read a placement off, and the
    /// activity it records is still about one instance of the group: so it states the
    /// placement that launch was made for — the first subnet the group's
    /// `VPCZoneIdentifier` names and the Availability Zone that subnet is in, read from the
    /// account's own Amazon EC2 store ([`super::ec2_subnets::zones_of`]), falling back to
    /// the group's own first zone for a group that places by zone alone. Built by
    /// [`placement_details`], the one writer of that document, so a placed instance and an
    /// unplaced unit report their placement the same way.
    pub(crate) fn group_placement_details<Eng: Send + Sync + 'static>(
        &self,
        engine: &Eng,
        group_name: &str,
    ) -> Option<String> {
        let group = self.groups.get(group_name)?;
        let subnet_id = group
            .vpc_zone_identifier
            .as_deref()
            .and_then(|identifier| {
                super::ec2_subnets::subnet_ids(identifier).into_iter().next()
            });
        let subnet_zone = group.vpc_zone_identifier.as_deref().and_then(|identifier| {
            match super::ec2_subnets::zones_of(engine, &group.region, identifier) {
                super::ec2_subnets::ZoneResolution::Zones(zones) => zones.first().cloned(),
                super::ec2_subnets::ZoneResolution::UnknownSubnet(_) => None,
            }
        });
        let zone = subnet_zone.or_else(|| group.availability_zones.first().cloned());
        let zone_id = zone
            .as_deref()
            .and_then(super::availability_zone_ids::zone_id_of);
        placement_details(zone_id.as_deref(), subnet_id.as_deref(), zone.as_deref())
    }

    /// The Availability Zone the group's own record holds for one of its instances —
    /// whether the instance is a member of the group or of its warm pool, both of which
    /// are instances of the group.
    pub(crate) fn instance_zone(&self, group_name: &str, instance_id: &str) -> Option<String> {
        let group = self.groups.get(group_name)?;
        group
            .instances
            .iter()
            .chain(
                group
                    .warm_pool
                    .as_ref()
                    .into_iter()
                    .flat_map(|pool| pool.instances.iter()),
            )
            .find(|instance| instance.instance_id == instance_id)
            .map(|instance| instance.availability_zone.clone())
    }
}

/// What the activity of a termination of `instance_id` describes, through the ONE wording of
/// that step in this crate ([`InstanceLifecycle::description`]).
fn description_of(instance_id: &str) -> String {
    InstanceLifecycle::Terminated.description(instance_id)
}

/// The JSON placement document an activity about one instance carries: the members whose
/// value is known, under the keys Amazon EC2 Auto Scaling names them by and in the order
/// it writes them.
///
/// Written member by member rather than through a JSON object, whose members would come out
/// in the order their keys sort in: the document's order is the service's own.
fn placement_details(
    zone_id: Option<&str>,
    subnet_id: Option<&str>,
    zone: Option<&str>,
) -> Option<String> {
    let members: Vec<String> = [
        (DETAILS_AVAILABILITY_ZONE_ID, zone_id),
        (DETAILS_SUBNET_ID, subnet_id),
        (DETAILS_AVAILABILITY_ZONE, zone),
    ]
    .into_iter()
    .filter_map(|(key, value)| {
        value.map(|value| format!("{}:{}", json_text(key), json_text(value)))
    })
    .collect();
    (!members.is_empty()).then(|| format!("{{{}}}", members.join(",")))
}

/// One JSON string literal, escaped the way JSON escapes it.
fn json_text(value: &str) -> String {
    ::serde_json::Value::String(value.to_string()).to_string()
}
