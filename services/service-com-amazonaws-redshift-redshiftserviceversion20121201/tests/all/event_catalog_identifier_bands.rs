// SPDX-License-Identifier: CC0-1.0

//! How the event catalog `DescribeEventCategories` publishes assigns a CATEGORY
//! to each of its events, end to end over the awsQuery wire.
//!
//! Every case drives a real HTTP request through the same `MultiServiceRouter`
//! the production router builds, and reads the served structure through the
//! scanner the `event_categories` suite owns rather than keeping a second copy
//! of it.
//!
//! The rule, asserted over the whole published table rather than over the one
//! source type a recorded request read: the published catalog numbers its events
//! in BANDS of a thousand by what the event reports — the 1000 band a
//! configuration change, 2000 a resource being managed, 3000 what a resource is
//! observed doing (or, where the event announces work still owed rather than
//! work observed, `pending`), 4000 access to a resource and 5000 work still owed
//! — and an event's band is what decides the category it is published under,
//! whatever its SEVERITY: an event reporting a failure is published ERROR inside
//! the band of what it reports, not moved into another band's category.
//!
//! What each event's description TEMPLATE says, that a selection filters the one
//! catalog, that one event of each source type is published as the catalog gives
//! it, and that the read stores nothing are the `event_categories` suite's rules
//! and are not restated here.

use crate::event_categories::{read_catalog, reported_catalog, CatalogEvent};
use crate::cluster_lifecycle::Emulator;

/// The form every published event identifier carries, the band being the number
/// after it.
///
/// Source: `smithy_query(query="shape", shape="EventInfoMap")` — `EventId` is
/// "The identifier of an Amazon Redshift event" — with the published Amazon
/// Redshift event catalog ("Amazon Redshift event categories and event
/// messages", Amazon Redshift Management Guide) giving every identifier as
/// `REDSHIFT-EVENT-<n>`.
const EVENT_ID_PREFIX: &str = "REDSHIFT-EVENT-";

/// Each band of the published identifier numbering, and the categories the
/// catalog admits for an event of that band.
///
/// Source: the published Amazon Redshift event catalog, whose identifiers are
/// grouped by what the event reports; the categories themselves are the
/// published vocabulary `smithy_query(query="doc",
/// shape="CreateEventSubscriptionMessage", member="EventCategories")` lists
/// ("Values: configuration, management, monitoring, security, pending"). The
/// 3000 band admits `pending` beside `monitoring` because an event of that band
/// that announces work Amazon Redshift still owes a resource — rather than work
/// it observed — is published as pending. Written out here rather than read off
/// the production table, so a miscategorised event fails this suite.
const IDENTIFIER_BANDS: [(u32, &[&str]); 5] = [
    (1000, &["configuration"]),
    (2000, &["management"]),
    (3000, &["monitoring", "pending"]),
    (4000, &["security"]),
    (5000, &["pending"]),
];

/// Published events the catalog read must report with exactly these categories
/// and this severity: one per band of [`IDENTIFIER_BANDS`], including BOTH
/// categories the 3000 band admits, and spanning four of the source types that
/// raise events.
///
/// Source: the published Amazon Redshift event catalog. The rows are the band
/// rule applied to single entries, including the ERROR-severity one — which is
/// published under the category of the band it reports in, not under the
/// category of whatever the reader expects an error to be about — and the pair
/// inside the one band that admits two categories, which the band rule alone
/// cannot tell apart. They are regression PINS on those entries rather than an
/// independent derivation of them: the rule itself is carried by the band test
/// above. Rows the `event_categories` suite already pins are not repeated here.
const NAMED_EVENTS: [(&str, &[&str], &str); 6] = [
    // A cluster's own configuration change, and its rename.
    ("REDSHIFT-EVENT-1200", &["configuration"], "INFO"),
    ("REDSHIFT-EVENT-2002", &["management"], "INFO"),
    // The 3000 band both ways: a snapshot's deletion reports work done, a
    // cluster's maintenance window announces work still owed.
    ("REDSHIFT-EVENT-3101", &["monitoring"], "INFO"),
    ("REDSHIFT-EVENT-3015", &["pending"], "INFO"),
    // A reservation being exchanged, and the cluster's ERROR event.
    ("REDSHIFT-EVENT-2302", &["management"], "INFO"),
    ("REDSHIFT-EVENT-4502", &["security"], "ERROR"),
];

/// Every event the catalog read reports, across every source type it publishes.
async fn published_events(emulator: &Emulator, case: &str) -> Vec<CatalogEvent> {
    let answer = read_catalog(emulator, None).await;
    assert_eq!(
        answer.status, 200,
        "case {case}: expected 200, got {} with body {}",
        answer.status, answer.body
    );
    let events: Vec<CatalogEvent> = reported_catalog(&answer.body)
        .into_iter()
        .flat_map(|entry| entry.events)
        .collect();
    assert!(
        events.len() > 1,
        "case {case}: expected the published events, got {} entry(ies) in body {}",
        events.len(),
        answer.body
    );
    events
}

/// The band `event_id` falls in: the thousand its number lies in.
fn band_of(case: &str, event_id: &str) -> u32 {
    let number = event_id
        .strip_prefix(EVENT_ID_PREFIX)
        .unwrap_or_else(|| panic!("case {case}: expected a {EVENT_ID_PREFIX}<n> identifier, got {event_id:?}"))
        .parse::<u32>()
        .unwrap_or_else(|_| panic!("case {case}: expected a {EVENT_ID_PREFIX}<n> identifier, got {event_id:?}"));
    number / 1000 * 1000
}

#[tokio::test]
async fn every_published_event_is_categorised_by_the_band_of_its_identifier() {
    let emulator = Emulator::new();
    let events = published_events(&emulator, "the whole catalog").await;

    // One case per published event, across every source type the catalog
    // carries: the categories it is published under are the ones its own band
    // admits, and an event published under no category at all would leave a
    // client subscribing by category unable to receive it.
    let mut per_band: Vec<(u32, usize)> = IDENTIFIER_BANDS
        .iter()
        .map(|(band, _)| (*band, 0usize))
        .collect();
    for event in &events {
        let event_id = event
            .event_id
            .clone()
            .unwrap_or_else(|| panic!("case the whole catalog: expected an EventId on {event:?}"));
        let case = format!("published event {event_id}");
        let band = band_of(&case, &event_id);
        let admitted = IDENTIFIER_BANDS
            .iter()
            .find(|(published, _)| *published == band)
            .map(|(_, categories)| *categories)
            .unwrap_or_else(|| {
                panic!(
                    "case {case}: expected an identifier in a published band {:?}, got band {band}",
                    IDENTIFIER_BANDS.map(|(published, _)| published)
                )
            });
        assert!(
            !event.categories.is_empty(),
            "case {case}: expected the categories of band {band} ({admitted:?}), got none"
        );
        for category in &event.categories {
            assert!(
                admitted.contains(&category.as_str()),
                "case {case}: expected a category of band {band} ({admitted:?}), got {category:?} \
                 on {event:?}"
            );
        }
        for (published, seen) in per_band.iter_mut() {
            if *published == band {
                *seen += 1;
            }
        }
    }

    // Every band of the rule is exercised by the table it is asserted over, so
    // no row of it passes by describing nothing the catalog publishes.
    for (band, seen) in per_band {
        assert!(
            seen > 0,
            "case band {band}: expected a published event in it, got none of {}",
            events.len()
        );
    }
}

#[tokio::test]
async fn the_catalog_publishes_each_named_event_with_its_own_category_and_severity() {
    let emulator = Emulator::new();
    let events = published_events(&emulator, "the whole catalog").await;

    // One row per named event: the catalog reports it exactly once, under the
    // categories and the severity the published catalog gives it.
    for (event_id, categories, severity) in NAMED_EVENTS {
        let case = format!("named event {event_id}");
        let published: Vec<&CatalogEvent> = events
            .iter()
            .filter(|event| event.event_id.as_deref() == Some(event_id))
            .collect();
        assert_eq!(
            published.len(),
            1,
            "case {case}: expected the catalog to publish it once, got {} time(s)",
            published.len()
        );
        let expected: Vec<String> = categories
            .iter()
            .map(|category| (*category).to_string())
            .collect();
        assert_eq!(
            (published[0].categories.clone(), published[0].severity.clone()),
            (expected.clone(), Some(severity.to_string())),
            "case {case}: expected {expected:?} / {severity}, got {:?}",
            published[0]
        );
    }
}
