// SPDX-License-Identifier: CC0-1.0

//! The harness every suite that watches an INSTANCE's state changes over the bus drives the
//! services through.
//!
//! [`super::ec2_query`] holds the plumbing of the ec2Query wire itself; this module sits on
//! top of it for the suites whose subject is an instance's LIFECYCLE as something outside
//! Amazon EC2 learns it: AWS KMS, EventBridge and Amazon SQS mounted BESIDE Amazon EC2 on one
//! engine, exactly as the assembled router mounts them, a real default-bus rule matching
//! `aws.ec2` instance state changes, a real queue that rule delivers to, and the reading of
//! the envelopes that arrive there.
//!
//! Every call takes the REGION it is signed for, because an instance's events are published in
//! the Region the instance runs in: a suite that launches in more than one Region drives this
//! harness in each of them, and nothing here carries a Region of its own.
//!
//! Nothing here reaches into a service's state struct. A key is minted and moved through KMS's
//! own API, a rule and its target are put through EventBridge's, and an event is only ever
//! read off the queue Amazon SQS holds it in.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_ec2_amazonec2 as ec2;
use service_com_amazonaws_eventbridge_awsevents as eventbridge;
use service_com_amazonaws_kms_trentservice as kms;
use service_com_amazonaws_sqs_amazonsqs as sqs;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, element, elements, indexed};

/// An AMI id of the right FORM that this account holds no image for: the launch is still
/// served, and its root device is the one the image this crate publishes by default carries —
/// which a suite reads off a probe launch ([`root_device`]) rather than writing it out.
pub const AMI: &str = "ami-0123456789abcdef0";

/// The `source` and `detail-type` an instance's state change is published under, spelled out
/// here rather than imported from the service, so a wrong constant in the implementation
/// cannot make a case pass.
pub const EC2_EVENT_SOURCE: &str = "aws.ec2";
pub const INSTANCE_STATE_CHANGE: &str = "EC2 Instance State-change Notification";

/// The `InstanceStateName`s these suites name, spelled out for the same reason.
pub const PENDING: &str = "pending";
pub const RUNNING: &str = "running";
pub const SHUTTING_DOWN: &str = "shutting-down";
pub const TERMINATED: &str = "terminated";

/// How long a poll loop keeps looking for a clock-owed move, or for the event reporting one,
/// before it gives up — a generous multiple of the service's own transition span, so a loaded
/// host is never the reason a case fails.
pub const POLL_DEADLINE: Duration = Duration::from_secs(120);

/// How long a poll loop waits before looking again.
pub const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// How many `ReceiveMessage` rounds one drain makes: a receive answers at most ten messages,
/// and this is well above the events one suite's rows publish.
const MAX_RECEIVE_ROUNDS: usize = 8;

/// A `(key, value)` request parameter.
pub fn p(key: &str, value: impl Into<String>) -> (String, String) {
    (key.to_string(), value.into())
}

/// Amazon EC2, AWS KMS, EventBridge and Amazon SQS over ONE shared engine, exactly as the
/// assembled router mounts them: the key a volume names, the bus an instance's moves are
/// published onto and the queue a rule delivers those events to are each that service's own
/// resource.
pub fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(ec2::EmulatedService::new(Arc::clone(&engine)));
    router.register_service(kms::EmulatedService::new(Arc::clone(&engine)));
    router.register_service(eventbridge::EmulatedService::new(Arc::clone(&engine)));
    router.register_service(sqs::EmulatedService::new(engine));
    router
}

/// One `awsJson` RPC call against the service whose signing name is `signing_name`, signed for
/// `region`, answering the status and the payload.
async fn json_call(
    router: &MultiServiceRouter,
    region: &str,
    signing_name: &str,
    target_prefix: &str,
    json_version: &str,
    operation: &str,
    body: Value,
) -> (u16, Value) {
    let request = ::http::Request::builder()
        .method("POST")
        .uri(format!("https://{signing_name}.{region}.amazonaws.com/"))
        .header("host", format!("{signing_name}.{region}.amazonaws.com"))
        .header(
            "content-type",
            format!("application/x-amz-json-{json_version}"),
        )
        .header("x-amz-target", format!("{target_prefix}.{operation}"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDINSTANCEEVENTS/20260101/{region}/\
                 {signing_name}/aws4_request, SignedHeaders=host;x-amz-target, Signature=0"
            ),
        )
        .body(::bytes::Bytes::from(
            ::serde_json::to_vec(&body).expect("the request body serializes"),
        ))
        .expect("a well-formed JSON request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload: Value = if response.body().is_empty() {
        Value::Null
    } else {
        ::serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, payload)
}

/// One AWS KMS call, which must be served.
pub async fn kms_ok(
    router: &MultiServiceRouter,
    region: &str,
    case: &str,
    operation: &str,
    body: Value,
) -> Value {
    let (status, payload) =
        json_call(router, region, "kms", "TrentService", "1.1", operation, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: KMS {operation} must answer 200, got {status} with {payload}"
    );
    payload
}

/// One EventBridge call, which must be served.
pub async fn events_ok(
    router: &MultiServiceRouter,
    region: &str,
    case: &str,
    operation: &str,
    body: Value,
) -> Value {
    let (status, payload) =
        json_call(router, region, "events", "AWSEvents", "1.1", operation, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: EventBridge {operation} must answer 200, got {status} with {payload}"
    );
    payload
}

/// One Amazon SQS call, which must be served.
pub async fn sqs_ok(
    router: &MultiServiceRouter,
    region: &str,
    case: &str,
    operation: &str,
    body: Value,
) -> Value {
    let (status, payload) =
        json_call(router, region, "sqs", "AmazonSQS", "1.0", operation, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: Amazon SQS {operation} must answer 200, got {status} with {payload}"
    );
    payload
}

/// One EC2 call, which must be served, as its body.
pub async fn ec2_ok(
    router: &MultiServiceRouter,
    region: &str,
    case: &str,
    action: &str,
    params: &[(String, String)],
) -> String {
    let (status, body) = call(router, region, action, params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {action}, got {status} with body {body}"
    );
    body
}

/// One customer managed key KMS minted in `region`, answering its key id.
pub async fn key(router: &MultiServiceRouter, region: &str, case: &str) -> String {
    let created = kms_ok(router, region, case, "CreateKey", json!({})).await;
    created["KeyMetadata"]["KeyId"]
        .as_str()
        .unwrap_or_else(|| {
            panic!("case {case:?}: CreateKey reports the key it minted, got {created}")
        })
        .to_string()
}

/// A queue, created through Amazon SQS itself and carrying the grant a rule's target needs —
/// EventBridge makes the target's `sqs:SendMessage` as its own service principal and relies on
/// the queue's resource-based policy — answering its url and the ARN a rule names it by.
async fn queue(
    router: &MultiServiceRouter,
    region: &str,
    case: &str,
    name: &str,
) -> (String, String) {
    let created = sqs_ok(router, region, case, "CreateQueue", json!({ "QueueName": name })).await;
    let url = created["QueueUrl"]
        .as_str()
        .unwrap_or_else(|| {
            panic!("case {case:?}: CreateQueue must answer a QueueUrl, got {created}")
        })
        .to_string();
    let attributes = sqs_ok(
        router,
        region,
        case,
        "GetQueueAttributes",
        json!({ "QueueUrl": &url, "AttributeNames": ["QueueArn"] }),
    )
    .await;
    let arn = attributes["Attributes"]["QueueArn"]
        .as_str()
        .unwrap_or_else(|| {
            panic!("case {case:?}: GetQueueAttributes must answer a QueueArn, got {attributes}")
        })
        .to_string();
    let policy = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": "events.amazonaws.com" },
            "Action": "sqs:SendMessage",
            "Resource": &arn,
        }],
    })
    .to_string();
    sqs_ok(
        router,
        region,
        case,
        "SetQueueAttributes",
        json!({ "QueueUrl": &url, "Attributes": { "Policy": policy } }),
    )
    .await;
    (url, arn)
}

/// A default-bus rule in `region` matching every `aws.ec2` instance state change, delivering
/// to a queue of its own, and that queue's url — the ONE wiring these suites watch the events
/// through, and the wiring a client sets up for this.
pub async fn watched_queue(
    router: &MultiServiceRouter,
    region: &str,
    case: &str,
    name: &str,
) -> String {
    let (url, queue_arn) = queue(router, region, case, name).await;
    events_ok(
        router,
        region,
        case,
        "PutRule",
        json!({
            "Name": name,
            "State": "ENABLED",
            "EventPattern": json!({
                "source": [EC2_EVENT_SOURCE],
                "detail-type": [INSTANCE_STATE_CHANGE],
            })
            .to_string(),
        }),
    )
    .await;
    let targeted = events_ok(
        router,
        region,
        case,
        "PutTargets",
        json!({ "Rule": name, "Targets": [{ "Id": "t1", "Arn": queue_arn }] }),
    )
    .await;
    assert_eq!(
        targeted["FailedEntryCount"].as_i64(),
        Some(0),
        "case {case:?}: the queue must be targeted by the rule, got {targeted}"
    );
    url
}

/// The events delivered to one queue, filed by the instance each is about.
///
/// The moves of several instances interleave on one queue, so a drain files every event it
/// takes rather than discarding the ones another assertion is waiting for.
pub struct Watcher {
    url: String,
    by_instance: BTreeMap<String, Vec<Value>>,
}

impl Watcher {
    /// A watcher of the queue at `url`, which has seen nothing yet.
    pub fn new(url: String) -> Self {
        Self {
            url,
            by_instance: BTreeMap::new(),
        }
    }

    /// Take everything waiting on the queue right now and file it.
    pub async fn drain(&mut self, router: &MultiServiceRouter, region: &str, case: &str) {
        for _ in 0..MAX_RECEIVE_ROUNDS {
            let received = sqs_ok(
                router,
                region,
                case,
                "ReceiveMessage",
                json!({ "QueueUrl": &self.url, "MaxNumberOfMessages": 10, "WaitTimeSeconds": 0 }),
            )
            .await;
            let messages = received["Messages"].as_array().cloned().unwrap_or_default();
            if messages.is_empty() {
                break;
            }
            for message in messages {
                if let Some(handle) = message["ReceiptHandle"].as_str() {
                    sqs_ok(
                        router,
                        region,
                        case,
                        "DeleteMessage",
                        json!({ "QueueUrl": &self.url, "ReceiptHandle": handle }),
                    )
                    .await;
                }
                let body = message["Body"].as_str().unwrap_or_default();
                let event: Value = ::serde_json::from_str(body).unwrap_or_else(|error| {
                    panic!("case {case:?}: a delivered event is JSON ({error}): {body}")
                });
                let instance_id = event["detail"]["instance-id"]
                    .as_str()
                    .unwrap_or_else(|| {
                        panic!("case {case:?}: an event must name its instance, got {event}")
                    })
                    .to_string();
                self.by_instance.entry(instance_id).or_default().push(event);
            }
        }
    }

    /// The events delivered for `instance_id`, once at least `expected` of them have arrived,
    /// TAKING them: a suite that reads one call's moves and then the next call's reads each
    /// batch on its own.
    ///
    /// Looked for until the deadline passes rather than waited out, so the answer is the one
    /// the service published however fast the host runs.
    pub async fn events_for(
        &mut self,
        router: &MultiServiceRouter,
        region: &str,
        case: &str,
        instance_id: &str,
        expected: usize,
    ) -> Vec<Value> {
        self.until_delivered(router, region, case, instance_id, expected)
            .await;
        self.by_instance.remove(instance_id).unwrap_or_default()
    }

    /// Look for the events of `instance_id` until at least `expected` of them have been
    /// delivered, KEEPING every event filed: a suite that judges the whole set an instance was
    /// announced in looks again after they have all arrived.
    pub async fn until_delivered(
        &mut self,
        router: &MultiServiceRouter,
        region: &str,
        case: &str,
        instance_id: &str,
        expected: usize,
    ) {
        let deadline = Instant::now() + POLL_DEADLINE;
        loop {
            self.drain(router, region, case).await;
            if self.events_of(instance_id).len() >= expected {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: {expected} state changes of {instance_id} must be delivered, \
                 got {:?}",
                self.states_of(instance_id)
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }

    /// The events filed for `instance_id` so far.
    pub fn events_of(&self, instance_id: &str) -> &[Value] {
        self.by_instance
            .get(instance_id)
            .map(Vec::as_slice)
            .unwrap_or_default()
    }

    /// The states filed for `instance_id` so far, in the order they were delivered.
    pub fn states_of(&self, instance_id: &str) -> Vec<String> {
        self.events_of(instance_id)
            .iter()
            .map(|event| {
                event["detail"]["state"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string()
            })
            .collect()
    }
}

/// The states `events` report, in the order they were delivered, having pinned the IDENTITY
/// every one of them carries: the source and detail-type of an instance state change, the
/// caller's account, the Region the instance runs in, and EXACTLY that instance's own ARN in
/// `resources` — the event names the resource it is about, which is what a rule filtering on
/// `resources` reads.
pub fn envelope_states(
    case: &str,
    region: &str,
    instance_id: &str,
    events: &[Value],
) -> Vec<String> {
    let instance_arn = format!(
        "arn:aws:ec2:{region}:{}:instance/{instance_id}",
        ::engine::emulator_account_id()
    );
    for event in events {
        assert_eq!(
            event["source"].as_str(),
            Some(EC2_EVENT_SOURCE),
            "case {case:?}: every state change carries the EC2 source, got {event}"
        );
        assert_eq!(
            event["detail-type"].as_str(),
            Some(INSTANCE_STATE_CHANGE),
            "case {case:?}: every state change carries the instance detail-type, got {event}"
        );
        assert_eq!(
            event["account"].as_str(),
            Some(::engine::emulator_account_id()),
            "case {case:?}: every state change carries the caller's account, got {event}"
        );
        assert_eq!(
            event["region"].as_str(),
            Some(region),
            "case {case:?}: every state change carries the Region of the instance, got {event}"
        );
        assert_eq!(
            event["resources"].as_array(),
            Some(&vec![Value::String(instance_arn.clone())]),
            "case {case:?}: {instance_arn} alone must be the resource of {event}"
        );
        assert_eq!(
            event["detail"]["instance-id"].as_str(),
            Some(instance_id),
            "case {case:?}: every state change names the instance it is about, got {event}"
        );
    }
    events
        .iter()
        .map(|event| {
            event["detail"]["state"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        })
        .collect()
}

/// The `BlockDeviceMapping.1` fields that name `device` with the Amazon EBS members `members`
/// carries.
pub fn mapping(device: &str, members: &[(&str, &str)]) -> Vec<(String, String)> {
    let mut params = vec![p("BlockDeviceMapping.1.DeviceName", device)];
    for (member, value) in members {
        params.push(p(&format!("BlockDeviceMapping.1.Ebs.{member}"), *value));
    }
    params
}

/// One `RunInstances` of a single instance from [`AMI`] with `extra` beside it, answering the
/// instance it minted — which the launch must report [`PENDING`], the state EC2 accepts a
/// launch with whatever becomes of the instance afterwards.
pub async fn launch(
    router: &MultiServiceRouter,
    region: &str,
    case: &str,
    extra: &[(String, String)],
) -> String {
    let mut params = vec![p("ImageId", AMI), p("MinCount", "1"), p("MaxCount", "1")];
    params.extend_from_slice(extra);
    let body = ec2_ok(router, region, case, "RunInstances", &params).await;
    let instance_id = element(&body, "instanceId")
        .unwrap_or_else(|| panic!("case {case:?}: the launch must report its instance: {body}"));
    assert!(
        elements(&body, "name").iter().any(|name| name == PENDING),
        "case {case:?}: the launch must be accepted with {instance_id} {PENDING}, got {body}"
    );
    instance_id
}

/// The root device name an instance launched from [`AMI`] reports, read off a launch rather
/// than written out: it is the AMI's own `rootDeviceName`, and the device a mapping has to
/// name to define the root volume.
pub async fn root_device(router: &MultiServiceRouter, region: &str, case: &str) -> String {
    let instance_id = launch(router, region, case, &[]).await;
    let described = ec2_ok(
        router,
        region,
        case,
        "DescribeInstances",
        &indexed("InstanceId", &[&instance_id]),
    )
    .await;
    element(&described, "rootDeviceName").unwrap_or_else(|| {
        panic!("case {case:?}: the instance must report its root device: {described}")
    })
}

/// Look at `instance_id` until it reports `state`, so a call that acts on an instance in a
/// particular state is made then and not before.
pub async fn until_state(
    router: &MultiServiceRouter,
    region: &str,
    case: &str,
    instance_id: &str,
    state: &str,
) {
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let body = ec2_ok(
            router,
            region,
            case,
            "DescribeInstances",
            &indexed("InstanceId", &[instance_id]),
        )
        .await;
        if elements(&body, "name").iter().any(|name| name == state) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: {instance_id} must reach {state}, got {body}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Look at `instance_id` until it reports `state`, WITHOUT waiting anything out between asks,
/// so the call that acts on the instance next is made in the very instant the clock's move
/// fell due — the tightest a client can be, and the one a client polling for a state is.
pub async fn until_state_at_once(
    router: &MultiServiceRouter,
    region: &str,
    case: &str,
    instance_id: &str,
    state: &str,
) {
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let body = ec2_ok(
            router,
            region,
            case,
            "DescribeInstances",
            &indexed("InstanceId", &[instance_id]),
        )
        .await;
        if elements(&body, "name").iter().any(|name| name == state) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: {instance_id} must reach {state}, got {body}"
        );
    }
}
