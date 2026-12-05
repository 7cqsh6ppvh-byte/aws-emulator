// SPDX-License-Identifier: CC0-1.0

//! What a client reads when a deployed method whose integration is of type `AWS` names a
//! QUEUE action and Amazon SQS REFUSES the call: the document that service's own api
//! answered, forwarded by the stage.
//!
//! RULE: an `AWS` integration's method response is the INTEGRATED SERVICE'S OWN ANSWER —
//! "for all other HTTP and AWS back ends, the HTTP status code is matched"
//! (`IntegrationResponse$selectionPattern`), and with no response template the backend's own
//! bytes and media type are what the caller gets. The call this stage places against Amazon
//! SQS is placed in that api's legacy QUERY form (an `application/x-www-form-urlencoded`
//! body whose `Action` field names the operation — which is why an integration to a queue
//! carries a request template that renders that form), and that api is served as JSON, so
//! the answer is the query ENVELOPE carried as a JSON document:
//! `{"{Action}Response":{"{Action}Result":…,"ResponseMetadata":{"RequestId":…}}}` for a call
//! it served, and `{"Error":{"Type":…,"Code":…,"Message":…},"RequestId":…}` for one it
//! refused. So the triple a client extracts with a JSON parser — the fault side, the legacy
//! query code and the sentence — is the queue service's own, whatever the class of the
//! refusal, and a refused call leaves the queue holding nothing.
//!
//! Only a cross-service suite can pin this: the queues, the classes of refusal and their
//! sentences are Amazon SQS's, the role that lets the call be made is IAM's, and the api,
//! the stage and the integration are API Gateway's.
//!
//! The rows vary what the rule generalises over: the CLASS of the refusal and the LAYER it
//! comes from — a required member the request left out (the FIFO `MessageGroupId`, and the
//! `MessageBody` itself), a value the action does not take, a queue the account does not
//! have, and an `Action` that api does not publish at all, which is refused by its routing
//! rather than by a handler — plus the SERVED call, whose document is the same envelope's
//! other form. Each row also pins that the queue holds only what the served rows sent.

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_sqs_amazonsqs::scaffolded::MISSING_PARAMETER;
use service_com_amazonaws_sqs_amazonsqs::state::QUEUE_DOES_NOT_EXIST_IN_THIS_VERSION;

use crate::events_rest_api_stage_target::{
    apigw, emulator, policy, queue, resource, role, sqs, APIGATEWAY_TRUST, JSON, REGION, STAGE,
};

/// The `Type` the error document carries for a refusal the CALLER caused, which every row
/// below is.
const SENDER_FAULT: &str = "Sender";

/// The media type the queue api's documents are carried under, which is what the stage
/// forwards with the body.
const JSON_CONTENT_TYPE: &str = "application/json";

/// The legacy query code Amazon SQS's model binds to the class of a queue that does not
/// exist: `smithy_query(query="shape", shape="QueueDoesNotExist",
/// model_path="services/service-com-amazonaws-sqs-amazonsqs/smithy-model/com-amazonaws-sqs-amazonsqs.json")`
/// gives it as that shape's `awsQueryError.code`, which is the code a client of the query
/// form of this api reads.
const NON_EXISTENT_QUEUE: &str = "AWS.SimpleQueueService.NonExistentQueue";

/// The class Amazon SQS answers a message body carrying a character it will not take:
/// "if a message contains characters outside the allowed set, Amazon SQS rejects the message
/// and returns an InvalidMessageContents error" (`SendMessageRequest$MessageBody`).
const INVALID_MESSAGE_CONTENTS: &str = "InvalidMessageContents";

/// The class every AWS Query api answers a request whose `Action` it does not publish, and
/// the sentence it words it with — the action named, and the statement that it is not one of
/// this web service's.
const INVALID_ACTION: &str = "InvalidAction";

/// The action the unpublished-action row names, which no operation of this api is.
const UNPUBLISHED_ACTION: &str = "NotAnAction";

/// The group every FIFO row that names one sends under.
const GROUP: &str = "orders";

/// How Amazon SQS states that a required parameter carried no value: fixed text naming the
/// member the request has to carry, which is the one wording that class has.
fn missing_parameter_sentence(member: &str) -> String {
    format!("The request must contain the parameter {member}.")
}

/// What one request to the deployed stage answered.
struct Answer {
    status: u16,
    content_type: Option<String>,
    text: String,
}

/// One request to the api's own invoke endpoint — the host
/// `{rest-api-id}.execute-api.{region}.amazonaws.com` — carrying no credential at all, as a
/// client of a public method sends it.
async fn invoke(router: &MultiServiceRouter, api: &str, path: &str, body: &str) -> Answer {
    let host = format!("{api}.execute-api.{REGION}.amazonaws.com");
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("https://{host}/{STAGE}{path}"))
        .header("host", &host)
        .header("content-type", JSON)
        .body(Bytes::from(body.to_string()))
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    Answer {
        status: response.status().as_u16(),
        content_type: response
            .headers()
            .get("content-type")
            .and_then(|value| value.to_str().ok())
            .map(ToString::to_string),
        text: String::from_utf8_lossy(response.body()).to_string(),
    }
}

/// The statuses every method below declares an integration response for: the default (no
/// pattern) for a success and one per class of refusal, so what a client sees is the status
/// the queue service answered rather than one status for every outcome. None of them
/// declares a response template, so the body is the backend's own.
const MAPPED_STATUSES: &[(&str, Option<&str>)] = &[
    ("200", None),
    ("400", Some("400")),
    ("403", Some("403")),
    ("500", Some(r"5\d{2}")),
];

/// One `POST /{part}` method whose `AWS` integration renders `template` against the queue
/// `uri` names, under the role `credentials` — answering the resource path it is reached at.
async fn queue_method(
    router: &MultiServiceRouter,
    api: &str,
    root: &str,
    part: &str,
    uri: &str,
    credentials: &str,
    template: &str,
) -> String {
    let resource_id = resource(router, api, root, part).await;
    let method = format!("/restapis/{api}/resources/{resource_id}/methods/POST");
    apigw(
        router,
        part,
        "PUT",
        &method,
        Some(json!({ "authorizationType": "NONE" })),
        201,
    )
    .await;
    apigw(
        router,
        part,
        "PUT",
        &format!("{method}/integration"),
        Some(json!({
            "type": "AWS",
            // `integrationHttpMethod` travels under its `jsonName`, which is what
            // `smithy_query(query="operation",operation="PutIntegration")` reports for it.
            // Every call of a query api is a POST, whatever verb the METHOD carries.
            "httpMethod": "POST",
            "uri": uri,
            "credentials": credentials,
            "requestParameters": {
                "integration.request.header.Content-Type":
                    "'application/x-www-form-urlencoded'",
            },
            "requestTemplates": { JSON: template },
        })),
        201,
    )
    .await;
    for (status, pattern) in MAPPED_STATUSES {
        apigw(
            router,
            part,
            "PUT",
            &format!("{method}/responses/{status}"),
            Some(json!({})),
            201,
        )
        .await;
        let mut response = json!({ "statusCode": status });
        if let Some(pattern) = pattern {
            response["selectionPattern"] = json!(pattern);
        }
        apigw(
            router,
            part,
            "PUT",
            &format!("{method}/integration/responses/{status}"),
            Some(response),
            201,
        )
        .await;
    }
    format!("/{part}")
}

/// One row: the route it is sent through, the body the client sends, and what the queue
/// service owes it — the status, the legacy query code, and the sentence where that class
/// words one with no part of it taken from a recording.
struct Row {
    case: &'static str,
    route: String,
    body: String,
    status: u16,
    code: String,
    sentence: Option<String>,
}

#[tokio::test]
async fn a_stage_forwards_the_queue_services_own_query_document() {
    let router = emulator();

    // The two queues the rows address, created through Amazon SQS's own API: a FIFO queue,
    // whose sends must name a message group, and a standard one.
    let (standard_url, standard_arn) = queue(&router, "the standard queue", "stage-refusals").await;
    let fifo_name = "stage-refusals.fifo";
    let fifo_created = sqs(
        &router,
        "the FIFO queue",
        "CreateQueue",
        &json!({
            "QueueName": fifo_name,
            "Attributes": { "FifoQueue": "true", "ContentBasedDeduplication": "true" },
        }),
    )
    .await;
    let fifo_url = fifo_created["QueueUrl"]
        .as_str()
        .unwrap_or_else(|| panic!("setup CreateQueue({fifo_name}): no QueueUrl in {fifo_created}"))
        .to_string();
    let account = standard_arn
        .split(':')
        .nth(4)
        .unwrap_or_default()
        .to_string();

    // One role this api can assume that may make every queue action of this account, so no
    // row is refused for the role rather than by the queue service.
    let sender = role(
        &router,
        "stage-refusals-sender",
        APIGATEWAY_TRUST,
        Some(&policy(
            "sqs:*",
            &format!("arn:aws:sqs:{REGION}:{account}:*"),
        )),
    )
    .await;

    let created = apigw(
        &router,
        "CreateRestApi",
        "POST",
        "/restapis",
        Some(json!({ "name": "queue-refusals" })),
        201,
    )
    .await;
    let api = created["id"]
        .as_str()
        .unwrap_or_else(|| panic!("setup CreateRestApi: no id in {created}"))
        .to_string();
    let root = created["rootResourceId"]
        .as_str()
        .unwrap_or_else(|| panic!("setup CreateRestApi: no rootResourceId in {created}"))
        .to_string();

    let fifo_uri = format!("arn:aws:apigateway:{REGION}:sqs:path/{account}/{fifo_name}");
    let standard_uri = format!("arn:aws:apigateway:{REGION}:sqs:path/{account}/stage-refusals");
    let absent_uri = format!("arn:aws:apigateway:{REGION}:sqs:path/{account}/never-created");
    let send_template = "Action=SendMessage&MessageBody=$util.urlEncode($input.body)";

    // A send to the FIFO queue that names NO message group, which is the configuration the
    // issue was filed about.
    let ungrouped = queue_method(
        &router,
        &api,
        &root,
        "fifo-ungrouped",
        &fifo_uri,
        &sender,
        send_template,
    )
    .await;
    // The same send naming one, which that queue serves.
    let grouped = queue_method(
        &router,
        &api,
        &root,
        "fifo-grouped",
        &fifo_uri,
        &sender,
        &format!("Action=SendMessage&MessageGroupId={GROUP}&MessageBody=$util.urlEncode($input.body)"),
    )
    .await;
    // The standard queue, which the bad-character and served rows reach.
    let standard = queue_method(
        &router,
        &api,
        &root,
        "standard",
        &standard_uri,
        &sender,
        send_template,
    )
    .await;
    // A send whose rendered form carries the required member with no value at all.
    let empty_body = queue_method(
        &router,
        &api,
        &root,
        "empty-body",
        &standard_uri,
        &sender,
        "Action=SendMessage&MessageBody=",
    )
    .await;
    // A queue this account does not have.
    let absent = queue_method(
        &router,
        &api,
        &root,
        "absent",
        &absent_uri,
        &sender,
        send_template,
    )
    .await;
    // An `Action` this api does not publish at all.
    let unpublished = queue_method(
        &router,
        &api,
        &root,
        "unpublished",
        &standard_uri,
        &sender,
        &format!("Action={UNPUBLISHED_ACTION}"),
    )
    .await;

    apigw(
        &router,
        "CreateDeployment",
        "POST",
        &format!("/restapis/{api}/deployments"),
        Some(json!({ "stageName": STAGE })),
        201,
    )
    .await;

    let refused: Vec<Row> = vec![
        Row {
            case: "a FIFO send naming no message group",
            route: ungrouped.clone(),
            body: "the first order".to_string(),
            status: 400,
            code: MISSING_PARAMETER.to_string(),
            sentence: Some(missing_parameter_sentence("MessageGroupId")),
        },
        Row {
            case: "a FIFO send naming no message group, carrying another body",
            route: ungrouped,
            body: "café — naïve".to_string(),
            status: 400,
            code: MISSING_PARAMETER.to_string(),
            sentence: Some(missing_parameter_sentence("MessageGroupId")),
        },
        Row {
            case: "a send whose message body carries nothing",
            route: empty_body,
            body: String::new(),
            status: 400,
            code: MISSING_PARAMETER.to_string(),
            sentence: Some(missing_parameter_sentence("MessageBody")),
        },
        Row {
            case: "a send carrying a body character the service will not take",
            route: standard.clone(),
            body: "ring\u{7}ring".to_string(),
            status: 400,
            code: INVALID_MESSAGE_CONTENTS.to_string(),
            sentence: None,
        },
        Row {
            case: "a send to a queue this account does not have",
            route: absent,
            body: "for a queue that was never created".to_string(),
            status: 400,
            code: NON_EXISTENT_QUEUE.to_string(),
            sentence: Some(QUEUE_DOES_NOT_EXIST_IN_THIS_VERSION.to_string()),
        },
        Row {
            case: "an Action this api does not publish",
            route: unpublished,
            body: "for no action of this api".to_string(),
            status: 400,
            code: INVALID_ACTION.to_string(),
            sentence: Some(format!(
                "The action {UNPUBLISHED_ACTION} is not valid for this web service."
            )),
        },
    ];

    for row in &refused {
        let answered = invoke(&router, &api, &row.route, &row.body).await;
        let text = &answered.text;
        assert_eq!(
            (answered.status, answered.content_type.as_deref()),
            (row.status, Some(JSON_CONTENT_TYPE)),
            "case {:?}: expected HTTP {} and the media type that api's documents are carried \
             under, got {} with {:?} and {text:?}",
            row.case,
            row.status,
            answered.status,
            answered.content_type
        );
        let document = crate::sqs_query_documents::document(row.case, text);
        let (fault, code, sentence) = crate::sqs_query_documents::refusal(row.case, text);
        assert_eq!(
            (fault.as_str(), code.as_str(), !sentence.is_empty()),
            (SENDER_FAULT, row.code.as_str(), true),
            "case {:?}: expected the fault {SENDER_FAULT:?}, the code {:?} and a sentence, \
             got {text:?}",
            row.case,
            row.code
        );
        assert!(
            document["RequestId"]
                .as_str()
                .is_some_and(|id| !id.is_empty()),
            "case {:?}: expected the document to name the request, got {text:?}",
            row.case
        );
        if let Some(owed) = &row.sentence {
            assert_eq!(
                &sentence, owed,
                "case {:?}: expected the sentence that class is worded with, got {text:?}",
                row.case
            );
        }
    }

    // The SERVED call, whose document is the other form of the same envelope.
    let served: Vec<Row> = vec![
        Row {
            case: "a FIFO send naming its message group",
            route: grouped,
            body: "the grouped order".to_string(),
            status: 200,
            code: String::new(),
            sentence: None,
        },
        Row {
            case: "a send to the standard queue",
            route: standard,
            body: "the standard order".to_string(),
            status: 200,
            code: String::new(),
            sentence: None,
        },
    ];
    for row in &served {
        let answered = invoke(&router, &api, &row.route, &row.body).await;
        let text = &answered.text;
        assert_eq!(
            (answered.status, answered.content_type.as_deref()),
            (row.status, Some(JSON_CONTENT_TYPE)),
            "case {:?}: expected HTTP {} and the media type that api's documents are carried \
             under, got {} with {:?} and {text:?}",
            row.case,
            row.status,
            answered.status,
            answered.content_type
        );
        let document = crate::sqs_query_documents::document(row.case, text);
        let result = &document["SendMessageResponse"]["SendMessageResult"];
        assert!(
            result["MessageId"].as_str().is_some_and(|id| !id.is_empty())
                && result["MD5OfMessageBody"]
                    .as_str()
                    .is_some_and(|digest| !digest.is_empty()),
            "case {:?}: expected the id the queue minted and the digest of the body, under the \
             operation's own envelope, got {text:?}",
            row.case
        );
        assert!(
            document["SendMessageResponse"]["ResponseMetadata"]["RequestId"]
                .as_str()
                .is_some_and(|id| !id.is_empty()),
            "case {:?}: expected the envelope to name the request, got {text:?}",
            row.case
        );
    }

    // What each queue HOLDS: only the message its served row sent, because a refused call
    // enqueues nothing.
    for (case, url, expected) in [
        (
            "the FIFO queue after its refused and served sends",
            &fifo_url,
            "the grouped order",
        ),
        (
            "the standard queue after its refused and served sends",
            &standard_url,
            "the standard order",
        ),
    ] {
        let held = sqs(
            &router,
            case,
            "ReceiveMessage",
            &json!({ "QueueUrl": url, "MaxNumberOfMessages": 10 }),
        )
        .await;
        let bodies: Vec<String> = held
            .get("Messages")
            .and_then(Value::as_array)
            .map(|messages| {
                messages
                    .iter()
                    .filter_map(|message| message.get("Body").and_then(Value::as_str))
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        assert_eq!(
            bodies,
            vec![expected.to_string()],
            "case {case:?}: expected only the message the served row sent, got {held}"
        );
    }
}
