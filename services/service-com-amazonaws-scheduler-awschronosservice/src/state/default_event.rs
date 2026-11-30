// SPDX-License-Identifier: CC0-1.0

//! The DEFAULT EVENT: what one occurrence hands a target whose schedule states no
//! `Target$Input`.
//!
//! `Target$Input` is "the text, or well-formed JSON, passed to the target" and is
//! OPTIONAL: a schedule that states none still invokes its target at every occurrence,
//! and what that invocation carries is EventBridge Scheduler's own event — the document
//! a consumer of such a schedule reads a scheduled firing from, and the documented way
//! to receive a `Scheduled Event` from this service. It is an AWS event envelope, with
//! the nine members every one of them carries:
//!
//! * `version`, `detail-type`, `source` and `detail` are FIXED: a scheduled firing is
//!   about nothing but the schedule, so its detail is the empty document and the rest
//!   name the envelope's version, the class of event this is and the service that
//!   published it ([`EVENT_VERSION`], [`SCHEDULED_EVENT_DETAIL_TYPE`],
//!   [`SCHEDULER_EVENT_SOURCE`], [`SCHEDULED_EVENT_DETAIL`]);
//! * `account` and `region` are the SCHEDULE's own, read off its ARN;
//! * `resources` names the one resource the event is about, which is the schedule
//!   itself;
//! * `time` is the occurrence's NOMINAL instant — the one the expression named and the
//!   one the scheduled-time context attribute carries, in that same form
//!   ([`super::invocation::scheduled_time_text`]), so the two can never disagree about
//!   when the occurrence was;
//! * `id` names the OCCURRENCE: a fresh identifier per occurrence, and the same one on
//!   every delivery of one occurrence, so a consumer deduplicates a redelivery by it
//!   ([`super::invocation`] mints it once per invocation and keeps it for every attempt
//!   of that invocation).
//!
//! Nothing of the schedule's configuration is folded in beyond those: a schedule that
//! states an `Input` is handed that text instead, with its context attributes
//! substituted, and the default event is built for no such schedule.

use std::time::SystemTime;

/// The `version` every AWS event envelope carries.
const EVENT_VERSION: &str = "0";

/// The `detail-type` a scheduled firing carries: what the event IS.
const SCHEDULED_EVENT_DETAIL_TYPE: &str = "Scheduled Event";

/// The `source` of an event this service published, which is its own event source name.
const SCHEDULER_EVENT_SOURCE: &str = "aws.scheduler";

/// The `detail` a scheduled firing carries: the occurrence is about nothing but the
/// schedule, so the detail is the empty document.
const SCHEDULED_EVENT_DETAIL: &str = "{}";

/// The default event one occurrence of `schedule_arn` hands its target.
///
/// `region` is the Region the schedule itself is in — the one the invocation is made in,
/// read off the schedule's own ARN ([`super::invocation`]) — and `event_id` names the
/// occurrence (see the module docs).
pub(crate) fn default_event(
    schedule_arn: &str,
    region: &str,
    at: SystemTime,
    event_id: &str,
) -> String {
    // The schedule's own account, as its ARN labels it: a schedule of another account is
    // reported under that account rather than under this emulator's.
    let account = ::service_common::arn::parse_of(schedule_arn, SCHEDULER_ARN_NAMESPACE)
        .map(|parsed| parsed.account)
        .filter(|account| !account.is_empty())
        .unwrap_or(::engine::emulator_account_id());
    ::serde_json::json!({
        "version": EVENT_VERSION,
        "id": event_id,
        "detail-type": SCHEDULED_EVENT_DETAIL_TYPE,
        "source": SCHEDULER_EVENT_SOURCE,
        "account": account,
        "time": super::invocation::scheduled_time_text(at),
        "region": region,
        "resources": [schedule_arn],
        "detail": SCHEDULED_EVENT_DETAIL,
    })
    .to_string()
}

/// The ARN namespace a schedule's own ARN carries, which is this service's
/// (`awsService.arnNamespace`).
const SCHEDULER_ARN_NAMESPACE: &str = "scheduler";

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    /// One instant, as seconds from the epoch.
    fn epoch(seconds: u64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(seconds)
    }

    /// The default event carries the nine members an AWS event envelope has, the four
    /// fixed values, and the schedule's own account, Region and ARN beside the
    /// occurrence's instant and id.
    ///
    /// The rows differ along the schedule the event is built FOR — its Region, its
    /// account, its group and its name — and along the occurrence's own instant.
    #[test]
    fn the_default_event_is_the_envelope_of_the_occurrence_it_was_built_for() {
        // (case, the schedule's ARN, the schedule's Region, the instant, the id, the
        //  `time` the event states)
        let rows: [(&str, &str, &str, SystemTime, &str, &str); 4] = [
            (
                "a schedule of the default group",
                "arn:aws:scheduler:eu-west-2:000000000000:schedule/default/nightly",
                "eu-west-2",
                epoch(1_893_456_000),
                "11111111-2222-3333-4444-555555555555",
                "2030-01-01T00:00:00Z",
            ),
            (
                "a schedule of another group, in another Region",
                "arn:aws:scheduler:us-east-1:000000000000:schedule/reports/hourly",
                "us-east-1",
                epoch(1_893_456_061),
                "66666666-7777-8888-9999-aaaaaaaaaaaa",
                "2030-01-01T00:01:01Z",
            ),
            (
                "a schedule of another account",
                "arn:aws:scheduler:ap-south-1:210987654321:schedule/default/sweep",
                "ap-south-1",
                epoch(1_000_000_000),
                "bbbbbbbb-cccc-dddd-eeee-ffffffffffff",
                "2001-09-09T01:46:40Z",
            ),
            (
                // A value that labels no Region at all: the schedule's own Region is
                // what the invocation holds for it, and that is what the event states.
                "an ARN carrying no Region label",
                "arn:aws:scheduler::000000000000:schedule/default/unlabelled",
                "eu-central-1",
                epoch(1_893_456_000),
                "12121212-3434-5656-7878-909090909090",
                "2030-01-01T00:00:00Z",
            ),
        ];
        for (case, schedule_arn, region, at, event_id, time) in rows {
            let built = default_event(schedule_arn, region, at, event_id);
            let event: ::serde_json::Value = ::serde_json::from_str(&built)
                .unwrap_or_else(|_| panic!("case {case:?}: expected a JSON event, got {built:?}"));
            let members: Vec<&str> = event
                .as_object()
                .unwrap_or_else(|| panic!("case {case:?}: expected a JSON object, got {built:?}"))
                .keys()
                .map(String::as_str)
                .collect();
            let mut expected = vec![
                "account",
                "detail",
                "detail-type",
                "id",
                "region",
                "resources",
                "source",
                "time",
                "version",
            ];
            let mut held = members.clone();
            held.sort_unstable();
            expected.sort_unstable();
            assert_eq!(
                held, expected,
                "case {case:?}: expected the event's nine members, got {members:?}"
            );
            let account = schedule_arn.split(':').nth(4).unwrap_or_default();
            // (the member, what the event is expected to state for it)
            let stated: [(&str, ::serde_json::Value); 9] = [
                ("version", ::serde_json::json!("0")),
                ("id", ::serde_json::json!(event_id)),
                ("detail-type", ::serde_json::json!("Scheduled Event")),
                ("source", ::serde_json::json!("aws.scheduler")),
                ("account", ::serde_json::json!(account)),
                ("time", ::serde_json::json!(time)),
                ("region", ::serde_json::json!(region)),
                ("resources", ::serde_json::json!([schedule_arn])),
                ("detail", ::serde_json::json!("{}")),
            ];
            for (member, expected) in stated {
                assert_eq!(
                    event[member], expected,
                    "case {case:?}: expected {member} to be {expected}, got {}",
                    event[member]
                );
            }
        }
    }
}
