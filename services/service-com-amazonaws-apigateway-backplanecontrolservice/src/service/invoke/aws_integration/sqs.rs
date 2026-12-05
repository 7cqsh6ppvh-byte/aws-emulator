// SPDX-License-Identifier: CC0-1.0

//! The `AWS` integration whose `uri` names AMAZON SQS: how a method request becomes one
//! queue action, made in process.
//!
//! `Integration$uri` gives the form that action is named in —
//! `arn:aws:apigateway:{region}:{subdomain.service|service}:path|action/{service_api}` — and
//! Amazon SQS publishes ONE api over TWO wire protocols: the JSON one a modern SDK sends,
//! and the AWS QUERY protocol, whose request names its action in an `Action` field and that
//! action's inputs in the other fields of an `application/x-www-form-urlencoded` body. That
//! query form is why an integration to a queue carries a request template that renders it,
//! and its fields are read from the three places an `AWS` integration puts them — the
//! `uri`'s own `action/{Action}&{name}={value}` pairs, the query string the integration
//! maps, and the rendered request template — through the one reading of that wire form this
//! plane holds for every query api it calls ([`super::query_form`]).
//!
//! WHICH call those fields name is this module's own:
//!
//! * the ACTION is the `action` form's own name, else the `Action` field the integration
//!   request carries;
//! * the QUEUE is the `path/{account-id}/{queue-name}` form of the `uri`, which is Amazon
//!   SQS's own REST path for a queue, else the `QueueUrl` field of that request — and it is
//!   the resource the call is authorized on.
//!
//! The call is then made as that api's query form carries it: the fields this request named,
//! written back out as a form body beside the `Action` it names, the api `Version` every
//! such request states and the `QueueUrl` that names the queue the configuration addressed,
//! posted to the service's root THROUGH THE EMULATOR this service runs within, over the
//! in-process transport `OperationContext::callback` hands a handler
//! ([`super::answered_in_process`]). Nothing is invented and no connection is opened, and
//! the fields travel exactly as the integration request spelled them — so an attribute an
//! integration sets on a send (`MessageAttribute.{n}.Name` with its value's members under
//! `MessageAttribute.{n}.Value.`, the form the `MessageAttributes` member's entries take on
//! this wire) reaches the queue as that request named it.
//!
//! What the method response carries is what Amazon SQS answered in process — its status, its
//! media type and its bytes, refusals included — for the integration response to map. So
//! neither the document of a served call (`{"{Action}Response":{"{Action}Result":…`) nor the
//! one of a refused call (`{"Error":{"Type":…,"Code":…,"Message":…}…`) is written here, and a
//! client reading the stage's answer with the parser that api's documents owe reads
//! the same document it would have read from the service itself.
//!
//! Which ACTIONS are performed is therefore not a list this module keeps: an action the
//! `uri` or the integration request names is the call that is made, and an action that api
//! does not publish is refused BY IT, in its own words, rather than by a second reading of
//! its surface here.
//!
//! Who the call is made as — the role `Integration$credentials` names — and what a role that
//! may not make it earns is the one rule the parent module states for every `AWS`
//! integration, and this module only names the action it is authorized as
//! ([`QueueCall::iam_action`]), the resource it is authorized on ([`QueueCall::queue_arn`])
//! and the refusal ([`access_denied`]).

use std::collections::BTreeMap;

use ::smithy_server_runtime::OperationContext;

use crate::ops::types::GetIntegrationOutput;

use super::super::{MethodRequest, UnservedIntegration};
use super::query_form;
use super::{
    named_service, query_json_error_answer, substituted, unanswered, Answered, ACCESS_DENIED_CODE,
    ACCESS_DENIED_STATUS, ACTION_FORM_PREFIX, APIGATEWAY_VENDOR, PATH_FORM_PREFIX,
};

/// The subdomain field that names Amazon SQS, from the form `Integration$uri` documents.
/// It is this service's `endpointPrefix` and its `sigv4Name`
/// (`smithy_query(query="service_info",model_path="services/
/// service-com-amazonaws-sqs-amazonsqs/smithy-model/com-amazonaws-sqs-amazonsqs.json")`), so
/// it names the host the call is made at and the name it is signed under too.
const SQS_SUBDOMAIN: &str = "sqs";

/// What Amazon SQS is called in the sentence an integration that reached no answer carries.
const SQS_SERVICE_NAME: &str = "Amazon SQS";

/// The version of the api a query request names itself against, which every such request
/// carries: this service's model version (`2012-11-05`, from the same `service_info`).
const SQS_API_VERSION: &str = "2012-11-05";

/// The media type a query api's request body carries.
const FORM_CONTENT_TYPE: &str = "application/x-www-form-urlencoded";

/// The media-type header as the execution log states it: a header name is case-insensitive on
/// the wire, and the log reports the spelling the header is published under.
const CONTENT_TYPE_HEADER_NAME: &str = "Content-Type";

/// The media type an integration request ASKS to be answered in, and the header it asks in.
///
/// `application/json` is what API Gateway assumes for an integration request a mapping names
/// no media type for, and it is what the integrated api then answers its documents in where
/// it serves more than one serialization — which the queue api does, because its model
/// migrated off the AWS Query protocol (`awsQueryCompatible`) while still serving that
/// protocol's request form. So the document a stage forwards is the JSON one its caller reads
/// with a JSON parser, rather than the XML an old SDK of that api reads.
const ACCEPT_HEADER_NAME: &str = "Accept";
const JSON_CONTENT_TYPE: &str = "application/json";

/// The namespace Amazon SQS publishes its actions under: `sqs:<ApiName>`, which is its
/// `arnNamespace` and the one spelling this tree holds for them.
const SQS_ACTION_PREFIX: &str = "sqs";

/// The field that names the action, which is how the query api carries one.
const ACTION_PARAMETER: &str = "Action";

/// The field that names the api version.
const VERSION_PARAMETER: &str = "Version";

/// The field that names the queue, which every action of a queue takes (`QueueUrl`,
/// required on each of them per `smithy_query(query="operation")`).
const QUEUE_URL_PARAMETER: &str = "QueueUrl";

/// What an `AWS` integration naming Amazon SQS addresses, as its `uri` and the integration
/// request resolve against this call: the queue, the Region of the endpoint the call is made
/// at, the action, and the fields that action's inputs travel in.
#[derive(Debug)]
pub(super) struct QueueCall {
    /// The partition the integration ARN names, which the queue's own ARN carries.
    partition: String,
    /// The Region the integration ARN names, or the api's own when it names none.
    region: String,
    /// The account the queue belongs to, as the queue's url and ARN name one.
    account: String,
    /// The queue's own name.
    queue: String,
    /// The action the call names, by the operation's own name.
    action: String,
    /// The fields of the integration request, by name: every parameter of the query form
    /// this call carries, whichever of the three places it came from.
    parameters: BTreeMap<String, String>,
}

impl QueueCall {
    /// The Region of the service endpoint the call is made at.
    pub(super) fn region(&self) -> &str {
        &self.region
    }

    /// The IAM action a call of it is authorized by: `sqs:{Action}`, the action the request
    /// names under the namespace that service publishes its actions in.
    pub(super) fn iam_action(&self) -> String {
        format!("{SQS_ACTION_PREFIX}:{}", self.action)
    }

    /// The ARN of the queue this call addresses, which is the resource an identity-based
    /// policy grants the action on: an Amazon SQS queue ARN names the queue by its own name
    /// (`arn:{partition}:sqs:{region}:{account}:{name}`).
    pub(super) fn queue_arn(&self) -> String {
        format!(
            "arn:{partition}:sqs:{region}:{account}:{queue}",
            partition = self.partition,
            region = self.region,
            account = self.account,
            queue = self.queue
        )
    }

    /// The url the call addresses the queue by, which is `{endpoint}/{account}/{name}` —
    /// the form `CreateQueue` hands back and `GetQueueUrl` reports. A queue url names its
    /// queue by that `{account}/{name}` pair, so this reaches the same queue a url minted on
    /// another of this emulator's endpoints does.
    pub(super) fn queue_url(&self) -> String {
        format!(
            "https://{SQS_SUBDOMAIN}.{region}.amazonaws.com/{account}/{queue}",
            region = self.region,
            account = self.account,
            queue = self.queue
        )
    }

    /// The INTEGRATION REQUEST this call carries, which is what the stage's execution log
    /// reports as the integration request after transformations
    /// ([`super::super::stage_logs`]): the fields it named written out as the
    /// `application/x-www-form-urlencoded` body this api's query requests carry them in,
    /// which is the form the integration request was rendered as.
    pub(super) fn sent(&self) -> Vec<u8> {
        query_form::form_body(&self.parameters)
    }

    /// The headers that request carries that this plane sets: the media type a query api's
    /// requests travel under and the one this plane ASKS to be answered in, which are the two
    /// headers [`answered`] puts on it beside the host. The credential it is signed with is
    /// not among them — a log carries no credential.
    pub(super) fn sent_headers(&self) -> Vec<(String, String)> {
        vec![
            (
                CONTENT_TYPE_HEADER_NAME.to_string(),
                FORM_CONTENT_TYPE.to_string(),
            ),
            (
                ACCEPT_HEADER_NAME.to_string(),
                JSON_CONTENT_TYPE.to_string(),
            ),
        ]
    }
}

/// The refusal Amazon SQS answers a call the caller may not make with: HTTP 403 with the
/// `AccessDenied` code and the sentence that api words it with, which names the queue the
/// call addressed — in the error DOCUMENT that api answers a failure in, because that is the
/// api the call was placed against.
pub(super) fn access_denied(queue: &QueueCall) -> Answered {
    let url = queue.queue_url();
    // The document itself is this plane's one writer for that api's query-compatible surface
    // ([`super::query_json_error_answer`]); what is this module's own is the class and the
    // sentence.
    query_json_error_answer(
        ACCESS_DENIED_STATUS,
        ACCESS_DENIED_CODE,
        &format!("Access to the resource {url} is denied."),
    )
}

/// What `integration`'s `uri` addresses when it names an Amazon SQS queue action:
///
/// * `None` when the `uri` names no Amazon SQS call, which leaves it to another reader;
/// * `Some(Err(…))` when it DOES name Amazon SQS and this call cannot be placed against it,
///   which is a configuration this stage cannot serve — or an integration request no
///   template of it maps, which is the one refusal a method request earns here;
/// * `Some(Ok(call))` for the call to make.
pub(super) fn addressed_queue(
    integration: &GetIntegrationOutput,
    default_region: &str,
    call: &MethodRequest,
) -> Option<Result<QueueCall, UnservedIntegration>> {
    let uri = integration.uri.as_deref()?;
    let arn = ::service_common::arn::parse(uri)?;
    if arn.vendor != APIGATEWAY_VENDOR || named_service(arn.account) != SQS_SUBDOMAIN {
        return None;
    }
    Some(resolved_queue(integration, &arn, default_region, call))
}

/// The call the integration ARN `arn` and the integration request together name.
fn resolved_queue(
    integration: &GetIntegrationOutput,
    arn: &::service_common::arn::Arn<'_>,
    default_region: &str,
    call: &MethodRequest,
) -> Result<QueueCall, UnservedIntegration> {
    let region = match arn.region.is_empty() {
        true => default_region,
        false => arn.region,
    };
    let resource =
        substituted(arn.resource, integration, &call.inputs).map_err(|reason| unanswered(&reason))?;
    let named_queue = match resource.strip_prefix(PATH_FORM_PREFIX) {
        Some(path) => Some(addressed_path(path).ok_or_else(|| {
            unanswered(
                "the integration's uri addresses the Amazon SQS path form but names no \
                 {account-id}/{queue-name} under it",
            )
        })?),
        None => None,
    };
    let (named_action, fixed) = match resource.strip_prefix(ACTION_FORM_PREFIX) {
        Some(named) => match named.split_once('&') {
            Some((name, pairs)) => (Some(name.to_string()), pairs),
            None => (Some(named.to_string()), ""),
        },
        None => (None, ""),
    };
    if named_queue.is_none() && named_action.is_none() {
        return Err(unanswered(
            "the integration's uri addresses neither the path nor the action form of an \
             Amazon SQS call",
        ));
    }
    // The three places an `AWS` integration carries the fields of a query api's request, in
    // the order a later one overrides an earlier ([`query_form`]).
    let parameters = query_form::carried_parameters(integration, call, fixed)?;

    let action = named_action
        .or_else(|| parameters.get(ACTION_PARAMETER).cloned())
        .ok_or_else(|| {
            unanswered(
                "the integration's uri names no Amazon SQS action and its integration request \
                 carries no Action field, so it names no call",
            )
        })?;
    // The action travels in the request as the api's own wire form names one, so a value
    // that is no action name at all places no call rather than being sent as a field.
    if action.is_empty() || !action.chars().all(char::is_alphanumeric) {
        return Err(unanswered(&format!(
            "the integration request names {action:?}, which is no Amazon SQS action"
        )));
    }
    let (account, queue) = match named_queue {
        Some(addressed) => addressed,
        None => {
            let url = parameters.get(QUEUE_URL_PARAMETER).ok_or_else(|| {
                unanswered(
                    "the integration's uri names no queue and its integration request carries \
                     no QueueUrl field, so the call addresses no queue",
                )
            })?;
            split_queue_path(url).ok_or_else(|| {
                unanswered(
                    "the integration request's QueueUrl names no {account-id}/{queue-name}, so \
                     the call addresses no queue",
                )
            })?
        }
    };
    if account.is_empty() || queue.is_empty() {
        return Err(unanswered(
            "the integration's uri names an empty account or queue name, so it addresses no \
             queue",
        ));
    }
    Ok(QueueCall {
        partition: arn.partition.to_string(),
        region: region.to_string(),
        account,
        queue,
        action,
        parameters,
    })
}

/// The queue the `path` form of an integration `uri` names: `{account-id}/{queue-name}`,
/// which is Amazon SQS's own REST path for a queue, or a name alone — which is a path
/// override that names only the queue, and so one of THIS account, the account whose queues
/// this emulator holds.
fn addressed_path(path: &str) -> Option<(String, String)> {
    let trimmed = path.trim_matches('/');
    if trimmed.is_empty() {
        return None;
    }
    match trimmed.contains('/') {
        true => split_queue_path(trimmed),
        false => Some((::engine::emulator_account_id().to_string(), trimmed.to_string())),
    }
}

/// The `{account-id}` and `{queue-name}` a queue url ends in, which is how a `QueueUrl`
/// field names a queue.
fn split_queue_path(path: &str) -> Option<(String, String)> {
    let (before, queue) = path.trim_end_matches('/').rsplit_once('/')?;
    let account = match before.rsplit_once('/') {
        Some((_, account)) => account,
        None => before,
    };
    (!queue.is_empty() && !account.is_empty())
        .then(|| (account.to_string(), queue.to_string()))
}

/// Make the call `queue` addresses against Amazon SQS, in process, and report what it
/// answered.
///
/// The request is the one that api's query protocol takes: the fields this call named written
/// back out as the `application/x-www-form-urlencoded` body such a request carries, beside
/// the `Action` it names, the api `Version` every one of them states and the `QueueUrl` that
/// names the queue the configuration addressed — which the `path` form of a `uri` names in
/// the uri rather than in the request, so the field is written from the queue this call
/// resolved to either way. A field the integration request already carries for the action or
/// the version stands, because the configuration names the call and this adds only what it
/// left unstated.
///
/// `Err` only where there is no answer FROM THE SERVICE to report at all; every answer the
/// service DID give, refusals included, is reported as [`Answered`] and mapped.
pub(super) async fn answered(
    ctx: &OperationContext<'_>,
    queue: &QueueCall,
) -> Result<Answered, UnservedIntegration> {
    let mut fields = queue.parameters.clone();
    fields.insert(ACTION_PARAMETER.to_string(), queue.action.clone());
    fields.insert(QUEUE_URL_PARAMETER.to_string(), queue.queue_url());
    fields
        .entry(VERSION_PARAMETER.to_string())
        .or_insert_with(|| SQS_API_VERSION.to_string());
    let host = format!("{SQS_SUBDOMAIN}.{}.amazonaws.com", queue.region);
    let built = ::http::Request::builder()
        .method("POST")
        .uri(format!("https://{host}/"))
        .header(::http::header::HOST, &host)
        .header(::http::header::CONTENT_TYPE, FORM_CONTENT_TYPE)
        // The serialization this plane reads the answer in, which is the media type an
        // integration request assumes ([`JSON_CONTENT_TYPE`]).
        .header(::http::header::ACCEPT, JSON_CONTENT_TYPE)
        .body(query_form::form_body(&fields));
    let request = built.map_err(|error| {
        ::tracing::warn!(%error, "the integration's Amazon SQS call does not render an HTTP \
                                  request");
        unanswered(
            "the integration's uri does not render a request to Amazon SQS, so no call was made",
        )
    })?;
    super::answered_in_process(
        ctx,
        request,
        SQS_SUBDOMAIN,
        &queue.region,
        SQS_SERVICE_NAME,
        Some(JSON_CONTENT_TYPE),
    )
    .await
}

#[cfg(test)]
mod tests {
    //! What an integration `uri` and an integration request together address, which is the
    //! one part of this module that needs neither a backend nor a role to decide.

    use super::*;

    // The fault side an error document states for a refusal the CALLER caused, which the
    // plane above states once for every api of this kind.
    use super::super::SENDER_FAULT;

    use crate::service::mapping_template::TemplateInputs;

    /// The account every queue below belongs to, written as a queue url and a path form
    /// name one.
    const ACCOUNT: &str = "000000000000";

    /// `SendMessage$MessageBody`, the field the rows below read the message off.
    const MESSAGE_BODY_PARAMETER: &str = "MessageBody";

    /// An `AWS` integration to Amazon SQS: `uri`, the request template that renders the
    /// query form, and the parameters it maps.
    fn integration(
        uri: &str,
        template: Option<&str>,
        parameters: &[(&str, &str)],
    ) -> GetIntegrationOutput {
        GetIntegrationOutput {
            r#type: Some("AWS".to_string()),
            http_method: Some("POST".to_string()),
            uri: Some(uri.to_string()),
            request_templates: template.map(|body| {
                [("application/x-www-form-urlencoded".to_string(), body.to_string())]
                    .into_iter()
                    .collect()
            }),
            request_parameters: Some(
                parameters
                    .iter()
                    .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
                    .collect(),
            ),
            ..GetIntegrationOutput::default()
        }
    }

    /// A form-encoded method request carrying `payload`, with one query parameter the
    /// mapping rows name.
    fn request(payload: &str) -> MethodRequest {
        MethodRequest::simulated(
            Some("application/x-www-form-urlencoded"),
            None,
            TemplateInputs {
                payload: Some(payload.as_bytes().to_vec()),
                querystring: [("note".to_string(), "from the query string".to_string())]
                    .into_iter()
                    .collect(),
                ..TemplateInputs::default()
            },
            crate::service::invoke::lambda_proxy::ProxyInputs::default(),
        )
    }

    /// One row of the table below: the case name, the integration whose `uri` and request
    /// template are read, and the `(queue, action, message body)` the call it places
    /// addresses — `None` for a configuration this stage cannot serve.
    type Row = (
        &'static str,
        GetIntegrationOutput,
        Option<(&'static str, &'static str, &'static str)>,
    );

    #[test]
    fn the_uri_and_the_integration_request_decide_which_queue_call_is_made() {
        // Rows differ along what the rule generalises over: WHICH of the three places the
        // action and its parameters come from, the FORM the uri names the call in, and the
        // action named.
        let cases: Vec<Row> = vec![
            (
                "the path form with the action in the rendered body",
                integration(
                    &format!("arn:aws:apigateway:us-east-1:sqs:path/{ACCOUNT}/orders"),
                    Some("Action=SendMessage&MessageBody=$input.body"),
                    &[],
                ),
                Some(("orders", "SendMessage", "hello")),
            ),
            (
                "the action form with the queue in the rendered body",
                integration(
                    "arn:aws:apigateway:us-east-1:sqs:action/SendMessage",
                    Some(&format!(
                        "QueueUrl=https%3A%2F%2Fsqs.us-east-1.amazonaws.com%2F{ACCOUNT}%2Forders\
                         &MessageBody=$input.body"
                    )),
                    &[],
                ),
                Some(("orders", "SendMessage", "hello")),
            ),
            (
                "the action form whose own pairs fix the queue",
                integration(
                    &format!(
                        "arn:aws:apigateway:us-east-1:sqs:action/ReceiveMessage&QueueUrl=/{ACCOUNT}/orders"
                    ),
                    None,
                    &[],
                ),
                Some(("orders", "ReceiveMessage", "")),
            ),
            (
                "a parameter mapped onto the integration request's query string",
                integration(
                    &format!("arn:aws:apigateway:us-east-1:sqs:path/{ACCOUNT}/orders"),
                    None,
                    &[
                        ("integration.request.querystring.Action", "'SendMessage'"),
                        (
                            "integration.request.querystring.MessageBody",
                            "method.request.querystring.note",
                        ),
                    ],
                ),
                Some(("orders", "SendMessage", "from the query string")),
            ),
            (
                "the body overriding a parameter the uri fixes",
                integration(
                    &format!(
                        "arn:aws:apigateway:us-east-1:sqs:action/SendMessage&QueueUrl=/{ACCOUNT}/orders"
                    ),
                    Some("MessageBody=$input.body"),
                    &[],
                ),
                Some(("orders", "SendMessage", "hello")),
            ),
            (
                "the attribute read, named in the body",
                integration(
                    &format!("arn:aws:apigateway:us-east-1:sqs:path/{ACCOUNT}/orders"),
                    Some("Action=GetQueueAttributes&AttributeName.1=All"),
                    &[],
                ),
                Some(("orders", "GetQueueAttributes", "")),
            ),
            (
                "an action beyond the message plane, which this module does not read a \
                 second time",
                integration(
                    &format!("arn:aws:apigateway:us-east-1:sqs:path/{ACCOUNT}/orders"),
                    Some("Action=PurgeQueue"),
                    &[],
                ),
                Some(("orders", "PurgeQueue", "")),
            ),
            (
                "the path form whose uri carries a subdomain in front of the service",
                integration(
                    &format!("arn:aws:apigateway:us-east-1:queue.sqs:path/{ACCOUNT}/orders"),
                    Some("Action=SendMessage&MessageBody=$input.body"),
                    &[],
                ),
                Some(("orders", "SendMessage", "hello")),
            ),
            (
                "a path override naming the queue alone, which is one of this account",
                integration(
                    "arn:aws:apigateway:us-east-1:sqs:path/orders",
                    Some("Action=SendMessage&MessageBody=$input.body"),
                    &[],
                ),
                Some(("orders", "SendMessage", "hello")),
            ),
            (
                "a JSON body, which is the other wire form of the same inputs",
                integration(
                    &format!("arn:aws:apigateway:us-east-1:sqs:action/SendMessage&QueueUrl=%2F{ACCOUNT}%2Forders"),
                    Some(r#"{"MessageBody":"$input.body"}"#),
                    &[],
                ),
                Some(("orders", "SendMessage", "hello")),
            ),
            (
                "no action named anywhere",
                integration(
                    &format!("arn:aws:apigateway:us-east-1:sqs:path/{ACCOUNT}/orders"),
                    None,
                    &[],
                ),
                None,
            ),
            (
                "a value that is no action name at all",
                integration(
                    &format!("arn:aws:apigateway:us-east-1:sqs:path/{ACCOUNT}/orders"),
                    Some("Action=Send%20Message"),
                    &[],
                ),
                None,
            ),
            (
                "the action form naming no queue",
                integration(
                    "arn:aws:apigateway:us-east-1:sqs:action/SendMessage",
                    Some("MessageBody=$input.body"),
                    &[],
                ),
                None,
            ),
            (
                "a form that is neither path nor action",
                integration(
                    &format!("arn:aws:apigateway:us-east-1:sqs:{ACCOUNT}/orders"),
                    Some("Action=SendMessage"),
                    &[],
                ),
                None,
            ),
        ];
        for (case, integration, expected) in &cases {
            let read = addressed_queue(integration, "us-east-1", &request("hello"))
                .unwrap_or_else(|| panic!("case {case:?}: the uri names an Amazon SQS call"));
            match expected {
                Some((queue, action, body)) => {
                    let call = read
                        .as_ref()
                        .unwrap_or_else(|error| panic!("case {case:?}: unplaced: {:?}", error.reason));
                    assert_eq!(
                        (
                            call.queue.as_str(),
                            call.action.as_str(),
                            call.parameters
                                .get(MESSAGE_BODY_PARAMETER)
                                .map(String::as_str)
                                .unwrap_or_default()
                        ),
                        (*queue, *action, *body),
                        "case {case:?}: expected {queue} {action:?} with body {body:?}, got {call:?}"
                    );
                }
                None => assert!(
                    read.is_err(),
                    "case {case:?}: expected a configuration this stage cannot serve, got {read:?}"
                ),
            }
        }
    }

    #[test]
    fn an_integration_naming_another_service_is_not_one_of_these_calls() {
        // Rows differ along WHY the uri names no Amazon SQS call: another service's
        // subdomain, another vendor, and a value that is no ARN at all.
        let cases = [
            ("another service's path", "arn:aws:apigateway:us-east-1:s3:path/shelf/plain.txt"),
            ("an ARN of another vendor", "arn:aws:sqs:us-east-1:000000000000:orders"),
            ("a formed URL rather than an ARN", "https://example.test/x"),
        ];
        for (case, uri) in &cases {
            let read = addressed_queue(&integration(uri, None, &[]), "us-east-1", &request("x"));
            assert!(
                read.is_none(),
                "case {case:?}: expected the uri to name none of these calls, got {read:?}"
            );
        }
    }

    #[test]
    fn a_refusal_names_the_queue_the_call_addressed() {
        let queue = QueueCall {
            partition: "aws".to_string(),
            region: "us-east-1".to_string(),
            account: ACCOUNT.to_string(),
            queue: "orders".to_string(),
            action: "SendMessage".to_string(),
            parameters: BTreeMap::new(),
        };
        let denied = access_denied(&queue);
        let document = String::from_utf8(denied.body.clone()).expect("the document is text");
        assert_eq!(
            (denied.status, denied.content_type.as_deref()),
            (ACCESS_DENIED_STATUS, Some(JSON_CONTENT_TYPE)),
            "case {:?}: expected the status and media type the api refuses an unauthorized \
             call with, got {} with {:?}",
            "a withheld call",
            denied.status,
            denied.content_type
        );
        let parsed: ::serde_json::Value =
            ::serde_json::from_str(&document).expect("the document is JSON");
        assert_eq!(
            (
                parsed["Error"]["Type"].as_str(),
                parsed["Error"]["Code"].as_str(),
                parsed["Error"]["Message"].as_str(),
            ),
            (
                Some(SENDER_FAULT),
                Some(ACCESS_DENIED_CODE),
                Some(format!("Access to the resource {} is denied.", queue.queue_url()).as_str()),
            ),
            "case {:?}: expected the fault, the class and the sentence that api refuses such a \
             call with, got {document}",
            "a withheld call"
        );
        assert!(
            parsed["RequestId"].as_str().is_some_and(|id| !id.is_empty()),
            "case {:?}: expected the document to name the request, got {document}",
            "a withheld call"
        );
        assert_eq!(
            queue.iam_action(),
            "sqs:SendMessage",
            "case {:?}: expected the action this call is authorized by, got {}",
            "a withheld call",
            queue.iam_action()
        );
        assert_eq!(
            queue.queue_arn(),
            format!("arn:aws:sqs:us-east-1:{ACCOUNT}:orders"),
            "case {:?}: expected the queue's own ARN, got {}",
            "a withheld call",
            queue.queue_arn()
        );
    }
}
