// SPDX-License-Identifier: CC0-1.0

//! What becomes of an observation of a resource whose state a LATER observation has already
//! recorded.
//!
//! RULE: **a configuration item IS the state the resource was in at the instant it was
//! captured — `configurationItemCaptureTime` is "the time when the configuration recording was
//! initiated" for that item — so an observation whose own reading is older than the newest item
//! the inventory holds records no configuration item and replaces none: the later reading
//! stands.** What is recorded is therefore decided by WHEN a reading was taken and not by which
//! writer reached the store first, which is what two observations in flight at once — the
//! recording pass the clock owes and one a request performs inline
//! (`crate::state::recording`) — need in order not to leave the state read EARLIER recorded
//! after the state read later.
//!
//! The inventory's one writer is asked directly ([`ComAmazonawsConfigserviceStarlingdoveserviceState::record_discovered_resource`]),
//! because what distinguishes the rows is the ORDER two readings of the same resource are
//! written in, which no client can drive: the suites that record through the API
//! (`recorded_resource_config_history`) and through a running recorder over S3
//! (`recorded_configuration_item_capture_time`) exercise the same writer with readings whose
//! order happens to be the order they were taken in.
//!
//! The rows differ along what the rule generalises over: how the reading's instant stands to the
//! newest item's (before it, the same instant, after it), whether the reading's state differs
//! from the recorded one at all, and how many items the resource already has.

use std::collections::BTreeMap;
use std::time::{Duration, SystemTime};

use service_com_amazonaws_configservice_starlingdoveservice::state::{
    ComAmazonawsConfigserviceStarlingdoveserviceState, DiscoveredResourceEntry,
};

/// The resource the rows record, as an entry of
/// `com.amazonaws.configservice#ResourceType` and an id of that kind.
const RESOURCE_TYPE: &str = "AWS::DynamoDB::Table";
const RESOURCE_ID: &str = "superseded-observation-table";

/// The Region and recording frequency a projected configuration item reports; neither decides
/// anything below.
const REGION: &str = "us-east-1";
const FREQUENCY: &str = "CONTINUOUS";

/// The instants the rows read the resource at, spaced far enough apart that no two can be
/// confused: the first item's, the second's, and one between them, which is what a reading
/// taken before the newest item carries.
const FIRST: Duration = Duration::from_secs(1_700_000_000);
const BETWEEN: Duration = Duration::from_secs(1_700_000_030);
const SECOND: Duration = Duration::from_secs(1_700_000_060);
const THIRD: Duration = Duration::from_secs(1_700_000_090);

/// One reading of the resource: the configuration document it found, at the instant it was
/// taken.
fn reading(configuration: &str, at: Duration) -> DiscoveredResourceEntry {
    DiscoveredResourceEntry {
        resource_type: RESOURCE_TYPE.to_string(),
        resource_id: RESOURCE_ID.to_string(),
        resource_name: Some(RESOURCE_ID.to_string()),
        deleted_at: None,
        arn: None,
        schema_version_id: None,
        configuration: Some(configuration.to_string()),
        supplementary_configuration: BTreeMap::new(),
        tags: BTreeMap::new(),
        relationships: Vec::new(),
        first_recorded_at: Some(SystemTime::UNIX_EPOCH + at),
        last_recorded_at: Some(SystemTime::UNIX_EPOCH + at),
        history: Vec::new(),
    }
}

/// The capture instants of the resource's configuration items, oldest first, as the seconds
/// since the epoch each one carries.
fn captured_at(store: &ComAmazonawsConfigserviceStarlingdoveserviceState) -> Vec<i64> {
    let mut instants: Vec<i64> = store
        .discovered_resources
        .get(&(RESOURCE_TYPE.to_string(), RESOURCE_ID.to_string()))
        .map(|entry| entry.configuration_items(REGION, FREQUENCY))
        .unwrap_or_default()
        .iter()
        .filter_map(|item| {
            item.configuration_item_capture_time
                .map(|at| at.secs())
        })
        .collect();
    instants.sort_unstable();
    instants
}

/// The configuration the resource's CURRENT item records.
fn current_configuration(store: &ComAmazonawsConfigserviceStarlingdoveserviceState) -> String {
    store
        .discovered_resources
        .get(&(RESOURCE_TYPE.to_string(), RESOURCE_ID.to_string()))
        .and_then(|entry| entry.configuration.clone())
        .unwrap_or_default()
}

/// A store holding two items for the resource: the state read at [`FIRST`] and the one read at
/// [`SECOND`].
fn store_with_two_items() -> ComAmazonawsConfigserviceStarlingdoveserviceState {
    let mut store = ComAmazonawsConfigserviceStarlingdoveserviceState::default();
    store.record_discovered_resource(reading(r#"{"size": 1}"#, FIRST));
    store.record_discovered_resource(reading(r#"{"size": 2}"#, SECOND));
    store
}

/// RULE: an observation whose reading is older than the newest item the inventory holds records
/// no item and replaces none, whatever state it read; a reading taken at or after that instant
/// records an item exactly when the state it read is not the one already recorded.
#[test]
fn an_observation_older_than_the_newest_item_records_nothing() {
    // (case, the configuration the reading found, the instant it was taken at, the capture
    // instants the resource must then have, the configuration its current item must record)
    let rows: Vec<(&str, &str, Duration, Vec<i64>, &str)> = vec![
        (
            // The race the rule exists for: a reading taken between the two items, written
            // last. Recording it would leave the state read EARLIER as the resource's state.
            "a state read before the newest item, written after it",
            r#"{"size": 3}"#,
            BETWEEN,
            vec![FIRST.as_secs() as i64, SECOND.as_secs() as i64],
            r#"{"size": 2}"#,
        ),
        (
            // The same, for a reading that found the state the newest item already records:
            // nothing to record either way, and the item keeps its own instant.
            "the recorded state, read before the newest item",
            r#"{"size": 2}"#,
            BETWEEN,
            vec![FIRST.as_secs() as i64, SECOND.as_secs() as i64],
            r#"{"size": 2}"#,
        ),
        (
            // A reading as old as the resource's first item is older than the newest one too.
            "a state read as long ago as the first item",
            r#"{"size": 4}"#,
            FIRST,
            vec![FIRST.as_secs() as i64, SECOND.as_secs() as i64],
            r#"{"size": 2}"#,
        ),
        (
            // At the newest item's own instant: the reading is not older than it, so a state
            // that differs is the state the resource was in then and is recorded.
            "a differing state read at the newest item's own instant",
            r#"{"size": 5}"#,
            SECOND,
            vec![
                FIRST.as_secs() as i64,
                SECOND.as_secs() as i64,
                SECOND.as_secs() as i64,
            ],
            r#"{"size": 5}"#,
        ),
        (
            // And after it, which is the ordinary case: a new state, a new item.
            "a differing state read after the newest item",
            r#"{"size": 6}"#,
            THIRD,
            vec![
                FIRST.as_secs() as i64,
                SECOND.as_secs() as i64,
                THIRD.as_secs() as i64,
            ],
            r#"{"size": 6}"#,
        ),
        (
            // After it, in the state already recorded: no item, and the recorded one keeps the
            // instant it was captured at rather than taking this observation's.
            "the recorded state, read after the newest item",
            r#"{"size": 2}"#,
            THIRD,
            vec![FIRST.as_secs() as i64, SECOND.as_secs() as i64],
            r#"{"size": 2}"#,
        ),
    ];

    for (case, configuration, at, expected, current) in rows {
        let mut store = store_with_two_items();
        let before = captured_at(&store);
        assert_eq!(
            before,
            vec![FIRST.as_secs() as i64, SECOND.as_secs() as i64],
            "case {case:?}: the resource must start with its two recorded items, got {before:?}"
        );

        store.record_discovered_resource(reading(configuration, at));

        let after = captured_at(&store);
        assert_eq!(
            after, expected,
            "case {case:?}: expected the items captured at {expected:?}, got {after:?}"
        );
        let recorded = current_configuration(&store);
        assert_eq!(
            recorded, current,
            "case {case:?}: expected the current item to record {current:?}, got {recorded:?}"
        );
    }
}
