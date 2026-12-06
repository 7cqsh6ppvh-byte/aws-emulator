// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for the OTHER half of a bucket's Object Lock rule — its
//! `DefaultEventHold` — and for the periods inside a `DefaultRetention` container whose
//! values the rule cannot use.
//!
//! Every assertion drives a real HTTP request through the router (the harness and the
//! subresource helpers are [`super::bucket_object_lock_configuration`]'s), so what is pinned
//! is the wire behaviour — status, payload, error code, message — and not any handler's
//! internals.
//!
//! The rules under test, with their sources:
//!
//! * "The default event hold duration to be applied to new objects placed in the specified
//!   bucket. When configured, new objects will automatically have an event hold enabled with
//!   this duration" (`DefaultRetention$DefaultEventHold`), stated in days or in years
//!   (`EventHoldDuration$Days` / `$Years`): the duration round-trips through
//!   `GetObjectLockConfiguration` in the unit it was put in, and every object written into
//!   the bucket afterwards reports an ENABLED event hold of that duration — through
//!   `GetObjectRetention` and through the `x-amz-object-lock-event-hold*` headers of a read.
//! * "You can set one or both" (`ObjectLockRule$DefaultRetention`): a rule may name a default
//!   event hold with no default retention period beside it, a period with no hold, or both,
//!   and each is recorded and applied as given.
//! * A `DefaultRetention` whose document VALIDATES and whose period the rule cannot use is a
//!   refused ARGUMENT, not a malformed document: a count that is not positive is HTTP 400
//!   `InvalidArgument` "Default retention period must be a positive integer value." — on the
//!   retention period and on the event hold duration alike, the two periods that container
//!   carries. A period stated in both units at once is a document that does NOT validate
//!   ("you cannot specify Days and Years at the same time"), so it stays HTTP 400
//!   `MalformedXML`. A refused put writes nothing either way, so the rule in force before it
//!   is still the one the bucket carries.
//!
//! The rows differ along what those rules generalise over: which half of the rule the
//! configuration names, the unit each period is stated in and the count it names, and — for
//! the refusals — which member carries the unusable value and which bound it breaks.

use aws_smithy_types::date_time::Format;
use service_com_amazonaws_s3_amazons3::state::{
    content_md5, COMPLIANCE_RETENTION_MODE, DEFAULT_RETENTION_PERIOD_NOT_POSITIVE_MESSAGE,
    EVENT_HOLD_ON_STATUS, GOVERNANCE_RETENTION_MODE, INVALID_ARGUMENT_CODE, MALFORMED_XML_CODE,
    MALFORMED_XML_MESSAGE, OBJECT_LOCK_ENABLED_STATUS,
};
use smithy_server_runtime::MultiServiceRouter;

use super::bucket_lifecycle::{router, Answer};
use super::bucket_object_lock_configuration::{
    configuration_payload, get_object_lock_configuration, put_object_lock_configuration,
    versioned_bucket,
};
use super::object_and_tagging_roundtrip::{put_object, text};
use super::object_encryption::head_object;
use super::object_retention::{get_object_retention, now_seconds};

/// The bytes the write that states its own Object Lock stores, with the integrity header that
/// write needs beside it: "the `Content-MD5` or `x-amz-sdk-checksum-algorithm` header is
/// required for any request to upload an object with a retention period configured using
/// Amazon S3 Object Lock" (`PutObjectRequest$ContentMD5`).
const PAYLOAD: &[u8] = b"own-lock-payload";

/// That header, computed from [`PAYLOAD`] rather than written out, so the two cannot drift.
fn payload_integrity_header() -> (&'static str, &'static str) {
    static DIGEST: ::std::sync::OnceLock<String> = ::std::sync::OnceLock::new();
    (
        "content-md5",
        DIGEST.get_or_init(|| content_md5(PAYLOAD)).as_str(),
    )
}

/// The unit a period inside a `DefaultRetention` container is stated in: the two
/// `EventHoldDuration` and the default retention period both publish
/// (`smithy_query(query="shape",shape="EventHoldDuration")` reports `Days` and `Years`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Unit {
    /// `Days`.
    Days,
    /// `Years`.
    Years,
}

impl Unit {
    /// The element name this unit's count is carried in.
    fn element(self) -> &'static str {
        match self {
            Self::Days => "Days",
            Self::Years => "Years",
        }
    }

    /// The `EventHoldDuration` member a read must report the count in, and the one it must
    /// leave absent: exactly one of the pair, because that is the unit the put named.
    fn reported(self, count: i32) -> (Option<String>, Option<String>) {
        match self {
            Self::Days => (Some(count.to_string()), None),
            Self::Years => (None, Some(count.to_string())),
        }
    }
}

/// The `Rule` element a case puts: a `DefaultRetention` naming the mode and period it carries
/// (when any) and the `DefaultEventHold` duration it carries (when any).
fn rule_element(
    retention: Option<(&str, Unit, i32)>,
    event_hold: Option<(Unit, i32)>,
) -> String {
    let mut body = String::from("<Rule><DefaultRetention>");
    if let Some((mode, unit, count)) = retention {
        body.push_str(&format!("<Mode>{mode}</Mode>"));
        body.push_str(&count_element(unit, count));
    }
    if let Some((unit, count)) = event_hold {
        body.push_str(&format!(
            "<DefaultEventHold>{}</DefaultEventHold>",
            count_element(unit, count)
        ));
    }
    body.push_str("</DefaultRetention></Rule>");
    body
}

/// One count, in the element its unit is carried in.
fn count_element(unit: Unit, count: i32) -> String {
    format!("<{0}>{count}</{0}>", unit.element())
}

/// The whole configuration a case puts: Object Lock enabled, with the rule the case describes.
fn configuration(
    retention: Option<(&str, Unit, i32)>,
    event_hold: Option<(Unit, i32)>,
) -> String {
    configuration_payload(
        Some(OBJECT_LOCK_ENABLED_STATUS),
        Some(&rule_element(retention, event_hold)),
    )
}

/// Place `payload` on `bucket` and fail the test unless the service accepted it — the setup
/// every row that reads a configuration back needs.
async fn given_configuration(router: &MultiServiceRouter, bucket: &str, payload: &str) -> Answer {
    let placed = put_object_lock_configuration(router, bucket, &[], payload).await;
    assert_eq!(
        placed.status, 200,
        "the configuration {payload:?} must be accepted first, got {} with body {:?}",
        placed.status,
        text(&placed)
    );
    placed
}

/// One row of the round-trip table: the case name, the bucket it configures, and the two
/// halves of the rule it names.
struct Row {
    case: &'static str,
    bucket: &'static str,
    retention: Option<(&'static str, Unit, i32)>,
    event_hold: Option<(Unit, i32)>,
}

/// The table of rules every row of which must round-trip unchanged and hold the objects
/// written after it.
///
/// The rows differ along what "you can set one or both" generalises over: a rule naming only
/// a default event hold, one naming it beside a period, the unit each is stated in (both of
/// the two the model publishes) and the count it names.
fn round_trip_rows() -> Vec<Row> {
    vec![
        Row {
            case: "an event hold of one day and no period at all",
            bucket: "event-hold-default-day",
            retention: None,
            event_hold: Some((Unit::Days, 1)),
        },
        Row {
            case: "an event hold of three years and no period at all",
            bucket: "event-hold-default-years",
            retention: None,
            event_hold: Some((Unit::Years, 3)),
        },
        Row {
            case: "an event hold of thirty days beside a governance period in days",
            bucket: "event-hold-default-with-days",
            retention: Some((GOVERNANCE_RETENTION_MODE, Unit::Days, 30)),
            event_hold: Some((Unit::Days, 7)),
        },
        Row {
            case: "an event hold of one year beside a compliance period in years",
            bucket: "event-hold-default-with-years",
            retention: Some((COMPLIANCE_RETENTION_MODE, Unit::Years, 2)),
            event_hold: Some((Unit::Years, 1)),
        },
        Row {
            case: "a period with no event hold at all",
            bucket: "event-hold-default-none",
            retention: Some((GOVERNANCE_RETENTION_MODE, Unit::Days, 5)),
            event_hold: None,
        },
    ]
}

/// The `Rule` element naming a `DefaultRetention` with a MODE and a default event hold and no
/// period at all: the hold carries the span it runs for, so the rule needs no period beside
/// it, and the mode is the one its locks run in — the same pairing an object write's own event
/// hold needs (`x-amz-object-lock-mode` "is required when x-amz-object-lock-event-hold is
/// supplied").
fn mode_and_event_hold_rule(mode: &str, unit: Unit, count: i32) -> String {
    configuration_payload(
        Some(OBJECT_LOCK_ENABLED_STATUS),
        Some(&format!(
            "<Rule><DefaultRetention><Mode>{mode}</Mode><DefaultEventHold>{}\
             </DefaultEventHold></DefaultRetention></Rule>",
            count_element(unit, count)
        )),
    )
}

#[tokio::test]
async fn a_default_event_hold_under_a_mode_with_no_period_round_trips_and_holds_new_objects() {
    let router = router();

    // Both modes and both units, so the pairing is pinned over the whole published catalog
    // rather than on one spelling of it.
    let rows = [
        (
            "governance with a hold of two days",
            "event-hold-mode-only-days",
            GOVERNANCE_RETENTION_MODE,
            Unit::Days,
            2,
        ),
        (
            "compliance with a hold of one year",
            "event-hold-mode-only-years",
            COMPLIANCE_RETENTION_MODE,
            Unit::Years,
            1,
        ),
    ];

    for (case, name, mode, unit, count) in rows {
        versioned_bucket(&router, name).await;
        given_configuration(&router, name, &mode_and_event_hold_rule(mode, unit, count)).await;

        // The rule reads back as it was put: the mode, no period at all, and the hold's own
        // duration in the unit it was stated in.
        let read = get_object_lock_configuration(&router, name, &[]).await;
        assert_eq!(
            read.element("Mode"),
            Some(mode.to_string()),
            "case {case:?}: the read must report the Mode that was put, got body {:?}",
            text(&read)
        );
        let hold = read.element("DefaultEventHold").unwrap_or_else(|| {
            panic!(
                "case {case:?}: the read must report the DefaultEventHold that was put, got \
                 body {:?}",
                text(&read)
            )
        });
        let (expected_days, expected_years) = unit.reported(count);
        assert_eq!(
            (
                super::bucket_lifecycle::elements_of(&hold, "Days")
                    .into_iter()
                    .next(),
                super::bucket_lifecycle::elements_of(&hold, "Years")
                    .into_iter()
                    .next(),
            ),
            (expected_days.clone(), expected_years.clone()),
            "case {case:?}: the read must report the hold's duration in the unit it was put \
             in, got {hold:?}"
        );

        // And the object written afterwards is held: the hold is enabled for that duration,
        // and no period was configured, so the version carries no retention mode of its own.
        let key = "held-under-mode-only.bin";
        put_object(&router, name, key, b"payload", &[]).await;
        let head = head_object(&router, name, key).await;
        assert_eq!(
            (
                head.header("x-amz-object-lock-event-hold"),
                head.header("x-amz-object-lock-event-hold-duration-days"),
                head.header("x-amz-object-lock-event-hold-duration-years"),
            ),
            (
                Some(EVENT_HOLD_ON_STATUS.to_string()),
                expected_days,
                expected_years
            ),
            "case {case:?}: the new object must be held for the rule's duration, got {:?}",
            head.header("x-amz-object-lock-event-hold")
        );
        assert_eq!(
            head.header("x-amz-object-lock-mode"),
            None,
            "case {case:?}: a rule naming no period locks the version for none, got {:?}",
            head.header("x-amz-object-lock-mode")
        );
    }
}

#[tokio::test]
async fn a_write_that_states_its_own_object_lock_is_not_placed_under_the_rules_default() {
    let router = router();
    let name = "event-hold-default-overridden";
    versioned_bucket(&router, name).await;
    given_configuration(
        &router,
        name,
        &configuration(
            Some((GOVERNANCE_RETENTION_MODE, Unit::Days, 9)),
            Some((Unit::Days, 3)),
        ),
    )
    .await;

    // A write that names its own retention is stored with THAT lock: the rule's default is
    // what locks a write naming none, so neither the rule's period nor its event hold
    // reaches this version.
    let key = "own-retention.bin";
    let until = ::aws_smithy_types::DateTime::from_secs(now_seconds() + 7 * 24 * 60 * 60)
        .fmt(Format::DateTime)
        .expect("the case's own retain-until instant must render as a date-time");
    let written = put_object(
        &router,
        name,
        key,
        PAYLOAD,
        &[
            payload_integrity_header(),
            ("x-amz-object-lock-mode", COMPLIANCE_RETENTION_MODE),
            ("x-amz-object-lock-retain-until-date", until.as_str()),
        ],
    )
    .await;
    assert_eq!(
        written.status, 200,
        "the write naming its own lock must be served, got {} with body {:?}",
        written.status,
        text(&written)
    );

    let head = head_object(&router, name, key).await;
    assert_eq!(
        head.header("x-amz-object-lock-mode"),
        Some(COMPLIANCE_RETENTION_MODE.to_string()),
        "the version must carry the mode the write named, got {:?}",
        head.header("x-amz-object-lock-mode")
    );
    assert_eq!(
        (
            head.header("x-amz-object-lock-event-hold"),
            head.header("x-amz-object-lock-event-hold-duration-days"),
        ),
        (None, None),
        "a write that states its own Object Lock is not also placed under the rule's default \
         event hold, got {:?} and {:?}",
        head.header("x-amz-object-lock-event-hold"),
        head.header("x-amz-object-lock-event-hold-duration-days")
    );

    // While a write naming NO lock of its own is placed under both halves of the rule.
    let defaulted = "no-lock-named.bin";
    put_object(&router, name, defaulted, b"payload", &[]).await;
    let head = head_object(&router, name, defaulted).await;
    assert_eq!(
        (
            head.header("x-amz-object-lock-mode"),
            head.header("x-amz-object-lock-event-hold"),
            head.header("x-amz-object-lock-event-hold-duration-days"),
        ),
        (
            Some(GOVERNANCE_RETENTION_MODE.to_string()),
            Some(EVENT_HOLD_ON_STATUS.to_string()),
            Some("3".to_string())
        ),
        "a write naming no lock must take the whole rule, got body {:?}",
        text(&head)
    );
}

#[tokio::test]
async fn a_default_event_hold_round_trips_and_holds_the_objects_written_after_it() {
    let router = router();

    // The table must span both units a duration can be stated in, so it cannot quietly stop
    // covering one the model publishes.
    let units: Vec<Unit> = round_trip_rows()
        .iter()
        .filter_map(|row| row.event_hold.map(|(unit, _)| unit))
        .collect();
    assert!(
        units.contains(&Unit::Days) && units.contains(&Unit::Years),
        "the table must cover both units an EventHoldDuration can be stated in, got {units:?}"
    );

    for row in round_trip_rows() {
        let Row {
            case,
            bucket: name,
            retention,
            event_hold,
        } = row;
        versioned_bucket(&router, name).await;
        given_configuration(&router, name, &configuration(retention, event_hold)).await;

        // The configuration reads back exactly as it was put: the rule's period in the unit
        // it was stated in, and its default event hold duration in the unit that was stated
        // in.
        let read = get_object_lock_configuration(&router, name, &[]).await;
        assert_eq!(
            read.status, 200,
            "case {case:?}: expected HTTP 200 from GetObjectLockConfiguration, got {} with \
             body {:?}",
            read.status,
            text(&read)
        );
        assert_eq!(
            read.element("Mode"),
            retention.map(|(mode, _, _)| mode.to_string()),
            "case {case:?}: the read must report exactly the Mode that was put, got body {:?}",
            text(&read)
        );
        let hold_element = read.element("DefaultEventHold");
        match event_hold {
            None => assert_eq!(
                hold_element, None,
                "case {case:?}: a rule naming no default event hold must report none, got \
                 {hold_element:?}"
            ),
            Some((unit, count)) => {
                let hold = hold_element.unwrap_or_else(|| {
                    panic!(
                        "case {case:?}: the read must report the DefaultEventHold that was \
                         put, got body {:?}",
                        text(&read)
                    )
                });
                let (expected_days, expected_years) = unit.reported(count);
                assert_eq!(
                    (
                        super::bucket_lifecycle::elements_of(&hold, "Days")
                            .into_iter()
                            .next(),
                        super::bucket_lifecycle::elements_of(&hold, "Years")
                            .into_iter()
                            .next(),
                    ),
                    (expected_days, expected_years),
                    "case {case:?}: the read must report the duration in the unit it was put \
                     in and nothing in the other, got {hold:?}"
                );
            }
        }

        // "New objects will automatically have an event hold enabled with this duration": the
        // version written after the configuration carries it, and both readers of a version
        // report it.
        let key = "written-after.bin";
        let written = put_object(&router, name, key, b"payload", &[]).await;
        assert_eq!(
            written.status, 200,
            "case {case:?}: the object must be written, got {} with body {:?}",
            written.status,
            text(&written)
        );

        let (expected_days, expected_years) = match event_hold {
            None => (None, None),
            Some((unit, count)) => unit.reported(count),
        };
        let expected_status = event_hold.map(|_| EVENT_HOLD_ON_STATUS.to_string());

        let head = head_object(&router, name, key).await;
        assert_eq!(
            head.header("x-amz-object-lock-event-hold"),
            expected_status,
            "case {case:?}: the read must report the event hold the bucket's rule placed, got \
             {:?}",
            head.header("x-amz-object-lock-event-hold")
        );
        assert_eq!(
            (
                head.header("x-amz-object-lock-event-hold-duration-days"),
                head.header("x-amz-object-lock-event-hold-duration-years"),
            ),
            (expected_days.clone(), expected_years.clone()),
            "case {case:?}: the read must report the hold's duration in the unit the rule \
             states it in, got {:?} and {:?}",
            head.header("x-amz-object-lock-event-hold-duration-days"),
            head.header("x-amz-object-lock-event-hold-duration-years")
        );

        let reported = get_object_retention(&router, name, key, "", &[]).await;
        assert_eq!(
            reported.status, 200,
            "case {case:?}: a version under a hold or a default retention must report its \
             Object Lock state, got {} with body {:?}",
            reported.status,
            text(&reported)
        );
        assert_eq!(
            reported.element("EventHold"),
            expected_status,
            "case {case:?}: the retention subresource must report the same hold the headers \
             do, got body {:?}",
            text(&reported)
        );
        assert_eq!(
            (reported.element("Days"), reported.element("Years")),
            (expected_days, expected_years),
            "case {case:?}: the retention subresource must report the hold's duration in the \
             unit the rule states it in, got body {:?}",
            text(&reported)
        );
        // The period is the rule's own: a rule naming none leaves the version with no mode.
        assert_eq!(
            reported.element("Mode"),
            retention.map(|(mode, _, _)| mode.to_string()),
            "case {case:?}: the version's retention mode must be the rule's, got body {:?}",
            text(&reported)
        );
    }
}

/// One row of the refusal table: the case name, the rule it puts, and the code and
/// `<Message>` the refusal must carry.
type RefusalRow = (&'static str, String, &'static str, &'static str);

/// Every `DefaultRetention` the rule cannot be read out of, in the two classes S3 answers:
/// a count outside the positive range the members publish — on the retention period and on
/// the event hold duration alike — is the refused ARGUMENT, while a period stated in both
/// units at once is a document that does not validate against the published schema.
fn refusal_rows() -> Vec<RefusalRow> {
    vec![
        (
            "a period of zero days",
            configuration(Some((GOVERNANCE_RETENTION_MODE, Unit::Days, 0)), None),
            INVALID_ARGUMENT_CODE,
            DEFAULT_RETENTION_PERIOD_NOT_POSITIVE_MESSAGE,
        ),
        (
            "a period of zero years",
            configuration(Some((COMPLIANCE_RETENTION_MODE, Unit::Years, 0)), None),
            INVALID_ARGUMENT_CODE,
            DEFAULT_RETENTION_PERIOD_NOT_POSITIVE_MESSAGE,
        ),
        (
            "a period of negative days",
            configuration(Some((GOVERNANCE_RETENTION_MODE, Unit::Days, -1)), None),
            INVALID_ARGUMENT_CODE,
            DEFAULT_RETENTION_PERIOD_NOT_POSITIVE_MESSAGE,
        ),
        (
            "a period of negative years",
            configuration(Some((COMPLIANCE_RETENTION_MODE, Unit::Years, -30)), None),
            INVALID_ARGUMENT_CODE,
            DEFAULT_RETENTION_PERIOD_NOT_POSITIVE_MESSAGE,
        ),
        (
            "an event hold duration of zero days",
            configuration(None, Some((Unit::Days, 0))),
            INVALID_ARGUMENT_CODE,
            DEFAULT_RETENTION_PERIOD_NOT_POSITIVE_MESSAGE,
        ),
        (
            "an event hold duration of negative years",
            configuration(None, Some((Unit::Years, -2))),
            INVALID_ARGUMENT_CODE,
            DEFAULT_RETENTION_PERIOD_NOT_POSITIVE_MESSAGE,
        ),
        (
            "a period in both units at once beside a default event hold",
            configuration_payload(
                Some(OBJECT_LOCK_ENABLED_STATUS),
                Some(
                    "<Rule><DefaultRetention><Mode>COMPLIANCE</Mode><Days>2</Days>\
                     <Years>2</Years><DefaultEventHold><Days>1</Days></DefaultEventHold>\
                     </DefaultRetention></Rule>",
                ),
            ),
            MALFORMED_XML_CODE,
            MALFORMED_XML_MESSAGE,
        ),
        (
            "an event hold duration in both units at once",
            configuration_payload(
                Some(OBJECT_LOCK_ENABLED_STATUS),
                Some(
                    "<Rule><DefaultRetention><DefaultEventHold><Days>1</Days>\
                     <Years>1</Years></DefaultEventHold></DefaultRetention></Rule>",
                ),
            ),
            MALFORMED_XML_CODE,
            MALFORMED_XML_MESSAGE,
        ),
    ]
}

#[tokio::test]
async fn a_default_retention_period_the_rule_cannot_use_is_refused_and_writes_nothing() {
    let router = router();
    let name = "event-hold-default-refusals";
    versioned_bucket(&router, name).await;

    // A rule IS in force before each refusal, so what a refused put leaves behind can be
    // read: it writes nothing, so the configuration stays exactly the one placed here.
    let in_force = configuration(
        Some((GOVERNANCE_RETENTION_MODE, Unit::Days, 4)),
        Some((Unit::Days, 2)),
    );
    given_configuration(&router, name, &in_force).await;

    for (case, payload, code, message) in refusal_rows() {
        let refused = put_object_lock_configuration(&router, name, &[], &payload).await;
        assert_eq!(
            refused.status, 400,
            "case {case:?}: expected HTTP 400, got {} with body {:?}",
            refused.status,
            text(&refused)
        );
        assert_eq!(
            refused.error_code(),
            code,
            "case {case:?}: expected the code {code:?}, got {:?}",
            refused.error_code()
        );
        assert_eq!(
            refused.error_message(),
            message,
            "case {case:?}: expected that class's published sentence {message:?}, got {:?}",
            refused.error_message()
        );

        // Nothing was written: the rule the bucket carried before the refusal is still in
        // force, its default event hold included.
        let read = get_object_lock_configuration(&router, name, &[]).await;
        assert_eq!(
            (
                read.element("Mode"),
                read.element("Days"),
                read.element("DefaultEventHold"),
            ),
            (
                Some(GOVERNANCE_RETENTION_MODE.to_string()),
                Some("4".to_string()),
                Some("<Days>2</Days>".to_string()),
            ),
            "case {case:?}: a refused put must leave the rule in force untouched, got body \
             {:?}",
            text(&read)
        );
    }
}
