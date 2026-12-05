// SPDX-License-Identifier: CC0-1.0

//! A status change the CLOCK owed a harvest job is recorded with the instant it fell DUE,
//! never with the instant some client happened to look, driven over HTTP through the same
//! router the emulator boots.
//!
//! `ScheduleConfiguration` is when the job runs — `CreateHarvestJobRequest$
//! ScheduleConfiguration` ("The configuration for when the harvest job should run,
//! including start and end times"), from
//! `smithy_query(query="shape", shape="CreateHarvestJobRequest")` — and `ModifiedAt` is
//! "The date and time the harvest job was modified", from
//! `smithy_query(query="shape", shape="GetHarvestJobResponse")`. A job's status changes are
//! therefore modifications its own schedule makes, so:
//!
//! 1. Once the window's START has passed, `ModifiedAt` is that start instant — whatever
//!    delay the first read came after, and whichever reporting operation (`GetHarvestJob`,
//!    `ListHarvestJobs`) materialised it.
//! 2. Once the window's END has passed, `ModifiedAt` is that end instant, on the same
//!    terms.
//! 3. For a window that was already open when the job was created, the due instant is the
//!    emulator's own non-zero span after the create rather than a scheduled instant, so two
//!    identical jobs read after DIFFERENT delays report the same gap between `CreatedAt`
//!    and `ModifiedAt` — the stamp is a function of the job, not of the reader.
//! 4. `ModifiedAt` only ever moves FORWARD: a record's modification instant is the instant
//!    of the latest modification it has had, so a change the clock had already made due,
//!    materialised after a caller's own write stamped the job later, keeps that later stamp
//!    — while still committing, so the version and the entity tag rotate. The same maximum
//!    the other way round is the ordinary case rule 1 covers: a caller write that landed
//!    BEFORE the due instant is superseded by it.
//!
//! Each rule is asserted over a TABLE of windows and read instants rather than over one
//! recorded request.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

// The crate's shared test harness: the control-plane client (`channel_lifecycle`), the one
// `CreateHarvestJob` body plus its schedule clock (`rejection_rule_and_negative_paths`),
// and the tagging calls with their tag-map builder (`resource_tags`).
use crate::channel_lifecycle::Emulator;
use crate::rejection_rule_and_negative_paths::{epoch_seconds_from_now, harvest_body};
use crate::resource_tags::map_of;

/// The hierarchy every row hangs its job off, all matching the model's `ResourceName`
/// pattern `^[a-zA-Z0-9_-]+$`.
const GROUP: &str = "hjm-group";
const CHANNEL: &str = "hjm-channel";
const ENDPOINT: &str = "hjm-endpoint";
const MANIFEST: &str = "index";
const JOB: &str = "hjm-job";

/// The statuses of `HarvestJobStatus` these rows settle in.
const IN_PROGRESS: &str = "IN_PROGRESS";
const FAILED: &str = "FAILED";

/// How close two instants have to be to count as the same instant. Ten milliseconds is far
/// below the lag every row puts between a transition falling due and the read that
/// observes it, so a stamp taken from the read instant cannot slip through.
const SAME_INSTANT: f64 = 0.01;

/// The least a read lags the transition it observes, so a `ModifiedAt` stamped with the
/// READ instant would miss the due instant by at least this much.
const LEAST_READ_LAG: f64 = 0.5;

/// The resolution a caller's own write is stamped at.
///
/// The service keeps its clock to whole milliseconds (`crate::state::now`), while a due
/// instant a schedule names is an exact second, so a write that arrives inside the same
/// millisecond as such an instant is stamped AT it rather than after it. Rule 4's rows
/// wait for the clock to clear that millisecond before they write, so what their
/// comparison against the sentinel's due instant asserts is the RULE and not how quickly
/// the host got from the sentinel settling to the write.
const STAMP_RESOLUTION: f64 = 0.001;

/// A fresh emulator holding the channel group, channel and origin endpoint a harvest job
/// needs, and no harvest job yet.
async fn emulator_with_endpoint(case: &str) -> Emulator {
    let emulator = Emulator::new();
    let (status, body) = emulator.create_group(GROUP, json!({})).await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateChannelGroup expected 200, got {status} {body}"
    );
    let (status, body) = emulator.create_channel(GROUP, CHANNEL, json!({})).await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateChannel expected 200, got {status} {body}"
    );
    let (status, body) = emulator
        .create_endpoint(
            GROUP,
            CHANNEL,
            ENDPOINT,
            json!({
                "ContainerType": "TS",
                "HlsManifests": [{"ManifestName": MANIFEST}],
            }),
        )
        .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateOriginEndpoint expected 200, got {status} {body}"
    );
    emulator
}

/// The job collection of the suite's endpoint.
fn collection() -> String {
    format!("/channelGroup/{GROUP}/channel/{CHANNEL}/originEndpoint/{ENDPOINT}/harvestJob")
}

/// Create the suite's job over the window `[start, end]` (epoch seconds) and return the
/// create's own response.
async fn create_job(emulator: &Emulator, case: &str, start: f64, end: f64) -> Value {
    let mut body = harvest_body(start, end, &[MANIFEST]);
    body["HarvestJobName"] = json!(JOB);
    let (status, created) = emulator.call("POST", &collection(), Some(body)).await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateHarvestJob expected 200, got {status} {created}"
    );
    created
}

/// `GetHarvestJob` on the suite's job.
async fn read_job(emulator: &Emulator, case: &str) -> Value {
    let (status, body) = emulator
        .call("GET", &format!("{}/{JOB}", collection()), None)
        .await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetHarvestJob expected 200, got {status} {body}"
    );
    body
}

/// The suite's job as `ListHarvestJobs` projects it — the OTHER reporting path through the
/// same materialisation.
async fn listed_job(emulator: &Emulator, case: &str) -> Value {
    let (status, body) = emulator
        .call(
            "GET",
            &format!(
                "/channelGroup/{GROUP}/harvestJob?originEndpointName={ENDPOINT}&maxResults=100"
            ),
            None,
        )
        .await;
    assert_eq!(
        status, 200,
        "case {case:?}: ListHarvestJobs expected 200, got {status} {body}"
    );
    let items = body["Items"].as_array().cloned().unwrap_or_default();
    items
        .iter()
        .find(|item| item["HarvestJobName"] == json!(JOB))
        .unwrap_or_else(|| panic!("case {case:?}: the list must report the job: {body}"))
        .clone()
}

/// A member of a job projection, as a string (`""` when absent).
fn text(job: &Value, name: &str) -> String {
    job[name].as_str().unwrap_or_default().to_string()
}

/// A timestamp member of a job projection, as epoch seconds.
fn instant(job: &Value, name: &str, case: &str) -> f64 {
    job[name]
        .as_f64()
        .unwrap_or_else(|| panic!("case {case:?}: expected a {name} timestamp, got {job}"))
}

/// Wait until the wall clock reaches `target` (epoch seconds), so a row reads at an instant
/// its window is defined against rather than one its own setup time has shifted.
async fn sleep_until(target: f64) {
    let remaining = target - epoch_seconds_from_now(0.0);
    if remaining > 0.0 {
        tokio::time::sleep(Duration::from_secs_f64(remaining)).await;
    }
}

/// One row of the scheduled-instant table: a window, the instant the job is first read at,
/// and which end of the window the status it then reports became due at. Every offset is
/// in seconds from the one base instant the row computes.
#[derive(Debug, Clone, Copy)]
struct Row {
    label: &'static str,
    start_offset: f64,
    end_offset: f64,
    read_offset: f64,
    settled: &'static str,
    /// Whether the due instant is the window's END (otherwise its START).
    due_at_window_end: bool,
}

/// Windows that open AFTER the job is created, so the `QUEUED` -> `IN_PROGRESS` transition
/// falls due exactly at the scheduled start. The rows differ in where that start sits and
/// in how long the reader waited before looking. Every start is past the emulator's own
/// transition span, so the scheduled instant is the later of the two and therefore the one
/// the transition falls due at.
const OPENING_ROWS: &[Row] = &[
    Row {
        label: "a window that opens four seconds in, read a second after it opened",
        start_offset: 4.0,
        end_offset: 600.0,
        read_offset: 5.0,
        settled: IN_PROGRESS,
        due_at_window_end: false,
    },
    Row {
        label: "the same window, read three seconds after it opened instead",
        start_offset: 4.0,
        end_offset: 600.0,
        read_offset: 7.0,
        settled: IN_PROGRESS,
        due_at_window_end: false,
    },
    Row {
        label: "a window that opens four and a half seconds in, read two seconds later",
        start_offset: 4.5,
        end_offset: 90.0,
        read_offset: 6.5,
        settled: IN_PROGRESS,
        due_at_window_end: false,
    },
];

/// Windows that CLOSE after the job is created, so the `IN_PROGRESS` -> `FAILED` transition
/// falls due exactly at the scheduled end. The rows differ in the window's length and in
/// when the reader looked. Every window is longer than the emulator's own transition span,
/// so the scheduled end is the later of the two.
const CLOSING_ROWS: &[Row] = &[
    Row {
        label: "a four-second window, read two seconds after it closed",
        start_offset: 4.0,
        end_offset: 8.0,
        read_offset: 10.0,
        settled: FAILED,
        due_at_window_end: true,
    },
    Row {
        label: "a five-and-a-half-second window, read just after it closed",
        start_offset: 4.0,
        end_offset: 9.5,
        read_offset: 10.1,
        settled: FAILED,
        due_at_window_end: true,
    },
];

/// RULES 1 and 2 — the stamp is the scheduled instant the transition fell due at, not the
/// instant of the read that materialised it.
async fn a_due_transition_is_stamped_with_the_scheduled_instant(rows: &[Row]) {
    for row in rows {
        let label = row.label;
        let emulator = emulator_with_endpoint(label).await;
        // Rounded UP, so every offset below is at least that far ahead of the create: a
        // window whose start the create had already passed would fall due at the
        // emulator's own span instead, which is what RULE 3 covers.
        let base = epoch_seconds_from_now(0.0).ceil();
        let start = base + row.start_offset;
        let end = base + row.end_offset;
        let created = create_job(&emulator, label, start, end).await;
        let created_at = instant(&created, "CreatedAt", label);
        let due = if row.due_at_window_end { end } else { start };
        assert!(
            due - created_at >= LEAST_READ_LAG,
            "case {label:?}: the row's transition must fall due after the create at \
             {created_at}, due at {due}"
        );

        sleep_until(base + row.read_offset).await;
        // The wall clock the read happens at: what a stamp taken from the OBSERVATION
        // would carry instead.
        let observed_at = epoch_seconds_from_now(0.0);
        assert!(
            observed_at - due >= LEAST_READ_LAG,
            "case {label:?}: the row must read at least {LEAST_READ_LAG}s after the \
             transition fell due at {due}, read at {observed_at}"
        );
        let settled = read_job(&emulator, label).await;
        assert_eq!(
            text(&settled, "Status"),
            row.settled,
            "case {label:?}: expected {} by the time of the read, got {settled}",
            row.settled
        );

        let stamped = instant(&settled, "ModifiedAt", label);
        assert!(
            (stamped - due).abs() < SAME_INSTANT,
            "case {label:?}: expected ModifiedAt {due} (the instant the transition fell \
             due), got {stamped} in {settled}"
        );
        assert!(
            stamped >= created_at,
            "case {label:?}: expected ModifiedAt at or after CreatedAt {created_at}, got \
             {stamped}"
        );

        // The other reporting path materialises through the same helper, so it must report
        // the same stamp rather than restamping the job with its own instant.
        let listed = listed_job(&emulator, label).await;
        let listed_stamp = instant(&listed, "ModifiedAt", label);
        assert!(
            (listed_stamp - stamped).abs() < SAME_INSTANT,
            "case {label:?}: ListHarvestJobs must report ModifiedAt {stamped}, got \
             {listed_stamp} in {listed}"
        );
        assert_eq!(
            text(&listed, "Status"),
            row.settled,
            "case {label:?}: ListHarvestJobs must agree about the status, got {listed}"
        );

        // Reading again materialises nothing, so neither the stamp nor the tag moves.
        let again = read_job(&emulator, label).await;
        for name in ["Status", "ETag", "ModifiedAt"] {
            assert_eq!(
                again[name], settled[name],
                "case {label:?}: reading again must not move {name}, got {} where {} was \
                 reported",
                again[name], settled[name]
            );
        }
    }
}

#[tokio::test]
async fn opening_a_scheduled_window_stamps_the_job_with_that_start_instant() {
    a_due_transition_is_stamped_with_the_scheduled_instant(OPENING_ROWS).await;
}

#[tokio::test]
async fn closing_a_scheduled_window_stamps_the_job_with_that_end_instant() {
    a_due_transition_is_stamped_with_the_scheduled_instant(CLOSING_ROWS).await;
}

/// One row of the already-settled table: a window that had opened (or closed) before the
/// job was created, so the due instant is the emulator's own span after the create.
#[derive(Debug, Clone, Copy)]
struct SettledRow {
    label: &'static str,
    start_offset: f64,
    end_offset: f64,
    settled: &'static str,
}

/// Windows the create cannot be ahead of: the clock owes the transitions straight away, so
/// the only thing that may decide the stamp is the job's own create instant.
const SETTLED_ROWS: &[SettledRow] = &[
    SettledRow {
        label: "a window that opened an hour before the job and is still open",
        start_offset: -3600.0,
        end_offset: 3600.0,
        settled: IN_PROGRESS,
    },
    SettledRow {
        label: "a window that had closed an hour before the job",
        start_offset: -7200.0,
        end_offset: -3600.0,
        settled: FAILED,
    },
];

/// The delays two otherwise identical jobs are first read after. Both are past every span
/// the emulator owes such a job — two transition spans for a window that had already
/// closed — so each read observes the same settled status.
const UNEQUAL_READ_DELAYS: [Duration; 2] =
    [Duration::from_millis(6_500), Duration::from_millis(8_500)];

/// RULE 3 — with no scheduled instant to stamp, the gap between `CreatedAt` and
/// `ModifiedAt` is still the job's own: identical for a reader that looked early and one
/// that looked late.
#[tokio::test]
async fn the_stamp_of_a_job_whose_window_was_already_open_does_not_depend_on_the_reader() {
    for row in SETTLED_ROWS {
        let mut gaps: Vec<(Duration, f64)> = Vec::new();
        for delay in UNEQUAL_READ_DELAYS {
            let label = row.label;
            let emulator = emulator_with_endpoint(label).await;
            let base = epoch_seconds_from_now(0.0).ceil();
            let created = create_job(
                &emulator,
                label,
                base + row.start_offset,
                base + row.end_offset,
            )
            .await;
            let created_at = instant(&created, "CreatedAt", label);

            tokio::time::sleep(delay).await;
            let observed_at = epoch_seconds_from_now(0.0);
            let settled = read_job(&emulator, label).await;
            assert_eq!(
                text(&settled, "Status"),
                row.settled,
                "case {label:?} read after {delay:?}: expected {}, got {settled}",
                row.settled
            );
            let stamped = instant(&settled, "ModifiedAt", label);
            assert!(
                stamped > created_at,
                "case {label:?} read after {delay:?}: a materialised transition must move \
                 ModifiedAt past CreatedAt {created_at}, got {stamped}"
            );
            assert!(
                observed_at - stamped >= LEAST_READ_LAG,
                "case {label:?} read after {delay:?}: expected ModifiedAt at least \
                 {LEAST_READ_LAG}s before the read at {observed_at}, got {stamped}"
            );
            gaps.push((delay, stamped - created_at));
        }
        let (early_delay, early_gap) = gaps[0];
        let (late_delay, late_gap) = gaps[1];
        assert!(
            (early_gap - late_gap).abs() < SAME_INSTANT,
            "case {:?}: the gap from CreatedAt to ModifiedAt must not depend on the read \
             delay — {early_gap} after {early_delay:?} against {late_gap} after \
             {late_delay:?}",
            row.label
        );
    }
}

/// The SECOND origin endpoint rule 4's rows hang their sentinel job off, and that job's
/// name: `GetHarvestJob` materialises only the job it names, so a row can watch the clock
/// through this job while the job under test stays unsettled.
const SENTINEL_ENDPOINT: &str = "hjm-sentinel-endpoint";
const SENTINEL_JOB: &str = "hjm-sentinel-job";

/// How long a row waits for the clock to make a job's transitions due before it gives up.
/// Far above every span the emulator owes such a job, so a loaded or slow host still gets
/// there; the row stops as soon as the status it waits for is reported.
const SETTLE_DEADLINE: Duration = Duration::from_secs(120);

/// How long a row waits between two looks at the sentinel job.
const POLL_INTERVAL: Duration = Duration::from_millis(100);

/// Where rule 4's sentinel job's window OPENS, as an offset from the row's base instant.
///
/// The job under test is created for a window the create is already inside or past, so
/// every instant the clock owes it is one emulator span after its create — and that span is
/// shorter than this offset (the same assumption `OPENING_ROWS` makes of its own starts).
/// The sentinel's transitions are therefore owed LATER than the ones under test, which is
/// what makes the sentinel settling proof that those have fallen due.
const SENTINEL_START_OFFSET: f64 = 4.0;

/// Where rule 4's sentinel job's window CLOSES, for a row that waits for the sentinel to
/// reach the status the END of a window brings: just after it opens, so the sentinel's exit
/// from `IN_PROGRESS` is owed one emulator span after that — again later than the same
/// instant of the job under test. A row that waits only for the window to OPEN keeps the
/// sentinel inside its window for the whole case.
fn sentinel_end_offset(settled: &str) -> f64 {
    if settled == IN_PROGRESS {
        3600.0
    } else {
        SENTINEL_START_OFFSET + 1.0
    }
}

/// A write the CALLER makes, which stamps the instant its request arrived. Both variants
/// reach the harvest job's own stored tag map, and neither materialises anything the clock
/// owed, so a row's write lands while the transitions are still owed.
#[derive(Debug, Clone, Copy)]
enum CallerWrite {
    /// `TagResource` with these pairs.
    Tag(&'static [(&'static str, &'static str)]),
    /// `UntagResource` with these keys.
    Untag(&'static [&'static str]),
}

/// One row of the monotonic-stamp table: a window the create is already past the start (or
/// the end) of, the tags the job is created with, the caller write that then lands while
/// the clock's transitions are still owed, and the status the job must have settled in by
/// the read that materialises them.
#[derive(Debug, Clone, Copy)]
struct MonotonicRow {
    label: &'static str,
    start_offset: f64,
    end_offset: f64,
    created_with: &'static [(&'static str, &'static str)],
    write: CallerWrite,
    settled: &'static str,
}

/// RULE 4's rows. They differ in how much the clock owed the job when the caller's write
/// landed — one transition for a window still open, both transitions and the export for a
/// window already closed — and in which caller write it was: a `TagResource` that adds
/// keys, one that replaces the value of a key the create stored, and an `UntagResource`
/// that removes one. Every write really changes the stored map, so every row is a write
/// that commits.
const MONOTONIC_ROWS: &[MonotonicRow] = &[
    MonotonicRow {
        label: "a window still open, new keys written after the transition fell due",
        start_offset: -3600.0,
        end_offset: 3600.0,
        created_with: &[],
        write: CallerWrite::Tag(&[("env", "prod"), ("team", "video")]),
        settled: IN_PROGRESS,
    },
    MonotonicRow {
        label: "a window still open, a stored tag value replaced after the transition fell due",
        start_offset: -60.0,
        end_offset: 7200.0,
        created_with: &[("env", "prod")],
        write: CallerWrite::Tag(&[("env", "staging")]),
        settled: IN_PROGRESS,
    },
    MonotonicRow {
        label: "a window already closed, a stored tag key removed after the export fell due",
        start_offset: -7200.0,
        end_offset: -3600.0,
        created_with: &[("env", "prod"), ("team", "video")],
        write: CallerWrite::Untag(&["env"]),
        settled: FAILED,
    },
    MonotonicRow {
        label: "a window already closed, a new key written after the export fell due",
        start_offset: -120.0,
        end_offset: -30.0,
        created_with: &[("env", "prod")],
        write: CallerWrite::Tag(&[("costCenter", "1234")]),
        settled: FAILED,
    },
];

/// A fresh emulator holding the hierarchy plus the second origin endpoint rule 4's sentinel
/// job hangs off.
async fn emulator_with_sentinel_endpoint(case: &str) -> Emulator {
    let emulator = emulator_with_endpoint(case).await;
    let (status, body) = emulator
        .create_endpoint(
            GROUP,
            CHANNEL,
            SENTINEL_ENDPOINT,
            json!({
                "ContainerType": "TS",
                "HlsManifests": [{"ManifestName": MANIFEST}],
            }),
        )
        .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateOriginEndpoint for the sentinel expected 200, got {status} {body}"
    );
    emulator
}

/// The job collection of `endpoint`.
fn collection_of(endpoint: &str) -> String {
    format!("/channelGroup/{GROUP}/channel/{CHANNEL}/originEndpoint/{endpoint}/harvestJob")
}

/// Create one harvest job named `job` under `endpoint`, over the window `[start, end]`
/// (epoch seconds) and carrying `tags`, and return the create's own response.
async fn create_job_under(
    emulator: &Emulator,
    case: &str,
    endpoint: &str,
    job: &str,
    start: f64,
    end: f64,
    tags: &[(&str, &str)],
) -> Value {
    let mut body = harvest_body(start, end, &[MANIFEST]);
    body["HarvestJobName"] = json!(job);
    body["Tags"] = json!(map_of(tags));
    let (status, created) = emulator
        .call("POST", &collection_of(endpoint), Some(body))
        .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateHarvestJob for {job} expected 200, got {status} {created}"
    );
    created
}

/// `GetHarvestJob` on one named job of `endpoint`.
async fn read_job_under(emulator: &Emulator, case: &str, endpoint: &str, job: &str) -> Value {
    let (status, body) = emulator
        .call("GET", &format!("{}/{job}", collection_of(endpoint)), None)
        .await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetHarvestJob on {job} expected 200, got {status} {body}"
    );
    body
}

/// Look at `job` under `endpoint` until it reports `wanted`, and answer that projection.
///
/// The row waits for the CONDITION — the clock having made the job's transitions due, as
/// the job itself reports them — rather than for a fixed delay, so no host's speed decides
/// whether it holds.
async fn poll_until_status(
    emulator: &Emulator,
    case: &str,
    endpoint: &str,
    job: &str,
    wanted: &str,
) -> Value {
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let projection = read_job_under(emulator, case, endpoint, job).await;
        if text(&projection, "Status") == wanted {
            return projection;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: {job} must reach {wanted} within {SETTLE_DEADLINE:?}, last reported \
             {projection}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// RULE 4 — a transition the clock had already made due, materialised after a caller's own
/// write, keeps the write's later stamp instead of rewinding `ModifiedAt` to the instant it
/// fell due.
#[tokio::test]
async fn a_due_transition_never_rewinds_a_later_caller_write() {
    for row in MONOTONIC_ROWS {
        let label = row.label;
        let emulator = emulator_with_sentinel_endpoint(label).await;
        let base = epoch_seconds_from_now(0.0).ceil();
        let start = base + row.start_offset;
        let end = base + row.end_offset;

        // The job under test, created FIRST, so every instant the clock owes it is owed no
        // later than the same instant of the sentinel created next.
        let created = create_job_under(
            &emulator,
            label,
            ENDPOINT,
            JOB,
            start,
            end,
            row.created_with,
        )
        .await;
        let created_at = instant(&created, "CreatedAt", label);
        let created_etag = text(&created, "ETag");
        let arn = text(&created, "Arn");
        assert!(
            !arn.is_empty(),
            "case {label:?}: a create must report the job's Arn, got {created}"
        );

        // A job on the OTHER endpoint, which the row polls instead of the job under test: a
        // read materialises only the job it names, so the job under test is left with its
        // transitions still owed while the clock runs. Its window is scheduled LATER, so
        // every instant the clock owes the job under test has fallen due by the time this
        // one reports the status the row waits for.
        create_job_under(
            &emulator,
            label,
            SENTINEL_ENDPOINT,
            SENTINEL_JOB,
            base + SENTINEL_START_OFFSET,
            base + sentinel_end_offset(row.settled),
            &[],
        )
        .await;
        let sentinel =
            poll_until_status(&emulator, label, SENTINEL_ENDPOINT, SENTINEL_JOB, row.settled).await;
        // The sentinel's own stamp is the instant ITS last transition fell due, which is
        // later than every instant the job under test was owed.
        let sentinel_due = instant(&sentinel, "ModifiedAt", label);
        assert!(
            sentinel_due > created_at,
            "case {label:?}: the sentinel's due instant must be after the create at \
             {created_at}, got {sentinel_due}"
        );

        // The caller's own write, with no read of the job under test in between: it stamps
        // the instant it arrived, which is already past every instant the clock owed.
        //
        // The write waits for one CONDITION first — the clock standing more than one
        // stamp resolution past the sentinel's due instant ([`STAMP_RESOLUTION`]) — so the
        // instant it stamps is necessarily LATER than that due instant rather than equal
        // to it. The wait looks again in a loop instead of sleeping for a fixed time, and
        // on a host that got here with the clock already past that instant it does not
        // wait at all.
        let clock_deadline = Instant::now() + SETTLE_DEADLINE;
        while epoch_seconds_from_now(0.0) <= sentinel_due + STAMP_RESOLUTION {
            assert!(
                Instant::now() < clock_deadline,
                "case {label:?}: the clock must pass the sentinel's due instant \
                 {sentinel_due} within {SETTLE_DEADLINE:?}"
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        }
        let before_write = epoch_seconds_from_now(0.0);
        let (status, body) = match row.write {
            CallerWrite::Tag(pairs) => emulator.tag(&arn, &map_of(pairs)).await,
            CallerWrite::Untag(keys) => emulator.untag(&arn, keys).await,
        };
        let after_write = epoch_seconds_from_now(0.0);
        assert_eq!(
            status, 204,
            "case {label:?}: the caller write {:?} expected its modelled 204, got {status} {body}",
            row.write
        );

        // The read that materialises what the clock owed, all of it due before the write.
        let settled = read_job_under(&emulator, label, ENDPOINT, JOB).await;
        assert_eq!(
            text(&settled, "Status"),
            row.settled,
            "case {label:?}: the row needs the due transition materialised by this read, got \
             {settled}"
        );
        let stamped = instant(&settled, "ModifiedAt", label);
        assert!(
            stamped >= before_write - SAME_INSTANT,
            "case {label:?}: expected ModifiedAt at or after the caller write at \
             {before_write}, got {stamped} in {settled}"
        );
        assert!(
            stamped <= after_write + SAME_INSTANT,
            "case {label:?}: expected ModifiedAt no later than the caller write at \
             {after_write}, got {stamped} in {settled}"
        );
        assert!(
            stamped > created_at,
            "case {label:?}: expected ModifiedAt after CreatedAt {created_at}, got {stamped}"
        );
        // Stated once more without the test's own clock: the sentinel job is the same job
        // settled by the clock ALONE, and its stamp is a due instant later than any the job
        // under test was owed — so a stamp rewound to a due instant cannot be at or after
        // the sentinel's.
        assert!(
            stamped > sentinel_due,
            "case {label:?}: the caller write landed after the sentinel's last transition \
             fell due at {sentinel_due}, so expected a later ModifiedAt, got {stamped} in \
             {settled}"
        );
        // The due change was still COMMITTED: it moved the status, so the version it wrote
        // rotates the entity tag the create reported.
        assert_ne!(
            text(&settled, "ETag"),
            created_etag,
            "case {label:?}: the materialised transition must rotate the entity tag, got \
             {created_etag} both times"
        );

        // Nothing is owed any more, so neither reporting path moves the stamp again.
        let again = read_job_under(&emulator, label, ENDPOINT, JOB).await;
        for name in ["Status", "ETag", "ModifiedAt"] {
            assert_eq!(
                again[name], settled[name],
                "case {label:?}: reading again must not move {name}, got {} where {} was \
                 reported",
                again[name], settled[name]
            );
        }
        let listed = listed_job(&emulator, label).await;
        let listed_stamp = instant(&listed, "ModifiedAt", label);
        assert!(
            (listed_stamp - stamped).abs() < SAME_INSTANT,
            "case {label:?}: ListHarvestJobs must report ModifiedAt {stamped}, got \
             {listed_stamp} in {listed}"
        );
    }
}

/// The windows the contrast rows schedule, each opening far enough ahead that the caller's
/// write lands before the transition falls due.
const SUPERSEDED_ROWS: &[(&str, f64)] = &[
    ("a window that opens four seconds in, tagged before it opened", 4.0),
    ("a window that opens six seconds in, tagged before it opened", 6.0),
];

/// RULE 4, the other way round — the stamp is the LATER of the two instants, so a caller
/// write that landed BEFORE the transition fell due is superseded by the due instant rather
/// than held onto.
#[tokio::test]
async fn a_caller_write_before_the_due_instant_is_superseded_by_it() {
    for (label, start_offset) in SUPERSEDED_ROWS {
        let emulator = emulator_with_endpoint(label).await;
        let base = epoch_seconds_from_now(0.0).ceil();
        let start = base + start_offset;
        let created = create_job_under(
            &emulator,
            label,
            ENDPOINT,
            JOB,
            start,
            base + 3600.0,
            &[("env", "prod")],
        )
        .await;
        let arn = text(&created, "Arn");

        let (status, body) = emulator.tag(&arn, &map_of(&[("env", "staging")])).await;
        let written_at = epoch_seconds_from_now(0.0);
        assert_eq!(
            status, 204,
            "case {label:?}: TagResource expected its modelled 204, got {status} {body}"
        );
        assert!(
            start - written_at >= LEAST_READ_LAG,
            "case {label:?}: the row needs the write at {written_at} to land at least \
             {LEAST_READ_LAG}s before the window opens at {start}"
        );

        // The read is what materialises the transition here, so the row polls the job
        // itself until the window it scheduled has opened.
        let settled = poll_until_status(&emulator, label, ENDPOINT, JOB, IN_PROGRESS).await;
        let stamped = instant(&settled, "ModifiedAt", label);
        assert!(
            (stamped - start).abs() < SAME_INSTANT,
            "case {label:?}: expected ModifiedAt {start} (the instant the window opened, \
             later than the tag write at {written_at}), got {stamped} in {settled}"
        );
    }
}
