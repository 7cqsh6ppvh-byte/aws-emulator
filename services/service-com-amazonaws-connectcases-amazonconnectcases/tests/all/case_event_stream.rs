// SPDX-License-Identifier: CC0-1.0

//! The case event stream, end to end over the wire.
//!
//! The RULE under test: **a Cases domain whose case event configuration is
//! ENABLED announces every change of one of its cases on the account's default
//! EventBridge bus — `source` `aws.cases`, `detail-type`
//! `Amazon Connect Cases Change`, `resources` naming the DOMAIN whose stream it
//! is and the CASE that changed, and a `detail` carrying the change's own
//! `eventType`, the domain, and the `case` (its identifiers, its template and
//! the field values the configuration's `includedData.caseData` asks for — the
//! `fields` it names in union with the category `autoIncludeFields` names, keyed
//! by field id) — while a domain whose configuration is disabled, or which has
//! none, announces nothing.**
//!
//! Sources: `PutCaseEventConfiguration` and
//! `smithy_query(query="shape",shape="CaseEventIncludedData,AutoIncludeFields")`
//! for what the configuration says is published (`All | System | Custom`,
//! "combined as a union with any fields specified in `fields`"), and the
//! documented Connect Customer Cases case event stream for the `aws.cases`
//! source and the event each case change is announced as.
//!
//! Every row drives the production front door — a `MultiServiceRouter` with
//! Cases, EventBridge and SQS mounted on ONE engine — so what is asserted is the
//! message a client actually receives on a queue a rule targets, and not a call
//! into a publisher.
//!
//! The rows differ along what the rule generalises over: WHICH included-data
//! configuration the domain carries (named fields, each `autoIncludeFields`
//! category, a union of the two, none at all), WHICH field types the case holds
//! values for, WHICH change of the case is announced (a create, a single-case
//! update, a batch update) and whether the stream is enabled at all.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The `source`, the `detail-type` and the two `eventType`s a case change is
/// announced under, spelled out here rather than imported from the service
/// crate, so a wrong constant in the implementation cannot make this suite pass.
const SOURCE: &str = "aws.cases";
const DETAIL_TYPE: &str = "Amazon Connect Cases Change";
const CASE_CREATED: &str = "CASE.CREATED";
const CASE_UPDATED: &str = "CASE.UPDATED";

/// The bus an AWS service's own events go to: the account's default event bus.
const DEFAULT_BUS: &str = "default";

/// The Region every call in this suite is signed for.
const REGION: &str = "us-west-2";

/// How long a row waits for an announcement to reach the queue before it gives
/// up: far above the span the in-process publication takes, and driven off what
/// has ARRIVED rather than off a fixed sleep, so a slow machine delays a row
/// instead of breaking it.
const DELIVERY_DEADLINE: Duration = Duration::from_secs(20);

/// One poll of the queue inside [`DELIVERY_DEADLINE`].
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// The whole emulator a row drives: Cases publishes the announcement through the
/// in-process callback, EventBridge routes it by its content, and SQS holds what
/// arrived.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_connectcases_amazonconnectcases::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_eventbridge_awsevents::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(service_com_amazonaws_sqs_amazonsqs::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router
}

/// A SigV4 `Authorization` whose credential scope names `service`, which is what
/// routes the request. The signature is never checked: the router above runs with
/// request authentication off.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host, Signature=0"
    )
}

/// One `X-Amz-Target` RPC call against the service whose signing name is
/// `signing_name`, which must answer 200.
async fn rpc(
    router: &MultiServiceRouter,
    case: &str,
    signing_name: &str,
    target_prefix: &str,
    json_version: &str,
    operation: &str,
    body: &Value,
) -> Value {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
        .header("authorization", authorization(signing_name))
        .header(
            "content-type",
            format!("application/x-amz-json-{json_version}"),
        )
        .header("x-amz-target", format!("{target_prefix}.{operation}"))
        .body(bytes::Bytes::from(body.to_string()))
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {signing_name} {operation}, got {status} with \
         {parsed}"
    );
    parsed
}

/// One EventBridge call (`awsJson1_1`, `AWSEvents.<Operation>`).
async fn events(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    rpc(router, case, "events", "AWSEvents", "1.1", operation, body).await
}

/// One Amazon SQS call (`awsJson1_0`, `AmazonSQS.<Operation>`).
async fn sqs(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    rpc(router, case, "sqs", "AmazonSQS", "1.0", operation, body).await
}

/// One Cases call (`restJson1`), which must answer a success.
async fn cases(
    router: &MultiServiceRouter,
    case: &str,
    method: &str,
    path: &str,
    body: Value,
) -> Value {
    let request = http::Request::builder()
        .method(method)
        .uri(format!("https://cases.{REGION}.amazonaws.com{path}"))
        .header("host", format!("cases.{REGION}.amazonaws.com"))
        .header("authorization", authorization("cases"))
        .header("content-type", "application/json")
        .body(bytes::Bytes::from(body.to_string()))
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let raw = response.into_body();
    let parsed: Value = if raw.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&raw).unwrap_or(Value::Null)
    };
    assert!(
        (200..300).contains(&status),
        "case {case:?}: expected a success from Cases {method} {path}, got {status} with {parsed}"
    );
    parsed
}

/// A string member of a response, or a panic naming the case and what came back.
fn member(case: &str, body: &Value, pointer: &str) -> String {
    body.pointer(pointer)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: expected {pointer} in {body}"))
        .to_string()
}

/// An SQS queue carrying the grant a rule's target needs — EventBridge makes the
/// target's `sqs:SendMessage` as its own service principal and relies on the
/// queue's resource-based policy, so a queue that has granted it nothing
/// receives nothing — answering its url and the ARN a rule names it by.
async fn queue(router: &MultiServiceRouter, case: &str, name: &str) -> (String, String) {
    let created = sqs(router, case, "CreateQueue", &json!({"QueueName": name})).await;
    let url = member(case, &created, "/QueueUrl");
    let attributes = sqs(
        router,
        case,
        "GetQueueAttributes",
        &json!({"QueueUrl": &url, "AttributeNames": ["QueueArn"]}),
    )
    .await;
    let arn = member(case, &attributes, "/Attributes/QueueArn");
    let policy = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": {"Service": "events.amazonaws.com"},
            "Action": "sqs:SendMessage",
            "Resource": &arn,
        }],
    })
    .to_string();
    sqs(
        router,
        case,
        "SetQueueAttributes",
        &json!({"QueueUrl": &url, "Attributes": {"Policy": policy}}),
    )
    .await;
    (url, arn)
}

/// An ENABLED rule on the default bus matching this suite's source, with
/// `queue_arn` as its one target — the rule a client writing case automation
/// creates.
async fn rule(router: &MultiServiceRouter, case: &str, name: &str, queue_arn: &str) {
    let pattern = json!({ "source": [SOURCE] });
    events(
        router,
        case,
        "PutRule",
        &json!({
            "Name": name,
            "EventBusName": DEFAULT_BUS,
            "EventPattern": pattern.to_string(),
            "State": "ENABLED",
        }),
    )
    .await;
    let targeted = events(
        router,
        case,
        "PutTargets",
        &json!({
            "Rule": name,
            "EventBusName": DEFAULT_BUS,
            "Targets": [{"Id": "t1", "Arn": queue_arn}],
        }),
    )
    .await;
    assert_eq!(
        targeted["FailedEntryCount"],
        json!(0),
        "case {case:?}: every target must be accepted, got {targeted}"
    );
}

/// Every envelope now waiting on the queue at `url`.
async fn drain(router: &MultiServiceRouter, case: &str, url: &str) -> Vec<Value> {
    let received = sqs(
        router,
        case,
        "ReceiveMessage",
        &json!({"QueueUrl": url, "MaxNumberOfMessages": 10}),
    )
    .await;
    received["Messages"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|message| {
            let raw = message["Body"].as_str().unwrap_or_default();
            serde_json::from_str::<Value>(raw).unwrap_or(Value::Null)
        })
        .collect()
}

/// Collect envelopes off the queue at `url` until `wanted` have arrived or
/// [`DELIVERY_DEADLINE`] passes; answers everything that did arrive.
async fn collect(router: &MultiServiceRouter, case: &str, url: &str, wanted: usize) -> Vec<Value> {
    let started = Instant::now();
    let mut arrived: Vec<Value> = Vec::new();
    while arrived.len() < wanted && started.elapsed() < DELIVERY_DEADLINE {
        arrived.extend(drain(router, case, url).await);
        if arrived.len() < wanted {
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }
    arrived
}

/// The one envelope a row expects, or a panic naming what did arrive.
async fn one_event(router: &MultiServiceRouter, case: &str, url: &str) -> Value {
    let arrived = collect(router, case, url, 1).await;
    assert_eq!(
        arrived.len(),
        1,
        "case {case:?}: expected exactly one announcement on the queue, got {arrived:?}"
    );
    arrived[0].clone()
}

/// The field values every case this suite creates carries, as `(fieldId or the
/// name of the field to create, FieldType, value)`.
///
/// `title` is a reserved `System` field of every domain and the one value the
/// service requires of every create; the other three are `Custom` fields this
/// suite creates, one per `FieldValueUnion` variant a stored value can be held
/// in, so a row asserting what travels spans the value types too.
fn case_fields() -> Vec<(&'static str, &'static str, Value)> {
    vec![
        ("title", "Text", json!({ "stringValue": "a case title" })),
        ("note", "Text", json!({ "stringValue": "a customer note" })),
        ("escalations", "Number", json!({ "doubleValue": 2.0 })),
        ("urgent", "Boolean", json!({ "booleanValue": true })),
    ]
}

/// A domain with this suite's custom fields and one template, configured with
/// `configuration` as its whole `eventBridge` when one is given, answered as
/// `(domainId, templateId)`.
async fn domain(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    configuration: Option<Value>,
) -> (String, String) {
    let created = cases(router, case, "POST", "/domains", json!({ "name": name })).await;
    let domain_id = member(case, &created, "/domainId");
    for (field, field_type, _) in case_fields() {
        if field == "title" {
            // A reserved `System` field every domain is provisioned with.
            continue;
        }
        let made = cases(
            router,
            case,
            "POST",
            &format!("/domains/{domain_id}/fields"),
            json!({ "name": field, "type": field_type }),
        )
        .await;
        // The suite addresses a custom field by the id the domain minted for it,
        // which is what the configuration and the create both name.
        assert!(
            !member(case, &made, "/fieldId").is_empty(),
            "case {case:?}: CreateField must mint a field id, got {made}"
        );
    }
    let template = cases(
        router,
        case,
        "POST",
        &format!("/domains/{domain_id}/templates"),
        json!({ "name": format!("{name}-template") }),
    )
    .await;
    let template_id = member(case, &template, "/templateId");
    if let Some(configuration) = configuration {
        cases(
            router,
            case,
            "PUT",
            &format!("/domains/{domain_id}/case-event-configuration"),
            json!({ "eventBridge": configuration }),
        )
        .await;
    }
    (domain_id, template_id)
}

/// The id the domain holds for the custom field named `name`, as `ListFields`
/// reports it.
async fn field_id(router: &MultiServiceRouter, case: &str, domain_id: &str, name: &str) -> String {
    let listed = cases(
        router,
        case,
        "POST",
        &format!("/domains/{domain_id}/fields-list"),
        json!({}),
    )
    .await;
    listed["fields"]
        .as_array()
        .unwrap_or(&Vec::new())
        .iter()
        .find(|field| field["name"].as_str() == Some(name))
        .and_then(|field| field["fieldId"].as_str())
        .unwrap_or_else(|| panic!("case {case:?}: the domain holds no field named {name:?}"))
        .to_string()
}

/// The `fields` list a create of this suite's case carries: `title` beside each
/// custom field, addressed by the id the domain minted for it.
async fn create_body(
    router: &MultiServiceRouter,
    case: &str,
    domain_id: &str,
    template_id: &str,
) -> Value {
    let mut fields: Vec<Value> = Vec::new();
    for (field, _, value) in case_fields() {
        let id = if field == "title" {
            "title".to_string()
        } else {
            field_id(router, case, domain_id, field).await
        };
        fields.push(json!({ "id": id, "value": value }));
    }
    json!({ "templateId": template_id, "fields": fields })
}

/// `CreateCase` against `domain_id`, as `(caseId, caseArn)`.
async fn create_case(
    router: &MultiServiceRouter,
    case: &str,
    domain_id: &str,
    template_id: &str,
) -> (String, String) {
    let body = create_body(router, case, domain_id, template_id).await;
    let created = cases(
        router,
        case,
        "POST",
        &format!("/domains/{domain_id}/cases"),
        body,
    )
    .await;
    (
        member(case, &created, "/caseId"),
        member(case, &created, "/caseArn"),
    )
}

/// The ids of the field values an announcement carries: the member names of the
/// `case.fields` object, which is keyed by field id.
fn carried_field_ids(event: &Value) -> Vec<String> {
    event["detail"]["case"]["fields"]
        .as_object()
        .map(|fields| fields.keys().cloned().collect())
        .unwrap_or_default()
}

/// The configuration enabling the stream, with `fields` named explicitly and
/// `auto` as its `autoIncludeFields` category.
fn enabled(fields: &[&str], auto: Option<&str>) -> Value {
    let named: Vec<Value> = fields.iter().map(|id| json!({ "id": id })).collect();
    let mut case_data = json!({ "fields": named });
    if let Some(auto) = auto {
        case_data["autoIncludeFields"] = json!(auto);
    }
    json!({ "enabled": true, "includedData": { "caseData": case_data } })
}

/// The id of each field of `domain_id` named by `names`: a custom field's id is
/// minted per domain, so a configuration naming one has to be built against the
/// domain that holds it. The reserved `title` field is addressed by its own
/// reserved id.
async fn ids_of(
    router: &MultiServiceRouter,
    case: &str,
    domain_id: &str,
    names: &[&str],
) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    for name in names {
        ids.push(if *name == "title" {
            "title".to_string()
        } else {
            field_id(router, case, domain_id, name).await
        });
    }
    ids
}

/// `PutCaseEventConfiguration` on `domain_id`, with `configuration` as the whole
/// `eventBridge`.
async fn configure(
    router: &MultiServiceRouter,
    case: &str,
    domain_id: &str,
    configuration: Value,
) {
    cases(
        router,
        case,
        "PUT",
        &format!("/domains/{domain_id}/case-event-configuration"),
        json!({ "eventBridge": configuration }),
    )
    .await;
}

/// RULE: a created case reaches the bus under `aws.cases` /
/// `Amazon Connect Cases Change`, naming the DOMAIN and the CASE in `resources`
/// and carrying the change, the domain and the case in `detail` — whatever the
/// configuration includes.
#[tokio::test]
async fn a_created_case_is_announced_on_the_default_bus() {
    let router = emulator();
    let case = "a created case";
    let (url, arn) = queue(&router, case, "case-events").await;
    rule(&router, case, "case-rule", &arn).await;
    let (domain_id, template_id) =
        domain(&router, case, "announced", Some(enabled(&["title"], None))).await;
    let (case_id, case_arn) = create_case(&router, case, &domain_id, &template_id).await;
    let domain_arn = format!(
        "arn:aws:cases:{REGION}:{}:domain/{domain_id}",
        engine::EMULATOR_ACCOUNT_ID
    );

    let event = one_event(&router, case, &url).await;
    for (pointer, expected) in [
        ("/source", json!(SOURCE)),
        ("/detail-type", json!(DETAIL_TYPE)),
        ("/region", json!(REGION)),
        ("/resources", json!([domain_arn, case_arn])),
        ("/detail/eventType", json!(CASE_CREATED)),
        ("/detail/domainId", json!(domain_id)),
        ("/detail/domainArn", json!(domain_arn)),
        ("/detail/case/caseId", json!(case_id)),
        ("/detail/case/caseArn", json!(case_arn)),
        ("/detail/case/templateId", json!(template_id)),
        (
            "/detail/case/fields",
            json!({ "title": { "value": { "stringValue": "a case title" } } }),
        ),
    ] {
        let actual = event.pointer(pointer).cloned().unwrap_or(Value::Null);
        assert_eq!(
            actual, expected,
            "case {case:?}: expected {pointer} to be {expected}, got {actual} in {event}"
        );
    }
}

/// What one row's configuration includes: the fields it names explicitly and the
/// `autoIncludeFields` category it sets, or `None` for a configuration carrying
/// no `includedData` at all.
type IncludedData = Option<(Vec<&'static str>, Option<&'static str>)>;

/// RULE: which field values travel is the configuration's `includedData`: the
/// fields it names, in union with the category `autoIncludeFields` names, each
/// reported once, carrying the value the case holds in the variant it holds it
/// in.
///
/// The rows span the dimension the rule generalises over — no included data, one
/// named field, several named fields, each `autoIncludeFields` category, and a
/// named field in union with a category — and the values span every
/// `FieldValueUnion` variant a case of this suite holds.
#[tokio::test]
async fn the_included_data_decides_which_field_values_are_announced() {
    // `None` names no `includedData` at all; the other rows are the
    // configuration [`enabled`] builds. Each row's expectation is the set of
    // field NAMES announced, since a custom field's id is minted per domain.
    let rows: [(&str, IncludedData, Vec<&str>); 7] = [
        ("no included data", None, vec![]),
        ("one named field", Some((vec!["title"], None)), vec!["title"]),
        (
            "several named fields",
            Some((vec!["title", "note"], None)),
            vec!["title", "note"],
        ),
        (
            "auto All",
            Some((vec![], Some("All"))),
            vec!["title", "note", "escalations", "urgent"],
        ),
        ("auto System", Some((vec![], Some("System"))), vec!["title"]),
        (
            "auto Custom",
            Some((vec![], Some("Custom"))),
            vec!["note", "escalations", "urgent"],
        ),
        (
            "a named field in union with auto Custom",
            Some((vec!["title"], Some("Custom"))),
            vec!["title", "note", "escalations", "urgent"],
        ),
    ];
    for (case, included, expected_names) in rows {
        let router = emulator();
        let (url, arn) = queue(&router, case, "case-events").await;
        rule(&router, case, "case-rule", &arn).await;
        let (domain_id, template_id) = domain(&router, case, "included", None).await;
        // The configuration is written against the domain that holds the fields:
        // a custom field's id is minted per domain, so the row names the fields
        // and their ids are resolved here.
        let configuration = match &included {
            Some((fields, auto)) => {
                let ids = ids_of(&router, case, &domain_id, fields).await;
                let named: Vec<&str> = ids.iter().map(String::as_str).collect();
                enabled(&named, *auto)
            }
            None => json!({ "enabled": true }),
        };
        configure(&router, case, &domain_id, configuration).await;
        create_case(&router, case, &domain_id, &template_id).await;

        let event = one_event(&router, case, &url).await;
        // The ids the announcement carries, resolved back to the names the row
        // states: a custom field's id is minted per domain, so the row cannot
        // name it.
        let expected_ids = ids_of(&router, case, &domain_id, &expected_names).await;
        let carried = carried_field_ids(&event);
        let mut sorted_carried = carried.clone();
        let mut sorted_expected = expected_ids.clone();
        sorted_carried.sort();
        sorted_expected.sort();
        assert_eq!(
            sorted_carried, sorted_expected,
            "case {case:?}: expected the field values {expected_names:?} ({sorted_expected:?}), \
             got {carried:?} in {event}"
        );
        // Every value travels in the variant the case holds it in, and with the
        // value the case holds.
        for (field, _, value) in case_fields() {
            if !expected_names.contains(&field) {
                continue;
            }
            let id = if field == "title" {
                "title".to_string()
            } else {
                field_id(&router, case, &domain_id, field).await
            };
            let announced = event["detail"]["case"]["fields"]
                .get(&id)
                .cloned()
                .unwrap_or(Value::Null);
            assert_eq!(
                announced["value"], value,
                "case {case:?}: expected the value of {field} to be announced as {value}, got \
                 {announced} in {event}"
            );
        }
    }
}

/// RULE: the configuration is the SWITCH — a domain whose stream is disabled, or
/// which has none at all, announces nothing, while an enabled domain on the same
/// bus announces its own case.
///
/// Each row creates a case in the row's domain and then one in a CONTROL domain
/// whose stream is enabled, and waits for the control announcement: the control
/// case is created after the row's and over the same code path, so once its
/// announcement has arrived, an announcement for the row's case would have
/// arrived too.
#[tokio::test]
async fn a_domain_whose_stream_is_not_enabled_announces_nothing() {
    let rows: [(&str, Option<Value>); 3] = [
        ("no configuration at all", None),
        ("delivery disabled", Some(json!({ "enabled": false }))),
        (
            "delivery disabled with included data",
            Some(json!({
                "enabled": false,
                "includedData": { "caseData": { "fields": [{ "id": "title" }] } }
            })),
        ),
    ];
    for (case, configuration) in rows {
        let router = emulator();
        let (url, arn) = queue(&router, case, "case-events").await;
        rule(&router, case, "case-rule", &arn).await;
        let (quiet_domain, quiet_template) =
            domain(&router, case, "quiet", configuration.clone()).await;
        let (loud_domain, loud_template) =
            domain(&router, case, "loud", Some(enabled(&["title"], None))).await;

        let (quiet_case, _) = create_case(&router, case, &quiet_domain, &quiet_template).await;
        let (loud_case, _) = create_case(&router, case, &loud_domain, &loud_template).await;

        let arrived = collect(&router, case, &url, 1).await;
        let announced: Vec<String> = arrived
            .iter()
            .filter_map(|event| event["detail"]["case"]["caseId"].as_str().map(str::to_string))
            .collect();
        assert_eq!(
            announced,
            vec![loud_case.clone()],
            "case {case:?}: only the enabled domain's case {loud_case} may be announced, and \
             {quiet_case} may not, got {arrived:?}"
        );
    }
}

/// RULE: every change of a case is announced in its own right — a create under
/// the `eventType` `CASE.CREATED`, and each later edit under `CASE.UPDATED`
/// carrying the values the case now holds, whichever operation made the edit.
#[tokio::test]
async fn each_change_of_a_case_is_announced_as_its_own_event() {
    let router = emulator();
    let case = "a case changed three ways";
    let (url, arn) = queue(&router, case, "case-events").await;
    rule(&router, case, "case-rule", &arn).await;
    let (domain_id, template_id) =
        domain(&router, case, "changed", Some(enabled(&[], Some("All")))).await;
    let (case_id, _) = create_case(&router, case, &domain_id, &template_id).await;
    let note = field_id(&router, case, &domain_id, "note").await;

    // One edit through `UpdateCase`, one through `BatchUpdateCase`: the same
    // change of the same case, made by each operation that makes one.
    cases(
        &router,
        case,
        "PUT",
        &format!("/domains/{domain_id}/cases/{case_id}"),
        json!({ "fields": [{ "id": &note, "value": { "stringValue": "edited once" } }] }),
    )
    .await;
    let batched = cases(
        &router,
        case,
        "PUT",
        "/cases:batchUpdateCase",
        json!({
            "domainId": &domain_id,
            "cases": [{ "caseIdentifier": { "caseId": &case_id } }],
            "fields": [{
                "fieldIdentifier": { "id": &note },
                "value": { "stringValue": "edited twice" }
            }]
        }),
    )
    .await;
    assert_eq!(
        batched["failedCases"],
        json!([]),
        "case {case:?}: the batch update must succeed, got {batched}"
    );

    let arrived = collect(&router, case, &url, 3).await;
    let announced: Vec<String> = arrived
        .iter()
        .filter_map(|event| event["detail"]["eventType"].as_str().map(str::to_string))
        .collect();
    assert_eq!(
        announced,
        vec![
            CASE_CREATED.to_string(),
            CASE_UPDATED.to_string(),
            CASE_UPDATED.to_string()
        ],
        "case {case:?}: expected one event per change, got {arrived:?}"
    );
    // Each announcement carries the values the case held WHEN it was announced,
    // so the last one carries what the batch update wrote.
    let last = arrived.last().cloned().unwrap_or(Value::Null);
    let value = last["detail"]["case"]["fields"]
        .get(&note)
        .cloned()
        .unwrap_or(Value::Null);
    assert_eq!(
        value["value"],
        json!({ "stringValue": "edited twice" }),
        "case {case:?}: the last announcement must carry the value the case now holds, got {last}"
    );
}
