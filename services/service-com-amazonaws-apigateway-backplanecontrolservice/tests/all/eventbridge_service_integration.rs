// SPDX-License-Identifier: CC0-1.0

//! What a deployed method whose `AWS` integration names an AMAZON EVENTBRIDGE action answers,
//! end to end over the wire — and what the bus then delivers to the queue a rule targets.
//!
//! RULE: an `AWS` integration "integrat[es] the API method request with an AWS service action"
//! (`IntegrationType`) named by its `uri`
//! (`arn:aws:apigateway:{region}:{subdomain}:action/{service_api}`, `Integration$uri`), and a
//! JSON-RPC api names its operation in `X-Amz-Target` and carries every input of it in a JSON
//! document body — so a method whose `uri` names an action of the EVENT-BUS api is served by
//! MAKING that operation against the service that owns the bus, with the rendered request
//! template as its input document, authorized as `events:{Action}` on the resource that document
//! names, and the method response carries what that service answered, mapped by the integration
//! response its status selects. Nothing of the answer is invented: a publication the service
//! accepted is afterwards visible as the event every matching rule delivered to its targets, and
//! a refusal — of the caller's document or of the role the call was made under — is the one that
//! service words.
//!
//! The rows differ along what the rule generalises over: WHICH action of the api the `uri` names
//! (the publication, a read of a bus, a listing of its rules), WHICH bus the rendered document
//! addresses (a bus the account created, and the implicit default bus the document names no bus
//! for), HOW MANY entries one publication carries (one, a batch, and one batch past the
//! `Entries` bound the model declares), and whether the role the integration is made under holds
//! the grant for the call.
//!
//! The grant for the publication is written on the BUSES rather than on a wildcard, which is the
//! form a client writes it in: `PutEvents` carries its event in `Entries` and names no resource
//! of its own (`smithy_query(query="operation", operation="PutEvents",
//! model_path="services/service-com-amazonaws-eventbridge-awsevents/smithy-model/\
//! com-amazonaws-eventbridge-awsevents.json")` declares `Entries` and `EndpointId` and nothing
//! else), so what decides such a call is whether the role's policies allow the ACTION at all.

use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};

use crate::dynamodb_service_integration::given_role;
use crate::execute_api_data_plane::{
    deploy, integration_response, method_response, put_integration, put_method,
};
use crate::rest_api_lifecycle::{
    create_api, gateway_with_eventbridge_sqs_and_iam, resource_under, string_member, Gateway,
};
use crate::sns_service_integration::{drained, sqs_ok};

/// The region every request of this suite is addressed in.
const REGION: &str = "us-east-1";

/// The account this emulator serves, which is the account every ARN below is scoped to.
const ACCOUNT: &str = "000000000000";

/// The stage the api is deployed to.
const STAGE: &str = "live";

/// The media type the event-bus api's `awsJson1_1` wire form carries.
const JSON_RPC: &str = "application/x-amz-json-1.1";

/// The media type the method requests and the templates below are written for.
const JSON: &str = "application/json";

/// The bus the account creates, which the rendered documents of most rows address.
const BUS: &str = "stage-integration-bus";

/// The bus a document that names none addresses: EventBridge's implicit default bus, written out
/// here rather than imported so a wrong constant in the implementation cannot make a row pass.
const DEFAULT_BUS: &str = "default";

/// The queue the rule on the created bus targets.
const BUS_QUEUE: &str = "stage-integration-bus-target";

/// The queue the rule on the default bus targets.
const DEFAULT_QUEUE: &str = "stage-integration-default-target";

/// The `Source` and `DetailType` every published entry carries, and the two the rules match on.
const SOURCE: &str = "com.example.stage-integration";
const DETAIL_TYPE: &str = "Order Created";

/// The service principal EventBridge delivers to a resource-policy target as.
const SERVICE_PRINCIPAL: &str = "events.amazonaws.com";

/// A role the integrations name as their `credentials`, which API Gateway may assume and whose
/// policies allow the calls the granted rows make.
const ROLE: &str = "apigateway-events";

/// A role that may be assumed but holds no grant for the publication, so the service refuses it.
const UNGRANTED_ROLE: &str = "apigateway-events-ungranted";

/// The session API Gateway opens when it assumes an integration's role, which is the identity a
/// refusal names. Written out here rather than imported, for the reason the bus name is.
const ROLE_SESSION: &str = "BackplaneAssumeRoleSession";

/// The most entries one `PutEvents` request may carry: `Entries` is `@length(min: 1, max: 10)`
/// (`smithy_query(query="operation", operation="PutEvents")` on that service's model).
const MAX_ENTRIES: usize = 10;

/// How long a row that EXPECTS a delivery looks for it. Generous, because what it waits for is a
/// condition rather than a span.
const DELIVERY_DEADLINE: Duration = Duration::from_secs(60);

/// How long a row that expects NO delivery keeps looking before concluding none was made. A
/// bound on an ABSENCE, so it is the one span a slow host may spend without changing the
/// verdict: the delivered rows prove the same wiring delivers in a fraction of it.
const WITHHELD_WINDOW: Duration = Duration::from_secs(3);

/// How long the loops below pause between two looks at a queue.
const POLL_PAUSE: Duration = Duration::from_millis(50);

/// The ARN of the event bus `name`, in the form this api publishes one in: the resource field
/// `event-bus/{name}`, which the `@pattern` of `EventBusNameOrArn` states
/// (`^(arn:aws[\w-]*:events:[a-z]+-[a-z]+-[\w-]+:[0-9]{12}:event-bus\/)?…`), and which is also
/// the form an identity-based policy for one is written on.
fn bus_arn(name: &str) -> String {
    format!("arn:aws:events:{REGION}:{ACCOUNT}:event-bus/{name}")
}

/// Call one Amazon EventBridge operation on the same router, as a client's SDK sends it.
async fn events(gateway: &Gateway, operation: &str, body: Value) -> (u16, Value) {
    let host = format!("events.{REGION}.amazonaws.com");
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", &host)
        .header("content-type", JSON_RPC)
        .header("x-amz-target", format!("AWSEvents.{operation}"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/events\
                 /aws4_request, SignedHeaders=host, Signature=0"
            ),
        )
        .body(Bytes::from(body.to_string()))
        .expect("a well-formed request");
    let response = gateway.send(request).await;
    let status = response.status().as_u16();
    let payload = response.into_body().to_vec();
    (status, serde_json::from_slice(&payload).unwrap_or(Value::Null))
}

/// One EventBridge call that has to succeed, answering its body.
async fn events_ok(gateway: &Gateway, case: &str, operation: &str, body: Value) -> Value {
    let (status, answered) = events(gateway, operation, body).await;
    assert_eq!(
        status, 200,
        "setup {case:?}: expected HTTP 200 from {operation}, got {status} with {answered}"
    );
    answered
}

/// A queue called `name`, carrying the policy a rule's queue target needs — the service
/// principal allowed `sqs:SendMessage` on that queue, which is what "EventBridge relies on
/// resource-based policies" (`PutTargets`) means for a queue. Answers its url and its ARN.
async fn given_queue(gateway: &Gateway, name: &str) -> (String, String) {
    let url = string_member(
        &sqs_ok(gateway, name, "CreateQueue", json!({ "QueueName": name })).await,
        "QueueUrl",
        name,
    );
    let attributes = sqs_ok(
        gateway,
        name,
        "GetQueueAttributes",
        json!({ "QueueUrl": url, "AttributeNames": ["QueueArn"] }),
    )
    .await;
    let arn = string_member(
        attributes.get("Attributes").unwrap_or(&Value::Null),
        "QueueArn",
        name,
    );
    sqs_ok(
        gateway,
        name,
        "SetQueueAttributes",
        json!({
            "QueueUrl": url,
            "Attributes": {
                "Policy": json!({
                    "Version": "2012-10-17",
                    "Statement": [{
                        "Sid": "AllowEventBridge",
                        "Effect": "Allow",
                        "Principal": { "Service": SERVICE_PRINCIPAL },
                        "Action": "sqs:SendMessage",
                        "Resource": arn,
                    }],
                })
                .to_string(),
            },
        }),
    )
    .await;
    (url, arn)
}

/// A rule on `bus` matching this suite's source and detail type, with the queue at `queue_arn`
/// as its one target.
async fn given_rule(gateway: &Gateway, bus: &str, rule: &str, queue_arn: &str) {
    let mut put = json!({
        "Name": rule,
        "EventPattern": json!({
            "source": [SOURCE],
            "detail-type": [DETAIL_TYPE],
        })
        .to_string(),
    });
    let mut targets = json!({
        "Rule": rule,
        "Targets": [{ "Id": "queue", "Arn": queue_arn }],
    });
    if bus != DEFAULT_BUS {
        put["EventBusName"] = json!(bus);
        targets["EventBusName"] = json!(bus);
    }
    events_ok(gateway, rule, "PutRule", put).await;
    let answered = events_ok(gateway, rule, "PutTargets", targets).await;
    assert_eq!(
        answered["FailedEntryCount"],
        json!(0),
        "setup PutTargets({rule:?}): expected the target to be accepted, got {answered}"
    );
}

/// What the integration request's template renders as the operation's input document.
#[derive(Clone, Copy)]
enum Document {
    /// A publication of `count` entries onto `bus` — the DEFAULT bus when it is `None`, which
    /// such a document names no bus member for at all. Each entry's detail carries its index,
    /// except a single-entry publication, whose detail carries the ticket the request was
    /// addressed with.
    Publish {
        bus: Option<&'static str>,
        count: usize,
    },
    /// A read of the bus `0`.
    DescribeBus(&'static str),
    /// A listing of the rules on the bus `0`.
    ListRules(&'static str),
}

impl Document {
    /// The `requestTemplates` entry that renders it.
    fn template(self) -> String {
        match self {
            Self::Publish { bus, count } => {
                let named = match bus {
                    Some(bus) => format!(r#""EventBusName":"{bus}","#),
                    None => String::new(),
                };
                // The `Detail` member is itself a JSON STRING carrying a JSON document, so its
                // braces and quotes are escaped inside the document the template renders.
                let entries: Vec<String> = (0..count)
                    .map(|index| {
                        let detail = match count {
                            1 => r#"{\"ticket\":\"$input.params('ticket')\"}"#.to_string(),
                            _ => format!(r#"{{\"index\":{index}}}"#),
                        };
                        format!(
                            r#"{{"Source":"{SOURCE}","DetailType":"{DETAIL_TYPE}",{named}"#
                        ) + &format!(r#""Detail":"{detail}"}}"#)
                    })
                    .collect();
                format!(r#"{{"Entries":[{}]}}"#, entries.join(","))
            }
            Self::DescribeBus(bus) => format!(r#"{{"Name":"{bus}"}}"#),
            Self::ListRules(bus) => format!(r#"{{"EventBusName":"{bus}"}}"#),
        }
    }
}

/// Where a row's publication is delivered, and how many messages arrive there.
#[derive(Clone, Copy)]
enum Delivered {
    /// Nothing is delivered anywhere: the call was refused, so no event was published.
    Nothing,
    /// `count` messages reach the queue of the bus the row addressed.
    ToBusQueue(usize),
    /// `count` messages reach the queue of the default bus's rule.
    ToDefaultQueue(usize),
}

/// One method of the api: the path it is reached by, the action its integration names, the
/// document its template renders, the role the call is made under, and what the row expects of
/// the answer and of the queues afterwards.
struct Row {
    case: &'static str,
    path_part: &'static str,
    /// The operation the `action` form of the `uri` names.
    action: &'static str,
    document: Document,
    /// Whether the integration names the role that may publish, or the one that may not.
    granted: bool,
    /// The last path segment the invoke addresses, which a single-entry publication's detail
    /// reads its ticket out of.
    ticket: &'static str,
    /// The status the caller is answered with.
    expected_status: u16,
    /// Fragments the answered body carries.
    expected_body: &'static [&'static str],
    delivered: Delivered,
}

/// The methods this suite deploys, in the order the invokes below run them.
const ROWS: &[Row] = &[
    Row {
        case: "a publication of one entry onto the bus the account created",
        path_part: "publish",
        action: "PutEvents",
        document: Document::Publish {
            bus: Some(BUS),
            count: 1,
        },
        granted: true,
        ticket: "ticket-1",
        expected_status: 200,
        expected_body: &[r#""FailedEntryCount":0"#, "EventId"],
        delivered: Delivered::ToBusQueue(1),
    },
    Row {
        case: "a publication of a batch onto the default bus, which the document names no bus \
               member for",
        path_part: "publish-default",
        action: "PutEvents",
        document: Document::Publish {
            bus: None,
            count: 3,
        },
        granted: true,
        ticket: "unused",
        expected_status: 200,
        expected_body: &[r#""FailedEntryCount":0"#, "EventId"],
        delivered: Delivered::ToDefaultQueue(3),
    },
    Row {
        case: "a publication of the largest batch the Entries bound admits",
        path_part: "publish-full-batch",
        action: "PutEvents",
        document: Document::Publish {
            bus: Some(BUS),
            count: MAX_ENTRIES,
        },
        granted: true,
        ticket: "unused",
        expected_status: 200,
        expected_body: &[r#""FailedEntryCount":0"#, "EventId"],
        delivered: Delivered::ToBusQueue(MAX_ENTRIES),
    },
    Row {
        case: "a read of the bus, another action of the same api, whose answer is the service's \
               own report of it",
        path_part: "describe",
        action: "DescribeEventBus",
        document: Document::DescribeBus(BUS),
        granted: true,
        ticket: "unused",
        expected_status: 200,
        expected_body: &[BUS],
        delivered: Delivered::Nothing,
    },
    Row {
        case: "a listing of the bus's rules, whose document names no resource of its own",
        path_part: "rules",
        action: "ListRules",
        document: Document::ListRules(BUS),
        granted: true,
        ticket: "unused",
        expected_status: 200,
        expected_body: &["Rules", "stage-integration-bus-rule"],
        delivered: Delivered::Nothing,
    },
    Row {
        case: "a publication one entry past the bound the Entries member declares, which the \
               service refuses whole",
        path_part: "publish-over-the-bound",
        action: "PutEvents",
        document: Document::Publish {
            bus: Some(BUS),
            count: MAX_ENTRIES + 1,
        },
        granted: true,
        ticket: "unused",
        expected_status: 400,
        expected_body: &[
            "ValidationException",
            "Member must have length less than or equal to 10",
        ],
        delivered: Delivered::Nothing,
    },
    Row {
        case: "a publication the integration's role may not make, refused on the bus resource \
               the api is about",
        path_part: "denied",
        action: "PutEvents",
        document: Document::Publish {
            bus: Some(BUS),
            count: 1,
        },
        granted: false,
        ticket: "ticket-denied",
        expected_status: 400,
        expected_body: &[
            "AccessDeniedException",
            "events:PutEvents",
            // The resource is the api's own type-scoped wildcard, because a publication names
            // no resource of its own.
            "arn:aws:events:us-east-1:000000000000:event-bus/*",
            ROLE_SESSION,
        ],
        delivered: Delivered::Nothing,
    },
];

/// Stand one method up on `{path_part}/{ticket}`: the method, its `AWS` integration to the row's
/// action, and the two integration responses that map what the service answers — the success
/// branch, passed through, and the 4xx branch, which carries the service's own refusal.
async fn given_method(gateway: &Gateway, api: &str, root: &str, row: &Row, role: &str) {
    let parent = resource_under(gateway, api, root, row.path_part).await;
    let resource = resource_under(gateway, api, &parent, "{ticket}").await;
    put_method(
        gateway,
        api,
        &resource,
        "POST",
        json!({
            "authorizationType": "NONE",
            "requestParameters": { "method.request.path.ticket": true },
        }),
    )
    .await;
    put_integration(
        gateway,
        api,
        &resource,
        "POST",
        json!({
            "type": "AWS",
            "httpMethod": "POST",
            "uri": format!("arn:aws:apigateway:{REGION}:events:action/{}", row.action),
            "credentials": role,
            "requestTemplates": { JSON: row.document.template() },
        }),
    )
    .await;
    for (status, pattern) in [("200", None), ("400", Some(r"4\d{2}"))] {
        method_response(gateway, api, &resource, "POST", status, json!({})).await;
        let mut response = json!({ "responseTemplates": { JSON: "$input.body" } });
        if let Some(pattern) = pattern {
            response["selectionPattern"] = json!(pattern);
        }
        integration_response(gateway, api, &resource, "POST", status, response).await;
    }
}

/// Issue one invoke of the api's deployed stage at `path`, as a client of a public method sends
/// it: no credential at all, on the api's own host.
async fn invoke(gateway: &Gateway, api: &str, path: &str) -> (u16, String) {
    let host = format!("{api}.execute-api.{REGION}.amazonaws.com");
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("https://{host}/{STAGE}{path}"))
        .header("host", &host)
        .header("content-type", JSON)
        .body(Bytes::from_static(b"{}"))
        .expect("the invoke request is well formed");
    let response = gateway.send(request).await;
    let status = response.status().as_u16();
    let body = String::from_utf8_lossy(&response.into_body()).into_owned();
    (status, body)
}

/// Look at the queue at `url` until it has handed over `expected` messages or the deadline
/// passes, answering their bodies. A condition rather than a span: nothing here asserts how long
/// a delivery took.
async fn awaited(gateway: &Gateway, case: &str, url: &str, expected: usize) -> Vec<String> {
    let deadline = Instant::now() + DELIVERY_DEADLINE;
    let mut bodies: Vec<String> = Vec::new();
    while bodies.len() < expected && Instant::now() < deadline {
        bodies.extend(
            drained(gateway, case, url)
                .await
                .into_iter()
                .map(|(body, _)| body),
        );
        if bodies.len() < expected {
            tokio::time::sleep(POLL_PAUSE).await;
        }
    }
    bodies
}

/// Assert that NOTHING reaches either queue while the window lasts.
async fn nothing_delivered(gateway: &Gateway, case: &str, queues: [&str; 2]) {
    let watching = Instant::now();
    while watching.elapsed() < WITHHELD_WINDOW {
        for url in queues {
            let messages = drained(gateway, case, url).await;
            assert!(
                messages.is_empty(),
                "case {case:?}: a call that published nothing reaches no target, got {messages:?}"
            );
        }
        tokio::time::sleep(POLL_PAUSE).await;
    }
}

/// The `detail` documents of the delivered envelopes, in the order the bodies were read.
fn details(case: &str, bodies: &[String]) -> Vec<Value> {
    bodies
        .iter()
        .map(|body| {
            let envelope: Value = serde_json::from_str(body)
                .unwrap_or_else(|error| panic!("case {case:?}: {body:?} is not JSON: {error}"));
            assert_eq!(
                envelope["source"].as_str(),
                Some(SOURCE),
                "case {case:?}: expected the published source in {body:?}"
            );
            assert_eq!(
                envelope["detail-type"].as_str(),
                Some(DETAIL_TYPE),
                "case {case:?}: expected the published detail type in {body:?}"
            );
            envelope
                .get("detail")
                .cloned()
                .unwrap_or_else(|| panic!("case {case:?}: no detail in {body:?}"))
        })
        .collect()
}

#[tokio::test]
async fn an_aws_integration_naming_an_event_bus_action_makes_that_call_against_the_owning_service()
{
    let gateway = gateway_with_eventbridge_sqs_and_iam();

    let (bus_queue, bus_queue_arn) = given_queue(&gateway, BUS_QUEUE).await;
    let (default_queue, default_queue_arn) = given_queue(&gateway, DEFAULT_QUEUE).await;
    events_ok(&gateway, "CreateEventBus", "CreateEventBus", json!({ "Name": BUS })).await;
    given_rule(&gateway, BUS, "stage-integration-bus-rule", &bus_queue_arn).await;
    given_rule(
        &gateway,
        DEFAULT_BUS,
        "stage-integration-default-rule",
        &default_queue_arn,
    )
    .await;

    // The granted role holds the publication on the two BUSES by their own ARNs — the form a
    // client writes that grant in — and the two read actions on every resource of the api.
    let granted = given_role(
        &gateway,
        ROLE,
        json!({
            "Version": "2012-10-17",
            "Statement": [
                {
                    "Effect": "Allow",
                    "Action": "events:PutEvents",
                    "Resource": [bus_arn(BUS), bus_arn(DEFAULT_BUS)],
                },
                {
                    "Effect": "Allow",
                    "Action": ["events:DescribeEventBus", "events:ListRules"],
                    "Resource": "*",
                },
            ],
        }),
    )
    .await;
    let ungranted = given_role(
        &gateway,
        UNGRANTED_ROLE,
        json!({
            "Version": "2012-10-17",
            "Statement": [{
                "Effect": "Allow",
                "Action": "events:DescribeEventBus",
                "Resource": "*",
            }],
        }),
    )
    .await;

    let (api, root) = create_api(&gateway, "events-integration").await;
    for row in ROWS {
        let role = if row.granted { &granted } else { &ungranted };
        given_method(&gateway, &api, &root, row, role).await;
    }
    deploy(&gateway, &api, STAGE).await;

    for row in ROWS {
        let case = row.case;
        let path = format!("/{}/{}", row.path_part, row.ticket);
        let (status, body) = invoke(&gateway, &api, &path).await;
        assert_eq!(
            status, row.expected_status,
            "case {case:?}: expected HTTP {}, got {status} with {body:?}",
            row.expected_status
        );
        for fragment in row.expected_body {
            assert!(
                body.contains(fragment),
                "case {case:?}: expected a body carrying {fragment:?}, got {body:?}"
            );
        }
        match row.delivered {
            Delivered::Nothing => {
                nothing_delivered(&gateway, case, [&bus_queue, &default_queue]).await;
            }
            Delivered::ToBusQueue(count) | Delivered::ToDefaultQueue(count) => {
                let (url, other) = match row.delivered {
                    Delivered::ToDefaultQueue(_) => (&default_queue, &bus_queue),
                    _ => (&bus_queue, &default_queue),
                };
                let bodies = awaited(&gateway, case, url, count).await;
                assert_eq!(
                    bodies.len(),
                    count,
                    "case {case:?}: expected the {count} entries this row published to reach the \
                     rule's queue, got {bodies:?}"
                );
                let mut carried = details(case, &bodies);
                let mut expected: Vec<Value> = match count {
                    1 => vec![json!({ "ticket": row.ticket })],
                    _ => (0..count).map(|index| json!({ "index": index })).collect(),
                };
                let key = |value: &Value| value.to_string();
                carried.sort_by_key(key);
                expected.sort_by_key(key);
                assert_eq!(
                    carried, expected,
                    "case {case:?}: expected the details the template rendered, got {carried:?}"
                );
                // The event went only to the rule that matched it: the OTHER bus's rule has no
                // target of this row's event, so its queue stays empty.
                let stray = drained(&gateway, case, other).await;
                assert!(
                    stray.is_empty(),
                    "case {case:?}: expected the other bus's queue to stay empty, got {stray:?}"
                );
            }
        }
    }
}
