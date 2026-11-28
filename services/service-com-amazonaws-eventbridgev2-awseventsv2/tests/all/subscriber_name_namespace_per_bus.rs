// SPDX-License-Identifier: CC0-1.0

//! The namespace a subscriber's `Name` is taken in, asserted over the wire.
//!
//! RULE: a subscriber is a child of the ONE event bus its `EventBusArn` names
//! (`CreateSubscriber` takes that member `@required`, its `SubscriberArn` carries
//! no bus component, and `ListSubscribers`/`DescribeSubscriber` reach a
//! subscriber under its bus), so a `Name` is taken only inside that bus: a create
//! of a name the SAME bus already holds is refused 409
//! `ResourceAlreadyExistsException` and leaves the bus exactly as it was, while
//! the same name on ANY OTHER bus of the account and region is accepted and mints
//! its own subscriber, which that other bus's own reads report.
//!
//! The sibling suite `subscriber_name_scope` asserts this rule through the typed
//! handlers, where a refusal is a Rust error value. This suite is the other
//! observation point, which is why it is a suite of its own: every call here
//! goes over the `rpcv2Cbor` wire through the real `MultiServiceRouter`, so a
//! refusal is asserted as the HTTP status and the error envelope a client
//! actually decodes. On top of that it spans the class along the three
//! dimensions the sibling does not:
//!
//! * how MANY buses hold one name at once (two, three, four, five), since the
//!   namespace being per bus is what makes a name reusable without bound;
//! * what a colliding create differs in besides its name (its description, its
//!   target, both, nothing but its idempotency token), with the subscriber that
//!   holds the name read back after every refusal — a refused create mints
//!   nothing and changes nothing;
//! * the exactness of "the same name": `SubscriberName`'s `@pattern`
//!   `^[A-Za-z0-9][\.\-_A-Za-z0-9]*$` admits either case and the model folds
//!   neither, so two names differing only in case are two names and may sit on
//!   one bus.
//!
//! Nothing here waits on the wall clock: the one wait is for a bus's own
//! provisioning transition, polled for the CONDITION (`ACTIVE`) under the shared,
//! generous deadline.

use engine::InMemoryEngine;
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_eventbridgev2_awseventsv2 as eventsv2;

use eventsv2::ops::create_event_bus::CreateEventBus;
use eventsv2::ops::create_subscriber::CreateSubscriber;
use eventsv2::ops::describe_event_bus::DescribeEventBus;
use eventsv2::ops::describe_subscriber::DescribeSubscriber;
use eventsv2::ops::list_subscribers::ListSubscribers;
use eventsv2::ops::types::{
    CreateSubscriberInput, DescribeEventBusInput, DescribeSubscriberInput, DescribeSubscriberOutput,
    ListSubscribersInput,
};

use crate::modelled_input_refusal::{
    create_bus, create_subscriber, refusal, with_client_token, POLL_DEADLINE, POLL_INTERVAL,
};
use crate::subscriber_delivery::{emulator, eventsv2_call, eventsv2_ok};

/// The error code of the refusal a name already held on the addressed bus
/// answers, per `smithy_query(query="operation", operation="CreateSubscriber")`:
/// `ResourceAlreadyExistsException`, `@error client`, `@httpError 409`.
const ALREADY_EXISTS: &str = "ResourceAlreadyExistsException";

/// The HTTP status that error class carries, from the same source.
const ALREADY_EXISTS_STATUS: u16 = 409;

/// The whole `Message` of that error class — fixed text, interpolating nothing
/// from the request or from the store.
const ALREADY_EXISTS_MESSAGE: &str = "Resource already exists";

/// Width of the identifier segment of a `SubscriberArn`: the MODEL's own
/// pattern pins it at exactly `[a-z0-9]{25}`, so the requirement is written out
/// here rather than read off the implementation's constant.
const SUBSCRIBER_ID_LEN: usize = 25;

/// A page wide enough for every subscriber a row mints, inside `MaxResults`'
/// modelled `@range` 1..100.
const WHOLE_PAGE: i32 = 100;

/// A queue a subscriber targets, and a second one so a colliding create can name
/// another target. Nothing is published below, so each only has to be a
/// well-formed target ARN.
const TARGET_ARN: &str = "arn:aws:sqs:us-west-2:000000000000:namespace-target";
const OTHER_TARGET_ARN: &str = "arn:aws:sqs:us-west-2:000000000000:namespace-other-target";

// ---------------------------------------------------------------------------
// Calls
// ---------------------------------------------------------------------------

/// A bus called `name`, polled until it REPORTS `ACTIVE` — the state
/// `CreateSubscriber` requires of the bus it addresses. The condition is polled
/// rather than waited out, because provisioning is asynchronous.
async fn active_bus(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let arn = eventsv2_ok::<CreateEventBus<InMemoryEngine>>(
        router,
        &with_client_token(create_bus(name, None)),
        case,
    )
    .await
    .event_bus_arn
    .unwrap_or_else(|| panic!("case {case:?}: CreateEventBus reported no EventBusArn"));

    let deadline = std::time::Instant::now() + POLL_DEADLINE;
    loop {
        let reported = eventsv2_ok::<DescribeEventBus<InMemoryEngine>>(
            router,
            &DescribeEventBusInput {
                event_bus_arn: arn.clone(),
            },
            case,
        )
        .await
        .state;
        if reported.as_deref() == Some("ACTIVE") {
            return arn;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "case {case:?}: the bus {arn} never reported ACTIVE, last reported {reported:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The `CreateSubscriberInput` of one call: the crate's shared create, with this
/// call's target and description on it and a FRESH idempotency token, so a repeat
/// is a name collision rather than an idempotent replay.
fn create(
    name: &str,
    event_bus_arn: &str,
    target_arn: &str,
    description: Option<&str>,
) -> CreateSubscriberInput {
    let mut input = create_subscriber(name, event_bus_arn, None);
    input.invoke_configuration.target_arn = target_arn.to_string();
    input.description = description.map(str::to_string);
    with_client_token(input)
}

/// `CreateSubscriber`, requiring a 200, answered as the `SubscriberArn` it minted.
async fn created(
    router: &MultiServiceRouter,
    case: &str,
    input: &CreateSubscriberInput,
) -> (String, String, String) {
    let output = eventsv2_ok::<CreateSubscriber<InMemoryEngine>>(router, input, case).await;
    let arn = output
        .subscriber_arn
        .unwrap_or_else(|| panic!("case {case:?}: CreateSubscriber reported no SubscriberArn"));
    let name = output
        .name
        .unwrap_or_else(|| panic!("case {case:?}: CreateSubscriber reported no Name"));
    let bus = output
        .event_bus_arn
        .unwrap_or_else(|| panic!("case {case:?}: CreateSubscriber reported no EventBusArn"));
    (arn, name, bus)
}

/// `CreateSubscriber`, requiring the refusal of a name the addressed bus already
/// holds: the status, the error code and the whole `Message` a client decodes.
async fn refused(router: &MultiServiceRouter, case: &str, input: &CreateSubscriberInput) {
    let (status, body) = eventsv2_call::<CreateSubscriber<InMemoryEngine>>(router, input).await;
    assert_eq!(
        status, ALREADY_EXISTS_STATUS,
        "case {case:?}: expected HTTP {ALREADY_EXISTS_STATUS}, got {status} with body {body:?}"
    );
    let (code, message) = refusal(case, &body);
    assert_eq!(
        code, ALREADY_EXISTS,
        "case {case:?}: expected error code {ALREADY_EXISTS}, got {code:?}"
    );
    assert_eq!(
        message, ALREADY_EXISTS_MESSAGE,
        "case {case:?}: expected the fixed message {ALREADY_EXISTS_MESSAGE:?}, got {message:?}"
    );
}

/// `DescribeSubscriber` on `arn`, requiring a 200.
async fn described(router: &MultiServiceRouter, case: &str, arn: &str) -> DescribeSubscriberOutput {
    eventsv2_ok::<DescribeSubscriber<InMemoryEngine>>(
        router,
        &DescribeSubscriberInput {
            subscriber_arn: arn.to_string(),
        },
        case,
    )
    .await
}

/// The subscriber ARNs `ListSubscribers` reports on `event_bus_arn` under
/// `name_prefix`.
async fn listed(
    router: &MultiServiceRouter,
    case: &str,
    event_bus_arn: &str,
    name_prefix: &str,
) -> Vec<String> {
    eventsv2_ok::<ListSubscribers<InMemoryEngine>>(
        router,
        &ListSubscribersInput {
            event_bus_arn: Some(event_bus_arn.to_string()),
            name_prefix: Some(name_prefix.to_string()),
            max_results: WHOLE_PAGE,
            ..Default::default()
        },
        case,
    )
    .await
    .subscribers
    .unwrap_or_default()
    .into_iter()
    .map(|summary| {
        summary
            .subscriber_arn
            .unwrap_or_else(|| panic!("case {case:?}: a listed subscriber carries no ARN"))
    })
    .collect()
}

/// The `Name` segment of a `SubscriberArn`, per the modelled pattern
/// `arn:…:subscriber/<Name>/<25 chars>`.
fn arn_name_segment(case: &str, arn: &str) -> String {
    let (_, tail) = arn.split_once(":subscriber/").unwrap_or_else(|| {
        panic!("case {case:?}: {arn} is not a SubscriberArn: no `:subscriber/` segment")
    });
    let (name, id) = tail.rsplit_once('/').unwrap_or_else(|| {
        panic!("case {case:?}: {arn} is not a SubscriberArn: no identifier segment")
    });
    assert_eq!(
        id.len(),
        SUBSCRIBER_ID_LEN,
        "case {case:?}: {arn}'s identifier segment must be {SUBSCRIBER_ID_LEN} characters, got \
         {id:?}"
    );
    name.to_string()
}

// ---------------------------------------------------------------------------
// RULE: one name, every bus that asks for it
// ---------------------------------------------------------------------------

/// How many buses the widest row of [`one_name_is_free_on_every_other_bus`]
/// holds one name on; every row takes a prefix of this many buses.
const BUSES: usize = 5;

/// One name the rule is exercised over, and how many buses hold it at once.
struct Spread {
    case: &'static str,
    name: &'static str,
    buses: usize,
}

/// RULE: the bus is the namespace, so one name mints a subscriber on every bus
/// that asks for it — each with its own `SubscriberArn`, each reported under its
/// own bus.
#[tokio::test]
async fn one_name_is_free_on_every_other_bus() {
    let router = emulator();
    let mut buses = Vec::new();
    for index in 0..BUSES {
        buses.push(active_bus(&router, "the buses", &format!("namespace-bus-{index}")).await);
    }

    let rows = [
        Spread {
            case: "a plain name on two buses",
            name: "orders",
            buses: 2,
        },
        Spread {
            // Every punctuation character the member's pattern allows after the
            // first, alphanumeric one, opening on a digit.
            case: "a punctuated name on three buses",
            name: "0rders.ship-v1_final",
            buses: 3,
        },
        Spread {
            case: "a mixed-case name on four buses",
            name: "Orders.ToSqs",
            buses: 4,
        },
        Spread {
            case: "a one-character name on every bus",
            name: "s",
            buses: BUSES,
        },
    ];

    for row in &rows {
        let case = row.case;
        let on = &buses[..row.buses];

        // The same name, bus after bus: each create is accepted and reports a
        // subscriber of its own.
        let mut minted: Vec<String> = Vec::new();
        for bus in on {
            let input = create(row.name, bus, TARGET_ARN, None);
            let (arn, name, reported_bus) = created(&router, case, &input).await;
            assert_eq!(
                name, row.name,
                "case {case:?}: the create must echo the Name it was given, got {name:?}"
            );
            assert_eq!(
                &reported_bus, bus,
                "case {case:?}: the create must report the bus it was made on, got \
                 {reported_bus:?}"
            );
            assert_eq!(
                arn_name_segment(case, &arn),
                row.name,
                "case {case:?}: {arn} must carry the Name in its ARN"
            );
            assert!(
                !minted.contains(&arn),
                "case {case:?}: {arn} repeats a SubscriberArn already minted, {minted:?}"
            );
            minted.push(arn);
        }

        // Each bus holds exactly its own subscriber of that name, and each
        // subscriber reads back under the bus it was created on.
        for (bus, arn) in on.iter().zip(&minted) {
            let reported = described(&router, case, arn).await;
            assert_eq!(
                reported.event_bus_arn.as_deref(),
                Some(bus.as_str()),
                "case {case:?}: {arn} must report the bus it was created on, got {:?}",
                reported.event_bus_arn
            );
            assert_eq!(
                reported.name.as_deref(),
                Some(row.name),
                "case {case:?}: {arn} must report the Name it was created with, got {:?}",
                reported.name
            );
            let listed = listed(&router, case, bus, row.name).await;
            assert_eq!(
                listed,
                vec![arn.clone()],
                "case {case:?}: the bus {bus} must list exactly its own subscriber of that name, \
                 got {listed:?}"
            );
        }
    }
}

// ---------------------------------------------------------------------------
// RULE: a name held on the addressed bus is refused, and the refusal changes
// nothing
// ---------------------------------------------------------------------------

/// What one colliding create differs from the create that took the name by.
struct Collision {
    case: &'static str,
    target_arn: &'static str,
    description: Option<&'static str>,
}

/// RULE, the refusing half: a name the ADDRESSED bus holds is refused whatever
/// else the request says, and the refused create mints nothing and changes
/// nothing — neither the subscriber holding the name nor the other bus's
/// subscriber of the same name.
#[tokio::test]
async fn a_name_held_on_the_addressed_bus_is_refused_and_changes_nothing() {
    let router = emulator();
    let holder = active_bus(&router, "the holding bus", "collision-bus-holder").await;
    let other = active_bus(&router, "the other bus", "collision-bus-other").await;
    let name = "audit";
    let original_description = "the subscriber that took the name";
    let other_description = "another bus's subscriber of that name";

    let (held, _, _) = created(
        &router,
        "the create that takes the name",
        &create(name, &holder, TARGET_ARN, Some(original_description)),
    )
    .await;
    let (elsewhere, _, _) = created(
        &router,
        "the other bus's create",
        &create(name, &other, OTHER_TARGET_ARN, Some(other_description)),
    )
    .await;
    assert_ne!(
        held, elsewhere,
        "case \"the other bus's create\": one name on two buses must mint two subscribers, got \
         {held}"
    );
    let settled = described(&router, "the create that takes the name", &held).await;

    let rows = [
        Collision {
            case: "a duplicate differing in nothing but its token",
            target_arn: TARGET_ARN,
            description: Some(original_description),
        },
        Collision {
            case: "a duplicate differing in its description",
            target_arn: TARGET_ARN,
            description: Some("a second subscriber entirely"),
        },
        Collision {
            case: "a duplicate differing in its target",
            target_arn: OTHER_TARGET_ARN,
            description: Some(original_description),
        },
        Collision {
            case: "a duplicate differing in its target and stating no description",
            target_arn: OTHER_TARGET_ARN,
            description: None,
        },
    ];

    for row in &rows {
        let case = row.case;
        refused(
            &router,
            case,
            &create(name, &holder, row.target_arn, row.description),
        )
        .await;

        // The subscriber that holds the name is the one the first create made:
        // the refusal wrote none of what it carried onto it.
        let after = described(&router, case, &held).await;
        assert_eq!(
            after.description.as_deref(),
            settled.description.as_deref(),
            "case {case:?}: the refusal must leave {held}'s Description at {:?}, got {:?}",
            settled.description,
            after.description
        );
        assert_eq!(
            after
                .invoke_configuration
                .as_ref()
                .map(|configuration| configuration.target_arn.clone()),
            settled
                .invoke_configuration
                .as_ref()
                .map(|configuration| configuration.target_arn.clone()),
            "case {case:?}: the refusal must leave {held}'s TargetArn as it was"
        );
        assert_eq!(
            after.last_modified_time, settled.last_modified_time,
            "case {case:?}: the refusal must leave {held}'s LastModifiedTime as it was, got {:?}",
            after.last_modified_time
        );

        // And it minted nothing: the holding bus still lists exactly that one
        // subscriber under the name, and the other bus still holds its own.
        let on_holder = listed(&router, case, &holder, name).await;
        assert_eq!(
            on_holder,
            vec![held.clone()],
            "case {case:?}: the holding bus must still list exactly {held}, got {on_holder:?}"
        );
        let on_other = listed(&router, case, &other, name).await;
        assert_eq!(
            on_other,
            vec![elsewhere.clone()],
            "case {case:?}: the other bus must still list exactly {elsewhere}, got {on_other:?}"
        );
        let untouched = described(&router, case, &elsewhere).await;
        assert_eq!(
            untouched.description.as_deref(),
            Some(other_description),
            "case {case:?}: the other bus's subscriber must be untouched, got {:?}",
            untouched.description
        );
    }
}

// ---------------------------------------------------------------------------
// RULE: "the same name" is the name exactly
// ---------------------------------------------------------------------------

/// RULE, the exactness of the test: `SubscriberName` admits either case and the
/// model folds neither, so names differing only in case are different names and
/// both may sit on one bus.
#[tokio::test]
async fn names_differing_only_in_case_are_different_names_on_one_bus() {
    let router = emulator();
    let bus = active_bus(&router, "the bus", "case-sensitivity-bus").await;

    // (case, the name taken first, the name differing from it only in case)
    let rows = [
        (
            "a lower-case name against its capitalised form",
            "orders",
            "Orders",
        ),
        (
            "a punctuated name against its upper-case form",
            "a.b-c_d",
            "A.B-C_D",
        ),
    ];

    for (case, taken, differing) in rows {
        let (first, _, _) = created(&router, case, &create(taken, &bus, TARGET_ARN, None)).await;
        let differing_input = create(differing, &bus, OTHER_TARGET_ARN, None);
        let (second, _, _) = created(&router, case, &differing_input).await;
        assert_ne!(
            first, second,
            "case {case:?}: {taken:?} and {differing:?} are different names and must mint \
             different subscribers, got {first}"
        );

        // Each name is now taken, exactly: a repeat of either is refused.
        refused(&router, case, &create(taken, &bus, OTHER_TARGET_ARN, None)).await;
        refused(&router, case, &create(differing, &bus, TARGET_ARN, None)).await;

        // `ListSubscribers`' `NamePrefix` reads the names the same way: the
        // prefix matches the name as written.
        let listed_taken = listed(&router, case, &bus, taken).await;
        assert_eq!(
            listed_taken,
            vec![first.clone()],
            "case {case:?}: the prefix {taken:?} must list exactly {first}, got {listed_taken:?}"
        );
        let listed_differing = listed(&router, case, &bus, differing).await;
        assert_eq!(
            listed_differing,
            vec![second.clone()],
            "case {case:?}: the prefix {differing:?} must list exactly {second}, got \
             {listed_differing:?}"
        );
    }
}
