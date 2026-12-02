// SPDX-License-Identifier: CC0-1.0

//! The budget the filters of ONE subscriber share, read where a client reads it: off the
//! `rpcv2Cbor` wire.
//!
//! RULE: the patterns of one `FilterConfiguration` share a single 4096-byte budget, so a
//! configuration whose patterns exceed it together is refused `400
//! InvalidInputException` with the fixed sentence `FilterConfiguration exceeds maximum
//! size of 4096 bytes` — whatever each pattern on its own would be admitted as, and
//! whichever call writes the configuration, the create that mints a subscriber or the
//! update that rewrites one. The refusal is decided from the request alone, so nothing is
//! written: the name stays free and `ListSubscribers` reports no such subscriber. The
//! model constrains only the PARTS (`Filter$Pattern` `@length 0..4096`,
//! `FilterConfiguration$Filters` `@length 1..50`), which is why a set inside the budget is
//! served and a set over it is not refused by any clause of the constraint envelope.
//!
//! The rows span that class rather than one recorded pair: they differ along the number of
//! filters (one, two), along how the bytes are distributed between them (all in one, half
//! each, one large and one small), and along which side of the budget the total falls — a
//! single pattern at the per-pattern maximum, which fills the budget exactly and is
//! served, two halves of it, which do not fit together, and a pair well inside it.
//!
//! Nothing here waits on the wall clock: the one wait is for a CONDITION (the bus
//! reporting `ACTIVE`), polled by the harness under a generous deadline. The wire harness,
//! the input builders and the refusal decoder are `modelled_input_refusal.rs`'s, reused
//! rather than copied.

use engine::InMemoryEngine;

use service_com_amazonaws_eventbridgev2_awseventsv2 as eventsv2;

use eventsv2::ops::create_subscriber::CreateSubscriber;
use eventsv2::ops::list_subscribers::ListSubscribers;
use eventsv2::ops::types::{
    Filter, FilterConfiguration, ListSubscribersInput, UpdateSubscriberInput,
};
use eventsv2::ops::update_subscriber::UpdateSubscriber;

use crate::modelled_input_refusal::{
    create_subscriber, refusal, rendered, with_client_token, Wire, INVALID_INPUT_EXCEPTION,
};

/// The status `InvalidInputException`'s own `@httpError` declares.
const INVALID_INPUT_STATUS: u16 = 400;

/// The budget the patterns of one configuration share, as the service holds it.
const MAX_FILTER_CONFIGURATION_BYTES: usize = eventsv2::state::MAX_FILTER_CONFIGURATION_BYTES;

/// `Filter$Pattern`'s own modelled `@length` maximum, which the shared budget has to admit
/// for a single filter: a bound the model declares is reachable.
/// Source: `smithy_query(query="shape", shape="Filter")`.
const FILTER_PATTERN_MAX: usize = 4096;

/// A page large enough to hold every subscriber these rows could have created.
const WHOLE_PAGE: i32 = 100;

/// An event pattern of exactly `bytes` bytes, comparing one field of the scoped event to
/// one padded value — the "event pattern, as a JSON string" `Filter$Pattern` documents.
fn event_pattern(bytes: usize) -> String {
    let envelope = r#"{"marker":[""]}"#;
    format!(r#"{{"marker":["{}"]}}"#, "p".repeat(bytes - envelope.len()))
}

/// The filters one row states, as `(scope, pattern byte count)` pairs.
fn filters(rows: &[(&str, usize)]) -> Vec<Filter> {
    rows.iter()
        .map(|(scope, bytes)| Filter {
            pattern: event_pattern(*bytes),
            scope: (*scope).to_string(),
        })
        .collect()
}

/// The configuration one row states.
fn configuration(rows: &[(&str, usize)]) -> FilterConfiguration {
    FilterConfiguration {
        language: None,
        filters: Some(filters(rows)),
    }
}

/// One row of the table: the case, the filters the configuration states as
/// `(scope, pattern byte count)` pairs, and whether the call stating them is served.
struct Row {
    case: &'static str,
    stated: Vec<(&'static str, usize)>,
    served: bool,
}

/// RULE over both calls that write a subscriber's filters: a set inside the shared budget
/// is served, a set over it is refused with the fixed sentence, and the refused call leaves
/// nothing behind.
#[tokio::test]
async fn one_filter_configurations_patterns_share_one_budget() {
    let wire = Wire::new();
    let bus = wire.active_bus("the filter budget", "filter-budget-bus").await;
    let refused_message =
        format!("FilterConfiguration exceeds maximum size of {MAX_FILTER_CONFIGURATION_BYTES} bytes");

    // One row per filter set the class spans.
    let rows: Vec<Row> = vec![
        Row {
            case: "one small pattern",
            stated: vec![("DATA", 64)],
            served: true,
        },
        Row {
            case: "one pattern at the per-pattern maximum, which fills the budget exactly",
            stated: vec![("DATA", FILTER_PATTERN_MAX)],
            served: true,
        },
        Row {
            case: "two small patterns, one per scope",
            stated: vec![("DATA", 64), ("METADATA", 64)],
            served: true,
        },
        Row {
            case: "two patterns filling half the budget each",
            stated: vec![
                ("DATA", MAX_FILTER_CONFIGURATION_BYTES / 2),
                ("METADATA", MAX_FILTER_CONFIGURATION_BYTES / 2),
            ],
            served: false,
        },
        Row {
            case: "one pattern just inside the budget beside a small one",
            stated: vec![
                ("DATA", MAX_FILTER_CONFIGURATION_BYTES - 32),
                ("METADATA", 64),
            ],
            served: false,
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let Row {
            case,
            stated,
            served,
        } = row;
        let name = format!("budget-subject-{index}");
        let mut input = create_subscriber(&name, &bus, None);
        input.filter_configuration = Some(configuration(stated));
        let (status, body) = wire
            .call::<CreateSubscriber<InMemoryEngine>>(&with_client_token(input))
            .await;

        if *served {
            assert_eq!(
                status,
                200,
                "case {case:?}: a set inside the shared budget must be served, got {status} with \
                 {:?}",
                rendered(&body)
            );
        } else {
            assert_eq!(
                status,
                INVALID_INPUT_STATUS,
                "case {case:?}: a set over the shared budget must be refused, got {status} with \
                 {:?}",
                rendered(&body)
            );
            let (code, message) = refusal(case, &body);
            assert_eq!(
                (code.as_str(), message.as_str()),
                (INVALID_INPUT_EXCEPTION, refused_message.as_str()),
                "case {case:?}: expected ({INVALID_INPUT_EXCEPTION:?}, {refused_message:?}), got \
                 ({code:?}, {message:?})"
            );
        }

        // What the call left behind, read back through the enumeration of the bus: the
        // subscriber of a served row, and nothing at all for a refused one.
        let listed = wire
            .ok::<ListSubscribers<InMemoryEngine>>(
                case,
                &ListSubscribersInput {
                    event_bus_arn: Some(bus.clone()),
                    name_prefix: Some(name.clone()),
                    next_token: None,
                    max_results: WHOLE_PAGE,
                },
            )
            .await;
        let names: Vec<String> = listed
            .subscribers
            .unwrap_or_default()
            .into_iter()
            .filter_map(|summary| summary.name)
            .collect();
        let expected: Vec<String> = if *served { vec![name.clone()] } else { Vec::new() };
        assert_eq!(
            names, expected,
            "case {case:?}: expected ListSubscribers to report {expected:?}, got {names:?}"
        );
    }

    // The same budget on the call that REWRITES a configuration: a subscriber whose
    // filters are inside it keeps delivering, and an update over it is refused.
    let case = "an update over the shared budget";
    let name = "budget-update-subject";
    let mut input = create_subscriber(name, &bus, None);
    input.filter_configuration = Some(configuration(&[("DATA", 64)]));
    let created = wire
        .ok::<CreateSubscriber<InMemoryEngine>>(case, &with_client_token(input))
        .await;
    let arn = created
        .subscriber_arn
        .unwrap_or_else(|| panic!("case {case:?}: the create must report a SubscriberArn"));

    let (status, body) = wire
        .call::<UpdateSubscriber<InMemoryEngine>>(&UpdateSubscriberInput {
            subscriber_arn: arn.clone(),
            filter_configuration: Some(configuration(&[
                ("DATA", MAX_FILTER_CONFIGURATION_BYTES / 2),
                ("METADATA", MAX_FILTER_CONFIGURATION_BYTES / 2),
            ])),
            ..Default::default()
        })
        .await;
    assert_eq!(
        status,
        INVALID_INPUT_STATUS,
        "case {case:?}: an update over the shared budget must be refused, got {status} with {:?}",
        rendered(&body)
    );
    let (code, message) = refusal(case, &body);
    assert_eq!(
        (code.as_str(), message.as_str()),
        (INVALID_INPUT_EXCEPTION, refused_message.as_str()),
        "case {case:?}: expected ({INVALID_INPUT_EXCEPTION:?}, {refused_message:?}), got \
         ({code:?}, {message:?})"
    );

    // And an update INSIDE the budget is served, so the refusal above is about the size
    // and not about the member being rewritten at all.
    let case = "an update inside the shared budget";
    let served = wire
        .ok::<UpdateSubscriber<InMemoryEngine>>(
            case,
            &UpdateSubscriberInput {
                subscriber_arn: arn.clone(),
                filter_configuration: Some(configuration(&[
                    ("DATA", 128),
                    ("METADATA", 128),
                ])),
                ..Default::default()
            },
        )
        .await;
    assert_eq!(
        served.subscriber_arn.as_deref(),
        Some(arn.as_str()),
        "case {case:?}: the served update must report the subscriber it rewrote, got {:?}",
        served.subscriber_arn
    );
}
