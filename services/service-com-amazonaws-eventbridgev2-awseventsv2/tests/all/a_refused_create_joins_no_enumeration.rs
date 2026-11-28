// SPDX-License-Identifier: CC0-1.0

//! What a create this service REFUSES leaves for a LATER READ of the collection
//! it would have joined: nothing at all.
//!
//! RULE: a `CreateSubscriber` this service answers with one of its modelled
//! client refusals commits no subscriber, so every later read of the collection
//! that create would have joined reports exactly the creates the service
//! ACCEPTED — the bus-scoped enumeration and its summaries, the `NamePrefix`
//! filter, the page walk and the `NextToken` that bounds it, the region-wide
//! enumeration, and the name scope a later create is taken in (the refused name
//! is still free, so a well-formed create of it is served rather than refused as
//! a collision).
//!
//! The rows below span what that rule generalises over: WHICH part of the
//! request is at fault (the target's parameter block, the account a target
//! belongs to, the account a role belongs to, the filters, the starting
//! position, the run state, the batching a universal target states, and the bus
//! the request names), and across them every modelled refusal class those faults
//! travel in — 400 `InvalidInputException`, 403 `AccessDeniedException`, 404
//! `ResourceNotFoundException` and 409 `ResourceAlreadyExistsException`. Each row
//! is read against TWO buses, one that already holds accepted subscribers and one
//! that holds none, because the rule is about the accepted set of the bus read
//! rather than about an empty answer.
//!
//! The WORDING of each refusal class is not re-pinned here: it is pinned by
//! `tests/all/a_refused_create_leaves_the_bus_deletable.rs` (the whole `Message`
//! of each create refusal) and `tests/all/modelled_input_refusal.rs` (the
//! constraint envelope and the not-found text). This suite asserts the status
//! and the modelled error shape of each refusal, and then what the refusal left
//! behind.
//!
//! Everything is read off the `rpcv2Cbor` wire through the harness
//! `modelled_input_refusal.rs` owns. Nothing here waits on the wall clock: the
//! only wait is a bus's own provisioning transition, polled for the CONDITION
//! under a generous deadline.

use engine::InMemoryEngine;

use service_com_amazonaws_eventbridgev2_awseventsv2 as eventsv2;

use eventsv2::ops::create_subscriber::CreateSubscriber;
use eventsv2::ops::describe_subscriber::DescribeSubscriber;
use eventsv2::ops::list_subscribers::ListSubscribers;
use eventsv2::ops::types::{
    CreateSubscriberInput, DescribeSubscriberInput, Filter, FilterConfiguration, InvokeConfiguration,
    LambdaParameters, ListSubscribersInput, UniversalTargetParameters,
};

use crate::modelled_input_refusal::{
    create_subscriber, fresh_client_token, refusal, rendered, unminted_arn, Wire,
    INVALID_INPUT_EXCEPTION, REGION, RESOURCE_NOT_FOUND_EXCEPTION,
};

/// The account the emulator mints ARNs under, which every target and role below
/// belongs to unless the row is about another account.
const ACCOUNT: &str = "000000000000";

/// An account that is not the calling one, for the rows about a resource of
/// another account.
const OTHER_ACCOUNT: &str = "111111111111";

/// The error shapes the refusals below travel in, beside the two the harness
/// already names.
const ACCESS_DENIED_EXCEPTION: &str = "AccessDeniedException";
const RESOURCE_ALREADY_EXISTS_EXCEPTION: &str = "ResourceAlreadyExistsException";

/// `MaxResults`' modelled `@range` maximum, which is also its modelled default:
/// a page that holds every subscriber any bus below has.
/// Source: `smithy_query(query="operation", operation="ListSubscribers")`.
const WHOLE_PAGE: i32 = 100;

/// `MaxResults`' modelled `@range` minimum, which is the page size the walk
/// below asks for: one summary per page, so the number of PAGES the enumeration
/// takes is the number of subscribers it holds.
/// Source: `smithy_query(query="operation", operation="ListSubscribers")`.
const ONE_PER_PAGE: i32 = 1;

/// More pages than any enumeration below takes, so a page walk that would not
/// terminate fails instead of running forever.
const MAX_PAGES: usize = 32;

/// The identifier segment of an `EventBusArn` this service never minted, for the
/// row that names a bus that is not there. The modelled `EventBusArn` pattern
/// pins the segment at exactly `[a-z0-9]{25}`, which the harness that builds the
/// ARN asserts, so it is spelled here as five groups of five.
/// Source: `smithy_query(query="operation", operation="ListSubscribers")`.
fn unminted_bus_id() -> String {
    "zzzzz".repeat(5)
}

/// A queue of the calling account, which is all a target has to be here: nothing
/// is published below.
fn queue(name: &str) -> String {
    format!("arn:aws:sqs:{REGION}:{ACCOUNT}:{name}")
}

/// A filter configuration carrying one filter of `scope` whose pattern is
/// `pattern`.
fn one_filter(scope: &str, pattern: &str) -> FilterConfiguration {
    FilterConfiguration {
        language: None,
        filters: Some(vec![Filter {
            pattern: pattern.to_string(),
            scope: scope.to_string(),
        }]),
    }
}

/// One row: a create this service refuses, the name it asks for, and the
/// modelled refusal it is answered with.
struct Row {
    case: &'static str,
    name: &'static str,
    carry: Box<dyn Fn(&mut CreateSubscriberInput)>,
    shape: &'static str,
    status: u16,
}

/// Build one row.
fn row(
    case: &'static str,
    name: &'static str,
    shape: &'static str,
    status: u16,
    carry: impl Fn(&mut CreateSubscriberInput) + 'static,
) -> Row {
    Row {
        case,
        name,
        carry: Box::new(carry),
        shape,
        status,
    }
}

/// The rows: one create per fault, spanning the modelled refusal classes those
/// faults travel in. Two of them ask for a name of another form, so the rule is
/// not read as being about one spelling.
fn rows() -> Vec<Row> {
    vec![
        row(
            "a parameters member the target does not take",
            "phantom",
            INVALID_INPUT_EXCEPTION,
            400,
            |input| {
                input.invoke_configuration.lambda_parameters = Some(LambdaParameters::default());
            },
        ),
        row(
            "a target of another account",
            "phantom",
            INVALID_INPUT_EXCEPTION,
            400,
            |input| {
                input.invoke_configuration.target_arn =
                    format!("arn:aws:sqs:{REGION}:{OTHER_ACCOUNT}:somebody-elses-queue");
            },
        ),
        row(
            "a role of another account",
            "phantom",
            ACCESS_DENIED_EXCEPTION,
            403,
            |input| {
                input.invoke_configuration.role_arn =
                    format!("arn:aws:iam::{OTHER_ACCOUNT}:role/somebody-elses-role");
            },
        ),
        row(
            "a filter whose pattern is empty",
            "phantom",
            INVALID_INPUT_EXCEPTION,
            400,
            |input| {
                input.filter_configuration = Some(one_filter("DATA", ""));
            },
        ),
        row(
            "a filter whose pattern is not a pattern of the language",
            "phantom.alt-name_9",
            INVALID_INPUT_EXCEPTION,
            400,
            |input| {
                input.filter_configuration = Some(one_filter("DATA", "{not json"));
            },
        ),
        row(
            "the point-in-time position with no point",
            "phantom",
            INVALID_INPUT_EXCEPTION,
            400,
            |input| {
                input.starting_position = Some("POINT_IN_TIME".to_string());
            },
        ),
        row(
            "a run state this service declares no value for",
            "phantom",
            INVALID_INPUT_EXCEPTION,
            400,
            |input| {
                input.state = Some("PAUSED".to_string());
            },
        ),
        row(
            "a universal target that states no batching",
            "phantom.alt-name_9",
            INVALID_INPUT_EXCEPTION,
            400,
            |input| {
                input.invoke_configuration.target_arn =
                    "arn:aws:events:::aws-sdk:dynamodb:putItem".to_string();
                input.invoke_configuration.universal_target_parameters =
                    Some(UniversalTargetParameters {
                        input: r#"{"TableName":"orders","Item":{}}"#.to_string(),
                        invocation_timeout_seconds: None,
                    });
            },
        ),
        row(
            "an event bus this service never minted",
            "phantom",
            RESOURCE_NOT_FOUND_EXCEPTION,
            404,
            |input| {
                input.event_bus_arn =
                    unminted_arn(REGION, "never-minted-bus", &unminted_bus_id());
            },
        ),
    ]
}

/// One bus the rows are read against, and the subscriber ARNs its accepted
/// creates minted — in the order the enumeration reports them (by `Name`).
struct Fixture {
    label: &'static str,
    bus: String,
    accepted: Vec<String>,
}

/// Create a subscriber the service ACCEPTS on `bus`, handing back its ARN.
async fn accept(wire: &Wire, case: &str, bus: &str, name: &str) -> String {
    wire.ok::<CreateSubscriber<InMemoryEngine>>(
        case,
        &CreateSubscriberInput {
            invoke_configuration: InvokeConfiguration {
                role_arn: format!("arn:aws:iam::{ACCOUNT}:role/event-delivery"),
                target_arn: queue(&format!("target-{name}")),
                ..Default::default()
            },
            ..create_subscriber(name, bus, Some(&fresh_client_token()))
        },
    )
    .await
    .subscriber_arn
    .unwrap_or_else(|| panic!("case {case:?}: CreateSubscriber must report a SubscriberArn"))
}

/// Every `SubscriberArn` the enumeration reports, paged at `max_results` until it
/// reports no token, in the order the service reported them.
///
/// `bus` scopes the read to one bus; `None` is the region-wide read. The walk
/// stops on the absence of a `NextToken`, which is the condition that says the
/// enumeration is exhausted — never on a count of its own.
async fn enumerated(
    wire: &Wire,
    case: &str,
    bus: Option<&str>,
    prefix: Option<&str>,
    max_results: i32,
) -> Vec<String> {
    let mut seen: Vec<String> = Vec::new();
    let mut token: Option<String> = None;
    let mut pages = 0usize;
    loop {
        let answer = wire
            .ok::<ListSubscribers<InMemoryEngine>>(
                case,
                &ListSubscribersInput {
                    event_bus_arn: bus.map(str::to_string),
                    name_prefix: prefix.map(str::to_string),
                    next_token: token,
                    max_results,
                },
            )
            .await;
        let page = answer.subscribers.unwrap_or_else(|| {
            panic!("case {case:?}: ListSubscribers must report a Subscribers list")
        });
        seen.extend(page.into_iter().map(|summary| {
            summary.subscriber_arn.unwrap_or_else(|| {
                panic!("case {case:?}: every SubscriberSummary must carry a SubscriberArn")
            })
        }));
        pages += 1;
        assert!(
            pages <= MAX_PAGES,
            "case {case:?}: the page walk must terminate, got {pages} pages and {} summaries",
            seen.len()
        );
        token = answer.next_token;
        if token.is_none() {
            return seen;
        }
    }
}

/// What a read of the whole collection reports, from every angle the phantom
/// would have shown up in: the bus-scoped page, the page walk at one summary per
/// page, the prefix the refused name sits under, and the region-wide read.
async fn assert_only_accepted(wire: &Wire, case: &str, fixture: &Fixture, refused_name: &str) {
    let whole_page = enumerated(wire, case, Some(&fixture.bus), None, WHOLE_PAGE).await;
    assert_eq!(
        whole_page, fixture.accepted,
        "case {case:?}: the enumeration of {} must report exactly the accepted subscribers, got \
         {whole_page:?}",
        fixture.label
    );

    let walked = enumerated(wire, case, Some(&fixture.bus), None, ONE_PER_PAGE).await;
    assert_eq!(
        walked, fixture.accepted,
        "case {case:?}: the page walk of {} must report exactly the accepted subscribers, got \
         {walked:?}",
        fixture.label
    );

    let under_prefix = enumerated(
        wire,
        case,
        Some(&fixture.bus),
        Some(refused_name),
        WHOLE_PAGE,
    )
    .await;
    assert!(
        under_prefix.is_empty(),
        "case {case:?}: no subscriber of {} may answer to the refused name {refused_name:?}, got \
         {under_prefix:?}",
        fixture.label
    );
}

/// RULE: each of those creates is refused with the modelled error shape of its
/// class, and joins no enumeration — the bus-scoped page, the page walk, the
/// prefix filter and the region-wide read all report exactly the subscribers the
/// service accepted, whether that bus holds accepted subscribers or none.
#[tokio::test]
async fn a_refused_create_joins_no_enumeration() {
    let wire = Wire::new();
    let case = "the buses the rows are read against";
    let held = wire.active_bus(case, "refused-create-held-bus").await;
    let empty = wire.active_bus(case, "refused-create-empty-bus").await;

    // The accepted creates, whose ARNs are the whole of what any read below may
    // report. `kept-alpha` sorts before `kept-beta`, which is the order the
    // enumeration reports them in.
    let alpha = accept(&wire, case, &held, "kept-alpha").await;
    let beta = accept(&wire, case, &held, "kept-beta").await;

    let fixtures = [
        Fixture {
            label: "a bus holding two accepted subscribers",
            bus: held.clone(),
            accepted: vec![alpha.clone(), beta.clone()],
        },
        Fixture {
            label: "a bus holding no accepted subscriber",
            bus: empty.clone(),
            accepted: Vec::new(),
        },
    ];

    for row in rows() {
        for fixture in &fixtures {
            // A token of its own per call, so no create is read as a retry of
            // another; `ClientToken`'s own `@pattern` admits no space, which is
            // why it is not the case text.
            let mut input = create_subscriber(row.name, &fixture.bus, Some(&fresh_client_token()));
            input.invoke_configuration.target_arn = queue("refused-create-target");
            (row.carry)(&mut input);

            let case = format!("{} on {}", row.case, fixture.label);
            let (status, body) = wire.call::<CreateSubscriber<InMemoryEngine>>(&input).await;
            assert_eq!(
                status, row.status,
                "case {case:?}: expected HTTP {}, got {status} with {:?}",
                row.status,
                rendered(&body)
            );
            let (code, message) = refusal(&case, &body);
            assert_eq!(
                code, row.shape,
                "case {case:?}: expected {}, got {code} with {message:?}",
                row.shape
            );

            assert_only_accepted(&wire, &case, fixture, row.name).await;
        }
    }

    // And the region-wide read, which is the enumeration no bus scope narrows:
    // it too holds exactly the accepted subscribers.
    let case = "the region-wide read after every refusal";
    let region_wide = enumerated(&wire, case, None, None, WHOLE_PAGE).await;
    assert_eq!(
        region_wide,
        vec![alpha, beta],
        "case {case:?}: the region's enumeration must report exactly the accepted subscribers, \
         got {region_wide:?}"
    );
}

/// RULE, the name scope half of it: a refused create takes no name, so the name
/// it asked for is still free — a well-formed create of that same name is SERVED
/// and joins the enumeration once — while a create refused as a collision with a
/// name that IS taken leaves the subscriber holding it exactly as it was.
#[tokio::test]
async fn a_refused_create_leaves_its_name_free_and_the_stored_one_untouched() {
    let wire = Wire::new();
    let case = "a bus holding one accepted subscriber";
    let bus = wire.active_bus(case, "refused-create-name-scope-bus").await;
    let taken = accept(&wire, case, &bus, "taken-name").await;
    let before = described(&wire, case, &taken).await;

    // A second create of the name that IS taken is the collision, and it leaves
    // the subscriber holding that name untouched.
    let case = "a second create of a name already taken on this bus";
    let (status, body) = wire
        .call::<CreateSubscriber<InMemoryEngine>>(&create_subscriber(
            "taken-name",
            &bus,
            Some(&fresh_client_token()),
        ))
        .await;
    assert_eq!(
        status,
        409,
        "case {case:?}: expected HTTP 409, got {status} with {:?}",
        rendered(&body)
    );
    let (code, message) = refusal(case, &body);
    assert_eq!(
        code, RESOURCE_ALREADY_EXISTS_EXCEPTION,
        "case {case:?}: expected {RESOURCE_ALREADY_EXISTS_EXCEPTION}, got {code} with {message:?}"
    );
    let listed = enumerated(&wire, case, Some(&bus), None, WHOLE_PAGE).await;
    assert_eq!(
        listed,
        vec![taken.clone()],
        "case {case:?}: the collision must mint nothing, got {listed:?}"
    );
    assert_eq!(
        described(&wire, case, &taken).await,
        before,
        "case {case:?}: the stored subscriber must be exactly as it was"
    );

    // A create refused for its own parameters takes no name at all: the name it
    // asked for is still free.
    let case = "a create refused for its filters";
    let mut refused = create_subscriber("free-name", &bus, Some(&fresh_client_token()));
    refused.filter_configuration = Some(one_filter("DATA", ""));
    let (status, body) = wire.call::<CreateSubscriber<InMemoryEngine>>(&refused).await;
    assert_eq!(
        status,
        400,
        "case {case:?}: expected HTTP 400, got {status} with {:?}",
        rendered(&body)
    );
    let (code, message) = refusal(case, &body);
    assert_eq!(
        code, INVALID_INPUT_EXCEPTION,
        "case {case:?}: expected {INVALID_INPUT_EXCEPTION}, got {code} with {message:?}"
    );
    let under_prefix = enumerated(&wire, case, Some(&bus), Some("free-name"), WHOLE_PAGE).await;
    assert!(
        under_prefix.is_empty(),
        "case {case:?}: the refused name must answer to nothing, got {under_prefix:?}"
    );

    // So a well-formed create of that same name is SERVED rather than refused as
    // a collision, and the subscriber it mints reads back and is enumerated
    // once. `free-name` sorts before `taken-name`, which is the order the
    // enumeration reports them in.
    let case = "a well-formed create of the name the refused create asked for";
    let free = accept(&wire, case, &bus, "free-name").await;
    let described_free = wire
        .ok::<DescribeSubscriber<InMemoryEngine>>(
            case,
            &DescribeSubscriberInput {
                subscriber_arn: free.clone(),
            },
        )
        .await;
    assert_eq!(
        (
            described_free.name.as_deref(),
            described_free.event_bus_arn.as_deref(),
            described_free.state.as_deref()
        ),
        (Some("free-name"), Some(bus.as_str()), Some("RUNNING")),
        "case {case:?}: the subscriber must read back as the one just created, got \
         {described_free:?}"
    );
    let listed = enumerated(&wire, case, Some(&bus), None, WHOLE_PAGE).await;
    assert_eq!(
        listed,
        vec![free, taken],
        "case {case:?}: the enumeration must report both accepted subscribers once each, got \
         {listed:?}"
    );
}

/// What a read of one subscriber reports that a refused create could have
/// disturbed: its name, its bus, its run state, its `Revoked` flag and the two
/// instants it carries.
async fn described(wire: &Wire, case: &str, arn: &str) -> String {
    let described = wire
        .ok::<DescribeSubscriber<InMemoryEngine>>(
            case,
            &DescribeSubscriberInput {
                subscriber_arn: arn.to_string(),
            },
        )
        .await;
    format!(
        "{:?}|{:?}|{:?}|{:?}|{:?}|{:?}",
        described.name,
        described.event_bus_arn,
        described.state,
        described.revoked,
        described.creation_time,
        described.last_modified_time
    )
}
