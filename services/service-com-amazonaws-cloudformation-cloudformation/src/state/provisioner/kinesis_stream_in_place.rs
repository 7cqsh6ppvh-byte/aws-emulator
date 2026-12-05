// SPDX-License-Identifier: CC0-1.0

//! Applying a CHANGED `AWS::Kinesis::Stream` declaration to the data stream the stack ALREADY
//! has: the Amazon Kinesis Data Streams call each updatable property of that type takes a new
//! value through.
//!
//! The stream's own arms — the create, the readiness walk, the delete, the tag reconciliation
//! and the drift read — live beside the other data and storage types in
//! [`super::data_and_storage`]; this is the in-place half, which is a concern of its own for
//! the reason every other in-place module here is: it reads the DIFFERENCE between the
//! declaration in force and the one declared now, and sends only that.
//!
//! Every property of the type but its `Name` is one that service changes on a stream that goes
//! on existing, each through a call of its own:
//!
//! * `RetentionPeriodHours` through `IncreaseStreamRetentionPeriod` ("increases the Kinesis
//!   data stream's retention period") and `DecreaseStreamRetentionPeriod`, whichever direction
//!   the window the stream carries now has to move in;
//! * `ShardCount` through `UpdateShardCount` ("updates the shard count of the specified stream
//!   to the specified number of shards… You can continue to read and write data to your stream
//!   while its status is UPDATING");
//! * `StreamModeDetails` through `UpdateStreamMode` ("updates the capacity mode of the data
//!   stream");
//! * `StreamEncryption` through `StartStreamEncryption` and `StopStreamEncryption`;
//! * `RecordDistributionStrategy` through `UpdateStreamRecordDistributionStrategy` ("you can
//!   switch between the following strategies at any time, and the change takes effect
//!   immediately without downtime, data loss, or disruption");
//! * `Tags` through that service's own tagging calls, reconciled in
//!   [`super::data_and_storage::retag_kinesis_stream`] rather than here, where every tag the
//!   stream is to carry is brought into step at once.
//!
//! So the stream keeps its identity through such a change — the same name, and with it the same
//! ARN the stack published — and keeps its DATA: every record put before the change is still
//! readable from the shard afterwards, because nothing re-creates the stream.
//!
//! `Name` is the one property that is not here: the name IS this resource's physical id and
//! Amazon Kinesis Data Streams publishes no call that renames a stream, so a declaration
//! stating another one asks for a different stream and is routed through the replacement path
//! ([`crate::state::template::name_is_create_only`]) instead of reaching this module at all.

use super::*;

/// The record-distribution strategy a stream places its records by until something changes it:
/// "USER_PARTITION_KEY – Producers must provide a partition key… This is the default strategy"
/// (`UpdateStreamRecordDistributionStrategy$RecordDistributionStrategy`). So a declaration that
/// stops stating the property asks for this one back.
const KINESIS_DEFAULT_RECORD_DISTRIBUTION: &str = "USER_PARTITION_KEY";

/// The capacity mode a declaration asks for when it states a shard count and no mode, and the
/// one it asks for when it states neither: "For the data streams with a provisioned mode, you
/// must specify the number of shards for the data stream" while an on-demand stream's shards
/// are the service's to manage (`CreateStream`), which is the reading `CreateStream` itself
/// applies to the request [`super::data_and_storage::create_kinesis_stream`] sends.
const KINESIS_STREAM_MODE_PROVISIONED: &str = "PROVISIONED";
const KINESIS_STREAM_MODE_ON_DEMAND: &str = "ON_DEMAND";

/// The `EncryptionType` of a stream nothing has encrypted: "NONE - Do not encrypt the records
/// in the stream" (`EncryptionType`), which is the state a declaration that stops asking for
/// server-side encryption asks the stream back into.
const KINESIS_ENCRYPTION_NONE: &str = "NONE";

/// The only `ScalingType` `UpdateShardCount` admits: "UNIFORM_SCALING" — "uniform scaling
/// creates shards of equal size" (`ScalingType`), which is the tiling a declared shard count
/// describes.
const KINESIS_UNIFORM_SCALING: &str = "UNIFORM_SCALING";

/// The properties of an `AWS::Kinesis::Stream` the stream can take a new value for while it
/// goes on existing: every property of the type but the `Name` it is identified by. See this
/// module's own documentation for the call each one travels on.
pub(crate) const KINESIS_STREAM_IN_PLACE_PROPERTIES: &[&str] = &[
    "ShardCount",
    "StreamModeDetails",
    "Tags",
    KINESIS_RETENTION_PROPERTY,
    KINESIS_RECORD_DISTRIBUTION_PROPERTY,
    KINESIS_STREAM_ENCRYPTION_PROPERTY,
];

/// Apply a CHANGED `AWS::Kinesis::Stream` declaration to the data stream the stack already has,
/// through the Amazon Kinesis Data Streams call that writes each property on a stream that
/// exists.
///
/// Only the properties this deployment states differently are considered, and of those only the
/// ones whose value is not already in force on the stream reach that service — so a deployment
/// that restates the configuration the stream already carries makes no call at all. A property
/// this revision no longer declares is put back to the value that service documents for a
/// stream nothing has asked for one on (the 24-hour retention window, no encryption, the
/// default record-distribution strategy) rather than silently kept.
///
/// The stream keeps the name it was created under, so it keeps the ARN the stack published and
/// every record already in it: this arm reports no attribute of its own, and the values the
/// stack publishes for the resource are re-read off the stream once that service reports it
/// settled again.
///
/// `Ok(None)` is a change no call of that service makes to a stream that exists — a property
/// outside [`KINESIS_STREAM_IN_PLACE_PROPERTIES`] — which the deployment then reports as not
/// applied rather than as a success that dropped the caller's change. `Err` is that service's
/// own refusal of the change, which is what a client making the same call would be told.
pub(crate) async fn update_kinesis_stream(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    declared: &Value,
) -> Result<Option<Created>, Refusal> {
    let changed = changed_properties(&resource.properties, declared);
    if changed
        .iter()
        .any(|property| !KINESIS_STREAM_IN_PLACE_PROPERTIES.contains(&property.as_str()))
    {
        return Ok(None);
    }
    let is_changed = |property: &str| changed.iter().any(|changed| changed == property);
    let properties = declared.as_object().cloned().unwrap_or_else(Map::new);
    let name = resource.physical_resource_id.clone();

    // Both whole-number readings happen BEFORE anything is sent, so a declaration this arm
    // cannot carry leaves the stream exactly as it was — the same order the create reads them
    // in.
    let declared_shards = kinesis_whole_number(&properties, "ShardCount")?;
    let declared_retention = kinesis_whole_number(&properties, KINESIS_RETENTION_PROPERTY)?;

    // Every call below publishes the same precondition — "For successful operation, the
    // resource must be in the ACTIVE state" — and each one that service carries out
    // asynchronously leaves the stream `UPDATING`, so the stream is waited for before each.
    let mut summary = settled_kinesis_stream(ctx, region, &name).await?;

    // The capacity mode first: `UpdateShardCount` is "only supported for a stream with a
    // provisioned mode" and the record-distribution strategy only for an on-demand one, so the
    // mode the declaration asks for has to be in force before either is sent.
    if is_changed("StreamModeDetails") {
        let wanted = declared_stream_mode(&properties, declared_shards);
        if summary
            .pointer("/StreamModeDetails/StreamMode")
            .and_then(Value::as_str)
            != Some(wanted)
        {
            // That call addresses the stream by its ARN rather than by its name, as the
            // strategy call does: the ARN is the one this service reports for the stream.
            let arn = reported_stream_arn(&summary)?;
            call_kinesis(
                ctx,
                region,
                "UpdateStreamMode",
                &serde_json::json!({
                    "StreamARN": arn,
                    "StreamModeDetails": { "StreamMode": wanted },
                }),
            )
            .await?;
            summary = settled_kinesis_stream(ctx, region, &name).await?;
        }
    }

    // "Updates the shard count of the specified stream to the specified number of shards": the
    // count the declaration now states, against the shards the stream has open — which is what
    // a declared count provisions. A declaration that states NO count asks for no count in
    // particular: an on-demand stream's shards are that service's to manage, so nothing is
    // sent for one.
    if is_changed("ShardCount") {
        if let Some(target) = declared_shards {
            if summary.get("OpenShardCount").and_then(Value::as_i64) != Some(i64::from(target)) {
                call_kinesis(
                    ctx,
                    region,
                    "UpdateShardCount",
                    &serde_json::json!({
                        "StreamName": &name,
                        "TargetShardCount": target,
                        "ScalingType": KINESIS_UNIFORM_SCALING,
                    }),
                )
                .await?;
                summary = settled_kinesis_stream(ctx, region, &name).await?;
            }
        }
    }

    // The retention window: the one the declaration now states, or the window a stream carries
    // when nothing asks for another ("The default value is 24") where it states none. Which of
    // the two calls carries it is decided by the window the stream carries NOW — one lengthens
    // it and the other shortens it, and each refuses a request in the other direction.
    if is_changed(KINESIS_RETENTION_PROPERTY) {
        let wanted = declared_retention.unwrap_or(KINESIS_DEFAULT_RETENTION_HOURS);
        let in_force = summary
            .get(KINESIS_RETENTION_PROPERTY)
            .and_then(Value::as_i64);
        if in_force != Some(i64::from(wanted)) {
            let operation = if in_force.is_some_and(|hours| i64::from(wanted) < hours) {
                "DecreaseStreamRetentionPeriod"
            } else {
                "IncreaseStreamRetentionPeriod"
            };
            call_kinesis(
                ctx,
                region,
                operation,
                &serde_json::json!({ "StreamName": &name, "RetentionPeriodHours": wanted }),
            )
            .await?;
            summary = settled_kinesis_stream(ctx, region, &name).await?;
        }
    }

    // The record-distribution strategy, which "determines how Amazon Kinesis Data Streams
    // distributes records across the shards in a stream": the one the declaration now states,
    // or the documented default where it states none. A read of a stream reports the member
    // only for a capacity mode that carries the setting at all, so a stream reporting none is
    // one this strategy is not in force on.
    if is_changed(KINESIS_RECORD_DISTRIBUTION_PROPERTY) {
        let wanted = properties
            .get(KINESIS_RECORD_DISTRIBUTION_PROPERTY)
            .and_then(scalar_text)
            .unwrap_or_else(|| KINESIS_DEFAULT_RECORD_DISTRIBUTION.to_string());
        if summary
            .get(KINESIS_RECORD_DISTRIBUTION_PROPERTY)
            .and_then(Value::as_str)
            != Some(wanted.as_str())
        {
            let arn = reported_stream_arn(&summary)?;
            call_kinesis(
                ctx,
                region,
                "UpdateStreamRecordDistributionStrategy",
                &serde_json::json!({
                    "StreamARN": arn,
                    KINESIS_RECORD_DISTRIBUTION_PROPERTY: wanted,
                }),
            )
            .await?;
            summary = settled_kinesis_stream(ctx, region, &name).await?;
        }
    }

    // Server-side encryption: a declaration that asks for it has `StartStreamEncryption` turn
    // it on under the key it names, and one that no longer asks for it has
    // `StopStreamEncryption` take it off — which is the state a stream nothing encrypted is in.
    if is_changed(KINESIS_STREAM_ENCRYPTION_PROPERTY) {
        match properties.get(KINESIS_STREAM_ENCRYPTION_PROPERTY) {
            Some(encryption) => {
                let (Some(encryption_type), Some(key_id)) = (
                    encryption.get("EncryptionType").and_then(scalar_text),
                    encryption.get("KeyId").and_then(scalar_text),
                ) else {
                    // Both members are required by the type, so a declaration carrying
                    // neither describes no encryption that could be turned on.
                    return Err(Refusal {
                        code: MISSING_PROPERTY_CODE.to_string(),
                        message: format!(
                            "{KINESIS_STREAM}'s {KINESIS_STREAM_ENCRYPTION_PROPERTY} declares no \
                             EncryptionType and KeyId"
                        ),
                    });
                };
                call_kinesis(
                    ctx,
                    region,
                    "StartStreamEncryption",
                    &serde_json::json!({
                        "StreamName": &name,
                        "EncryptionType": encryption_type,
                        "KeyId": key_id,
                    }),
                )
                .await?;
            }
            // "A stream nothing has encrypted has no encryption to disable": the call is made
            // only where the stream really carries encryption, under the type and the key THAT
            // SERVICE reports for it — the state being undone.
            None => {
                let encryption_type = summary
                    .get("EncryptionType")
                    .and_then(Value::as_str)
                    .unwrap_or(KINESIS_ENCRYPTION_NONE);
                let key_id = summary.get("KeyId").and_then(Value::as_str);
                if encryption_type != KINESIS_ENCRYPTION_NONE {
                    call_kinesis(
                        ctx,
                        region,
                        "StopStreamEncryption",
                        &serde_json::json!({
                            "StreamName": &name,
                            "EncryptionType": encryption_type,
                            "KeyId": key_id,
                        }),
                    )
                    .await?;
                }
            }
        }
    }

    // The stream is the one the stack created, under the same name: its ARN is the one the
    // create already recorded, so this reports no attribute of its own.
    Ok(Some(Created::default()))
}

/// The capacity mode one declaration asks for: the `StreamMode` it states, or the one its shard
/// count implies where it states none — provisioned for a declaration that provisions shards,
/// on-demand for one that leaves them to the service. The same reading `CreateStream` applies
/// to the request the create sends, so one declaration cannot mean two things.
fn declared_stream_mode(properties: &Map<String, Value>, shards: Option<i32>) -> &'static str {
    match properties
        .get("StreamModeDetails")
        .and_then(|details| details.get("StreamMode"))
        .and_then(scalar_text)
        .as_deref()
    {
        Some(KINESIS_STREAM_MODE_ON_DEMAND) => KINESIS_STREAM_MODE_ON_DEMAND,
        Some(KINESIS_STREAM_MODE_PROVISIONED) => KINESIS_STREAM_MODE_PROVISIONED,
        // A mode outside the two that service models is one no call could put in force, so
        // the declaration is read as the create reads a declaration stating none.
        _ if shards.is_some() => KINESIS_STREAM_MODE_PROVISIONED,
        _ => KINESIS_STREAM_MODE_ON_DEMAND,
    }
}

/// The ARN one reported summary carries, which is how the two calls that address a stream by
/// its ARN reach it. A summary carrying none describes no stream those calls could name.
fn reported_stream_arn(summary: &Value) -> Result<String, Refusal> {
    summary
        .get("StreamARN")
        .and_then(Value::as_str)
        .map(ToString::to_string)
        .ok_or_else(|| Refusal {
            code: UNIDENTIFIED_FAILURE.to_string(),
            message: "the stream carries no StreamARN".to_string(),
        })
}

/// The `StreamDescriptionSummary` Amazon Kinesis Data Streams reports for the stream once it is
/// out of the transient status a call left it in — the state every call this module makes
/// publishes as its own precondition.
///
/// A wait that runs out answers the last summary read: what a stream still coming up owes its
/// caller is that service's own refusal of the next call rather than one invented here. A
/// stream that service no longer holds is ITS refusal too, propagated as it worded it, rather
/// than read as a stream with no configuration.
async fn settled_kinesis_stream(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    name: &str,
) -> Result<Value, Refusal> {
    let request = serde_json::json!({ "StreamName": name });
    let mut reported = Value::Null;
    for _ in 0..KINESIS_STREAM_CHECKS {
        let answer = call_kinesis(ctx, region, "DescribeStreamSummary", &request).await?;
        reported = reported_member(&answer, "StreamDescriptionSummary");
        let status = kinesis_stream_status(&reported);
        if status != KINESIS_STREAM_CREATING && status != KINESIS_STREAM_UPDATING {
            return Ok(reported);
        }
        ::tokio::time::sleep(KINESIS_STREAM_CHECK_INTERVAL).await;
    }
    Ok(reported)
}
