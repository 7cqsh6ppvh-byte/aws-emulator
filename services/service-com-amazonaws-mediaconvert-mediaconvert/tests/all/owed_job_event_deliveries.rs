// SPDX-License-Identifier: CC0-1.0

//! What a job's due move owes the queue a consumer watches is handed over by the service
//! that serves that consumer — so the event arrives with no MediaConvert call and no pump of
//! this store's own.
//!
//! The RULE under test: a job's move falls due on the CLOCK, whether or not anybody asks,
//! and so does the `MediaConvert Job State Change` event that reports it; the client those
//! events are for calls Amazon SQS and nothing else, so what the move owes cannot be left to
//! a later call to this service. Every call that can leave this store owing a job transition
//! records this store's hand-over in the engine's register of the deliveries one service owes
//! another service's queue ([`service_common::due_queue_deliveries`]), under the one owner
//! this service is known by across a hand-off, and the request that READS the queue asks the
//! register for it — so every event the clock had already made due at the instant of that
//! read is on the queue the read answers from. Its negative half is the same as the clock's:
//! a hand-over materialises what was DUE and nothing else, so a job its `PAUSED` queue is
//! holding ("if you pause a queue, jobs in that queue won't begin", `QueueStatus`) is
//! announced nowhere however often the consumer reads.
//!
//! The first case spans the calls that leave the record (a submit, a job read, a queue
//! listing) and that a second call leaves ONE record rather than a copy per call. The second
//! case is the delivery itself, with the pump that would otherwise have made it taken away:
//! the submit is driven on a runtime that is then DROPPED, so the pump it started is gone
//! before anything of either job is due, and from then on the only requests made are SQS
//! receives. An event that still arrives can only have been handed over by the read that
//! answered it.
//!
//! What the envelope then carries is `job_state_change_events`' own suite; this one is about
//! the hand-over the consumer's own read performs.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_common::due_queue_deliveries::DueQueueDeliveries;

use super::job_lifecycle::{arn, settings as job_settings, Emulator, ROLE};
use super::job_state_change_events::{
    drain, events_for, given_queue, given_rule, grant_delivery, statuses_of, EVENT_SOURCE,
    JOB_STATE_CHANGE, MATCHING_RULE,
};

/// The owner this service's hand-over is recorded under: the service principal it acts as,
/// spelled out here rather than imported from the implementation, so a wrong constant in the
/// service cannot make this suite pass.
const OWNER: &str = "mediaconvert.amazonaws.com";

/// The span the delivery case pins for a job's whole run.
///
/// Wide enough that NOTHING of either job is due while the runtime the submit is driven on is
/// still alive — the pump it started must have no transition to publish before it is taken
/// away — and short enough that the case is over in a couple of seconds.
const PUMPLESS_SPAN: Duration = Duration::from_secs(2);

/// How long a case waits for a CONDITION — the events delivered — before it gives up.
/// Generous: a deadline for a machine under load, not a span anything is expected to take.
const DEADLINE: Duration = Duration::from_secs(60);

/// How long one poll pauses before it looks again. Only how often the condition is checked,
/// never what a case asserts.
const POLL_PAUSE: Duration = Duration::from_millis(20);

/// The statuses a job that RUNS moves into, and so the events it publishes: it begins
/// processing and then its run ends — in this emulator in `ERROR`, because nothing transcoded.
const RUN: [&str; 2] = ["PROGRESSING", "ERROR"];

/// The MediaConvert queues of the delivery case: the one that lets its job begin, and the one
/// that holds its job for the whole case.
const ACTIVE_QUEUE: &str = "owed-deliveries-active";
const HELD_QUEUE: &str = "owed-deliveries-held";

/// The SQS queue the rule delivers to.
const TARGET_QUEUE: &str = "owed-deliveries-events";

/// Submit one job to `queue` and answer the id this service minted for it.
async fn submit(emulator: &Emulator, case: &str, queue: &str, index: usize) -> String {
    let created = emulator
        .create_job(json!({
            "role": ROLE,
            "queue": queue,
            "settings": job_settings(
                &format!("s3://example-bucket/in/owed-{index}.mp4"),
                "_a",
            ),
        }))
        .await;
    assert_eq!(
        created.status, 201,
        "case {case:?}: CreateJob answered {} with body {}",
        created.status, created.body
    );
    let id = created.string("/job/id");
    assert!(
        !id.is_empty(),
        "case {case:?}: expected a minted job id, got {}",
        created.body
    );
    id
}

/// Create the MediaConvert queue `name` with `status`.
async fn given_job_queue(emulator: &Emulator, case: &str, name: &str, status: &str) {
    let created = emulator
        .create_queue(json!({ "name": name, "status": status }))
        .await;
    assert_eq!(
        created.status, 201,
        "case {case:?}: CreateQueue answered {} with body {}",
        created.status, created.body
    );
}

/// RULE: a call that can leave this store owing a job transition records exactly one
/// hand-over, under the owner this service is known by — whichever call it is, and however
/// many are served.
#[tokio::test]
async fn a_call_that_can_move_a_job_records_one_hand_over() {
    // Jobs stay `SUBMITTED` for this whole case: the record is what is under test, not what a
    // hand-over then publishes.
    let emulator = Emulator::new();
    let register =
        DueQueueDeliveries::of(&*emulator.engine).expect("the shared engine vends the register");
    assert!(
        register.owners().is_empty(),
        "case \"a fresh store\": expected no record before any call, got {:?}",
        register.owners()
    );

    given_job_queue(&emulator, "the record's queue", ACTIVE_QUEUE, "ACTIVE").await;
    let id = submit(&emulator, "a call that submits a job", ACTIVE_QUEUE, 0).await;
    assert_eq!(
        register.owners(),
        vec![OWNER],
        "case \"a call that submits a job\": expected exactly one hand-over recorded, under \
         {OWNER}, got {:?}",
        register.owners()
    );

    // Each row is another call the client may make that leaves the store owing a transition:
    // each records the hand-over, and the register still holds ONE record for this service.
    let rows: [(&str, &str); 3] = [
        ("a call that reports the job", "/2017-08-29/jobs/{id}"),
        ("a call that reports the queues", "/2017-08-29/queues"),
        ("the same job read a second time", "/2017-08-29/jobs/{id}"),
    ];
    for (case, door) in rows {
        let reply = emulator
            .send("GET", &door.replace("{id}", &id), None)
            .await;
        assert_eq!(
            reply.status, 200,
            "case {case:?}: the door {door} answered {} with body {}",
            reply.status, reply.body
        );
        assert_eq!(
            register.owners(),
            vec![OWNER],
            "case {case:?}: expected exactly one hand-over recorded, under {OWNER}, got {:?}",
            register.owners()
        );
    }
}

/// RULE: the request that READS the target queue hands over what this store's clock has
/// already made due, so a job's moves are announced with no MediaConvert call after the
/// submit and no pump of this store's own — and a job its `PAUSED` queue is holding is
/// announced nowhere.
#[test]
fn a_queue_read_hands_over_what_the_clock_made_due_with_no_pump() {
    let case = "an SQS read with the submit's runtime gone";
    let emulator = Emulator::with_settle_span(PUMPLESS_SPAN)
        .mount(service_com_amazonaws_eventbridge_awsevents::EmulatedService::new)
        .mount(service_com_amazonaws_sqs_amazonsqs::EmulatedService::new);

    let submitting = tokio::runtime::Runtime::new().expect("a runtime to drive the submits on");
    let (url, running, held) = submitting.block_on(async {
        let (url, queue_arn) = given_queue(&emulator, case, TARGET_QUEUE).await;
        let rule = given_rule(
            &emulator,
            case,
            MATCHING_RULE,
            json!({ "source": [EVENT_SOURCE], "detail-type": [JOB_STATE_CHANGE] }),
            &queue_arn,
        )
        .await;
        grant_delivery(&emulator, case, &url, &queue_arn, &rule).await;
        given_job_queue(&emulator, case, ACTIVE_QUEUE, "ACTIVE").await;
        given_job_queue(&emulator, case, HELD_QUEUE, "PAUSED").await;
        // The job whose run the clock owes, and the job its own queue holds for the whole
        // case. Both are submitted LAST, so nothing of either is due while this runtime — and
        // the pump the submits started on it — is still alive.
        let running = submit(&emulator, case, ACTIVE_QUEUE, 0).await;
        let held = submit(&emulator, case, HELD_QUEUE, 1).await;
        (url, running, held)
    });
    // And the pump goes with the runtime it was spawned on, before either job is due.
    drop(submitting);

    let reading = tokio::runtime::Runtime::new().expect("a runtime to read the queue on");
    reading.block_on(async {
        let started = Instant::now();
        let mut collected: Vec<Value> = Vec::new();
        loop {
            // SQS only: not one MediaConvert request is made in here, and no pump is running,
            // so a read that answers an event is the call that handed it over.
            collected.extend(drain(&emulator, case, &url).await);
            let own = events_for(&collected, &running);
            if statuses_of(&own) == RUN {
                break;
            }
            assert!(
                started.elapsed() < DEADLINE,
                "case {case:?}: expected the statuses {RUN:?} delivered for the job {running} \
                 by the reads of its rule's target queue alone, got {own:?}"
            );
            tokio::time::sleep(POLL_PAUSE).await;
        }

        let announced = events_for(&collected, &running);
        for event in &announced {
            assert_eq!(
                event["source"],
                json!(EVENT_SOURCE),
                "case {case:?}: expected source {EVENT_SOURCE}, got {event}"
            );
            assert_eq!(
                event["detail-type"],
                json!(JOB_STATE_CHANGE),
                "case {case:?}: expected detail-type {JOB_STATE_CHANGE}, got {event}"
            );
            assert_eq!(
                event["resources"],
                json!([arn(&format!("jobs/{running}"))]),
                "case {case:?}: expected the job's own ARN in resources, got {event}"
            );
        }
        // The negative half, read over the very window that delivered the run above: a job
        // its queue is holding is owed nothing, so the reads that handed the other job's
        // moves over hand none of its own.
        assert!(
            events_for(&collected, &held).is_empty(),
            "case {case:?}: the job {held} never began, so nothing may be announced for it, \
             got {:?}",
            events_for(&collected, &held)
        );
        // ...and that silence is the clock's, not a lost delivery: the store the handlers
        // write to still holds that job where its queue left it.
        assert_eq!(
            emulator.stored_job_status(&held),
            "SUBMITTED",
            "case {case:?}: a job its PAUSED queue is holding must not begin, got {:?}",
            emulator.stored_job_status(&held)
        );
        // The job that ran stands where its own event stream ended, so the hand-over
        // announced the store rather than a second copy of it.
        assert_eq!(
            emulator.stored_job_status(&running),
            RUN[1],
            "case {case:?}: expected the job {running} to stand at {}, got {:?}",
            RUN[1],
            emulator.stored_job_status(&running)
        );
    });
}
