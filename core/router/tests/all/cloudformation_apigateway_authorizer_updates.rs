// SPDX-License-Identifier: CC0-1.0

//! What a CloudFormation stack update does to an `AWS::ApiGateway::Authorizer` it already
//! deployed — the authorizer over an Amazon Cognito user pool that decides who reaches a REST
//! API's stage.
//!
//! RULE under test: **the api an authorizer belongs to is fixed when API Gateway creates it —
//! `restApiId` is a URI label of every call that service publishes for an authorizer and none
//! of them moves one to another api — so a revision naming another api asks for a DIFFERENT
//! authorizer: the plan reports that change `RequiresRecreation` `Always`, `Evaluation`
//! `Static` and so `Replacement` `True`, and executing it creates the authorizer on the api
//! the revision names and takes the one it replaces down. Every OTHER property of the type is
//! a pointer `UpdateAuthorizer`'s patch surface writes, so a revision restating one is applied
//! to the authorizer that exists — `Replacement` `False`, `RequiresRecreation` `Never` — and
//! that authorizer keeps the identifier API Gateway assigned it, which is the stack's physical
//! resource id for it and what `Ref` and `Fn::GetAtt AuthorizerId` resolve to.**
//!
//! Why it matters: the authorizer's id is what a method's `authorizerId`, a stack output, an
//! exported value and anything a client stored name it by. An emulator that re-created the
//! authorizer for a cosmetic rename would leave every one of those pointing at an id
//! `GetAuthorizer` answers `NotFoundException` for, and one that applied a changed api in
//! place would report an authorizer moved that API Gateway never moved.
//!
//! Two crates have to agree for the rule to hold (CloudFormation plans and carries out the
//! change, API Gateway owns the authorizer and answers for it), so the suite lives here rather
//! than in either one.
//!
//! The rows differ along what the rule generalises over: WHICH property the revision restates
//! and what FORM that change takes — a name replaced, an integer window replaced, an optional
//! expression stated for the first time, an optional expression dropped, a single-valued
//! source moved, and a list-valued member whose one entry is exchanged for another pool's —
//! plus the create-only api, in both directions a move can be answered (onto an api the stack
//! holds, and onto one nothing resolves). Every expected value is computed from what the row
//! declares, never read back out of the answer being checked.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The awsQuery form encoder and the XML readers this crate writes ONCE
// (`tests/all/query_wire.rs`).
use crate::query_wire::{
    blocks_of, elements, form_encode, opt_element, outputs_of, physical_ids_of,
};

/// The Region every request here is signed for, and so the Region the stack's resources belong
/// to.
const REGION: &str = "us-east-1";

/// The statuses the stack operations below settle on.
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";
const UPDATE_COMPLETE: &str = "UPDATE_COMPLETE";
const UPDATE_ROLLBACK_COMPLETE: &str = "UPDATE_ROLLBACK_COMPLETE";

/// The `ChangeAction`, `Replacement`, `RequiresRecreation` and `EvaluationType` values this
/// suite reads off a plan, which are values of those four enums in the CloudFormation model.
const MODIFY: &str = "Modify";
const REPLACEMENT_TRUE: &str = "True";
const REPLACEMENT_FALSE: &str = "False";
const ALWAYS: &str = "Always";
const NEVER: &str = "Never";
const STATIC: &str = "Static";

/// The logical ids the template declares.
const AUTH: &str = "Auth";
const API: &str = "Api";
const OTHER_API: &str = "OtherApi";
const POOL: &str = "Pool";
const SECOND_POOL: &str = "SecondPool";

/// The `AuthorizerType` every revision declares: "COGNITO_USER_POOLS for using an Amazon
/// Cognito user pool" (`AuthorizerType`, as
/// `smithy_query(query="shape",shape="AuthorizerType")` lists it).
const AUTHORIZER_TYPE: &str = "COGNITO_USER_POOLS";

/// The `authType` API Gateway fills in for an authorizer of that type, which its own read
/// reports beside the members the declaration states.
const AUTH_TYPE: &str = "cognito_user_pools";

/// The error code API Gateway answers for an authorizer it does not hold: its `NotFoundException`
/// (`smithy_query(query="operation",operation="GetAuthorizer")` declares it at httpError 404).
const NOT_FOUND: &str = "NotFoundException";

/// An api identifier nothing in the account resolves, which is what makes the move onto it a
/// change the owning service refuses.
const UNRESOLVED_API_ID: &str = "zzzzzzzzzz";

/// How long a wait for a stack or a change set to settle is given. Generous on purpose: what is
/// waited FOR is the operation settling, on the stack's own clock, and every wait ends as soon
/// as that condition holds rather than after a fixed span.
const SETTLE_DEADLINE: Duration = Duration::from_secs(120);

/// How long one look-again waits before asking again.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// The emulator as it is ASSEMBLED, on one engine: the authorizer CloudFormation creates is the
/// authorizer this suite then reads through API Gateway.
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = aws_emulator_router::build_router(engine);
    // The signature is never checked here, as in every other suite of this crate; the
    // credential scope is what routes a request.
    router.set_request_authentication(false);
    router
}

/// A SigV4 `Authorization` header whose credential scope names `service`, which is what routes
/// the request and what each handler reads its Region from.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host, Signature=0000000000000000000000000000000000000000000000000000000000000000"
    )
}

/// Call one CloudFormation operation over its awsQuery wire.
async fn cloudformation(
    router: &MultiServiceRouter,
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
        .header("host", format!("cloudformation.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization("cloudformation"))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, String::from_utf8_lossy(response.body()).to_string())
}

/// Read one API Gateway control-plane resource over its restJson1 wire, which is how a client
/// reads back what the stack reported.
async fn apigateway(router: &MultiServiceRouter, uri: &str) -> (u16, Value) {
    let request = http::Request::builder()
        .method("GET")
        .uri(uri)
        .header("host", format!("apigateway.{REGION}.amazonaws.com"))
        .header("content-type", "application/json")
        .header("authorization", authorization("apigateway"))
        .body(Bytes::new())
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let answered: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, answered)
}

/// Poll `stack` until its status is no longer an `*_IN_PROGRESS` one, and answer the status it
/// settled in together with the `DescribeStacks` answer it was read from.
async fn settled(router: &MultiServiceRouter, case: &str, stack: &str) -> (String, String) {
    let giving_up_at = tokio::time::Instant::now() + SETTLE_DEADLINE;
    loop {
        let (status, body) =
            cloudformation(router, "DescribeStacks", &[("StackName", stack)]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from DescribeStacks, got {status} with body {body}"
        );
        let reached = opt_element(&body, "StackStatus").unwrap_or_default();
        if !reached.is_empty() && !reached.ends_with("_IN_PROGRESS") {
            return (reached, body);
        }
        assert!(
            tokio::time::Instant::now() < giving_up_at,
            "case {case:?}: {stack} was still {reached:?} after {SETTLE_DEADLINE:?}, so nothing \
             settled it: {body}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Poll a change set until its creation has settled, and answer that `DescribeChangeSet` answer.
async fn settled_change_set(
    router: &MultiServiceRouter,
    case: &str,
    stack: &str,
    change_set: &str,
) -> String {
    let giving_up_at = tokio::time::Instant::now() + SETTLE_DEADLINE;
    loop {
        let (status, body) = cloudformation(
            router,
            "DescribeChangeSet",
            &[("ChangeSetName", change_set), ("StackName", stack)],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from DescribeChangeSet, got {status} with {body}"
        );
        let reached = opt_element(&body, "Status").unwrap_or_default();
        if reached == "CREATE_COMPLETE" || reached == "FAILED" {
            return body;
        }
        assert!(
            tokio::time::Instant::now() < giving_up_at,
            "case {case:?}: the change set {change_set} was still {reached:?} after \
             {SETTLE_DEADLINE:?}: {body}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The reasons the stack recorded for the resources that failed, for a failure message that
/// says WHY a deployment did not reach the status the row expected.
async fn reported_failures(router: &MultiServiceRouter, stack: &str) -> Vec<String> {
    let (_, events) =
        cloudformation(router, "DescribeStackEvents", &[("StackName", stack)]).await;
    elements(&events, "ResourceStatusReason")
}

/// One `ResourceChangeDetail`, flattened to the three members this suite reads off it.
#[derive(Debug, PartialEq, Eq)]
struct Detail {
    property: Option<String>,
    requires_recreation: Option<String>,
    evaluation: Option<String>,
}

/// One `ResourceChange` as `DescribeChangeSet` reports it.
#[derive(Debug)]
struct ReportedChange {
    action: String,
    replacement: Option<String>,
    details: Vec<Detail>,
}

/// Every `ResourceChange` an answer carries, keyed by the logical id it is about — the plan as
/// a client reading it by logical id sees it.
fn plan_of(body: &str) -> BTreeMap<String, ReportedChange> {
    blocks_of(body, "ResourceChange")
        .into_iter()
        .map(|change| {
            let logical = opt_element(change, "LogicalResourceId").unwrap_or_default();
            let details = blocks_of(change, "Details")
                .first()
                .map(|details| {
                    blocks_of(details, "member")
                        .into_iter()
                        .map(|entry| Detail {
                            property: opt_element(entry, "Name"),
                            requires_recreation: opt_element(entry, "RequiresRecreation"),
                            evaluation: opt_element(entry, "Evaluation"),
                        })
                        .collect()
                })
                .unwrap_or_default();
            (
                logical,
                ReportedChange {
                    action: opt_element(change, "Action").unwrap_or_default(),
                    replacement: opt_element(change, "Replacement"),
                    details,
                },
            )
        })
        .collect()
}

/// The authorizer ONE revision declares, in the values a declaration states — so the template
/// it is deployed as and the record API Gateway must then report are both computed from the
/// same row rather than written down twice.
#[derive(Clone, Debug)]
struct Declared {
    /// What the authorizer is called, which `UpdateAuthorizer` writes on `/name`.
    name: String,
    /// The expression the authorizer reads a presented token from.
    identity_source: String,
    /// The window its results are cached for, in seconds.
    ttl: i64,
    /// The expression it validates an incoming identity token against, where the revision
    /// states one at all.
    validation: Option<String>,
    /// The logical id of the user pool whose ARN the revision names.
    pool: &'static str,
    /// The api the revision names, as the template states it: a reference to one of the
    /// stack's own apis, or a literal identifier.
    api: Value,
}

impl Declared {
    /// The `Properties` of the `AWS::ApiGateway::Authorizer` this revision declares.
    fn properties(&self) -> Value {
        let mut properties = json!({
            "Name": self.name,
            "RestApiId": self.api,
            "Type": AUTHORIZER_TYPE,
            "IdentitySource": self.identity_source,
            "AuthorizerResultTtlInSeconds": self.ttl,
            "ProviderARNs": [{ "Fn::GetAtt": [self.pool, "Arn"] }],
        });
        if let Some(validation) = &self.validation {
            properties
                .as_object_mut()
                .expect("an object of properties")
                .insert(
                    "IdentityValidationExpression".to_string(),
                    json!(validation),
                );
        }
        properties
    }

    /// The members `GetAuthorizer` must answer for this revision, as `(member, value)` pairs:
    /// each declared property under the member that read reports it as, with the pool ARN
    /// resolved to the value the stack published for the pool this revision names.
    fn reported_members(&self, pool_arn: &str) -> Vec<(&'static str, Value)> {
        let mut members = vec![
            ("name", json!(self.name)),
            ("type", json!(AUTHORIZER_TYPE)),
            ("authType", json!(AUTH_TYPE)),
            ("identitySource", json!(self.identity_source)),
            ("authorizerResultTtlInSeconds", json!(self.ttl)),
            ("providerARNs", json!([pool_arn])),
        ];
        if let Some(validation) = &self.validation {
            members.push(("identityValidationExpression", json!(validation)));
        }
        members
    }
}

/// The revision every row starts from: the authorizer as the CREATE deploys it.
fn first_revision(stack: &str) -> Declared {
    Declared {
        name: format!("{stack}-gate"),
        identity_source: "method.request.header.Authorization".to_string(),
        ttl: 300,
        validation: None,
        pool: POOL,
        api: json!({ "Ref": API }),
    }
}

/// The template a revision is deployed as: the stack's two user pools, its two REST APIs, and
/// the authorizer the revision declares — plus the outputs a client reads each published
/// identifier from.
fn template(stack: &str, authorizer: &Declared) -> String {
    let api = |suffix: &str| {
        json!({
            "Type": "AWS::ApiGateway::RestApi",
            "Properties": {
                "Name": format!("{stack}-{suffix}"),
                "EndpointConfiguration": { "Types": ["REGIONAL"] }
            }
        })
    };
    let pool = |suffix: &str| {
        json!({
            "Type": "AWS::Cognito::UserPool",
            "Properties": { "UserPoolName": format!("{stack}-{suffix}") }
        })
    };
    json!({
        "Resources": {
            POOL: pool("pool"),
            SECOND_POOL: pool("second-pool"),
            API: api("api"),
            OTHER_API: api("other-api"),
            AUTH: {
                "Type": "AWS::ApiGateway::Authorizer",
                "Properties": authorizer.properties()
            }
        },
        "Outputs": {
            "ApiId": { "Value": { "Ref": API } },
            "OtherApiId": { "Value": { "Ref": OTHER_API } },
            "PoolArn": { "Value": { "Fn::GetAtt": [POOL, "Arn"] } },
            "SecondPoolArn": { "Value": { "Fn::GetAtt": [SECOND_POOL, "Arn"] } },
            "AuthorizerRef": { "Value": { "Ref": AUTH } },
            "AuthorizerId": { "Value": { "Fn::GetAtt": [AUTH, "AuthorizerId"] } }
        }
    })
    .to_string()
}

/// Deploy `template` as `stack` through `action` (`CreateStack` or `UpdateStack`), asserting the
/// submission itself was accepted.
async fn deploy(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    stack: &str,
    template: &str,
) {
    let (status, body) = cloudformation(
        router,
        action,
        &[("StackName", stack), ("TemplateBody", template)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {action}, got {status} with body {body}"
    );
}

/// The plan a change set over `template` reports for the authorizer, asserting the change set
/// itself was created.
async fn planned_change(
    router: &MultiServiceRouter,
    case: &str,
    stack: &str,
    change_set: &str,
    template: &str,
) -> ReportedChange {
    let (status, body) = cloudformation(
        router,
        "CreateChangeSet",
        &[
            ("StackName", stack),
            ("ChangeSetName", change_set),
            ("ChangeSetType", "UPDATE"),
            ("TemplateBody", template),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from CreateChangeSet, got {status} with body {body}"
    );
    let described = settled_change_set(router, case, stack, change_set).await;
    assert_eq!(
        opt_element(&described, "Status").as_deref(),
        Some("CREATE_COMPLETE"),
        "case {case:?}: expected the change set to be created, got {described}"
    );
    let mut plan = plan_of(&described);
    plan.remove(AUTH).unwrap_or_else(|| {
        panic!(
            "case {case:?}: expected a change for {AUTH}, the plan reports {:?}",
            plan.keys().collect::<Vec<_>>()
        )
    })
}

/// The authorizers the api `api_id` holds, under the `item` member that service's model gives a
/// collection page (`jsonName: item`); an empty collection carries no `item` at all, which is
/// the same claim as an empty list.
async fn authorizers(router: &MultiServiceRouter, case: &str, api_id: &str) -> Vec<Value> {
    let (status, page) = apigateway(router, &format!("/restapis/{api_id}/authorizers")).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from GetAuthorizers({api_id}), got {status} with {page}"
    );
    page.get("item")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// The authorizer `authorizer_id` of the api `api_id`, read through `GetAuthorizer`.
async fn authorizer(
    router: &MultiServiceRouter,
    case: &str,
    api_id: &str,
    authorizer_id: &str,
) -> Value {
    let (status, record) =
        apigateway(router, &format!("/restapis/{api_id}/authorizers/{authorizer_id}")).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from GetAuthorizer({api_id}, {authorizer_id}), got \
         {status} with {record}"
    );
    record
}

/// One output of the settled stack, which is a value the deployment published.
fn published(case: &str, described: &str, output: &str) -> String {
    outputs_of(described)
        .get(output)
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: expected a {output} output in {described}"))
}

/// The physical resource id the stack records for `logical_id`.
async fn physical_id(
    router: &MultiServiceRouter,
    case: &str,
    stack: &str,
    logical_id: &str,
) -> String {
    let (status, body) =
        cloudformation(router, "DescribeStackResources", &[("StackName", stack)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from DescribeStackResources, got {status} with {body}"
    );
    physical_ids_of(&body)
        .get(logical_id)
        .cloned()
        .unwrap_or_else(|| {
            panic!("case {case:?}: expected a physical id for {logical_id}, got {body}")
        })
}

/// Hold the authorizer `api_id` holds under `authorizer_id` to the record `declared` asks for:
/// every member that read reports, and the absence of the one the revision states none of.
async fn assert_reported(
    router: &MultiServiceRouter,
    case: &str,
    api_id: &str,
    authorizer_id: &str,
    declared: &Declared,
    pool_arn: &str,
) {
    let record = authorizer(router, case, api_id, authorizer_id).await;
    assert_eq!(
        record.get("id").and_then(Value::as_str),
        Some(authorizer_id),
        "case {case:?}: expected the authorizer to read back under its own id, got {record}"
    );
    for (member, expected) in declared.reported_members(pool_arn) {
        assert_eq!(
            record.get(member),
            Some(&expected),
            "case {case:?}: expected {member} to be {expected}, got {record}"
        );
    }
    if declared.validation.is_none() {
        assert!(
            record.get("identityValidationExpression").is_none(),
            "case {case:?}: the revision states no IdentityValidationExpression, so the \
             authorizer carries none, got {record}"
        );
    }
}

/// One row of the in-place table: the property this revision restates, and the revision itself
/// — each differing from the one before it in exactly that one property.
struct Row {
    case: &'static str,
    property: &'static str,
    declared: Declared,
}

/// The revisions, in the order they are deployed: each is the previous one with ONE property
/// restated, which is what makes the plan's single detail the property the row names.
fn rows(stack: &str) -> Vec<Row> {
    let mut revision = first_revision(stack);
    let mut rows = Vec::new();
    let mut push = |case: &'static str, property: &'static str, revision: &Declared| {
        rows.push(Row {
            case,
            property,
            declared: revision.clone(),
        });
    };
    revision.name = format!("{stack}-renamed-gate");
    push("only the authorizer's Name restated", "Name", &revision);
    revision.ttl = 900;
    push(
        "the window its results are cached for, replaced",
        "AuthorizerResultTtlInSeconds",
        &revision,
    );
    revision.validation = Some("^[a-z0-9-]+$".to_string());
    push(
        "a validation expression stated for the first time",
        "IdentityValidationExpression",
        &revision,
    );
    revision.identity_source = "method.request.header.X-Token".to_string();
    push(
        "the identity source moved to another header",
        "IdentitySource",
        &revision,
    );
    revision.pool = SECOND_POOL;
    push(
        "the list-valued member exchanged for the stack's other user pool",
        "ProviderARNs",
        &revision,
    );
    revision.validation = None;
    push(
        "the validation expression the revision no longer states",
        "IdentityValidationExpression",
        &revision,
    );
    rows
}

#[tokio::test]
async fn an_updatable_property_is_applied_in_place_and_the_authorizer_keeps_its_id() {
    let case = "the authorizer as the create deploys it";
    let stack = "apigw-authorizer-in-place-update";
    let router = build_router();
    let created = first_revision(stack);
    deploy(
        &router,
        case,
        "CreateStack",
        stack,
        &template(stack, &created),
    )
    .await;
    let (status, described) = settled(&router, case, stack).await;
    assert_eq!(
        status, CREATE_COMPLETE,
        "case {case:?}: expected the stack to reach {CREATE_COMPLETE}, got {status:?} with \
         resource failures {:?}",
        reported_failures(&router, stack).await
    );
    let api_id = published(case, &described, "ApiId");
    let pool_arns: BTreeMap<&str, String> = [
        (POOL, published(case, &described, "PoolArn")),
        (SECOND_POOL, published(case, &described, "SecondPoolArn")),
    ]
    .into_iter()
    .collect();
    // The id API Gateway ASSIGNED the authorizer, which is what every assertion below is about.
    let assigned = published(case, &described, "AuthorizerId");
    assert_eq!(
        published(case, &described, "AuthorizerRef"),
        assigned,
        "case {case:?}: Ref returns the authorizer id, which is the AuthorizerId attribute too, \
         got {described}"
    );
    assert_reported(
        &router,
        case,
        &api_id,
        &assigned,
        &created,
        &pool_arns[created.pool],
    )
    .await;

    for (index, row) in rows(stack).iter().enumerate() {
        let case = row.case;
        let property = row.property;
        let body = template(stack, &row.declared);

        // ---- the plan: a change the owning service's own patch applies ----
        let change_set = format!("in-place-{index}");
        let change = planned_change(&router, case, stack, &change_set, &body).await;
        assert_eq!(
            change.action, MODIFY,
            "case {case:?}: expected {MODIFY} for {AUTH}, got {change:?}"
        );
        assert_eq!(
            change.replacement.as_deref(),
            Some(REPLACEMENT_FALSE),
            "case {case:?}: {property} is a pointer UpdateAuthorizer writes, so expected \
             Replacement {REPLACEMENT_FALSE}, got {change:?}"
        );
        let named: Vec<Option<&str>> = change
            .details
            .iter()
            .map(|detail| detail.property.as_deref())
            .collect();
        assert_eq!(
            named,
            vec![Some(property)],
            "case {case:?}: expected the plan to report the one property the revision restates, \
             got {change:?}"
        );
        assert_eq!(
            change.details[0].requires_recreation.as_deref(),
            Some(NEVER),
            "case {case:?}: a property that call takes a new value for recreates nothing, so \
             expected {NEVER}, got {change:?}"
        );

        // ---- the execution: the authorizer that exists is patched ----
        deploy(&router, case, "UpdateStack", stack, &body).await;
        let (status, described) = settled(&router, case, stack).await;
        assert_eq!(
            status, UPDATE_COMPLETE,
            "case {case:?}: expected the stack to reach {UPDATE_COMPLETE}, got {status:?} with \
             resource failures {:?}",
            reported_failures(&router, stack).await
        );
        assert_eq!(
            published(case, &described, "AuthorizerId"),
            assigned,
            "case {case:?}: restating {property} is applied in place, so the id API Gateway \
             assigned is unchanged ({assigned})"
        );
        assert_eq!(
            published(case, &described, "AuthorizerRef"),
            assigned,
            "case {case:?}: Ref resolves to that same id, got {described}"
        );
        assert_eq!(
            physical_id(&router, case, stack, AUTH).await,
            assigned,
            "case {case:?}: the stack's physical resource id for {AUTH} is the id API Gateway \
             assigned ({assigned})"
        );
        // ...and the api holds that ONE authorizer, carrying what the revision now states.
        let held = authorizers(&router, case, &api_id).await;
        assert_eq!(
            held.len(),
            1,
            "case {case:?}: a change applied in place leaves the api holding one authorizer, \
             got {held:?}"
        );
        assert_reported(
            &router,
            case,
            &api_id,
            &assigned,
            &row.declared,
            &pool_arns[row.declared.pool],
        )
        .await;
    }
}

#[tokio::test]
async fn moving_an_authorizer_to_another_api_replaces_it() {
    let case = "the authorizer's RestApiId moved to the stack's other api";
    let stack = "apigw-authorizer-api-move";
    let router = build_router();
    let created = first_revision(stack);
    deploy(
        &router,
        case,
        "CreateStack",
        stack,
        &template(stack, &created),
    )
    .await;
    let (status, described) = settled(&router, case, stack).await;
    assert_eq!(
        status, CREATE_COMPLETE,
        "case {case:?}: expected the stack to reach {CREATE_COMPLETE}, got {status:?} with \
         resource failures {:?}",
        reported_failures(&router, stack).await
    );
    let api_id = published(case, &described, "ApiId");
    let other_api_id = published(case, &described, "OtherApiId");
    let pool_arn = published(case, &described, "PoolArn");
    let before = published(case, &described, "AuthorizerId");

    // ---- the plan: a create-only property, so a replacement ----
    let moved = Declared {
        api: json!({ "Ref": OTHER_API }),
        ..created.clone()
    };
    let body = template(stack, &moved);
    let change = planned_change(&router, case, stack, "move-the-api", &body).await;
    assert_eq!(
        change.action, MODIFY,
        "case {case:?}: expected {MODIFY} for {AUTH}, got {change:?}"
    );
    assert_eq!(
        change.replacement.as_deref(),
        Some(REPLACEMENT_TRUE),
        "case {case:?}: no call of that service moves an authorizer to another api, so expected \
         Replacement {REPLACEMENT_TRUE}, got {change:?}"
    );
    let expected = Detail {
        property: Some("RestApiId".to_string()),
        requires_recreation: Some(ALWAYS.to_string()),
        evaluation: Some(STATIC.to_string()),
    };
    assert!(
        change.details.contains(&expected),
        "case {case:?}: expected the detail {expected:?}, got {change:?}"
    );

    // ---- the execution: the authorizer is created on the named api and the old one goes ----
    let (status, executed) = cloudformation(
        &router,
        "ExecuteChangeSet",
        &[("StackName", stack), ("ChangeSetName", "move-the-api")],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from ExecuteChangeSet, got {status} with {executed}"
    );
    let (status, described) = settled(&router, case, stack).await;
    assert_eq!(
        status, UPDATE_COMPLETE,
        "case {case:?}: expected the stack to reach {UPDATE_COMPLETE}, got {status:?} with \
         resource failures {:?}",
        reported_failures(&router, stack).await
    );
    let after = published(case, &described, "AuthorizerId");
    assert_ne!(
        after, before,
        "case {case:?}: the authorizer on the named api is another authorizer, so API Gateway \
         assigned it an id of its own ({before})"
    );
    assert_eq!(
        physical_id(&router, case, stack, AUTH).await,
        after,
        "case {case:?}: the stack's physical resource id for {AUTH} is the replacement's id \
         ({after})"
    );
    // The api the revision names holds it, configured exactly as the revision declares.
    let held = authorizers(&router, case, &other_api_id).await;
    assert_eq!(
        held.iter()
            .filter_map(|record| record.get("id").and_then(Value::as_str))
            .collect::<Vec<&str>>(),
        vec![after.as_str()],
        "case {case:?}: expected {other_api_id} to hold exactly the moved authorizer, got \
         {held:?}"
    );
    assert_reported(&router, case, &other_api_id, &after, &moved, &pool_arn).await;
    // ...and the api it left holds none at all: the replacement took the old authorizer down.
    let left = authorizers(&router, case, &api_id).await;
    assert!(
        left.is_empty(),
        "case {case:?}: expected {api_id} to hold no authorizer once the move is executed, got \
         {left:?}"
    );
    let (status, refused) =
        apigateway(&router, &format!("/restapis/{api_id}/authorizers/{before}")).await;
    assert_eq!(
        status, 404,
        "case {case:?}: expected 404 from GetAuthorizer on the replaced authorizer {before}, \
         got {status} with {refused}"
    );
    assert_eq!(
        refused
            .get("__type")
            .or_else(|| refused.get("code"))
            .and_then(Value::as_str)
            .map(|code| code.rsplit('#').next().unwrap_or(code).to_string())
            .as_deref(),
        Some(NOT_FOUND),
        "case {case:?}: expected {NOT_FOUND} for the replaced authorizer, got {refused}"
    );
}

#[tokio::test]
async fn moving_an_authorizer_onto_an_api_nothing_resolves_rolls_the_update_back() {
    let case = "the authorizer's RestApiId moved onto an api the account does not hold";
    let stack = "apigw-authorizer-api-move-unresolved";
    let router = build_router();
    let created = first_revision(stack);
    deploy(
        &router,
        case,
        "CreateStack",
        stack,
        &template(stack, &created),
    )
    .await;
    let (status, described) = settled(&router, case, stack).await;
    assert_eq!(
        status, CREATE_COMPLETE,
        "case {case:?}: expected the stack to reach {CREATE_COMPLETE}, got {status:?} with \
         resource failures {:?}",
        reported_failures(&router, stack).await
    );
    let api_id = published(case, &described, "ApiId");
    let pool_arn = published(case, &described, "PoolArn");
    let before = published(case, &described, "AuthorizerId");

    let unresolved = Declared {
        api: json!(UNRESOLVED_API_ID),
        ..created.clone()
    };
    deploy(
        &router,
        case,
        "UpdateStack",
        stack,
        &template(stack, &unresolved),
    )
    .await;
    let (status, _) = settled(&router, case, stack).await;
    assert_eq!(
        status, UPDATE_ROLLBACK_COMPLETE,
        "case {case:?}: the replacement cannot be created where no api resolves, so the update \
         is rolled back; got {status:?} with resource failures {:?}",
        reported_failures(&router, stack).await
    );
    // The authorizer the stack had is untouched: the replacement is created BEFORE the resource
    // it replaces is taken down, so a replacement that was never created took nothing with it.
    assert_eq!(
        physical_id(&router, case, stack, AUTH).await,
        before,
        "case {case:?}: expected {AUTH} to keep the id API Gateway assigned it ({before})"
    );
    let held = authorizers(&router, case, &api_id).await;
    assert_eq!(
        held.iter()
            .filter_map(|record| record.get("id").and_then(Value::as_str))
            .collect::<Vec<&str>>(),
        vec![before.as_str()],
        "case {case:?}: expected {api_id} to hold exactly the authorizer it held, got {held:?}"
    );
    assert_reported(&router, case, &api_id, &before, &created, &pool_arn).await;
}
