// SPDX-License-Identifier: CC0-1.0

//! The LINK a delivered Amazon SNS notification carries, FOLLOWED by a client that was handed
//! it — holding no Amazon Web Services credential, or holding one.
//!
//! RULE: `UnsubscribeURL` is an AWS Query API call written as a URL — "you can send query
//! requests by HTTP GET as well as by POST" — on an authority its recipient reaches this
//! service at, so a `GET` of it performs the `Unsubscribe` it writes: the subscription it names
//! is deleted, the answer is the 200 `UnsubscribeResponse` document of this API's own namespace,
//! and the topic stops listing that subscription. WHAT the request presents decides only WHO is
//! calling — the endpoint owner that holds no credential, or a principal whose signature the
//! front door verifies — never whether the call the link writes is served at all: a visit
//! answered with the routing failure of a request naming no action leads nowhere, and the
//! notification carries no second way to end the subscription.
//!
//! The rows differ along what the rule generalises over: how the visit presents a credential
//! (none at all, a SigV4 `Authorization` header, a presigned query) and which host it names
//! (the address the link carries, and this service's own regional endpoint host, which is what a
//! client resolving AWS's own names reaches).
//!
//! It is asserted on the assembled emulator — `aws_emulator_router::build_router`, every service
//! the binary mounts — because which service CLAIMS a `GET /` that names no service at all is
//! the production mount's decision rather than one service's, and on the emulator a client
//! STARTS, where request authentication is on and a signed visit is really verified.
//!
//! The envelope is taken off a plain Amazon SQS subscription, which is where this member travels
//! with no http/https delivery involved; the `https` half of the rule — the flag an
//! `AuthenticateOnUnsubscribe` confirmation left on the subscription, and the final cancellation
//! the visit draws — is `sns_anonymous_unsubscribe_on_a_verifying_https_subscriber.rs`.

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{element, form_encode};

const REGION: &str = "us-west-2";

/// The base the emulator under test is published at, which is the authority every URL member
/// of a delivered document names.
const SERVED_AT: &str = "https://127.0.0.1:9297";

/// The opening of the document a performed `Unsubscribe` answers: this API's own response
/// element, in the namespace its wire protocol declares.
const UNSUBSCRIBE_RESPONSE: &str =
    "<UnsubscribeResponse xmlns=\"http://sns.amazonaws.com/doc/2010-03-31/\">";

/// SigV4's query presentation, as a client that was handed a URL appends it: the parameters a
/// presigned request carries, whose signature is not this request's.
const PRESIGNED_QUERY: &str = "X-Amz-Algorithm=AWS4-HMAC-SHA256&X-Amz-Credential=AKIDEXAMPLE\
                               %2F20260101%2Fus-west-2%2Fsns%2Faws4_request&X-Amz-Date=\
                               20260101T000000Z&X-Amz-SignedHeaders=host&X-Amz-Signature=0000";

/// A SigV4 `Authorization` whose signature is not the one its request's bytes produce: what a
/// caller presenting a credential the front door cannot verify sends.
const FORGED_SIGNATURE: &str = "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/us-east-1/sns/\
                                aws4_request, SignedHeaders=host, Signature=0000000000000000000\
                                0000000000000000000000000000000000000000000";

fn router() -> MultiServiceRouter {
    let engine = aws_emulator_router::new_engine();
    let mut router = aws_emulator_router::build_router(engine);
    router.set_url_base(
        smithy_server_runtime::EndpointUrl::parse(SERVED_AT).expect("a published base"),
    );
    router
}

fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host, Signature=0000"
    )
}

async fn sns_call(
    router: &MultiServiceRouter,
    action: &str,
    members: &[(&str, &str)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version=2010-03-31");
    for (name, value) in members {
        body.push('&');
        body.push_str(&form_encode(name));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("sns.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization("sns"))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    (
        response.status().as_u16(),
        String::from_utf8_lossy(response.body()).to_string(),
    )
}

async fn sns(router: &MultiServiceRouter, action: &str, members: &[(&str, &str)]) -> String {
    let (status, text) = sns_call(router, action, members).await;
    assert_eq!(status, 200, "SNS {action}: expected 200, got {status} / {text}");
    text
}

async fn sqs(router: &MultiServiceRouter, operation: &str, body: &Value) -> Value {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("sqs.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.0")
        .header("x-amz-target", format!("AmazonSQS.{operation}"))
        .header("authorization", authorization("sqs"))
        .body(Bytes::from(body.to_string()))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let text = String::from_utf8_lossy(response.body()).to_string();
    assert_eq!(status, 200, "SQS {operation}: expected 200, got {status} / {text}");
    serde_json::from_str(&text).unwrap_or(Value::Null)
}

/// The request a client that was HANDED a URL makes of it: a `GET` of that address, presenting
/// the credential `presents` says it holds and naming the host `host` says it reached.
fn visit(url: &str, presents: Presents, host: Host) -> http::Request<Bytes> {
    let rest = url.split_once("://").map_or(url, |(_scheme, rest)| rest);
    let authority = rest.split(['/', '?']).next().unwrap_or(rest);
    let addressed = match host {
        Host::TheLinksOwn => authority.to_string(),
        Host::TheServicesEndpoint => format!("sns.{REGION}.amazonaws.com"),
    };
    let presigned = "X-Amz-Algorithm=AWS4-HMAC-SHA256&X-Amz-Credential=AKIDEXAMPLE%2F20260101\
                     %2Fus-west-2%2Fsns%2Faws4_request&X-Amz-Signature=0000";
    let addressed_url = match presents {
        Presents::APresignedQuery => format!("{url}&{presigned}"),
        _ => url.to_string(),
    };
    let mut request = http::Request::builder()
        .method("GET")
        .uri(&addressed_url)
        .header("host", addressed);
    if presents == Presents::AnAuthorizationHeader {
        request = request.header("authorization", authorization("sns"));
    }
    request
        .body(Bytes::new())
        .expect("a well-formed visit")
}

/// What a visit presents, which decides WHO is calling and nothing else.
///
/// One reading for both configurations below: the first three forms are what a client writes,
/// and the last two are what a front door that really verifies a credential tells apart — which
/// is why they appear only in the rows driven against the started binary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Presents {
    /// Nothing at all — the endpoint owner that was handed the link.
    Nothing,
    /// A SigV4 `Authorization` header, as every client that signs what it sends writes one.
    AnAuthorizationHeader,
    /// SigV4's query presentation, which is how a credential travels in a URL.
    APresignedQuery,
    /// A signature over THIS request, made with the credentials the started emulator published.
    ASignatureOverThisRequest,
    /// A signature that is not this request's.
    ASignatureThatDoesNotVerify,
}

/// Which host a visit names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Host {
    /// The authority the link itself carries, which is where this emulator is reached.
    TheLinksOwn,
    /// This service's own regional endpoint host, which a client resolving AWS's own names
    /// reaches it at.
    TheServicesEndpoint,
}

/// One row of the rule: a form the visit of one delivered link can take.
struct Row {
    case: &'static str,
    presents: Presents,
    host: Host,
}

const ROWS: &[Row] = &[
    Row {
        case: "the link as its endpoint's owner follows it",
        presents: Presents::Nothing,
        host: Host::TheLinksOwn,
    },
    Row {
        case: "the same link followed by a client that signs what it sends",
        presents: Presents::AnAuthorizationHeader,
        host: Host::TheLinksOwn,
    },
    Row {
        case: "the same link with a credential in its own query",
        presents: Presents::APresignedQuery,
        host: Host::TheLinksOwn,
    },
    Row {
        case: "the link followed at this service's own endpoint host",
        presents: Presents::Nothing,
        host: Host::TheServicesEndpoint,
    },
    Row {
        case: "the same, signed",
        presents: Presents::AnAuthorizationHeader,
        host: Host::TheServicesEndpoint,
    },
];

/// RULE: the `UnsubscribeURL` a notification carries is an AWS Query API call written as a URL,
/// so a `GET` of it performs the `Unsubscribe` it writes however the visit presents a credential
/// and whichever of this emulator's hosts it names — on the assembled emulator, where every
/// service mounted beside Amazon SNS sees the same request.
#[tokio::test]
async fn a_visit_to_an_unsubscribe_link_is_served_as_the_call_it_writes() {
    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let router = router();
        let name = format!("anon-unsubscribe-{index}");
        let queue = sqs(&router, "CreateQueue", &json!({"QueueName": name})).await;
        let queue_url = queue["QueueUrl"].as_str().unwrap_or_default().to_string();
        let attributes = sqs(
            &router,
            "GetQueueAttributes",
            &json!({"QueueUrl": queue_url, "AttributeNames": ["QueueArn"]}),
        )
        .await;
        let queue_arn = attributes["Attributes"]["QueueArn"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let policy = json!({
            "Version": "2012-10-17",
            "Statement": [{
                "Effect": "Allow",
                "Principal": {"Service": "sns.amazonaws.com"},
                "Action": "sqs:SendMessage",
                "Resource": queue_arn,
            }],
        })
        .to_string();
        sqs(
            &router,
            "SetQueueAttributes",
            &json!({"QueueUrl": queue_url, "Attributes": {"Policy": policy}}),
        )
        .await;

        let topic = element(
            &sns(&router, "CreateTopic", &[("Name", &name)]).await,
            "TopicArn",
        );
        let subscription = element(
            &sns(
                &router,
                "Subscribe",
                &[
                    ("TopicArn", &topic),
                    ("Protocol", "sqs"),
                    ("Endpoint", &queue_arn),
                    ("ReturnSubscriptionArn", "true"),
                ],
            )
            .await,
            "SubscriptionArn",
        );
        sns(
            &router,
            "Publish",
            &[("TopicArn", &topic), ("Message", "a body with a link")],
        )
        .await;

        let received = sqs(
            &router,
            "ReceiveMessage",
            &json!({"QueueUrl": queue_url, "MaxNumberOfMessages": 10}),
        )
        .await;
        let body = received["Messages"][0]["Body"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no delivered notification in {received}"))
            .to_string();
        let envelope: Value = serde_json::from_str(&body).expect("the envelope is JSON");
        let unsubscribe_url = envelope["UnsubscribeURL"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no UnsubscribeURL in {envelope}"))
            .to_string();

        let response = router
            .dispatch(visit(&unsubscribe_url, row.presents, row.host))
            .await;
        let status = response.status().as_u16();
        let answered = String::from_utf8_lossy(response.body()).to_string();
        assert_eq!(
            status, 200,
            "case {case:?}: following {unsubscribe_url:?} must perform the unsubscribe it \
             writes, got {status} / {answered}"
        );
        assert!(
            answered.contains(UNSUBSCRIBE_RESPONSE),
            "case {case:?}: expected the {UNSUBSCRIBE_RESPONSE:?} document, got {answered}"
        );

        let listed = sns(
            &router,
            "ListSubscriptionsByTopic",
            &[("TopicArn", &topic)],
        )
        .await;
        assert!(
            !listed.contains(&subscription),
            "case {case:?}: the followed link must have ended {subscription:?}, got {listed}"
        );
    }
}

/// The same rule on the emulator a client STARTS: the built binary, on its own port, with
/// request authentication on, where a visit presenting no credential is served unsigned, a
/// SIGNED visit of the same link is really verified before it is served, and one whose
/// credential does not verify — in a header or in the link's own query — is refused and
/// performs nothing.
///
/// The rows are the four forms the visit takes there, each on its own subscription
/// ([`Started::call_at`] signs for the authority the link carries, which is the position a
/// client that was HANDED an address is in).
#[test]
fn a_visit_to_an_unsubscribe_link_is_served_on_a_started_emulator() {
    use crate::cfn_deployed_pipeline_on_a_started_emulator::Started;
    use crate::query_wire::opt_element;

    let emulator = Started::start();
    let started_sqs = |operation: &str, body: &Value| -> Value {
        let (status, text) = emulator.rpc(
            "sqs",
            &format!("AmazonSQS.{operation}"),
            "application/x-amz-json-1.0",
            body,
        );
        assert_eq!(
            status, 200,
            "SQS {operation}: expected 200, got {status} / {text}"
        );
        serde_json::from_str(&text).unwrap_or(Value::Null)
    };
    let started_sns = |action: &str, members: &[(&str, &str)]| -> String {
        let (status, text) = emulator.form_call("sns", "2010-03-31", action, members);
        assert_eq!(
            status, 200,
            "SNS {action}: expected 200, got {status} / {text}; the log:\n{}",
            emulator.log()
        );
        text
    };

    // (case, what the visit presents, whether it performs the call the link writes)
    let rows: &[(&str, Presents, bool)] = &[
        (
            "the link as its endpoint's owner follows it",
            Presents::Nothing,
            true,
        ),
        (
            "the same link followed by a client that signs what it sends",
            Presents::ASignatureOverThisRequest,
            true,
        ),
        (
            // The other direction of the mounting that leaves verification to the framework: a
            // credential that does not verify is refused there exactly as it is on the POST of
            // the same call, so nothing serves an unverified one.
            "the same link presented with a signature that does not verify",
            Presents::ASignatureThatDoesNotVerify,
            false,
        ),
        (
            // The same, with the credential in the link's own query: where a credential
            // travels does not change that one the front door cannot verify is refused.
            "the same link presented with a presigned query that does not verify",
            Presents::APresignedQuery,
            false,
        ),
    ];
    for (index, (case, presents, performs)) in rows.iter().enumerate() {
        let name = format!("anon-unsubscribe-started-{index}");
        let queue = started_sqs("CreateQueue", &json!({"QueueName": name}));
        let queue_url = queue["QueueUrl"].as_str().unwrap_or_default().to_string();
        let attributes = started_sqs(
            "GetQueueAttributes",
            &json!({"QueueUrl": queue_url, "AttributeNames": ["QueueArn"]}),
        );
        let queue_arn = attributes["Attributes"]["QueueArn"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let policy = json!({
            "Version": "2012-10-17",
            "Statement": [{
                "Effect": "Allow",
                "Principal": {"Service": "sns.amazonaws.com"},
                "Action": "sqs:SendMessage",
                "Resource": queue_arn,
            }],
        })
        .to_string();
        started_sqs(
            "SetQueueAttributes",
            &json!({"QueueUrl": queue_url, "Attributes": {"Policy": policy}}),
        );

        let topic = element(&started_sns("CreateTopic", &[("Name", &name)]), "TopicArn");
        let subscription = element(
            &started_sns(
                "Subscribe",
                &[
                    ("TopicArn", &topic),
                    ("Protocol", "sqs"),
                    ("Endpoint", &queue_arn),
                    ("ReturnSubscriptionArn", "true"),
                ],
            ),
            "SubscriptionArn",
        );
        started_sns("Publish", &[("TopicArn", &topic), ("Message", "a started body")]);

        let received = started_sqs(
            "ReceiveMessage",
            &json!({"QueueUrl": queue_url, "MaxNumberOfMessages": 10, "WaitTimeSeconds": 2}),
        );
        let body = received["Messages"][0]["Body"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no delivered notification in {received}"))
            .to_string();
        let envelope: Value = serde_json::from_str(&body).expect("the envelope is JSON");
        let unsubscribe_url = envelope["UnsubscribeURL"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no UnsubscribeURL in {envelope}"))
            .to_string();
        let rest = unsubscribe_url
            .split_once("://")
            .map_or(unsubscribe_url.as_str(), |(_scheme, rest)| rest);
        let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
        let path = format!("/{path}");
        let (status, answered) = match presents {
            Presents::ASignatureOverThisRequest => emulator
                .call_at(authority, "sns", "GET", &path, &[], Vec::new())
                .unwrap_or_else(|error| panic!("case {case:?}: {error}")),
            Presents::ASignatureThatDoesNotVerify => emulator.unsigned(
                authority,
                "GET",
                &path,
                &[("authorization", FORGED_SIGNATURE)],
                Vec::new(),
            ),
            Presents::APresignedQuery => emulator.unsigned(
                authority,
                "GET",
                &format!("{path}&{PRESIGNED_QUERY}"),
                &[],
                Vec::new(),
            ),
            // The form a client writes with no credential of its own: on this emulator the
            // link is dialled as it was handed out.
            _ => emulator.unsigned(authority, "GET", &path, &[], Vec::new()),
        };
        if !performs {
            assert_ne!(
                status, 200,
                "case {case:?}: a credential the front door cannot verify must not perform the \
                 call {unsubscribe_url:?} writes, got {status} / {answered}; the log:\n{}",
                emulator.log()
            );
            let listed = started_sns("ListSubscriptionsByTopic", &[("TopicArn", &topic)]);
            assert_eq!(
                opt_element(&listed, "SubscriptionArn").as_deref(),
                Some(subscription.as_str()),
                "case {case:?}: the refused visit must have ended nothing, got {listed}"
            );
            continue;
        }
        assert_eq!(
            status, 200,
            "case {case:?}: following {unsubscribe_url:?} must perform the unsubscribe it \
             writes, got {status} / {answered}; the log:\n{}",
            emulator.log()
        );
        assert!(
            answered.contains(UNSUBSCRIBE_RESPONSE),
            "case {case:?}: expected the {UNSUBSCRIBE_RESPONSE:?} document, got {answered}"
        );
        // Nothing holds this subscription once the visit has ended it: its endpoint is a QUEUE,
        // so no final cancellation carrying a token that could restore it was POSTed anywhere,
        // and the topic reports it no more.
        let listed = started_sns("ListSubscriptionsByTopic", &[("TopicArn", &topic)]);
        assert_eq!(
            opt_element(&listed, "SubscriptionArn"),
            None,
            "case {case:?}: the followed link must have ended {subscription:?}, got {listed}"
        );
    }
}
