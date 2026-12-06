// SPDX-License-Identifier: CC0-1.0

//! The REPORT PLAN side of this service's state: the plan `CreateReportPlan`
//! stores, and what every call that names a `ReportPlanName` resolves against.
//!
//! # The rules this module holds
//!
//! * a report plan is addressed by NAME — every report-plan call binds the name
//!   as its path label — and that name is unique to the account: the store is
//!   keyed by it, so the first create of a name stores the one plan that name
//!   has and any other create naming it is refused as already existing
//!   ([`report_plan_already_exists`]), which is what the model documents for
//!   `CreateReportPlan` ("If you call CreateReportPlan with a plan that already
//!   exists, you receive an AlreadyExistsException exception");
//! * a name the account holds no plan under is the not-found condition
//!   ([`report_plan_not_found`]), which every read of a plan answers;
//! * the plan body a create carries is stored as submitted, except for the
//!   members that carry a rule of their own — the delivery formats, which
//!   "default \[to\] CSV" where the request lists none, `NumberOfFrameworks`,
//!   which is "the number of frameworks a report covers" and so is counted from
//!   the frameworks the setting names, and the plan's report timing, which no
//!   create states and so takes this service's own schedule
//!   ([`stored_report_setting`], [`stored_report_timing`]) — and an optional
//!   member the create states nothing for and that carries no default — the
//!   setting's four scoping lists among them — stays UNSET rather than being
//!   stored as an empty list;
//! * a read reports the stored plan through a projection of that one record, so
//!   neither read can report anything the create did not store: the listing
//!   reports it as stored ([`ReportPlanRecord::reported`]), and the single-plan
//!   read additionally reports each of the setting's scoping lists as a list,
//!   empty where the plan states no entry, which is how AWS's own
//!   `DescribeReportPlan` serializes the setting
//!   ([`ReportPlanRecord::described`]);
//! * a report template or a delivery format outside the published values is
//!   refused before anything is stored ([`rejected_report_plan_body`]), and the
//!   refusal of a delivery format states the rejected format and the formats a
//!   report CAN be delivered in ([`invalid_report_format_message`]);
//! * the deployment of a stored plan is not finished the instant the create
//!   answers: a plan starts in the non-terminal status AWS reports for one and
//!   reaches [`REPORT_PLAN_DEPLOYMENT_STATUS_COMPLETED`] when the clock makes
//!   that due ([`ComAmazonawsBackupCryocontrollerusermanagerState::settle_report_plans`]);
//! * a stored plan is REWRITTEN by the update of its name: each body member the
//!   request names replaces the one the plan held, under the same rules the
//!   create applies to that member ([`rejected_report_plan_body`],
//!   [`stored_report_setting`], [`stored_report_delivery_channel`]), while a
//!   member the request does not name is left as it was — the name, the ARN and
//!   the creation instant are not members an update carries at all, so every
//!   later read still reports the ones the create minted; the rewritten plan
//!   re-enters [`REPORT_PLAN_DEPLOYMENT_STATUS_UPDATE_IN_PROGRESS`] and the same
//!   clock settles it, and a repeat of the update's own `IdempotencyToken` takes
//!   no action;
//! * a report plan is REMOVED by the delete of its name, whatever stage that
//!   plan's own deployment has reached — the model binds `DeleteReportPlan` as an
//!   `@idempotent` `DELETE` answering 200 with an empty body, and the only
//!   condition it refuses is a name the account holds no plan under — so every
//!   later read of the name is [`report_plan_not_found`].

use std::collections::BTreeMap;
use std::time::{Duration, SystemTime};

use super::ComAmazonawsBackupCryocontrollerusermanagerState;
use crate::ops::types::{
    AlreadyExistsException, InvalidParameterValueException, ReportDeliveryChannel, ReportPlan,
    ReportSetting, ReportTiming, ResourceNotFoundException,
};

/// The most report plans this emulator keeps.
///
/// An EMULATOR-CHOSEN ceiling, not an AWS quota, for the reason given on
/// [`super::MAX_VAULTS`]: the store is in memory and every request can add to
/// it. AWS caps the report plans an account may hold too, and answers the same
/// modelled `LimitExceededException` for a create past it.
pub const MAX_REPORT_PLANS: usize = 500;

/// The deployment statuses a report plan carries: "CREATE_IN_PROGRESS |
/// UPDATE_IN_PROGRESS | DELETE_IN_PROGRESS | COMPLETED" (model doc for
/// `ReportPlan$DeploymentStatus`). A create reports the first of them and the
/// clock moves it to the terminal one.
pub const REPORT_PLAN_DEPLOYMENT_STATUS_CREATE_IN_PROGRESS: &str = "CREATE_IN_PROGRESS";
pub const REPORT_PLAN_DEPLOYMENT_STATUS_UPDATE_IN_PROGRESS: &str = "UPDATE_IN_PROGRESS";
pub const REPORT_PLAN_DEPLOYMENT_STATUS_COMPLETED: &str = "COMPLETED";

/// How long after the call that starts it a report plan's deployment falls due,
/// so a caller reading the plan straight after the create still observes the
/// non-terminal status AWS reports for one. The same span this service gives a
/// framework's deployment ([`super::FRAMEWORK_SETTLE_AFTER`]), which is the
/// sibling Backup Audit Manager resource.
pub const REPORT_PLAN_SETTLE_AFTER: Duration = Duration::from_secs(3);

/// The report templates a report may be built from: "RESOURCE_COMPLIANCE_REPORT
/// | CONTROL_COMPLIANCE_REPORT | BACKUP_JOB_REPORT | COPY_JOB_REPORT |
/// RESTORE_JOB_REPORT | SCAN_JOB_REPORT" (model doc for
/// `ReportSetting$ReportTemplate`).
///
/// The member targets a plain string, so the framework refuses nothing for it
/// before a handler runs: the published list is named here instead, so no plan
/// is stored for a template that builds no report.
pub const REPORT_TEMPLATES: [&str; 6] = [
    "RESOURCE_COMPLIANCE_REPORT",
    "CONTROL_COMPLIANCE_REPORT",
    "BACKUP_JOB_REPORT",
    "COPY_JOB_REPORT",
    "RESTORE_JOB_REPORT",
    "SCAN_JOB_REPORT",
];

/// The formats a report is delivered in: "The format of your reports: CSV,
/// JSON, or both" (model doc for `ReportDeliveryChannel$Formats`), named here
/// for the reason given on [`REPORT_TEMPLATES`].
pub const REPORT_FORMATS: [&str; 2] = ["CSV", "JSON"];

/// The format a plan delivers in when its create lists none: "If not specified,
/// the default format is CSV" (model doc for the member).
pub const DEFAULT_REPORT_FORMAT: &str = "CSV";

/// How often the report of a plan runs, where the plan says nothing else: a
/// report is delivered once a day.
///
/// A report plan's create carries no member that states this or the start hour
/// below (`smithy_query` operation `CreateReportPlan` lists `ReportPlanName`,
/// `ReportPlanDescription`, `ReportDeliveryChannel`, `ReportSetting`,
/// `ReportPlanTags` and `IdempotencyToken`), so these are the values a stored
/// plan's timing takes and every read reports them from the plan
/// ([`ReportPlanRecord::report_timing`]).
pub const DEFAULT_REPORT_FREQUENCY_HOURS: i32 = 24;

/// The hour of the day, in UTC, a plan's report run starts at where the plan
/// says nothing else: the top of the day. Chosen for the reason given on
/// [`DEFAULT_REPORT_FREQUENCY_HOURS`] — no create states it.
pub const DEFAULT_REPORT_START_HOUR: i32 = 0;

/// The ARN of a report plan:
/// `arn:aws:backup:<region>:<account>:report-plan:<name>-<uniquifier>`.
///
/// A report plan is addressed by NAME, and the name alone is not unique over
/// time — a deleted plan's name can be taken again — so the ARN AWS mints for
/// one carries a uniquifier after the name, as a framework's does
/// ([`super::framework_arn`]); `uniquifier` is a value only this service mints
/// ([`ComAmazonawsBackupCryocontrollerusermanagerState::next_id`]).
pub fn report_plan_arn(region: &str, name: &str, uniquifier: &str) -> String {
    ::engine::emulator_arn(
        super::ARN_NAMESPACE,
        region,
        &format!("report-plan:{name}-{uniquifier}"),
    )
}

/// The sentence AWS states for "the report plan asked about is not one this
/// account holds": fixed text around the plan the call addressed and the account
/// it was made in, as the framework refusal in the same Backup Audit Manager
/// family states them ([`super::framework_not_found_message`]). The variable
/// parts are the name the request carried and the account this emulator
/// presents. No `Code`: this condition has no observed token.
pub fn report_plan_not_found_message(name: &str) -> String {
    format!(
        "Report plan {name} not found in account {}.",
        ::engine::emulator_account_id()
    )
}

/// The sentence AWS states for "this account already holds the report plan the
/// one being created would duplicate": fixed text naming the plan the create
/// asked for and the account it was made in, as the refusal above and the
/// framework's state them. No observed `Code`.
pub fn report_plan_already_exists_message(name: &str) -> String {
    format!(
        "Report plan with name {name} already exists in account {} .",
        ::engine::emulator_account_id()
    )
}

/// The sentence AWS states for "the report plan name the request carried is not a name a
/// report plan can have": fixed text that states the GRAMMAR the member is held to, with
/// the name the request carried as its one variable part.
///
/// The grammar it states is the member's own, as the model declares it — `ReportPlanName`
/// is `@length(min: 1, max: 256)` over `@pattern("^[a-zA-Z][_a-zA-Z0-9]*$")`
/// (`smithy_query(query="shape", shape="ReportPlanName")`) — so the sentence and the rule a
/// value is held to cannot drift apart. No `Code`: this condition has no observed token.
pub fn invalid_report_plan_name_message(name: &str) -> String {
    format!(
        "Invalid report plan name {name}. Report plan names must be between 1 and 256 \
         characters, start with a letter (A-Z and a-z), and consist only of letters, numbers \
         (0-9), and underscores (_). Type a valid report plan name."
    )
}

/// The modelled refusal for a report plan name outside that grammar, worded by
/// [`invalid_report_plan_name_message`] from the name the request carried.
///
/// The name is a VALUE of the request, so the refusal is the parameter-value class — the
/// same class every other value this service refuses takes.
#[must_use]
pub fn invalid_report_plan_name(name: &str) -> InvalidParameterValueException {
    InvalidParameterValueException {
        message: Some(invalid_report_plan_name_message(name)),
        ..Default::default()
    }
}

/// The modelled refusal for a report plan name this account does not hold,
/// worded by [`report_plan_not_found_message`] from the name the call addressed.
pub fn report_plan_not_found(name: &str) -> ResourceNotFoundException {
    ResourceNotFoundException {
        message: Some(report_plan_not_found_message(name)),
        ..Default::default()
    }
}

/// The modelled refusal for a create this account already holds the report plan
/// for, worded by [`report_plan_already_exists_message`] from the name the
/// request carried.
///
/// `Arn` and `CreatorRequestId` are left UNSET for the reason given on
/// [`super::vault_already_exists`].
pub fn report_plan_already_exists(name: &str) -> AlreadyExistsException {
    AlreadyExistsException {
        message: Some(report_plan_already_exists_message(name)),
        ..Default::default()
    }
}

/// Why the body a create or an update carries is not one a report plan can be
/// stored from, or `None` when it is one.
///
/// The ONE reading of a report plan body, so every operation that stores one
/// applies the same published rules and names the same member in its refusal:
/// the report template is one of [`REPORT_TEMPLATES`] and every delivery format
/// is one of [`REPORT_FORMATS`].
///
/// A rejected delivery format is worded by [`invalid_report_format_message`],
/// which states the offending value.
pub fn rejected_report_plan_body(
    report_setting: Option<&ReportSetting>,
    report_delivery_channel: Option<&ReportDeliveryChannel>,
) -> Option<InvalidParameterValueException> {
    if let Some(setting) = report_setting {
        if !REPORT_TEMPLATES.contains(&setting.report_template.as_str()) {
            return Some(super::rejected_parameter("ReportTemplate"));
        }
    }
    if let Some(channel) = report_delivery_channel {
        let formats = channel.formats.as_deref().unwrap_or_default();
        if let Some(rejected) = formats
            .iter()
            .find(|format| !REPORT_FORMATS.contains(&format.as_str()))
        {
            return Some(invalid_report_format(rejected));
        }
    }
    None
}

/// The sentence AWS states for "a format the request asked a report to be
/// delivered in is not one a report can be delivered in": fixed text around the
/// REJECTED format, then a clause naming the formats that are accepted — "The
/// format of your reports: CSV, JSON, or both" (model doc for
/// `ReportDeliveryChannel$Formats`, the published set [`REPORT_FORMATS`]) — so a
/// client learns from the message which value it sent was refused and what it
/// may send instead.
///
/// The one variable part is the offending entry, taken verbatim from the
/// request's list.
pub fn invalid_report_format_message(format: &str) -> String {
    format!(
        "Invalid delivery format {format}. Choose one or both of the valid formats, JSON and/or CSV."
    )
}

/// The modelled refusal for a delivery format outside the published set, worded
/// by [`invalid_report_format_message`] from the entry the request carried.
///
/// A VALUE of the request is refused, so this is the parameter-value class every
/// other refused value of this service takes: the class's own `Code` and the
/// rejected member's name in `Context` ([`super::rejected_parameter`]) stay as
/// they are, and only the sentence is this condition's own.
#[must_use]
pub fn invalid_report_format(format: &str) -> InvalidParameterValueException {
    InvalidParameterValueException {
        message: Some(invalid_report_format_message(format)),
        ..super::rejected_parameter("Formats")
    }
}

/// The delivery channel a stored plan carries: as submitted, with the formats
/// filled in where the request listed none — "If not specified, the default
/// format is CSV" (model doc for the member) — so a read of the plan reports the
/// format it will deliver in rather than nothing.
pub fn stored_report_delivery_channel(channel: ReportDeliveryChannel) -> ReportDeliveryChannel {
    let formats = match channel.formats {
        Some(formats) if !formats.is_empty() => formats,
        _ => vec![DEFAULT_REPORT_FORMAT.to_string()],
    };
    ReportDeliveryChannel {
        formats: Some(formats),
        ..channel
    }
}

/// The report setting a stored plan carries: as submitted, with
/// `NumberOfFrameworks` counted from the frameworks the setting names — it is
/// "the number of frameworks a report covers" (model doc for the member), so it
/// is derived from the stored `FrameworkArns` rather than taken from the
/// request, and the two can never disagree.
///
/// Each of the setting's four LIST members — the frameworks a report covers and
/// the accounts, organizational units and Regions it is scoped to (`smithy_query`
/// shape `ReportSetting`) — is OPTIONAL and carries no `@default`, so a request
/// that names none of them states no scoping at all: the member stays UNSET
/// here, rather than being stored as an empty list, so "this plan states no
/// scoping" and "this plan states an empty scope" stay distinguishable in the
/// store and in the listing that reports it as stored
/// ([`ReportPlanRecord::reported`]). A list the request DOES name is stored
/// exactly as submitted, the explicitly empty one included.
pub fn stored_report_setting(setting: ReportSetting) -> ReportSetting {
    // "The number of frameworks a report covers" — counted from the frameworks
    // the setting names, and 0 where it names no list at all, which is the
    // member's own `@default`.
    let number_of_frameworks = setting
        .framework_arns
        .as_ref()
        .map_or(0, |arns| i32::try_from(arns.len()).unwrap_or(i32::MAX));
    ReportSetting {
        number_of_frameworks,
        ..setting
    }
}

/// The report setting as the SINGLE-PLAN read reports it: every one of the four
/// scoping lists as a list — the entries the plan states, or the empty list
/// where it states none — which is how AWS's own `DescribeReportPlan` serializes
/// the setting of a plan created without them, while the listing reports the
/// setting as stored ([`ReportPlanRecord::reported`]).
///
/// Nothing is ADDED to the plan here: the scope a filled list reports is the
/// empty one, which is the scope a plan that states no entry has.
fn described_report_setting(setting: &ReportSetting) -> ReportSetting {
    ReportSetting {
        framework_arns: Some(setting.framework_arns.clone().unwrap_or_default()),
        accounts: Some(setting.accounts.clone().unwrap_or_default()),
        organization_units: Some(setting.organization_units.clone().unwrap_or_default()),
        regions: Some(setting.regions.clone().unwrap_or_default()),
        ..setting.clone()
    }
}

/// When the report of a stored plan runs: the schedule this service gives a plan
/// whose create states none, which is every plan (see
/// [`DEFAULT_REPORT_FREQUENCY_HOURS`]).
pub fn stored_report_timing() -> ReportTiming {
    ReportTiming {
        report_frequency_hours: Some(DEFAULT_REPORT_FREQUENCY_HOURS),
        report_start_hour: Some(DEFAULT_REPORT_START_HOUR),
    }
}

/// A report plan: what `CreateReportPlan` stores and `DescribeReportPlan`
/// reports.
///
/// The body is kept as the create submitted it (with the two members above
/// filled in), so a read reports what was stored rather than a value recomputed
/// per call; the instants only this service can know — when the plan was stored,
/// and when a report job of it last ran — are its own members.
#[derive(Debug, Clone)]
pub struct ReportPlanRecord {
    pub name: String,
    pub arn: String,
    pub description: Option<String>,
    pub report_setting: ReportSetting,
    pub report_delivery_channel: ReportDeliveryChannel,
    /// When this plan's report runs — the schedule the plan was stored with
    /// ([`stored_report_timing`]).
    pub report_timing: ReportTiming,
    pub creation_time: SystemTime,
    /// Where this plan's deployment has got to: one of the statuses on
    /// [`REPORT_PLAN_DEPLOYMENT_STATUS_CREATE_IN_PROGRESS`].
    pub deployment_status: String,
    /// When that deployment falls due — see [`REPORT_PLAN_SETTLE_AFTER`].
    pub settles_at: SystemTime,
    /// The `IdempotencyToken` of the create that stored this plan, if it carried
    /// one; a repeat of it replays this plan rather than storing a second.
    pub idempotency_token: Option<String>,
    /// The `IdempotencyToken` of the update that last WROTE this plan, if it
    /// carried one; a repeat of it takes no action and answers success, as the
    /// member's doc states. Kept apart from the create's token above, since the
    /// two name different calls and a create's token must not swallow an update.
    pub update_idempotency_token: Option<String>,
    pub tags: BTreeMap<String, String>,
    /// When a report job of this plan last attempted to run, and when one last
    /// ran successfully; `None` until one has.
    pub last_attempted_execution_time: Option<SystemTime>,
    pub last_successful_execution_time: Option<SystemTime>,
}

impl ReportPlanRecord {
    /// The plan as the SINGLE-PLAN read (`DescribeReportPlan`) reports it: the
    /// stored plan, with the setting's four scoping lists each reported as a
    /// list ([`described_report_setting`]).
    pub fn described(&self) -> ReportPlan {
        ReportPlan {
            report_setting: Some(described_report_setting(&self.report_setting)),
            ..self.reported()
        }
    }

    /// The plan as the LISTING reports it — the projection of a stored report
    /// plan, so a read can report nothing the create did not store: a member the
    /// create stated nothing for and that carries no default is absent from the
    /// body rather than reported as an empty list.
    pub fn reported(&self) -> ReportPlan {
        ReportPlan {
            report_plan_arn: Some(self.arn.clone()),
            report_plan_name: Some(self.name.clone()),
            report_plan_description: self.description.clone(),
            report_setting: Some(self.report_setting.clone()),
            report_delivery_channel: Some(self.report_delivery_channel.clone()),
            report_timing: Some(self.report_timing.clone()),
            deployment_status: Some(self.deployment_status.clone()),
            creation_time: Some(super::modelled_timestamp(self.creation_time)),
            last_attempted_execution_time: self
                .last_attempted_execution_time
                .map(super::modelled_timestamp),
            last_successful_execution_time: self
                .last_successful_execution_time
                .map(super::modelled_timestamp),
        }
    }

    /// Whether this plan's deployment has not finished yet, so the clock still
    /// owes it the terminal status.
    pub fn deployment_in_flight(&self) -> bool {
        self.deployment_status != REPORT_PLAN_DEPLOYMENT_STATUS_COMPLETED
    }
}

impl ComAmazonawsBackupCryocontrollerusermanagerState {
    /// Resolve the report plan a `ReportPlanName` addresses, or the modelled
    /// refusal for one this account does not hold.
    ///
    /// The ONE resolution step every call that names a report plan shares, so
    /// none of them can answer a different class or a different sentence for the
    /// same condition.
    pub fn report_plan(&self, name: &str) -> Result<&ReportPlanRecord, ResourceNotFoundException> {
        self.report_plans
            .get(name)
            .ok_or_else(|| report_plan_not_found(name))
    }

    /// The same resolution for a call that WRITES the report plan it names, so a
    /// read-modify-write of one plan resolves it exactly as a read does and the
    /// two cannot disagree about which names this account holds.
    pub fn report_plan_mut(
        &mut self,
        name: &str,
    ) -> Result<&mut ReportPlanRecord, ResourceNotFoundException> {
        self.report_plans
            .get_mut(name)
            .ok_or_else(|| report_plan_not_found(name))
    }

    /// The report plan an `IdempotencyToken` created, if this account still
    /// holds one: "Retrying a successful request with the same idempotency token
    /// results in a success message with no action taken" (model doc for the
    /// member), so a create that repeats a token answers with the plan it
    /// already made rather than making a second one.
    pub fn report_plan_by_idempotency_token(&self, token: &str) -> Option<&ReportPlanRecord> {
        self.report_plans
            .values()
            .find(|plan| plan.idempotency_token.as_deref() == Some(token))
    }

    /// Materialise the transition the clock has already made due for every
    /// report plan: the deployment a create or an update that reports a
    /// non-terminal status owes, which finishes as
    /// [`REPORT_PLAN_DEPLOYMENT_STATUS_COMPLETED`], and the runs of the report
    /// jobs of those plans. Like [`Self::settle_frameworks`] this is the only
    /// write a reporting operation performs — each plan was owed its deployment
    /// at its own `settles_at` whether or not anybody called.
    pub fn settle_report_plans(&mut self, now: SystemTime) {
        // The instants a plan reports about its own runs are owed by the REPORT
        // JOBS of it, so their clock is materialised first: a plan read then
        // reports the execution a job of it has already finished rather than
        // waiting for somebody to read that job
        // ([`ComAmazonawsBackupCryocontrollerusermanagerState::settle_report_jobs`]).
        self.settle_report_jobs(now);
        for plan in self.report_plans.values_mut() {
            if plan.deployment_in_flight() && now >= plan.settles_at {
                plan.deployment_status = REPORT_PLAN_DEPLOYMENT_STATUS_COMPLETED.to_string();
            }
        }
    }
}
