// SPDX-License-Identifier: CC0-1.0

//! The DELIVERY of a report into the destination its definition names, and the status of
//! that delivery every read of the definition reports.
//!
//! A Cost and Usage Report is not written by a caller: the service itself writes it into the
//! Amazon S3 bucket the definition names, on a schedule the definition starts, and reports
//! how the last one went — "a two element dictionary with a `lastDelivery` and `lastStatus`
//! key whose values describe the date and status of the last delivered report for a
//! particular report definition" (`smithy_query(shape="ReportStatus")`). So a delivery is
//! work this service OWES every definition it accepts, and the three outcomes the modelled
//! `LastStatus` names ([`LAST_STATUS_VALUES`]) are the three verdicts its destination can
//! give it: no such bucket, a bucket whose policy does not permit the write, and a write
//! that happened.
//!
//! WHEN a delivery happens is the CLOCK's, not a caller's: the operations that accept a
//! definition record the instant the next delivery falls due
//! ([`StoredReport::next_delivery_due`]) and [`materialise_due_deliveries`] performs
//! whatever that stored instant has already made due, against the clock of the emulator the
//! store belongs to ([`::service_common::clock`]). Nothing sleeps for one, and a report whose
//! first delivery is not due yet has no delivery recorded against it, so a read of it reports
//! what [`StoredReport::delivery_status`] — the one statement of the read path's rule —
//! computes for such a report.
//!
//! WHAT A DELIVERY WRITES is the report's MANIFEST ([`manifest`]), into the destination
//! bucket of the Amazon S3 service mounted on this same engine — an object that service's
//! own `GetObject` then serves, so the delivery this service reports as having succeeded is
//! one whose artifact really is in the bucket. The manifest states what this service holds
//! about the report; it lists NO data file, because the report's data files hold the
//! account's cost and usage line items and this emulator holds none of those, so a report
//! covering no line item is delivered as its manifest alone rather than as a file of
//! invented usage.

use ::std::time::{Duration, Instant, SystemTime};

use crate::ops::types::ReportDefinition;

use super::{
    delivery_destination, report_timestamp, service_state, DeliveryDestination, ReportDelivery,
    StoredReport,
};

/// How long after the call that accepts a definition the next delivery of its report falls
/// due, and how long after one delivery the next one does.
///
/// An EMULATOR-CHOSEN span: AWS publishes only that a report is delivered on the cadence its
/// `TimeUnit` states, which is a span no test and no client of an emulator can wait out. It
/// is deliberately non-zero, so a caller reading a definition straight after creating it
/// still observes the report before its first delivery, and short enough that a client
/// watching the destination bucket does not wait long for one. A caller that has to cross it
/// without waiting advances the emulator's clock ([`::service_common::clock::advance`]).
pub const DELIVERY_INTERVAL: Duration = Duration::from_secs(3);

/// The `LastStatus` of a delivery whose file IS in the destination bucket.
///
/// One of the modelled `LastStatus` values (`smithy_query(shape="LastStatus")`), as
/// [`LAST_STATUS_VALUES`] lists them.
pub const LAST_STATUS_SUCCESS: &str = "SUCCESS";

/// The `LastStatus` of a delivery the destination bucket's policy does not permit.
pub const LAST_STATUS_ERROR_PERMISSIONS: &str = "ERROR_PERMISSIONS";

/// The `LastStatus` of a delivery whose destination bucket does not exist, so there is
/// nothing for this service to write the report into.
pub const LAST_STATUS_ERROR_NO_BUCKET: &str = "ERROR_NO_BUCKET";

/// The path under the destination bucket a report's files are delivered below: the
/// definition's `S3Prefix` as a path segment, and nothing at all for a definition that
/// states none.
///
/// "The prefix that Amazon Web Services adds to the report name when Amazon Web Services
/// delivers the report" (the modelled doc for `S3Prefix`). The separators are this
/// service's, so a prefix written with leading or trailing slashes names the same place as
/// one without them. Shared with the grant check, so the path a delivery is judged on is the
/// path it writes under ([`super::validate_delivery_grant`]).
pub fn delivery_prefix(definition: &ReportDefinition) -> String {
    match definition.s3_prefix.trim_matches('/') {
        "" => String::new(),
        prefix => format!("{prefix}/"),
    }
}

/// When the delivery that follows `now` falls due: one [`DELIVERY_INTERVAL`] after it, or
/// `now` itself for a monotonic clock that cannot reach that far.
///
/// The ONE statement of the schedule's rule, which the constant's documentation states
/// governs both the delivery an accepting call owes and the delivery that follows a
/// performed one: both scheduling paths derive their next due instant here
/// ([`delivery_falls_due`] and [`StoredReport::record_delivery`]), so a change to the
/// cadence or to the saturation cannot leave the two on different rules.
fn next_due_after(now: Instant) -> Instant {
    now.checked_add(DELIVERY_INTERVAL).unwrap_or(now)
}

/// When the next delivery of a report whose definition is accepted NOW falls due.
///
/// Read off the emulator's clock rather than the process clock, so a caller can hold the
/// span open or cross it deliberately.
pub fn delivery_falls_due<Eng: Send + Sync + 'static>(engine: &Eng) -> Instant {
    next_due_after(::service_common::clock::now(engine))
}

impl StoredReport {
    /// Start this report's delivery schedule: its next delivery falls due at `due_at`.
    ///
    /// Called by every operation that accepts a definition for the report, because the
    /// destination the next delivery is judged against is the one the definition now names.
    pub fn schedule_delivery(&mut self, due_at: Instant) {
        self.next_delivery_due = Some(due_at);
    }

    /// Record the delivery that fell due at `due_at` and ended `status`, and schedule the
    /// next one for the instant the schedule's rule puts after `now` ([`next_due_after`]).
    ///
    /// A report whose schedule has moved on since `due_at` records nothing: that delivery
    /// has already been performed, so two passes racing on one due delivery leave exactly
    /// what one pass would have.
    pub fn record_delivery(&mut self, due_at: Instant, status: &str, now: Instant) {
        if self.next_delivery_due != Some(due_at) {
            return;
        }
        self.last_delivery = Some(ReportDelivery {
            // The instant the service performed the delivery, which is what the report's
            // `lastDelivery` states.
            at: SystemTime::now(),
            status: status.to_string(),
        });
        self.next_delivery_due = Some(next_due_after(now));
    }
}

/// Perform every delivery this store's schedule has already made due.
///
/// Called by the read that reports a report's delivery status, so what it reports is the
/// outcome of the deliveries the schedule owed as of the instant of the read — a change the
/// clock had already made due, not one the read itself caused. Three steps, with at most one
/// store locked at a time:
///
/// 1. this service's store reports which reports a delivery is due for;
/// 2. each of those deliveries is performed with this service's lock RELEASED, so the
///    destination's own store can be locked to judge and to write;
/// 3. this service's store records what each delivery did.
///
/// The two stores are never locked at once, in either order, so no pair of services on this
/// engine can deadlock on them. A report renamed or deleted in between records nothing,
/// because the recording looks the report up again by the name the delivery was for.
///
/// WHAT ONE PASS COSTS is bounded by the store rather than by the request: an account holds
/// at most [`super::MAX_REPORTS`] definitions, so a pass performs at most that many
/// deliveries, each one read of a bucket's policy and one manifest of a bounded size.
pub fn materialise_due_deliveries<Eng: Send + Sync + 'static>(engine: &Eng) {
    let Some(state) = service_state(engine) else {
        return;
    };
    let now = ::service_common::clock::now(engine);
    let due: Vec<(String, Instant, ReportDefinition)> = {
        let store = state.lock();
        store
            .reports
            .iter()
            .filter_map(|report| {
                let due_at = report.next_delivery_due?;
                (due_at <= now).then(|| {
                    (
                        report.definition.report_name.clone(),
                        due_at,
                        report.definition.clone(),
                    )
                })
            })
            .collect()
    };
    if due.is_empty() {
        return;
    }
    let performed: Vec<(String, Instant, &'static str)> = due
        .into_iter()
        .filter_map(|(report_name, due_at, definition)| {
            perform_delivery(engine, &definition).map(|status| (report_name, due_at, status))
        })
        .collect();
    let mut store = state.lock();
    for (report_name, due_at, status) in performed {
        if let Some(report) = store.get_mut(&report_name) {
            report.record_delivery(due_at, status, now);
        }
    }
}

/// Perform ONE delivery of `definition`, and answer the modelled `LastStatus` it ended with
/// — or `None` for a delivery whose outcome nothing establishes, which is recorded as no
/// delivery at all rather than as a status for work that did not happen.
///
/// The destination is judged again at delivery, by the same reading the create and the update
/// judge it with ([`delivery_destination`]): the grant that lets this service write lives on
/// the bucket's policy, and the bucket may have gone or the grant may have been taken off it
/// since the definition was accepted — which is a delivery the destination refused, and the
/// two failing `LastStatus` values are what report it.
fn perform_delivery<Eng: Send + Sync + 'static>(
    engine: &Eng,
    definition: &ReportDefinition,
) -> Option<&'static str> {
    match delivery_destination(engine, definition) {
        // With no object store on this engine, neither the bucket's absence nor its policy
        // is established, so there is no verdict to report.
        DeliveryDestination::Unreadable => {
            ::tracing::warn!(
                report_name = %definition.report_name,
                "no object store is reachable from this engine, so no delivery of this report \
                 was performed"
            );
            None
        }
        DeliveryDestination::Missing => Some(LAST_STATUS_ERROR_NO_BUCKET),
        DeliveryDestination::Ungranted => Some(LAST_STATUS_ERROR_PERMISSIONS),
        DeliveryDestination::Granted => write_manifest(engine, definition),
    }
}

/// Write the report's manifest into the destination bucket, and answer what that write makes
/// of the delivery.
///
/// [`LAST_STATUS_SUCCESS`] once the object store HOLDS the object, so a delivery this
/// service reports as successful is one the bucket's own reads serve. A bucket that has gone
/// between the policy read and the write is the missing destination the write found, and a
/// write the object store refused for a condition of its own is no verdict on the
/// destination: nothing is recorded for it and the delivery stays due.
fn write_manifest<Eng: Send + Sync + 'static>(
    engine: &Eng,
    definition: &ReportDefinition,
) -> Option<&'static str> {
    let delivered_at = SystemTime::now();
    let body = manifest(definition, delivered_at);
    let key = manifest_key(definition);
    let objects = ::service_com_amazonaws_s3_amazons3::state::service_state(engine)?;
    let written = {
        let mut store = objects.lock();
        store.put_object(
            &definition.s3_bucket,
            &key,
            ::service_com_amazonaws_s3_amazons3::state::Object::stored(
                body,
                Some(MANIFEST_CONTENT_TYPE.to_string()),
            ),
        )
    };
    match written {
        Some(
            ::service_com_amazonaws_s3_amazons3::state::ObjectWrite::Created
            | ::service_com_amazonaws_s3_amazons3::state::ObjectWrite::Replaced,
        ) => Some(LAST_STATUS_SUCCESS),
        None => Some(LAST_STATUS_ERROR_NO_BUCKET),
        Some(refusal) => {
            ::tracing::warn!(
                bucket = %definition.s3_bucket,
                ?refusal,
                "the destination bucket did not take the manifest of a report delivery"
            );
            None
        }
    }
}

/// The media type of the manifest object: it is a JSON document.
const MANIFEST_CONTENT_TYPE: &str = "application/json";

/// The file name of a report's manifest, under the path the report is delivered at.
const MANIFEST_SUFFIX: &str = "-Manifest.json";

/// The key a delivery of `definition` writes the report's manifest at:
/// `<S3Prefix>/<ReportName>/<ReportName>-Manifest.json`.
///
/// The prefix comes first ([`delivery_prefix`]), the report's own name under it, and the
/// manifest is named after the report: that is where a Cost and Usage Report's manifest is
/// delivered, so a client that knows the definition knows the key without being told it.
fn manifest_key(definition: &ReportDefinition) -> String {
    format!(
        "{}{}/{}{MANIFEST_SUFFIX}",
        delivery_prefix(definition),
        definition.report_name,
        definition.report_name
    )
}

/// The manifest one delivery of `definition` writes, as of `delivered_at`.
///
/// It states what this service HOLDS about the report: the account the report is delivered
/// for, the report's name, the destination bucket, the billing period the delivery covers
/// ([`billing_period`]) and the compression the report's files carry. The members that list
/// the FILES of the delivery are empty, because a report's data files hold the account's cost
/// and usage line items and this emulator holds none: a report covering no line item is
/// delivered as this manifest and no file, rather than as a file of usage nothing measured.
fn manifest(definition: &ReportDefinition, delivered_at: SystemTime) -> Vec<u8> {
    let (start, end) = billing_period(delivered_at);
    ::serde_json::json!({
        "account": ::engine::emulator_account_id(),
        "reportName": definition.report_name,
        "bucket": definition.s3_bucket,
        "billingPeriod": { "start": start, "end": end },
        "compression": definition.compression,
        "reportKeys": [],
        "additionalArtifactKeys": [],
    })
    .to_string()
    .into_bytes()
}

/// The billing period `delivered_at` falls in: the first instant of its calendar month and
/// the first instant of the next one, each stated in the form this service states a report
/// timestamp in ([`report_timestamp`]).
///
/// The calendar arithmetic is `chrono`'s, so the month a delivery falls in and the month
/// after it are the calendar's rather than a count of days kept here. An instant no calendar
/// month can be derived for is stated as no period at all rather than as a made-up one.
fn billing_period(delivered_at: SystemTime) -> (Option<String>, Option<String>) {
    use ::chrono::{DateTime, Datelike, Months, TimeZone, Utc};

    let delivered: DateTime<Utc> = delivered_at.into();
    let Some(start) = Utc
        .with_ymd_and_hms(delivered.year(), delivered.month(), 1, 0, 0, 0)
        .single()
    else {
        return (None, None);
    };
    let end = start.checked_add_months(Months::new(1));
    (
        report_timestamp(start.into()),
        end.and_then(|end| report_timestamp(end.into())),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::types::LAST_STATUS_VALUES;

    /// Every outcome a delivery reports is a value the MODEL publishes, so a renamed enum
    /// value cannot leave this service reporting a status no client knows.
    #[test]
    fn every_delivery_outcome_is_a_modelled_last_status() {
        for status in [
            LAST_STATUS_SUCCESS,
            LAST_STATUS_ERROR_PERMISSIONS,
            LAST_STATUS_ERROR_NO_BUCKET,
        ] {
            assert!(
                LAST_STATUS_VALUES.contains(&status),
                "case {status:?}: expected a modelled LastStatus value, which are \
                 {LAST_STATUS_VALUES:?}"
            );
        }
    }

    /// The manifest is delivered under the prefix the definition names, whatever slashes
    /// that prefix is written with, and directly under the bucket for a definition that
    /// names none.
    #[test]
    fn the_manifest_key_is_the_report_name_under_the_definition_prefix() {
        let cases = [
            ("", "a-report/a-report-Manifest.json"),
            ("cur", "cur/a-report/a-report-Manifest.json"),
            ("cur/", "cur/a-report/a-report-Manifest.json"),
            ("/teams/finance/", "teams/finance/a-report/a-report-Manifest.json"),
        ];
        for (prefix, expected) in cases {
            let definition = ReportDefinition {
                report_name: "a-report".to_string(),
                s3_prefix: prefix.to_string(),
                ..Default::default()
            };
            assert_eq!(
                manifest_key(&definition),
                expected,
                "case prefix {prefix:?}: expected the manifest at {expected:?}, got {:?}",
                manifest_key(&definition)
            );
        }
    }

    /// The billing period a delivery covers is the calendar month of the delivery: rows span
    /// the epoch, a month that rolls into the next YEAR, a leap February and the month after
    /// it, so the arithmetic is pinned over the calendar rather than over one instant.
    #[test]
    fn the_billing_period_is_the_calendar_month_the_delivery_falls_in() {
        let cases = [
            ("the epoch", 0_u64, "19700101T000000Z", "19700201T000000Z"),
            (
                "a December instant",
                1_767_139_200,
                "20251201T000000Z",
                "20260101T000000Z",
            ),
            (
                "a leap day",
                1_709_210_096,
                "20240201T000000Z",
                "20240301T000000Z",
            ),
            (
                "the month after a leap February",
                1_709_300_000,
                "20240301T000000Z",
                "20240401T000000Z",
            ),
        ];
        for (case, seconds, start, end) in cases {
            let at = SystemTime::UNIX_EPOCH + Duration::from_secs(seconds);
            assert_eq!(
                billing_period(at),
                (Some(start.to_string()), Some(end.to_string())),
                "case {case:?}: expected the period {start}..{end}, got {:?}",
                billing_period(at)
            );
        }
    }

    /// The manifest states what the service holds about the report, and lists no data file:
    /// a report's data files hold cost and usage line items this emulator holds none of.
    #[test]
    fn the_manifest_states_the_report_it_was_delivered_for() {
        let definition = ReportDefinition {
            report_name: "manifest-report".to_string(),
            s3_bucket: "manifest-bucket".to_string(),
            compression: "GZIP".to_string(),
            ..Default::default()
        };
        let written = manifest(&definition, SystemTime::UNIX_EPOCH);
        let read: ::serde_json::Value =
            ::serde_json::from_slice(&written).expect("the manifest is a JSON document");
        assert_eq!(
            read,
            ::serde_json::json!({
                "account": ::engine::emulator_account_id(),
                "reportName": "manifest-report",
                "bucket": "manifest-bucket",
                "billingPeriod": {
                    "start": "19700101T000000Z",
                    "end": "19700201T000000Z",
                },
                "compression": "GZIP",
                "reportKeys": [],
                "additionalArtifactKeys": [],
            }),
            "case the manifest of a delivery at the epoch: got {read:?}"
        );
    }
}
