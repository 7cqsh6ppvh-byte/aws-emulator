// SPDX-License-Identifier: CC0-1.0

//! The message text QuickSight's conflict and not-found refusals carry.
//!
//! QuickSight identifies the resource a refusal is about the way the service itself
//! does, and every handler that refuses the same error class renders the same
//! template, so the wording a client reads does not depend on which operation it
//! called. These templates cover the resources this crate holds:
//!
//! * a resource addressed by an ARN (a data source, a data set, a theme, a dashboard or
//!   one of its versions) is named by
//!   that ARN — `"<Kind> <arn> already exists"` for a conflict and
//!   `"<Kind> <arn> is not found"` for a miss, neither ending in a period; a folder,
//!   whose miss the service words differently, is named by its ARN after a colon —
//!   `"Folder: <arn> not found"`. A resource that joins two others, such as a folder's
//!   membership, has no ARN of its own, so it is named by the ARNs of both — the
//!   member's first, then the folder's;
//! * a data set an INGESTION is addressed through belongs to QuickSight's refresh path,
//!   which names it by the identifier the request carried rather than by an ARN and calls
//!   it a prepared data source ([`prepared_data_source_not_found_message`]), so an
//!   ingestion call's miss on the data set reads differently from a data-set-keyed call's
//!   ([`data_set_not_found_message`]). An ingestion id that data set holds no record of is
//!   not a missing resource but a lookup key the refresh path has nothing under, so it is
//!   reported as that lookup rather than as a named resource
//!   ([`ingestion_no_record_message`]);
//! * a namespace is named by the name the request carried; the refusal a namespace WRITE
//!   reports closes with a clause naming the call that failed — its operation's verb, the
//!   namespace and the account — so a client can tell which call failed apart from a plain
//!   lookup miss, and a create refused by the status the namespace already holding the
//!   name is in states that status before it;
//! * a group or a user, which QuickSight's identity path serves, is named by its name
//!   together with the account it belongs to, and a refusal the account's own
//!   configuration causes is named by that account too — each of them closed by the
//!   labelled fields [`identity_scope_fields`] renders. Those fields are a locator
//!   addressing what the call named, so a refusal that has nothing else to say — a
//!   name the service holds no record of — is that locator alone, with no sentence
//!   before it.
//!
//! A refusal about an allowance names the resource whose allowance ran out, and
//! that resource is the parent the counted children hang on, not the child the
//! refused call named.
//!
//! The ARN is built from the serving region and the request's own path labels by
//! the builders beside these in [`crate::state`], so the resource a message names
//! is the resource the request addressed.

use std::fmt::Write as _;

use super::{data_set_arn, data_source_arn, dashboard_arn, dashboard_version_arn, folder_arn, ingestion_arn, theme_arn};

/// The resource kind a folder refusal names.
const FOLDER: &str = "Folder";

/// The resource kind a folder-membership refusal names: the asset held in the folder, as
/// the service's own `FolderMember` shape names it.
const MEMBER: &str = "Member";

/// The resource kind a theme refusal names, as the service's own `Theme` shape spells
/// it.
const THEME: &str = "Theme";

/// The resource kind a dashboard refusal names, as the service's own `Dashboard` shape
/// spells it.
const DASHBOARD: &str = "Dashboard";

/// The resource kind a data-source refusal names — one word, as the service's own
/// `DataSource` shape spells it, not the two words its documentation prose uses.
const DATA_SOURCE: &str = "DataSource";

/// The resource kind a data-set refusal names — one word, as the service's own
/// `DataSet` shape spells it, not the two words its documentation prose uses.
const DATA_SET: &str = "DataSet";

/// `"<kind> <arn> already exists"`: the conflict a create hits when the id it names
/// is already taken by a resource of that kind.
pub fn arn_exists_message(kind: &str, arn: &str) -> String {
    format!("{kind} {arn} already exists")
}

/// `"<kind> <arn> is not found"`: the miss any operation keyed on an absent resource
/// of that kind reports.
pub fn arn_not_found_message(kind: &str, arn: &str) -> String {
    format!("{kind} {arn} is not found")
}

/// The conflict `CreateFolder` reports for a `FolderId` the account already holds.
pub fn folder_exists_message(region: &str, aws_account_id: &str, folder_id: &str) -> String {
    arn_exists_message(FOLDER, &folder_arn(region, aws_account_id, folder_id))
}

/// The miss a folder operation reports for a `FolderId` the account holds no folder
/// under — the same text whether the call reads the folder or deletes it.
///
/// The folder path words its miss its own way: the resource kind, a colon, the ARN and
/// `" not found"` — not the `"<Kind> <arn> is not found"` the other ARN-addressed
/// resources report.
pub fn folder_not_found_message(region: &str, aws_account_id: &str, folder_id: &str) -> String {
    format!(
        "{FOLDER}: {} not found",
        folder_arn(region, aws_account_id, folder_id)
    )
}

/// The conflict `CreateFolderMembership` reports for an asset the folder already holds.
///
/// A membership has no address of its own — nothing names one but the two resources it
/// joins — so it is named by the member's own ARN, the address a member listing reports
/// it by, and then by the folder holding it.
pub fn folder_member_exists_message(member_arn: &str, folder_arn: &str) -> String {
    format!(
        "{} in {FOLDER} {folder_arn}",
        arn_exists_message(MEMBER, member_arn)
    )
}

/// The miss a folder-membership operation reports for an asset the folder does not hold:
/// the member named the same way the conflict above names it.
pub fn folder_member_not_found_message(member_arn: &str, folder_arn: &str) -> String {
    format!(
        "{} in {FOLDER} {folder_arn}",
        arn_not_found_message(MEMBER, member_arn)
    )
}

/// The miss a data-source operation reports for a `DataSourceId` the account holds
/// no data source under — the same text whether the call reads, updates or deletes.
pub fn data_source_not_found_message(
    region: &str,
    aws_account_id: &str,
    data_source_id: &str,
) -> String {
    arn_not_found_message(
        DATA_SOURCE,
        &data_source_arn(region, aws_account_id, data_source_id),
    )
}

/// The miss a theme operation reports for a `ThemeId` the account holds no theme
/// under — the same text whether the call reads the theme, addresses one of its
/// aliases, or reads or writes its permissions.
pub fn theme_not_found_message(region: &str, aws_account_id: &str, theme_id: &str) -> String {
    arn_not_found_message(THEME, &theme_arn(region, aws_account_id, theme_id))
}

/// The miss a data-set operation reports for a `DataSetId` the account holds no data
/// set under — the same text whether the call reads, deletes, reads or writes the
/// data set's permissions, or addresses a refresh schedule through it.
pub fn data_set_not_found_message(region: &str, aws_account_id: &str, data_set_id: &str) -> String {
    arn_not_found_message(DATA_SET, &data_set_arn(region, aws_account_id, data_set_id))
}

/// The conflict `CreateDashboard` reports for a `DashboardId` the account already holds.
pub fn dashboard_exists_message(region: &str, aws_account_id: &str, dashboard_id: &str) -> String {
    arn_exists_message(
        DASHBOARD,
        &dashboard_arn(region, aws_account_id, dashboard_id),
    )
}

/// The miss a dashboard operation reports for a `DashboardId` the account holds no
/// dashboard under — the same text whether the call reads the dashboard, its definition or
/// its permissions, or deletes it.
pub fn dashboard_not_found_message(
    region: &str,
    aws_account_id: &str,
    dashboard_id: &str,
) -> String {
    arn_not_found_message(
        DASHBOARD,
        &dashboard_arn(region, aws_account_id, dashboard_id),
    )
}

/// The miss a dashboard read reports for a version the dashboard does not hold.
///
/// A dashboard version has an ARN of its own — the dashboard's with the version number
/// under it — so the refusal names the version the request selected by that ARN, the same
/// way a miss on the dashboard itself names the dashboard.
pub fn dashboard_version_not_found_message(
    region: &str,
    aws_account_id: &str,
    dashboard_id: &str,
    version_number: i64,
) -> String {
    arn_not_found_message(
        DASHBOARD,
        &dashboard_version_arn(region, aws_account_id, dashboard_id, version_number),
    )
}

/// The miss a dashboard read reports for an alias the dashboard does not hold.
///
/// The only alias names a dashboard answers to are the service's own keywords, so any
/// other name selects no version: the refusal names the dashboard by its ARN and the alias
/// the request asked for.
pub fn dashboard_alias_not_found_message(
    region: &str,
    aws_account_id: &str,
    dashboard_id: &str,
    alias_name: &str,
) -> String {
    format!(
        "{DASHBOARD} {} has no alias {alias_name}",
        dashboard_arn(region, aws_account_id, dashboard_id)
    )
}

/// The refusal a data-set write reports for a physical table naming a data source
/// whose connection test failed: the data source by the ARN the request carried, and
/// the status that data source is in now. No trailing period.
pub fn data_source_status_message(data_source_arn: &str, status: &str) -> String {
    format!("{DATA_SOURCE} {data_source_arn} is in status {status}")
}

/// The resource kind an ingestion message names, as the service's own `Ingestion` shape
/// spells it.
const INGESTION: &str = "Ingestion";

/// The resource kind the ingestion path names a data set by: the data set prepared for
/// SPICE that an ingestion refreshes, spelled the way QuickSight's refresh subsystem
/// spells it — the same noun its refresh-schedule allowance reports
/// ([`refresh_schedule_limit_message`]), capitalised here because it leads the sentence.
const PREPARED_DATA_SOURCE: &str = "PreparedDataSource";

/// The miss an ingestion operation reports for a `DataSetId` the account holds no data
/// set under — the same text whether the call starts an ingestion, reads one or cancels
/// one.
///
/// The ingestion path words this miss its own way, and words it about its own resource:
/// the data set is reported as the prepared data source the refresh would have loaded,
/// named by the identifier the request's path label carried rather than by an ARN built
/// around it, and the sentence ends in a period — unlike the
/// `"<Kind> <arn> is not found"` a data-set-keyed call reports
/// ([`data_set_not_found_message`]). Nothing in it is read off the service's state or its
/// own identity, so no region and no account rendering reaches the caller.
pub fn prepared_data_source_not_found_message(data_set_id: &str) -> String {
    format!("{PREPARED_DATA_SOURCE} {data_set_id} is not found.")
}

/// The conflict `CreateIngestion` reports for an `IngestionId` the data set already
/// holds an ingestion under.
pub fn ingestion_exists_message(
    region: &str,
    aws_account_id: &str,
    data_set_id: &str,
    ingestion_id: &str,
) -> String {
    arn_exists_message(
        INGESTION,
        &ingestion_arn(region, aws_account_id, data_set_id, ingestion_id),
    )
}

/// The miss an ingestion operation reports for an `IngestionId` the data set holds no
/// ingestion under — the same text whether the call reads the ingestion or cancels it.
///
/// This is not a miss on a resource the caller addressed: the data set the ingestion
/// hangs on resolved, and only the refresh RUN the call named has no record. The refresh
/// path words that as a lookup in its own record keeping — the fixed text
/// `"No record with datasetId "` and `" and ingestionId "` — and names both halves of the
/// lookup key by the identifiers the request's path labels carried, so nothing of the
/// emulator's own region or account rendering, and no ARN built around them, reaches the
/// caller.
pub fn ingestion_no_record_message(data_set_id: &str, ingestion_id: &str) -> String {
    format!("No record with datasetId {data_set_id} and ingestionId {ingestion_id}")
}

/// The refusal a cancel reports for an ingestion that has already reached a terminal
/// status: the ingestion by its own ARN, and the status it is in now — the same
/// template a data-set write renders for a data source whose status forbids the call
/// ([`data_source_status_message`]). No trailing period.
pub fn ingestion_status_message(ingestion_arn: &str, status: &str) -> String {
    format!("{INGESTION} {ingestion_arn} is in status {status}")
}

/// The resource kind an asset-bundle-export-job refusal names, as the service's own
/// `AssetBundleExportJobSummary` shape names the job.
const ASSET_BUNDLE_EXPORT_JOB: &str = "AssetBundleExportJob";

/// The refusal `StartAssetBundleExportJob` reports for a `ResourceArns` entry that
/// addresses nothing it could export: the member the ARN travelled in, the rule it broke,
/// and the ARN exactly as the request sent it.
///
/// The rule is the one the member states — every entry names a resource of the account the
/// export reads from — so the sentence names that account rather than the resource the ARN
/// would have addressed: an ARN outside the grammar addresses no resource to name.
pub fn asset_bundle_resource_arn_message(aws_account_id: &str, arn: &str) -> String {
    format!(
        "Invalid ResourceArns. Each ARN must address a resource of account {aws_account_id} \
         that an Asset Bundle export job supports: {arn}"
    )
}

/// The conflict `StartAssetBundleExportJob` reports for an `AssetBundleExportJobId` the
/// account already has a job running under.
///
/// What forbids the start is the status that job is in — the model documents the id as
/// unique only while the job runs — so the sentence is the one every refusal another
/// resource's state causes renders ([`data_source_status_message`]): the resource kind, the
/// job's own ARN, and the status it is in now.
pub fn asset_bundle_export_job_running_message(job_arn: &str, status: &str) -> String {
    format!("{ASSET_BUNDLE_EXPORT_JOB} {job_arn} is in status {status}")
}

/// The allowance `StartAssetBundleExportJob` reports once an account is already running
/// every export job it may run at once.
///
/// The exhausted resource is the ACCOUNT the jobs run in, so the sentence carries the
/// allowance and that account. No trailing period.
pub fn asset_bundle_export_job_limit_message(aws_account_id: &str, max: usize) -> String {
    format!(
        "Reached max limit of {max} concurrent asset bundle export jobs for account \
         {aws_account_id}"
    )
}

/// The conflict `StartAssetBundleImportJob` reports for an `AssetBundleImportJobId` the
/// account already has a job running under.
///
/// What forbids the start is the status that job is in — the model documents the id as
/// unique only while the job runs — so the sentence names that job by its own ARN and states
/// the status it is in now, each in a labelled parenthesis. QuickSight words this refusal
/// about an asset bundle JOB rather than about the kind of job it is, and the words it uses
/// are "Existing export job" whichever of the two a client started, so that is the text the
/// client reads. No trailing period.
pub fn asset_bundle_import_job_running_message(job_arn: &str, status: &str) -> String {
    format!("Existing export job (ARN: {job_arn}) running (JobStatus: {status})")
}

/// The allowance `StartAssetBundleImportJob` reports once an account is already running
/// every import job it may run at once, worded as the export's own allowance is.
pub fn asset_bundle_import_job_limit_message(aws_account_id: &str, max: usize) -> String {
    format!(
        "Reached max limit of {max} concurrent asset bundle import jobs for account \
         {aws_account_id}"
    )
}

/// The refusal `StartAssetBundleImportJob` reports for an `AssetBundleImportSource` that
/// names no file to import.
///
/// The member documents two ways to provide the file — the zip's bytes in `Body`, or the
/// `S3Uri` of an object holding it — and a source that states neither names nothing to
/// import, so the sentence names the member and the rule it broke, the way every refusal of
/// a member's own rule in this service is worded ([`asset_bundle_resource_arn_message`]).
pub fn asset_bundle_import_source_message() -> String {
    "Invalid AssetBundleImportSource. Exactly one of Body and S3Uri must name the asset \
     bundle file to import"
        .to_string()
}

/// The refusal QuickSight reports for an identifier whose value lies outside the grammar
/// the model declares for it: the member the request carried the value in, as the model
/// spells that member, and the value exactly as the request sent it.
///
/// ONE sentence for both halves of such a grammar — the characters the identifier admits
/// and the length it may reach — because the service states one refusal for the member
/// rather than one per bound, and the caller fixes the value from this text alone. The
/// value is the only variable part beside the member name, and it is the request's own:
/// nothing about it is read from the service's state.
pub fn invalid_identifier_message(member: &str, value: &str) -> String {
    format!(
        "Invalid {member}. Check if it contains invalid characters or exceeds length limit: \
         {value}"
    )
}

/// The sentence a refresh of a data set that is not held in SPICE is refused with.
///
/// A refresh loads a data set's rows into SPICE — the service calls a data set held
/// there accelerated — so a data set that is not held in SPICE has nothing to refresh,
/// and the refusal says exactly that and then labels the data set it declined to
/// refresh: two sentences ending in periods, followed by the `datasetId: ` label and
/// the data set's own ARN. The ARN is the only variable part: the import mode the data
/// set happens to be in names an internal token the service does not surface here.
pub fn data_set_not_accelerated_message(data_set_arn: &str) -> String {
    format!("{DATA_SET} is not accelerated. Will not refresh. datasetId: {data_set_arn}")
}

/// The per-data-set allowance `CreateIngestion` reports once a data set has had every
/// manual refresh its account's edition allows in a 24-hour period.
///
/// The exhausted resource is the data set being refreshed, so the sentence carries the
/// allowance, the edition it belongs to and that data set's ARN. No trailing period.
pub fn manual_refresh_limit_message(
    region: &str,
    aws_account_id: &str,
    data_set_id: &str,
    edition: &str,
    max: usize,
) -> String {
    format!(
        "Reached max limit of {max} manual refreshes in a 24-hour period for {edition} edition \
         dataSet {}",
        data_set_arn(region, aws_account_id, data_set_id)
    )
}

/// The per-data-set ceiling `CreateRefreshSchedule` reports once a data set already
/// holds every refresh schedule it may hold.
///
/// The exhausted resource is the data set the schedules refresh, so the sentence
/// carries the allowance and that data set's ARN — QuickSight's refresh path calls a
/// data set it prepares for SPICE a prepared data source — rather than the schedule
/// the refused call named. No trailing period.
pub fn refresh_schedule_limit_message(
    region: &str,
    aws_account_id: &str,
    data_set_id: &str,
    max: usize,
) -> String {
    format!(
        "Reached max limit of {max} refresh schedules for preparedDataSource {}",
        data_set_arn(region, aws_account_id, data_set_id)
    )
}

/// The miss a refresh-schedule operation reports for a `ScheduleId` the data set holds
/// no schedule under — the same text whether the call reads the schedule or deletes it.
///
/// A refresh schedule is a child addressed through the data set it refreshes and
/// `ExceptionResourceType` has no member naming one, so the refusal names it by the id the
/// call carried rather than by a resource kind and an ARN.
pub fn refresh_schedule_not_found_message(schedule_id: &str) -> String {
    format!("Refresh schedule with ID {schedule_id} not found.")
}

/// The labelled fields QuickSight's identity path closes a refusal with: the account
/// the call addressed, then one field per part of the address naming what inside that
/// account the refusal is about, ending in a period and a space.
///
/// The sentence before them already ends in its own punctuation, so these fields follow
/// it directly — the caller joins the two with no separator of its own — and a refusal
/// with no sentence of its own is these fields alone.
fn identity_scope_fields(aws_account_id: &str, fields: &[(&str, &str)]) -> String {
    let mut rendered = format!("AWS account id: {aws_account_id}");
    for (label, value) in fields {
        // Writing into a `String` cannot fail.
        let _ = write!(rendered, ", {label}: {value}");
    }
    rendered.push_str(". ");
    rendered
}

/// The conflict `CreateGroup` reports for a group name its namespace already holds.
///
/// QuickSight's identity path names the group rather than an ARN, and reports the
/// account it belongs to and the group name as labelled fields after the sentence,
/// which ends in a period and a space.
pub fn group_exists_message(group_name: &str, aws_account_id: &str) -> String {
    format!(
        "Group {group_name} already exists. {}",
        identity_scope_fields(aws_account_id, &[("groupName", group_name)])
    )
}

/// The miss a group operation reports for a `GroupName` the namespace holds no group
/// under — the same text whether the call reads the group, deletes it or addresses one
/// of its members through it.
///
/// A group is reached by its name inside a namespace of an account, so the refusal states
/// that no group of that name exists at that address — the three labels the call
/// presented, which it can report whether or not a group was ever held there — and then
/// closes with the identity path's labelled fields.
pub fn group_not_found_message(aws_account_id: &str, namespace: &str, group_name: &str) -> String {
    format!(
        "Group {group_name} does not exist in the namespace {namespace} of account \
         {aws_account_id}. {}",
        identity_scope_fields(aws_account_id, &[("groupName", group_name)])
    )
}

/// The miss a group-membership read reports for a member the group does not hold: the
/// identity path's locator alone, with no sentence before it.
///
/// Nothing is said to have stopped existing, because nothing is known to have existed —
/// the same reading [`user_not_found_message`] makes of a user name: the only thing the
/// service can report is the address the call asked about, which for a membership is the
/// account, the namespace, the group and the member the call named.
pub fn group_membership_not_found_message(
    aws_account_id: &str,
    namespace: &str,
    group_name: &str,
    member_name: &str,
) -> String {
    identity_scope_fields(
        aws_account_id,
        &[
            ("Namespace", namespace),
            ("groupName", group_name),
            ("memberName", member_name),
        ],
    )
}

/// The miss a role-membership delete reports for a group the role does not hold: the
/// identity path's locator alone, with no sentence before it.
///
/// A role membership is held under the role it belongs to with the group's name under it,
/// and nothing is known to have existed at that address, so — as for a group's members
/// ([`group_membership_not_found_message`]) — the only thing the service can report is the
/// address the call asked about: the account, the namespace, the role and the member it
/// named.
pub fn role_membership_not_found_message(
    aws_account_id: &str,
    namespace: &str,
    role: &str,
    member_name: &str,
) -> String {
    identity_scope_fields(
        aws_account_id,
        &[
            ("Namespace", namespace),
            ("Role", role),
            ("memberName", member_name),
        ],
    )
}

/// The refusal every role-membership call on an account whose QuickSight identities are
/// not managed by QuickSight itself reports: one fixed sentence, ending in a period and a
/// single space.
///
/// What forbids the call is a fact about the ACCOUNT rather than the address the call
/// named or the caller's permissions, and the service states only that fact: the whole
/// message is this sentence, with nothing taken from the request and nothing read off
/// stored state — no account id, no namespace, no role, and not the account's identity
/// store either. Every role-membership handler carries it, so a client telling this
/// refusal from a plain permissions denial reads the same text whichever of them it
/// called.
pub const ROLE_MEMBERSHIP_NOT_AUTHORIZED_MESSAGE: &str =
    "Operation is disabled for identities managed by QuickSight. ";

/// The clause a namespace write closes its refusal with: the call that failed, named by
/// the verb of the operation, the namespace it addressed and the account it addressed it
/// in — both as the request carried them — ending in a period and a space.
///
/// The reason the write failed is a sentence of its own before this clause, carrying
/// whatever punctuation it ends in, and the two are joined by a single space.
fn namespace_operation_failure(verb: &str, namespace: &str, aws_account_id: &str) -> String {
    format!("Failed to {verb} namespace {namespace} for account {aws_account_id}. ")
}

/// The verb the clause of a refused `CreateNamespace` names its call by.
const CREATE: &str = "create";

/// The verb the clause of a refused `DeleteNamespace` names its call by.
const DELETE: &str = "delete";

/// The conflict `CreateNamespace` reports for a `Namespace` the account already holds.
///
/// What forbids the create is the status the namespace holding that name is in, so the
/// sentence states that status — whichever `NamespaceStatus` the existing namespace
/// reports as of this call, not a constant — and the clause after it names the create
/// that failed ([`namespace_operation_failure`]).
pub fn namespace_exists_message(status: &str, namespace: &str, aws_account_id: &str) -> String {
    format!(
        "Cannot create a namespace when status is {status}. {}",
        namespace_operation_failure(CREATE, namespace, aws_account_id)
    )
}

/// The miss any operation keyed on a namespace the account holds no record of reports:
/// the namespace by the name the request carried. No trailing period.
///
/// This is the reason a namespace lookup fails, so it is also the sentence a namespace
/// write puts before the clause naming the call that failed
/// ([`namespace_delete_not_found_message`]).
pub fn namespace_not_found_message(namespace: &str) -> String {
    format!("Namespace {namespace} not found")
}

/// The miss `DeleteNamespace` reports for a `Namespace` the account holds no record of:
/// the lookup's own reason, then the clause naming the delete that failed — so the
/// namespace is named twice and the message ends in a period and a space.
pub fn namespace_delete_not_found_message(namespace: &str, aws_account_id: &str) -> String {
    format!(
        "{} {}",
        namespace_not_found_message(namespace),
        namespace_operation_failure(DELETE, namespace, aws_account_id)
    )
}

/// The refusal a registration of an identity type the addressed account's
/// authentication method holds no identity store for reports.
///
/// What forbids the registration is a fact about the ACCOUNT — the authentication
/// method its QuickSight subscription chose — so the sentence names that account and the
/// identity type it may not create users of, spelled the way QuickSight writes that
/// type's name in prose rather than as the enum member
/// (`IdentityType`, [`super::IDENTITY_TYPE_QUICKSIGHT_NAME`]). The identity path's
/// labelled fields then report the account again and the namespace the registration
/// addressed.
pub fn identity_type_not_authorized_message(
    aws_account_id: &str,
    namespace: &str,
    identity_type_name: &str,
) -> String {
    format!(
        "Account {aws_account_id} is not authorized to create {identity_type_name} \
         IdentityType user.{}",
        identity_scope_fields(aws_account_id, &[("Namespace", namespace)])
    )
}

/// The conflict `RegisterUser` reports for a user name its namespace already holds.
///
/// A user is a resource of the same identity path a group is, so it is named the same
/// way: the user name in the sentence, then the account it belongs to and that name as
/// labelled fields, ending in a period and a space.
pub fn user_exists_message(user_name: &str, aws_account_id: &str) -> String {
    format!(
        "User {user_name} already exists. {}",
        identity_scope_fields(aws_account_id, &[("userName", user_name)])
    )
}

/// The labelled fields a refusal about a user closes with: the account, the namespace
/// the user lives in and the name it is known by there.
///
/// Those three are exactly the path labels a user operation addresses its user with, so
/// the fields locate the user the request named and nothing in them comes from stored
/// state — a miss can report the address even when it holds no record of it.
fn user_scope_fields(aws_account_id: &str, namespace: &str, user_name: &str) -> String {
    identity_scope_fields(
        aws_account_id,
        &[("Namespace", namespace), ("Username", user_name)],
    )
}

/// The miss a user operation reports for a `UserName` the namespace holds no record of
/// at all: the locator alone, with no sentence before it.
///
/// Nothing is said to have stopped existing, because nothing is known to have existed:
/// the only thing the service can report is the address the call asked about.
pub fn user_not_found_message(aws_account_id: &str, namespace: &str, user_name: &str) -> String {
    user_scope_fields(aws_account_id, namespace, user_name)
}

/// The miss a user operation reports for a `UserName` whose user this service deleted:
/// the existence sentence about that user, then the locator directly after it.
///
/// A deletion is something the service knows happened, so the refusal states it — which
/// is what tells a caller a user it once held is gone apart from a name that never named
/// a user ([`user_not_found_message`]).
pub fn deleted_user_not_found_message(
    aws_account_id: &str,
    namespace: &str,
    user_name: &str,
) -> String {
    format!(
        "User {user_name} does not exist.{}",
        user_scope_fields(aws_account_id, namespace, user_name)
    )
}
