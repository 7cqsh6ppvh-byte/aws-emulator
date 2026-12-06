// SPDX-License-Identifier: CC0-1.0

//! What a caller-supplied CloudWatch Logs LOG GROUP NAME has to be.
//!
//! Several emulated services take a log group name as an input member and then WRITE
//! into that group — an access-log subscription, a delivery destination, a job's log
//! configuration. The value is therefore an instruction to create or write a log group,
//! so it has to be a name CloudWatch Logs can actually hold: the empty string, a name
//! past CloudWatch's ceiling, and a name carrying a character outside the published set
//! each name no group anything could ever be written to.
//!
//! CloudWatch Logs publishes one rule for every such name — 1 to
//! [`MAX_LOG_GROUP_NAME_CHARS`] characters, each of them a letter, a digit or one of the
//! characters [`log_group_name_requirement`] lists — and the services that bind such a
//! member typically declare it as a bare string with no `@length` or `@pattern`, so the
//! framework's constraint walk cannot refuse any of it. The rule lives here, once, so no
//! two services disagree about which names CloudWatch Logs holds; each service keeps only
//! the envelope its own API refuses with (the status, the error shape and which member the
//! refusal is keyed by).
//!
//! Beside the NAME, this module holds the three things a service that WRITES into a group
//! needs: the reading of a log group's own ARN, which is how a caller names the destination
//! it is pointing a service at ([`log_group_of_arn`]), whether CloudWatch Logs holds the
//! group a destination names at all ([`log_group_is_absent`]), and the vended-logs write
//! itself ([`delivered`]) — the one path a service delivering records on the account's
//! behalf puts them in the group through.
//!
//! The write comes in the two forms a destination comes in. A group the delivering service
//! publishes under its OWN name (an API Gateway stage's execution log group) is one it
//! provisions, so [`delivered`] creates it; a destination the service was merely POINTED AT
//! (a stage's access-log `destinationArn`) is a group of the account's, so
//! [`delivered_into_held_group`] writes into the group CloudWatch Logs already holds and
//! creates none — a destination that is not there loses the records and stays absent.
//!
//! A destination of the second kind is also GRANTED to the delivery before anything is
//! written into it ([`delivery_grant_written`], withdrawn by [`delivery_grant_removed`]): the
//! group's own resource policy is what admits [`LOG_DELIVERY_SERVICE_PRINCIPAL`], so the
//! grant is the observable half of a logging configuration being in force, and it lives here
//! for the same reason the write does — one template, scoped to one account and one Region,
//! rather than one per delivering service.
//!
//! A group of the first kind is PUBLISHED rather than merely written to, so it exists from the
//! moment the configuration that turns its log on is accepted, before any record is written
//! into it: [`provisioned`] is that creation on its own, and a client reads such a group — or
//! attaches a retention policy or a subscription filter to it — without waiting for the first
//! delivery.
//!
//! Whichever form it takes, the write goes in through CloudWatch Logs' OWN ingest path
//! (`PutLogEvents`) rather than into that service's store: a delivered record is an
//! ingestion into the destination group, so it is subject to every consumer that group is
//! configured with — its metric filters, its subscription filters, its data protection
//! policy, the Insights rules collecting from it and its own ingestion metrics — exactly as
//! a record a client put there is. A deliverer whose records already carry the instants they
//! report delivers them at those instants ([`delivered_stamped_over`]).
//!
//! `service-com-amazonaws-mediapackage-mediapackage` still carries its own copy of this
//! reading (`state::is_log_group_name`), inlined before this module existed and pinned by
//! that service's own refusal suite; it is to be MIGRATED onto this one rather than copied
//! again, exactly as the claim-rule copies this crate lists are. The same holds for the two
//! copies of the EXISTENCE reading [`log_group_is_absent`] now states: `log_group_is_absent`
//! in `service-com-amazonaws-ivschat-amazoninteractivevideoservicechat/src/state/log_destinations.rs`
//! and the variant in
//! `service-com-amazonaws-cognitoidentityprovider-awscognitoidentityproviderservice/src/ops/set_log_delivery_configuration/log_destinations.rs`,
//! each to be migrated in the change that owns its service — and for the two copies of the
//! BATCH SPLIT [`delivered_stamped_over`] now states, in
//! `service-com-amazonaws-rum-rum/src/state/cw_log_delivery.rs` and
//! `service-com-amazonaws-fis-faultinjectionsimulator/src/state/experiment_logs.rs`, each of
//! which splits its own delivery against its own copy of `PutLogEvents`' published bounds.
//! Nothing new should restate any of it — call this module.

/// The shortest log group name CloudWatch Logs holds — so the empty string names no group.
pub const MIN_LOG_GROUP_NAME_CHARS: usize = 1;

/// The longest log group name CloudWatch Logs holds; see [`MIN_LOG_GROUP_NAME_CHARS`].
///
/// This is the ceiling of the service that WOULD hold the group, not any one emulated
/// service's generic string bound: a longer name is one CloudWatch Logs would never
/// accept, whatever memory it would occupy in a store here.
pub const MAX_LOG_GROUP_NAME_CHARS: usize = 512;

/// The non-alphanumeric characters a log group name may carry, as a refusal names them.
const LOG_GROUP_PUNCTUATION_CHARACTERS: &str = ". - _ / #";

/// Whether `c` is a character a CloudWatch Logs log group name may carry.
///
/// CloudWatch Logs' published set: letters, digits and the characters
/// [`LOG_GROUP_PUNCTUATION_CHARACTERS`] names. The letters-and-digits half is ASCII-ONLY
/// — unlike AWS's tagging restrictions, which say "Unicode letters, digits" — because the
/// log-group rule publishes its set as `a-z`, `A-Z` and `0-9`, so an accented or
/// non-Latin name is not one CloudWatch Logs holds.
///
/// Private: a caller judges a whole NAME ([`is_log_group_name`]), which is the unit the
/// rule is about; nothing outside this module needs the per-character half.
fn is_log_group_name_character(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '/' | '#')
}

/// Whether `value` is a name CloudWatch Logs can hold: between
/// [`MIN_LOG_GROUP_NAME_CHARS`] and [`MAX_LOG_GROUP_NAME_CHARS`] characters, every one of
/// them a letter, a digit or one of the characters
/// [`log_group_name_requirement`] lists.
///
/// The length is counted in CHARACTERS, not bytes, so a name is judged by what the caller
/// wrote rather than by how it happened to encode.
pub fn is_log_group_name(value: &str) -> bool {
    let length = value.chars().count();
    (MIN_LOG_GROUP_NAME_CHARS..=MAX_LOG_GROUP_NAME_CHARS).contains(&length)
        && value.chars().all(is_log_group_name_character)
}

/// The requirement a refused log group name failed: the member's WHOLE accepted domain, in
/// one sentence, so a name refused for its length and one refused for a character it
/// carries are answered with the same rule.
///
/// Built here rather than written at each call site, so the sentence and the bounds it
/// states cannot disagree and a suite asserting it reads the rule's own words.
pub fn log_group_name_requirement() -> String {
    format!(
        "must be {MIN_LOG_GROUP_NAME_CHARS} to {MAX_LOG_GROUP_NAME_CHARS} characters of \
         letters, numbers and `{LOG_GROUP_PUNCTUATION_CHARACTERS}`"
    )
}

/// The log group name prefix CloudWatch Logs keeps for groups of its own: "Log group names
/// can't start with the string aws/" (`CreateLogGroup`'s own documentation), so a name in it
/// is not a caller's to create.
pub const RESERVED_LOG_GROUP_NAME_PREFIX: &str = "aws/";

/// Whether `value` is a name in [`RESERVED_LOG_GROUP_NAME_PREFIX`], which CloudWatch Logs
/// creates no group under however well-formed the rest of it is.
pub fn is_reserved_log_group_name(value: &str) -> bool {
    value.starts_with(RESERVED_LOG_GROUP_NAME_PREFIX)
}

/// What CloudWatch Logs states for a create whose name is in that prefix: the member and the
/// string it may not start with.
///
/// The sentence lives here, once, so the service that owns log groups and any other service
/// that creates one on a caller's behalf cannot word the same refusal differently.
pub fn reserved_log_group_name_message() -> String {
    format!("logGroupName must not start with the string '{RESERVED_LOG_GROUP_NAME_PREFIX}'")
}

/// The suffix the ARN of a log group carries when it names the group TOGETHER with
/// everything under it, which is the form `DescribeLogGroups` reports a group's `arn` in.
const EVERYTHING_UNDER_THE_GROUP: &str = ":*";

/// The resource type a log group's ARN names
/// (`arn:<partition>:logs:<region>:<account>:log-group:<name>`).
const LOG_GROUP_RESOURCE_TYPE: &str = "log-group";

/// The NAME of the log group `arn` names, or `None` when it names anything else.
///
/// Several services take the ARN of a log group as the destination they are to write into
/// — an access-log setting, a vended-logs destination, a web ACL's logging configuration —
/// and both forms of that ARN name the same group: the group on its own, and the group
/// with everything under it ([`EVERYTHING_UNDER_THE_GROUP`], which is how a client reads
/// an ARN off `DescribeLogGroups`). What is left has to be a name CloudWatch Logs can hold
/// ([`is_log_group_name`]), so a destination of another kind (an Amazon S3 bucket, a
/// Firehose delivery stream) resolves no group at all and its caller reports the delivery
/// as one it does not make rather than writing somewhere nobody named.
#[must_use]
pub fn log_group_of_arn(arn: &str) -> Option<&str> {
    let resource = crate::arn::resource_id_of_type(arn, LOG_GROUP_RESOURCE_TYPE)?;
    let name = resource
        .strip_suffix(EVERYTHING_UNDER_THE_GROUP)
        .unwrap_or(resource);
    is_log_group_name(name).then_some(name)
}

/// Whether CloudWatch Logs ANSWERED that `region` holds no log group under `name`.
///
/// A service POINTED at a log group it is to deliver into has to resolve that group where
/// CloudWatch Logs holds it before it stores the destination, or it leaves an operator
/// believing a trail exists where no record is ever written. The question is put with
/// `DescribeLogGroups`, whose `logGroupIdentifiers` names groups "by name or ARN": an answer
/// carrying no group of exactly that name is CloudWatch Logs saying the group is not there.
///
/// `false` — establish nothing — for every answer that is NOT that one: an emulator
/// assembled with no CloudWatch Logs to ask, and an answer that could not be read. A
/// refusal has to be grounded in what the owning service said, which is the rule every
/// cross-service pre-condition in this tree follows.
///
/// The hop is the in-process callback into this same emulator ([`logs_client`]), so nothing
/// here opens a socket or leaves the process. A group CloudWatch Logs answers with is also
/// read for WHERE it lives ([`answered_in`]), because the question is about one Region.
/// Call it with NO state guard held — it awaits.
pub async fn log_group_is_absent(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    region: &str,
    name: &str,
) -> bool {
    match logs_client(ctx.callback(), region)
        .describe_log_groups()
        .log_group_identifiers(name)
        .send()
        .await
    {
        Ok(answer) => !answer
            .log_groups()
            .iter()
            .any(|group| group.log_group_name() == Some(name) && answered_in(group, region)),
        Err(error) => {
            // Not CloudWatch Logs reporting what it holds, so this establishes nothing about
            // the group — and it is worth a warning, because an emulator with no CloudWatch
            // Logs mounted to ask is one where the pre-condition cannot be decided. The
            // caller's own value is rendered in its escaped `Debug` form, so a name carrying
            // a newline cannot forge a log line.
            ::tracing::warn!(
                log_group = ?name,
                detail = %::aws_smithy_types::error::display::DisplayErrorContext(&error),
                "the log group a destination names could not be resolved in this emulator's \
                 CloudWatch Logs"
            );
            false
        }
    }
}

/// Whether the log group CloudWatch Logs answered with is one `region` holds.
///
/// `DescribeLogGroups` reports each group's own ARN — `LogGroup$logGroupArn`, and the form
/// carrying everything under the group under `LogGroup$arn` — whose Region field is the
/// Region the group was created in. A group of the same name in ANOTHER Region is not one
/// the asked Region holds: a service pointed at a destination delivers into the Region it
/// resolved the destination in, so a group somewhere else is no destination for it.
///
/// `true` — establish nothing — where the answer carries no ARN to read a Region off, or one
/// whose Region field is empty: a refusal has to be grounded in what the owning service
/// said, so an answer that does not say where the group lives is not read as saying it lives
/// elsewhere.
fn answered_in(group: &::aws_sdk_cloudwatchlogs::types::LogGroup, region: &str) -> bool {
    let Some(arn) = group.log_group_arn().or_else(|| group.arn()) else {
        return true;
    };
    crate::arn::parse(arn)
        .is_none_or(|parsed| parsed.region.is_empty() || parsed.region == region)
}

/// Write one log event per entry of `records` into `log_group`, in the stream `log_stream`.
///
/// The VENDED-LOGS write: a service delivering records on the account's behalf — an API
/// Gateway stage's execution log, the record a WAFv2 web ACL logs about a request it decided —
/// writes them here, once, so no two of them deliver differently. The group and the stream
/// are created first, because the group is one the delivering service publishes itself, and a
/// group or stream already there is the one it has been writing to; each record is one
/// log event stamped with the instant it is delivered, which is what keeps it inside
/// CloudWatch Logs' ingestion window. A destination the service was POINTED AT instead is
/// delivered to by [`delivered_into_held_group`], which creates no group.
///
/// The write goes over the in-process transport into the CloudWatch Logs this emulator
/// mounts, so a delivered record and `GetLogEvents` / `FilterLogEvents` cannot disagree
/// about it.
///
/// Delivery is BEST EFFORT, as it is for every vended-logs destination: a group the account
/// has since deleted, or a write CloudWatch Logs refuses, loses the record and is reported
/// in tracing rather than failing the request the caller has already answered. `true` once
/// the records are in the group, `false` when they could not be written. Call it with NO
/// state guard held — it awaits.
pub async fn delivered(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    region: &str,
    log_group: &str,
    log_stream: &str,
    records: &[String],
) -> bool {
    delivered_over(ctx.callback(), region, log_group, log_stream, records).await
}

/// [`delivered`] for a deliverer that holds the in-process transport ITSELF rather than a
/// request's context: a data plane served on a core-owned socket (an API Gateway WebSocket
/// api's own endpoint) has no `OperationContext` at all, and the handle is the one piece the
/// write needs.
///
/// The same write, so a record delivered from a socket and one delivered from an operation
/// cannot land differently.
pub async fn delivered_over(
    callback: &::smithy_server_runtime::EmbeddedEmulator,
    region: &str,
    log_group: &str,
    log_stream: &str,
    records: &[String],
) -> bool {
    write(callback, region, log_group, log_stream, records, true).await
}

/// [`delivered_over`] for records that each carry the instant it OBSERVED, rather than the
/// instant they are handed over.
///
/// A deliverer whose records are already stamped — the history events of a workflow
/// execution, each written as its own step happened — delivers them at those instants, so a
/// consumer of the group reads each record in the period it belongs to instead of in the
/// period the delivery happened to be made in. Everything else is the same write
/// ([`delivered_over`]): the group and the stream are created, and the events go in through
/// CloudWatch Logs' own ingest path.
///
/// `events` are `(instant in epoch milliseconds, record)` pairs, in any order: they are
/// delivered oldest first, because "the log events in the batch must be in chronological
/// order by their timestamp" (`PutLogEvents`).
pub async fn delivered_stamped_over(
    callback: &::smithy_server_runtime::EmbeddedEmulator,
    region: &str,
    log_group: &str,
    log_stream: &str,
    events: &[(i64, String)],
) -> bool {
    let stamped: Vec<(i64, &str)> = events
        .iter()
        .map(|(at, record)| (*at, record.as_str()))
        .collect();
    write_events(callback, region, log_group, log_stream, &stamped, true).await
}

/// [`delivered_into_held_group_over`] for records that each carry the instant it OBSERVED,
/// which is what [`delivered_stamped_over`] is for [`delivered_over`]: the records go into the
/// log group CloudWatch Logs already holds under that name, no group is created, and each
/// record is ingested at the instant it reports rather than at the instant it is handed over.
///
/// `events` are `(instant in epoch milliseconds, record)` pairs, in any order; see
/// [`delivered_stamped_over`] for how a batch of them is split and ordered.
pub async fn delivered_stamped_into_held_group_over(
    callback: &::smithy_server_runtime::EmbeddedEmulator,
    region: &str,
    log_group: &str,
    log_stream: &str,
    events: &[(i64, String)],
) -> bool {
    let stamped: Vec<(i64, &str)> = events
        .iter()
        .map(|(at, record)| (*at, record.as_str()))
        .collect();
    write_events(callback, region, log_group, log_stream, &stamped, false).await
}

/// [`delivered`] into a destination the service delivering is POINTED AT rather than one it
/// publishes itself: the records go into the log group CloudWatch Logs already holds under
/// that name, and no group is created.
///
/// A destination named by a caller — an API Gateway stage's `accessLogSettings`
/// `destinationArn` — is a group of the ACCOUNT's, created by whoever owns it, so a
/// delivering service writes into it and does not bring it into existence: a destination
/// naming a group that is not there loses the records and leaves the account holding no such
/// group, which is what a client reading the destination back sees. The stream inside an
/// existing group is still created, because the stream is the delivering service's own
/// ([`delivered`]).
///
/// `true` once the records are in the group, `false` when they could not be written —
/// including the absent destination, which never fails the request the caller has already
/// been answered. Call it with NO state guard held — it awaits.
pub async fn delivered_into_held_group(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    region: &str,
    log_group: &str,
    log_stream: &str,
    records: &[String],
) -> bool {
    delivered_into_held_group_over(ctx.callback(), region, log_group, log_stream, records).await
}

/// [`delivered_into_held_group`] for a deliverer that holds the in-process transport ITSELF
/// rather than a request's context, as [`delivered_over`] is for [`delivered`].
pub async fn delivered_into_held_group_over(
    callback: &::smithy_server_runtime::EmbeddedEmulator,
    region: &str,
    log_group: &str,
    log_stream: &str,
    records: &[String],
) -> bool {
    write(callback, region, log_group, log_stream, records, false).await
}

/// The one vended-logs write both forms above are: the records as log events in
/// `log_stream` of `log_group`, each stamped with the instant it is delivered.
///
/// `provisions_group` is the ONE difference between them — whether the group itself is
/// created when CloudWatch Logs does not hold it — so a destination the delivering service
/// publishes under its own name and one it was merely pointed at cannot otherwise be
/// delivered to differently.
async fn write(
    callback: &::smithy_server_runtime::EmbeddedEmulator,
    region: &str,
    log_group: &str,
    log_stream: &str,
    records: &[String],
    provisions_group: bool,
) -> bool {
    let at = epoch_millis(::std::time::SystemTime::now());
    let events: Vec<(i64, &str)> = records
        .iter()
        .map(|record| (at, record.as_str()))
        .collect();
    write_events(callback, region, log_group, log_stream, &events, provisions_group).await
}

/// The most log events ONE `PutLogEvents` request may carry. Source: that operation's own
/// documentation — "the maximum number of log events in a batch is 10,000".
const MAX_BATCH_EVENTS: usize = 10_000;

/// The most one `PutLogEvents` request may weigh. Source: "the maximum batch size is
/// 1,048,576 bytes. This size is calculated as the sum of all event messages in UTF-8, plus
/// 26 bytes for each log event".
const MAX_BATCH_BYTES: usize = 1_048_576;

/// The per-event overhead that accounting rule charges; see [`MAX_BATCH_BYTES`].
const EVENT_OVERHEAD_BYTES: usize = 26;

/// The longest span one `PutLogEvents` request's events may cover. Source: "the time span
/// in a single batch cannot exceed 24 hours. Otherwise, the operation fails".
const MAX_BATCH_SPAN_MS: i64 = 24 * 60 * 60 * 1_000;

/// Bring the log group a delivering service publishes under its OWN name into existence,
/// with no record delivered into it.
///
/// For a service whose OWN recorded behaviour is that the group is there once the
/// configuration turning its log on is accepted — one whose clients read that group back to
/// confirm the log is on, or attach a retention policy or a subscription filter to it, before
/// anything has been logged. WHEN a group appears is each service's own fact, not a rule of
/// this module: a service whose group appears only with the first record written into it does
/// not call this at all and lets [`delivered`] create it. Either way it is the same group,
/// because the records go in through [`delivered`], which creates it too.
///
/// `true` once CloudWatch Logs holds the group — including a group it already held, which is
/// the group this service has been writing to — and `false` when it could not be created.
/// Creating it is best effort, as every vended-logs write is: the configuration the caller is
/// being answered for is not failed by it. Call it with NO state guard held — it awaits.
pub async fn provisioned(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    region: &str,
    log_group: &str,
) -> bool {
    provisioned_over(ctx.callback(), region, log_group).await
}

/// [`provisioned`] for a deliverer that holds the in-process transport ITSELF rather than a
/// request's context, as [`delivered_over`] is for [`delivered`].
pub async fn provisioned_over(
    callback: &::smithy_server_runtime::EmbeddedEmulator,
    region: &str,
    log_group: &str,
) -> bool {
    created_group(&logs_client(callback, region), log_group).await
}

/// Keep the records of `log_group` for `retention_in_days`, the retention the delivering
/// service's own configuration states for the group it publishes.
///
/// A service whose log configuration carries a retention period applies that period to the
/// GROUP it publishes, so a client reading the group back sees it: the period is CloudWatch
/// Logs' own property of a group (`DescribeLogGroups` reports it as `retentionInDays`), set
/// through that service's own ingest path (`PutRetentionPolicy`) rather than kept beside the
/// group in the delivering service's store, where no reader of the group would find it.
///
/// Call it on a group CloudWatch Logs already holds ([`provisioned`] or [`delivered`] put it
/// there): a period cannot be attached to a group that is not there. Best effort, as every
/// vended-logs write is — `true` once the period is on the group, `false` when it could not be
/// set, and the configuration the caller is being answered for is not failed by it. Call it
/// with NO state guard held: it awaits.
pub async fn retention_set(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    region: &str,
    log_group: &str,
    retention_in_days: i32,
) -> bool {
    retention_set_over(ctx.callback(), region, log_group, retention_in_days).await
}

/// [`retention_set`] for a deliverer that holds the in-process transport ITSELF rather than a
/// request's context, as [`delivered_over`] is for [`delivered`].
pub async fn retention_set_over(
    callback: &::smithy_server_runtime::EmbeddedEmulator,
    region: &str,
    log_group: &str,
    retention_in_days: i32,
) -> bool {
    match logs_client(callback, region)
        .put_retention_policy()
        .log_group_name(log_group)
        .retention_in_days(retention_in_days)
        .send()
        .await
    {
        Ok(_) => true,
        Err(error) => {
            ::tracing::warn!(
                log_group = %log_group,
                retention_in_days,
                error = %::aws_smithy_types::error::display::DisplayErrorContext(&error),
                "the retention this service's log configuration states could not be set on the \
                 log group it publishes"
            );
            false
        }
    }
}

/// The service principal a VENDED-LOGS delivery into CloudWatch Logs is made by.
///
/// AWS's infrastructure vended-logs contract names one principal for every service that
/// delivers records on an account's behalf, and the destination log group's own
/// RESOURCE-scoped policy is what admits that principal's writes — which is why a service
/// whose configuration points at a group of the account's provisions the grant as part of
/// accepting that configuration ([`delivery_grant_written`]).
pub const LOG_DELIVERY_SERVICE_PRINCIPAL: &str = "delivery.logs.amazonaws.com";

/// The two writes ONE delivery makes, as the actions the grant allows: the delivery creates
/// its stream in the destination group and puts the records into it ([`delivered`] makes
/// exactly those two calls).
const LOG_DELIVERY_ACTIONS: [&str; 2] = ["logs:CreateLogStream", "logs:PutLogEvents"];

/// The identity the grant carries: the `Sid` of its statement and the `policyName` the
/// resource policy holding it is attached under, so a client reading the group's policy back
/// sees which grant it is looking at.
pub const LOG_DELIVERY_POLICY_NAME: &str = "AWSLogDeliveryWrite";

/// What one grant covers: every log stream under the destination group, because the streams
/// a delivery writes are its own to create and name.
const EVERY_STREAM_UNDER_THE_GROUP: &str = ":log-stream:*";

/// The IAM policy language version a policy document declares.
const POLICY_LANGUAGE_VERSION: &str = "2012-10-17";

/// The ARN of the log group ITSELF, whichever of the two published forms `arn` is in: a
/// resource policy is attached to, and read back under, the form without
/// [`EVERYTHING_UNDER_THE_GROUP`].
#[must_use]
pub fn log_group_arn_of(arn: &str) -> &str {
    arn.strip_suffix(EVERYTHING_UNDER_THE_GROUP).unwrap_or(arn)
}

/// The ONE statement that admits the vended-logs delivery into `group_arn`.
///
/// The TEMPLATE is the requirement; every variable part is read from the group the caller
/// named and from the identity this emulator serves — the partition and Region off that
/// group's own ARN, and the account from the engine. `None` for a value that is no ARN at
/// all, which names no group to grant anything on.
///
/// Both conditions are what keep the grant scoped to this account's own logging: the
/// delivery principal may write here only on behalf of this account
/// (`aws:SourceAccount`) and only for a CloudWatch Logs source in the group's own Region
/// (`aws:SourceArn`).
fn delivery_grant_statement(group_arn: &str) -> Option<::serde_json::Value> {
    let parsed = crate::arn::parse(group_arn)?;
    let account = ::engine::emulator_account_id();
    let partition = parsed.partition;
    let region = parsed.region;
    Some(::serde_json::json!({
        "Sid": LOG_DELIVERY_POLICY_NAME,
        "Effect": "Allow",
        "Principal": { "Service": LOG_DELIVERY_SERVICE_PRINCIPAL },
        "Action": LOG_DELIVERY_ACTIONS,
        "Resource": format!("{group_arn}{EVERY_STREAM_UNDER_THE_GROUP}"),
        "Condition": {
            "StringEquals": { "aws:SourceAccount": account },
            "ArnLike": { "aws:SourceArn": format!("arn:{partition}:logs:{region}:{account}:*") },
        },
    }))
}

/// `statements` as one policy document.
fn policy_document(statements: &[::serde_json::Value]) -> String {
    ::serde_json::json!({
        "Version": POLICY_LANGUAGE_VERSION,
        "Statement": statements,
    })
    .to_string()
}

/// The statements of `document` that are NOT a vended-logs delivery grant.
///
/// A group carries at most ONE such grant: the statements are filtered by the principal they
/// grant to, so provisioning the grant again replaces the statement already there instead of
/// adding a second one, and withdrawing it leaves every statement the account put on the
/// group of its own untouched. A document that cannot be read as a policy contributes no
/// statement to keep — it is replaced whole, which is what `PutResourcePolicy` does with it.
fn statements_other_than_the_grant(document: Option<&str>) -> Vec<::serde_json::Value> {
    let Some(parsed) = document.and_then(|text| ::serde_json::from_str::<::serde_json::Value>(text).ok())
    else {
        return Vec::new();
    };
    let statements = match parsed.get("Statement") {
        Some(::serde_json::Value::Array(statements)) => statements.clone(),
        Some(statement) => vec![statement.clone()],
        None => Vec::new(),
    };
    statements
        .into_iter()
        .filter(|statement| !grants_the_delivery_principal(statement))
        .collect()
}

/// Whether `statement` is the grant [`delivery_grant_statement`] writes — read off the
/// PRINCIPAL it names, in either form a policy may write one (`"Service": "…"` and
/// `"Service": ["…"]`), so a statement written by an earlier provisioning is recognised
/// whichever shape it is in.
fn grants_the_delivery_principal(statement: &::serde_json::Value) -> bool {
    let service = statement.pointer("/Principal/Service");
    match service {
        Some(::serde_json::Value::String(principal)) => {
            principal == LOG_DELIVERY_SERVICE_PRINCIPAL
        }
        Some(::serde_json::Value::Array(principals)) => principals
            .iter()
            .any(|principal| principal.as_str() == Some(LOG_DELIVERY_SERVICE_PRINCIPAL)),
        _ => false,
    }
}

/// The resource policy CloudWatch Logs holds on `group_arn`, as its document and the
/// revision a further write of it has to present — `None` when the group carries none, or
/// when CloudWatch Logs could not be asked.
async fn held_resource_policy(
    client: &::aws_sdk_cloudwatchlogs::Client,
    group_arn: &str,
) -> Option<(String, Option<String>)> {
    let answer = client
        .describe_resource_policies()
        .resource_arn(group_arn)
        .policy_scope(::aws_sdk_cloudwatchlogs::types::PolicyScope::Resource)
        .send()
        .await
        .ok()?;
    let policy = answer.resource_policies().first()?;
    Some((
        policy.policy_document()?.to_string(),
        policy.revision_id().map(str::to_string),
    ))
}

/// Grant the vended-logs delivery its writes on `log_group_arn` — the destination log group
/// a caller's logging configuration names.
///
/// This is the side effect a configuration that turns vended logging ON is DEFINED by: once
/// it is accepted, the destination group carries a RESOURCE-scoped policy holding exactly one
/// [`delivery_grant_statement`], which is what an operator (or a control asserting the
/// pipeline is set up) reads back with `DescribeResourcePolicies`. Provisioning it twice —
/// a configuration deleted and created again on the same group — leaves ONE statement, and
/// every statement the account put on the group itself is kept.
///
/// The write goes through CloudWatch Logs' own `PutResourcePolicy` over the in-process
/// transport, so the grant and what that service reports about the group cannot disagree.
/// Best effort, as every vended-logs side effect is: `true` once the group carries the grant,
/// `false` when it could not be written (a group CloudWatch Logs does not hold among them),
/// and the configuration the caller is being answered for is not failed by it. Call it with
/// NO state guard held — it awaits.
pub async fn delivery_grant_written(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    region: &str,
    log_group_arn: &str,
) -> bool {
    let group_arn = log_group_arn_of(log_group_arn);
    let Some(statement) = delivery_grant_statement(group_arn) else {
        ::tracing::warn!(
            log_group_arn = ?log_group_arn,
            "the vended-logs destination names no log group, so no delivery grant is written"
        );
        return false;
    };
    let client = logs_client(ctx.callback(), region);
    let held = held_resource_policy(&client, group_arn).await;
    let mut statements =
        statements_other_than_the_grant(held.as_ref().map(|(document, _)| document.as_str()));
    statements.push(statement);
    match client
        .put_resource_policy()
        .resource_arn(group_arn)
        .policy_name(LOG_DELIVERY_POLICY_NAME)
        .policy_document(policy_document(&statements))
        .set_expected_revision_id(held.and_then(|(_, revision)| revision))
        .send()
        .await
    {
        Ok(_) => true,
        Err(error) => {
            ::tracing::warn!(
                log_group_arn = %log_group_arn,
                error = %::aws_smithy_types::error::display::DisplayErrorContext(&error),
                "the log-delivery grant this service's logging configuration needs could not be \
                 written on its destination log group"
            );
            false
        }
    }
}

/// Withdraw the grant [`delivery_grant_written`] wrote from `log_group_arn`, because the
/// configuration that needed it is gone (deleted, or pointed at another group).
///
/// Only the delivery grant goes: a group whose policy holds statements of the account's own
/// keeps them, and the resource policy itself is removed only when the grant was all it held
/// — so a client reading the group back sees a group with no grant rather than one with an
/// empty policy. Best effort and `true` once the group carries no grant, on the same terms
/// [`delivery_grant_written`] states. Call it with NO state guard held — it awaits.
pub async fn delivery_grant_removed(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    region: &str,
    log_group_arn: &str,
) -> bool {
    let group_arn = log_group_arn_of(log_group_arn);
    let client = logs_client(ctx.callback(), region);
    // No policy at all is no grant to withdraw, which is the state this asks for.
    let Some((document, revision)) = held_resource_policy(&client, group_arn).await else {
        return true;
    };
    let kept = statements_other_than_the_grant(Some(document.as_str()));
    let removed = if kept.is_empty() {
        client
            .delete_resource_policy()
            .resource_arn(group_arn)
            .set_expected_revision_id(revision)
            .send()
            .await
            .map(|_| ())
            .map_err(|error| ::aws_smithy_types::error::display::DisplayErrorContext(&error).to_string())
    } else {
        client
            .put_resource_policy()
            .resource_arn(group_arn)
            .policy_name(LOG_DELIVERY_POLICY_NAME)
            .policy_document(policy_document(&kept))
            .set_expected_revision_id(revision)
            .send()
            .await
            .map(|_| ())
            .map_err(|error| ::aws_smithy_types::error::display::DisplayErrorContext(&error).to_string())
    };
    match removed {
        Ok(()) => true,
        Err(detail) => {
            ::tracing::warn!(
                log_group_arn = %log_group_arn,
                detail = %detail,
                "the log-delivery grant on this destination log group could not be withdrawn"
            );
            false
        }
    }
}

/// Create `log_group` where CloudWatch Logs does not hold it, which is what a group the
/// delivering service publishes under its own name needs before anything is written to it.
///
/// A group already there is the one this service has been writing to, so that answer is this
/// one: `true` means CloudWatch Logs holds the group now.
async fn created_group(client: &::aws_sdk_cloudwatchlogs::Client, log_group: &str) -> bool {
    match client
        .create_log_group()
        .log_group_name(log_group)
        .send()
        .await
    {
        Ok(_) => true,
        Err(error)
            if error
                .as_service_error()
                .is_some_and(|service| service.is_resource_already_exists_exception()) =>
        {
            true
        }
        Err(error) => {
            ::tracing::warn!(
                log_group = %log_group,
                error = %::aws_smithy_types::error::display::DisplayErrorContext(&error),
                "the vended-logs log group this service publishes could not be created"
            );
            false
        }
    }
}

/// [`write`] for records that carry their own instants, which is what both forms end in.
///
/// The events are delivered in CHRONOLOGICAL order and in requests inside the three bounds
/// `PutLogEvents` publishes for one batch ([`MAX_BATCH_EVENTS`], [`MAX_BATCH_BYTES`],
/// [`MAX_BATCH_SPAN_MS`]), so a deliverer handing over more than one request's worth of
/// records delivers all of them rather than having the whole batch refused for its size.
async fn write_events(
    callback: &::smithy_server_runtime::EmbeddedEmulator,
    region: &str,
    log_group: &str,
    log_stream: &str,
    events: &[(i64, &str)],
    provisions_group: bool,
) -> bool {
    if events.is_empty() {
        return true;
    }
    let client = logs_client(callback, region);
    if provisions_group && !created_group(&client, log_group).await {
        // The group this service publishes is not there and could not be created, so these
        // records have nowhere to go.
        ::tracing::warn!(
            log_group = %log_group,
            "the vended-logs destination could not be created, so these records are not \
             delivered"
        );
        return false;
    }
    match client
        .create_log_stream()
        .log_group_name(log_group)
        .log_stream_name(log_stream)
        .send()
        .await
    {
        Ok(_) => {}
        Err(error)
            if error
                .as_service_error()
                .is_some_and(|service| service.is_resource_already_exists_exception()) => {}
        Err(error)
            if error
                .as_service_error()
                .is_some_and(|service| service.is_resource_not_found_exception()) =>
        {
            // CloudWatch Logs holds no group of that name, and this delivery creates none:
            // the destination it was pointed at is not there, so the records are lost and
            // the account still holds no such group.
            ::tracing::warn!(
                log_group = %log_group,
                log_stream = %log_stream,
                "the vended-logs destination log group does not exist, so these records are \
                 not delivered"
            );
            return false;
        }
        Err(error) => {
            ::tracing::warn!(
                log_group = %log_group,
                log_stream = %log_stream,
                error = %::aws_smithy_types::error::display::DisplayErrorContext(&error),
                "the vended-logs stream could not be created, so these records are not \
                 delivered"
            );
            return false;
        }
    }
    // Oldest first, keeping the order the deliverer handed records of one instant over in:
    // a batch out of chronological order is refused whole.
    let mut ordered: Vec<(i64, &str)> = events.to_vec();
    ordered.sort_by_key(|(at, _)| *at);
    let mut delivered = true;
    for batch in batches(&ordered) {
        let inputs: Vec<::aws_sdk_cloudwatchlogs::types::InputLogEvent> = batch
            .iter()
            .filter_map(|(at, record)| {
                ::aws_sdk_cloudwatchlogs::types::InputLogEvent::builder()
                    .timestamp(*at)
                    .message(*record)
                    .build()
                    .ok()
            })
            .collect();
        let count = inputs.len();
        if let Err(error) = client
            .put_log_events()
            .log_group_name(log_group)
            .log_stream_name(log_stream)
            .set_log_events(Some(inputs))
            .send()
            .await
        {
            ::tracing::warn!(
                log_group = %log_group,
                log_stream = %log_stream,
                records = count,
                error = %::aws_smithy_types::error::display::DisplayErrorContext(&error),
                "these records could not be delivered to CloudWatch Logs"
            );
            delivered = false;
        }
    }
    delivered
}

/// `ordered` split into the runs one `PutLogEvents` request carries: at most
/// [`MAX_BATCH_EVENTS`] events, weighing at most [`MAX_BATCH_BYTES`] between them and
/// covering at most [`MAX_BATCH_SPAN_MS`].
///
/// A single record past the batch weight is its own batch rather than being dropped here:
/// what CloudWatch Logs does with an event over its own per-event limit is that service's to
/// answer, and this is only the split.
fn batches<'r>(ordered: &[(i64, &'r str)]) -> Vec<Vec<(i64, &'r str)>> {
    let mut batches: Vec<Vec<(i64, &str)>> = Vec::new();
    let mut batch: Vec<(i64, &str)> = Vec::new();
    let mut bytes: usize = 0;
    let mut opened_at: i64 = 0;
    for event in ordered {
        let weight = event.1.len().saturating_add(EVENT_OVERHEAD_BYTES);
        let full = !batch.is_empty()
            && (batch.len() >= MAX_BATCH_EVENTS
                || bytes.saturating_add(weight) > MAX_BATCH_BYTES
                || event.0.saturating_sub(opened_at) > MAX_BATCH_SPAN_MS);
        if full {
            batches.push(::std::mem::take(&mut batch));
            bytes = 0;
        }
        if batch.is_empty() {
            opened_at = event.0;
        }
        batch.push(*event);
        bytes = bytes.saturating_add(weight);
    }
    if !batch.is_empty() {
        batches.push(batch);
    }
    batches
}

/// A CloudWatch Logs client over the in-process callback into this same emulator.
///
/// The callback is the framework's documented seam for calling another emulated service: it
/// routes in process, so no network client is configured here. `region` is the Region the
/// delivering service's own records name, so a record lands where the destination's ARN says
/// it does.
fn logs_client(
    callback: &::smithy_server_runtime::EmbeddedEmulator,
    region: &str,
) -> ::aws_sdk_cloudwatchlogs::Client {
    let config = ::aws_sdk_cloudwatchlogs::Config::builder()
        .behavior_version(::aws_sdk_cloudwatchlogs::config::BehaviorVersion::latest())
        .region(::aws_sdk_cloudwatchlogs::config::Region::new(
            region.to_string(),
        ))
        .endpoint_url(format!("https://logs.{region}.amazonaws.com"))
        .credentials_provider(callback.aws_credentials_provider())
        .http_client(callback.http_client())
        // The transport is in-process: there is nothing to retry, time out or watch for a
        // stalled stream, and each of those would need a sleep implementation this client is
        // not given. The same goes for caching the identity: the credentials are handed over
        // directly.
        .retry_config(::aws_sdk_cloudwatchlogs::config::retry::RetryConfig::disabled())
        .timeout_config(::aws_sdk_cloudwatchlogs::config::timeout::TimeoutConfig::disabled())
        .identity_cache(::aws_sdk_cloudwatchlogs::config::IdentityCache::no_cache())
        .stalled_stream_protection(
            ::aws_sdk_cloudwatchlogs::config::StalledStreamProtectionConfig::disabled(),
        )
        .build();
    ::aws_sdk_cloudwatchlogs::Client::from_conf(config)
}

/// `at` in milliseconds since the Unix epoch, which is the stamp a log event carries.
///
/// An instant before the epoch, which no log event can carry, clamps to the epoch rather
/// than wrapping.
fn epoch_millis(at: ::std::time::SystemTime) -> i64 {
    at.duration_since(::std::time::SystemTime::UNIX_EPOCH)
        .map(|since| i64::try_from(since.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_log_group_arn_resolves_in_both_published_forms_and_nothing_else_does() {
        for (case, arn, expected) in [
            (
                "a log group",
                "arn:aws:logs:us-east-1:000000000000:log-group:/vended/one",
                Some("/vended/one"),
            ),
            (
                "a log group with everything under it",
                "arn:aws:logs:us-east-1:000000000000:log-group:aws-waf-logs-guard:*",
                Some("aws-waf-logs-guard"),
            ),
            (
                "a bucket, which names no log group",
                "arn:aws:s3:::aws-waf-logs-guard",
                None,
            ),
            ("not an arn at all", "aws-waf-logs-guard", None),
            (
                "a log group of another partition",
                "arn:aws-us-gov:logs:us-gov-west-1:000000000000:log-group:gov-logs:*",
                Some("gov-logs"),
            ),
            (
                "a CloudWatch Logs resource of another type",
                "arn:aws:logs:us-east-1:000000000000:destination:a-destination",
                None,
            ),
            (
                "a log STREAM, which names no group to write into",
                "arn:aws:logs:us-east-1:000000000000:log-group:/vended/one:log-stream:one",
                None,
            ),
            (
                "a log-group arn carrying no name at all",
                "arn:aws:logs:us-east-1:000000000000:log-group::*",
                None,
            ),
            (
                "a log group whose name no group may carry",
                "arn:aws:logs:us-east-1:000000000000:log-group:has a space",
                None,
            ),
        ] {
            let got = log_group_of_arn(arn);
            assert_eq!(
                got, expected,
                "case {case:?}: expected {expected:?} for {arn:?}, got {got:?}"
            );
        }
    }

    #[test]
    fn the_published_domain_is_admitted_and_nothing_else_is() {
        for name in [
            "a",
            "7",
            "Z",
            "_",
            "-",
            ".",
            "/",
            "#",
            "/aws/vendedlogs/states/one",
            "UPPER/lower/MiXeD-0.9_#",
        ] {
            assert!(
                is_log_group_name(name),
                "case {name:?}: CloudWatch Logs holds this name, got rejected"
            );
        }
        for name in [
            "",
            "has a space",
            "group!",
            "group$",
            "group*",
            "group:name",
            "grüße",
            "日本語",
        ] {
            assert!(
                !is_log_group_name(name),
                "case {name:?}: CloudWatch Logs holds no such group, got accepted"
            );
        }
    }

    #[test]
    fn the_length_bound_holds_at_each_published_edge() {
        for (length, acceptable) in [
            (MIN_LOG_GROUP_NAME_CHARS - 1, false),
            (MIN_LOG_GROUP_NAME_CHARS, true),
            (MIN_LOG_GROUP_NAME_CHARS + 1, true),
            (MAX_LOG_GROUP_NAME_CHARS - 1, true),
            (MAX_LOG_GROUP_NAME_CHARS, true),
            (MAX_LOG_GROUP_NAME_CHARS + 1, false),
        ] {
            let name = "g".repeat(length);
            assert_eq!(
                is_log_group_name(&name),
                acceptable,
                "case {length} characters: expected acceptable={acceptable}, got {}",
                is_log_group_name(&name)
            );
        }
    }

    /// One row of the split table: what it is about, the records handed over, and how many
    /// requests the published bounds make of them.
    struct Split {
        case: &'static str,
        events: Vec<(i64, String)>,
        requests: usize,
    }

    #[test]
    fn a_delivery_is_split_into_requests_inside_both_published_batch_bounds() {
        let kilobyte = "m".repeat(1_024);
        let rows: Vec<Split> = vec![
            Split {
                case: "one record is one request",
                events: vec![(1, "one".to_string())],
                requests: 1,
            },
            Split {
                case: "a delivery inside both bounds is one request",
                events: (0..100).map(|index| (index, kilobyte.clone())).collect(),
                requests: 1,
            },
            Split {
                case: "a delivery past the event count is split by it",
                events: (0..(MAX_BATCH_EVENTS as i64 + 1))
                    .map(|index| (index, "m".to_string()))
                    .collect(),
                requests: 2,
            },
            Split {
                case: "a delivery past the batch weight is split by it",
                events: (0..2_048).map(|index| (index, kilobyte.clone())).collect(),
                requests: 3,
            },
            Split {
                case: "a record heavier than one batch is its own request",
                events: vec![
                    (1, "m".repeat(MAX_BATCH_BYTES + 1)),
                    (2, "after".to_string()),
                ],
                requests: 2,
            },
            Split {
                case: "a delivery spanning more than one batch's span is split by it",
                events: vec![
                    (0, "first".to_string()),
                    (MAX_BATCH_SPAN_MS, "at the bound".to_string()),
                    (MAX_BATCH_SPAN_MS + 1, "past it".to_string()),
                ],
                requests: 2,
            },
        ];
        for row in rows {
            let case = row.case;
            let expected = row.requests;
            let ordered: Vec<(i64, &str)> = row
                .events
                .iter()
                .map(|(at, record)| (*at, record.as_str()))
                .collect();
            let split = batches(&ordered);
            assert_eq!(
                split.len(),
                expected,
                "case {case:?}: expected {expected} request(s), got {}",
                split.len()
            );
            for batch in &split {
                assert!(
                    batch.len() <= MAX_BATCH_EVENTS,
                    "case {case:?}: a request carries at most {MAX_BATCH_EVENTS} events, got {}",
                    batch.len()
                );
            }
            // Every record is delivered exactly once, in the order it was handed over.
            let regrouped: Vec<(i64, &str)> = split
                .iter()
                .flat_map(|batch| batch.iter().copied())
                .collect();
            assert_eq!(
                regrouped, ordered,
                "case {case:?}: expected every record once and in order, got {} of {}",
                regrouped.len(),
                ordered.len()
            );
        }
    }
}
