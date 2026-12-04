// SPDX-License-Identifier: CC0-1.0

//! The FRACTION a `@timestampFormat("date-time")` member keeps on the wire.
//!
//! # The rule under test
//!
//! A `date-time` member reports its instant at the fractional-second precision the value
//! HOLDS: every digit of that fraction, with the trailing zeros trimmed and with no fraction
//! at all when the instant falls on a whole second. The crate that renders the calendar
//! states a fraction at MICROSECOND width, so an instant held at a finer precision — a
//! published record written at nanosecond precision, say — would reach a client three digits
//! short of the value it carries, and a client that round-trips the instant and compares it
//! for equality would never match it again.
//!
//! # What the tables below generalise over
//!
//! 1. The rendering, over instants spanning every fraction width an RFC 3339 instant can
//!    carry: none at all, a single digit, millisecond and microsecond width, one digit past
//!    the microsecond, the whole nanosecond, a fraction whose trailing digits are zeros, and
//!    the smallest fraction an instant can hold.
//! 2. The published cross-region inference profiles end to end, whose rows carry both
//!    whole-second instants and one AWS revised at nanosecond precision — each read through
//!    `ListInferenceProfiles` and through `GetInferenceProfile`, so the listing and the read
//!    report one text.

use serde_json::Value;
use service_com_amazonaws_bedrock_amazonbedrockcontrolplaneservice as bedrock;

use bedrock::ops::types::date_time_wire::date_time_text;
use bedrock::state::CROSS_REGION_MODELS;

use crate::support::{emulator, label, Emulator, Reply, REGION};

/// `InferenceProfileType`'s value for a profile Amazon Bedrock defines
/// (`smithy_query(query="shape",shape="InferenceProfileType")`).
const SYSTEM_DEFINED: &str = "SYSTEM_DEFINED";

/// How many fractional-second digits a nanosecond-precision instant carries.
const NANOSECOND_DIGITS: usize = 9;

/// One row of the rendering table: the instant as RFC 3339 text, and the text a `date-time`
/// member must report for it.
struct FractionCase {
    /// What the row contributes: the fraction width it stands for.
    case: &'static str,
    /// The instant, as the text it is read from.
    held: &'static str,
    /// The text the member must carry for it.
    reported: &'static str,
}

const FRACTION_CASES: &[FractionCase] = &[
    FractionCase {
        case: "a whole second",
        held: "2024-11-04T18:02:21Z",
        reported: "2024-11-04T18:02:21Z",
    },
    FractionCase {
        case: "a single fractional digit",
        held: "2024-11-04T18:02:21.1Z",
        reported: "2024-11-04T18:02:21.1Z",
    },
    FractionCase {
        case: "millisecond width",
        held: "2024-11-04T18:02:21.191Z",
        reported: "2024-11-04T18:02:21.191Z",
    },
    FractionCase {
        case: "microsecond width, the finest the rendering crate states",
        held: "2024-11-04T18:02:21.191757Z",
        reported: "2024-11-04T18:02:21.191757Z",
    },
    FractionCase {
        case: "one digit past the microsecond",
        held: "2024-11-04T18:02:21.1917579Z",
        reported: "2024-11-04T18:02:21.1917579Z",
    },
    FractionCase {
        case: "nanosecond precision",
        held: "2024-11-04T18:02:21.191757959Z",
        reported: "2024-11-04T18:02:21.191757959Z",
    },
    FractionCase {
        case: "a fraction whose trailing digits are zeros",
        held: "2024-11-04T18:02:21.191000000Z",
        reported: "2024-11-04T18:02:21.191Z",
    },
    FractionCase {
        case: "the smallest fraction an instant can hold",
        held: "2024-11-04T18:02:21.000000001Z",
        reported: "2024-11-04T18:02:21.000000001Z",
    },
];

/// The instant `text` denotes, read with the same codec the wire reads a `date-time` with.
fn held(case: &str, text: &str) -> ::aws_smithy_types::DateTime {
    ::aws_smithy_types::DateTime::from_str(text, ::aws_smithy_types::date_time::Format::DateTime)
        .unwrap_or_else(|error| {
            panic!("case {case:?}: {text:?} does not parse as an RFC 3339 date-time: {error}")
        })
}

/// The fractional-second digits of an RFC 3339 instant, empty when it carries none.
fn fraction_of(instant: &str) -> &str {
    instant
        .strip_suffix('Z')
        .unwrap_or(instant)
        .split_once('.')
        .map_or("", |(_, fraction)| fraction)
}

#[test]
fn a_date_time_member_reports_every_digit_the_instant_holds() {
    for row in FRACTION_CASES {
        let case = row.case;
        let reported = date_time_text(&held(case, row.held)).unwrap_or_else(|error| {
            panic!("case {case:?}: {:?} must render as a date-time: {error}", row.held)
        });
        assert_eq!(
            reported, row.reported,
            "case {case:?}: expected the member to report {:?}, got {reported:?}",
            row.reported
        );
    }
}

async fn list_published(emu: &Emulator, region: &str) -> Reply {
    // `typeEquals` is bound to the `type` query parameter
    // (`smithy_query(query="operation",operation="ListInferenceProfiles")`).
    emu.call_in_region(
        region,
        "GET",
        &format!("/inference-profiles?type={SYSTEM_DEFINED}"),
        None,
    )
    .await
}

async fn get_published(emu: &Emulator, region: &str, identifier: &str) -> Reply {
    emu.call_in_region(
        region,
        "GET",
        &format!("/inference-profiles/{}", label(identifier)),
        None,
    )
    .await
}

fn text(row: &Value, member: &str) -> String {
    row.get(member)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

#[tokio::test]
async fn a_published_profile_reports_its_instants_at_the_precision_its_row_publishes() {
    let emu = emulator();
    let listing = list_published(&emu, REGION).await;
    assert_eq!(
        listing.status, 200,
        "ListInferenceProfiles must answer 200, got {} {:?}",
        listing.status, listing.body
    );
    let rows = listing
        .get("inferenceProfileSummaries")
        .as_array()
        .cloned()
        .unwrap_or_else(|| {
            panic!(
                "inferenceProfileSummaries must be a present array, got {:?}",
                listing.body
            )
        });

    let mut spanned = 0_usize;
    let mut at_nanosecond_precision = 0_usize;
    for published in CROSS_REGION_MODELS {
        let profile_id = format!("us.{}", published.model_id);
        // A model the us geography holds fewer than two copies of publishes no profile
        // there, and says nothing about the fraction of an instant.
        let Some(summary) = rows
            .iter()
            .find(|row| text(row, "inferenceProfileId") == profile_id)
        else {
            continue;
        };
        spanned += 1;
        let read = get_published(&emu, REGION, &profile_id).await;
        assert_eq!(
            read.status, 200,
            "case {profile_id:?}: GetInferenceProfile must report the published profile, got {} \
             {:?}",
            read.status, read.body
        );
        for (member, row_instant) in [
            ("createdAt", published.published_at),
            ("updatedAt", published.last_revised_at),
        ] {
            let reported = text(summary, member);
            assert_eq!(
                reported, row_instant,
                "case {profile_id:?} / {member}: the member reports the instant the published \
                 row carries, fraction included, expected {row_instant:?}, got {reported:?}"
            );
            assert_eq!(
                text(&read.body, member),
                reported,
                "case {profile_id:?} / {member}: the read and the listing report one text, got \
                 {:?} against {reported:?}",
                text(&read.body, member)
            );
            if fraction_of(row_instant).len() == NANOSECOND_DIGITS {
                at_nanosecond_precision += 1;
                assert_eq!(
                    fraction_of(&reported).len(),
                    NANOSECOND_DIGITS,
                    "case {profile_id:?} / {member}: a row published at nanosecond precision \
                     reports all {NANOSECOND_DIGITS} digits, got {reported:?}"
                );
            }
        }
    }

    assert!(
        spanned > 1,
        "the us geography must publish more than one profile for this suite to span the table, \
         got {spanned}"
    );
    assert!(
        at_nanosecond_precision > 0,
        "the published catalogue must carry a row revised at nanosecond precision, or this \
         suite says nothing about the digits past the microsecond"
    );
}
