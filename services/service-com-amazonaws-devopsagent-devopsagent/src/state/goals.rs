// SPDX-License-Identifier: CC0-1.0

//! The goal plane of one agent space: what a goal this service holds is, the goal
//! an agent space is created with, and the one place a stored goal is rendered into
//! the modelled `Goal`.
//!
//! No operation of this service's modelled surface CREATES a goal — the model
//! declares `ListGoals` and `UpdateGoal` and nothing that mints one — so the goals
//! a space holds are the ones the SERVICE creates for it: an agent space is created
//! holding its on-call report goal ([`GoalRecord::oncall_report`]), which is the
//! goal `GoalType$ONCALL_REPORT` names ("goal related to on-call reporting
//! activities", `smithy_query(query="shape", shape="GoalType")`). A goal is held on
//! the record of the space it belongs to, so it is reachable only through that
//! space and deleting the space takes its goals with it.

use std::time::SystemTime;

use super::{is_goal_id, to_date_time};
use crate::ops::types::{Goal, GoalContent, GoalSchedule};

/// The `GoalStatus` values, from the model's enum (`smithy_query(query="shape",
/// shape="GoalStatus")`): a goal is `ACTIVE` while it is "being evaluated according
/// to schedule", `PAUSED` while "evaluations are temporarily paused" and `COMPLETE`
/// once it "has been marked as completed".
pub const GOAL_STATUS_ACTIVE: &str = "ACTIVE";
pub const GOAL_STATUS_PAUSED: &str = "PAUSED";
pub const GOAL_STATUS_COMPLETE: &str = "COMPLETE";

/// The `GoalType` values, from the model's enum (`smithy_query(query="shape",
/// shape="GoalType")`): a goal defined by the customer, and the service's own
/// on-call reporting goal — which is also `Goal$goalType`'s `@default`.
pub const GOAL_TYPE_CUSTOMER_DEFINED: &str = "CUSTOMER_DEFINED";
pub const GOAL_TYPE_ONCALL_REPORT: &str = "ONCALL_REPORT";

/// The `SchedulerState` values, from the model's enum (`smithy_query(query="shape",
/// shape="SchedulerState")`): an enabled schedule "will trigger goal evaluations"
/// and a disabled one "will not".
pub const SCHEDULE_STATE_ENABLED: &str = "ENABLED";
pub const SCHEDULE_STATE_DISABLED: &str = "DISABLED";

/// The version a goal the service has just created carries.
///
/// `Goal$version` is the resource's "version number for optimistic locking", so the
/// first stored revision of a goal is 1 and a change to it mints the next one.
pub const INITIAL_GOAL_VERSION: i32 = 1;

/// The title of the on-call report goal an agent space is created with.
///
/// CHOSEN, like the two texts below it: the goal is the service's own, so the model
/// states nothing about the words it is described in. They name what the goal is —
/// the periodic on-call report of this agent space — so a client reading the goal
/// back sees what the schedule beside it evaluates.
pub const ONCALL_REPORT_GOAL_TITLE: &str = "On-call report";

/// The description of the on-call report goal; see [`ONCALL_REPORT_GOAL_TITLE`].
pub const ONCALL_REPORT_GOAL_DESCRIPTION: &str =
    "Report on the operational activity of this agent space over the period just ended.";

/// The objectives of the on-call report goal; see [`ONCALL_REPORT_GOAL_TITLE`].
pub const ONCALL_REPORT_GOAL_OBJECTIVES: &str = "Summarise the incidents, alarms and \
     deployments of the period, and name the follow-up each one needs.";

/// The schedule expression the on-call report goal is evaluated on: once a week.
///
/// CHOSEN: the model states no schedule for the goal it reports, and
/// `GoalSchedule$expression` is "schedule expression (e.g., 'rate(7 days)')" — so
/// the weekly report keeps the form the member's own documentation carries.
pub const ONCALL_REPORT_SCHEDULE_EXPRESSION: &str = "rate(7 days)";

/// One persisted goal of an agent space: what it asks for, what state it is in, and
/// the schedule its evaluations run on.
///
/// The schedule is held as the modelled `GoalSchedule` the goal reports — "allows
/// to schedule the goal to run periodically, as well as disable a goal temporarily"
/// (`Goal$evaluationSchedule`) — and absent for a goal that is not evaluated on one
/// at all.
#[derive(Debug, Clone)]
pub struct GoalRecord {
    pub goal_id: String,
    pub title: String,
    /// `GoalContent$description`: "a detailed description of the goal".
    pub description: String,
    /// `GoalContent$objectives`: "the objectives to be achieved for this goal".
    pub objectives: String,
    /// One of [`GOAL_STATUS_ACTIVE`] / [`GOAL_STATUS_PAUSED`] /
    /// [`GOAL_STATUS_COMPLETE`].
    pub status: String,
    /// One of [`GOAL_TYPE_ONCALL_REPORT`] / [`GOAL_TYPE_CUSTOMER_DEFINED`].
    pub goal_type: String,
    pub created_at: SystemTime,
    pub updated_at: SystemTime,
    /// When this goal was last evaluated, absent until it has been.
    pub last_evaluated_at: Option<SystemTime>,
    /// The most recent task this goal produced, and the most recent successful one;
    /// absent until it has produced one.
    pub last_task_id: Option<String>,
    pub last_successful_task_id: Option<String>,
    /// The revision this goal is at; [`INITIAL_GOAL_VERSION`] for a goal nothing has
    /// changed yet.
    pub version: i32,
    /// The schedule this goal's evaluations run on, when it runs on one.
    pub evaluation_schedule: Option<GoalSchedule>,
}

impl GoalRecord {
    /// The on-call report goal an agent space is created holding.
    ///
    /// Created ACTIVE with its schedule ENABLED — a goal "active and being evaluated
    /// according to schedule" — at the first revision, and evaluated weekly
    /// ([`ONCALL_REPORT_SCHEDULE_EXPRESSION`]). Nothing of the create request reaches
    /// it: this goal is the service's own, so every space's is the same goal
    /// apart from the identifier minted for it.
    pub fn oncall_report(goal_id: String, now: SystemTime) -> Self {
        Self {
            goal_id,
            title: ONCALL_REPORT_GOAL_TITLE.to_string(),
            description: ONCALL_REPORT_GOAL_DESCRIPTION.to_string(),
            objectives: ONCALL_REPORT_GOAL_OBJECTIVES.to_string(),
            status: GOAL_STATUS_ACTIVE.to_string(),
            goal_type: GOAL_TYPE_ONCALL_REPORT.to_string(),
            created_at: now,
            updated_at: now,
            // A goal has been evaluated, and has produced a task, only once its
            // schedule has fired: a goal the service has just created has neither.
            last_evaluated_at: None,
            last_task_id: None,
            last_successful_task_id: None,
            version: INITIAL_GOAL_VERSION,
            evaluation_schedule: Some(GoalSchedule {
                state: SCHEDULE_STATE_ENABLED.to_string(),
                expression: Some(ONCALL_REPORT_SCHEDULE_EXPRESSION.to_string()),
            }),
        }
    }

    /// Apply the schedule state `state` to this goal, at the instant `now`.
    ///
    /// `GoalScheduleInput` carries the schedule's state and nothing else, so an
    /// update names the state the goal's evaluations run under and leaves the
    /// expression they run on as it stands; a goal that was evaluated on no schedule
    /// at all comes to be evaluated on one in that state, with no expression of its
    /// own.
    ///
    /// Every accepted update moves the goal to its next revision: `Goal$version` is
    /// the goal's "version number for optimistic locking", so the revision a caller
    /// read is not the one the next write is applied over, and `updatedAt` is the
    /// instant this write happened.
    pub fn apply_schedule_state(&mut self, state: &str, now: SystemTime) {
        match &mut self.evaluation_schedule {
            Some(schedule) => schedule.state = state.to_string(),
            None => {
                self.evaluation_schedule = Some(GoalSchedule {
                    state: state.to_string(),
                    expression: None,
                })
            }
        }
        self.updated_at = now;
        self.version = self.version.saturating_add(1);
    }

    /// The modelled `Goal` for this record, in the agent space `agent_space_arn`
    /// names.
    ///
    /// The one place a stored goal becomes the wire shape, so every operation that
    /// reports one reports the same goal.
    pub fn to_api(&self, agent_space_arn: &str) -> Goal {
        Goal {
            agent_space_arn: agent_space_arn.to_string(),
            goal_id: self.goal_id.clone(),
            title: self.title.clone(),
            content: GoalContent {
                description: self.description.clone(),
                objectives: self.objectives.clone(),
            },
            status: self.status.clone(),
            goal_type: self.goal_type.clone(),
            created_at: to_date_time(self.created_at),
            updated_at: to_date_time(self.updated_at),
            last_evaluated_at: self.last_evaluated_at.map(to_date_time),
            last_task_id: self.last_task_id.clone(),
            last_successful_task_id: self.last_successful_task_id.clone(),
            version: self.version,
            evaluation_schedule: self.evaluation_schedule.clone(),
        }
    }
}

/// The refusal message an operation addressed to the GOAL ITSELF answers with when
/// the `goalId` it was given is well formed but names no goal in the agent space the
/// caller reached.
///
/// A not-found refusal is worded after the resource the operation resolved: this one
/// resolved the goal and names it by the identifier the request carried, taken
/// verbatim from the request — "Goal <goalId> not found", with no parent clause,
/// because the space is already known to the caller.
///
/// The trigger plane resolves a goal only to reach the schedule the Trigger IS, and
/// words its own missing-resource refusal differently: see
/// [`super::goal_not_found_message`].
pub fn goal_resource_not_found_message(goal_id: &str) -> String {
    format!("Goal {goal_id} not found")
}

/// The goal a pagination token this service issued over one agent space's goals
/// resumes after, or `None` when the token is not one it issued.
///
/// A cursor in that listing names a goal by the identifier that names it, which is a
/// goal identifier ([`is_goal_id`]), so a token that decodes to anything else is
/// rejected rather than read as a resume point past every stored goal.
pub fn decode_goal_token(token: &str) -> Option<String> {
    let body = token.strip_prefix(super::PAGE_TOKEN_PREFIX)?;
    let cursor = String::from_utf8(hex::decode(body).ok()?).ok()?;
    is_goal_id(&cursor).then_some(cursor)
}
