// SPDX-License-Identifier: CC0-1.0

//! A CUSTOM event bus fanning one event space out to rules of four different
//! matcher families, each with its own Amazon SQS queue target, driven over the
//! WHOLE assembled emulator with request signatures verified.
//!
//! The RULE pinned here: **every ENABLED rule of a bus whose `EventPattern`
//! matches an accepted entry receives that entry at each of its targets, at
//! least once and in no guaranteed order — whatever matcher family the pattern
//! is written in, and whatever the other rules of the same bus select.** So a
//! bus carrying one rule per concern has every one of those concerns' queues
//! receiving traffic, and two rules written as complements of each other on the
//! same field (a value-prefix allow rule beside its `anything-but` complement)
//! PARTITION the event space: no entry on both, none on neither, and their union
//! exactly what a rule matching the whole space received. `PutEvents` itself
//! reports only acceptance — `FailedEntryCount` 0 and one `EventId` per accepted
//! entry — and nothing about a delivery, so a starved target is invisible to the
//! publisher and has to be read where a consumer reads it: on the queue.
//!
//! Sources: `PutEvents` ("you can batch multiple event entries into one
//! request"; `Entries` is modelled `@length` 1..10 and the output carries
//! `FailedEntryCount` with one `Entries` element per input entry, each with an
//! `EventId`), `PutTargets` ("for Lambda functions, Amazon SNS topics and Amazon
//! SQS queues, EventBridge relies on resource-based policies"), and — because
//! `PutRule$EventPattern` is an opaque string in the model (`@length` 0..4096,
//! which bounds its text and says nothing about its meaning) — the published
//! content-filtering semantics for the `prefix`, `numeric` and `anything-but`
//! comparisons and for a member's plain value list.
//!
//! What this suite adds to the crate-local suites of the events service
//! (`services/service-com-amazonaws-eventbridge-awsevents/tests/all/bulk_fan_out.rs`
//! pins the same partition over events and Amazon SQS mounted alone, with
//! authentication off): here the whole router is assembled, every call is SIGNED
//! and verified — including the `sqs:SendMessage` each delivery makes through the
//! emulator's own callback — the bus is named the way AWS's own bus-name
//! character set allows (a dotted name, which is also a field-path separator in
//! the pattern language), and each queue admits the send only under the
//! `aws:SourceArn` condition a subscriber of ONE bus scopes its policy by. It
//! also pins the GATE a client checks before it reads an absence as a filter
//! decision: that a single request carrying two complementary entries makes every
//! one of the four queues yield a message.
//!
//! Assembling the whole router costs stack (see `boot_serve.rs`), so each test
//! builds it — and drives its requests — on an explicitly sized thread. Nothing
//! here waits for a span: the one wait is a poll for the CONDITION under a
//! generous deadline, and nothing asserts how long anything took.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant, SystemTime};

use aws_credential_types::Credentials;
use aws_sigv4::http_request::{sign, SignableBody, SignableRequest, SigningSettings};
use aws_sigv4::sign::v4::SigningParams;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// Keep this at or above the size `boot_serve.rs` uses: the same assembly runs here.
const BOOT_STACK_SIZE: usize = 64 * 1024 * 1024;

/// The Region every call is signed for and addressed in.
const REGION: &str = "us-west-2";

/// The service principal EventBridge delivers to an SQS target as, which the
/// queue's own policy has to admit the send for.
const EVENTS_PRINCIPAL: &str = "events.amazonaws.com";

/// The `Source` and `DetailType` every entry below is published under. Dotted,
/// the way a client namespaces its own events.
const SOURCE: &str = "emulator.probe.fanout";
const DETAIL_TYPE: &str = "fanout.ordering";

/// The custom bus the rules live on. A dot is inside the character set an event
/// bus name may use, and it is also the separator of a field PATH in the pattern
/// language, so a bus named with one is worth driving.
const BUS: &str = "fanout.probe.bus";

/// The tenant value the `prefix` rule selects on, and which its `anything-but`
/// complement excludes.
const TENANT: &str = "t-000";

/// How many tenants the bulk workload cycles through, so the `prefix` rule
/// selects one in this many of its events and the complement the rest.
const TENANTS: usize = 20;

/// How many entries one `PutEvents` request carries: `Entries` is modelled
/// `@length` max 10.
const BATCH: usize = 10;

/// How many events the bulk workload publishes, and the `numeric` bound — half
/// of them — the second rule selects at or above.
const EVENTS: usize = 200;
const BOUND: usize = EVENTS / 2;

/// How long the warm-up gate polls for every queue to have yielded a message,
/// and how often it looks meanwhile. Generous: what is asserted is that each
/// queue receives at all, never how fast the host runs.
const CONFIRMATION_DEADLINE: Duration = Duration::from_secs(60);
const LOOK_INTERVAL: Duration = Duration::from_millis(50);

/// The four rules of the bus, each named for the matcher family its pattern is
/// written in.
const PREFIX_RULE: &str = "r-prefix";
const NUMERIC_RULE: &str = "r-numeric";
const EVERYTHING_RULE: &str = "r-detail-type";
const ANYTHING_BUT_RULE: &str = "r-anything-but";

/// The key pair this process publishes once request authentication is on, which
/// every call below is signed with.
struct Signer {
    key_id: String,
    secret: String,
}

impl Signer {
    /// Sign `request` for `signing_name` in [`REGION`], in the `Authorization`
    /// header an SDK request carries.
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
        for header in instructions.headers() {
            request.headers_mut().insert(
                http::HeaderName::from_bytes(header.0.as_bytes()).expect("a header name"),
                http::HeaderValue::from_str(header.1).expect("a header value"),
            );
        }
        request
    }
}

/// The assembled emulator, with request authentication ON — the configuration it
/// serves traffic in — and the keys every call below is signed with.
fn assembled() -> (MultiServiceRouter, Signer) {
    let engine = aws_emulator_router::new_engine();
    let mut router = aws_emulator_router::build_router(engine);
    router.set_request_authentication(true);
    let published = ::emulator_server::SigV4Authenticator::minted_credentials()
        .expect("turning authentication on publishes this process's keys");
    let signer = Signer {
        key_id: published.access_key_id.clone(),
        secret: published.secret_access_key.clone(),
    };
    (router, signer)
}

/// One SIGNED `X-Amz-Target` RPC call on the regional endpoint of
/// `signing_name`, which must answer 200; answers the parsed body.
async fn rpc(
    router: &MultiServiceRouter,
    signer: &Signer,
    case: &str,
    signing_name: &str,
    content_type: &str,
    target: &str,
    body: &Value,
) -> Value {
    let host = format!("{signing_name}.{REGION}.amazonaws.com");
    let built = http::Request::builder()
        .method("POST")
        .uri(format!("https://{host}/"))
        .header("host", &host)
        .header("content-type", content_type)
        .header("x-amz-target", target)
        .body(body.to_string().into_bytes())
        .expect("the test request is well formed");
    let signed = signer.sign(built, signing_name);
    let (parts, payload) = signed.into_parts();
    let request = http::Request::from_parts(parts, bytes::Bytes::from(payload));
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let answered: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {target}, got {status} with {answered}"
    );
    answered
}

/// One EventBridge call (`awsJson1_1`).
async fn events(
    router: &MultiServiceRouter,
    signer: &Signer,
    case: &str,
    operation: &str,
    body: &Value,
) -> Value {
    rpc(
        router,
        signer,
        case,
        "events",
        "application/x-amz-json-1.1",
        &format!("AWSEvents.{operation}"),
        body,
    )
    .await
}

/// One Amazon SQS call (`awsJson1_0`).
async fn sqs(
    router: &MultiServiceRouter,
    signer: &Signer,
    case: &str,
    operation: &str,
    body: &Value,
) -> Value {
    rpc(
        router,
        signer,
        case,
        "sqs",
        "application/x-amz-json-1.0",
        &format!("AmazonSQS.{operation}"),
        body,
    )
    .await
}

/// A queue a rule of [`BUS`] can target: its url and the ARN a target names it
/// by, carrying the policy a subscriber of ONE bus grants — this service's
/// principal allowed `sqs:SendMessage`, scoped by `aws:SourceArn` under
/// `ArnLike` to the rules of that bus.
async fn given_queue(
    router: &MultiServiceRouter,
    signer: &Signer,
    case: &str,
    name: &str,
) -> (String, String) {
    let created = sqs(
        router,
        signer,
        case,
        "CreateQueue",
        &json!({ "QueueName": name }),
    )
    .await;
    let url = created["QueueUrl"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a QueueUrl in {created}"))
        .to_string();
    let attributes = sqs(
        router,
        signer,
        case,
        "GetQueueAttributes",
        &json!({ "QueueUrl": &url, "AttributeNames": ["QueueArn"] }),
    )
    .await;
    let arn = attributes["Attributes"]["QueueArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a QueueArn in {attributes}"))
        .to_string();
    let policy = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Sid": "AllowEventBridgeDelivery",
            "Effect": "Allow",
            "Principal": { "Service": EVENTS_PRINCIPAL },
            "Action": "sqs:SendMessage",
            "Resource": &arn,
            "Condition": { "ArnLike": { "aws:SourceArn": format!(
                "arn:aws:events:{REGION}:{}:rule/{BUS}/*",
                engine::emulator_account_id()
            ) } },
        }],
    })
    .to_string();
    sqs(
        router,
        signer,
        case,
        "SetQueueAttributes",
        &json!({ "QueueUrl": &url, "Attributes": { "Policy": policy } }),
    )
    .await;
    (url, arn)
}

/// The four rules of [`BUS`], each ENABLED with the one queue target its matcher
/// family's consumer reads; answers each rule's name with its queue's url.
async fn given_the_bus(
    router: &MultiServiceRouter,
    signer: &Signer,
    case: &str,
) -> Vec<(&'static str, String)> {
    events(router, signer, case, "CreateEventBus", &json!({ "Name": BUS })).await;

    // Each row: the rule, and the pattern its consumer filters with. The four
    // matcher families a fan-out is partitioned by, written as the content
    // filtering reference writes them.
    let rows: [(&'static str, Value); 4] = [
        (
            PREFIX_RULE,
            json!({ "source": [SOURCE], "detail": { "tenant": [{ "prefix": TENANT }] } }),
        ),
        (
            NUMERIC_RULE,
            json!({ "source": [SOURCE], "detail": { "n": [{ "numeric": [">=", BOUND] }] } }),
        ),
        (
            EVERYTHING_RULE,
            json!({ "source": [SOURCE], "detail-type": [DETAIL_TYPE] }),
        ),
        (
            ANYTHING_BUT_RULE,
            json!({ "source": [SOURCE], "detail": { "tenant": [{ "anything-but": [TENANT] }] } }),
        ),
    ];

    let mut queues: Vec<(&'static str, String)> = Vec::new();
    for (rule, pattern) in rows {
        let (url, arn) = given_queue(router, signer, case, &format!("q{rule}")).await;
        events(
            router,
            signer,
            case,
            "PutRule",
            &json!({
                "Name": rule,
                "EventBusName": BUS,
                "EventPattern": pattern.to_string(),
                "State": "ENABLED",
            }),
        )
        .await;
        let targeted = events(
            router,
            signer,
            case,
            "PutTargets",
            &json!({
                "Rule": rule,
                "EventBusName": BUS,
                "Targets": [{ "Id": "q", "Arn": &arn }],
            }),
        )
        .await;
        assert_eq!(
            targeted["FailedEntryCount"],
            json!(0),
            "case {case:?}: the queue target of {rule} must be accepted, got {targeted}"
        );
        queues.push((rule, url));
    }
    queues
}

/// Publish `details` onto [`BUS`] in requests of [`BATCH`] entries, requiring
/// `FailedEntryCount` 0 and one `EventId` per entry; answers the ids minted.
async fn published(
    router: &MultiServiceRouter,
    signer: &Signer,
    case: &str,
    details: &[Value],
) -> Vec<String> {
    let mut minted: Vec<String> = Vec::new();
    for (chunk, group) in details.chunks(BATCH).enumerate() {
        let entries: Vec<Value> = group
            .iter()
            .map(|detail| {
                json!({
                    "Source": SOURCE,
                    "DetailType": DETAIL_TYPE,
                    "EventBusName": BUS,
                    "Detail": detail.to_string(),
                })
            })
            .collect();
        let answered = events(
            router,
            signer,
            case,
            "PutEvents",
            &json!({ "Entries": entries }),
        )
        .await;
        assert_eq!(
            answered["FailedEntryCount"],
            json!(0),
            "case {case:?}: batch {chunk} reported a failed entry: {answered}"
        );
        let reported = answered["Entries"].as_array().cloned().unwrap_or_default();
        assert_eq!(
            reported.len(),
            group.len(),
            "case {case:?}: batch {chunk} must report one entry per accepted entry, got {answered}"
        );
        for entry in reported {
            let id = entry["EventId"]
                .as_str()
                .unwrap_or_else(|| {
                    panic!("case {case:?}: batch {chunk} reported no EventId in {entry}")
                })
                .to_string();
            minted.push(id);
        }
    }
    minted
}

/// Everything waiting on the queue at `url`, received ten at a time and deleted
/// as it is read, as the `detail` of each delivered envelope.
async fn drained(
    router: &MultiServiceRouter,
    signer: &Signer,
    case: &str,
    url: &str,
) -> Vec<Value> {
    let mut held: Vec<Value> = Vec::new();
    loop {
        let received = sqs(
            router,
            signer,
            case,
            "ReceiveMessage",
            &json!({ "QueueUrl": url, "MaxNumberOfMessages": 10 }),
        )
        .await;
        let messages = received["Messages"].as_array().cloned().unwrap_or_default();
        if messages.is_empty() {
            return held;
        }
        for message in &messages {
            let text = message["Body"].as_str().unwrap_or_default();
            let envelope: Value = serde_json::from_str(text).unwrap_or_else(|error| {
                panic!("case {case:?}: a delivered body is not JSON ({error}): {text}")
            });
            assert_eq!(
                envelope["source"],
                json!(SOURCE),
                "case {case:?}: every delivery must carry the published source, got {envelope}"
            );
            held.push(envelope["detail"].clone());
            let handle = message["ReceiptHandle"].as_str().unwrap_or_default();
            sqs(
                router,
                signer,
                case,
                "DeleteMessage",
                &json!({ "QueueUrl": url, "ReceiptHandle": handle }),
            )
            .await;
        }
    }
}

/// The `marker` member of each delivered detail, as a set.
fn markers(case: &str, delivered: &[Value]) -> BTreeSet<String> {
    delivered
        .iter()
        .map(|detail| {
            detail["marker"]
                .as_str()
                .unwrap_or_else(|| {
                    panic!("case {case:?}: a delivered detail names no marker: {detail}")
                })
                .to_string()
        })
        .collect()
}

/// RULE: a rule of a bus receives exactly the entries its matcher family
/// selects, whatever the SHAPE of the leaf its pattern reads — so one publication
/// reaches every one of the bus's rules its patterns admit and no other.
#[test]
fn each_matcher_family_receives_exactly_the_leaf_shapes_its_pattern_selects() {
    std::thread::Builder::new()
        .name("fan-out-leaf-shapes".to_string())
        .stack_size(BOOT_STACK_SIZE)
        .spawn(|| {
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .expect("a multi-thread runtime");
            runtime.block_on(leaf_shapes());
        })
        .expect("spawn the sized thread")
        .join()
        .expect("the suite thread runs to completion");
}

/// The rows of [`each_matcher_family_receives_exactly_the_leaf_shapes_its_pattern_selects`]:
/// one published entry each, spanning what the three comparison families
/// generalise over — the TYPE of the leaf (string, number, numeral written as a
/// string), its FORM (a scalar and an array element), its CASE, its PRESENCE, and
/// where it sits against the numeric bound.
///
/// Sources for each expectation: `prefix` compares the leading characters of a
/// STRING leaf, so it is case-sensitive and holds for any longer value carrying
/// the operand; `numeric` compares NUMBERS, so a numeral written as a string is
/// not a number it compares and `>=` admits the bound itself; `anything-but`
/// excludes the listed value and admits every other value of the field,
/// including one that merely carries the excluded value as a prefix; a term over
/// a field the event does not carry holds for none of the three; and a pattern
/// naming only `source` and `detail-type` selects every event of that pair.
fn leaf_rows() -> Vec<(&'static str, Value, Vec<&'static str>)> {
    // The bound as a FRACTION, so one row writes the number the pattern compares
    // against the way a publisher may write it rather than as an integer.
    #[allow(clippy::cast_precision_loss)]
    let fraction = BOUND as f64;
    ::std::vec![
        (
            "the tenant at the prefix, n above the bound",
            json!({ "tenant": TENANT, "n": EVENTS - 1 }),
            ::std::vec![PREFIX_RULE, NUMERIC_RULE, EVERYTHING_RULE],
        ),
        (
            "a tenant outside the prefix, n above the bound",
            json!({ "tenant": "t-001", "n": EVENTS - 1 }),
            ::std::vec![NUMERIC_RULE, EVERYTHING_RULE, ANYTHING_BUT_RULE],
        ),
        (
            "a longer tenant that still carries the prefix",
            json!({ "tenant": format!("{TENANT}1"), "n": 0 }),
            ::std::vec![PREFIX_RULE, EVERYTHING_RULE, ANYTHING_BUT_RULE],
        ),
        (
            "the tenant as an element of an array leaf",
            json!({ "tenant": ["t-005", "t-006"], "n": BOUND }),
            ::std::vec![NUMERIC_RULE, EVERYTHING_RULE, ANYTHING_BUT_RULE],
        ),
        (
            "n written as a string rather than a number",
            json!({ "tenant": TENANT, "n": (EVENTS - 1).to_string() }),
            ::std::vec![PREFIX_RULE, EVERYTHING_RULE],
        ),
        (
            "n written as a fraction exactly at the bound",
            json!({ "tenant": "t-002", "n": fraction }),
            ::std::vec![NUMERIC_RULE, EVERYTHING_RULE, ANYTHING_BUT_RULE],
        ),
        (
            "n one below the bound",
            json!({ "tenant": "t-002", "n": BOUND - 1 }),
            ::std::vec![EVERYTHING_RULE, ANYTHING_BUT_RULE],
        ),
        (
            "an entry carrying no n at all",
            json!({ "tenant": TENANT }),
            ::std::vec![PREFIX_RULE, EVERYTHING_RULE],
        ),
        (
            "the tenant in upper case",
            json!({ "tenant": TENANT.to_uppercase(), "n": EVENTS - 1 }),
            ::std::vec![NUMERIC_RULE, EVERYTHING_RULE, ANYTHING_BUT_RULE],
        ),
        (
            "an entry carrying no tenant at all",
            json!({ "n": EVENTS - 1 }),
            ::std::vec![NUMERIC_RULE, EVERYTHING_RULE],
        ),
    ]
}

/// Publish every row of [`leaf_rows`] onto the bus and read each rule's queue.
async fn leaf_shapes() {
    let case = "leaf shapes across the four matcher families";
    let (router, signer) = assembled();
    let queues = given_the_bus(&router, &signer, case).await;

    let rows = leaf_rows();
    let details: Vec<Value> = rows
        .iter()
        .enumerate()
        .map(|(index, (_, detail, _))| {
            let mut detail = detail.clone();
            detail["marker"] = json!(format!("row-{index:02}"));
            detail
        })
        .collect();
    let minted = published(&router, &signer, case, &details).await;
    assert_eq!(
        minted.len(),
        rows.len(),
        "case {case:?}: expected one EventId per accepted entry, got {}",
        minted.len()
    );

    for (rule, url) in &queues {
        let expected: BTreeSet<String> = rows
            .iter()
            .enumerate()
            .filter(|(_, (_, _, matching))| matching.contains(rule))
            .map(|(index, _)| format!("row-{index:02}"))
            .collect();
        let delivered = drained(&router, &signer, case, url).await;
        let arrived = markers(case, &delivered);
        // Which ROW each marker is, so a failure names the shape rather than an
        // opaque index.
        let named = |set: &BTreeSet<String>| -> Vec<String> {
            set.iter()
                .map(|marker| {
                    let index: usize = marker
                        .strip_prefix("row-")
                        .and_then(|digits| digits.parse().ok())
                        .unwrap_or_default();
                    format!(
                        "{marker} ({})",
                        rows.get(index).map_or("unknown row", |(name, _, _)| *name)
                    )
                })
                .collect()
        };
        assert_eq!(
            arrived,
            expected,
            "case {case:?}: rule {rule} must receive exactly the rows its pattern selects; \
             expected {:?}, got {:?}",
            named(&expected),
            named(&arrived)
        );
    }
}

/// RULE: a bulk publication onto a custom bus reaches the queue target of every
/// rule whose pattern matches, and complementary rules partition the event space.
#[test]
fn a_bulk_publication_partitions_the_event_space_across_the_buss_rules() {
    std::thread::Builder::new()
        .name("fan-out-bulk-partition".to_string())
        .stack_size(BOOT_STACK_SIZE)
        .spawn(|| {
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .expect("a multi-thread runtime");
            runtime.block_on(bulk_partition());
        })
        .expect("spawn the sized thread")
        .join()
        .expect("the suite thread runs to completion");
}

/// One rule of the bus, with the predicate deciding which published index its
/// pattern selects.
type Selector = (&'static str, fn(usize) -> bool);

/// The warm-up gate and then the partition.
async fn bulk_partition() {
    let case = "a bulk fan-out over four complementary rules";
    let (router, signer) = assembled();
    let queues = given_the_bus(&router, &signer, case).await;

    // THE GATE a client checks before it reads an absence as a filter decision:
    // ONE request carrying two entries that are complements of each other on the
    // tenant field — no single event can reach the prefix rule and its
    // anything-but complement — makes every one of the four queues yield a
    // message. Polled for the CONDITION under a generous deadline, and what is
    // read is deleted, so the queues are empty when the workload starts.
    let warm_up: [Value; 2] = [
        json!({ "tenant": TENANT, "n": EVENTS - 1, "marker": "warm-up-at-the-prefix" }),
        json!({ "tenant": "t-001", "n": EVENTS - 1, "marker": "warm-up-outside-it" }),
    ];
    published(&router, &signer, case, &warm_up).await;
    let mut confirmed: BTreeMap<&str, usize> =
        queues.iter().map(|(rule, _)| (*rule, 0)).collect();
    let watching = Instant::now();
    while confirmed.values().any(|held| *held == 0) {
        for (rule, url) in &queues {
            let held = drained(&router, &signer, case, url).await.len();
            if let Some(counted) = confirmed.get_mut(rule) {
                *counted += held;
            }
        }
        if confirmed.values().any(|held| *held == 0) {
            assert!(
                watching.elapsed() < CONFIRMATION_DEADLINE,
                "case {case:?}: every rule's queue must receive at least one warm-up message, \
                 got {confirmed:?}"
            );
            tokio::time::sleep(LOOK_INTERVAL).await;
        }
    }

    // The workload: `EVENTS` entries over `TENANTS` tenants, in requests of
    // `BATCH`. Each entry carries its own index, as the tenant the prefix rules
    // read, as the number the numeric rule compares, and as the marker a
    // delivery is identified by.
    let details: Vec<Value> = (0..EVENTS)
        .map(|index| {
            json!({
                "tenant": format!("t-{:03}", index % TENANTS),
                "n": index,
                "marker": format!("e-{index:04}"),
            })
        })
        .collect();
    let minted = published(&router, &signer, case, &details).await;
    let distinct: BTreeSet<&String> = minted.iter().collect();
    assert_eq!(
        distinct.len(),
        EVENTS,
        "case {case:?}: expected one distinct EventId per accepted entry, got {} of {EVENTS}",
        distinct.len()
    );

    // Each row: the rule, and which published index its pattern selects.
    let selects: [Selector; 4] = [
        (PREFIX_RULE, |index| index % TENANTS == 0),
        (NUMERIC_RULE, |index| index >= BOUND),
        (EVERYTHING_RULE, |_| true),
        (ANYTHING_BUT_RULE, |index| index % TENANTS != 0),
    ];
    let mut received: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
    for (rule, url) in &queues {
        let expected: BTreeSet<String> = (0..EVENTS)
            .filter(|index| {
                selects
                    .iter()
                    .find(|(named, _)| named == rule)
                    .is_some_and(|(_, selects)| selects(*index))
            })
            .map(|index| format!("e-{index:04}"))
            .collect();
        let delivered = drained(&router, &signer, case, url).await;
        let arrived = markers(case, &delivered);
        // At least once: a duplicate is legal, a drop is not, so the SUPPORT is
        // compared and the message count may only exceed it.
        assert!(
            delivered.len() >= arrived.len(),
            "case {case:?}: rule {rule} received {} messages carrying {} distinct events",
            delivered.len(),
            arrived.len()
        );
        let missing: Vec<&String> = expected.difference(&arrived).collect();
        let foreign: Vec<&String> = arrived.difference(&expected).collect();
        assert!(
            missing.is_empty() && foreign.is_empty(),
            "case {case:?}: rule {rule} must receive exactly the {} events its pattern \
             selects; {} missing {missing:?}, {} foreign {foreign:?}",
            expected.len(),
            missing.len(),
            foreign.len()
        );
        received.insert(*rule, arrived);
    }

    // The complementary pair partitions what the match-everything rule received.
    let set = |rule: &str| -> BTreeSet<String> {
        received
            .get(rule)
            .cloned()
            .unwrap_or_else(|| panic!("case {case:?}: the suite drained a queue for {rule}"))
    };
    let (prefix, anything_but, everything) = (
        set(PREFIX_RULE),
        set(ANYTHING_BUT_RULE),
        set(EVERYTHING_RULE),
    );
    let shared: Vec<&String> = prefix.intersection(&anything_but).collect();
    assert!(
        shared.is_empty(),
        "case {case:?}: the prefix rule and its anything-but complement must share no event, \
         they share {shared:?}"
    );
    let together: BTreeSet<String> = prefix.union(&anything_but).cloned().collect();
    assert_eq!(
        together,
        everything,
        "case {case:?}: the two complements together must cover exactly what the \
         match-everything rule received ({} events), got {}",
        everything.len(),
        together.len()
    );
}
