// SPDX-License-Identifier: CC0-1.0

//! What a pipe that RESTS IN RUNNING with no poller running for it does once it is polled
//! again.
//!
//! RULE: **a pipe polls its source because of the STATE IT IS IN — it rests in `RUNNING` — and
//! not because of which call last touched it. So a pipe resting in `RUNNING` that no poller is
//! running for is given one, and it then moves exactly the records its own configuration says
//! it moves: the backlog that accumulated while nothing polled it and everything sent
//! afterwards, admitted by its `SourceParameters.FilterCriteria` and consumed from its
//! source.**
//!
//! A pipe's data plane is a background task, and a task can end while its pipe is still
//! running: a pass that cannot resolve the pipe's configuration ends it, and so does the task
//! being given up on. Nothing a client calls afterwards would start another one, so without
//! this rule a pipe reports healthy and moves nothing for as long as it exists — which is the
//! one failure a consumer cannot tell apart from a filter that dropped its record, and the
//! shape every "a RUNNING pipe delivers nothing" report takes.
//!
//! HOW a row induces that state is the one thing a client cannot do: the poller of a pipe is
//! claimed in the pipes store for exactly as long as that poller runs
//! (`ComAmazonawsPipesPipesState::claim_poller`), so a row TAKES that claim before the pipe is
//! created — the create then starts no poller, exactly as it would not for a pipe whose poller
//! is already running — and gives it up again afterwards, which is the state a poller that has
//! ENDED leaves behind: a pipe resting in `RUNNING` that nothing is polling. Between the two,
//! the row asserts the pipe really is inert, so what it observes afterwards is the recovery
//! and not a poller that was running all along.
//!
//! Every call goes through the ASSEMBLED emulator (`aws_emulator_router::build_router`), with
//! the pipes store read directly only for the claim, because whether a background task is
//! running is reported by no client call. Nothing here delivers anything itself: every message
//! read off a target queue was put there by the pipe.
//!
//! The rows differ along what the rule generalises over: how many records are already waiting
//! when the pipe is polled again and how many arrive afterwards, the `BatchSize` they are
//! moved under, and whether the pipe carries a `FilterCriteria` that admits only some of them.
//!
//! The member names are the model's own
//! (`smithy_query(query="shape", shape="PipeSourceParameters,PipeSourceSqsQueueParameters,FilterCriteria,Filter")`).

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_pipes_pipes::state::ComAmazonawsPipesPipesState;
use smithy_server_runtime::MultiServiceRouter;

/// The Region every call below is signed for.
const REGION: &str = "us-east-1";

/// The `PipeState` a pipe whose `DesiredState` is `RUNNING` comes to rest in.
const RUNNING: &str = "RUNNING";

/// The execution role every pipe below names. Nothing here turns on its policies: no role of
/// that name is created, and a role the IAM store holds none for shows nothing about any call.
const ROLE: &str = "arn:aws:iam::000000000000:role/pipes-poller-recovery";

/// How long a row waits for work nothing asked for — the pipe settling, a batch polled and
/// delivered, the source drained — before it fails. Every step is owed by the CLOCK, so each
/// wait is on the CONDITION, looked for again until it holds; this bound is generous slack
/// whose only job is that the wait TERMINATES. Nothing below asserts on elapsed time.
const BUDGET: Duration = Duration::from_secs(60);

/// How long a row watches a target queue for a delivery that must NOT happen — while the pipe
/// has no poller, and for a record its filter drops. A pipe that was going to deliver would
/// have: it is many times the poller's own interval.
const QUIET: Duration = Duration::from_secs(2);

/// How often a queue, a pipe or the store is looked at again while waiting.
const LOOK_AGAIN: Duration = Duration::from_millis(50);

/// The attributes that together say how many records a queue still HOLDS: the ones waiting on
/// it plus the ones a consumer has taken and not deleted.
const HELD_ATTRIBUTES: [&str; 2] = [
    "ApproximateNumberOfMessages",
    "ApproximateNumberOfMessagesNotVisible",
];

/// The whole emulator as it is ASSEMBLED, on one engine, with that engine handed back: the
/// claim a row takes is in the pipes store of this same engine.
fn build_router() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = aws_emulator_router::build_router(Arc::clone(&engine));
    // The signature is never checked here, as in every other suite of this crate; the
    // credential scope is what routes a request.
    router.set_request_authentication(false);
    (router, engine)
}

/// A SigV4 `Authorization` whose credential scope names `service`, which is what routes the
/// request and what each handler reads its Region from.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{REGION}/{service}/\
         aws4_request, SignedHeaders=host, Signature=0000"
    )
}

/// One Amazon SQS call (`awsJson1_0`), as its status and parsed body.
async fn sqs(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("sqs.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.0")
        .header("x-amz-target", format!("AmazonSQS.{operation}"))
        .header("authorization", authorization("sqs"))
        .body(Bytes::from(body.to_string()))
        .expect("a well-formed request");
    let response = Box::pin(router.dispatch(request)).await;
    let status = response.status().as_u16();
    let parsed: Value = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// One EventBridge Pipes call over its own `restJson1` wire, on the URI that operation's
/// `@http` binding declares (`POST|GET /v1/pipes/{Name}`).
async fn pipes(
    router: &MultiServiceRouter,
    method: &str,
    path: &str,
    body: Option<&Value>,
) -> (u16, Value) {
    let payload = body.map(|body| Bytes::from(body.to_string())).unwrap_or_default();
    let request = http::Request::builder()
        .method(method)
        .uri(path)
        .header("host", format!("pipes.{REGION}.amazonaws.com"))
        .header("content-type", "application/json")
        .header("authorization", authorization("pipes"))
        .body(payload)
        .expect("a well-formed request");
    let response = Box::pin(router.dispatch(request)).await;
    let status = response.status().as_u16();
    let parsed: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, parsed)
}

/// A queue called `name`; answers its url and the ARN a pipe names it by.
async fn given_queue(router: &MultiServiceRouter, case: &str, name: &str) -> (String, String) {
    let (status, created) = sqs(router, "CreateQueue", &json!({ "QueueName": name })).await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateQueue {name:?} answered {status} {created}"
    );
    let url = created["QueueUrl"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no QueueUrl in {created}"))
        .to_string();
    let (status, attributes) = sqs(
        router,
        "GetQueueAttributes",
        &json!({ "QueueUrl": url, "AttributeNames": ["QueueArn"] }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetQueueAttributes answered {status} {attributes}"
    );
    let arn = attributes["Attributes"]["QueueArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no QueueArn in {attributes}"))
        .to_string();
    (url, arn)
}

/// Send each of `bodies` to the queue at `url`, one message each.
async fn send(router: &MultiServiceRouter, case: &str, url: &str, bodies: &[String]) {
    for body in bodies {
        let (status, answered) = sqs(
            router,
            "SendMessage",
            &json!({ "QueueUrl": url, "MessageBody": body }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: SendMessage {body:?} answered {status} {answered}"
        );
    }
}

/// One `ReceiveMessage` of up to ten messages at `url`, as bodies, left on the queue:
/// `VisibilityTimeout: 0` takes no checkout, so a later look sees them again.
async fn receive_now(router: &MultiServiceRouter, case: &str, url: &str) -> Vec<String> {
    let (status, answered) = sqs(
        router,
        "ReceiveMessage",
        &json!({ "QueueUrl": url, "MaxNumberOfMessages": 10, "VisibilityTimeout": 0 }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: ReceiveMessage answered {status} {answered}"
    );
    answered["Messages"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|message| message["Body"].as_str().unwrap_or_default().to_string())
        .collect()
}

/// The SOURCE bodies the deliveries at `url` were derived from: an Amazon SQS target receives
/// one record envelope per event, whose `body` is the text its producer sent.
fn source_bodies(case: &str, delivered: &[String]) -> BTreeSet<String> {
    delivered
        .iter()
        .map(|body| {
            let parsed: Value = serde_json::from_str(body).unwrap_or_else(|error| {
                panic!("case {case:?}: a delivered body is not JSON ({error}): {body:?}")
            });
            parsed["body"].as_str().unwrap_or_default().to_string()
        })
        .collect()
}

/// Every source body seen at `url` until each of `wanted` has been seen, or the budget lapses.
async fn collected_until(
    router: &MultiServiceRouter,
    case: &str,
    url: &str,
    wanted: &[String],
) -> BTreeSet<String> {
    let deadline = Instant::now() + BUDGET;
    let mut seen: BTreeSet<String> = BTreeSet::new();
    loop {
        seen.extend(source_bodies(
            case,
            &receive_now(router, case, url).await,
        ));
        if wanted.iter().all(|body| seen.contains(body)) || Instant::now() >= deadline {
            return seen;
        }
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// Every source body seen at `url` over the whole of [`QUIET`], for an assertion that nothing
/// arrives.
async fn collected_while_quiet(
    router: &MultiServiceRouter,
    case: &str,
    url: &str,
) -> BTreeSet<String> {
    let until = Instant::now() + QUIET;
    let mut seen: BTreeSet<String> = BTreeSet::new();
    while Instant::now() < until {
        seen.extend(source_bodies(
            case,
            &receive_now(router, case, url).await,
        ));
        tokio::time::sleep(LOOK_AGAIN).await;
    }
    seen
}

/// How many records the queue at `url` still HOLDS ([`HELD_ATTRIBUTES`]).
async fn held(router: &MultiServiceRouter, case: &str, url: &str) -> i64 {
    let (status, answered) = sqs(
        router,
        "GetQueueAttributes",
        &json!({ "QueueUrl": url, "AttributeNames": HELD_ATTRIBUTES }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetQueueAttributes answered {status} {answered}"
    );
    HELD_ATTRIBUTES
        .iter()
        .map(|attribute| {
            answered["Attributes"][attribute]
                .as_str()
                .unwrap_or_default()
                .parse()
                .unwrap_or(-1)
        })
        .sum()
}

/// Wait until the queue at `url` holds `want` records, answering what it held last.
async fn wait_for_held(router: &MultiServiceRouter, case: &str, url: &str, want: i64) -> i64 {
    let deadline = Instant::now() + BUDGET;
    loop {
        let counted = held(router, case, url).await;
        if counted == want || Instant::now() >= deadline {
            return counted;
        }
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// The pipe's `CurrentState` once it has come to rest in `RUNNING`, or whatever it reported
/// last.
async fn resting_pipe(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let deadline = Instant::now() + BUDGET;
    loop {
        let (status, described) = pipes(router, "GET", &format!("/v1/pipes/{name}"), None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: DescribePipe {name:?} answered {status} {described}"
        );
        let state = described["CurrentState"].as_str().unwrap_or_default();
        if state == RUNNING || Instant::now() >= deadline {
            return state.to_string();
        }
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// One row: the records already waiting when the pipe is polled again, the ones that arrive
/// afterwards, the batch size they are moved under, and the filter that decides which of them
/// the target receives.
struct Row {
    case: &'static str,
    /// The prefix the row's pipe and queues are named from, so two rows never share one.
    prefix: &'static str,
    /// `SourceParameters.SqsQueueParameters.BatchSize`.
    batch_size: i64,
    /// `SourceParameters.FilterCriteria`'s one pattern, or empty for a pipe that states none.
    pattern: &'static str,
    /// The bodies sent BEFORE the pipe is polled again, each beside whether the filter admits
    /// it.
    before: &'static [(&'static str, bool)],
    /// The bodies sent AFTER it, likewise.
    after: &'static [(&'static str, bool)],
}

impl Row {
    fn pipe(&self) -> String {
        format!("{}-pipe", self.prefix)
    }

    fn bodies(records: &[(&str, bool)]) -> Vec<String> {
        records
            .iter()
            .map(|(body, _)| (*body).to_string())
            .collect()
    }

    /// Every body this row sends that its filter ADMITS.
    fn admitted(&self) -> Vec<String> {
        self.before
            .iter()
            .chain(self.after)
            .filter(|(_, admitted)| *admitted)
            .map(|(body, _)| (*body).to_string())
            .collect()
    }

    /// Every body it DROPS.
    fn dropped(&self) -> Vec<String> {
        self.before
            .iter()
            .chain(self.after)
            .filter(|(_, admitted)| !*admitted)
            .map(|(body, _)| (*body).to_string())
            .collect()
    }

    /// The `SourceParameters` this row's pipe is created with.
    fn source_parameters(&self) -> Value {
        let mut parameters = json!({ "SqsQueueParameters": { "BatchSize": self.batch_size } });
        if !self.pattern.is_empty() {
            parameters["FilterCriteria"] = json!({ "Filters": [{ "Pattern": self.pattern }] });
        }
        parameters
    }
}

/// The table. Its columns span how many records wait for the pipe to be polled again and how
/// many follow, the `BatchSize` they are moved under, and whether a `FilterCriteria` decides
/// which of them reach the target.
const ROWS: &[Row] = &[
    Row {
        case: "a backlog of three waiting, one record per batch",
        prefix: "poller-recovery-backlog",
        batch_size: 1,
        pattern: "",
        before: &[
            ("backlog-one", true),
            ("backlog-two", true),
            ("backlog-three", true),
        ],
        after: &[("after-the-backlog", true)],
    },
    Row {
        case: "one record waiting and two sent once the pipe is polled again",
        prefix: "poller-recovery-later",
        batch_size: 10,
        pattern: "",
        before: &[("waiting-alone", true)],
        after: &[("sent-later-one", true), ("sent-later-two", true)],
    },
    Row {
        case: "a filtered pipe admits only its matching records",
        prefix: "poller-recovery-filtered",
        batch_size: 1,
        // A clause on a field of the record's JSON body, which is the form a pipe filtering
        // Amazon SQS records by their payload is written in.
        pattern: r#"{"body":{"marker":["keep"]}}"#,
        before: &[
            (r#"{"marker":"keep","leg":"waiting"}"#, true),
            (r#"{"marker":"drop","leg":"waiting"}"#, false),
        ],
        after: &[
            (r#"{"marker":"keep","leg":"later"}"#, true),
            (r#"{"marker":"drop","leg":"later"}"#, false),
        ],
    },
];

/// RULE, every row: a pipe resting in `RUNNING` that no poller is running for is polled again,
/// and it then moves the backlog that waited for it and everything sent afterwards — exactly
/// the records its own `FilterCriteria` admit — and consumes every record it polled.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_running_pipe_that_nothing_polls_is_polled_again() {
    for row in ROWS {
        let case = row.case;
        // One emulator per row, so the claim a row takes and gives up is its own.
        let (router, engine) = build_router();
        let (source_url, source_arn) =
            given_queue(&router, case, &format!("{}-source", row.prefix)).await;
        let (target_url, target_arn) =
            given_queue(&router, case, &format!("{}-target", row.prefix)).await;
        let name = row.pipe();

        // The claim of this pipe's one poller, taken BEFORE the pipe exists: the create then
        // starts none, exactly as it would not for a pipe whose poller is already running.
        {
            let store = engine.state::<ComAmazonawsPipesPipesState>();
            assert!(
                store.lock().claim_poller(&name),
                "case {case:?}: no poller can be running for a pipe that does not exist yet"
            );
        }

        let (status, created) = pipes(
            &router,
            "POST",
            &format!("/v1/pipes/{name}"),
            Some(&json!({
                "Source": source_arn,
                "SourceParameters": row.source_parameters(),
                "Target": target_arn,
                "RoleArn": ROLE,
                "DesiredState": RUNNING,
            })),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: CreatePipe answered {status} {created}"
        );
        let state = resting_pipe(&router, case, &name).await;
        assert_eq!(
            state, RUNNING,
            "case {case:?}: the pipe must come to rest in {RUNNING}, it reports {state:?}"
        );

        // The records that wait for the pipe to be polled again, and the proof that nothing is
        // polling it: a pipe reporting RUNNING whose records nothing moves is exactly the state
        // this rule is about.
        let waiting = Row::bodies(row.before);
        send(&router, case, &source_url, &waiting).await;
        let unmoved = collected_while_quiet(&router, case, &target_url).await;
        assert!(
            unmoved.is_empty(),
            "case {case:?}: with no poller running, nothing may reach the target, got \
             {unmoved:?}"
        );

        // The state a poller that has ENDED leaves behind: the pipe rests in RUNNING and no
        // poller is claimed for it.
        {
            let store = engine.state::<ComAmazonawsPipesPipesState>();
            store.lock().release_poller(&name);
        }

        let later = Row::bodies(row.after);
        send(&router, case, &source_url, &later).await;

        // Every admitted record reaches the target, whether it was waiting or arrived after.
        let wanted = row.admitted();
        let seen = collected_until(&router, case, &target_url, &wanted).await;
        for body in &wanted {
            assert!(
                seen.contains(body),
                "case {case:?}: the record {body:?} is admitted, so the pipe {name:?} must \
                 deliver it once it is polled again, which delivered {seen:?}"
            );
        }

        // ...and nothing its filter drops ever does.
        let after = collected_while_quiet(&router, case, &target_url).await;
        for body in row.dropped() {
            assert!(
                !seen.contains(&body) && !after.contains(&body),
                "case {case:?}: the record {body:?} is dropped by {:?}, so nothing of it may \
                 reach the target, which delivered {seen:?} then {after:?}",
                row.pattern
            );
        }

        // Every record the pipe polled — admitted or dropped — was consumed from the source.
        let still_held = wait_for_held(&router, case, &source_url, 0).await;
        assert_eq!(
            still_held, 0,
            "case {case:?}: the source must be drained of every record the pipe polled, it \
             still holds {still_held}"
        );
    }
}
