// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the deliveries CloudWatch RUM's data-plane write REFUSES
//! before it ingests anything — the app-monitor `Id` it cannot resolve, and the batch size
//! it will not take — and for the order the two decisions are taken in.
//!
//! Every case drives the real wire path — `MultiServiceRouter::dispatch` with a signed
//! restJson1 request — so routing, the `@httpLabel` the monitor is addressed by, the
//! modelled constraints, the handler and the error envelope are all exercised rather than
//! a handler body.
//!
//! The RULES the assertions pin, each over a SET of inputs rather than one request:
//!
//! 1. `PutRumEvents` is authorized against the app monitor its `Id` names, so an `Id` that
//!    resolves to no stored monitor leaves no resource for the grant to be established
//!    against and the write is refused with `AccessDeniedException` (HTTP 403), whose body
//!    describes the caller's missing permission and nothing about the resource — the same
//!    answer whether the id was never minted or named a monitor that has since been
//!    deleted, so nothing about existence is disclosed;
//! 2. that decision is taken on the `Id` BEFORE any clause about the members the request
//!    carries, so a value that cannot be a minted id at all — one outside `AppMonitorId`'s
//!    own `@length` or `@pattern` — is refused with the SAME denial, byte for byte, as a
//!    well-formed id no monitor holds. A caller cannot tell "that id is impossible" from
//!    "that id is not yours" on this endpoint;
//! 3. a delivery's `RumEvents` batch has to hold between 1 and 100 events; a batch outside
//!    that range is refused WHOLE with `ValidationException` (HTTP 400) stating the range,
//!    and nothing of it is ingested.
//!
//! The rows differ along what the rules generalise over: which hex digits the well-formed
//! id carries and in which letter case, how the id came to resolve to nothing (never
//! minted, deleted while other monitors remain, deleted and its name re-created under a
//! NEW id), which way an id breaks the modelled grammar (length, grouping, character
//! class, letter case of a live id), and how many events the batch carries — each bound,
//! one past it, and the sizes between. The contrast rows — the ids the store does hold and
//! the batch sizes it takes — are what show the refusal is driven by stored state and by
//! the rule rather than by the request's shape.

use serde_json::{json, Value};
use service_com_amazonaws_rum_rum::state::CALLER_LACKS_PERMISSIONS_MESSAGE;
use service_com_amazonaws_rum_rum::ComAmazonawsRumRumState;
use smithy_server_runtime::multi_service_router::MultiServiceRouter;

use crate::support::{call, create, emulator, message, percent_encoded, rum_events_body, REGION};

/// Well-formed `AppMonitorId` values that no create in these tests mints.
///
/// Source: `smithy_query(query="shape", shape="AppMonitorId")` — `@length(min: 36, max:
/// 36)` and `@pattern
/// ^[a-fA-F0-9]{8}-[a-fA-F0-9]{4}-[a-fA-F0-9]{4}-[a-fA-F0-9]{4}-[a-fA-F0-9]{12}$`. Each
/// row satisfies that pattern — so the request reaches the handler rather than being
/// refused at the boundary — and the rows walk the digit classes and both letter cases the
/// pattern admits.
const NEVER_MINTED_IDS: [(&str, &str); 5] = [
    ("all-zero", "00000000-0000-4000-8000-000000000000"),
    ("all-f-lowercase", "ffffffff-ffff-4fff-bfff-ffffffffffff"),
    ("all-f-uppercase", "FFFFFFFF-FFFF-4FFF-BFFF-FFFFFFFFFFFF"),
    ("mixed-case-hex", "DeAdBeEf-1234-4abc-89De-0123456789aB"),
    ("digits-only", "12345678-9012-4345-8678-901234567890"),
];

/// Values that cannot BE a minted `AppMonitorId`, because each breaks the shape's own
/// `@length(min: 36, max: 36)` or `@pattern
/// ^[a-fA-F0-9]{8}-[a-fA-F0-9]{4}-[a-fA-F0-9]{4}-[a-fA-F0-9]{4}-[a-fA-F0-9]{12}$`.
/// Source: `smithy_query(query="shape", shape="AppMonitorId")`.
///
/// The rows walk the ways the grammar can be broken rather than one offending value: a
/// character outside the hex class, a group of the wrong width, a value shorter and one
/// longer than the fixed 36, a value of the right length that is not a UUID at all, and a
/// value whose 36 characters are all outside the class. None of them can name a stored
/// monitor, so each has to be answered with the denial rather than with a clause about the
/// member.
const UNMINTABLE_IDS: [(&str, &str); 7] = [
    ("non-hex-first-group", "gggggggg-1111-4111-8111-111111111111"),
    ("non-hex-last-group", "11111111-1111-4111-8111-1111111111zz"),
    ("groups-of-the-wrong-width", "123456789-012-4123-8123-456789012345"),
    ("one-character-short", "1111111-1111-4111-8111-111111111111"),
    ("one-character-long", "111111111-1111-4111-8111-111111111111"),
    ("not-a-uuid-at-all", "not-an-app-monitor-identifier"),
    ("no-hex-digit-anywhere", "zzzzzzzz-zzzz-zzzz-zzzz-zzzzzzzzzzzz"),
];

/// Assert one `PutRumEvents` call is refused by the rule, returning the error body so a
/// case can compare two refusals with each other.
///
/// The `Id` is percent-encoded into the one path segment the route binds it to
/// (`uri /appmonitors/{Id}/`), the way an SDK sends a label, so a row may carry a value
/// that is not already URI-safe.
async fn assert_refused(router: &MultiServiceRouter, case: &str, id: &str) -> Value {
    let reply = call(
        router,
        "POST",
        &format!("/appmonitors/{}/", percent_encoded(id)),
        Some(rum_events_body(id)),
    )
    .await;
    assert_eq!(
        reply.status,
        403,
        "case {case:?}: expected HTTP 403, got {} {:?}",
        reply.status,
        String::from_utf8_lossy(&reply.body)
    );
    let code = reply.error_code(case);
    assert_eq!(
        code, "AccessDeniedException",
        "case {case:?}: expected AccessDeniedException, got {code:?}"
    );
    let document = reply.json(case);
    assert_eq!(
        message(&document),
        Some(CALLER_LACKS_PERMISSIONS_MESSAGE),
        "case {case:?}: expected the message {CALLER_LACKS_PERMISSIONS_MESSAGE:?}, got {:?}",
        message(&document)
    );
    // Nothing of the request is in the body: an id the caller could probe with must not
    // come back, and neither must the action or the ARN the decision would have been made
    // about.
    let rendered = document.to_string();
    assert!(
        !rendered.contains(id),
        "case {case:?}: the refusal must not report the id it was asked about, got \
         {rendered:?}"
    );
    document
}

/// Assert one `PutRumEvents` call is ACCEPTED — the contrast the refusal is read against.
async fn assert_accepted(router: &MultiServiceRouter, case: &str, id: &str) {
    let reply = call(
        router,
        "POST",
        &format!("/appmonitors/{}/", percent_encoded(id)),
        Some(rum_events_body(id)),
    )
    .await;
    assert_eq!(
        reply.status,
        200,
        "case {case:?}: expected PutRumEvents to answer 200, got {} {:?}",
        reply.status,
        String::from_utf8_lossy(&reply.body)
    );
}

#[tokio::test]
async fn an_unresolvable_id_is_refused_as_an_authorization_failure() {
    let (router, engine) = emulator();
    // One monitor exists throughout, so a refusal means "that id names no monitor" rather
    // than "this emulator holds nothing", and the accepted call below shows the same
    // handler path admits an id the store does hold.
    let live = create(
        &router,
        "seed",
        json!({"Name": "events-present", "Domain": "example.com"}),
    )
    .await;

    for (case, id) in NEVER_MINTED_IDS {
        assert_ne!(
            id, live,
            "case {case:?}: the row must not be the id the seed minted"
        );
        assert_refused(&router, case, id).await;
    }
    assert_accepted(&router, "the id the seed minted", &live).await;

    // The refused calls wrote nothing: the only stored monitor carries just the two events
    // of the one accepted batch, and no monitor was invented for an id that named none.
    let state = engine.state::<ComAmazonawsRumRumState>();
    let store = state.lock();
    assert_eq!(
        store.app_monitor_count(REGION),
        1,
        "case \"store after refusals\": expected the one seeded monitor, got {}",
        store.app_monitor_count(REGION)
    );
    let stored = store
        .app_monitor(REGION, "events-present")
        .expect("the seeded monitor");
    assert_eq!(
        stored.events.len(),
        2,
        "case \"store after refusals\": expected only the accepted batch's two events, got {}",
        stored.events.len()
    );
}

#[tokio::test]
async fn a_deleted_monitors_id_is_refused_the_same_way_as_one_never_minted() {
    let (router, _engine) = emulator();
    // Two monitors, so the delete leaves the store populated: what stops resolving is the
    // one id, not the service.
    let doomed = create(
        &router,
        "doomed",
        json!({"Name": "events-doomed", "Domain": "example.com"}),
    )
    .await;
    let kept = create(
        &router,
        "kept",
        json!({"Name": "events-kept", "Domain": "kept.example.com"}),
    )
    .await;
    assert_accepted(&router, "before the delete", &doomed).await;

    let deleted = call(&router, "DELETE", "/appmonitor/events-doomed", None).await;
    assert_eq!(
        deleted.status,
        200,
        "case \"delete\": expected DeleteAppMonitor to answer 200, got {} {:?}",
        deleted.status,
        String::from_utf8_lossy(&deleted.body)
    );

    // The deleted monitor's id and an id that never existed are refused with the SAME
    // body, byte for byte: that is what makes the refusal disclose nothing about which of
    // the two the caller asked about.
    let after_delete = assert_refused(&router, "the deleted monitor's id", &doomed).await;
    for (case, id) in NEVER_MINTED_IDS {
        let never_minted = assert_refused(&router, case, id).await;
        assert_eq!(
            never_minted, after_delete,
            "case {case:?}: a never-minted id and a deleted monitor's id must be refused \
             identically, got {never_minted:?} and {after_delete:?}"
        );
    }

    // Re-creating the name mints a NEW id: the old one still resolves to nothing, while
    // the new one — and the monitor that was never deleted — are accepted.
    let recreated = create(
        &router,
        "recreated",
        json!({"Name": "events-doomed", "Domain": "again.example.com"}),
    )
    .await;
    assert_ne!(
        recreated, doomed,
        "case \"recreated\": the re-created monitor is a new resource, so its id must differ"
    );
    assert_refused(&router, "the id the delete retired", &doomed).await;
    assert_accepted(&router, "the re-created monitor's id", &recreated).await;
    assert_accepted(&router, "the monitor that was never deleted", &kept).await;
}

#[tokio::test]
async fn an_id_that_cannot_be_a_minted_id_is_refused_with_the_same_denial() {
    let (router, engine) = emulator();
    let live = create(
        &router,
        "seed",
        json!({"Name": "events-impossible", "Domain": "example.com"}),
    )
    .await;
    // The reference answer: a well-formed id the store does not hold. Every row below has
    // to be refused with exactly this body.
    let (reference_case, reference_id) = NEVER_MINTED_IDS[0];
    let reference = assert_refused(&router, reference_case, reference_id).await;

    for (case, id) in UNMINTABLE_IDS {
        let refused = assert_refused(&router, case, id).await;
        assert_eq!(
            refused, reference,
            "case {case:?}: an id outside AppMonitorId's grammar must be refused exactly as \
             a well-formed id that resolves to nothing is, got {refused:?} and {reference:?}"
        );
        // The denial is also what it must NOT say: a clause quoting the member, the value
        // or the pattern would tell the caller the id was merely malformed, which is the
        // distinction this endpoint refuses to expose.
        let rendered = refused.to_string().to_ascii_lowercase();
        for leaked in ["validation", "constraint", "pattern", "a-fa-f0-9"] {
            assert!(
                !rendered.contains(leaked),
                "case {case:?}: the denial must say nothing about the member's constraints, \
                 but it contains {leaked:?}: {rendered:?}"
            );
        }
    }

    // The live id's own spelling is exact: upper-casing it names no monitor, so it is
    // refused the same way — while the id as minted is accepted. (A minted id made only of
    // decimal digits is its own upper-case spelling, which is no case to test.)
    let upper = live.to_ascii_uppercase();
    if upper != live {
        let case_variant = assert_refused(&router, "the live id upper-cased", &upper).await;
        assert_eq!(
            case_variant, reference,
            "case \"the live id upper-cased\": expected the same denial as a never-minted \
             id, got {case_variant:?} and {reference:?}"
        );
    }
    assert_accepted(&router, "the id the seed minted", &live).await;

    // Every refused delivery wrote nothing: only the accepted batch's two events are held,
    // and no monitor was invented for a value that cannot name one.
    let state = engine.state::<ComAmazonawsRumRumState>();
    let store = state.lock();
    assert_eq!(
        store.app_monitor_count(REGION),
        1,
        "case \"store after refusals\": expected the one seeded monitor, got {}",
        store.app_monitor_count(REGION)
    );
    let stored = store
        .app_monitor(REGION, "events-impossible")
        .expect("the seeded monitor");
    assert_eq!(
        stored.events.len(),
        2,
        "case \"store after refusals\": expected only the accepted batch's two events, got {}",
        stored.events.len()
    );
}

// ---------------------------------------------------------------------------------------
// The batch a delivery may carry
// ---------------------------------------------------------------------------------------

/// The batch sizes RUM accepts, as its own refusal states them: "Valid size is in range
/// [1, 100]". The range is the SERVICE's — `RumEventList` carries no modelled `@length`
/// (`smithy_query(query="shape", shape="RumEventList")`) — so both ends are read off the
/// refusal RUM answers a batch outside it with, and spelled out here rather than read back
/// out of the crate.
const MIN_BATCH: usize = 1;
const MAX_BATCH: usize = 100;

/// The whole sentence a batch outside that range is refused with: fixed text in which the
/// two numbers are the bounds above.
const BATCH_SIZE_MESSAGE: &str = "Invalid RumEvents size. Valid size is in range [1, 100]";

/// The error code and status the service's own `ValidationException` declares
/// (`smithy_query(query="shape", shape="ValidationException")`: `httpError` 400).
const VALIDATION_CODE: &str = "ValidationException";
const VALIDATION_STATUS: u16 = 400;

/// A `PutRumEvents` body for `id` carrying exactly `events` well-formed events.
///
/// Every event satisfies the constraints `RumEvent` declares — its `id` is a 36-character
/// UUID (`smithy_query(query="shape", shape="RumEvent")`) and `details` is a JSON document
/// — so the only thing a case varies is HOW MANY of them the batch holds: a refusal can
/// then only be the size rule's.
fn batch_of(id: &str, events: usize) -> Value {
    let rum_events: Vec<Value> = (0..events)
        .map(|index| {
            json!({
                "id": format!("{index:08x}-1234-4234-8234-123456789012"),
                "timestamp": 1_704_067_200_u64 + index as u64,
                "type": "com.amazon.rum.session_start_event",
                "metadata": "{\"version\":\"1.0.0\"}",
                "details": format!("{{\"pageId\":\"/page-{index}\"}}"),
            })
        })
        .collect();
    json!({
        "BatchId": "11111111-2222-4333-8444-555555555555",
        "AppMonitorDetails": {"name": "any", "id": id, "version": "1.0.0"},
        "UserDetails": {
            "userId": "aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee",
            "sessionId": "ffffffff-eeee-4ddd-8ccc-bbbbbbbbbbbb",
        },
        "RumEvents": rum_events,
    })
}

/// Deliver a batch of `events` events to the monitor `id` names.
async fn deliver(router: &MultiServiceRouter, id: &str, events: usize) -> crate::support::Reply {
    call(
        router,
        "POST",
        &format!("/appmonitors/{}/", percent_encoded(id)),
        Some(batch_of(id, events)),
    )
    .await
}

/// How many events the monitor named `monitor` holds, read off the store the delivery
/// writes to.
fn held_events(engine: &engine::InMemoryEngine, monitor: &str) -> usize {
    let state = engine.state::<ComAmazonawsRumRumState>();
    let store = state.lock();
    store
        .app_monitor(REGION, monitor)
        .expect("the seeded monitor")
        .events
        .len()
}

#[tokio::test]
async fn a_batch_outside_the_accepted_size_is_refused_whole() {
    let (router, engine) = emulator();
    let monitor = "events-batch-size";
    let id = create(
        &router,
        "seed",
        json!({"Name": monitor, "Domain": "example.com"}),
    )
    .await;

    // Each bound, one past it on each side, and a size well past the upper bound: the rows
    // span what the rule generalises over, and the two ACCEPTED bounds are what keep the
    // refusals from passing on a blanket rejection.
    let sizes: [(usize, bool); 6] = [
        (0, false),
        (MIN_BATCH, true),
        (MIN_BATCH + 1, true),
        (MAX_BATCH, true),
        (MAX_BATCH + 1, false),
        (MAX_BATCH * 2, false),
    ];
    let mut expected_held = 0usize;
    for (events, accepted) in sizes {
        let case = format!("a batch of {events} events");
        let reply = deliver(&router, &id, events).await;
        if accepted {
            assert_eq!(
                reply.status,
                200,
                "case {case:?}: expected PutRumEvents to answer 200, got {} {:?}",
                reply.status,
                String::from_utf8_lossy(&reply.body)
            );
            expected_held += events;
        } else {
            assert_eq!(
                reply.status, VALIDATION_STATUS,
                "case {case:?}: expected HTTP {VALIDATION_STATUS}, got {} {:?}",
                reply.status,
                String::from_utf8_lossy(&reply.body)
            );
            let code = reply.error_code(&case);
            assert_eq!(
                code, VALIDATION_CODE,
                "case {case:?}: expected {VALIDATION_CODE}, got {code:?}"
            );
            let document = reply.json(&case);
            assert_eq!(
                message(&document),
                Some(BATCH_SIZE_MESSAGE),
                "case {case:?}: expected the message {BATCH_SIZE_MESSAGE:?}, got {:?}",
                message(&document)
            );
        }
        // Counted after every row: a refused delivery ingests NOTHING — not even the
        // events a 101-event batch holds below the bound — and an accepted one ingests
        // exactly what it carried.
        let held = held_events(&engine, monitor);
        assert_eq!(
            held, expected_held,
            "case {case:?}: expected the monitor to hold {expected_held} events, got {held}"
        );
    }
}

#[tokio::test]
async fn the_id_decision_is_taken_before_the_batch_size_rule() {
    let (router, engine) = emulator();
    let monitor = "events-decision-order";
    let live = create(
        &router,
        "seed",
        json!({"Name": monitor, "Domain": "example.com"}),
    )
    .await;

    // A batch the size rule refuses, addressed to ids the write cannot be authorized for:
    // the answer is the denial, because the `Id` decision comes first. An id that cannot be
    // a minted id at all is no different from a well-formed one the store does not hold.
    let unresolvable = [
        ("a well-formed id no monitor holds", NEVER_MINTED_IDS[1].1),
        ("an id outside the modelled grammar", UNMINTABLE_IDS[0].1),
    ];
    for (case, id) in unresolvable {
        for events in [0, MAX_BATCH + 1] {
            let case = format!("{case} with a batch of {events} events");
            let reply = deliver(&router, id, events).await;
            assert_eq!(
                reply.status,
                403,
                "case {case:?}: expected the authorization denial (HTTP 403) rather than the \
                 batch-size refusal, got {} {:?}",
                reply.status,
                String::from_utf8_lossy(&reply.body)
            );
            let code = reply.error_code(&case);
            assert_eq!(
                code, "AccessDeniedException",
                "case {case:?}: expected AccessDeniedException, got {code:?}"
            );
            let document = reply.json(&case);
            assert_eq!(
                message(&document),
                Some(CALLER_LACKS_PERMISSIONS_MESSAGE),
                "case {case:?}: expected the message {CALLER_LACKS_PERMISSIONS_MESSAGE:?}, got \
                 {:?}",
                message(&document)
            );
        }
    }

    // The same degenerate batch on an id that DOES resolve reaches the size rule, which is
    // what shows the order above rather than a blanket denial.
    let case = "an empty batch on the live id";
    let reply = deliver(&router, &live, 0).await;
    assert_eq!(
        reply.status, VALIDATION_STATUS,
        "case {case:?}: expected HTTP {VALIDATION_STATUS}, got {} {:?}",
        reply.status,
        String::from_utf8_lossy(&reply.body)
    );
    assert_eq!(
        message(&reply.json(case)),
        Some(BATCH_SIZE_MESSAGE),
        "case {case:?}: expected the message {BATCH_SIZE_MESSAGE:?}, got {:?}",
        message(&reply.json(case))
    );
    assert_eq!(
        held_events(&engine, monitor),
        0,
        "case {case:?}: no refused delivery may be ingested, got {} events",
        held_events(&engine, monitor)
    );
}
