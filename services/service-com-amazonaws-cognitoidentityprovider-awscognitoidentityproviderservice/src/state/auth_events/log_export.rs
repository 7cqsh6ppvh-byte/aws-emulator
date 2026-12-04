// SPDX-License-Identifier: CC0-1.0

//! Where the events a pool LOGS are also DELIVERED: the destinations its log delivery
//! configuration names.
//!
//! A pool with threat protection switched on logs every authentication, registration,
//! password change, recovery and code resend it serves ([`super`]), and that log is not only
//! readable through this service's own API: a pool can also EXPORT it. "User pools can export
//! user notification logs and, when threat protection is active, user-activity logs"
//! (`SetLogDeliveryConfiguration`), configured per event source —
//! `LogConfigurationType.EventSource` is "to send info-level logs about threat-protection
//! user activity in user pools with the Plus feature plan, set to `userAuthEvents`"
//! ([`USER_AUTH_EVENTS_SOURCE`]). So every event the pool logs is also one RECORD written
//! into each destination its `userAuthEvents` configuration names: a configuration a client
//! reads back as on and never receives a record from is a trail that does not exist, which is
//! indistinguishable from a pool nobody signed in to.
//!
//! # What is exported, and when
//!
//! The record is the LOGGED EVENT, rendered: the same event id, event type, outcome and
//! challenge results that `AdminListUserAuthEvents` serves for the same attempt, so the
//! exported trail and the pool's own event history cannot disagree about one sign-in. An
//! attempt that is NOT over exports nothing yet — the call that answers its outstanding
//! challenge finishes the event and exports the outcome — which is what makes one terminated
//! attempt exactly one record.
//!
//! Export is gated on the two things that make the logs available at all: the pool's feature
//! plan has to include the source ([`super::super::PLUS_USER_POOL_TIER`], which
//! `LogConfigurationType.EventSource` names) and its threat protection has to be active
//! ([`super::super::UserPool::add_ons_enabled`], which is also what makes the pool log the
//! event in the first place). The configuration is read at EMISSION time, so clearing
//! `LogConfigurations` stops the export for later attempts and re-setting it resumes them,
//! with no record for the attempts made in between.
//!
//! # Where the records go
//!
//! Into EVERY destination the pool's `userAuthEvents` configuration names, whichever of the
//! three kinds it is — "choose `INFO` with one of `CloudWatchLogsConfiguration`,
//! `FirehoseConfiguration`, or `S3Configuration`" (`LogConfigurationType.LogLevel`) — because
//! each of the three is a destination the account asked for the records in, and a
//! configuration a client reads back as on that receives nothing is a trail that does not
//! exist. Each kind is READ by its consumer in its own way, so the record has to arrive as
//! that consumer reads it ([`Destination`]):
//!
//! * a LOG GROUP takes it as one log event, through CloudWatch Logs' OWN ingest path
//!   ([`::service_common::cloudwatch_logs::delivered_into_held_group`], the one vended-logs
//!   write this tree makes into a group the ACCOUNT holds), so an exported record is an
//!   ingestion a reader of that group filters for;
//! * a BUCKET takes it as the OBJECT a reader of a bucket of vended logs lists and fetches —
//!   the gzipped newline-delimited log file this tree writes every such destination
//!   ([`::service_common::vended_logs::delivered_object`]), under the published object layout
//!   ([`delivered_object_key`]), which is the area the delivery's own grant on that bucket
//!   covers (`crate::ops::set_log_delivery_configuration`);
//! * a DELIVERY STREAM takes it as one PUT RECORD
//!   ([`::service_common::vended_logs::delivered_to_stream`]), which that stream then delivers
//!   to its own destination under its own buffering.
//!
//! Every destination is a resource of ANOTHER service, created by whoever owns it, so a pool
//! delivers into it and creates none.
//!
//! Delivery is BEST EFFORT, as every vended-logs write is: the call that produced the event
//! has already been answered, so a destination the account has since deleted loses the record
//! and is reported in tracing rather than failing anything.

use ::std::time::SystemTime;

use super::{Logged, Recorded};

/// `eventSource`'s value for the user-activity logs a pool with threat protection
/// exports: "to send info-level logs about threat-protection user activity in user pools
/// with the Plus feature plan, set to `userAuthEvents`"
/// (`LogConfigurationType.EventSource`).
pub const USER_AUTH_EVENTS_SOURCE: &str = "userAuthEvents";

/// The `eventSource` an exported record carries, which is the source above as the delivered
/// record names it.
const EXPORTED_EVENT_SOURCE: &str = "USER_AUTH_EVENTS";

/// Log what one call contributed to the event history of the user it was attempted for
/// ([`super::record`]), and export that event where the pool's log delivery points it.
///
/// The two are ONE step for every call that logs an event: a pool does not hold a trail it
/// does not export, and does not export a trail it did not log. Call it with no state guard
/// of this service held — the log is taken under its own lock, which is released before the
/// delivery, which awaits.
pub async fn record_and_export<Eng: Send + Sync + 'static>(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    engine: &Eng,
    logged: &Logged<'_>,
    at: SystemTime,
) {
    let Some(recorded) = super::record(engine, logged, at) else {
        return;
    };
    export(ctx, engine, &recorded, at).await;
}

/// Write `recorded` into each `userAuthEvents` destination the pool it belongs to names.
async fn export<Eng: Send + Sync + 'static>(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    engine: &Eng,
    recorded: &Recorded,
    at: SystemTime,
) {
    // An attempt a challenge is still outstanding for is not over: the call that answers
    // that challenge finishes this very event and exports its outcome, so exporting now
    // would make one attempt two records.
    if recorded.event_response == super::EVENT_RESPONSE_IN_PROGRESS {
        return;
    }
    let destinations = destinations(engine, &recorded.user_pool_id);
    if destinations.is_empty() {
        return;
    }
    let record = exported_record(recorded).to_string();
    for destination in destinations {
        let written = destination
            .take(ctx, &recorded.user_pool_id, at, &record)
            .await;
        if !written {
            ::tracing::warn!(
                destination = ?destination,
                "the destination this user pool's userAuthEvents delivery names did not take \
                 an exported authentication event"
            );
        }
    }
}

/// One destination a pool's `userAuthEvents` configuration names: the Region the service
/// that owns it is addressed in, and the resource the records are written into.
#[derive(Debug)]
struct Destination {
    /// The Region the destination is held in, which is what the write is addressed to.
    region: String,
    /// The resource the records are written into, and so how they are written.
    receiver: Receiver,
}

/// WHAT receives the records, which decides how one record arrives: each kind is read by its
/// consumer in its own way ([`super::log_export`]).
#[derive(Debug)]
enum Receiver {
    /// A CloudWatch Logs log group, by NAME.
    LogGroup(String),
    /// An Amazon Data Firehose delivery stream, by NAME.
    DeliveryStream(String),
    /// An Amazon S3 bucket, by NAME.
    Bucket(String),
}

impl Destination {
    /// Write `record` — the export of one event of the pool `user_pool_id`, logged at `at` —
    /// into this destination, as the consumer of this kind of destination reads one; `true`
    /// once it is there.
    ///
    /// Call it with NO state guard of this service held — it awaits.
    async fn take(
        &self,
        ctx: &::smithy_server_runtime::OperationContext<'_>,
        user_pool_id: &str,
        at: SystemTime,
        record: &str,
    ) -> bool {
        let records = [record.to_string()];
        match &self.receiver {
            Receiver::LogGroup(log_group) => {
                ::service_common::cloudwatch_logs::delivered_into_held_group(
                    ctx,
                    &self.region,
                    log_group,
                    // The stream is the pool whose activity the records report, so two pools
                    // exporting to one group stay separable in it.
                    user_pool_id,
                    &records,
                )
                .await
            }
            Receiver::DeliveryStream(delivery_stream) => {
                ::service_common::vended_logs::delivered_to_stream(
                    ctx,
                    &self.region,
                    delivery_stream,
                    &records,
                )
                .await
            }
            Receiver::Bucket(bucket) => {
                let key = delivered_object_key(&self.region, user_pool_id, at, record);
                ::service_common::vended_logs::delivered_object(
                    ctx,
                    &self.region,
                    bucket,
                    &key,
                    &records,
                )
                .await
            }
        }
    }
}

/// The destinations the pool `user_pool_id` exports its user-activity logs to, as its STORED
/// configuration names them, in the order the configuration names them.
///
/// Empty for a pool this service does not hold, for one whose feature plan does not include
/// the source or whose threat protection is not active, and for one whose configuration names
/// no destination for the source — in each case the account has asked for no such export.
fn destinations<Eng: Send + Sync + 'static>(engine: &Eng, user_pool_id: &str) -> Vec<Destination> {
    let Some(state) = crate::state::service_state(engine) else {
        return Vec::new();
    };
    let guard = state.lock();
    let Some(pool) = guard.pool(user_pool_id) else {
        return Vec::new();
    };
    if !crate::state::user_pool_tier_includes(
        &pool.user_pool_tier,
        crate::state::PLUS_USER_POOL_TIER,
    ) || !pool.add_ons_enabled()
    {
        return Vec::new();
    }
    pool.log_configurations
        .iter()
        .filter(|configuration| configuration.event_source == USER_AUTH_EVENTS_SOURCE)
        .flat_map(|configuration| configured_destinations(configuration, &pool.region))
        .collect()
}

/// The destinations one `userAuthEvents` entry names — at most one per kind, which is all a
/// configuration an accepted set stored can name.
///
/// WHICH resource each ARN names and WHICH Region it is addressed in are read where the set
/// that ACCEPTED the destination reads them
/// (`crate::ops::set_log_delivery_configuration::log_destinations`), so the accept path and
/// this write cannot address one resource differently; an ARN naming no such resource names
/// no destination here either.
fn configured_destinations(
    configuration: &crate::ops::types::LogConfigurationType,
    pool_region: &str,
) -> Vec<Destination> {
    use crate::ops::set_log_delivery_configuration::log_destinations;

    let mut destinations = Vec::new();
    let log_group_arn = configuration
        .cloud_watch_logs_configuration
        .as_ref()
        .and_then(|cloud_watch_logs| cloud_watch_logs.log_group_arn.as_deref());
    if let Some(arn) = log_group_arn {
        // The one reading of a log group destination's ARN this tree makes, which accepts
        // both forms of it — the group alone, and the group with everything under it.
        if let Some(log_group) = ::service_common::cloudwatch_logs::log_group_of_arn(arn) {
            destinations.push(Destination {
                region: log_destinations::log_group_destination_region(arn, pool_region)
                    .to_string(),
                receiver: Receiver::LogGroup(log_group.to_string()),
            });
        }
    }
    let stream_arn = configuration
        .firehose_configuration
        .as_ref()
        .and_then(|firehose| firehose.stream_arn.as_deref());
    if let Some(arn) = stream_arn {
        if let Some((delivery_stream, region)) =
            log_destinations::delivery_stream_destination(arn, pool_region)
        {
            destinations.push(Destination {
                region: region.to_string(),
                receiver: Receiver::DeliveryStream(delivery_stream.to_string()),
            });
        }
    }
    let bucket_arn = configuration
        .s3_configuration
        .as_ref()
        .and_then(|s3| s3.bucket_arn.as_deref());
    if let Some(arn) = bucket_arn {
        if let Some((bucket, region)) = log_destinations::bucket_destination(arn, pool_region) {
            destinations.push(Destination {
                region: region.to_string(),
                receiver: Receiver::Bucket(bucket.to_string()),
            });
        }
    }
    destinations
}

/// The first segment of every delivered log-file key, which is the prefix an audit pipeline
/// reads a bucket of vended logs under.
const LOG_FILE_ROOT_SEGMENT: &str = "AWSLogs";

/// The segment naming WHOSE logs a prefix holds: the service namespace of the resource the
/// records come from, which is what a vended-log delivery writes a sender's log files under
/// (`AWSLogs/<account-id>/<service>/…`, `DeliverySource$service` being "the Amazon Web
/// Services service that is sending logs").
const LOG_FILE_SERVICE_SEGMENT: &str = "cognito-idp";

/// What a delivered log file's name ends with: the exported records, gzipped — which is what
/// the write that frames them produces
/// ([`::service_common::vended_logs::delivered_object`]).
const LOG_FILE_SUFFIX: &str = ".log.gz";

/// The prefix every exported log file of this account's pools lands under in a destination
/// bucket: `AWSLogs/<account-id>/cognito-idp/<region>/`, with a trailing separator.
///
/// The one place this layout is written, which is also inside the area the delivery's own
/// grant on that bucket covers (`crate::ops::set_log_delivery_configuration`) — the area a
/// client reads an exported trail under.
fn delivered_object_prefix(region: &str) -> String {
    format!(
        "{LOG_FILE_ROOT_SEGMENT}/{account}/{LOG_FILE_SERVICE_SEGMENT}/{region}/",
        account = ::engine::emulator_account_id(),
    )
}

/// The key the object one exported record is delivered as takes: [`delivered_object_prefix`],
/// then the HOUR the record belongs to as a path, then the file's own name —
/// `<account-id>_cognito-idp_<region>_<user-pool-id>_<YYYYMMDDTHHmmZ>_<unique>.log.gz`.
///
/// The calendar fields are read as UTC by the maintained calendar crate, never by slicing a
/// rendered stamp. The file name carries what identifies the file: the account, the sending
/// service, the Region, the pool the records are of, the MINUTE they belong to, and a field
/// that tells two files of one minute apart ([`unique_field`]).
fn delivered_object_key(
    region: &str,
    user_pool_id: &str,
    at: SystemTime,
    record: &str,
) -> String {
    let account = ::engine::emulator_account_id();
    let calendar = ::chrono::DateTime::<::chrono::Utc>::from(at);
    let hour = calendar.format("%Y/%m/%d/%H");
    let minute = calendar.format("%Y%m%dT%H%MZ");
    let unique = unique_field(user_pool_id, at, record);
    format!(
        "{prefix}{hour}/\
         {account}_{LOG_FILE_SERVICE_SEGMENT}_{region}_{user_pool_id}_{minute}_{unique}\
         {LOG_FILE_SUFFIX}",
        prefix = delivered_object_prefix(region),
    )
}

/// The field one delivered object's name ends with, which tells two objects of the same
/// minute apart: a stable mixing of the pool the records are of, the instant they were logged
/// at and the record itself ([`::service_common::stable_hex_id`]).
///
/// DERIVED from those rather than drawn at random, so two records exported in the same minute
/// are two objects and neither overwrites the other, while a record that could be written
/// twice names one object rather than two copies of itself.
fn unique_field(user_pool_id: &str, at: SystemTime, record: &str) -> String {
    let nanos = at
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos());
    ::service_common::stable_hex_id(&[user_pool_id, &nanos.to_string(), record])
}

/// The record one logged event is exported as.
///
/// The fields are the ones a consumer of the trail reads an exported user-activity record by:
/// the SOURCE of the records, the resource they are about, and the event itself — its id, what
/// was attempted, the outcome it reached, the user it was attempted for (by name and by the
/// immutable id that identifies the user across a rename of that name), the pool and app
/// client it ran against, and the challenges that were checked, each as
/// `<ChallengeName>:<ChallengeResponse>`. Every value comes from the stored event or the pool
/// that holds it; nothing is reported that this service does not hold, which is why an event
/// logged for a call that models no app client carries no `clientId` rather than an empty one.
fn exported_record(recorded: &Recorded) -> ::serde_json::Value {
    let challenges: Vec<String> = recorded
        .challenge_responses
        .iter()
        .filter_map(|challenge| {
            let name = challenge.challenge_name.as_deref()?;
            let response = challenge.challenge_response.as_deref()?;
            Some(format!("{name}{CHALLENGE_RESULT_SEPARATOR}{response}"))
        })
        .collect();
    let mut message = ::serde_json::Map::new();
    for (member, value) in [
        ("eventId", &recorded.event_id),
        ("eventType", &recorded.event_type),
        ("eventResponse", &recorded.event_response),
        ("userName", &recorded.username),
        ("userSub", &recorded.user_sub),
        ("userPoolId", &recorded.user_pool_id),
    ] {
        message.insert(member.to_string(), ::serde_json::json!(value));
    }
    if let Some(client_id) = recorded.client_id.as_ref() {
        message.insert("clientId".to_string(), ::serde_json::json!(client_id));
    }
    message.insert("challenges".to_string(), ::serde_json::json!(challenges));
    ::serde_json::json!({
        "eventSource": EXPORTED_EVENT_SOURCE,
        "logSourceId": { "userPoolId": &recorded.user_pool_id },
        "message": ::serde_json::Value::Object(message),
    })
}

/// What joins a challenge's name to its result in an exported record's `challenges`.
const CHALLENGE_RESULT_SEPARATOR: &str = ":";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::types::ChallengeResponseType;

    /// One recorded event to render, with `challenge_responses` as the log holds them.
    fn recorded(
        event_response: &str,
        client_id: Option<&str>,
        challenge_responses: Vec<(&str, &str)>,
    ) -> Recorded {
        Recorded {
            user_pool_id: "us-east-1_exported".to_string(),
            client_id: client_id.map(str::to_string),
            username: "marker-user".to_string(),
            user_sub: "7f3b5e1a-0c2d-4f6b-8a91-2d3e4f5a6b7c".to_string(),
            event_id: "11111111-2222-3333-4444-555555555555".to_string(),
            event_type: super::super::EventType::SignIn.as_str().to_string(),
            event_response: event_response.to_string(),
            challenge_responses: challenge_responses
                .into_iter()
                .map(|(name, response)| ChallengeResponseType {
                    challenge_name: Some(name.to_string()),
                    challenge_response: Some(response.to_string()),
                })
                .collect(),
        }
    }

    /// RULE: an exported record names the source of the records, the pool they are about and
    /// the logged event itself, with each checked challenge as its name and its result.
    #[test]
    fn an_exported_record_renders_the_logged_event() {
        for (case, event_response, client_id, challenge_responses, expected_challenges) in [
            (
                "a completed sign-in",
                super::super::EVENT_RESPONSE_PASS,
                Some("1h57kf5cpq17m0eml12example"),
                vec![(
                    super::super::PASSWORD_CHALLENGE,
                    super::super::CHALLENGE_SUCCESS,
                )],
                vec!["Password:Success"],
            ),
            (
                "a refused sign-in",
                super::super::EVENT_RESPONSE_FAIL,
                Some("1h57kf5cpq17m0eml12example"),
                vec![(
                    super::super::PASSWORD_CHALLENGE,
                    super::super::CHALLENGE_FAILURE,
                )],
                vec!["Password:Failure"],
            ),
            (
                "a sign-in that answered a second factor as well",
                super::super::EVENT_RESPONSE_PASS,
                Some("1h57kf5cpq17m0eml12example"),
                vec![
                    (
                        super::super::PASSWORD_CHALLENGE,
                        super::super::CHALLENGE_SUCCESS,
                    ),
                    (super::super::MFA_CHALLENGE, super::super::CHALLENGE_SUCCESS),
                ],
                vec!["Password:Success", "Mfa:Success"],
            ),
            (
                "an event of a call that models no app client",
                super::super::EVENT_RESPONSE_PASS,
                None,
                Vec::new(),
                Vec::new(),
            ),
        ] {
            let recorded = recorded(event_response, client_id, challenge_responses);
            let record = exported_record(&recorded);
            assert_eq!(
                record.get("eventSource").and_then(::serde_json::Value::as_str),
                Some(EXPORTED_EVENT_SOURCE),
                "case {case:?}: expected the exported source, got {record}"
            );
            assert_eq!(
                record
                    .pointer("/logSourceId/userPoolId")
                    .and_then(::serde_json::Value::as_str),
                Some(recorded.user_pool_id.as_str()),
                "case {case:?}: expected the pool the records are about, got {record}"
            );
            for (member, expected) in [
                ("eventId", Some(recorded.event_id.as_str())),
                ("eventType", Some(recorded.event_type.as_str())),
                ("eventResponse", Some(recorded.event_response.as_str())),
                ("userName", Some(recorded.username.as_str())),
                ("userSub", Some(recorded.user_sub.as_str())),
                ("userPoolId", Some(recorded.user_pool_id.as_str())),
                ("clientId", recorded.client_id.as_deref()),
            ] {
                let found = record
                    .pointer(&format!("/message/{member}"))
                    .and_then(::serde_json::Value::as_str);
                assert_eq!(
                    found, expected,
                    "case {case:?}: expected message.{member} to be {expected:?}, got {found:?} \
                     in {record}"
                );
            }
            let found: Vec<&str> = record
                .pointer("/message/challenges")
                .and_then(::serde_json::Value::as_array)
                .map(|entries| {
                    entries
                        .iter()
                        .filter_map(::serde_json::Value::as_str)
                        .collect()
                })
                .unwrap_or_default();
            assert_eq!(
                found, expected_challenges,
                "case {case:?}: expected the challenges {expected_challenges:?}, got {found:?}"
            );
        }
    }
}
