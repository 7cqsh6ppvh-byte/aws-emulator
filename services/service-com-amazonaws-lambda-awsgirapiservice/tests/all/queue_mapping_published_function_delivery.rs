// SPDX-License-Identifier: CC0-1.0

//! An Amazon SQS event source mapping onto a function a CLIENT uploaded and PUBLISHED, whose
//! grants come only from the policies AWS publishes — and a message sent to its queue long
//! after the mapping started reading.
//!
//! The RULE pinned here: **what a mapping delivers follows the mapping and the queue, not how
//! the function or its grants were written: a function `CreateFunction` made from a
//! client-uploaded deployment package — with `Publish` true, which asks it to "publish the
//! first version of the function during creation"
//! (`smithy_query(query="doc", shape="CreateFunctionRequest", member="Publish")`) and leaves the unpublished
//! version — the one an unqualified mapping invokes — unchanged, running as a role whose only grants are
//! the policies AWS PUBLISHES for a queue-triggered function, attached by ARN, is invoked with
//! the records of exactly the queue its `EventSourceArn` names, whatever `BatchSize` it reads
//! under and HOWEVER LONG after its first read the message arrives; the processed message
//! leaves that queue, and a message sent to any other queue of the account is never delivered
//! and stays waiting where it was sent.**
//!
//! What this adds to the suites beside it, which pin the same selection under a role carrying
//! an inline grant and a package CloudFormation archived: the shape a deploying client writes
//! by hand — `CreateRole` plus `AttachRolePolicy` of `AWSLambdaSQSQueueExecutionRole` (the
//! consumer's own reads) and `AmazonSQSFullAccess` (the one send the handler itself makes) and
//! nothing inline, a `.zip` uploaded as `Code.ZipFile`, and `Publish` asking for version 1 at
//! the create — and the ORDER a negative scenario puts its two legs in: the unrelated queue is
//! sent to FIRST and watched over a quiet window, so the message the mapping must deliver
//! arrives many poll intervals after the mapping began reading its source rather than
//! immediately after it was enabled.
//!
//! The rows differ along what the rule generalises over: whether the create published version
//! 1, how many records one batch may hold (one, and a ceiling above everything waiting), and
//! how many queues the account holds that the mapping does not name (one and two). The second
//! test spans the one axis every suite of this crate holds fixed — the REGION the client
//! addresses — because a Region is no part of the rule either: the same shape driven wholly in
//! another Region delivers there.
//!
//! Every wait is on a CONDITION with a generous deadline, and the absence leg keeps LOOKING
//! over a window of many poll intervals rather than trusting one look, so a loaded host delays
//! a row instead of weakening it.

use std::time::{Duration, Instant};

use base64::Engine as _;
use serde_json::json;
use service_com_amazonaws_lambda_awsgirapiservice::state::execution::{
    HOST_WAIT_CEILING, PERMIT_WAIT,
};
use service_com_amazonaws_lambda_awsgirapiservice::state::sqs_poller::POLL_INTERVAL;
use smithy_server_runtime::MultiServiceRouter;

use crate::event_source_mapping_role_access::{
    given_role_with, QUEUE_EXECUTION_POLICY, QUEUE_FULL_ACCESS_POLICY,
};
use crate::event_source_mappings::{
    await_function_active, await_mapping_state, call, call_signed_by_in, call_sqs_in,
    create_mapping, create_queue, get_mapping, queue_attribute, queue_held,
    router_with_queues_and_iam, send_message, taken_bodies, Answer, FORWARDING_HANDLER,
    LOOK_AGAIN, MAPPINGS_URI, RESULTS_QUEUE_URL, RUNNING_HANDLER, RUNNING_RUNTIME, STATE_ENABLED,
    VISIBLE_MESSAGES,
};

/// Where `CreateFunction` and the read of one function's configuration are bound
/// (`POST /2015-03-31/functions`, `GET /2015-03-31/functions/{FunctionName}/configuration`).
const FUNCTIONS_URI: &str = "/2015-03-31/functions";

/// The policies AWS publishes that a row's consumer is granted, and nothing else: the three
/// queue calls Lambda makes to consume a queue on the function's behalf, and the queue calls
/// the HANDLER itself makes. Both attached by ARN, so the documents in force are the ones IAM
/// resolves for them and nothing is written inline.
const PUBLISHED_POLICIES: [&str; 2] = [QUEUE_EXECUTION_POLICY, QUEUE_FULL_ACCESS_POLICY];

/// The `Timeout` the consumer is created with, in seconds: below the `VisibilityTimeout` of a
/// queue created with the default attributes, which is the pairing a mapping is accepted on.
const FUNCTION_TIMEOUT: i64 = 10;

/// The `Version` a create that published answers, and the one a create that did not answers
/// (`CreateFunctionRequest$Publish`: "set to true to publish the first version of the function
/// during creation").
const VERSION_ONE: &str = "1";
/// See [`VERSION_ONE`].
const VERSION_LATEST: &str = "$LATEST";

/// The body sent to the queue the mapping names, once the quiet window over the queues it does
/// not name is over.
const WIRED_BODY: &str = "should-be-consumed";

/// How long an observation of work the emulator owes — a batch polled, a handler run, a
/// message forwarded, a state settled — waits before it is a failure. Generous, and taken from
/// what the emulator allows ONE attempt ([`PERMIT_WAIT`], [`HOST_WAIT_CEILING`]) rather than
/// picked here, because a whole-workspace run shares its cores with every other suite.
const BUDGET: Duration = PERMIT_WAIT
    .saturating_add(HOST_WAIT_CEILING)
    .saturating_add(Duration::from_secs(60));

/// How many of the poller's own intervals the absence leg keeps looking for a delivery the rule
/// forbids: well past the one pass that would have made it.
const QUIET_PASSES: u32 = 8;

/// One row: how the function was created, what the mapping reads it under, and how many queues
/// of the account the mapping does not name.
struct Row {
    case: &'static str,
    /// The suffix every resource of the row is named under.
    label: &'static str,
    /// Whether `CreateFunction` asked for version 1 at the create.
    published: bool,
    /// "The maximum number of records in each batch that Lambda pulls from your stream or
    /// queue" (`CreateEventSourceMappingRequest$BatchSize`).
    batch_size: i64,
    /// How many queues exist beside the results queue that the mapping does not name.
    unwired: usize,
}

/// The catalog: a published function reading one record per batch beside one unrelated queue, a
/// published function under a ceiling above everything waiting beside two of them, and an
/// unpublished function under that same ceiling.
const ROWS: [Row; 3] = [
    Row {
        case: "a function published at its create, one record per batch",
        label: "published-one",
        published: true,
        batch_size: 1,
        unwired: 1,
    },
    Row {
        case: "a function published at its create, a batch ceiling above what waits",
        label: "published-ten",
        published: true,
        batch_size: 10,
        unwired: 2,
    },
    Row {
        case: "a function with no published version, a batch ceiling above what waits",
        label: "latest-ten",
        published: false,
        batch_size: 10,
        unwired: 1,
    },
];

/// The execution role a row's function runs as: created through IAM with NO inline document and
/// the two published policies attached by ARN. Answers its ARN.
async fn given_published_role(router: &MultiServiceRouter, case: &str, role: &str) -> String {
    given_role_with(router, case, role, None, &PUBLISHED_POLICIES).await
}

/// A function whose uploaded package RUNS the forwarding handler as `role_arn`, created with
/// `Publish` as the row states it and waited out to `Active`; answers the ARN `CreateFunction`
/// reported for it.
async fn given_uploaded_function(
    router: &MultiServiceRouter,
    row: &Row,
    name: &str,
    role_arn: &str,
    results_url: &str,
) -> String {
    let case = row.case;
    let created = call(
        router,
        "POST",
        FUNCTIONS_URI,
        &json!({
            "FunctionName": name,
            "Role": role_arn,
            "Runtime": RUNNING_RUNTIME,
            "Handler": RUNNING_HANDLER,
            "Timeout": FUNCTION_TIMEOUT,
            "Publish": row.published,
            "Environment": { "Variables": { RESULTS_QUEUE_URL: results_url } },
            "Code": {
                "ZipFile": base64::engine::general_purpose::STANDARD
                    .encode(crate::synchronous_invoke_run::package(FORWARDING_HANDLER)),
            },
        }),
    )
    .await;
    assert_eq!(
        created.status,
        201,
        "case {case:?}: expected CreateFunction to answer 201, got {} {}",
        created.status,
        created.text()
    );
    // ROUND TRIP of what `Publish` asked for: a create that published reports version 1 and a
    // create that did not reports the unpublished version, and the version reported is one a
    // client can read back.
    let wanted = if row.published {
        VERSION_ONE
    } else {
        VERSION_LATEST
    };
    assert_eq!(
        created.string("Version").as_deref(),
        Some(wanted),
        "case {case:?}: a create asking for Publish={} must report {wanted}, got {}",
        row.published,
        created.text()
    );
    let arn = created.string("FunctionArn").unwrap_or_else(|| {
        panic!(
            "case {case:?}: CreateFunction reported no FunctionArn: {}",
            created.text()
        )
    });
    await_function_active(router, case, name).await;
    if row.published {
        let read = call(
            router,
            "GET",
            &format!("{FUNCTIONS_URI}/{name}/configuration?Qualifier={VERSION_ONE}"),
            &serde_json::Value::Null,
        )
        .await;
        assert_eq!(
            read.status,
            200,
            "case {case:?}: the version the create published must read back, got {} {}",
            read.status,
            read.text()
        );
        assert_eq!(
            read.string("Version").as_deref(),
            Some(VERSION_ONE),
            "case {case:?}: the read of the published version must report it, got {}",
            read.text()
        );
    }
    arn
}

/// Wait until the handler has forwarded `body` to the queue `url` addresses, answering every
/// body it forwarded on the way.
async fn awaited_forward(
    router: &MultiServiceRouter,
    case: &str,
    url: &str,
    body: &str,
    seen: &mut Vec<String>,
) {
    let deadline = Instant::now() + BUDGET;
    loop {
        seen.extend(taken_bodies(router, case, url).await);
        if seen.iter().any(|forwarded| forwarded == body) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the handler to be handed {body:?} and forward it, it \
             forwarded {seen:?}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// The Regions the second test drives the same shape in: the one every other suite of this
/// crate addresses is NOT among them, because what it pins is that the Region a client
/// addresses is no part of the rule — a queue, a function and a mapping of one Region are
/// consumed, invoked and polled there exactly as they are in any other.
const REGIONS: [&str; 2] = ["us-west-2", "eu-west-1"];

/// Dispatch one Lambda `restJson1` request addressed at `region` through the shared harness's
/// own region-addressed dispatch, as its status and parsed body.
async fn lambda_in(
    router: &MultiServiceRouter,
    region: &str,
    method: &str,
    uri: &str,
    body: &serde_json::Value,
) -> (u16, serde_json::Value) {
    let answered: Answer =
        call_signed_by_in(router, region, None, method, uri, body, &[]).await;
    (answered.status, answered.json())
}

/// One Amazon SQS call in `region` that must be served.
async fn served_sqs(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    operation: &str,
    body: &serde_json::Value,
) -> serde_json::Value {
    let (status, answered) = call_sqs_in(router, region, operation, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: Amazon SQS {operation} in {region} must answer 200, got {status} \
         {answered}"
    );
    answered
}

/// A queue of `region` created with the default attributes: its url and the ARN it reports for
/// itself, so a mapping is made on the ARN the queue published.
async fn queue_in(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    name: &str,
) -> (String, String) {
    let created = served_sqs(
        router,
        case,
        region,
        "CreateQueue",
        &json!({ "QueueName": name }),
    )
    .await;
    let url = created["QueueUrl"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the queue {name:?} reports no url: {created}"))
        .to_string();
    let read = served_sqs(
        router,
        case,
        region,
        "GetQueueAttributes",
        &json!({ "QueueUrl": url, "AttributeNames": ["QueueArn"] }),
    )
    .await;
    let arn = read["Attributes"]["QueueArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the queue reports no QueueArn: {read}"))
        .to_string();
    (url, arn)
}

/// Every body waiting on the queue `url` addresses in `region`, each DELETED as it is read, so
/// a later look finds only what arrived since.
async fn taken_in(router: &MultiServiceRouter, case: &str, region: &str, url: &str) -> Vec<String> {
    let answered = served_sqs(
        router,
        case,
        region,
        "ReceiveMessage",
        &json!({ "QueueUrl": url, "MaxNumberOfMessages": 10 }),
    )
    .await;
    let mut bodies = Vec::new();
    for message in answered["Messages"].as_array().cloned().unwrap_or_default() {
        served_sqs(
            router,
            case,
            region,
            "DeleteMessage",
            &json!({
                "QueueUrl": url,
                "ReceiptHandle": message["ReceiptHandle"].as_str().unwrap_or_default(),
            }),
        )
        .await;
        bodies.push(
            message["Body"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: a message with no Body in {answered}"))
                .to_string(),
        );
    }
    bodies
}

/// How many messages the queue `url` addresses in `region` can hand over right now.
async fn visible_in(router: &MultiServiceRouter, case: &str, region: &str, url: &str) -> String {
    let read = served_sqs(
        router,
        case,
        region,
        "GetQueueAttributes",
        &json!({ "QueueUrl": url, "AttributeNames": [VISIBLE_MESSAGES] }),
    )
    .await;
    read["Attributes"][VISIBLE_MESSAGES]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the queue reports no {VISIBLE_MESSAGES}: {read}"))
        .to_string()
}

/// RULE: the Region a client addresses is no part of the rule — the same shape driven wholly in
/// one Region delivers the records of the queue the mapping names, there.
#[tokio::test]
async fn a_mapping_delivers_in_whichever_region_the_client_addresses() {
    for region in REGIONS {
        let case = format!("a mapping of {region}");
        let case = case.as_str();
        let router = router_with_queues_and_iam();

        let (results_url, _results_arn) = queue_in(&router, case, region, "regional-results").await;
        let (unwired_url, _unwired_arn) = queue_in(&router, case, region, "regional-unwired").await;
        let (wired_url, wired_arn) = queue_in(&router, case, region, "regional-wired").await;

        let role_arn =
            given_published_role(&router, case, &format!("regional-consumer-{region}")).await;
        let function = format!("regional-consumer-fn-{region}");
        let (status, created) = lambda_in(
            &router,
            region,
            "POST",
            FUNCTIONS_URI,
            &json!({
                "FunctionName": function,
                "Role": role_arn,
                "Runtime": RUNNING_RUNTIME,
                "Handler": RUNNING_HANDLER,
                "Timeout": FUNCTION_TIMEOUT,
                "Publish": true,
                "Environment": { "Variables": { RESULTS_QUEUE_URL: results_url } },
                "Code": {
                    "ZipFile": base64::engine::general_purpose::STANDARD
                        .encode(crate::synchronous_invoke_run::package(FORWARDING_HANDLER)),
                },
            }),
        )
        .await;
        assert_eq!(
            status, 201,
            "case {case:?}: expected CreateFunction to answer 201, got {status} {created}"
        );
        let function_arn = created["FunctionArn"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no FunctionArn in {created}"))
            .to_string();
        assert!(
            function_arn.contains(region),
            "case {case:?}: the function of a Region carries it in its ARN, got {function_arn:?}"
        );
        // The function the mapping invokes has to be invocable before a pass polls for it, and
        // the move to `Active` is owed by the clock.
        let deadline = Instant::now() + BUDGET;
        loop {
            let (status, read) = lambda_in(
                &router,
                region,
                "GET",
                &format!("{FUNCTIONS_URI}/{function}/configuration"),
                &serde_json::Value::Null,
            )
            .await;
            if status == 200 && read["State"].as_str() == Some("Active") {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: the function never became Active, last read {status} {read}"
            );
            tokio::time::sleep(LOOK_AGAIN).await;
        }

        let (status, created) = lambda_in(
            &router,
            region,
            "POST",
            MAPPINGS_URI,
            &json!({
                "FunctionName": function,
                "EventSourceArn": wired_arn,
                "BatchSize": 10,
                "Enabled": true,
            }),
        )
        .await;
        assert_eq!(
            status, 202,
            "case {case:?}: expected CreateEventSourceMapping to answer 202, got {status} \
             {created}"
        );
        let uuid = created["UUID"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no UUID in {created}"))
            .to_string();
        let deadline = Instant::now() + BUDGET;
        let read = loop {
            let (status, read) = lambda_in(
                &router,
                region,
                "GET",
                &format!("{MAPPINGS_URI}/{uuid}"),
                &serde_json::Value::Null,
            )
            .await;
            if status == 200 && read["State"].as_str() == Some(STATE_ENABLED) {
                break read;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: the mapping never reported {STATE_ENABLED}, last read {status} \
                 {read}"
            );
            tokio::time::sleep(LOOK_AGAIN).await;
        };
        assert_eq!(
            read["FunctionArn"].as_str(),
            Some(function_arn.as_str()),
            "case {case:?}: the mapping must report the function it invokes, got {read}"
        );

        // The queue the mapping does not name, sent to first and watched, exactly as the first
        // test's rows are.
        let unwired_body = "sent-to-an-unrelated-queue-of-this-region";
        served_sqs(
            &router,
            case,
            region,
            "SendMessage",
            &json!({ "QueueUrl": unwired_url, "MessageBody": unwired_body }),
        )
        .await;
        let mut forwarded: Vec<String> = Vec::new();
        let quiet_until = Instant::now() + POLL_INTERVAL * QUIET_PASSES;
        while Instant::now() < quiet_until {
            forwarded.extend(taken_in(&router, case, region, &results_url).await);
            assert!(
                forwarded.is_empty(),
                "case {case:?}: a mapping reads only the queue it names, so nothing of another \
                 queue may reach the handler, but it forwarded {forwarded:?}"
            );
            tokio::time::sleep(LOOK_AGAIN).await;
        }

        served_sqs(
            &router,
            case,
            region,
            "SendMessage",
            &json!({ "QueueUrl": wired_url, "MessageBody": WIRED_BODY }),
        )
        .await;
        let deadline = Instant::now() + BUDGET;
        loop {
            forwarded.extend(taken_in(&router, case, region, &results_url).await);
            if forwarded.iter().any(|body| body == WIRED_BODY) {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: expected the handler to be handed {WIRED_BODY:?} and forward it, \
                 it forwarded {forwarded:?}"
            );
            tokio::time::sleep(LOOK_AGAIN).await;
        }
        assert_eq!(
            forwarded,
            vec![WIRED_BODY.to_string()],
            "case {case:?}: the handler must forward the body of the mapped queue's message and \
             nothing else, it forwarded {forwarded:?}"
        );
        let waiting = visible_in(&router, case, region, &unwired_url).await;
        assert_eq!(
            waiting, "1",
            "case {case:?}: the message of the queue the mapping does not name must still be \
             waiting on it, got {waiting:?}"
        );
    }
}

/// RULE: a mapping onto an uploaded, published function whose grants are the published policies
/// alone delivers the records of exactly the queue its `EventSourceArn` names, however long
/// after its first read the message arrives, and leaves every other queue's message waiting.
#[tokio::test]
async fn an_uploaded_published_function_is_handed_only_its_own_queues_records() {
    for row in &ROWS {
        let case = row.case;
        let label = row.label;
        let router = router_with_queues_and_iam();

        let (results_url, _results_arn) =
            create_queue(&router, case, &format!("uploaded-{label}-results"), &json!({})).await;
        let mut unwired: Vec<(String, String)> = Vec::new();
        for index in 0..row.unwired {
            let (url, _arn) = create_queue(
                &router,
                case,
                &format!("uploaded-{label}-unwired-{index}"),
                &json!({}),
            )
            .await;
            unwired.push((url, format!("sent-to-an-unrelated-queue-{index}")));
        }
        let (wired_url, wired_arn) =
            create_queue(&router, case, &format!("uploaded-{label}-wired"), &json!({})).await;

        let role_arn =
            given_published_role(&router, case, &format!("uploaded-{label}-consumer")).await;
        let function = format!("uploaded-{label}-consumer-fn");
        let function_arn =
            given_uploaded_function(&router, row, &function, &role_arn, &results_url).await;

        let created = create_mapping(
            &router,
            &json!({
                "FunctionName": function,
                "EventSourceArn": wired_arn,
                "BatchSize": row.batch_size,
                "Enabled": true,
            }),
        )
        .await;
        assert_eq!(
            created.status,
            202,
            "case {case:?}: expected CreateEventSourceMapping to answer 202, got {} {}",
            created.status,
            created.text()
        );
        let uuid = created
            .string("UUID")
            .unwrap_or_else(|| panic!("case {case:?}: no UUID in {}", created.text()));
        await_mapping_state(&router, case, &uuid, STATE_ENABLED).await;

        // ROUND TRIP: the mapping a client reads back is on THIS function and THIS queue, which
        // is what makes the delivery below that pair's own.
        let read = get_mapping(&router, &uuid).await;
        assert_eq!(
            read.string("FunctionArn").as_deref(),
            Some(function_arn.as_str()),
            "case {case:?}: the mapping must report the function it invokes, got {}",
            read.text()
        );
        assert_eq!(
            read.string("EventSourceArn").as_deref(),
            Some(wired_arn.as_str()),
            "case {case:?}: the mapping must report the queue it polls, got {}",
            read.text()
        );

        // The negative leg FIRST, as the scenario this pins puts it: every queue the mapping
        // does not name is sent to, and nothing of them is delivered however long this looks.
        for (url, body) in &unwired {
            send_message(&router, case, url, body, None).await;
        }
        let mut forwarded: Vec<String> = Vec::new();
        let quiet_until = Instant::now() + POLL_INTERVAL * QUIET_PASSES;
        while Instant::now() < quiet_until {
            forwarded.extend(taken_bodies(&router, case, &results_url).await);
            assert!(
                forwarded.is_empty(),
                "case {case:?}: a mapping reads only the queue it names, so nothing of another \
                 queue may reach the handler, but it forwarded {forwarded:?}"
            );
            tokio::time::sleep(LOOK_AGAIN).await;
        }
        for (url, body) in &unwired {
            let visible = queue_attribute(&router, case, url, VISIBLE_MESSAGES).await;
            assert_eq!(
                visible.as_deref(),
                Some("1"),
                "case {case:?}: {body:?} was sent to a queue the mapping does not name, so it \
                 must still be waiting on it, got {visible:?}"
            );
        }

        // The positive control: the message its own queue is sent now — many poll intervals
        // after the mapping began reading — reaches the running handler, which forwards it.
        send_message(&router, case, &wired_url, WIRED_BODY, None).await;
        awaited_forward(&router, case, &results_url, WIRED_BODY, &mut forwarded).await;
        assert_eq!(
            forwarded,
            vec![WIRED_BODY.to_string()],
            "case {case:?}: the handler must forward the body of the mapped queue's message and \
             nothing else, it forwarded {forwarded:?}"
        );

        // And the record the handler processed leaves the queue it came from, while every other
        // queue still holds its own.
        let drained = {
            let deadline = Instant::now() + BUDGET;
            let mut held = queue_held(&router, case, &wired_url).await;
            while held != 0 && Instant::now() < deadline {
                tokio::time::sleep(LOOK_AGAIN).await;
                held = queue_held(&router, case, &wired_url).await;
            }
            held
        };
        assert_eq!(
            drained, 0,
            "case {case:?}: a record the handler processed is deleted from the queue it was \
             polled from, so the mapped queue must drain, it still holds {drained}"
        );
        for (url, body) in &unwired {
            let held = queue_held(&router, case, url).await;
            assert_eq!(
                held, 1,
                "case {case:?}: nothing consumed {body:?}, so its queue must still hold it, it \
                 holds {held}"
            );
        }
    }
}
