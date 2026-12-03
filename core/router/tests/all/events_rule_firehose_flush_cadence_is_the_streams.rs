// SPDX-License-Identifier: CC0-1.0

//! The flush cadence of a Firehose delivery stream is the STREAM's own, not its producer's: a
//! producer that stops putting records for part of an interval and starts again finds that
//! interval already running, so the flush that ends it writes only the records it put since —
//! a fraction of what a full interval's object holds.
//!
//! The rule under test: `BufferingHints$IntervalInSeconds` is "buffer incoming data for the
//! specified period of time, in seconds, before delivering it to the destination", the pair
//! stated as "Firehose buffers data up to 5 MB or for 5 minutes, whichever condition is
//! satisfied first" (`CreateDeliveryStream`) — the LONGEST a record is held, which makes the
//! interval the PERIOD of the stream's own flush cadence rather than a wait charged to each
//! arrival. So a record that arrives while an interval is already running rides the flush
//! that interval ends in and waits only what is LEFT of it, whether that interval began with
//! the previous flush or with the stream itself. A cadence re-laid by the first arrival after
//! every quiet spell would instead re-synchronise itself to the producer: the buffer that
//! producer reopened would get a whole interval of its own, so its object would hold a FULL
//! interval's worth of records however late into the running interval the producer came back
//! — and every record it put would then wait the producer's own spacing rather than the part
//! of the interval that was left.
//!
//! What a leg observes is CONTENT, never the clock: how many records each delivered object
//! holds, counted out of the object's own body. A leg publishes at one record per turn of the
//! shared loop, so the object its resumption opened holds a KNOWN fraction of what a full
//! interval's object holds — the part of the interval that was left when it came back —
//! measured against the leg's own full objects. Nothing here asserts on elapsed time and
//! nothing sleeps for an outcome: a slower host puts fewer records into every interval, which
//! scales both sides of each comparison, and the pause itself is counted in the leg's own
//! measured turns-per-interval.
//!
//! EventBridge's part of the contract: for every target of a rule whose `EventPattern`
//! matched it makes the call that target's service is invoked by — `firehose:PutRecord` for a
//! delivery stream — acting as the target's `RoleArn`, and the record then follows the
//! stream's own buffering contract, which is what every leg below reads.
//!
//! What this adds to its siblings. `firehose_buffer_flush_carries_mid_interval_arrivals` and
//! `events_rule_firehose_trickle_rides_the_pending_flush` pin that ONE flush carries every
//! record accepted since the previous one, including the arrivals of the interval already
//! running; neither pins WHERE those flushes fall, which is what a producer's end-to-end
//! latency is made of — a cadence that follows the producer holds every record it accepts for
//! the producer's own spacing, however short the interval left to run.
//!
//! Only a cross-service suite can pin it: the flow spans four services over ONE engine
//! exactly as `core/router/src/lib.rs` mounts them — EventBridge for the rules and the
//! publications, IAM for the roles both calls are made under, Firehose for the buffers and
//! their flush cadence, and Amazon S3 for the objects those flushes write. The emulator, the
//! roles, the request encoders and the reading of one object's records are the sibling
//! suites'.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use serde_json::json;
use smithy_server_runtime::MultiServiceRouter;

use super::events_rule_firehose_target_delivery::{emulator, given_role, send, REGION};
use super::events_rule_firehose_trickle_rides_the_pending_flush::held;
use super::firehose_buffer_flush_carries_mid_interval_arrivals::{
    body_of, json_call, keys_under,
};

/// The bucket every leg delivers into; each leg has its own `Prefix` under it.
const BUCKET: &str = "events-firehose-stream-cadence";

/// The role every STREAM delivers under: Firehose has to be able to assume it, and it has to
/// allow the object write the delivery makes.
const DELIVERY_ROLE: &str = "stream-cadence-delivery-role";

/// The role every TARGET is invoked under, and the call EventBridge makes on a delivery
/// stream that role therefore has to allow.
const TARGET_ROLE: &str = "stream-cadence-target-role";
const PUT_RECORD_ACTION: &str = "firehose:PutRecord";

/// The `detail-type` every publication carries.
const DETAIL_TYPE: &str = "sim2real.test.cadence";

/// One turn of the loop that publishes for every leg that is due and re-reads every leg's
/// destination. A property of the cases, never a wait for an outcome.
const TICK: Duration = Duration::from_millis(100);

/// How many objects a leg's FIRST burst is read before it stops publishing: the one its own
/// first record opened, the ones whole intervals wrote, and enough of those for the leg to
/// measure how many turns one of its intervals takes.
const OBJECTS_BEFORE_THE_PAUSE: usize = 4;

/// How many objects a leg is read after it starts publishing again: the one its resumption
/// opened and two the cadence then wrote whole.
const OBJECTS_AFTER_THE_PAUSE: usize = 3;

/// How long the loop may run before the suite fails: many times the longest a leg takes to be
/// read its objects, so a loaded host never fails a flush the clock would have made.
const DEADLINE: Duration = Duration::from_secs(180);

/// How often Firehose is looked at again while a stream is still `CREATING`.
const POLL: Duration = Duration::from_millis(50);

/// One leg: a stream, the interval it asks for, and how long its producer pauses.
struct Row {
    case: &'static str,
    /// Names this leg's stream, rule, destination prefix and markers, so legs cannot collide.
    name: &'static str,
    /// `BufferingHints$IntervalInSeconds` for this leg's destination, which is the period of
    /// its stream's flush cadence.
    interval: u64,
    /// How long this leg's producer pauses past the flush that drained its first burst, in
    /// QUARTERS of an interval. A pause that is not a whole number of intervals is what tells
    /// the two cadences apart: what is LEFT of the interval the producer comes back into is
    /// what the next flush can hold.
    pause_quarters: usize,
}

/// The legs.
///
/// They differ along what the rule generalises over: the interval the stream asks to hold its
/// records for (three values well inside the published range 0..900 —
/// `smithy_query(query="shape",shape="IntervalInSeconds")`) and how far into an interval the
/// producer comes back (halfway, three quarters of the way, and halfway past a whole interval)
/// — so the object its resumption opens is owed a half, a quarter and a half of a whole one.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a producer coming back halfway into a 2 s interval",
            name: "cadence-2s-halfway-in",
            interval: 2,
            pause_quarters: 2,
        },
        Row {
            case: "a producer coming back three quarters of the way into a 3 s interval",
            name: "cadence-3s-three-quarters-in",
            interval: 3,
            pause_quarters: 3,
        },
        Row {
            case: "a producer pausing a whole 4 s interval and half of the next",
            name: "cadence-4s-an-interval-and-a-half",
            interval: 4,
            pause_quarters: 6,
        },
    ]
}

/// How much of a full interval's object the object a leg's resumption opens is owed: what was
/// LEFT of the interval the producer came back into, as a fraction in quarters.
fn quarters_left(row: &Row) -> usize {
    4 - row.pause_quarters % 4
}

/// Where a leg's producer is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Producer {
    /// Publishing its first burst, until [`OBJECTS_BEFORE_THE_PAUSE`] objects have been read.
    FirstBurst,
    /// Stopped, waiting for the flush that writes what its first burst left buffered — the
    /// one turn of the cadence this leg can see while nothing is arriving.
    Draining {
        /// The last record it put, which that flush has to carry.
        last: usize,
    },
    /// Paused until this turn of the loop, counted from the turn that flush was read on.
    Paused { until: usize },
    /// Publishing again, until that many objects in all have been read.
    SecondBurst { objects_wanted: usize },
    /// Done publishing; what it put is still being read.
    Finished,
}

/// One leg while the loop runs.
struct Leg {
    case: &'static str,
    name: &'static str,
    /// [`quarters_left`] for this leg's row.
    quarters_left: usize,
    pause_quarters: usize,
    /// The `source` this leg's rule matches on, which no other leg publishes.
    source: String,
    producer: Producer,
    /// How many records this leg has published.
    published: usize,
    /// The publication index its producer resumed at, once it has.
    resumed_at: Option<usize>,
    /// Which records each delivered object holds, by key: the run of publication indices its
    /// body carries, read once — an object is written by one flush and never rewritten.
    runs: BTreeMap<String, Vec<usize>>,
    /// The turn each of those objects was read on, by key, so a pause can be counted from the
    /// flush that drained the first burst.
    read_on: BTreeMap<String, usize>,
    /// How many turns one of this leg's intervals takes, as its first burst measured it.
    turns_per_interval: Option<usize>,
}

impl Leg {
    /// This leg's destination prefix.
    fn prefix(&self) -> String {
        format!("{}/", self.name)
    }

    /// The marker the `index`th record of this leg carries, delimited at both ends so one
    /// marker is never a substring of another.
    fn marker(&self, index: usize) -> String {
        format!("<{}-{index}>", self.name)
    }

    /// How many of this leg's records have been read out of its destination.
    fn delivered(&self) -> usize {
        self.runs.values().map(Vec::len).sum()
    }

    /// The runs of this leg's delivered objects, in key order — which is the order their
    /// flushes wrote them.
    fn ordered_runs(&self) -> Vec<&Vec<usize>> {
        self.runs.values().collect()
    }
}

#[tokio::test]
async fn a_resumed_producer_gets_what_is_left_of_the_running_interval() {
    let router = emulator();
    let rows = rows();
    given_bucket(&router).await;
    let delivery_role = given_role(
        &router,
        "setup",
        DELIVERY_ROLE,
        "firehose.amazonaws.com",
        Some("s3:PutObject"),
    )
    .await;
    let target_role = given_role(
        &router,
        "setup",
        TARGET_ROLE,
        "events.amazonaws.com",
        Some(PUT_RECORD_ACTION),
    )
    .await;

    // Every stream is created before any of them is waited for, so the suite spends ONE
    // clock-owed CREATING -> ACTIVE span rather than one per leg.
    for row in &rows {
        given_stream(&router, row, &delivery_role).await;
    }
    let mut legs: Vec<Leg> = rows
        .iter()
        .map(|row| Leg {
            case: row.case,
            name: row.name,
            quarters_left: quarters_left(row),
            pause_quarters: row.pause_quarters,
            source: format!("com.demo.{}", row.name),
            producer: Producer::FirstBurst,
            published: 0,
            resumed_at: None,
            runs: BTreeMap::new(),
            read_on: BTreeMap::new(),
            turns_per_interval: None,
        })
        .collect();
    for leg in &legs {
        await_active(&router, leg).await;
        given_rule(&router, leg, &target_role).await;
    }

    // The loop. Each turn publishes one event for every leg whose producer is publishing and
    // then reads every leg's destination, so what a leg asserts is read while its publications
    // are still coming. A leg publishes until it has been read the objects of its first burst,
    // waits for the flush that drains what is left of it, pauses for the part-interval its row
    // asks for, publishes again until the cadence has written two whole objects, and is done
    // once everything it put has been delivered.
    let deadline = Instant::now() + DEADLINE;
    let mut turn: usize = 0;
    loop {
        for leg in &mut legs {
            if matches!(
                leg.producer,
                Producer::FirstBurst | Producer::SecondBurst { .. }
            ) {
                publish(&router, leg).await;
            }
        }
        for leg in &mut legs {
            read_destination(&router, leg, turn).await;
            step(leg, turn);
        }
        let pending: Vec<&str> = legs
            .iter()
            .filter(|leg| leg.producer != Producer::Finished || leg.delivered() < leg.published)
            .map(|leg| leg.case)
            .collect();
        if pending.is_empty() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "expected every leg to publish a burst, pause, publish again and have every record \
             it put delivered; still pending: {pending:?}"
        );
        tokio::time::sleep(TICK).await;
        turn += 1;
    }

    for leg in &legs {
        // Every record delivered exactly once, in objects whose runs cover the publications
        // from the start.
        let covered = covered(leg);
        assert_eq!(
            covered.len(),
            leg.published,
            "case {:?}: every published record is delivered exactly once, got {} of {}",
            leg.case,
            covered.len(),
            leg.published
        );

        let resumed_at = leg.resumed_at.unwrap_or_else(|| {
            panic!(
                "case {:?}: the producer must have paused and come back, leaving {:?}",
                leg.case, leg.producer
            )
        });
        let runs = leg.ordered_runs();

        // What a WHOLE interval of this leg holds: the objects of its first burst other than
        // the first (which its own first record opened, inside an interval already running)
        // and the last (which the drain flushed early), as those are the ones a whole interval
        // of its producer filled.
        let first_burst: Vec<usize> = runs
            .iter()
            .filter(|run| run.last().is_some_and(|last| *last < resumed_at))
            .map(|run| run.len())
            .collect();
        assert!(
            first_burst.len() >= 3,
            "case {:?}: expected the first burst to be read a whole interval's object between \
             the one its first record opened and the one its drain flushed, got the record \
             counts {first_burst:?}",
            leg.case
        );
        let whole = median(&first_burst[1..first_burst.len() - 1]);
        assert!(
            whole > 0,
            "case {:?}: a whole interval's object holds records, got the counts {first_burst:?}",
            leg.case
        );

        // The rule itself: the object the resumption opened holds what was LEFT of the
        // interval the producer came back into, and not a whole interval's worth.
        let reopened = runs
            .iter()
            .find(|run| run.first() == Some(&resumed_at))
            .map(|run| run.len())
            .unwrap_or_else(|| {
                panic!(
                    "case {:?}: expected an object opened by the record the producer came back \
                     with, got the runs {runs:?}",
                    leg.case
                )
            });
        // A fifth of a whole interval's records: room for the turn the drain flush was read on
        // being a turn later than the flush itself, and for a host whose turns lengthen or
        // shorten while the leg runs — and still inside the quarter-interval steps the rows
        // are spaced by.
        let tolerance = (whole / 5).max(1);
        let owed = whole * leg.quarters_left / 4;
        assert!(
            reopened.abs_diff(owed) <= tolerance,
            "case {:?}: a producer that comes back {} quarter-interval(s) after its drain finds \
             the interval already running, so the flush ending it writes the {} quarter(s) of a \
             whole interval that were left — about {owed} of this leg's {whole} records, give \
             or take {tolerance} — got {reopened}, the runs read being {runs:?}",
            leg.case,
            leg.pause_quarters,
            leg.quarters_left
        );

        // And the cadence carries on at its own period: every object after that one, bar the
        // last (which the producer's stop drained early), holds a whole interval again.
        let after: Vec<usize> = runs
            .iter()
            .filter(|run| run.first().is_some_and(|first| *first > resumed_at))
            .map(|run| run.len())
            .collect();
        assert!(
            after.len() >= 2,
            "case {:?}: expected objects written by the cadence after the one the resumption \
             opened, got the record counts {after:?}",
            leg.case
        );
        for count in &after[..after.len() - 1] {
            assert!(
                count.abs_diff(whole) <= tolerance,
                "case {:?}: the cadence carries on at its own period, so an object the second \
                 burst's whole intervals wrote holds about {whole} records, give or take \
                 {tolerance}; got {count} in the counts {after:?}",
                leg.case
            );
        }
    }
}

/// The middle value of `counts`, which is non-empty.
fn median(counts: &[usize]) -> usize {
    let mut sorted = counts.to_vec();
    sorted.sort_unstable();
    sorted.get(sorted.len() / 2).copied().unwrap_or_default()
}

/// Move `leg`'s producer on if what it was waiting for has happened.
fn step(leg: &mut Leg, turn: usize) {
    match leg.producer {
        Producer::FirstBurst if leg.runs.len() >= OBJECTS_BEFORE_THE_PAUSE => {
            // How many turns one of this leg's intervals takes, measured as the SHORTEST run
            // of records its first burst's objects hold: the burst puts one record per turn,
            // so an object a whole interval filled holds one record per turn of that interval,
            // and the shorter runs of the first object and of a drain can only make the pause
            // below land EARLIER in an interval, never into another one.
            leg.turns_per_interval = leg
                .runs
                .values()
                .skip(1)
                .map(Vec::len)
                .min()
                .filter(|turns| *turns > 0);
            if leg.turns_per_interval.is_some() {
                leg.producer = Producer::Draining {
                    last: leg.published.saturating_sub(1),
                };
            }
        }
        Producer::Draining { last } => {
            let drained = leg
                .runs
                .iter()
                .find(|(_, run)| run.contains(&last))
                .map(|(key, _)| leg.read_on.get(key).copied().unwrap_or(turn));
            if let (Some(read_on), Some(turns)) = (drained, leg.turns_per_interval) {
                leg.producer = Producer::Paused {
                    until: read_on + (turns * leg.pause_quarters).div_ceil(4),
                };
            }
        }
        Producer::Paused { until } if turn >= until => {
            leg.resumed_at = Some(leg.published);
            leg.producer = Producer::SecondBurst {
                objects_wanted: leg.runs.len() + OBJECTS_AFTER_THE_PAUSE,
            };
        }
        Producer::SecondBurst { objects_wanted } if leg.runs.len() >= objects_wanted => {
            leg.producer = Producer::Finished;
        }
        _ => {}
    }
}

/// Which of `leg`'s records its delivered objects hold, asserting the rule's own shape as it
/// reads them: no record in two objects, and together a PREFIX of what the leg published. So a
/// record that waited out an interval of its own while a later one was delivered, and a record
/// delivered twice, fail here; [`read_destination`] has already required each object's own run
/// to be consecutive.
fn covered(leg: &Leg) -> Vec<usize> {
    let runs: Vec<Vec<usize>> = leg.runs.values().cloned().collect();
    let mut covered: Vec<usize> = runs.iter().flatten().copied().collect();
    covered.sort_unstable();
    let expected: Vec<usize> = (0..covered.len()).collect();
    assert_eq!(
        covered, expected,
        "case {:?}: the delivered objects cover the publication sequence from its start, each \
         record once; got the runs {runs:?} of {} published",
        leg.case, leg.published
    );
    covered
}

/// Publish one event for `leg`.
async fn publish(router: &MultiServiceRouter, leg: &mut Leg) {
    let marker = leg.marker(leg.published);
    let answered = json_call(
        router,
        leg.case,
        "events",
        "AWSEvents.PutEvents",
        json!({
            "Entries": [{
                "Source": &leg.source,
                "DetailType": DETAIL_TYPE,
                "Detail": json!({ "marker": marker }).to_string(),
            }],
        }),
    )
    .await;
    assert_eq!(
        answered["FailedEntryCount"],
        json!(0),
        "case {:?}: the publication must be accepted whole, got {answered}",
        leg.case
    );
    leg.published += 1;
}

/// Read `leg`'s destination: the records of every object it has not read yet.
///
/// An object is written by ONE flush and never rewritten, so its run is read once — and that
/// run has to be the records that arrived one after another with nothing in between, which is
/// what one flush writes.
async fn read_destination(router: &MultiServiceRouter, leg: &mut Leg, turn: usize) {
    let markers: Vec<String> = (0..leg.published).map(|index| leg.marker(index)).collect();
    for key in keys_under(router, leg.case, BUCKET, &leg.prefix()).await {
        if leg.runs.contains_key(&key) {
            continue;
        }
        let body = body_of(router, leg.case, BUCKET, &key).await;
        let held = held(&body, &markers);
        assert!(
            !held.is_empty(),
            "case {:?}: a delivered object holds the records of the flush that wrote it, got \
             none in {key:?}",
            leg.case
        );
        for pair in held.windows(2) {
            assert_eq!(
                pair[1],
                pair[0] + 1,
                "case {:?}: one flush writes the records accepted since the previous one, in \
                 arrival order and with nothing in between; {key:?} holds {held:?}",
                leg.case
            );
        }
        leg.read_on.insert(key.clone(), turn);
        leg.runs.insert(key, held);
    }
}

/// The bucket every leg delivers into.
async fn given_bucket(router: &MultiServiceRouter) {
    let (status, body) = send(
        router,
        "s3",
        "PUT",
        &format!("/{BUCKET}"),
        &[],
        format!(
            "<CreateBucketConfiguration><LocationConstraint>{REGION}\
             </LocationConstraint></CreateBucketConfiguration>"
        )
        .into_bytes(),
    )
    .await;
    assert_eq!(
        status,
        200,
        "setup: the destination bucket must be created, got {status} {}",
        String::from_utf8_lossy(&body)
    );
}

/// Create `row`'s delivery stream, buffering as the row asks, without waiting for it.
async fn given_stream(router: &MultiServiceRouter, row: &Row, delivery_role: &str) {
    json_call(
        router,
        row.case,
        "firehose",
        "Firehose_20150804.CreateDeliveryStream",
        json!({
            "DeliveryStreamName": row.name,
            "DeliveryStreamType": "DirectPut",
            "ExtendedS3DestinationConfiguration": {
                "RoleARN": delivery_role,
                "BucketARN": format!("arn:aws:s3:::{BUCKET}"),
                "Prefix": format!("{}/", row.name),
                "CompressionFormat": "UNCOMPRESSED",
                // A size threshold far above anything a leg puts, so the INTERVAL is what
                // decides every flush below.
                "BufferingHints": { "SizeInMBs": 64, "IntervalInSeconds": row.interval },
            },
        }),
    )
    .await;
}

/// Wait until Firehose reports `leg`'s stream `ACTIVE`, which is when a put to it is accepted.
async fn await_active(router: &MultiServiceRouter, leg: &Leg) {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let described = json_call(
            router,
            leg.case,
            "firehose",
            "Firehose_20150804.DescribeDeliveryStream",
            json!({ "DeliveryStreamName": leg.name }),
        )
        .await;
        let status = described["DeliveryStreamDescription"]["DeliveryStreamStatus"].clone();
        if status == json!("ACTIVE") {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {:?}: expected the stream to reach ACTIVE, last saw {status:?}",
            leg.case
        );
        tokio::time::sleep(POLL).await;
    }
}

/// The rule that matches `leg`'s publications, with that leg's stream as its only target.
async fn given_rule(router: &MultiServiceRouter, leg: &Leg, target_role: &str) {
    let pattern = json!({ "source": [&leg.source] }).to_string();
    json_call(
        router,
        leg.case,
        "events",
        "AWSEvents.PutRule",
        json!({ "Name": leg.name, "EventPattern": pattern, "State": "ENABLED" }),
    )
    .await;
    let answered = json_call(
        router,
        leg.case,
        "events",
        "AWSEvents.PutTargets",
        json!({
            "Rule": leg.name,
            "Targets": [{
                "Id": "firehose-target",
                "Arn": format!(
                    "arn:aws:firehose:{REGION}:{}:deliverystream/{}",
                    engine::emulator_account_id(),
                    leg.name
                ),
                "RoleArn": target_role,
            }],
        }),
    )
    .await;
    assert_eq!(
        answered["FailedEntryCount"],
        json!(0),
        "case {:?}: PutTargets reported a failed entry: {answered}",
        leg.case
    );
}
