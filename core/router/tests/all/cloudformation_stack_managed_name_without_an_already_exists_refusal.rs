// SPDX-License-Identifier: CC0-1.0

//! A second stack that declares a physical name a LIVE STACK of the same account and Region
//! already manages.
//!
//! The rule under test: **a deployment that would CREATE a resource under a physical name
//! something already holds is refused by CloudFormation's own pre-deployment existence check —
//! a name one of the Region's own stacks manages included — UNLESS the service that owns the
//! type answers a name in use as an ALREADY-EXISTS refusal, which is the one refusal class
//! CloudFormation replaces with its own sentence naming the holding stack. For a type whose
//! owning create models no such error, nothing of CloudFormation's could name that stack on the
//! failed resource, so the operation is stopped at the validation stage instead: the stack's own
//! `CREATE_FAILED` event carries the aggregate validation summary beside `DetailedStatus`
//! `VALIDATION_FAILED`, the per-error detail is the `DescribeEvents` `VALIDATION_ERROR` result
//! naming `NAME_CONFLICT_VALIDATION`, nothing is provisioned (the stack lists no resource and no
//! resource of it reports an event), and the resource the FIRST stack manages is untouched.**
//!
//! Two crates have to agree for that to hold for each row — CloudFormation puts the existence
//! question, the owning service answers it and its own create is what models (or does not
//! model) the already-exists refusal — so the suite lives here rather than in either one.
//!
//! The rows differ along what the rule generalises over: WHICH service owns the contested type
//! (Resource Groups, EventBridge Scheduler), and — as the control that pins the other branch of
//! the rule — a type whose owning create DOES model an already-exists error (AWS Systems
//! Manager's `PutParameter` models `ParameterAlreadyExists`), whose collision is left to the
//! deployment and reported on the failed RESOURCE naming the stack that holds the name. The
//! Region each row deploys in differs too, since a physical name is managed per Region.

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;
use tokio::time::Instant;

// The awsQuery form encoder and the XML readers this crate writes ONCE
// (`tests/all/query_wire.rs`).
use super::query_wire::{elements, form_encode, members_of, opt_element};

/// How long a stack operation is given to leave `*_IN_PROGRESS`.
///
/// The wait below is on the CONDITION — it looks again until the stack has settled — so this is
/// only the point at which nothing settled it at all. Generous, so a loaded host cannot decide
/// the outcome; nothing here is asserted about elapsed time.
const SETTLE_DEADLINE: Duration = Duration::from_secs(60);

/// How long between two looks at a stack that has not settled yet.
const SETTLE_INTERVAL: Duration = Duration::from_millis(50);

/// The logical id every template declares the CONTESTED resource at, and the uncontested
/// sibling beside it — nothing is asked of any owning service once the validation stage fails,
/// so the sibling is not created either.
const CONTESTED: &str = "Contested";
const SIBLING: &str = "Sibling";

/// The validation CloudFormation names for the check that a resource an operation would create
/// does not already exist. Source:
/// `service-com-amazonaws-cloudformation-cloudformation`'s
/// `state::early_validation::NAME_CONFLICT_VALIDATION`.
const NAME_CONFLICT_VALIDATION: &str = "NAME_CONFLICT_VALIDATION";

/// The `EventType` a validation result is reported under, from the model's `EventType` enum
/// (`smithy_query(query="shape", shape="EventType")`).
const VALIDATION_ERROR: &str = "VALIDATION_ERROR";

/// `OperationEvent$ValidationStatus` for a validation that failed, from the model's
/// `ValidationStatus` enum (`[FAILED, SKIPPED]`).
const VALIDATION_STATUS_FAILED: &str = "FAILED";

/// `OperationEvent$ValidationFailureMode` for a validation whose failure stops the operation,
/// from the model's `HookFailureMode` enum (`[FAIL, WARN]`).
const VALIDATION_FAILURE_MODE_FAIL: &str = "FAIL";

/// `StackEvent$DetailedStatus` for an operation a pre-deployment validation failed, from the
/// model's `DetailedStatus` enum (`[CONFIGURATION_COMPLETE, VALIDATION_FAILED]`).
const DETAILED_STATUS_VALIDATION_FAILED: &str = "VALIDATION_FAILED";

/// The statuses a stack reaches in these cases, as `DescribeStacks` and the stack's own events
/// report them.
const CREATE_FAILED: &str = "CREATE_FAILED";
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";
const ROLLBACK_COMPLETE: &str = "ROLLBACK_COMPLETE";

/// CloudFormation's own sentence for a resource it cannot create because one already exists
/// under the identifier the declaration asked for: fixed text around the declared type and that
/// identifier, both taken from the template. Source:
/// `state::early_validation::already_exists`.
fn already_exists(resource_type: &str, identifier: &str) -> String {
    format!("Resource of type '{resource_type}' with identifier '{identifier}' already exists.")
}

/// CloudFormation's own reason for a create it will not carry out because the name is managed by
/// another of the Region's stacks: the physical name and that stack's id. Source:
/// `state::physical_name::already_exists_in_stack`.
fn already_exists_in_stack(physical_resource_id: &str, stack_id: &str) -> String {
    format!("{physical_resource_id} already exists in stack {stack_id}")
}

/// What the STACK reports for a failure of ANY of CloudFormation's pre-deployment validations:
/// the count of errors the stage collected and where each one's detail is read. All fixed text
/// apart from that count. Source: `state::early_validation::validation_failure_summary`.
fn validation_summary(errors: usize) -> String {
    format!(
        "Validation failed with {errors} error(s). Call DescribeEvents to retrieve the full \
         list of issues with resource and property details, resolve each error, then retry \
         the operation."
    )
}

/// The path into the submitted template a validation about ONE RESOURCE was applied at: the
/// `Resources` entry its logical id names. Source: `state::early_validation::resource_path`.
fn resource_path(logical_id: &str) -> String {
    format!("/Resources/{logical_id}")
}

/// The emulator with the services this suite exercises, mounted on ONE engine exactly as
/// `core/router/src/lib.rs` mounts them. Request authentication is off, as in every other suite
/// here; the in-process callback CloudFormation makes signs its request either way (the
/// credential scope is what routes it).
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_cloudformation_cloudformation::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_resourcegroups_ardi::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(
        service_com_amazonaws_scheduler_awschronosservice::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(service_com_amazonaws_ssm_amazonssm::EmulatedService::new(
        engine,
    ));
    router
}

/// A SigV4 `Authorization` header whose credential scope names `service` in `region`, which is
/// what routes the request and what each handler reads its Region from. The signature is never
/// checked: this router runs with request authentication off.
fn authorization(service: &str, region: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{region}/{service}/aws4_request, \
         SignedHeaders=host, Signature=0000000000000000000000000000000000000000000000000000000000000000"
    )
}

/// Call one CloudFormation operation over its awsQuery wire, signed for `region`.
async fn cloudformation(
    router: &MultiServiceRouter,
    region: &str,
    action: &str,
    members: &[(&str, &str)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version=2010-05-15");
    for (key, value) in members {
        body.push('&');
        body.push_str(&form_encode(key));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("cloudformation.{region}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization("cloudformation", region))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload = String::from_utf8_lossy(response.body()).to_string();
    (status, payload)
}

/// Call one operation of a `restJson1` service on the URI its own `@http` binding declares,
/// signed for `region`.
async fn rest_json(
    router: &MultiServiceRouter,
    signing_name: &str,
    region: &str,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let payload = match &body {
        Some(document) => {
            Bytes::from(serde_json::to_vec(document).expect("the request body serializes"))
        }
        None => Bytes::new(),
    };
    let request = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", format!("{signing_name}.{region}.amazonaws.com"))
        .header("content-type", "application/json")
        .header("authorization", authorization(signing_name, region))
        .body(payload)
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let answered: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, answered)
}

/// Call one awsJson1_1 operation of a service addressed by its signing name and `X-Amz-Target`
/// prefix.
async fn json_rpc(
    router: &MultiServiceRouter,
    signing_name: &str,
    target_prefix: &str,
    region: &str,
    operation: &str,
    request: &Value,
) -> (u16, Value) {
    let http_request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{signing_name}.{region}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("{target_prefix}.{operation}"))
        .header("authorization", authorization(signing_name, region))
        .body(Bytes::from(request.to_string()))
        .expect("a well-formed request");
    let response = router.dispatch(http_request).await;
    let status = response.status().as_u16();
    let answered: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, answered)
}

/// Whether Resource Groups holds a group of `name`: `POST /get-group` ("Group" takes the
/// group's name or its ARN), which answers its modelled `NotFoundException` for one it does not
/// hold.
async fn group_is_held(router: &MultiServiceRouter, region: &str, name: &str) -> bool {
    let (status, _) = rest_json(
        router,
        "resource-groups",
        region,
        "POST",
        "/get-group",
        Some(json!({ "Group": name })),
    )
    .await;
    status == 200
}

/// Whether EventBridge Scheduler holds a schedule group of `name`: `GET
/// /schedule-groups/{Name}`, which answers its modelled `ResourceNotFoundException` for one it
/// does not hold.
async fn schedule_group_is_held(router: &MultiServiceRouter, region: &str, name: &str) -> bool {
    let (status, _) = rest_json(
        router,
        "scheduler",
        region,
        "GET",
        &format!("/schedule-groups/{name}"),
        None,
    )
    .await;
    status == 200
}

/// Whether Parameter Store holds a parameter of `name`: `GetParameter`, which answers its
/// modelled `ParameterNotFound` for one it does not hold.
async fn parameter_is_held(router: &MultiServiceRouter, region: &str, name: &str) -> bool {
    let (status, _) = json_rpc(
        router,
        "ssm",
        "AmazonSSM",
        region,
        "GetParameter",
        &json!({ "Name": name }),
    )
    .await;
    status == 200
}

/// The `DescribeStacks` answer for `stack` once its operation has left `*_IN_PROGRESS`, or a
/// panic when nothing settled it inside [`SETTLE_DEADLINE`].
async fn settled_stack(
    router: &MultiServiceRouter,
    region: &str,
    case: &str,
    stack: &str,
) -> String {
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let (status, described) =
            cloudformation(router, region, "DescribeStacks", &[("StackName", stack)]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from DescribeStacks({stack}), got {status} with \
             body {described}"
        );
        let reached = opt_element(&described, "StackStatus").unwrap_or_default();
        if !reached.ends_with("_IN_PROGRESS") {
            return described;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: {stack} was still {reached:?} after {SETTLE_DEADLINE:?}, so nothing \
             settled it: {described}"
        );
        tokio::time::sleep(SETTLE_INTERVAL).await;
    }
}

/// The text of one element of an answer, with the entities the XML serializer escaped decoded
/// back — so a reason quoting an identifier compares as the service wrote it rather than as its
/// escaping.
fn text(xml: &str, tag: &str) -> String {
    elements(xml, tag).into_iter().next().unwrap_or_default()
}

/// One stack event, as a client reads it off `DescribeStackEvents`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct StackEvent {
    logical_id: String,
    status: String,
    detailed_status: String,
    reason: String,
}

/// Every event `DescribeStackEvents` reports for `stack`, newest first.
async fn stack_events(
    router: &MultiServiceRouter,
    region: &str,
    case: &str,
    stack: &str,
) -> Vec<StackEvent> {
    let (status, body) =
        cloudformation(router, region, "DescribeStackEvents", &[("StackName", stack)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from DescribeStackEvents({stack}), got {status} with \
         body {body}"
    );
    members_of(&body)
        .into_iter()
        .map(|event| StackEvent {
            logical_id: text(event, "LogicalResourceId"),
            status: text(event, "ResourceStatus"),
            detailed_status: text(event, "DetailedStatus"),
            reason: text(event, "ResourceStatusReason"),
        })
        .collect()
}

/// One validation RESULT, as a client reads it off `DescribeEvents`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ValidationResult {
    logical_id: String,
    resource_type: String,
    event_type: String,
    name: String,
    status: String,
    failure_mode: String,
    reason: String,
    path: String,
}

/// The validation results `DescribeEvents` reports for `stack`: one per operation event that
/// carries a `ValidationName`.
async fn validation_results(
    router: &MultiServiceRouter,
    region: &str,
    case: &str,
    stack: &str,
) -> Vec<ValidationResult> {
    let (status, body) =
        cloudformation(router, region, "DescribeEvents", &[("StackName", stack)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from DescribeEvents({stack}), got {status} with body \
         {body}"
    );
    members_of(&body)
        .into_iter()
        .filter(|event| opt_element(event, "ValidationName").is_some())
        .map(|event| ValidationResult {
            logical_id: text(event, "LogicalResourceId"),
            resource_type: text(event, "ResourceType"),
            event_type: text(event, "EventType"),
            name: text(event, "ValidationName"),
            status: text(event, "ValidationStatus"),
            failure_mode: text(event, "ValidationFailureMode"),
            reason: text(event, "ValidationStatusReason"),
            path: text(event, "ValidationPath"),
        })
        .collect()
}

/// The logical ids `ListStackResources` reports for `stack`, sorted.
async fn listed_resources(
    router: &MultiServiceRouter,
    region: &str,
    case: &str,
    stack: &str,
) -> Vec<String> {
    let (status, body) =
        cloudformation(router, region, "ListStackResources", &[("StackName", stack)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from ListStackResources({stack}), got {status} with \
         body {body}"
    );
    let mut listed = elements(&body, "LogicalResourceId");
    listed.sort();
    listed
}

/// `CreateStack` with `template`, plus whatever else the row asks for beyond it.
async fn create_stack(
    router: &MultiServiceRouter,
    region: &str,
    stack: &str,
    template: &str,
    extra: &[(&str, &str)],
) -> (u16, String) {
    let mut members: Vec<(&str, &str)> = vec![("StackName", stack), ("TemplateBody", template)];
    members.extend_from_slice(extra);
    cloudformation(router, region, "CreateStack", &members).await
}

/// The service that OWNS a row's contested type, which is both who is asked whether the name is
/// taken and whose own create decides how a name in use is refused.
#[derive(Debug, Clone, Copy)]
enum Owner {
    ResourceGroups,
    Scheduler,
    ParameterStore,
}

/// Whether the owning service holds a resource of the row's type under `name`, read through
/// that service's OWN wire — the only place the answer lives.
async fn is_held(router: &MultiServiceRouter, owner: Owner, region: &str, name: &str) -> bool {
    match owner {
        Owner::ResourceGroups => group_is_held(router, region, name).await,
        Owner::Scheduler => schedule_group_is_held(router, region, name).await,
        Owner::ParameterStore => parameter_is_held(router, region, name).await,
    }
}

/// One row of the table: the contested type, and who answers a name of it that is in use.
struct Row {
    case: &'static str,
    /// The Region the two stacks are deployed in, and so the Region the names live in.
    region: &'static str,
    /// The two stacks: the one that manages the name, and the one that asks for it again.
    holding_stack: &'static str,
    second_stack: &'static str,
    resource_type: &'static str,
    owner: Owner,
    /// The name both templates declare for the contested resource.
    contested: &'static str,
    /// The uncontested resource declared beside it, which nothing holds.
    sibling: &'static str,
    /// Whether CloudFormation's pre-deployment existence check is what refuses the second
    /// deployment: it is, UNLESS the owning service's create models an already-exists error, in
    /// which case the collision is left to the deployment and reported on the failed resource
    /// naming the stack that holds the name.
    refused_at_validation: bool,
    /// One declaration of the row's type under `name`, as its template carries it.
    declaration: fn(&str) -> Value,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            // Resource Groups' `CreateGroup` models no already-exists error, so a group name in
            // use comes back as a plain bad request.
            case: "a resource group name another stack of the Region manages",
            region: "us-east-1",
            holding_stack: "rg-name-holder",
            second_stack: "rg-name-second",
            resource_type: "AWS::ResourceGroups::Group",
            owner: Owner::ResourceGroups,
            contested: "rg-name-contested",
            sibling: "rg-name-sibling",
            refused_at_validation: true,
            declaration: |name| {
                json!({
                    "Type": "AWS::ResourceGroups::Group",
                    "Properties": {
                        "Name": name,
                        "Description": "a group a stack declared",
                        "ResourceQuery": {
                            "Type": "TAG_FILTERS_1_0",
                            "Query": {
                                "ResourceTypeFilters": ["AWS::AllSupported"],
                                "TagFilters": [{ "Key": "suite", "Values": ["name-conflict"] }],
                            },
                        },
                    },
                })
            },
        },
        Row {
            // EventBridge Scheduler's `CreateScheduleGroup` models a conflict, which is its own
            // refusal class and not the already-exists one.
            case: "a schedule group name another stack of the Region manages",
            region: "eu-west-1",
            holding_stack: "sched-name-holder",
            second_stack: "sched-name-second",
            resource_type: "AWS::Scheduler::ScheduleGroup",
            owner: Owner::Scheduler,
            contested: "sched-name-contested",
            sibling: "sched-name-sibling",
            refused_at_validation: true,
            declaration: |name| {
                json!({
                    "Type": "AWS::Scheduler::ScheduleGroup",
                    "Properties": { "Name": name },
                })
            },
        },
        Row {
            // The control for the other branch of the rule: `PutParameter` models
            // `ParameterAlreadyExists`, so CloudFormation leaves the collision to the
            // deployment and reports the holding stack on the failed resource.
            case: "the control: a parameter name another stack manages, whose create models an \
                   already-exists refusal",
            region: "ap-southeast-2",
            holding_stack: "param-name-holder",
            second_stack: "param-name-second",
            resource_type: "AWS::SSM::Parameter",
            owner: Owner::ParameterStore,
            contested: "/name-conflict/contested",
            sibling: "/name-conflict/sibling",
            refused_at_validation: false,
            declaration: |name| {
                json!({
                    "Type": "AWS::SSM::Parameter",
                    "Properties": {
                        "Name": name,
                        "Type": "String",
                        "Value": "a parameter a stack declared",
                    },
                })
            },
        },
    ]
}

/// The template a stack deploys: the contested declaration, and — for the second stack — one
/// uncontested resource of the same type beside it, so a deployment that ran at all is visible.
fn template(row: &Row, with_sibling: bool) -> String {
    let mut resources = serde_json::Map::new();
    resources.insert(CONTESTED.to_string(), (row.declaration)(row.contested));
    if with_sibling {
        resources.insert(SIBLING.to_string(), (row.declaration)(row.sibling));
    }
    json!({ "Resources": Value::Object(resources) }).to_string()
}

/// Every row: a second stack asking for a name the first stack manages is refused, at the stage
/// the owning service's own modelled refusals decide — and the resource the first stack manages
/// survives either way.
#[tokio::test]
async fn a_managed_name_is_refused_at_the_stage_the_owning_creates_errors_decide() {
    for row in rows() {
        let case = row.case;
        let region = row.region;
        let router = build_router();

        // The stack that MANAGES the name, which really creates the resource in the service
        // that owns it: the positive control the second stack's refusal is about.
        let (status, created) = create_stack(
            &router,
            region,
            row.holding_stack,
            &template(&row, false),
            &[],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: CreateStack({}) must answer 200, got {status} with body {created}",
            row.holding_stack
        );
        let settled = settled_stack(&router, region, case, row.holding_stack).await;
        let reached = opt_element(&settled, "StackStatus").unwrap_or_default();
        assert_eq!(
            reached, CREATE_COMPLETE,
            "case {case:?}: expected the holding stack to settle {CREATE_COMPLETE}, got \
             {reached:?} in {settled}"
        );
        let holding_stack_id = text(&settled, "StackId");
        assert!(
            is_held(&router, row.owner, region, row.contested).await,
            "case {case:?}: the owning service must hold {:?} once the first stack deployed it",
            row.contested
        );

        // ...and the second stack, asking for that same name.
        let (status, created) = create_stack(
            &router,
            region,
            row.second_stack,
            &template(&row, true),
            &[],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: CreateStack({}) must answer 200 — the request is valid and the \
             stack exists — got {status} with body {created}",
            row.second_stack
        );
        let settled = settled_stack(&router, region, case, row.second_stack).await;
        let reached = opt_element(&settled, "StackStatus").unwrap_or_default();
        assert_eq!(
            reached, ROLLBACK_COMPLETE,
            "case {case:?}: expected the second stack to settle {ROLLBACK_COMPLETE}, got \
             {reached:?} in {settled}"
        );

        let aggregate = validation_summary(1);
        let recorded = stack_events(&router, region, case, row.second_stack).await;
        let on_the_stack: Vec<&StackEvent> = recorded
            .iter()
            .filter(|event| event.logical_id == row.second_stack && event.status == CREATE_FAILED)
            .collect();
        let results = validation_results(&router, region, case, row.second_stack).await;
        let listed = listed_resources(&router, region, case, row.second_stack).await;

        if row.refused_at_validation {
            // The stack's own failure event is where the aggregate sentence is reported, beside
            // the detailed status the model gives a validation failure — so a client reading the
            // rolled-back stack's events learns WHY it was refused.
            assert_eq!(
                on_the_stack.len(),
                1,
                "case {case:?}: expected exactly one stack-level {CREATE_FAILED} for the \
                 refused validation, got {recorded:?}"
            );
            let event = on_the_stack[0];
            assert_eq!(
                (event.detailed_status.as_str(), event.reason.as_str()),
                (DETAILED_STATUS_VALIDATION_FAILED, aggregate.as_str()),
                "case {case:?}: expected the stack's failure event to report \
                 {DETAILED_STATUS_VALIDATION_FAILED} and {aggregate:?}, got {event:?}"
            );
            let settled_reason = opt_element(&settled, "StackStatusReason").unwrap_or_default();
            assert_eq!(
                settled_reason, aggregate,
                "case {case:?}: expected the stack to report {aggregate:?}, got \
                 {settled_reason:?}"
            );

            // ...and the per-error detail is the validation result `DescribeEvents` carries,
            // about the resource nothing was done to.
            let expected_results = vec![ValidationResult {
                logical_id: CONTESTED.to_string(),
                resource_type: row.resource_type.to_string(),
                event_type: VALIDATION_ERROR.to_string(),
                name: NAME_CONFLICT_VALIDATION.to_string(),
                status: VALIDATION_STATUS_FAILED.to_string(),
                failure_mode: VALIDATION_FAILURE_MODE_FAIL.to_string(),
                reason: already_exists(row.resource_type, row.contested),
                path: resource_path(CONTESTED),
            }];
            assert_eq!(
                results, expected_results,
                "case {case:?}: expected the validation results {expected_results:?}, got \
                 {results:?}"
            );

            // Nothing was asked of the owning service: the stack lists no resource, and neither
            // the contested declaration nor the uncontested one beside it reports an event.
            assert!(
                listed.is_empty(),
                "case {case:?}: expected the refused stack to list no resource, got {listed:?}"
            );
            let about_the_resources: Vec<&StackEvent> = recorded
                .iter()
                .filter(|event| event.logical_id == CONTESTED || event.logical_id == SIBLING)
                .collect();
            assert!(
                about_the_resources.is_empty(),
                "case {case:?}: expected no resource of the refused stack to report an event, \
                 got {about_the_resources:?}"
            );
            assert!(
                !is_held(&router, row.owner, region, row.sibling).await,
                "case {case:?}: the uncontested sibling must not have been created, yet the \
                 owning service holds {:?}",
                row.sibling
            );
        } else {
            // The other branch: the owning service's create models an already-exists refusal,
            // so the deployment runs and the collision is reported on the failed RESOURCE, in
            // CloudFormation's own words naming the stack that manages the name. No
            // pre-deployment validation refused anything, so the stack has no CREATE_FAILED
            // event of its own and no validation result at all.
            assert!(
                on_the_stack.is_empty(),
                "case {case:?}: expected no stack-level {CREATE_FAILED} where the deployment \
                 ran, got {on_the_stack:?}"
            );
            assert!(
                results.is_empty(),
                "case {case:?}: expected no validation result where the deployment ran, got \
                 {results:?}"
            );
            let expected_reason = already_exists_in_stack(row.contested, &holding_stack_id);
            let on_the_resource: Vec<&StackEvent> = recorded
                .iter()
                .filter(|event| {
                    event.logical_id == CONTESTED && event.status == CREATE_FAILED
                })
                .collect();
            assert!(
                on_the_resource
                    .iter()
                    .any(|event| event.reason == expected_reason),
                "case {case:?}: expected the failed resource to report {expected_reason:?}, got \
                 {on_the_resource:?}"
            );
        }

        // Either way, the resource the FIRST stack manages is untouched by the second stack's
        // failure: the refusal is only correct if what it was about survives it.
        assert!(
            is_held(&router, row.owner, region, row.contested).await,
            "case {case:?}: the resource the holding stack manages must survive the second \
             stack's failure, yet the owning service no longer holds {:?}",
            row.contested
        );
    }
}
