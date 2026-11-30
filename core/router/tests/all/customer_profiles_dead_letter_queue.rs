// SPDX-License-Identifier: CC0-1.0

//! A Customer Profiles domain's dead-letter queue, observed where a client observes it: as
//! the messages the queue's OWN `ReceiveMessage` serves, and as the configuration
//! `GetDomain` reports.
//!
//! The RULE under test, in two halves, one table each. `Domain$DeadLetterQueueUrl` is "the
//! URL of the SQS dead letter queue, which is used for reporting errors associated with
//! ingesting data from third party applications. You must set up a policy on the
//! DeadLetterQueue for the SendMessage operation to enable Amazon Connect Customer Profiles
//! to send messages to the DeadLetterQueue"
//! (`smithy_query(query="doc", shape="CreateDomainRequest", member="DeadLetterQueueUrl")`),
//! so:
//!
//! 1. **A call that configures a domain's dead-letter queue publishes to that queue as part
//!    of the call, and is refused `BadRequestException` (400) — changing nothing — when the
//!    publish does not land**: when the queue's own policy states no `sqs:SendMessage`
//!    grant for the Customer Profiles service principal, scopes one to another domain, or
//!    denies it, and when Amazon SQS itself refuses the publish, a FIFO queue taking no
//!    message that carries no `MessageGroupId` among them. A call that is accepted leaves
//!    exactly one message on the queue, and the domain then reports that queue.
//! 2. **An ingested object the service can tie to no profile is reported on its domain's
//!    dead-letter queue**: one message whose body is the submitted object and whose
//!    attributes are the domain, the object type, and the class of rejection — a key value
//!    no profile carries under a type that allows no profile to be created for it, and a key
//!    value more than one profile carries, which identifies none of them. An object whose
//!    keys identify exactly one profile is tied to it and reported nowhere.
//!
//! Two crates have to agree for either half to hold — Customer Profiles makes the publish
//! and takes the decision, Amazon SQS holds the queue, its policy and the messages — so the
//! suite lives here: a crate-local suite can only ever see one side of it.
//!
//! The first table's rows differ along what its rule generalises over: whether the queue's
//! policy names this service at all, its effect, the action it names (the send, a wildcard,
//! another action), what a condition scopes the grant to (this domain, another domain), the
//! KIND of queue (standard, FIFO), and whether the queue exists at all. The second table's
//! rows differ along the class of rejection and along the controls for each: an object whose
//! key identifies one profile, and one that infers a profile under a type that allows it.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every request below is signed for, and so the Region every resource it makes
/// belongs to.
const REGION: &str = "us-east-1";

/// Customer Profiles' signing name, which is what routes a request to it.
const PROFILES_SIGNING_NAME: &str = "profile";

/// The service principal Customer Profiles publishes to a dead-letter queue as — spelled out
/// here rather than imported, so a wrong constant in the implementation cannot make this
/// suite pass.
const PROFILES_PRINCIPAL: &str = "profile.amazonaws.com";

/// Another service principal, for the queue that grants the send to someone else.
const ANOTHER_PRINCIPAL: &str = "sns.amazonaws.com";

/// The body of the message a configuring call publishes to prove the queue is usable.
const TEST_MESSAGE_BODY: &str = "{}";

/// The attribute names a report of a rejected object carries.
const DOMAIN_NAME_ATTRIBUTE: &str = "DomainName";
const OBJECT_TYPE_NAME_ATTRIBUTE: &str = "ObjectTypeName";
const MESSAGE_ATTRIBUTE: &str = "Message";

/// The fixed sentences the two classes of rejection are reported with.
const PROFILE_CREATION_NOT_ALLOWED: &str = "Profile Creation is not allowed";
const KEYS_BIND_MORE_THAN_ONE_PROFILE: &str =
    "All keys of this object are binding to more than one profiles";

/// How long a positive expectation keeps looking for a message before giving up, and how
/// long between looks. Generous: the publish is made before the call is answered, so what is
/// waited on is the condition and never a span.
const DEADLINE: Duration = Duration::from_secs(30);
/// See [`DEADLINE`].
const LOOK_AGAIN: Duration = Duration::from_millis(50);

/// How many messages one drain reads at a time.
const RECEIVE_BATCH: u64 = 10;

/// The emulator these rows run against: Customer Profiles and Amazon SQS on ONE engine —
/// the shape `core/router/src/lib.rs` mounts them in.
struct Emulator {
    router: MultiServiceRouter,
}

fn emulator() -> Emulator {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // Signature verification is the front door's concern, not this suite's: the credential
    // scope is what routes a request here.
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_customerprofiles_customerprofiles_20200815::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(service_com_amazonaws_sqs_amazonsqs::EmulatedService::new(
        engine,
    ));
    Emulator { router }
}

/// One HTTP answer: the status, the error shape it names, and its body.
struct Answer {
    status: u16,
    /// The `x-amzn-errortype` header, which is where a restJson1 client resolves the error
    /// shape of a refusal from.
    error_type: Option<String>,
    body: Vec<u8>,
}

impl Answer {
    fn json(&self) -> Value {
        if self.body.is_empty() {
            return Value::Null;
        }
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).to_string()
    }
}

impl Emulator {
    async fn send(
        &self,
        method: &str,
        uri: &str,
        signing_name: &str,
        content_type: &str,
        headers: &[(&str, &str)],
        body: Vec<u8>,
    ) -> Answer {
        let authorization = format!(
            "AWS4-HMAC-SHA256 \
             Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}/aws4_request, \
             SignedHeaders=host, Signature=0000"
        );
        let mut request = http::Request::builder()
            .method(method)
            .uri(format!(
                "https://{signing_name}.{REGION}.amazonaws.com{uri}"
            ))
            .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
            .header("authorization", authorization)
            .header("content-type", content_type);
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let response = self
            .router
            .dispatch(
                request
                    .body(bytes::Bytes::from(body))
                    .expect("the test request is well formed"),
            )
            .await;
        Answer {
            status: response.status().as_u16(),
            error_type: response
                .headers()
                .get("x-amzn-errortype")
                .and_then(|value| value.to_str().ok())
                .map(str::to_string),
            body: response.into_body().to_vec(),
        }
    }

    /// One Customer Profiles call over its restJson1 wire.
    async fn profiles(&self, method: &str, path: &str, body: Option<Value>) -> Answer {
        let payload = match body {
            Some(value) => serde_json::to_vec(&value).expect("the body serializes"),
            None => Vec::new(),
        };
        self.send(
            method,
            path,
            PROFILES_SIGNING_NAME,
            "application/json",
            &[],
            payload,
        )
        .await
    }

    /// One Amazon SQS call (`awsJson1_0`), answered with whatever it said.
    async fn sqs_answer(&self, operation: &str, body: &Value) -> Answer {
        self.send(
            "POST",
            "/",
            "sqs",
            "application/x-amz-json-1.0",
            &[("x-amz-target", &format!("AmazonSQS.{operation}"))],
            serde_json::to_vec(body).expect("the request serializes"),
        )
        .await
    }

    /// One Amazon SQS call that must be served, answered with its document.
    async fn sqs(&self, case: &str, operation: &str, body: &Value) -> Value {
        let answer = self.sqs_answer(operation, body).await;
        assert_eq!(
            answer.status,
            200,
            "case {case:?}: SQS {operation} answered {} {}",
            answer.status,
            answer.text()
        );
        answer.json()
    }
}

/// A policy document carrying `statements`, written as a client sends it.
fn policy(statements: Value) -> String {
    json!({ "Version": "2012-10-17", "Statement": statements }).to_string()
}

/// One statement granting (or denying) `principal` the action `action` on `resource`,
/// optionally under `condition`.
fn statement(
    effect: &str,
    principal: &str,
    action: &str,
    resource: &str,
    condition: Option<Value>,
) -> Value {
    let mut entry = json!({
        "Effect": effect,
        "Principal": { "Service": principal },
        "Action": action,
        "Resource": resource,
    });
    if let Some(condition) = condition {
        entry["Condition"] = condition;
    }
    entry
}

/// A queue called `name`, created with the attributes `attributes`; answered with the URL a
/// client addresses it by and the ARN its own `GetQueueAttributes` reports.
async fn given_queue(
    emulator: &Emulator,
    case: &str,
    name: &str,
    attributes: Value,
) -> (String, String) {
    let created = emulator
        .sqs(
            case,
            "CreateQueue",
            &json!({ "QueueName": name, "Attributes": attributes }),
        )
        .await;
    let url = created["QueueUrl"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: CreateQueue({name}) reported no QueueUrl"))
        .to_string();
    let attributes = emulator
        .sqs(
            case,
            "GetQueueAttributes",
            &json!({ "QueueUrl": url, "AttributeNames": ["QueueArn"] }),
        )
        .await;
    let arn = attributes["Attributes"]["QueueArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the queue {name} reported no QueueArn"))
        .to_string();
    (url, arn)
}

/// Put `document` on the queue at `queue_url` as its `Policy`.
async fn given_queue_policy(emulator: &Emulator, case: &str, queue_url: &str, document: &str) {
    emulator
        .sqs(
            case,
            "SetQueueAttributes",
            &json!({ "QueueUrl": queue_url, "Attributes": { "Policy": document } }),
        )
        .await;
}

/// The account a queue's ARN names — the account every resource of this emulator belongs to,
/// read off state rather than written here.
fn account_of(queue_arn: &str) -> String {
    queue_arn
        .split(':')
        .nth(4)
        .unwrap_or_default()
        .to_string()
}

/// The ARN of the Customer Profiles domain `domain_name` in [`REGION`] — the `aws:SourceArn`
/// a queue policy scopes a grant by.
fn domain_arn(account: &str, domain_name: &str) -> String {
    format!("arn:aws:profile:{REGION}:{account}:domains/{domain_name}")
}

/// One message a drain served: its body and its message attributes, as `(name, value)` pairs
/// in ascending name order.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Drained {
    body: String,
    attributes: Vec<(String, String)>,
}

/// One drain of the queue: the messages it served this time, deleted as they are read so a
/// later drain reports only what arrived after.
async fn drained_once(emulator: &Emulator, case: &str, queue_url: &str) -> Vec<Drained> {
    let received = emulator
        .sqs(
            case,
            "ReceiveMessage",
            &json!({
                "QueueUrl": queue_url,
                "MaxNumberOfMessages": RECEIVE_BATCH,
                "WaitTimeSeconds": 0,
                "MessageAttributeNames": ["All"],
            }),
        )
        .await;
    let messages = received["Messages"].as_array().cloned().unwrap_or_default();
    let mut drained = Vec::new();
    for message in &messages {
        if let Some(handle) = message["ReceiptHandle"].as_str() {
            emulator
                .sqs(
                    case,
                    "DeleteMessage",
                    &json!({ "QueueUrl": queue_url, "ReceiptHandle": handle }),
                )
                .await;
        }
        let mut attributes: Vec<(String, String)> = message["MessageAttributes"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(name, value)| {
                (
                    name.clone(),
                    value["StringValue"].as_str().unwrap_or_default().to_string(),
                )
            })
            .collect();
        attributes.sort();
        drained.push(Drained {
            body: message["Body"].as_str().unwrap_or_default().to_string(),
            attributes,
        });
    }
    drained
}

/// Everything the queue holds, read once at least `expected` messages have arrived or the
/// deadline passes. A row expecting none takes one look: the rows expecting a message prove
/// the publish is made before the call is answered.
async fn drained(
    emulator: &Emulator,
    case: &str,
    queue_url: &str,
    expected: usize,
) -> Vec<Drained> {
    let giving_up_at = Instant::now() + DEADLINE;
    let mut held: Vec<Drained> = Vec::new();
    loop {
        held.extend(drained_once(emulator, case, queue_url).await);
        if held.len() >= expected || Instant::now() >= giving_up_at {
            return held;
        }
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// The sentence a configuring call is refused with when its publish did not land.
fn test_publish_failed(queue_url: &str) -> String {
    format!(
        "Failed to publish test SQS message to your queue: {queue_url}. Please check if the \
         queue has a policy that enables Amazon Connect Customer Profiles to send messages \
         to it. "
    )
}

/// What the queue of one row of the first table is like.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum QueueKind {
    /// A standard queue that exists.
    Standard,
    /// A FIFO queue (`FifoQueue` true, a name ending `.fifo`) that exists.
    Fifo,
    /// No queue at all: the URL addresses one this account does not hold.
    Absent,
}

/// What the queue's policy states, as a function of the queue's own ARN and the ARN of the
/// domain the publish is made for.
type PolicyOf = fn(&str, &str) -> Option<String>;

/// One row of the first table.
struct QueueRow {
    case: &'static str,
    kind: QueueKind,
    policy: PolicyOf,
    /// Whether the configuring call must be accepted.
    accepted: bool,
}

/// RULE: a call that configures a domain's dead-letter queue publishes to that queue as part
/// of the call, and is refused — creating nothing — when the publish does not land.
#[tokio::test]
async fn create_domain_configures_only_a_dead_letter_queue_it_can_publish_to() {
    let rows: Vec<QueueRow> = vec![
        QueueRow {
            case: "a grant of the send to this service, on the queue's own ARN",
            kind: QueueKind::Standard,
            policy: |queue_arn, _domain_arn| {
                Some(policy(json!([statement(
                    "Allow",
                    PROFILES_PRINCIPAL,
                    "sqs:SendMessage",
                    queue_arn,
                    None
                )])))
            },
            accepted: true,
        },
        QueueRow {
            case: "a grant through a wildcard action on every resource",
            kind: QueueKind::Standard,
            policy: |_queue_arn, _domain_arn| {
                Some(policy(json!([statement(
                    "Allow",
                    PROFILES_PRINCIPAL,
                    "sqs:*",
                    "*",
                    None
                )])))
            },
            accepted: true,
        },
        QueueRow {
            case: "a grant scoped to this domain's source ARN",
            kind: QueueKind::Standard,
            policy: |queue_arn, domain_arn| {
                Some(policy(json!([statement(
                    "Allow",
                    PROFILES_PRINCIPAL,
                    "sqs:SendMessage",
                    queue_arn,
                    Some(json!({ "ArnEquals": { "aws:SourceArn": domain_arn } }))
                )])))
            },
            accepted: true,
        },
        QueueRow {
            case: "no policy at all",
            kind: QueueKind::Standard,
            policy: |_queue_arn, _domain_arn| None,
            accepted: false,
        },
        QueueRow {
            case: "a grant of the send and an explicit deny of it",
            kind: QueueKind::Standard,
            policy: |queue_arn, _domain_arn| {
                Some(policy(json!([
                    statement(
                        "Allow",
                        PROFILES_PRINCIPAL,
                        "sqs:SendMessage",
                        queue_arn,
                        None
                    ),
                    statement(
                        "Deny",
                        PROFILES_PRINCIPAL,
                        "sqs:SendMessage",
                        queue_arn,
                        None
                    ),
                ])))
            },
            accepted: false,
        },
        QueueRow {
            case: "a grant of the send to another service principal",
            kind: QueueKind::Standard,
            policy: |queue_arn, _domain_arn| {
                Some(policy(json!([statement(
                    "Allow",
                    ANOTHER_PRINCIPAL,
                    "sqs:SendMessage",
                    queue_arn,
                    None
                )])))
            },
            accepted: false,
        },
        QueueRow {
            case: "a grant of another action to this service",
            kind: QueueKind::Standard,
            policy: |queue_arn, _domain_arn| {
                Some(policy(json!([statement(
                    "Allow",
                    PROFILES_PRINCIPAL,
                    "sqs:ReceiveMessage",
                    queue_arn,
                    None
                )])))
            },
            accepted: false,
        },
        QueueRow {
            case: "a grant scoped to another domain's source ARN",
            kind: QueueKind::Standard,
            policy: |queue_arn, domain_arn| {
                // The same account, another domain: the one field the condition turns on.
                let elsewhere = domain_arn.replace("domains/", "domains/elsewhere-");
                Some(policy(json!([statement(
                    "Allow",
                    PROFILES_PRINCIPAL,
                    "sqs:SendMessage",
                    queue_arn,
                    Some(json!({ "ArnEquals": { "aws:SourceArn": elsewhere } }))
                )])))
            },
            accepted: false,
        },
        QueueRow {
            case: "a FIFO queue carrying the grant",
            kind: QueueKind::Fifo,
            policy: |queue_arn, _domain_arn| {
                Some(policy(json!([statement(
                    "Allow",
                    PROFILES_PRINCIPAL,
                    "sqs:SendMessage",
                    queue_arn,
                    None
                )])))
            },
            accepted: false,
        },
        QueueRow {
            case: "a queue this account does not hold",
            kind: QueueKind::Absent,
            policy: |_queue_arn, _domain_arn| None,
            accepted: false,
        },
    ];

    let emulator = emulator();
    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let domain = format!("dlq-create-{index}");
        let name = match row.kind {
            QueueKind::Fifo => format!("dlq-create-{index}.fifo"),
            _ => format!("dlq-create-{index}"),
        };
        let attributes = match row.kind {
            QueueKind::Fifo => json!({ "FifoQueue": "true" }),
            _ => json!({}),
        };
        let (mut queue_url, queue_arn) =
            given_queue(&emulator, case, &name, attributes.clone()).await;
        let account = account_of(&queue_arn);
        if let Some(document) = (row.policy)(&queue_arn, &domain_arn(&account, &domain)) {
            given_queue_policy(&emulator, case, &queue_url, &document).await;
        }
        if row.kind == QueueKind::Absent {
            // A URL of this endpoint whose queue was never created: the queue name is the
            // last path segment, so naming another one addresses another queue.
            queue_url = format!("{queue_url}-absent");
        }

        let answer = emulator
            .profiles(
                "POST",
                &format!("/domains/{domain}"),
                Some(json!({
                    "DefaultExpirationDays": 1,
                    "DeadLetterQueueUrl": queue_url,
                })),
            )
            .await;
        let body = answer.json();
        if row.accepted {
            assert_eq!(
                answer.status,
                200,
                "case {case:?}: expected CreateDomain 200, got {} {}",
                answer.status,
                answer.text()
            );
            assert_eq!(
                body["DeadLetterQueueUrl"].as_str(),
                Some(queue_url.as_str()),
                "case {case:?}: expected the configured queue to be reported, got {body:?}"
            );
            let held = drained(&emulator, case, &queue_url, 1).await;
            let bodies: Vec<&str> = held.iter().map(|message| message.body.as_str()).collect();
            assert_eq!(
                bodies,
                vec![TEST_MESSAGE_BODY],
                "case {case:?}: expected exactly one {TEST_MESSAGE_BODY:?} on the queue, got \
                 {held:?}"
            );
        } else {
            assert_eq!(
                answer.status,
                400,
                "case {case:?}: expected CreateDomain 400, got {} {}",
                answer.status,
                answer.text()
            );
            assert_eq!(
                answer.error_type.as_deref().map(shape_of),
                Some("BadRequestException"),
                "case {case:?}: expected BadRequestException, got {:?}",
                answer.error_type
            );
            assert_eq!(
                body["Message"].as_str(),
                Some(test_publish_failed(&queue_url).as_str()),
                "case {case:?}: expected the test-publish sentence, got {body:?}"
            );
            let held = match row.kind {
                // There is no queue to read: the account holds none at that address, which
                // is exactly why the publish did not land.
                QueueKind::Absent => Vec::new(),
                _ => drained_once(&emulator, case, &queue_url).await,
            };
            assert!(
                held.is_empty(),
                "case {case:?}: expected nothing published to the queue, got {held:?}"
            );
        }

        // Whichever way the call went, what the domain reports is what it was configured
        // with: a refused create leaves no domain at all.
        let read = emulator
            .profiles("GET", &format!("/domains/{domain}"), None)
            .await;
        let read_body = read.json();
        if row.accepted {
            assert_eq!(
                read_body["DeadLetterQueueUrl"].as_str(),
                Some(queue_url.as_str()),
                "case {case:?}: expected GetDomain to report the queue, got {read_body:?}"
            );
        } else {
            assert_eq!(
                read.status,
                404,
                "case {case:?}: expected GetDomain 404, got {} {}",
                read.status,
                read.text()
            );
            assert_eq!(
                read_body["Message"].as_str(),
                Some(format!("Domain {domain} is not found").as_str()),
                "case {case:?}: expected the absent-domain sentence, got {read_body:?}"
            );
        }
    }
}

/// The shape an `x-amzn-errortype` header names, which may carry a trailing shape id.
fn shape_of(error_type: &str) -> &str {
    error_type
        .split(':')
        .next()
        .unwrap_or(error_type)
        .rsplit('#')
        .next()
        .unwrap_or(error_type)
}

/// RULE (the same one, over an update): moving a domain onto a queue the service cannot
/// publish to is refused and the domain keeps the queue it had; once the queue grants the
/// send the same update is taken, publishes there, and an empty string clears the member.
#[tokio::test]
async fn update_domain_moves_the_dead_letter_queue_only_where_it_can_publish() {
    let case = "an update of the configured queue";
    let emulator = emulator();
    let domain = "dlq-update";

    let (granted_url, granted_arn) =
        given_queue(&emulator, case, "dlq-update-granted", json!({})).await;
    let account = account_of(&granted_arn);
    let grant = policy(json!([statement(
        "Allow",
        PROFILES_PRINCIPAL,
        "sqs:SendMessage",
        &granted_arn,
        None
    )]));
    given_queue_policy(&emulator, case, &granted_url, &grant).await;
    let (ungranted_url, ungranted_arn) =
        given_queue(&emulator, case, "dlq-update-ungranted", json!({})).await;

    let created = emulator
        .profiles(
            "POST",
            &format!("/domains/{domain}"),
            Some(json!({ "DefaultExpirationDays": 90, "DeadLetterQueueUrl": granted_url })),
        )
        .await;
    assert_eq!(
        created.status,
        200,
        "case {case:?}: expected CreateDomain 200, got {} {}",
        created.status,
        created.text()
    );
    let held = drained(&emulator, case, &granted_url, 1).await;
    assert_eq!(
        held.iter().map(|m| m.body.as_str()).collect::<Vec<&str>>(),
        vec![TEST_MESSAGE_BODY],
        "case {case:?}: expected the create to publish to the first queue, got {held:?}"
    );

    // The move onto the ungranted queue is refused, and nothing moves.
    let refused = emulator
        .profiles(
            "PUT",
            &format!("/domains/{domain}"),
            Some(json!({ "DeadLetterQueueUrl": ungranted_url })),
        )
        .await;
    let refused_body = refused.json();
    assert_eq!(
        refused.status,
        400,
        "case {case:?}: expected UpdateDomain 400, got {} {}",
        refused.status,
        refused.text()
    );
    assert_eq!(
        refused_body["Message"].as_str(),
        Some(test_publish_failed(&ungranted_url).as_str()),
        "case {case:?}: expected the test-publish sentence, got {refused_body:?}"
    );
    let read = emulator
        .profiles("GET", &format!("/domains/{domain}"), None)
        .await;
    assert_eq!(
        read.json()["DeadLetterQueueUrl"].as_str(),
        Some(granted_url.as_str()),
        "case {case:?}: expected the prior queue to be kept, got {}",
        read.text()
    );
    let held = drained_once(&emulator, case, &ungranted_url).await;
    assert!(
        held.is_empty(),
        "case {case:?}: expected nothing on the ungranted queue, got {held:?}"
    );

    // Once the queue grants the send, the same update is taken and publishes there.
    let repaired = policy(json!([statement(
        "Allow",
        PROFILES_PRINCIPAL,
        "sqs:SendMessage",
        &ungranted_arn,
        Some(json!({ "StringEquals": { "aws:SourceAccount": account } }))
    )]));
    given_queue_policy(&emulator, case, &ungranted_url, &repaired).await;
    let moved = emulator
        .profiles(
            "PUT",
            &format!("/domains/{domain}"),
            Some(json!({ "DeadLetterQueueUrl": ungranted_url })),
        )
        .await;
    assert_eq!(
        moved.status,
        200,
        "case {case:?}: expected UpdateDomain 200, got {} {}",
        moved.status,
        moved.text()
    );
    assert_eq!(
        moved.json()["DeadLetterQueueUrl"].as_str(),
        Some(ungranted_url.as_str()),
        "case {case:?}: expected the new queue to be reported, got {}",
        moved.text()
    );
    let held = drained(&emulator, case, &ungranted_url, 1).await;
    assert_eq!(
        held.iter().map(|m| m.body.as_str()).collect::<Vec<&str>>(),
        vec![TEST_MESSAGE_BODY],
        "case {case:?}: expected the update to publish to the new queue, got {held:?}"
    );

    // An empty string clears the member and touches nothing else.
    let cleared = emulator
        .profiles(
            "PUT",
            &format!("/domains/{domain}"),
            Some(json!({ "DeadLetterQueueUrl": "" })),
        )
        .await;
    let cleared_body = cleared.json();
    assert_eq!(
        cleared.status,
        200,
        "case {case:?}: expected the clearing UpdateDomain 200, got {} {}",
        cleared.status,
        cleared.text()
    );
    assert_eq!(
        cleared_body.get("DeadLetterQueueUrl"),
        None,
        "case {case:?}: expected the member cleared, got {cleared_body:?}"
    );
    assert_eq!(
        cleared_body["DefaultExpirationDays"].as_i64(),
        Some(90),
        "case {case:?}: expected DefaultExpirationDays untouched, got {cleared_body:?}"
    );
}

/// The `Fields` of the object type the second table ingests through: where each piece of data
/// sits in the object (`Source`) and which member of the standard profile model it belongs to
/// (`Target`).
fn ticket_fields() -> Value {
    json!({
        "ticketId": {
            "ContentType": "STRING",
            "Source": "_source.ticketId",
            "Target": "_profile.Attributes.ticketId",
        },
        "account": {
            "ContentType": "STRING",
            "Source": "_source.accountNumber",
            "Target": "_profile.AccountNumber",
        },
    })
}

/// The `Keys` of that type: the `UNIQUE` key identifying the object, and the `PROFILE` key
/// that "can be used to tie an object to a PROFILE".
fn ticket_keys() -> Value {
    json!({
        "_ticketId": [{ "StandardIdentifiers": ["UNIQUE"], "FieldNames": ["ticketId"] }],
        "_account": [{ "StandardIdentifiers": ["PROFILE"], "FieldNames": ["account"] }],
    })
}

/// One row of the second table: the object type it ingests through, the object it submits,
/// and the report the domain's dead-letter queue must hold afterwards.
struct IngestRow {
    case: &'static str,
    object_type: &'static str,
    /// The `accountNumber` the object carries — the only value its `PROFILE` key selects.
    account_number: &'static str,
    /// The sentence the report's `Message` attribute must carry, or `None` for an object the
    /// ingest ties to a profile and reports nowhere.
    reported: Option<&'static str>,
}

/// RULE: an ingested object the service can tie to no profile is reported on its domain's
/// dead-letter queue — the object's own body under the attributes naming the domain, the
/// object type and the class of rejection — while an object whose keys identify exactly one
/// profile is tied to it and reported nowhere.
#[tokio::test]
async fn an_object_tied_to_no_profile_is_reported_on_the_domains_dead_letter_queue() {
    let case = "the dead-letter report of an ingest";
    let emulator = emulator();
    let domain = "dlq-ingest";

    let (queue_url, queue_arn) = given_queue(&emulator, case, "dlq-ingest", json!({})).await;
    let grant = policy(json!([statement(
        "Allow",
        PROFILES_PRINCIPAL,
        "sqs:SendMessage",
        &queue_arn,
        None
    )]));
    given_queue_policy(&emulator, case, &queue_url, &grant).await;
    let created = emulator
        .profiles(
            "POST",
            &format!("/domains/{domain}"),
            Some(json!({ "DefaultExpirationDays": 90, "DeadLetterQueueUrl": queue_url })),
        )
        .await;
    assert_eq!(
        created.status,
        200,
        "case {case:?}: expected CreateDomain 200, got {} {}",
        created.status,
        created.text()
    );
    // The create's own publish, out of the way before any ingest is judged.
    drained(&emulator, case, &queue_url, 1).await;

    // Two object types over the same fields and keys: one that may create a profile for an
    // object no profile claims, and one that may not.
    for (object_type, allow_profile_creation) in [("SupportTicket", false), ("EnrichOnly", true)] {
        let put = emulator
            .profiles(
                "PUT",
                &format!("/domains/{domain}/object-types/{object_type}"),
                Some(json!({
                    "Description": "a support ticket",
                    "AllowProfileCreation": allow_profile_creation,
                    "Fields": ticket_fields(),
                    "Keys": ticket_keys(),
                })),
            )
            .await;
        assert_eq!(
            put.status,
            200,
            "case {case:?}: expected PutProfileObjectType 200, got {} {}",
            put.status,
            put.text()
        );
    }

    // One profile under its own account number, and two more sharing a third: the key value
    // that identifies one profile, and the one that identifies none.
    let single = given_profile(&emulator, case, domain, "ACC-ONE").await;
    let shared_first = given_profile(&emulator, case, domain, "ACC-SHARED").await;
    let shared_second = given_profile(&emulator, case, domain, "ACC-SHARED").await;

    let rows: [IngestRow; 4] = [
        IngestRow {
            case: "a key value no profile carries, under a type that creates none",
            object_type: "SupportTicket",
            account_number: "ACC-NOBODY",
            reported: Some(PROFILE_CREATION_NOT_ALLOWED),
        },
        IngestRow {
            case: "a key value two profiles carry",
            object_type: "SupportTicket",
            account_number: "ACC-SHARED",
            reported: Some(KEYS_BIND_MORE_THAN_ONE_PROFILE),
        },
        IngestRow {
            case: "a key value exactly one profile carries",
            object_type: "SupportTicket",
            account_number: "ACC-ONE",
            reported: None,
        },
        IngestRow {
            case: "a key value no profile carries, under a type that creates one",
            object_type: "EnrichOnly",
            account_number: "ACC-INFERRED",
            reported: None,
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let object = json!({
            "ticketId": format!("t-{index}"),
            "accountNumber": row.account_number,
        })
        .to_string();
        let answer = emulator
            .profiles(
                "PUT",
                &format!("/domains/{domain}/profiles/objects"),
                Some(json!({ "ObjectTypeName": row.object_type, "Object": object })),
            )
            .await;
        assert_eq!(
            answer.status,
            200,
            "case {case:?}: expected PutProfileObject 200, got {} {}",
            answer.status,
            answer.text()
        );
        let unique_key = answer.json()["ProfileObjectUniqueKey"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        assert!(
            !unique_key.is_empty(),
            "case {case:?}: expected a ProfileObjectUniqueKey, got {}",
            answer.text()
        );

        let held = drained(
            &emulator,
            case,
            &queue_url,
            usize::from(row.reported.is_some()),
        )
        .await;
        match row.reported {
            Some(reported) => {
                let expected = vec![Drained {
                    body: object.clone(),
                    attributes: vec![
                        (DOMAIN_NAME_ATTRIBUTE.to_string(), domain.to_string()),
                        (MESSAGE_ATTRIBUTE.to_string(), reported.to_string()),
                        (
                            OBJECT_TYPE_NAME_ATTRIBUTE.to_string(),
                            row.object_type.to_string(),
                        ),
                    ],
                }];
                assert_eq!(
                    held, expected,
                    "case {case:?}: expected one report {expected:?}, got {held:?}"
                );
            }
            None => assert!(
                held.is_empty(),
                "case {case:?}: expected nothing reported, got {held:?}"
            ),
        }

        // The object is held by the profile its keys identify, and by no profile at all when
        // they identify none: a reported object is tied to neither sharing profile.
        let expected_holders: Vec<(&str, bool)> = match row.account_number {
            "ACC-ONE" => vec![(single.as_str(), true)],
            "ACC-SHARED" => vec![(shared_first.as_str(), false), (shared_second.as_str(), false)],
            _ => Vec::new(),
        };
        for (profile_id, holds) in expected_holders {
            let listed = listed_object_keys(&emulator, case, domain, row.object_type, profile_id)
                .await;
            assert_eq!(
                listed.contains(&unique_key),
                holds,
                "case {case:?}: expected profile {profile_id} to hold the object: {holds}, it \
                 holds {listed:?}"
            );
        }
    }
}

/// A profile carrying `account_number`; answered with the `ProfileId` the service minted.
async fn given_profile(
    emulator: &Emulator,
    case: &str,
    domain: &str,
    account_number: &str,
) -> String {
    let answer = emulator
        .profiles(
            "POST",
            &format!("/domains/{domain}/profiles"),
            Some(json!({ "AccountNumber": account_number })),
        )
        .await;
    assert_eq!(
        answer.status,
        200,
        "case {case:?}: expected CreateProfile 200, got {} {}",
        answer.status,
        answer.text()
    );
    answer.json()["ProfileId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: CreateProfile reported no ProfileId"))
        .to_string()
}

/// The unique keys of the objects of `object_type` the profile `profile_id` holds.
async fn listed_object_keys(
    emulator: &Emulator,
    case: &str,
    domain: &str,
    object_type: &str,
    profile_id: &str,
) -> Vec<String> {
    let answer = emulator
        .profiles(
            "POST",
            &format!("/domains/{domain}/profiles/objects"),
            Some(json!({ "ObjectTypeName": object_type, "ProfileId": profile_id })),
        )
        .await;
    assert_eq!(
        answer.status,
        200,
        "case {case:?}: expected ListProfileObjects 200, got {} {}",
        answer.status,
        answer.text()
    );
    answer.json()["Items"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|item| {
            item["ProfileObjectUniqueKey"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        })
        .collect()
}
