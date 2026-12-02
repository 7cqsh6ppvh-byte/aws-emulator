// SPDX-License-Identifier: CC0-1.0

//! EventBridge's two SECOND-HAND publications — a bus-to-bus forward and an
//! archive replay — driven against the WHOLE assembled router with request
//! authentication on, which is the configuration the emulator serves traffic in.
//!
//! The RULES under test:
//!
//! * **a rule whose target is another event bus publishes the event onto that bus
//!   under the role the target names, where that bus's own rules match the copy and
//!   deliver it — the copy carrying the published envelope (`source`,
//!   `detail-type`, `detail`, `resources`) under an `id` the receiving bus minted,
//!   and carrying no replay name — and the copy that arrived BY a forward is not
//!   forwarded on, so one published event crosses at most one bus-to-bus link**;
//! * **`StartReplay` over an archive re-publishes the archived events whose own
//!   event time lies inside `[EventStartTime, EventEndTime]` onto the destination
//!   bus, each exactly once and each stamped with the replay's name, and nothing
//!   outside that window; the replay reaches `COMPLETED` on its own.** Sources:
//!   `PutTargets`'s own documentation for a target's `RoleArn` and for the
//!   resource-based policies an Amazon SQS target is reached under, `StartReplay`'s
//!   for the window ("only events that occurred between the EventStartTime and
//!   EventEndTime are replayed") and `DescribeReplay`'s for the progress a client
//!   reads.
//!
//! What this suite adds to the service crate's own
//! (`tests/all/bus_forward_happens_once.rs`, `tests/all/archive_replay.rs`, which
//! pin the same rules with EventBridge and Amazon SQS alone) is the axis those
//! cannot see: the assembled router mounts EVERY service and verifies every
//! signature, so each delivery EventBridge makes through the in-process callback is
//! a whole signed request through the same front door a client's is — and the
//! documents the forward and the deliveries are decided against are the SCOPED ones
//! a client writes (the role naming the destination buses by ARN, each queue's
//! policy conditioned on the ARNs of the rules of the bus that invokes it).
//!
//! Assembling the whole router costs stack (see `boot_serve.rs`), so it is built —
//! and the requests driven — on an explicitly sized thread.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use aws_credential_types::Credentials;
use aws_emulator_router::{build_router, InMemoryEngine};
use aws_sigv4::http_request::{sign, SignableBody, SignableRequest, SigningSettings};
use aws_sigv4::sign::v4::SigningParams;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::cloudformation_provisions_ecr_public_repository::xml_text;
use crate::query_wire::form_encode;

/// Keep this at or above the size `boot_serve.rs` uses: the same assembly runs here.
const BOOT_STACK_SIZE: usize = 64 * 1024 * 1024;

/// The Region every call is signed for and addressed in.
const REGION: &str = "us-east-1";

/// The account this emulator serves, which every ARN a document names carries.
const ACCOUNT: &str = ::engine::EMULATOR_ACCOUNT_ID;

/// The service principal EventBridge delivers to an Amazon SQS target as, which is
/// what the queue's resource policy admits.
const EVENTS_PRINCIPAL: &str = "events.amazonaws.com";

/// The `Source` and `DetailType` every event below carries, and the member of the
/// envelope a replayed event is stamped on.
const SOURCE: &str = "com.example.second-hand";
const DETAIL_TYPE: &str = "Second Hand Event";
const REPLAY_NAME_FIELD: &str = "replay-name";

/// How long work the emulator owes — a replay reaching its terminal state, a
/// delivery still in flight — is waited for, and how often it is looked for again.
/// Generous on purpose, so a loaded host never decides the outcome.
const BUDGET: Duration = Duration::from_secs(60);
const LOOK_AGAIN: Duration = Duration::from_millis(50);

/// The state a replay settles in once it has replayed its window.
const REPLAY_COMPLETED: &str = "COMPLETED";

/// The credential every call below signs with: the pair this process publishes once
/// request authentication is on.
struct Signer {
    key_id: String,
    secret: String,
}

impl Signer {
    fn sign(
        &self,
        mut request: http::Request<Vec<u8>>,
        signing_name: &str,
    ) -> http::Request<Vec<u8>> {
        let identity = Credentials::new(&self.key_id, &self.secret, None, None, "test").into();
        let params = SigningParams::builder()
            .identity(&identity)
            .region(REGION)
            .name(signing_name)
            .time(SystemTime::now())
            .settings(SigningSettings::default())
            .build()
            .expect("the signing parameters are complete")
            .into();
        let (method, uri) = (request.method().to_string(), request.uri().to_string());
        let headers: Vec<(String, String)> = request
            .headers()
            .iter()
            .map(|(name, value)| {
                (
                    name.as_str().to_string(),
                    value.to_str().expect("a text header").to_string(),
                )
            })
            .collect();
        let signable = SignableRequest::new(
            &method,
            &uri,
            headers
                .iter()
                .map(|(name, value)| (name.as_str(), value.as_str())),
            SignableBody::Bytes(request.body()),
        )
        .expect("the request is signable");
        let (instructions, _) = sign(signable, &params)
            .expect("the request signs")
            .into_parts();
        instructions.apply_to_request_http1x(&mut request);
        request
    }
}

/// One signed call on the regional endpoint of `signing_name`, answered with its
/// status and its body.
async fn call(
    router: &MultiServiceRouter,
    signer: &Signer,
    signing_name: &str,
    content_type: &str,
    target: Option<&str>,
    body: Vec<u8>,
) -> (u16, Vec<u8>) {
    let host = format!("{signing_name}.{REGION}.amazonaws.com");
    let mut builder = http::Request::builder()
        .method("POST")
        .uri(format!("https://{host}/"))
        .header("host", &host)
        .header("content-type", content_type);
    if let Some(target) = target {
        builder = builder.header("x-amz-target", target);
    }
    let built = builder.body(body).expect("the test request is well formed");
    let signed = signer.sign(built, signing_name);
    let (parts, payload) = signed.into_parts();
    let request = http::Request::from_parts(parts, bytes::Bytes::from(payload));
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, response.body().to_vec())
}

/// One `awsJson` RPC call, answered with its status and the document it answered.
async fn rpc(
    router: &MultiServiceRouter,
    signer: &Signer,
    signing_name: &str,
    version: &str,
    target: &str,
    body: &Value,
) -> (u16, Value) {
    let (status, payload) = call(
        router,
        signer,
        signing_name,
        &format!("application/x-amz-json-{version}"),
        Some(target),
        body.to_string().into_bytes(),
    )
    .await;
    let parsed = if payload.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&payload).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// One EventBridge call (`awsJson1_1`, `AWSEvents.<Operation>`), which must answer
/// 200.
async fn events(
    router: &MultiServiceRouter,
    signer: &Signer,
    operation: &str,
    body: &Value,
) -> Value {
    let (status, parsed) = rpc(
        router,
        signer,
        "events",
        "1.1",
        &format!("AWSEvents.{operation}"),
        body,
    )
    .await;
    assert_eq!(
        status, 200,
        "expected HTTP 200 from EventBridge {operation}, got {status} with {parsed}"
    );
    parsed
}

/// One Amazon SQS call (`awsJson1_0`, `AmazonSQS.<Operation>`), which must answer
/// 200.
async fn sqs(router: &MultiServiceRouter, signer: &Signer, operation: &str, body: &Value) -> Value {
    let (status, parsed) = rpc(
        router,
        signer,
        "sqs",
        "1.0",
        &format!("AmazonSQS.{operation}"),
        body,
    )
    .await;
    assert_eq!(
        status, 200,
        "expected HTTP 200 from Amazon SQS {operation}, got {status} with {parsed}"
    );
    parsed
}

/// One IAM call (`awsQuery`), which must answer 200; answered with its XML body.
async fn iam(
    router: &MultiServiceRouter,
    signer: &Signer,
    action: &str,
    params: &[(&str, &str)],
) -> String {
    let mut body = format!("Action={action}&Version=2010-05-08");
    for (name, value) in params {
        body.push('&');
        body.push_str(&form_encode(name));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let (status, payload) = call(
        router,
        signer,
        "iam",
        "application/x-www-form-urlencoded",
        None,
        body.into_bytes(),
    )
    .await;
    let text = String::from_utf8_lossy(&payload).to_string();
    assert_eq!(status, 200, "expected HTTP 200 from IAM {action}, got {status} with {text}");
    text
}

/// The ARN of the bus `name`, as a target and as a policy statement's resource name
/// it.
fn bus_arn(name: &str) -> String {
    format!("arn:aws:events:{REGION}:{ACCOUNT}:event-bus/{name}")
}

/// A queue called `name` whose policy admits this service's deliveries for the
/// rules of `bus` — the scoped form a client writes — answered with its url and the
/// ARN a rule names it by.
async fn given_queue(
    router: &MultiServiceRouter,
    signer: &Signer,
    name: &str,
    bus: &str,
) -> (String, String) {
    let created = sqs(router, signer, "CreateQueue", &json!({ "QueueName": name })).await;
    let url = created["QueueUrl"]
        .as_str()
        .unwrap_or_else(|| panic!("case {name}: no QueueUrl in {created}"))
        .to_string();
    let attributes = sqs(
        router,
        signer,
        "GetQueueAttributes",
        &json!({ "QueueUrl": &url, "AttributeNames": ["QueueArn"] }),
    )
    .await;
    let arn = attributes["Attributes"]["QueueArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {name}: no QueueArn in {attributes}"))
        .to_string();
    let policy = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Sid": "AllowEventBridge",
            "Effect": "Allow",
            "Principal": { "Service": EVENTS_PRINCIPAL },
            "Action": "sqs:SendMessage",
            "Resource": &arn,
            "Condition": { "ArnLike": { "aws:SourceArn": format!(
                "arn:aws:events:{REGION}:{ACCOUNT}:rule/{bus}/*"
            ) } },
        }],
    })
    .to_string();
    sqs(
        router,
        signer,
        "SetQueueAttributes",
        &json!({ "QueueUrl": &url, "Attributes": { "Policy": policy } }),
    )
    .await;
    (url, arn)
}

/// A rule called `name` on `bus` matching every event below, carrying `targets`.
async fn given_rule(
    router: &MultiServiceRouter,
    signer: &Signer,
    bus: &str,
    name: &str,
    targets: Value,
) {
    events(
        router,
        signer,
        "PutRule",
        &json!({
            "Name": name,
            "EventBusName": bus,
            "State": "ENABLED",
            "EventPattern": json!({ "source": [SOURCE] }).to_string(),
        }),
    )
    .await;
    let answered = events(
        router,
        signer,
        "PutTargets",
        &json!({ "Rule": name, "EventBusName": bus, "Targets": targets }),
    )
    .await;
    assert_eq!(
        answered["FailedEntryCount"],
        json!(0),
        "case {name}: PutTargets reported a failed entry: {answered}"
    );
}

/// A role `events.amazonaws.com` may assume, allowed to publish onto `buses` and
/// nothing else; answered with the ARN IAM persisted.
async fn given_role(
    router: &MultiServiceRouter,
    signer: &Signer,
    name: &str,
    buses: &[String],
) -> String {
    let trust = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": EVENTS_PRINCIPAL },
            "Action": "sts:AssumeRole",
        }],
    })
    .to_string();
    let created = iam(
        router,
        signer,
        "CreateRole",
        &[("RoleName", name), ("AssumeRolePolicyDocument", &trust)],
    )
    .await;
    let arn = xml_text(&created, "Arn")
        .unwrap_or_else(|| panic!("case {name}: no role Arn in {created}"));
    let policy = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Action": ["events:PutEvents"],
            "Resource": buses,
        }],
    })
    .to_string();
    iam(
        router,
        signer,
        "PutRolePolicy",
        &[
            ("RoleName", name),
            ("PolicyName", "publish"),
            ("PolicyDocument", &policy),
        ],
    )
    .await;
    arn
}

/// Everything the queue at `url` holds, taken off it so a later read sees only what
/// arrived after this one.
async fn drained(router: &MultiServiceRouter, signer: &Signer, url: &str) -> Vec<Value> {
    let received = sqs(
        router,
        signer,
        "ReceiveMessage",
        &json!({ "QueueUrl": url, "MaxNumberOfMessages": 10 }),
    )
    .await;
    let messages = received["Messages"].as_array().cloned().unwrap_or_default();
    let mut envelopes = Vec::with_capacity(messages.len());
    for message in messages {
        let receipt = message["ReceiptHandle"].as_str().unwrap_or_default();
        sqs(
            router,
            signer,
            "DeleteMessage",
            &json!({ "QueueUrl": url, "ReceiptHandle": receipt }),
        )
        .await;
        let text = message["Body"].as_str().unwrap_or_default();
        envelopes.push(serde_json::from_str(text).unwrap_or_else(|error| {
            panic!("a delivered body is not JSON ({error}): {text:?}")
        }));
    }
    envelopes
}

/// Every envelope the queue at `url` holds once it holds `want` of them, so a
/// delivery still in flight is read again rather than read as missing; gives up
/// after [`BUDGET`] so a delivery that never arrives fails the assertion that
/// follows instead of hanging.
async fn held_once(
    router: &MultiServiceRouter,
    signer: &Signer,
    url: &str,
    want: usize,
) -> Vec<Value> {
    let deadline = Instant::now() + BUDGET;
    let mut held: Vec<Value> = Vec::new();
    loop {
        held.extend(drained(router, signer, url).await);
        if held.len() >= want || Instant::now() >= deadline {
            return held;
        }
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// The `detail.nonce` of each envelope, which is how a row names the events it
/// observed.
fn nonces(envelopes: &[Value]) -> Vec<String> {
    envelopes
        .iter()
        .map(|envelope| {
            envelope["detail"]["nonce"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        })
        .collect()
}

/// The router every test below drives: the production assembly, authenticating, with
/// the credential pair a client of it signs with.
fn assembled() -> (MultiServiceRouter, Signer) {
    let engine: Arc<InMemoryEngine> = Arc::new(InMemoryEngine::new());
    let mut router = build_router(engine);
    router.set_request_authentication(true);
    let published = ::emulator_server::SigV4Authenticator::minted_credentials()
        .expect("turning authentication on publishes this process's keys");
    let signer = Signer {
        key_id: published.access_key_id.clone(),
        secret: published.secret_access_key.clone(),
    };
    (router, signer)
}

/// RULE: a forward crosses ONE bus-to-bus link, carrying the published envelope
/// under an id the receiving bus minted.
#[test]
fn a_bus_to_bus_forward_crosses_one_link_on_the_assembled_router() {
    std::thread::Builder::new()
        .name("second-hand-forward".to_string())
        .stack_size(BOOT_STACK_SIZE)
        .spawn(|| {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_time()
                .build()
                .expect("build a current-thread runtime");
            runtime.block_on(drive_the_forward());
        })
        .expect("spawn the sized thread")
        .join()
        .expect("the suite thread runs to completion");
}

async fn drive_the_forward() {
    let (router, signer) = assembled();
    // A chain of three buses: the event is published on the first, forwarded onto
    // the second, and the second's own bus target names the third — which the hop
    // limit keeps the copy from reaching.
    let (first, second, third) = ("hop-first", "hop-second", "hop-third");
    for bus in [first, second, third] {
        events(&router, &signer, "CreateEventBus", &json!({ "Name": bus })).await;
    }
    let role = given_role(
        &router,
        &signer,
        "hop-forward-role",
        &[bus_arn(second), bus_arn(third)],
    )
    .await;

    let mut sinks: Vec<(&str, String)> = Vec::new();
    for bus in [first, second, third] {
        let (url, arn) = given_queue(&router, &signer, &format!("{bus}-sink"), bus).await;
        given_rule(
            &router,
            &signer,
            bus,
            &format!("{bus}-sink"),
            json!([{ "Id": "sink", "Arn": arn }]),
        )
        .await;
        sinks.push((bus, url));
    }
    given_rule(
        &router,
        &signer,
        first,
        &format!("{first}-forwards"),
        json!([{ "Id": "bus", "Arn": bus_arn(second), "RoleArn": &role }]),
    )
    .await;
    given_rule(
        &router,
        &signer,
        second,
        &format!("{second}-forwards"),
        json!([{ "Id": "bus", "Arn": bus_arn(third), "RoleArn": &role }]),
    )
    .await;

    let answered = events(
        &router,
        &signer,
        "PutEvents",
        &json!({ "Entries": [{
            "EventBusName": first,
            "Source": SOURCE,
            "DetailType": DETAIL_TYPE,
            "Resources": [bus_arn(first)],
            "Detail": json!({ "nonce": "forwarded" }).to_string(),
        }] }),
    )
    .await;
    assert_eq!(
        answered["FailedEntryCount"],
        json!(0),
        "the publication reported a failed entry: {answered}"
    );
    let event_id = answered["Entries"][0]["EventId"]
        .as_str()
        .unwrap_or_else(|| panic!("PutEvents minted no EventId: {answered}"))
        .to_string();

    // The two sinks that must receive are read until each holds its copy; once both
    // have, this publication's routing and delivery are done, so the third sink is
    // read as EMPTY rather than as not yet delivered to.
    let on_first = held_once(&router, &signer, &sinks[0].1, 1).await;
    let on_second = held_once(&router, &signer, &sinks[1].1, 1).await;
    let on_third = drained(&router, &signer, &sinks[2].1).await;

    assert_eq!(
        nonces(&on_first),
        vec!["forwarded".to_string()],
        "expected the publication to reach its own bus's sink, got {on_first:?}"
    );
    assert_eq!(
        nonces(&on_second),
        vec!["forwarded".to_string()],
        "expected the forward onto {second} to reach that bus's sink, got {on_second:?}"
    );
    assert!(
        on_third.is_empty(),
        "the copy on {second} arrived by a forward, so it is not forwarded on and {third} holds \
         nothing, got {on_third:?}"
    );
    // What crossed the link is the event that was published. The published values
    // are asserted on the direct delivery first, so the comparison that follows
    // cannot hold by both copies being silent about a member.
    let published: [(&str, Value); 4] = [
        ("source", json!(SOURCE)),
        ("detail-type", json!(DETAIL_TYPE)),
        ("detail", json!({ "nonce": "forwarded" })),
        ("resources", json!([bus_arn(first)])),
    ];
    for (member, value) in &published {
        assert_eq!(
            on_first[0][member], *value,
            "expected the direct delivery to carry the published {member} {value:?}, got {:?}",
            on_first[0][member]
        );
    }
    for member in [
        "source",
        "detail-type",
        "detail",
        "resources",
        "account",
        "region",
    ] {
        assert_eq!(
            on_second[0][member], on_first[0][member],
            "expected the forwarded copy to carry the published {member}, got {:?} against {:?}",
            on_second[0][member], on_first[0][member]
        );
    }
    assert!(
        on_second[0][REPLAY_NAME_FIELD].is_null(),
        "a forwarded event is not a replayed one, so it carries no {REPLAY_NAME_FIELD}, got {:?}",
        on_second[0]
    );
    assert_eq!(
        on_first[0]["id"].as_str().unwrap_or_default(),
        event_id,
        "expected the bus the event was published on to deliver it under the id PutEvents \
         answered, got {:?}",
        on_first[0]
    );
    let minted = on_second[0]["id"].as_str().unwrap_or_default();
    assert!(
        !minted.is_empty() && minted != event_id,
        "expected the copy that crossed the link to carry an id of its own, got {minted:?} for a \
         publication of {event_id:?}"
    );
}

/// RULE: a replay re-publishes each archived event its window selects exactly once,
/// stamped with the replay's name, and nothing outside that window.
#[test]
fn an_archive_replay_redelivers_its_window_once_on_the_assembled_router() {
    std::thread::Builder::new()
        .name("second-hand-replay".to_string())
        .stack_size(BOOT_STACK_SIZE)
        .spawn(|| {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_time()
                .build()
                .expect("build a current-thread runtime");
            runtime.block_on(drive_the_replay());
        })
        .expect("spawn the sized thread")
        .join()
        .expect("the suite thread runs to completion");
}

async fn drive_the_replay() {
    let (router, signer) = assembled();
    let bus = "replayed-bus";
    let archive = "replayed-archive";
    let replay = "replayed-window";
    events(&router, &signer, "CreateEventBus", &json!({ "Name": bus })).await;
    let (url, queue_arn) = given_queue(&router, &signer, &format!("{bus}-sink"), bus).await;
    given_rule(
        &router,
        &signer,
        bus,
        &format!("{bus}-sink"),
        json!([{ "Id": "sink", "Arn": queue_arn }]),
    )
    .await;
    // No `EventPattern`: "if you do not specify a pattern to filter events sent to
    // the archive, all events are sent to the archive".
    let created = events(
        &router,
        &signer,
        "CreateArchive",
        &json!({ "ArchiveName": archive, "EventSourceArn": bus_arn(bus) }),
    )
    .await;
    let archive_arn = created["ArchiveArn"]
        .as_str()
        .unwrap_or_else(|| panic!("CreateArchive answered no ArchiveArn: {created}"))
        .to_string();

    // Three events, two inside the window the replay asks for and one two hours
    // older: the anchor is read once so the window and the events are built from
    // the same instant.
    let anchor = ::aws_smithy_types::DateTime::from(SystemTime::now()).secs();
    let in_window = [("in-window-early", anchor - 3_600), ("in-window-late", anchor - 3_500)];
    let out_of_window = ("out-of-window", anchor - 7_200);
    let entries: Vec<Value> = in_window
        .iter()
        .chain(std::iter::once(&out_of_window))
        .map(|(nonce, at)| {
            json!({
                "EventBusName": bus,
                "Source": SOURCE,
                "DetailType": DETAIL_TYPE,
                "Time": at,
                "Detail": json!({ "nonce": nonce }).to_string(),
            })
        })
        .collect();
    let answered = events(&router, &signer, "PutEvents", &json!({ "Entries": entries })).await;
    assert_eq!(
        answered["FailedEntryCount"],
        json!(0),
        "the publication reported a failed entry: {answered}"
    );

    // The LIVE deliveries first: they carry no replay name, and they are taken off
    // the queue so what is read after the replay is the redelivery alone.
    let live = held_once(&router, &signer, &url, 3).await;
    let mut delivered_live = nonces(&live);
    delivered_live.sort();
    assert_eq!(
        delivered_live,
        vec![
            "in-window-early".to_string(),
            "in-window-late".to_string(),
            "out-of-window".to_string(),
        ],
        "expected every published event to be delivered live, got {delivered_live:?}"
    );
    for envelope in &live {
        assert!(
            envelope[REPLAY_NAME_FIELD].is_null(),
            "a live delivery carries no {REPLAY_NAME_FIELD}, got {envelope}"
        );
    }
    let counted = events(
        &router,
        &signer,
        "DescribeArchive",
        &json!({ "ArchiveName": archive }),
    )
    .await;
    assert_eq!(
        counted["EventCount"],
        json!(3),
        "expected the archive to hold the three published events, got {counted}"
    );
    assert!(
        counted["SizeBytes"].as_i64().unwrap_or_default() > 0,
        "expected the archive to report the bytes it captured, got {counted}"
    );

    let started = events(
        &router,
        &signer,
        "StartReplay",
        &json!({
            "ReplayName": replay,
            "EventSourceArn": archive_arn,
            "EventStartTime": anchor - 3_900,
            "EventEndTime": anchor - 3_300,
            "Destination": { "Arn": bus_arn(bus) },
        }),
    )
    .await;
    assert!(
        started["ReplayArn"]
            .as_str()
            .is_some_and(|arn| arn.ends_with(&format!(":replay/{replay}"))),
        "expected StartReplay to answer the replay's own ARN, got {started}"
    );

    // Exactly the two in-window events come back, each once and each stamped with
    // the replay's name. The replay's deliveries are made by the call that started
    // it, so once both have arrived the queue is read again and must hold nothing
    // further.
    let redelivered = held_once(&router, &signer, &url, 2).await;
    let mut names: Vec<String> = nonces(&redelivered);
    names.sort();
    assert_eq!(
        names,
        vec!["in-window-early".to_string(), "in-window-late".to_string()],
        "expected exactly the two in-window events to be redelivered, got {names:?}"
    );
    for envelope in &redelivered {
        assert_eq!(
            envelope[REPLAY_NAME_FIELD],
            json!(replay),
            "expected a redelivered envelope to carry the replay's name, got {envelope}"
        );
    }
    let again = drained(&router, &signer, &url).await;
    assert!(
        again.is_empty(),
        "expected each in-window event to be redelivered exactly once and the out-of-window one \
         never, got {:?} on a second read",
        nonces(&again)
    );
    // The archived detail is what came back, and the replayed events are not
    // archived again ("replayed events are not sent to an archive").
    let unique: BTreeSet<String> = names.into_iter().collect();
    assert_eq!(
        unique.len(),
        2,
        "expected two distinct redelivered events, got {unique:?}"
    );
    let recounted = events(
        &router,
        &signer,
        "DescribeArchive",
        &json!({ "ArchiveName": archive }),
    )
    .await;
    assert_eq!(
        recounted["EventCount"],
        json!(3),
        "expected the replayed events not to be archived again, got {recounted}"
    );

    // And the replay reaches its terminal state on its own, which is what
    // `DescribeReplay` is for.
    let deadline = Instant::now() + BUDGET;
    let settled = loop {
        let described = events(
            &router,
            &signer,
            "DescribeReplay",
            &json!({ "ReplayName": replay }),
        )
        .await;
        let state = described["State"].as_str().unwrap_or_default().to_string();
        if state == REPLAY_COMPLETED || Instant::now() >= deadline {
            break described;
        }
        tokio::time::sleep(LOOK_AGAIN).await;
    };
    assert_eq!(
        settled["State"],
        json!(REPLAY_COMPLETED),
        "expected the replay to reach {REPLAY_COMPLETED} on its own, got {settled}"
    );
    assert!(
        settled["ReplayEndTime"].as_f64().is_some(),
        "expected a completed replay to report when it ended, got {settled}"
    );
}
