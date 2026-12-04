// SPDX-License-Identifier: CC0-1.0

//! What the GRANT on a rule's target queue decides about the two creation paths of one
//! EventBridge-enabled bucket.
//!
//! The rule under test: **EventBridge hands an Amazon S3 `Object Created` envelope to the
//! Amazon SQS queue a matched rule targets as the EventBridge service principal and "relies
//! on resource-based policies" for it (`PutTargets`), so the handover is made exactly when the
//! queue's policy allows `sqs:SendMessage` to that principal for the DELIVERING RULE — a
//! grant whose `aws:SourceArn` clause COVERS the rule's ARN admits it whatever ARN operator
//! and wildcards the clause is written with ("ArnEquals, ArnLike: case-sensitive matching of
//! the ARN. Each of the six colon-delimited components of the ARN is checked separately and
//! each can include a multi-character match wildcard", IAM User Guide, *Condition operators*),
//! and a grant that covers only another rule admits none. What each queue is handed is still
//! decided by its own rule's pattern, so the envelope of a `PUT` reaches the rule pinning
//! `detail.reason` `PutObject` and the envelope of a browser form upload the rule pinning
//! `POST Object` (Amazon S3 User Guide, *Using EventBridge*; Amazon S3 API Reference, *POST
//! Object*).**
//!
//! Why this suite exists beside [`super::object_event_dual_destinations`], which pins the two
//! reasons over an unconditioned grant: a client writes the grant on a notification queue
//! SCOPED, and the scoping is what decides whether the reason-scoped delivery is made at all.
//! The rows are the forms that scoping takes — the operator, where the wildcard sits, and how
//! wide the pattern is — each driven over BOTH creation paths of one bucket, and the last test
//! drives the form that covers another rule only, where the withheld leg is shown to be the
//! grant's decision by widening it and seeing the next creation delivered.
//!
//! Every assertion drives real HTTP requests through a router carrying S3 beside the two
//! services a notification travels through ([`super::object_event_notifications::Emulator`]),
//! so what is pinned is the message a consumer receives.

use serde_json::{json, Value};

use super::object_event_dual_destinations::{policy_signature, signing_dates};
use super::object_event_notifications::{request_key, Emulator, REGION, XMLNS};
use super::post_object_form_upload::{form_document, form_media_type};

/// What Amazon S3 publishes an object creation under, and the `reason` each creating API
/// stamps on it — spelled out here rather than imported, so a wrong constant in the
/// implementation cannot make this suite pass.
const S3_SOURCE: &str = "aws.s3";
const OBJECT_CREATED: &str = "Object Created";
const PUT_REASON: &str = "PutObject";
const POST_REASON: &str = "POST Object";

/// The service principal EventBridge hands a queue target over as, the action it needs on the
/// queue, and the condition key a grant for it is scoped by.
const EVENTS_PRINCIPAL: &str = "events.amazonaws.com";
const SEND_ACTION: &str = "sqs:SendMessage";
const SOURCE_ARN_KEY: &str = "aws:SourceArn";

/// The prefix every rule of this suite is named with, so a grant scoped to a FAMILY of rule
/// names covers them and a grant scoped to another family does not.
const RULE_PREFIX: &str = "creation-grant";

/// The rule name no rule of this suite carries, which a non-covering grant is scoped to.
const ANOTHER_RULE: &str = "some-other-rule";

/// How long a wait for a delivery lasts before the suite gives up on it, and how often it
/// looks while waiting. GENEROUS: no assertion here is about how long anything took.
const DELIVERY_BUDGET: ::std::time::Duration = ::std::time::Duration::from_secs(20);
const LOOK_INTERVAL: ::std::time::Duration = ::std::time::Duration::from_millis(25);

/// The bytes both creation paths store, and the name a browser states for the attached file.
const BODY: &[u8] = b"one creation, one grant\n";
const FILE_NAME: &str = "quarterly.csv";

/// The widest size the signed policy below admits, and the smallest: the
/// `content-length-range` a browser upload form carries states both bounds, and a MINIMUM of
/// one byte is the form a client writes to refuse an empty file.
const SMALLEST_UPLOAD: usize = 1;
const LARGEST_UPLOAD: usize = 65_536;

/// How a queue's grant is scoped to the rule whose handover it admits.
///
/// Each variant is a form a client writes on a notification queue; the wildcard forms are the
/// ones that cover a rule the grant does not name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Scope {
    /// No condition at all: the grant admits every delivery of the principal.
    Unconditioned,
    /// `ArnLike` over every rule of this account and Region in ANY partition — a wildcard in
    /// the partition component, which is the component a client leaves open when it does not
    /// pin the partition its account is in.
    AnyPartition,
    /// `ArnLike` over every rule of this account and Region.
    EveryRule,
    /// `ArnLike` over the rules whose names share this suite's prefix.
    NameFamily,
    /// `ArnEquals` naming the delivering rule exactly.
    ThisRule,
    /// `ArnLike` over a rule family this suite's rules are not in: a grant that covers no
    /// delivering rule.
    AnotherRule,
}

/// The ARN of the rule `name` on the default bus of `account`.
fn rule_arn(account: &str, name: &str) -> String {
    format!("arn:aws:events:{REGION}:{account}:rule/{name}")
}

/// The `Condition` the grant on a queue targeted by the rule `rule` carries under `scope`, or
/// `None` for the unconditioned grant.
fn condition(scope: Scope, account: &str, rule: &str) -> Option<Value> {
    let (operator, pattern) = match scope {
        Scope::Unconditioned => return None,
        Scope::AnyPartition => (
            "ArnLike",
            format!("arn:*:events:{REGION}:{account}:rule/*"),
        ),
        Scope::EveryRule => (
            "ArnLike",
            format!("arn:aws:events:{REGION}:{account}:rule/*"),
        ),
        Scope::NameFamily => (
            "ArnLike",
            format!("arn:aws:events:{REGION}:{account}:rule/{RULE_PREFIX}*"),
        ),
        Scope::ThisRule => ("ArnEquals", rule_arn(account, rule)),
        Scope::AnotherRule => ("ArnLike", rule_arn(account, ANOTHER_RULE)),
    };
    Some(json!({ operator: { SOURCE_ARN_KEY: pattern } }))
}

/// The queue policy document allowing EventBridge the send on `queue_arn`, scoped as `scope`
/// scopes it to the rule `rule`.
fn queue_policy(scope: Scope, account: &str, rule: &str, queue_arn: &str) -> String {
    let mut statement = json!({
        "Effect": "Allow",
        "Principal": { "Service": EVENTS_PRINCIPAL },
        "Action": SEND_ACTION,
        "Resource": queue_arn,
    });
    if let Some(condition) = condition(scope, account, rule) {
        statement["Condition"] = condition;
    }
    json!({ "Version": "2012-10-17", "Statement": [statement] }).to_string()
}

/// An ENABLED rule on the default bus matching this bucket's `Object Created` events whose
/// `detail.reason` is `reason`, delivering to the queue `queue_arn`.
async fn reason_scoped_rule(
    emulator: &Emulator,
    case: &str,
    name: &str,
    bucket: &str,
    reason: &str,
    queue_arn: &str,
) {
    emulator
        .events(
            "PutRule",
            &json!({
                "Name": name,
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
    let targeted = emulator
        .events(
            "PutTargets",
            &json!({
                "Rule": name,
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

/// `PUT /<bucket>?notification` carrying the `EventBridgeConfiguration` element alone, which
/// is what "enables delivery of events to Amazon EventBridge".
async fn enable_event_bridge(emulator: &Emulator, case: &str, bucket: &str) {
    let answer = emulator
        .s3_xml(
            "PUT",
            &format!("/{bucket}?notification"),
            &format!(
                "<NotificationConfiguration xmlns=\"{XMLNS}\">\
                 <EventBridgeConfiguration></EventBridgeConfiguration>\
                 </NotificationConfiguration>"
            ),
        )
        .await;
    assert_eq!(
        answer.status,
        200,
        "case {case:?}: enabling EventBridge delivery on {bucket} must succeed, got {} with {}",
        answer.status,
        answer.text()
    );
}

/// Every envelope waiting on the queue at `url` right now, each parsed as the JSON document it
/// carries. The messages are left received — the queue's visibility timeout keeps a second
/// look from handing them over again — so a wait that collects across looks counts each
/// delivery once.
async fn drain(emulator: &Emulator, url: &str) -> Vec<Value> {
    let received = emulator
        .sqs(
            "ReceiveMessage",
            &json!({ "QueueUrl": url, "MaxNumberOfMessages": 10 }),
        )
        .await;
    received["Messages"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|message| {
            let body = message["Body"].as_str().unwrap_or_default();
            serde_json::from_str(body).unwrap_or(Value::Null)
        })
        .collect()
}

/// Collect off the queue at `url` until an envelope names the object `key` or
/// [`DELIVERY_BUDGET`] passes, and answer everything that arrived. Waits for the CONDITION,
/// not for a span of the clock.
async fn collect_until(emulator: &Emulator, url: &str, key: &str) -> Vec<Value> {
    let deadline = ::std::time::Instant::now() + DELIVERY_BUDGET;
    let mut arrived: Vec<Value> = Vec::new();
    loop {
        arrived.extend(drain(emulator, url).await);
        let found = arrived
            .iter()
            .any(|envelope| at(envelope, "/detail/object/key") == json!(key));
        if found || ::std::time::Instant::now() >= deadline {
            return arrived;
        }
        ::tokio::time::sleep(LOOK_INTERVAL).await;
    }
}

/// A member of a delivered document, or `Null` when it carries none.
fn at(document: &Value, pointer: &str) -> Value {
    document.pointer(pointer).cloned().unwrap_or(Value::Null)
}

/// Every object key the envelopes of `arrived` name, in the order they arrived.
fn keys(arrived: &[Value]) -> Vec<Value> {
    arrived
        .iter()
        .map(|envelope| at(envelope, "/detail/object/key"))
        .collect()
}

/// Assert that exactly one envelope of `arrived` names `key` and that it is the `Object
/// Created` envelope of the creation path whose reason is `reason`, published for `bucket`.
fn assert_envelope(case: &str, arrived: &[Value], bucket: &str, key: &str, reason: &str) {
    let found: Vec<&Value> = arrived
        .iter()
        .filter(|envelope| at(envelope, "/detail/object/key") == json!(key))
        .collect();
    assert_eq!(
        found.len(),
        1,
        "case {case:?}: exactly one envelope must name {key:?}, got {arrived:?}"
    );
    for (pointer, expected) in [
        ("/source", json!(S3_SOURCE)),
        ("/detail-type", json!(OBJECT_CREATED)),
        ("/detail/reason", json!(reason)),
        ("/detail/bucket/name", json!(bucket)),
        ("/detail/object/key", json!(key)),
    ] {
        let actual = at(found[0], pointer);
        assert_eq!(
            actual, expected,
            "case {case:?}: expected {pointer} of the {reason:?} envelope to be {expected}, got \
             {actual} in {}",
            found[0]
        );
    }
}

/// `PUT /<bucket>/<key>` — the creation whose reason is `PutObject`.
async fn put_object(emulator: &Emulator, case: &str, bucket: &str, key: &str) {
    let answer = emulator.put_object(bucket, key, BODY).await;
    assert_eq!(
        answer.status,
        200,
        "case {case:?}: writing {key:?} must succeed, got {} with {}",
        answer.status,
        answer.text()
    );
}

/// `POST /<bucket>/` — the browser form upload whose reason is `POST Object`, carrying the
/// `policy` that authorizes it, the SIGNATURE this process's published credential produces
/// over that policy, and the `success_action_status` it asks to be answered with.
///
/// The policy states the conditions a client's own form states: the bucket, the prefix the key
/// has to start with, the status, the signing fields, and a `content-length-range` whose
/// minimum is a byte. The object it stored is read back through `HEAD`, whose `Content-Length`
/// must be the posted length, so the envelope asserted afterwards is about an object that is
/// really there.
async fn post_object(emulator: &Emulator, case: &str, bucket: &str, key: &str) {
    use ::base64::Engine;

    let published =
        ::emulator_server::request_authentication::SigV4Authenticator::for_this_process();
    let signed_at = ::std::time::SystemTime::now();
    let (day, instant) = signing_dates(signed_at);
    let credential = format!("{}/{day}/{REGION}/s3/aws4_request", published.access_key_id);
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
    let signature = policy_signature(&published.secret_access_key, signed_at, &encoded);
    let media_type = form_media_type();
    let answer = emulator
        .send(
            "s3",
            "POST",
            &format!("/{bucket}/"),
            &[("content-type", media_type.as_str())],
            // The field order a browser submits: the policy fields, then the key, then the
            // file.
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
        "case {case:?}: the form upload of {key:?} must answer the status the form asked for, \
         got {} with {}",
        answer.status,
        answer.text()
    );
    let head = emulator
        .send(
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

/// One EventBridge-enabled bucket with a queue per creation reason, each queue granting the
/// send under `scope` and each targeted by the rule pinning its own reason. Answers the bucket
/// and the two queue urls.
async fn bucket_with_reason_scoped_queues(
    emulator: &Emulator,
    case: &str,
    slug: &str,
    put_scope: Scope,
    post_scope: Scope,
) -> (String, String, String) {
    let bucket = format!("{RULE_PREFIX}-{slug}");
    emulator.create_bucket(&bucket).await;
    let (put_rule, post_rule) = (
        format!("{RULE_PREFIX}-{slug}-put"),
        format!("{RULE_PREFIX}-{slug}-post"),
    );
    let (put_url, put_queue) = emulator
        .create_queue_without_policy(&format!("{RULE_PREFIX}-{slug}-put-queue"))
        .await;
    let (post_url, post_queue) = emulator
        .create_queue_without_policy(&format!("{RULE_PREFIX}-{slug}-post-queue"))
        .await;
    // The account every ARN below names, read off a queue Amazon SQS itself keyed rather than
    // assumed here.
    let account = account_of(case, &put_queue);
    emulator
        .set_queue_policy(
            &put_url,
            &queue_policy(put_scope, &account, &put_rule, &put_queue),
        )
        .await;
    emulator
        .set_queue_policy(
            &post_url,
            &queue_policy(post_scope, &account, &post_rule, &post_queue),
        )
        .await;
    reason_scoped_rule(emulator, case, &put_rule, &bucket, PUT_REASON, &put_queue).await;
    reason_scoped_rule(
        emulator,
        case,
        &post_rule,
        &bucket,
        POST_REASON,
        &post_queue,
    )
    .await;
    enable_event_bridge(emulator, case, &bucket).await;
    (bucket, put_url, post_url)
}

/// The account field of `arn`: an ARN's fifth colon-delimited component.
fn account_of(case: &str, arn: &str) -> String {
    arn.split(':')
        .nth(4)
        .filter(|account| !account.is_empty())
        .unwrap_or_else(|| panic!("case {case:?}: {arn} must name an account"))
        .to_string()
}

/// RULE: a queue grant whose `aws:SourceArn` clause covers the delivering rule's ARN admits
/// the handover whatever operator and wildcards it is written with, so each creation path's
/// envelope reaches the queue of the rule pinning that path's `detail.reason` and neither
/// reaches the other's.
///
/// The rows differ along what the scoping generalises over: whether the grant is conditioned
/// at all, which ARN operator states it, where the wildcard sits (the partition component, the
/// resource component, a name family) and how wide the pattern is.
#[tokio::test]
async fn every_covering_grant_admits_both_creation_reasons() {
    // (case, the slug the row's bucket, rules and queues are named with, the scope both
    // queues' grants are written under)
    let rows: &[(&str, &str, Scope)] = &[
        (
            "an unconditioned grant to the EventBridge principal",
            "open",
            Scope::Unconditioned,
        ),
        (
            "ArnLike over this account's rules in any partition",
            "any-partition",
            Scope::AnyPartition,
        ),
        (
            "ArnLike over every rule of this account and Region",
            "every-rule",
            Scope::EveryRule,
        ),
        (
            "ArnLike over the rules whose names share a prefix",
            "name-family",
            Scope::NameFamily,
        ),
        (
            "ArnEquals naming the delivering rule",
            "this-rule",
            Scope::ThisRule,
        ),
    ];

    for (case, slug, scope) in rows {
        let emulator = Emulator::new();
        let (bucket, put_url, post_url) =
            bucket_with_reason_scoped_queues(&emulator, case, slug, *scope, *scope).await;

        // The PUT leg: the object is written by `PutObject`, so the queue of the rule pinning
        // that reason is handed it and the other queue is handed nothing.
        let put_key = "paths/put.txt";
        put_object(&emulator, case, &bucket, put_key).await;
        let on_put = collect_until(&emulator, &put_url, put_key).await;
        assert_envelope(case, &on_put, &bucket, put_key, PUT_REASON);
        // That envelope has been published and routed, so at this instant the rule pinning the
        // form POST's reason has been handed nothing.
        let withheld = drain(&emulator, &post_url).await;
        assert!(
            withheld.is_empty(),
            "case {case:?}: a rule pinning {POST_REASON} must be handed nothing a PUT produced, \
             got {withheld:?}"
        );

        // The form-POST leg: the same bucket, written by the browser-based upload.
        let post_key = "paths/posted.txt";
        post_object(&emulator, case, &bucket, post_key).await;
        let on_post = collect_until(&emulator, &post_url, post_key).await;
        assert_envelope(case, &on_post, &bucket, post_key, POST_REASON);
        let unmatched = drain(&emulator, &put_url).await;
        assert!(
            unmatched.is_empty(),
            "case {case:?}: a rule pinning {PUT_REASON} must be handed nothing a form POST \
             produced, got {unmatched:?}"
        );
    }
}

/// RULE: a queue grant whose `aws:SourceArn` clause covers only ANOTHER rule admits no
/// handover of the rule that targets it, and that withholding is the grant's decision alone —
/// widening the clause to cover the delivering rule makes the next creation's envelope arrive,
/// while the creations made while it did not cover are not kept for it.
#[tokio::test]
async fn a_grant_covering_another_rule_withholds_the_handover_until_it_is_widened() {
    let case = "a POST Object queue granting the send for another rule only";
    let emulator = Emulator::new();
    // The PUT's queue grants the send for every rule of the account, so its deliveries are the
    // barrier the POST's withholding is read at; the POST's queue grants it for a rule neither
    // of this bucket's rules is.
    let (bucket, put_url, post_url) = bucket_with_reason_scoped_queues(
        &emulator,
        case,
        "withheld",
        Scope::EveryRule,
        Scope::AnotherRule,
    )
    .await;

    // The form upload FIRST: its envelope matches the rule pinning `POST Object`, whose target
    // queue does not admit that rule's handover.
    let withheld_key = "paths/withheld.txt";
    post_object(&emulator, case, &bucket, withheld_key).await;
    // Then a PUT, whose own handover IS admitted: by the time its envelope is on the queue, the
    // handover of the earlier form upload has already been decided.
    let put_key = "paths/put.txt";
    put_object(&emulator, case, &bucket, put_key).await;
    let on_put = collect_until(&emulator, &put_url, put_key).await;
    assert_envelope(case, &on_put, &bucket, put_key, PUT_REASON);
    let nothing = drain(&emulator, &post_url).await;
    assert!(
        nothing.is_empty(),
        "case {case:?}: a queue granting the send for another rule only must be handed nothing, \
         got {nothing:?}"
    );

    // The grant is widened to cover the delivering rule — and nothing else about the bucket,
    // the rule or its target changes.
    let case = "the same queue once its grant covers the delivering rule";
    let post_rule = format!("{RULE_PREFIX}-withheld-post");
    let attributes = emulator
        .sqs(
            "GetQueueAttributes",
            &json!({ "QueueUrl": &post_url, "AttributeNames": ["QueueArn"] }),
        )
        .await;
    let post_queue = at(&attributes, "/Attributes/QueueArn");
    let post_queue = post_queue
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the queue must report its ARN, got {attributes}"));
    let account = account_of(case, post_queue);
    emulator
        .set_queue_policy(
            &post_url,
            &queue_policy(Scope::EveryRule, &account, &post_rule, post_queue),
        )
        .await;

    // The next form upload's envelope is handed over, and it is the only one: the creation made
    // while the grant covered nothing is not kept and delivered late.
    let admitted_key = "paths/admitted.txt";
    post_object(&emulator, case, &bucket, admitted_key).await;
    let on_post = collect_until(&emulator, &post_url, admitted_key).await;
    assert_envelope(case, &on_post, &bucket, admitted_key, POST_REASON);
    assert_eq!(
        keys(&on_post),
        vec![json!(admitted_key)],
        "case {case:?}: the queue must carry only the creation made under the widened grant, got \
         {on_post:?}"
    );
}
