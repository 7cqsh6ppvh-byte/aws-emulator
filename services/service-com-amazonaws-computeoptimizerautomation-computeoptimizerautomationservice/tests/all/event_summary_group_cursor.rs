// SPDX-License-Identifier: CC0-1.0

//! The pages of ONE walk over the status groups `ListAutomationEventSummaries`
//! reports.
//!
//! The rule under test: the rows of this summary are the values of the dimension
//! it groups by that the selection holds an event in, ordered by that value, and
//! a `nextToken` names the ROW the page stopped after — so a resumed page is the
//! groups whose status sorts after it, not a count off the front of a sequence
//! the handler re-derives per call. Which group an event belongs to is a value
//! that moves while a walk is in flight (the clock materialises the transition a
//! run owes, and a rollback starts a new one), so a position would stop denoting
//! the group the previous page stopped before: the pages of one walk must be
//! windows onto ONE sequence of groups — each group reported at most once, in
//! one ascending order, and no group the store still holds after the cursor left
//! out of every page.
//!
//! The rows span what the rule generalises over: what moves the grouping between
//! two pages (the clock settling a run, a modelled `RollbackAutomationEvent`
//! moving an event into a status of its own, an event appearing in a group, and
//! nothing at all), where that lands relative to the cursor (the group the
//! cursor names, a group before it, a group after it, and a group that did not
//! exist when the walk began), and the page size the walk is driven at.
//!
//! Every call goes over the wire: an awsJson1_0 `POST /` through the same
//! [`MultiServiceRouter`] the emulator binary mounts. The last suite below drives
//! the whole thing through modelled operations only — opt in, start two
//! automations, roll one back — and waits for the status the clock owes by
//! POLLING for it, so a slow host only takes longer instead of failing.

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use serde_json::{json, Value};
use service_com_amazonaws_computeoptimizerautomation_computeoptimizerautomationservice::ops::types::EVENT_STATUS_VALUES;
use service_com_amazonaws_computeoptimizerautomation_computeoptimizerautomationservice::state::{
    self, PendingTransition, StoredEvent,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::automation_events::{emulator, now_secs, seed, stored_event};
use crate::automation_rule_lifecycle::{
    assert_refused, call, call_ok, is_next_token, member, string_member,
};
use crate::recommended_action_inventory::opted_in_emulator;

/// The operation whose walk every case here drives.
const OPERATION: &str = "ListAutomationEventSummaries";

/// The output member a page of it lands in.
const ROWS: &str = "automationEventSummaries";

/// A page size above every group count these cases leave, inside the modelled
/// `maxResults` range, so one request serves the whole sequence of rows.
const WHOLE_LISTING: usize = 100;

/// A ceiling on the pages of one walk, so a non-advancing token fails a case
/// instead of hanging it.
const MAX_PAGES: usize = 50;

/// How far ahead a fixture's owed transition falls due. Long enough that it
/// cannot fall due while a page is being served, so each case decides when the
/// clock reaches it ([`make_due`]) rather than the speed of the host deciding.
const NOT_YET_DUE: Duration = Duration::from_secs(3_600);

/// How long a case waits for the status the clock owes an event, and how often
/// it looks again. The deadline is generous: it bounds a hang, never the work.
const SETTLEMENT_DEADLINE: Duration = Duration::from_secs(60);
const SETTLEMENT_POLL: Duration = Duration::from_millis(25);

/// The one `EventType` these fixtures automate, which is also one the rollback
/// step catalogue covers
/// (`smithy_query(query="shape",shape="EventType")`).
const EVENT_TYPE: &str = "UpgradeEbsVolumeType";

/// What happens to the store between the first page of a walk and the rest of
/// it. The index is the fixture event the change is made to.
#[derive(Debug, Clone, Copy)]
enum Interruption {
    /// Nothing at all: the control, whose walk must be the unpaged listing.
    Nothing,
    /// The clock reaches the instant an event's owed status transition falls
    /// due, so the next call materialises it — the write this very handler
    /// performs before it groups.
    ClockSettles(usize),
    /// `RollbackAutomationEvent` over the wire, with the rollback's own
    /// completion then owed as well: the event leaves the status it completed in
    /// for the one its rollback ends in.
    RolledBack(usize),
    /// Another automation event appears in the store, in the status it names.
    EventStored(&'static str),
}

/// One case: the events it starts from as `(status, the terminal status the
/// clock owes it)`, what moves between its pages, and the page size.
#[derive(Debug, Clone, Copy)]
struct Row {
    case: &'static str,
    events: &'static [(&'static str, Option<&'static str>)],
    interruption: Interruption,
    page_size: usize,
}

/// The events a case starts from, in the order the store receives them — which
/// is deliberately NOT the ascending status order the rows come back in, so a
/// walk that paged by where the records sit would be visible here.
fn fixture(rows: &[(&str, Option<&str>)], base: i64) -> Vec<StoredEvent> {
    rows.iter()
        .enumerate()
        .map(|(index, (status, terminal))| {
            let minutes = i64::try_from(index).expect("a small fixture");
            let mut event = stored_event(
                index,
                &state::caller_account_id(),
                EVENT_TYPE,
                status,
                base - 3_600 + minutes * 60,
            );
            // An event mid-run owes a terminal status; one already in a terminal
            // status owes none.
            event.pending = terminal.map(|terminal| PendingTransition {
                due: SystemTime::now() + NOT_YET_DUE,
                terminal_status: terminal.to_string(),
                first_step: 0,
            });
            event
        })
        .collect()
}

/// Bring the instant an event's owed transition falls due into the past, so the
/// next call to the service materialises it.
///
/// A test PRECONDITION, and the one the cases here are about: the transition
/// itself is performed by the handler's own settlement, exactly as it is for an
/// event whose run really did end between two pages. Only WHEN it falls due is
/// decided here, so a case never waits on the settlement delay and never depends
/// on how fast the host serves a page.
fn make_due(engine: &Arc<engine::InMemoryEngine>, event_id: &str, case: &str) {
    let handle = state::service_state(&**engine).expect("the service state is reachable");
    let mut guard = handle.lock();
    let event = guard
        .events
        .get_mut(event_id)
        .unwrap_or_else(|| panic!("case {case:?}: the fixture stored {event_id:?}"));
    let pending = event
        .pending
        .as_mut()
        .unwrap_or_else(|| panic!("case {case:?}: {event_id:?} is mid-run, so a status is owed"));
    pending.due = SystemTime::now()
        .checked_sub(Duration::from_secs(1))
        .expect("an instant before now");
}

/// The `key` of every row a response reports, in the order it reported them.
fn keys_of(body: &Value) -> Vec<String> {
    member(body, ROWS)
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|row| string_member(row, "key"))
        .collect()
}

/// One page of the summaries listing, as `(the keys it reported, the token it
/// minted)`.
async fn page(
    router: &MultiServiceRouter,
    page_size: usize,
    token: Option<&str>,
    case: &str,
) -> (Vec<String>, Option<String>) {
    let mut request = json!({"maxResults": page_size});
    if let Some(token) = token {
        request["nextToken"] = json!(token);
    }
    let body = call_ok(router, OPERATION, &request, case).await;
    let keys = keys_of(&body);
    assert!(
        keys.len() <= page_size,
        "case {case:?}: a page holds at most {page_size} rows, got {keys:?}"
    );
    let minted = body
        .get("nextToken")
        .and_then(Value::as_str)
        .map(ToString::to_string);
    if let Some(token) = &minted {
        assert!(
            is_next_token(token),
            "case {case:?}: nextToken must match ^[A-Za-z0-9+/=]+$, got {token:?}"
        );
    }
    (keys, minted)
}

/// Every group the listing reports right now, in one page.
async fn whole_listing(router: &MultiServiceRouter, case: &str) -> Vec<String> {
    let body = call_ok(router, OPERATION, &json!({"maxResults": WHOLE_LISTING}), case).await;
    assert!(
        body.get("nextToken").is_none(),
        "case {case:?}: a page of {WHOLE_LISTING} must serve every group, got {body}"
    );
    keys_of(&body)
}

/// The rest of a walk, resumed with `token`, appended to what the first page
/// served.
async fn finish_walk(
    router: &MultiServiceRouter,
    page_size: usize,
    first: &[String],
    token: String,
    case: &str,
) -> Vec<String> {
    let mut served: Vec<String> = first.to_vec();
    let mut next = Some(token);
    let mut pages = 1usize;
    while let Some(token) = next {
        let (keys, minted) = page(router, page_size, Some(&token), case).await;
        served.extend(keys);
        next = minted;
        pages += 1;
        assert!(
            pages <= MAX_PAGES,
            "case {case:?}: the walk must terminate, served {served:?} over {pages} pages"
        );
    }
    served
}

/// Assert the contract of a walk over this sequence of groups: every row at most
/// once, in the listing's one ascending order, each keyed by a modelled
/// `EventStatus` value, and no group the listing still holds after the cursor
/// left out of the walk.
fn assert_walk(first: &[String], served: &[String], now_held: &[String], case: &str) {
    let stopped_after = first
        .last()
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: the first page of this walk reports rows"));
    let expected: Vec<String> = first
        .iter()
        .cloned()
        .chain(
            now_held
                .iter()
                .filter(|key| *key > &stopped_after)
                .cloned(),
        )
        .collect();
    assert_eq!(
        served, expected,
        "case {case:?}: the walk must report the groups after {stopped_after:?} once each; \
         expected {expected:?}, got {served:?} with {now_held:?} held"
    );
    assert!(
        served.windows(2).all(|pair| pair[0] < pair[1]),
        "case {case:?}: the walk reports its groups in one ascending order, got {served:?}"
    );
    for key in served {
        assert!(
            EVENT_STATUS_VALUES.contains(&key.as_str()),
            "case {case:?}: a row's key is a modelled EventStatus value, {key:?} is not one of \
             {EVENT_STATUS_VALUES:?}"
        );
    }
}

/// Perform `interruption` between the pages of one walk.
async fn interrupt(
    router: &MultiServiceRouter,
    engine: &Arc<engine::InMemoryEngine>,
    events: &[StoredEvent],
    interruption: Interruption,
    base: i64,
    case: &str,
) {
    match interruption {
        Interruption::Nothing => {}
        Interruption::ClockSettles(index) => make_due(engine, &events[index].event_id, case),
        Interruption::RolledBack(index) => {
            let event_id = events[index].event_id.clone();
            call_ok(
                router,
                "RollbackAutomationEvent",
                &json!({"eventId": &event_id}),
                case,
            )
            .await;
            // A rollback is a run too, so the status it ends in is owed by the
            // clock; owing it NOW keeps the case about where the group moved
            // rather than about when the delay elapses.
            make_due(engine, &event_id, case);
        }
        Interruption::EventStored(status) => {
            // An index no fixture uses, so this is another event rather than a
            // rewrite of one.
            let event = stored_event(
                90,
                &state::caller_account_id(),
                EVENT_TYPE,
                status,
                base - 1_800,
            );
            seed(engine, std::slice::from_ref(&event));
        }
    }
}

/// A change to which group an event belongs to, performed between two pages of
/// one walk, leaves the walk a window onto one sequence of groups.
#[tokio::test]
async fn a_walk_whose_groups_move_under_it_reports_each_group_once() {
    // Three statuses whose store order is not their ascending order, one of them
    // a run the clock still owes a completion.
    const RUNNING_FIRST: &[(&str, Option<&str>)] = &[
        ("InProgress", Some("Complete")),
        ("Failed", None),
        ("Ready", None),
    ];
    // A run that is over, so a rollback can start from it.
    const SETTLED: &[(&str, Option<&str>)] =
        &[("Complete", None), ("Failed", None), ("Ready", None)];

    let rows: [Row; 11] = [
        Row {
            case: "the-clock-settles-the-event-of-a-group-after-the-cursor",
            events: RUNNING_FIRST,
            interruption: Interruption::ClockSettles(0),
            page_size: 1,
        },
        Row {
            case: "the-clock-settles-that-event-with-two-rows-already-served",
            events: RUNNING_FIRST,
            interruption: Interruption::ClockSettles(0),
            page_size: 2,
        },
        Row {
            case: "the-clock-settles-the-event-of-the-group-the-cursor-names",
            events: &[("InProgress", Some("Complete")), ("Ready", None)],
            interruption: Interruption::ClockSettles(0),
            page_size: 1,
        },
        Row {
            case: "a-rollback-moves-the-group-the-first-page-served-to-a-later-one",
            events: SETTLED,
            interruption: Interruption::RolledBack(0),
            page_size: 1,
        },
        Row {
            case: "a-rollback-moves-a-group-the-walk-has-already-passed",
            events: SETTLED,
            interruption: Interruption::RolledBack(0),
            page_size: 2,
        },
        Row {
            case: "an-event-appears-in-a-group-the-walk-has-not-reached",
            events: &[("Complete", None), ("Failed", None)],
            interruption: Interruption::EventStored("Ready"),
            page_size: 1,
        },
        Row {
            case: "an-event-appears-in-a-group-that-did-not-exist-yet",
            events: &[("Complete", None), ("Failed", None)],
            interruption: Interruption::EventStored("RollbackInProgress"),
            page_size: 1,
        },
        Row {
            case: "an-event-appears-in-a-group-the-walk-has-already-passed",
            events: &[("Failed", None), ("Ready", None)],
            interruption: Interruption::EventStored("Complete"),
            page_size: 1,
        },
        Row {
            case: "nothing-moves-at-one-row-a-page",
            events: SETTLED,
            interruption: Interruption::Nothing,
            page_size: 1,
        },
        Row {
            case: "nothing-moves-at-two-rows-a-page",
            events: SETTLED,
            interruption: Interruption::Nothing,
            page_size: 2,
        },
        Row {
            case: "nothing-moves-with-a-page-the-size-of-the-sequence",
            events: &[
                ("Complete", None),
                ("Failed", None),
                ("Ready", None),
                ("RollbackComplete", None),
            ],
            interruption: Interruption::Nothing,
            page_size: 3,
        },
    ];

    for row in rows {
        let case = row.case;
        let (router, engine) = emulator();
        let base = now_secs();
        let events = fixture(row.events, base);
        seed(&engine, &events);

        // The first page, and the token that resumes the walk after it.
        let (first, token) = page(&router, row.page_size, None, case).await;
        let token = token.unwrap_or_else(|| {
            panic!(
                "case {case:?}: a page of {} must leave groups behind it, got {first:?}",
                row.page_size
            )
        });

        interrupt(&router, &engine, &events, row.interruption, base, case).await;

        let served = finish_walk(&router, row.page_size, &first, token, case).await;
        let now_held = whole_listing(&router, case).await;
        assert_walk(&first, &served, &now_held, case);
    }
}

/// The cursor this listing mints names the GROUP its page stopped after, and
/// only the spelling the encoder writes for it is a token the listing accepts.
#[tokio::test]
async fn a_minted_cursor_names_the_group_the_page_stopped_after() {
    for page_size in [1usize, 2, 3] {
        let case = format!("maxResults-{page_size}");
        let case = case.as_str();
        let (router, engine) = emulator();
        let base = now_secs();
        seed(
            &engine,
            &fixture(
                &[
                    ("Complete", None),
                    ("Failed", None),
                    ("Ready", None),
                    ("RollbackComplete", None),
                ],
                base,
            ),
        );

        let (first, token) = page(&router, page_size, None, case).await;
        let token = token
            .unwrap_or_else(|| panic!("case {case:?}: a cut page mints a token, got {first:?}"));
        let cursor = state::decode_page_token(&token)
            .unwrap_or_else(|| panic!("case {case:?}: a minted token decodes, got {token:?}"));
        assert_eq!(
            cursor.resume_after.as_deref(),
            first.last().map(String::as_str),
            "case {case:?}: the cursor must name the group the page stopped after, got {cursor:?}"
        );
        assert_eq!(
            cursor.offset,
            first.len(),
            "case {case:?}: the cursor reports how many rows the walk has served, got {cursor:?}"
        );
        assert_eq!(
            state::encode_page_token(&cursor),
            token,
            "case {case:?}: the cursor must re-encode to the token it was decoded from"
        );

        // (why the token is none of this listing's, the token presented): the
        // same cursor in spellings the encoder cannot write — the hex in
        // uppercase digits, and a cursor naming no group at all — plus one whose
        // position no page of this sequence ever stopped at.
        let refusals: Vec<(String, String)> = vec![
            (
                "the same bytes in uppercase hex".to_string(),
                token.to_uppercase(),
            ),
            (
                "a cursor naming an empty group".to_string(),
                hex::encode(format!("{}:{}:", cursor.offset, cursor.filter_fingerprint)),
            ),
            (
                "a position past the end of the sequence".to_string(),
                state::encode_page_token(&state::PageCursor {
                    offset: WHOLE_LISTING,
                    filter_fingerprint: cursor.filter_fingerprint.clone(),
                    resume_after: None,
                }),
            ),
        ];
        for (why, presented) in refusals {
            let row = format!("{case}: {why}");
            assert!(
                is_next_token(&presented),
                "case {row:?}: the case must satisfy the modelled NextToken pattern, got \
                 {presented:?}"
            );
            let answer = call(
                &router,
                OPERATION,
                &json!({"maxResults": page_size, "nextToken": presented}),
            )
            .await;
            assert_refused(answer, 400, "InvalidParameterValueException", &row);
        }

        // The control: the token as the listing spelled it resumes the walk.
        let (resumed, _) = page(&router, page_size, Some(&token), case).await;
        assert!(
            resumed.iter().all(|key| !first.contains(key)),
            "case {case:?}: the token resumes after the groups the first page served; got \
             {resumed:?} after {first:?}"
        );
    }
}

/// Wait until `GetAutomationEvent` reports `event_id` in `status` — the status
/// the clock owes it. The CONDITION is polled, so a loaded host takes longer
/// rather than failing.
async fn await_status(router: &MultiServiceRouter, event_id: &str, status: &str, case: &str) {
    let deadline = Instant::now() + SETTLEMENT_DEADLINE;
    loop {
        let event = call_ok(
            router,
            "GetAutomationEvent",
            &json!({"eventId": event_id}),
            case,
        )
        .await;
        let seen = string_member(&event, "eventStatus");
        if seen == status {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: {event_id:?} must reach {status:?}, it is still {seen:?}"
        );
        tokio::time::sleep(SETTLEMENT_POLL).await;
    }
}

/// The same rule, driven entirely through modelled operations: two automations
/// started for analysed actions, one of them rolled back, and the rollback
/// settling while a one-row-a-page walk over the summary is in flight.
#[tokio::test]
async fn a_walk_over_modelled_automations_skips_no_group() {
    let case = "rolled-back-mid-walk";
    let router = opted_in_emulator(case).await;

    let listed = call_ok(&router, "ListRecommendedActions", &json!({}), case).await;
    let action_ids: Vec<String> = member(&listed, "recommendedActions")
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|action| string_member(action, "recommendedActionId"))
        .collect();
    assert!(
        action_ids.len() >= 2,
        "case {case:?}: the analysis must describe at least two actions, got {action_ids:?}"
    );

    // Two automations, both carried to the status the clock owes them, so the
    // whole summary is one group.
    let mut started: Vec<String> = Vec::new();
    for action_id in action_ids.iter().take(2) {
        let answer = call_ok(
            &router,
            "StartAutomationEvent",
            &json!({"recommendedActionId": action_id}),
            case,
        )
        .await;
        started.push(string_member(&answer, "eventId"));
    }
    for event_id in &started {
        await_status(&router, event_id, "Complete", case).await;
    }

    // One of them goes back to running, in a status of its own, so the summary
    // holds two groups for the walk below to page over.
    call_ok(
        &router,
        "RollbackAutomationEvent",
        &json!({"eventId": &started[0]}),
        case,
    )
    .await;

    let (first, token) = page(&router, 1, None, case).await;
    let token = token.unwrap_or_else(|| {
        panic!("case {case:?}: two groups cannot fit a page of one, got {first:?}")
    });

    // The clock carries the rollback to its own terminal status while the walk
    // is in flight: the group the first page did not serve is now a different
    // one, and the walk still has to report it.
    await_status(&router, &started[0], "RollbackComplete", case).await;

    let served = finish_walk(&router, 1, &first, token, case).await;
    let now_held = whole_listing(&router, case).await;
    assert_walk(&first, &served, &now_held, case);
    assert!(
        served.len() >= 2,
        "case {case:?}: the walk must report the group the rollback ended in as well as the one \
         the other automation completed in, got {served:?} with {now_held:?} held"
    );
}
