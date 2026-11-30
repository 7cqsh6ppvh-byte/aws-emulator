// SPDX-License-Identifier: CC0-1.0

//! What a client that WATCHES a pipe it stopped through `UpdatePipe(DesiredState=STOPPED)` is
//! told, read after read, while it rests there.
//!
//! RULE: **a pipe's run state is a property of its stored record, and EventBridge Pipes' two
//! reporting operations report that record without moving it — `DescribePipe` and `ListPipes` are
//! both `@readonly` — so a client that reads a pipe resting `STOPPED` is told `STOPPED` on every
//! read, however many it takes and whichever operation it reads through; the records sent to the
//! source meanwhile stay available and counted on it with none in flight and none delivered; and
//! the one thing that moves the pipe is another `UpdatePipe`, which then delivers the whole
//! backlog the stop withheld.** Reading a pipe is not an instruction to it: no read resumes it, no
//! read consumes a record, and no number of reads wears the stop out.
//!
//! Three crates have to agree for that to hold — EventBridge Pipes holds the record and runs the
//! pipe, Amazon SQS holds both queues and counts what is waiting on them, IAM holds the role whose
//! policies admit every stage's call — so the suite lives here rather than in any one of them, and
//! what it needs to speak their three wires is imported rather than copied: the harness from
//! `core/router/tests/all/pipes_desired_state_toggle_under_long_polling_consumers.rs` and the
//! reading of what has arrived at a target queue from
//! `core/router/tests/all/pipes_withheld_call_is_never_made.rs`.
//!
//! What is new here is the WATCHING. The suites that already span this toggle (that one, for a
//! client whose every queue read is a long poll,
//! `core/router/tests/all/pipes_desired_state_toggle_on_a_started_emulator.rs` against the started
//! binary, and `services/service-com-amazonaws-pipes-pipes/tests/all/pipe_desired_state.rs` in
//! process) each read the pipe's own record ONCE after the stop had settled, so none of them says
//! what a client polling that record over the whole withholding span is told — and polling it is
//! what a client of a paused eventing path does, because the pause is what it is waiting to
//! confirm. A single reading cannot tell a pipe that rests `STOPPED` from one that reports it once
//! and drifts back, nor a record a read left alone from one a read consumed.
//!
//! The rows differ along what the rule generalises over: which reporting operation the client
//! polls the record through, how many reads it takes, the `BatchSize` the pipe polls under, and
//! how many records — in which spellings — the stop withholds. Every wait below is on a CONDITION
//! with a generous deadline, and nothing asserts on elapsed time.

use std::collections::BTreeSet;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::pipes_desired_state_toggle_under_long_polling_consumers::{
    counts, describe, emulator, given_queue, given_role, pipes, pipes_at, send, update,
    wait_for_held, wait_for_state, AVAILABLE, BODY_TEMPLATE, DELETE, GET_ATTRIBUTES, IN_FLIGHT,
    RECEIVE, RUNNING, SEND, STOPPED,
};
use crate::pipes_withheld_call_is_never_made::{collect_at_least, drain};

/// Which reporting operation the client of a row polls the stopped record through. Both report the
/// same two members of the same record — `DescribePipe` one pipe, `ListPipes` the summary of each
/// pipe it lists — so the rule holds through either, and a row reads through one or the other to
/// say so.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReadThrough {
    /// `GET /v1/pipes/{Name}`.
    Describe,
    /// `GET /v1/pipes?NamePrefix=…`.
    List,
    /// Both, alternating, so one client's two ways of reading one record cannot disagree.
    Both,
}

impl ReadThrough {
    /// The operations this reading takes on the read numbered `read`.
    fn operations(self, read: usize) -> &'static [&'static str] {
        match self {
            Self::Describe => &[DESCRIBE_PIPE],
            Self::List => &[LIST_PIPES],
            Self::Both if read.is_multiple_of(2) => &[DESCRIBE_PIPE, LIST_PIPES],
            Self::Both => &[LIST_PIPES, DESCRIBE_PIPE],
        }
    }
}

/// The two reporting operations of this service, named as a row reads through them.
const DESCRIBE_PIPE: &str = "DescribePipe";
const LIST_PIPES: &str = "ListPipes";

/// One row of the withholding table.
struct Row {
    case: &'static str,
    /// `BatchSize` for the pipe's `SqsQueueParameters`, or `None` for a pipe whose source
    /// parameters name none and that polls with the value its source type supplies.
    batch_size: Option<i64>,
    /// Which reporting operation this row's client polls the record through.
    read_through: ReadThrough,
    /// How many times it reads the record while the pipe rests `STOPPED`. Every one of them has to
    /// be answered `STOPPED`, and every one of them is a chance for a read to move the record.
    reads: usize,
    /// The payloads this row's stop withholds, as the producer's own text.
    withheld: &'static [&'static str],
}

/// RULE: see the module docs — a pipe resting `STOPPED` reads `STOPPED` through every reporting
/// operation and on every read, withholds every record sent while it rests there (available and
/// counted on the source, none in flight, none delivered), and delivers the whole backlog once
/// `UpdatePipe` puts its record back to `RUNNING`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stopped_pipe_holds_its_state_and_its_withheld_backlog_under_repeated_reads() {
    let rows = [
        Row {
            // One record per batch, read through the operation that reports one pipe, polled the
            // way a client waiting on a pause polls: over and over.
            case: "describe-polled-twelve-times-one-withheld-document",
            batch_size: Some(1),
            read_through: ReadThrough::Describe,
            reads: 12,
            withheld: &[r#"{"marker": "withheld-1", "amount": 1.50}"#],
        },
        Row {
            // The same record read through the LISTING instead, with a backlog larger than one
            // batch so the resume has to move more than one pass' worth.
            case: "list-polled-eight-times-three-withheld-texts",
            batch_size: Some(2),
            read_through: ReadThrough::List,
            reads: 8,
            withheld: &["plain text, not a document", "second  held  body", "third"],
        },
        Row {
            // Both readings, alternating, under the parameters' own default batch size, and
            // payloads whose text a round trip would re-spell — so a delivery carrying the
            // producer's bytes is told from one carrying a re-serialisation.
            case: "both-readings-interleaved-two-withheld-spellings",
            batch_size: None,
            read_through: ReadThrough::Both,
            reads: 10,
            withheld: &["{\n  \"marker\": \"withheld-2\",\n  \"amount\": 2.00\n}", "  "],
        },
    ];

    for row in &rows {
        run_row(row).await;
    }
}

/// Keep the table honest: every row is driven by this one body.
async fn run_row(row: &Row) {
    let case = row.case;
    let router = emulator();
    let (source_url, source_arn) = given_queue(&router, case, &format!("{case}-src")).await;
    let (target_url, target_arn) = given_queue(&router, case, &format!("{case}-tgt")).await;
    let role_arn = given_role(
        &router,
        case,
        &format!("{case}-role"),
        json!([
            {
                "Effect": "Allow",
                "Action": [RECEIVE, DELETE, GET_ATTRIBUTES],
                "Resource": source_arn,
            },
            { "Effect": "Allow", "Action": SEND, "Resource": target_arn },
        ]),
    )
    .await;
    given_pipe(&router, row, &source_arn, &target_arn, &role_arn).await;
    let state = wait_for_state(&router, case, RUNNING).await;
    assert_eq!(
        state, RUNNING,
        "case {case:?}: expected the pipe to come to rest in {RUNNING}, it reports {state:?}"
    );

    // The control: while its record rests RUNNING the pipe does move a record — so a row that
    // sees nothing delivered later sees it because the pipe was stopped and not because this
    // pipe could never deliver anything at all.
    let control = r#"{"marker": "control"}"#;
    send(&router, case, &source_url, control).await;
    let delivered = collect_at_least(&router, case, &target_url, 1).await;
    assert_eq!(
        delivered,
        BTreeSet::from([control.to_string()]),
        "case {case:?}: expected the running pipe to deliver {control:?} to its target, it \
         delivered {delivered:?}"
    );
    // The pipe is finished with that record once it has deleted it from the source, which is what
    // leaves the source holding nothing at all before the backlog below is sent to it.
    let before = wait_for_held(&router, case, &source_url, 0).await;
    assert_eq!(
        before, 0,
        "case {case:?}: expected the delivered control record to be deleted from the source, it \
         still holds {before}"
    );

    // Stopped through UpdatePipe's own DesiredState, which is what a client that declares the
    // state rather than calling StopPipe sends.
    let stopped = update(&router, case, &role_arn, STOPPED).await;
    assert_eq!(
        stopped["DesiredState"].as_str(),
        Some(STOPPED),
        "case {case:?}: UpdatePipe must echo the DesiredState it was asked for, got {stopped}"
    );
    let state = wait_for_state(&router, case, STOPPED).await;
    assert_eq!(
        state, STOPPED,
        "case {case:?}: expected the pipe to come to rest in {STOPPED}, it reports {state:?}"
    );

    // The records sent while it rests there.
    for body in row.withheld {
        send(&router, case, &source_url, body).await;
    }
    let held = i64::try_from(row.withheld.len()).expect("a row's withheld count fits in an i64");

    // The withholding span, as a watching client drives it: read the record, read the queues,
    // again, and again. Every read has to say the same thing, and none of them may move anything.
    for read in 0..row.reads {
        for operation in row.read_through.operations(read) {
            let reported = reported_states(&router, case, operation).await;
            assert_eq!(
                reported,
                (STOPPED.to_string(), STOPPED.to_string()),
                "case {case:?}: read {read} through {operation} must report the pipe's stored run \
                 state (DesiredState {STOPPED}, CurrentState {STOPPED}), it reported {reported:?}"
            );
        }
        let arrived = drain(&router, case, &target_url).await;
        assert!(
            arrived.is_empty(),
            "case {case:?}: read {read}: a pipe resting {STOPPED} must deliver nothing to its \
             target, it delivered {arrived:?}"
        );
        let (available, in_flight) = counts(&router, case, &source_url).await;
        assert_eq!(
            (available, in_flight),
            (held, 0),
            "case {case:?}: read {read}: every withheld record must stay available and counted on \
             the source ({AVAILABLE} {held}, {IN_FLIGHT} 0), it reads ({available}, {in_flight})"
        );
    }

    // The LISTING is the same record read another way, so the state it reports is the state it
    // can be found under: the stopped pipe is listed when the listing asks for the states it
    // holds and not when it asks for the ones it left.
    let listed_stopped = listed(&router, case, &[("CurrentState", STOPPED)]).await;
    assert_eq!(
        listed_stopped, 1,
        "case {case:?}: expected ListPipes(CurrentState={STOPPED}) to list the stopped pipe, it \
         listed {listed_stopped}"
    );
    let listed_running = listed(&router, case, &[("CurrentState", RUNNING)]).await;
    assert_eq!(
        listed_running, 0,
        "case {case:?}: expected ListPipes(CurrentState={RUNNING}) not to list a pipe resting \
         {STOPPED}, it listed {listed_running}"
    );
    let listed_desired = listed(&router, case, &[("DesiredState", STOPPED)]).await;
    assert_eq!(
        listed_desired, 1,
        "case {case:?}: expected ListPipes(DesiredState={STOPPED}) to list the pipe the client \
         asked to be stopped, it listed {listed_desired}"
    );

    // And back: the same member resumes the pipe, and the whole backlog those reads left on the
    // source is delivered, each payload as its producer sent it.
    let resumed = update(&router, case, &role_arn, RUNNING).await;
    assert_eq!(
        resumed["DesiredState"].as_str(),
        Some(RUNNING),
        "case {case:?}: UpdatePipe must echo the DesiredState it was asked for, got {resumed}"
    );
    let state = wait_for_state(&router, case, RUNNING).await;
    assert_eq!(
        state, RUNNING,
        "case {case:?}: expected the resumed pipe to come to rest in {RUNNING}, it reports \
         {state:?}"
    );
    let wanted: BTreeSet<String> = row.withheld.iter().map(|body| body.to_string()).collect();
    let drained = collect_at_least(&router, case, &target_url, wanted.len()).await;
    assert_eq!(
        drained, wanted,
        "case {case:?}: expected the resumed pipe to deliver the whole withheld backlog \
         {wanted:?} byte for byte, its target holds {drained:?}"
    );

    // What it delivered it consumed: the source is left holding nothing at all.
    let left = wait_for_held(&router, case, &source_url, 0).await;
    assert_eq!(
        left, 0,
        "case {case:?}: expected the delivered backlog to be deleted from the source, it still \
         holds {left}"
    );
}

/// The pipe of one row: from its source to its target under `role_arn`, polling with the row's own
/// batch size and delivering each record's own payload.
async fn given_pipe(
    router: &MultiServiceRouter,
    row: &Row,
    source_arn: &str,
    target_arn: &str,
    role_arn: &str,
) {
    let mut queue_parameters = serde_json::Map::new();
    if let Some(batch_size) = row.batch_size {
        queue_parameters.insert("BatchSize".to_string(), json!(batch_size));
    }
    let body = json!({
        "Source": source_arn,
        "Target": target_arn,
        "RoleArn": role_arn,
        "DesiredState": RUNNING,
        "SourceParameters": { "SqsQueueParameters": Value::Object(queue_parameters) },
        "TargetParameters": { "InputTemplate": BODY_TEMPLATE },
    });
    let (status, created) = pipes(router, "POST", row.case, Some(body)).await;
    assert_eq!(
        status, 200,
        "case {:?}: CreatePipe answered {status} {created}",
        row.case
    );
}

/// The `ListPipes` summary of the pipe of this case, which is the same record read through the
/// listing. `None` when the listing does not hold it.
async fn summary(router: &MultiServiceRouter, case: &str) -> Option<Value> {
    let (status, answered) =
        pipes_at(router, "GET", &format!("/v1/pipes?NamePrefix={case}"), None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: ListPipes answered {status} {answered}"
    );
    answered["Pipes"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|pipe| pipe["Name"].as_str() == Some(case))
        .cloned()
}

/// How many pipes `ListPipes` lists for this case under `filters` — the `@httpQuery` members that
/// select by the states a pipe holds.
async fn listed(router: &MultiServiceRouter, case: &str, filters: &[(&str, &str)]) -> usize {
    let mut uri = format!("/v1/pipes?NamePrefix={case}");
    for (member, value) in filters {
        uri.push('&');
        uri.push_str(member);
        uri.push('=');
        uri.push_str(value);
    }
    let (status, answered) = pipes_at(router, "GET", &uri, None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: ListPipes({filters:?}) answered {status} {answered}"
    );
    answered["Pipes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|pipe| pipe["Name"].as_str() == Some(case))
        .count()
}

/// The pipe's two state members as `operation` reports them NOW: what the client asked for and
/// what the pipe is in.
async fn reported_states(
    router: &MultiServiceRouter,
    case: &str,
    operation: &str,
) -> (String, String) {
    let reported = if operation == DESCRIBE_PIPE {
        describe(router, case).await
    } else {
        summary(router, case)
            .await
            .unwrap_or_else(|| panic!("case {case:?}: ListPipes lists no pipe named {case:?}"))
    };
    (
        reported["DesiredState"]
            .as_str()
            .unwrap_or_default()
            .to_string(),
        reported["CurrentState"]
            .as_str()
            .unwrap_or_default()
            .to_string(),
    )
}
