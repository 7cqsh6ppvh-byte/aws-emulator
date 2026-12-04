// SPDX-License-Identifier: CC0-1.0

//! The resource grouping recommendation TASK: what
//! `StartResourceGroupingRecommendationTask` starts and
//! `DescribeResourceGroupingRecommendationTask` reports about it.
//!
//! A task belongs to ONE application. It is started with that application's
//! `appArn` ("Starts grouping recommendation task",
//! `StartResourceGroupingRecommendationTask`), it is addressed by the `groupingId`
//! the start MINTED, and it is read back under the application it was started for —
//! `DescribeResourceGroupingRecommendationTask` takes the `appArn` as well as the
//! `groupingId`, so a handle minted for one application is never answered under
//! another. A task of an application this service holds none of cannot exist, and a
//! task is forgotten with the application it belongs to.
//!
//! The task's STATUS is the clock's, exactly as for an application assessment
//! ([`super::ASSESSMENT_SPAN`]) and a metrics export
//! ([`super::metrics_export::METRICS_EXPORT_SPAN`]): the task reaches its terminal
//! status one [`GROUPING_TASK_SPAN`] after the call that started it, whether or not
//! anybody asks, so a caller reading the task straight after starting it still sees
//! the non-terminal status, and a read never has to write to move a task on.
//!
//! ONE task runs per application at a time: while an application's newest task has
//! not finished, a further start answers THAT task — the grouping it asked for is
//! already being computed — and a start once it has finished mints a new task, which
//! becomes the one the application's grouping reads are about. The finished tasks
//! stay addressable by their own `groupingId` while this emulator remembers them
//! ([`MAX_GROUPING_TASKS_PER_APP`]).
//!
//! What a task PRODUCES — the grouping recommendations
//! `ListResourceGroupingRecommendations` reports — is computed when the task is
//! started and frozen on it ([`super::resource_groupings`]), so a read of them
//! analyses nothing and a later edit of the application's template cannot change
//! what a finished analysis recommended.

use std::time::{Duration, SystemTime};

/// How long a resource grouping recommendation task started by
/// `StartResourceGroupingRecommendationTask` takes to finish.
///
/// CHOSEN, not a documented AWS duration: a real task's duration depends on how many
/// of the application's resources it groups. It is never zero, so a caller that reads
/// the task straight after starting it still sees the non-terminal status, exactly as
/// for [`super::ASSESSMENT_SPAN`].
pub const GROUPING_TASK_SPAN: Duration = Duration::from_secs(3);

/// The `ResourcesGroupingRecGenStatusType` value a task that has not finished yet
/// reports — the non-terminal status `StartResourceGroupingRecommendationTask`
/// answers with (one of [`crate::ops::types::RESOURCES_GROUPING_REC_GEN_STATUS_TYPE_VALUES`],
/// the enum the model gives `StartResourceGroupingRecommendationTaskResponse$status`).
pub const GROUPING_TASK_STATUS_PENDING: &str = "Pending";

/// The `ResourcesGroupingRecGenStatusType` value a finished task reports — the
/// terminal status a read finds once [`GROUPING_TASK_SPAN`] has elapsed.
pub const GROUPING_TASK_STATUS_SUCCESS: &str = "Success";

/// The most resource grouping recommendation tasks this emulator remembers for ONE
/// application, oldest evicted first.
///
/// A MEMORY BOUND, not an AWS quota: `StartResourceGroupingRecommendationTask` is
/// reachable by any caller and records one task per call once the previous one has
/// finished, so without a ceiling a start loop grows the process until the host is
/// out of memory. Evicting the oldest rather than refusing the call is what keeps the
/// CURRENT task of an application always readable, exactly as for
/// [`super::MAX_RESOLUTIONS_PER_APP_VERSION`]; a task this emulator has forgotten is
/// reported as the modelled 404 by `DescribeResourceGroupingRecommendationTask`.
/// Enforced in
/// [`super::ComAmazonawsResiliencehubAwsresiliencehubState::start_grouping_task`],
/// the only writer.
pub const MAX_GROUPING_TASKS_PER_APP: usize = 50;

/// The `resourceType` a refusal about one of these tasks names: the task, as the
/// model's own operations name it.
pub const GROUPING_TASK_RESOURCE_TYPE: &str = "ResourceGroupingRecommendationTask";

/// One resource grouping recommendation task of one application.
///
/// The STATUS is not stored: it is derived from the clock in [`Self::status_at`], so
/// a read never has to write to move a task on and two readers at the same instant
/// cannot disagree about it.
#[derive(Debug, Clone)]
pub struct GroupingRecommendationTask {
    /// The server-generated `groupingId` this task is addressed by — minted by
    /// [`mint_grouping_id`], never derived from the request.
    pub grouping_id: String,
    /// The application this task groups the resources of.
    pub app_arn: String,
    /// When this task finishes: the instant the clock owes its move from the
    /// non-terminal status to the terminal one, whether or not anybody asks.
    pub completes_at: SystemTime,
    /// What this task's analysis of the application produced: the groupings it
    /// recommends, computed from the application's resources as they stood when it
    /// was started ([`super::resource_groupings`]) and reported by
    /// `ListResourceGroupingRecommendations` once the task has finished.
    ///
    /// Each recommendation carries the decision taken about it, so this is also
    /// where an accepted or rejected recommendation's status lives.
    pub recommendations: Vec<crate::ops::types::GroupingRecommendation>,
}

impl GroupingRecommendationTask {
    /// A task of `app_arn` started at `now`, finishing one [`GROUPING_TASK_SPAN`]
    /// later, recommending `recommendations`.
    #[must_use]
    pub fn started_at(
        app_arn: String,
        now: SystemTime,
        recommendations: Vec<crate::ops::types::GroupingRecommendation>,
    ) -> Self {
        Self {
            grouping_id: mint_grouping_id(),
            app_arn,
            completes_at: now + GROUPING_TASK_SPAN,
            recommendations,
        }
    }

    /// This task's `ResourcesGroupingRecGenStatusType` at `now`:
    /// [`GROUPING_TASK_STATUS_PENDING`] until the clock reaches
    /// [`Self::completes_at`], and [`GROUPING_TASK_STATUS_SUCCESS`] from then on.
    #[must_use]
    pub fn status_at(&self, now: SystemTime) -> &'static str {
        if self.has_finished_at(now) {
            GROUPING_TASK_STATUS_SUCCESS
        } else {
            GROUPING_TASK_STATUS_PENDING
        }
    }

    /// Whether the clock has reached this task's end — what decides whether a
    /// further start answers this task or mints a new one.
    #[must_use]
    pub fn has_finished_at(&self, now: SystemTime) -> bool {
        now >= self.completes_at
    }
}

impl super::ComAmazonawsResiliencehubAwsresiliencehubState {
    /// Start a task of `app_arn` at `now`, remember it as that application's newest,
    /// and hand back a copy of it.
    ///
    /// The task's ANALYSIS runs here, over the application's app version as it
    /// stands ([`super::resource_groupings::recommended_groupings`]): what the task
    /// recommends is settled when it starts, and the clock is what decides when a
    /// read may report it.
    ///
    /// Enforces [`MAX_GROUPING_TASKS_PER_APP`] by forgetting the application's
    /// oldest remembered task, so the newest — the one the application's grouping
    /// reads are about — is always there.
    ///
    /// A task started once the previous one has ended also DROPS what every earlier
    /// task recommended, keeping only the previous task's: a read reports the newest
    /// FINISHED task's recommendations, so no earlier task's can ever be read again,
    /// while each set is as large as the application's template
    /// ([`super::MAX_RESOURCES_PER_APP_VERSION`] resources). That is a memory bound,
    /// not an AWS behaviour, and it changes no answer: the task itself stays
    /// addressable, exactly as before, by its own `groupingId`.
    pub fn start_grouping_task(
        &mut self,
        app_arn: &str,
        now: SystemTime,
    ) -> GroupingRecommendationTask {
        // The recommendations are the analysis's OUTPUT, so they come into being with
        // the task and carry the instant it finishes as their creation time: that is
        // the instant the analysis produced them.
        let recommendations = super::resource_groupings::recommended_groupings(
            self.app_version(app_arn, super::DRAFT_APP_VERSION),
            now + GROUPING_TASK_SPAN,
        );
        let task =
            GroupingRecommendationTask::started_at(app_arn.to_string(), now, recommendations);
        let tasks = self.grouping_tasks.entry(app_arn.to_string()).or_default();
        let unreadable = tasks.len().saturating_sub(1);
        for superseded in tasks.iter_mut().take(unreadable) {
            superseded.recommendations = Vec::new();
        }
        tasks.push_back(task.clone());
        while tasks.len() > MAX_GROUPING_TASKS_PER_APP {
            tasks.pop_front();
        }
        task
    }

    /// The grouping recommendations of `app_arn` at `now`: the ones produced by its
    /// newest task that has FINISHED.
    ///
    /// A task that is still running has produced nothing yet, so what an application
    /// has is what its last completed analysis recommended — and an application no
    /// task has finished for has none, which is an empty list rather than a missing
    /// application.
    #[must_use]
    pub fn grouping_recommendations_of(
        &self,
        app_arn: &str,
        now: SystemTime,
    ) -> &[crate::ops::types::GroupingRecommendation] {
        self.grouping_tasks
            .get(app_arn)
            .and_then(|tasks| {
                tasks
                    .iter()
                    .rev()
                    .find(|task| task.has_finished_at(now))
                    .map(|task| task.recommendations.as_slice())
            })
            .unwrap_or_default()
    }

    /// The grouping recommendations of EVERY application this service holds at `now`,
    /// each with the `appArn` whose analysis produced it and its POSITION in that
    /// application's own list — what a listing that names no application reports.
    /// Ordered by `appArn`, then by that position, so one listing's pages are cut out
    /// of one order.
    #[must_use]
    pub fn all_grouping_recommendations(
        &self,
        now: SystemTime,
    ) -> Vec<(&str, usize, &crate::ops::types::GroupingRecommendation)> {
        let mut app_arns: Vec<&str> = self.grouping_tasks.keys().map(String::as_str).collect();
        app_arns.sort_unstable();
        app_arns
            .into_iter()
            .flat_map(|app_arn| {
                self.grouping_recommendations_of(app_arn, now)
                    .iter()
                    .enumerate()
                    .map(move |(position, recommendation)| (app_arn, position, recommendation))
            })
            .collect()
    }

    /// The NEWEST task of `app_arn` — the one a read that names no `groupingId` is
    /// about, and the one a further start is weighed against.
    #[must_use]
    pub fn current_grouping_task(&self, app_arn: &str) -> Option<&GroupingRecommendationTask> {
        self.grouping_tasks
            .get(app_arn)
            .and_then(|tasks| tasks.back())
    }

    /// The task `grouping_id` addresses WITHIN `app_arn`, while it is remembered: a
    /// handle minted for another application addresses no task of this one.
    #[must_use]
    pub fn grouping_task(
        &self,
        app_arn: &str,
        grouping_id: &str,
    ) -> Option<&GroupingRecommendationTask> {
        self.grouping_tasks
            .get(app_arn)
            .and_then(|tasks| tasks.iter().find(|task| task.grouping_id == grouping_id))
    }

    /// The same task, for writing.
    pub fn grouping_task_mut(
        &mut self,
        app_arn: &str,
        grouping_id: &str,
    ) -> Option<&mut GroupingRecommendationTask> {
        self.grouping_tasks
            .get_mut(app_arn)
            .and_then(|tasks| tasks.iter_mut().find(|task| task.grouping_id == grouping_id))
    }

    /// How many tasks of `app_arn` are remembered — what
    /// [`MAX_GROUPING_TASKS_PER_APP`] bounds.
    #[must_use]
    pub fn grouping_task_count_of(&self, app_arn: &str) -> usize {
        self.grouping_tasks
            .get(app_arn)
            .map_or(0, std::collections::VecDeque::len)
    }

    /// Forget every grouping task of `app_arn` — called by `DeleteApp`, because a
    /// task belongs to its application and cannot outlive it.
    pub fn forget_grouping_tasks_of(&mut self, app_arn: &str) {
        self.grouping_tasks.remove(app_arn);
    }
}

/// The handle one grouping recommendation task is addressed by, minted when that
/// task is STARTED.
///
/// A task is not a resource: it carries no ARN, and the model constrains the members
/// that carry it (`StartResourceGroupingRecommendationTaskResponse$groupingId` and
/// `DescribeResourceGroupingRecommendationTaskRequest$groupingId` both target
/// `String255`) by LENGTH alone. So this is a HANDLE, and what it has to be is
/// opaque: a fresh version-4 UUID from the operating system's random source, carrying
/// nothing the request supplied, no minting instant and no ordering a client could
/// read another task's handle out of, and unique — 122 random bits — within a run and
/// across a restart.
#[must_use]
pub fn mint_grouping_id() -> String {
    ::uuid::Uuid::new_v4().hyphenated().to_string()
}

/// The `ResourceNotFoundException` message for a `groupingId` this service never
/// minted for the application the request named, or has forgotten: Resilience Hub
/// states that the handle is not one of its own and names it, exactly as it does for
/// a metrics export handle ([`super::metrics_export::metrics_export_not_found_message`]).
#[must_use]
pub fn grouping_task_not_found_message(grouping_id: &str) -> String {
    format!("Invalid groupingId {grouping_id}")
}

/// The `ResourceNotFoundException` message for a read of an application's grouping
/// recommendation task where no task has been started for it yet: the application
/// resolved, so the refusal names the entity that did not — the task — and the
/// application it was looked for in, which is what tells a client the remedy is to
/// start a task.
#[must_use]
pub fn no_grouping_task_message(app_arn: &str) -> String {
    format!("Resource grouping recommendation task not found for appArn {app_arn}")
}
