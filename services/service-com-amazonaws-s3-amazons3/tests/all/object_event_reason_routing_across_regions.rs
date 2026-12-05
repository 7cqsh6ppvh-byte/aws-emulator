// SPDX-License-Identifier: CC0-1.0

//! The two creation paths of one EventBridge-enabled bucket, routed by the reason their
//! envelopes carry, in the REGION THE BUCKET LIVES IN.
//!
//! The rule under test: **a bucket whose notification configuration carries an
//! `EventBridgeConfiguration` ("Enables delivery of events to Amazon EventBridge",
//! `smithy_query(query="shape",shape="NotificationConfiguration")`) publishes every object
//! creation onto the default event bus OF THE BUCKET'S OWN REGION — the Region the create's
//! `CreateBucketConfiguration.LocationConstraint` named, or the one an absent constraint stands
//! for — as `source` `aws.s3` / `detail-type` `Object Created`, stating that Region in the
//! envelope's own `region` and naming the API THAT CREATED THE OBJECT in `detail.reason`
//! (`PutObject` for a `PUT`, `POST Object` for a browser form upload; Amazon S3 User Guide,
//! *Using EventBridge*, and Amazon S3 API Reference, *POST Object*). So a reason-scoped rule on
//! that Region's bus receives that creation path's envelopes, the rule pinning the other reason
//! receives none of them, and the same rule on ANOTHER Region's bus receives nothing at all.**
//!
//! The rows are what the rule generalises over — HOW the create names the Region the bucket
//! lives in, and so which Region's bus its creations are published onto: the Region an absent
//! constraint stands for, a Region the constraint names itself, and the Region the legacy `EU`
//! alias names (the values are `BucketLocationConstraint`'s own,
//! `smithy_query(query="shape",shape="BucketLocationConstraint")`, whose enum publishes `EU`
//! beside every Region code; the last two rows are entries no report of this rule cited). Each
//! row drives BOTH creation paths of one bucket, with the form upload submitted under a `policy`
//! signed for that same Region, and each row carries its own sentinel: the same reason-scoped
//! rule and queue on ANOTHER Region's bus, which stays empty however many objects the bucket's
//! own Region reports.
//!
//! Every wait here is on the MESSAGE — ONE `ReceiveMessage` long poll, the wait a consumer of a
//! notification queue makes, which "returns sooner than `WaitTimeSeconds`" once the delivery has
//! been made ([`WAIT_TIME_SECONDS`]) — and every "nothing arrived" read is a short poll taken at
//! the instant the sibling queue has already been handed its own envelope, so an empty answer is
//! a routing decision and not a race.

use serde_json::{json, Value};

use super::object_event_dual_destinations::signing_dates;
use super::object_event_notifications::{request_key, Answer, Emulator, XMLNS};
use super::post_object_form_upload::{form_document, form_media_type};

/// The `source` and `detail-type` Amazon S3 publishes an object creation under, and the `reason`
/// each creating API stamps on it — spelled out here rather than imported, so a wrong constant in
/// the implementation cannot make this suite pass.
const S3_SOURCE: &str = "aws.s3";
const OBJECT_CREATED: &str = "Object Created";
const PUT_REASON: &str = "PutObject";
const POST_REASON: &str = "POST Object";

/// The bus an Amazon Web Services service's own events go to.
const DEFAULT_BUS: &str = "default";

/// The service principal EventBridge hands a queue target over as, which is what the queue's own
/// resource policy admits ("for Amazon SQS queues, EventBridge relies on resource-based
/// policies", `PutTargets`).
const EVENTS_PRINCIPAL: &str = "events.amazonaws.com";

/// How long ONE long poll waits for a delivery, in seconds — "the duration (in seconds) for which
/// the call waits for a message to arrive in the queue before returning. If a message is
/// available, the call returns sooner than `WaitTimeSeconds`"
/// (`ReceiveMessageRequest$WaitTimeSeconds`). The maximum that member publishes, so a loaded host
/// spends none of it: a delivery that has been made ends the poll at once, and only a delivery
/// never made spends the whole span.
const WAIT_TIME_SECONDS: u64 = 20;

/// The wait a look that is NOT waiting for anything makes: a read of what is on the queue at this
/// instant, which is the short poll `WaitTimeSeconds` 0 asks for.
const NO_WAIT: u64 = 0;

/// The three depth attributes a client reads a drained queue's emptiness off.
const DEPTH_ATTRIBUTES: [&str; 3] = [
    "ApproximateNumberOfMessages",
    "ApproximateNumberOfMessagesNotVisible",
    "ApproximateNumberOfMessagesDelayed",
];

/// The bytes every creation below stores, and the name a browser states for the attached file.
const BODY: &[u8] = b"browser,form,upload\n1,2,3\n";
const FILE_NAME: &str = "quarterly.csv";

/// The bounds the signed policy states for the file, the smallest being a byte — the form of
/// `content-length-range` a client writes when it means "not empty".
const SMALLEST_UPLOAD: usize = 1;
const LARGEST_UPLOAD: usize = 65_536;

/// One row: how the create names the Region the bucket lives in.
struct Row {
    case: &'static str,
    /// The Region the bucket lives in, which is the Region every call of this row is made in.
    region: &'static str,
    /// The `LocationConstraint` the create names, or `None` for the create that names none.
    constraint: Option<&'static str>,
    /// The OTHER Region whose bus carries the same reason-scoped rule, which stays empty.
    elsewhere: &'static str,
    /// What this row names its bucket, queues and rules by.
    slug: &'static str,
}

/// One RPC call made in `region`, which must answer 200.
async fn rpc(
    emulator: &Emulator,
    region: &str,
    case: &str,
    signing_name: &str,
    target: &str,
    json_version: &str,
    body: &Value,
) -> Value {
    let content_type = format!("application/x-amz-json-{json_version}");
    let answer = emulator
        .send_in_region(
            region,
            signing_name,
            "POST",
            "/",
            &[
                ("content-type", content_type.as_str()),
                ("x-amz-target", target),
            ],
            body.to_string().into_bytes(),
        )
        .await;
    assert_eq!(
        answer.status,
        200,
        "case {case:?}: {target} in {region} must answer 200, got {} with {}",
        answer.status,
        answer.text()
    );
    serde_json::from_slice(answer.bytes()).unwrap_or(Value::Null)
}

/// One Amazon SQS call (`awsJson1_0`) in `region`.
async fn sqs(emulator: &Emulator, region: &str, case: &str, operation: &str, body: &Value) -> Value {
    rpc(
        emulator,
        region,
        case,
        "sqs",
        &format!("AmazonSQS.{operation}"),
        "1.0",
        body,
    )
    .await
}

/// One EventBridge call (`awsJson1_1`) in `region`.
async fn events(
    emulator: &Emulator,
    region: &str,
    case: &str,
    operation: &str,
    body: &Value,
) -> Value {
    rpc(
        emulator,
        region,
        case,
        "events",
        &format!("AWSEvents.{operation}"),
        "1.1",
        body,
    )
    .await
}

/// A queue of `region` called `name` whose resource policy admits the deliveries of every rule of
/// that Region, answered as its url and the ARN a rule names it by.
///
/// The grant is the one a client writes for a rule target: `sqs:SendMessage` to
/// [`EVENTS_PRINCIPAL`], scoped by `aws:SourceArn` under `ArnLike` to the rules of this account
/// and Region ("ArnEquals, ArnLike: case-sensitive matching of the ARN", IAM's condition
/// operators), so what admits the delivery names the Region the delivering rule is on.
async fn queue(emulator: &Emulator, region: &str, case: &str, name: &str) -> (String, String) {
    let created = sqs(
        emulator,
        region,
        case,
        "CreateQueue",
        &json!({ "QueueName": name }),
    )
    .await;
    let url = created["QueueUrl"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: {name} reports no url, got {created}"))
        .to_string();
    let read = sqs(
        emulator,
        region,
        case,
        "GetQueueAttributes",
        &json!({ "QueueUrl": &url, "AttributeNames": ["QueueArn"] }),
    )
    .await;
    let arn = read["Attributes"]["QueueArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: {name} reports no ARN, got {read}"))
        .to_string();
    let policy = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": EVENTS_PRINCIPAL },
            "Action": "sqs:SendMessage",
            "Resource": &arn,
            "Condition": { "ArnLike": { "aws:SourceArn": format!(
                "arn:*:events:{region}:{}:rule/*",
                ::engine::EMULATOR_ACCOUNT_ID
            ) } },
        }],
    })
    .to_string();
    sqs(
        emulator,
        region,
        case,
        "SetQueueAttributes",
        &json!({ "QueueUrl": &url, "Attributes": { "Policy": policy } }),
    )
    .await;
    (url, arn)
}

/// An ENABLED rule on the default bus OF `region`, matching `bucket`'s `Object Created` events
/// whose `detail.reason` is `reason`, delivering to the queue `queue_arn`.
async fn reason_scoped_rule(
    emulator: &Emulator,
    region: &str,
    case: &str,
    name: &str,
    bucket: &str,
    reason: &str,
    queue_arn: &str,
) {
    events(
        emulator,
        region,
        case,
        "PutRule",
        &json!({
            "Name": name,
            "EventBusName": DEFAULT_BUS,
            "State": "ENABLED",
            "EventPattern": json!({
                "source": [S3_SOURCE],
                "detail-type": [OBJECT_CREATED],
                "detail": { "bucket": { "name": [bucket] }, "reason": [reason] },
            })
            .to_string(),
        }),
    )
    .await;
    let targeted = events(
        emulator,
        region,
        case,
        "PutTargets",
        &json!({
            "Rule": name,
            "EventBusName": DEFAULT_BUS,
            "Targets": [{ "Id": "the-queue", "Arn": queue_arn }],
        }),
    )
    .await;
    assert_eq!(
        targeted["FailedEntryCount"],
        json!(0),
        "case {case:?}: every target of {name:?} must be accepted, got {targeted}"
    );
}

/// Everything on the queue at `url` right now, each parsed as the JSON it carries and DELETED —
/// so a later look finds only later deliveries and a drained queue really reports no depth.
///
/// `wait` is the poll's own `WaitTimeSeconds`: [`WAIT_TIME_SECONDS`] where a delivery is being
/// waited for, [`NO_WAIT`] where the look is a read of this instant.
async fn drain(emulator: &Emulator, region: &str, case: &str, url: &str, wait: u64) -> Vec<Value> {
    let received = sqs(
        emulator,
        region,
        case,
        "ReceiveMessage",
        &json!({ "QueueUrl": url, "MaxNumberOfMessages": 10, "WaitTimeSeconds": wait }),
    )
    .await;
    let mut arrived = Vec::new();
    for message in received["Messages"].as_array().cloned().unwrap_or_default() {
        sqs(
            emulator,
            region,
            case,
            "DeleteMessage",
            &json!({
                "QueueUrl": url,
                "ReceiptHandle": message["ReceiptHandle"].as_str().unwrap_or_default(),
            }),
        )
        .await;
        arrived.push(
            serde_json::from_str(message["Body"].as_str().unwrap_or_default())
                .unwrap_or(Value::Null),
        );
    }
    arrived
}

/// What ONE long poll of `url` is handed, which must include the envelope of the object `key`.
async fn awaited(emulator: &Emulator, region: &str, case: &str, url: &str, key: &str) -> Vec<Value> {
    let arrived = drain(emulator, region, case, url, WAIT_TIME_SECONDS).await;
    assert!(
        arrived
            .iter()
            .any(|envelope| envelope.pointer("/detail/object/key") == Some(&json!(key))),
        "case {case:?}: one long poll of {url} must be handed the {OBJECT_CREATED:?} envelope \
         naming {key:?}, got {arrived:?}"
    );
    arrived
}

/// Assert that `arrived` is exactly one envelope, published for `bucket` in `region` by the API
/// whose reason is `reason`, naming the object `key`.
fn assert_envelope(
    case: &str,
    arrived: &[Value],
    region: &str,
    bucket: &str,
    key: &str,
    reason: &str,
) {
    assert_eq!(
        arrived.len(),
        1,
        "case {case:?}: one creation owes exactly one envelope, got {arrived:?}"
    );
    for (pointer, expected) in [
        ("/source", json!(S3_SOURCE)),
        ("/detail-type", json!(OBJECT_CREATED)),
        ("/region", json!(region)),
        ("/detail/reason", json!(reason)),
        ("/detail/bucket/name", json!(bucket)),
        ("/detail/object/key", json!(key)),
    ] {
        let actual = arrived[0].pointer(pointer).cloned().unwrap_or(Value::Null);
        assert_eq!(
            actual, expected,
            "case {case:?}: expected {pointer} of the {reason:?} envelope to be {expected}, got \
             {actual} in {}",
            arrived[0]
        );
    }
}

/// Assert that the queue at `url` was handed NOTHING, read at this instant.
async fn assert_nothing_arrived(
    emulator: &Emulator,
    region: &str,
    case: &str,
    url: &str,
    withheld_from: &str,
) {
    let arrived = drain(emulator, region, case, url, NO_WAIT).await;
    assert!(
        arrived.is_empty(),
        "case {case:?}: {withheld_from} must be handed nothing, got {arrived:?}"
    );
}

/// Assert that the queue at `url` holds, hides and delays nothing at all.
async fn assert_empty_depth(emulator: &Emulator, region: &str, case: &str, url: &str) {
    let read = sqs(
        emulator,
        region,
        case,
        "GetQueueAttributes",
        &json!({ "QueueUrl": url, "AttributeNames": DEPTH_ATTRIBUTES }),
    )
    .await;
    for attribute in DEPTH_ATTRIBUTES {
        let actual = read.pointer(&format!("/Attributes/{attribute}")).cloned();
        assert_eq!(
            actual,
            Some(json!("0")),
            "case {case:?}: a drained queue must report {attribute} as 0 on {url}, got {actual:?} \
             in {read}"
        );
    }
}

/// `PUT /<bucket>` in `region`, naming `constraint` when the row's create names one.
async fn create_bucket(
    emulator: &Emulator,
    region: &str,
    case: &str,
    bucket: &str,
    constraint: Option<&str>,
) {
    let document = constraint.map_or_else(String::new, |constraint| {
        format!(
            "<CreateBucketConfiguration xmlns=\"{XMLNS}\">\
             <LocationConstraint>{constraint}</LocationConstraint>\
             </CreateBucketConfiguration>"
        )
    });
    let answer = emulator
        .send_in_region(
            region,
            "s3",
            "PUT",
            &format!("/{bucket}"),
            &[("content-type", "application/xml")],
            document.into_bytes(),
        )
        .await;
    assert_eq!(
        answer.status,
        200,
        "case {case:?}: creating {bucket} in {region} must succeed, got {} with {}",
        answer.status,
        answer.text()
    );
}

/// `PUT /<bucket>?notification` with the EventBridge container, read back through the `GET`: the
/// container's presence IS the state, so the read-back has to report it.
async fn enable_event_bridge(emulator: &Emulator, region: &str, case: &str, bucket: &str) {
    let configured = emulator
        .send_in_region(
            region,
            "s3",
            "PUT",
            &format!("/{bucket}?notification"),
            &[("content-type", "application/xml")],
            format!(
                "<NotificationConfiguration xmlns=\"{XMLNS}\">\
                 <EventBridgeConfiguration></EventBridgeConfiguration>\
                 </NotificationConfiguration>"
            )
            .into_bytes(),
        )
        .await;
    assert_eq!(
        configured.status,
        200,
        "case {case:?}: enabling EventBridge delivery must succeed, got {} with {}",
        configured.status,
        configured.text()
    );
    let read = emulator
        .send_in_region(
            region,
            "s3",
            "GET",
            &format!("/{bucket}?notification"),
            &[],
            Vec::new(),
        )
        .await;
    let reported = read.text();
    assert_eq!(
        read.status, 200,
        "case {case:?}: reading the configuration back must succeed, got {} with {reported}",
        read.status
    );
    assert!(
        reported.contains("<EventBridgeConfiguration"),
        "case {case:?}: the read-back must report EventBridgeConfiguration, got {reported}"
    );
}

/// `PUT /<bucket>/<key>` in `region` — the creation whose reason is `PutObject`.
async fn put_object(emulator: &Emulator, region: &str, case: &str, bucket: &str, key: &str) {
    let answer = emulator
        .send_in_region(
            region,
            "s3",
            "PUT",
            &format!("/{bucket}/{}", request_key(key)),
            &[("content-type", "text/csv")],
            BODY.to_vec(),
        )
        .await;
    assert_eq!(
        answer.status,
        200,
        "case {case:?}: writing {key:?} must succeed, got {} with {}",
        answer.status,
        answer.text()
    );
}

/// `POST /<bucket>/` in `region` — the browser form upload whose reason is `POST Object`, carrying
/// the `policy` that authorizes it and the SIGNATURE this process's published credential produces
/// over that policy for THIS ROW'S Region.
///
/// The object it stored is read back through `HEAD`, whose `Content-Length` must be the posted
/// length, so the envelope asserted afterwards is about an object that is really there.
async fn post_object(emulator: &Emulator, region: &str, case: &str, bucket: &str, key: &str) {
    use ::base64::Engine;

    let published =
        ::emulator_server::request_authentication::SigV4Authenticator::for_this_process();
    let signed_at = ::std::time::SystemTime::now();
    let (day, instant) = signing_dates(signed_at);
    let credential = format!("{}/{day}/{region}/s3/aws4_request", published.access_key_id);
    let prefix = key.split_once('/').map_or(key, |(head, _)| head).to_string();
    let policy = json!({
        // Far enough ahead that no run of this suite reaches it.
        "expiration": "2999-01-01T00:00:00Z",
        "conditions": [
            { "bucket": bucket },
            ["starts-with", "$key", format!("{prefix}/")],
            { "success_action_status": "201" },
            { "x-amz-algorithm": "AWS4-HMAC-SHA256" },
            { "x-amz-credential": &credential },
            { "x-amz-date": &instant },
            ["content-length-range", SMALLEST_UPLOAD, LARGEST_UPLOAD],
        ],
    });
    let encoded = ::base64::engine::general_purpose::STANDARD.encode(policy.to_string());
    // `HMAC-SHA256(derived signing key, base64-encoded policy)`, with the key derived from the
    // date, the REGION and the service the form's own `x-amz-credential` names (Amazon S3 API
    // Reference, *Authenticating requests: browser-based uploads using POST*). The derivation is
    // the SDK signer's own, so this suite carries no key schedule of its own — and it is taken
    // for the row's Region, which is the Region the credential scope above names.
    let signing_key = ::aws_sigv4::sign::v4::generate_signing_key(
        &published.secret_access_key,
        signed_at,
        region,
        "s3",
    );
    let signature = ::aws_sigv4::sign::v4::calculate_signature(signing_key, encoded.as_bytes());
    let media_type = form_media_type();
    let answer = emulator
        .send_in_region(
            region,
            "s3",
            "POST",
            &format!("/{bucket}/"),
            &[("content-type", media_type.as_str())],
            // The field order a browser submits: the policy fields, then the key, then the file.
            form_document(
                &[
                    ("policy", encoded.as_str()),
                    ("x-amz-algorithm", "AWS4-HMAC-SHA256"),
                    ("x-amz-credential", credential.as_str()),
                    ("x-amz-date", instant.as_str()),
                    ("x-amz-signature", signature.as_str()),
                    ("success_action_status", "201"),
                    ("key", key),
                ],
                Some((FILE_NAME, BODY, Some("text/csv"))),
            ),
        )
        .await;
    assert_eq!(
        answer.status,
        201,
        "case {case:?}: the form upload of {key:?} must answer the status the form asked for, got \
         {} with {}",
        answer.status,
        answer.text()
    );
    let head: Answer = emulator
        .send_in_region(
            region,
            "s3",
            "HEAD",
            &format!("/{bucket}/{}", request_key(key)),
            &[],
            Vec::new(),
        )
        .await;
    assert_eq!(
        head.status, 200,
        "case {case:?}: the posted object {key:?} must be readable, got {}",
        head.status
    );
    assert_eq!(
        head.header("content-length"),
        Some(BODY.len().to_string()),
        "case {case:?}: expected the posted length for {key:?}, got {:?}",
        head.header("content-length")
    );
}

/// RULE: one EventBridge-enabled bucket publishes each creation onto the default bus of ITS OWN
/// Region, naming the creating API in `detail.reason` — so the rule pinning that reason on that
/// Region's bus receives it, the rule pinning the other reason receives nothing, and the same rule
/// on another Region's bus receives nothing at all.
///
/// The rows differ along how the create names the Region the bucket lives in.
#[tokio::test]
async fn each_creation_path_is_routed_by_its_reason_on_the_buckets_own_regional_bus() {
    let rows = [
        Row {
            case: "the Region an absent location constraint stands for",
            region: "us-east-1",
            constraint: None,
            elsewhere: "us-west-2",
            slug: "default-region",
        },
        Row {
            case: "a Region the location constraint names itself",
            region: "us-west-2",
            constraint: Some("us-west-2"),
            elsewhere: "us-east-1",
            slug: "named-region",
        },
        Row {
            case: "the Region the legacy EU constraint names",
            region: "eu-west-1",
            constraint: Some("EU"),
            elsewhere: "us-west-2",
            slug: "legacy-alias-region",
        },
    ];

    for Row {
        case,
        region,
        constraint,
        elsewhere,
        slug,
    } in &rows
    {
        let emulator = Emulator::new();
        let bucket = format!("reason-routing-{slug}");
        create_bucket(&emulator, region, case, &bucket, *constraint).await;
        enable_event_bridge(&emulator, region, case, &bucket).await;

        // The two rules of the bucket's own Region, each scoped to one creation reason, and the
        // queue each delivers to — beside the SENTINEL: the `PutObject`-scoped rule of another
        // Region's bus, wired exactly like this Region's, which the creations below must not
        // reach.
        let (put_url, put_queue) = queue(&emulator, region, case, &format!("{slug}-put")).await;
        let (post_url, post_queue) = queue(&emulator, region, case, &format!("{slug}-post")).await;
        let (elsewhere_url, elsewhere_queue) =
            queue(&emulator, elsewhere, case, &format!("{slug}-elsewhere")).await;
        reason_scoped_rule(
            &emulator,
            region,
            case,
            &format!("{slug}-put-rule"),
            &bucket,
            PUT_REASON,
            &put_queue,
        )
        .await;
        reason_scoped_rule(
            &emulator,
            region,
            case,
            &format!("{slug}-post-rule"),
            &bucket,
            POST_REASON,
            &post_queue,
        )
        .await;
        reason_scoped_rule(
            &emulator,
            elsewhere,
            case,
            &format!("{slug}-elsewhere-rule"),
            &bucket,
            PUT_REASON,
            &elsewhere_queue,
        )
        .await;

        // The PUT leg: the object is created by `PutObject`, so the rule pinning that reason on
        // this Region's bus receives it.
        let put_key = "nd-post/via-put.bin";
        put_object(&emulator, region, case, &bucket, put_key).await;
        let on_put = awaited(&emulator, region, case, &put_url, put_key).await;
        assert_envelope(case, &on_put, region, &bucket, put_key, PUT_REASON);
        // That envelope has been published and routed, so at this instant neither the rule pinning
        // the form POST's reason nor the one on another Region's bus has received anything.
        assert_nothing_arrived(
            &emulator,
            region,
            case,
            &post_url,
            "a rule pinning the form POST's reason",
        )
        .await;
        assert_nothing_arrived(
            &emulator,
            elsewhere,
            case,
            &elsewhere_url,
            "the same rule on another Region's bus",
        )
        .await;

        // The form-POST leg: the same bucket, created by the browser-based upload under a policy
        // signed for this Region.
        let post_key = "nd-post/via-post.bin";
        post_object(&emulator, region, case, &bucket, post_key).await;
        let on_post = awaited(&emulator, region, case, &post_url, post_key).await;
        assert_envelope(case, &on_post, region, &bucket, post_key, POST_REASON);
        assert_nothing_arrived(
            &emulator,
            region,
            case,
            &put_url,
            "a rule pinning the PUT's reason",
        )
        .await;
        assert_nothing_arrived(
            &emulator,
            elsewhere,
            case,
            &elsewhere_url,
            "the same rule on another Region's bus",
        )
        .await;
        // And each drained queue holds, hides and delays nothing at all.
        assert_empty_depth(&emulator, region, case, &put_url).await;
        assert_empty_depth(&emulator, region, case, &post_url).await;
        assert_empty_depth(&emulator, elsewhere, case, &elsewhere_url).await;

        // The rule pinning the PUT's own reason is still live: a further creation reaches it,
        // carrying only the new key.
        let again = "nd-post/via-put-again.bin";
        put_object(&emulator, region, case, &bucket, again).await;
        let on_again = awaited(&emulator, region, case, &put_url, again).await;
        assert_envelope(case, &on_again, region, &bucket, again, PUT_REASON);
    }
}
