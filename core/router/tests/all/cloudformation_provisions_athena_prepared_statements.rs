// SPDX-License-Identifier: CC0-1.0

//! A CloudFormation stack that declares an `AWS::Athena::PreparedStatement` really prepares that
//! statement in Amazon Athena, in the workgroup its declaration names, and the handle the stack
//! publishes for it is the pair every Athena call on one takes.
//!
//! The rule under test: **a resource of a type this emulator provisions is created in the service
//! that OWNS it, through that service's own public API, and the identifier the stack publishes
//! for it is the type's own primary identifier — so the value `Ref` resolves to is a handle that
//! service's own read answers for, a changed declaration is carried out by that service's own
//! update, and deleting the stack releases the resource there.** For a prepared statement that
//! identifier is COMPOSITE: `CreatePreparedStatement`, `GetPreparedStatement`,
//! `UpdatePreparedStatement` and `DeletePreparedStatement` each address one by the statement's own
//! name TOGETHER with the workgroup that holds it, Athena mints no identifier for one, and two
//! workgroups may each hold a statement under the same name — so the published handle is
//! `<StatementName>|<WorkGroup>`, joined with the separator CloudFormation composes such an
//! identifier with. Two crates have to agree for that to hold (CloudFormation makes the calls,
//! Athena serves them), so the suite lives here: a crate-local test can only ever see one side of
//! it.
//!
//! The rows differ along what the rule generalises over: whether the template declares the
//! workgroup the statement belongs to or names the account's default one, whether it is written in
//! JSON or YAML, whether it states a description, where the statement's name comes from (written
//! in the template, or a parameter it reads), how many statements one stack prepares — including
//! two that share a NAME in two workgroups, which only the pair tells apart — and the Region the
//! stack is deployed in.
//!
//! The update half, the replacement half, the deletion half and the refusal half are rows of the
//! same rule: a changed query statement is applied in place under the same handle, a changed
//! statement NAME replaces the resource under a new pair and leaves nothing behind under the old
//! one, deleting the stack removes the statement Athena holds, and a declaration Athena REFUSES
//! leaves the stack in its rollback status with nothing prepared behind it.
//!
//! No expected value is read out of the answer being checked: each is either what the row's own
//! template declares, or what the OWNING service reports for the resource; the one failure
//! sentence asserted on is this type's provider's own report of a call it could not make, which
//! that provider words the same way whatever Athena answered.
//!
//! The awsQuery form encoder and the XML element readers are this test crate's own
//! ([`crate::query_wire`]), not another copy.

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{
    elements, form_encode, members_of, opt_element, outputs_of, physical_ids_of,
};

/// How long one poll waits before the next, and how many are made.
///
/// A stack's own status transitions and the cleanup a replacement owes are due on their clocks,
/// so the suite waits for the CONDITION rather than for a span, with a deadline generous enough
/// for a loaded host. Nothing here is asserted about elapsed time.
const POLL_INTERVAL: Duration = Duration::from_millis(50);
/// See [`POLL_INTERVAL`].
const POLLS: usize = 600;

/// The `x-amz-target` prefix of Amazon Athena: the local name of its Smithy service shape
/// (`com.amazonaws.athena#AmazonAthena`), which is how the awsJson protocols build that header.
const ATHENA_TARGET_PREFIX: &str = "AmazonAthena";

/// The workgroup a declaration naming the account's own default one states: "the primary
/// workgroup" every account holds, which `CreatePreparedStatement` requires to be named because
/// that call declares `WorkGroup` required.
const PRIMARY_WORK_GROUP: &str = "primary";

/// The separator CloudFormation joins the parts of a COMPOSITE physical resource id with, read
/// off the service that joins them rather than written again here.
const COMPOSITE_SEPARATOR: &str =
    service_com_amazonaws_cloudformation_cloudformation::state::template::COMPOSITE_IDENTITY_SEPARATOR;

/// What this type's provider reports for a call Amazon Athena refused: it maps none of that
/// service's own exceptions, so the plugin it is written against re-raises the refusal as its
/// general-service exception, naming the operation the provider was performing — the type it
/// manages — and no part of the service's own sentence.
const PROVIDER_FAILURE: &str = "Error occurred during operation 'AWS::Athena::PreparedStatement'.";

/// The `HandlerErrorCode` class such a refusal is filed under, which is what a client reads to
/// see what kind of failure it was.
const SERVICE_FAILED_CLASS: &str = "GeneralServiceException";

/// What the same provider reports for a declaration it refused ITSELF, before it called Athena at
/// all: its model validation's own sentence, naming the location in the validated document and
/// the member the type's schema marks required that the declaration does not carry.
const MODEL_VALIDATION_FAILURE: &str =
    "Model validation failed (#: required key [QueryStatement] not found)";

/// The class such a refusal is filed under: the request, rather than the service, was wrong.
const INVALID_REQUEST_CLASS: &str = "InvalidRequest";

/// The emulator with the two services this suite exercises, mounted on ONE engine exactly as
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
    router.register_service(service_com_amazonaws_athena_amazonathena::EmulatedService::new(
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

/// Call one Amazon Athena operation over the awsJson1_1 wire its model declares, signed for
/// `region`.
async fn athena(
    router: &MultiServiceRouter,
    region: &str,
    operation: &str,
    body: &Value,
) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("athena.{region}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("{ATHENA_TARGET_PREFIX}.{operation}"))
        .header("authorization", authorization("athena", region))
        .body(Bytes::from(
            serde_json::to_vec(body).expect("the request body serializes"),
        ))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload: Value = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, payload)
}

/// Wait for `stack` to report `wanted`, looking again until it does or the deadline passes. A
/// stack that reaches another TERMINAL status fails the suite at once, quoting the answer: the
/// reason a resource failed is in it.
async fn wait_for_stack_status(
    router: &MultiServiceRouter,
    region: &str,
    stack: &str,
    wanted: &str,
) -> String {
    let mut body = String::new();
    for _ in 0..POLLS {
        let (status, reported) =
            cloudformation(router, region, "DescribeStacks", &[("StackName", stack)]).await;
        assert_eq!(
            status, 200,
            "DescribeStacks {stack:?}: expected HTTP 200, got {status} with body {reported}"
        );
        body = reported;
        let reported_status = opt_element(&body, "StackStatus").unwrap_or_default();
        if reported_status == wanted {
            return body;
        }
        assert!(
            !reported_status.ends_with("_FAILED") && !reported_status.starts_with("ROLLBACK"),
            "stack {stack:?}: expected {wanted:?}, got {reported_status:?} with answer {body}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
    panic!("stack {stack:?} never reached {wanted:?}; last answer was {body}");
}

/// Wait for `stack` to reach any TERMINAL status, which is what a deployment that fails ends in.
async fn wait_for_terminal_status(
    router: &MultiServiceRouter,
    region: &str,
    stack: &str,
) -> (String, String) {
    let mut body = String::new();
    for _ in 0..POLLS {
        let (status, reported) =
            cloudformation(router, region, "DescribeStacks", &[("StackName", stack)]).await;
        assert_eq!(
            status, 200,
            "DescribeStacks {stack:?}: expected HTTP 200, got {status} with body {reported}"
        );
        body = reported;
        let reported_status = opt_element(&body, "StackStatus").unwrap_or_default();
        if !reported_status.ends_with("_IN_PROGRESS") {
            return (reported_status, body);
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
    panic!("stack {stack:?} never reached a terminal status; last answer was {body}");
}

/// Every `ResourceStatusReason` the stack's event stream carries, which is where the refusal the
/// owning service answered a failed resource with is recorded.
async fn failure_reasons(router: &MultiServiceRouter, region: &str, stack: &str) -> Vec<String> {
    let (status, events) =
        cloudformation(router, region, "DescribeStackEvents", &[("StackName", stack)]).await;
    assert_eq!(
        status, 200,
        "DescribeStackEvents {stack:?}: expected HTTP 200, got {status} with body {events}"
    );
    members_of(&events)
        .into_iter()
        .filter(|event| {
            elements(event, "ResourceStatus")
                .first()
                .is_some_and(|reported| reported.ends_with("_FAILED"))
        })
        .filter_map(|event| elements(event, "ResourceStatusReason").into_iter().next())
        .collect()
}

/// One output of a `DescribeStacks` answer, or a panic naming the case and what was there.
fn output(described: &str, key: &str, case: &str) -> String {
    let outputs = outputs_of(described);
    outputs
        .get(key)
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: expected an output {key:?}, got {outputs:?}"))
}

/// The physical resource id the stack reports for `logical_id`, through `DescribeStackResources`.
async fn physical_id(
    router: &MultiServiceRouter,
    region: &str,
    stack: &str,
    logical_id: &str,
    case: &str,
) -> String {
    let (status, reported) = cloudformation(
        router,
        region,
        "DescribeStackResources",
        &[("StackName", stack)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from DescribeStackResources, got {status} with body \
         {reported}"
    );
    let ids = physical_ids_of(&reported);
    ids.get(logical_id).cloned().unwrap_or_else(|| {
        panic!("case {case:?}: expected a physical id for {logical_id:?}, got {ids:?}")
    })
}

/// The statement Athena holds under the pair `(name, work_group)`, as its own
/// `GetPreparedStatement` reports it.
async fn prepared_statement(
    router: &MultiServiceRouter,
    region: &str,
    name: &str,
    work_group: &str,
    case: &str,
) -> Value {
    let (status, answered) = athena(
        router,
        region,
        "GetPreparedStatement",
        &json!({ "StatementName": name, "WorkGroup": work_group }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from GetPreparedStatement on the pair the stack \
         published, got {status} with body {answered}"
    );
    answered
        .get("PreparedStatement")
        .cloned()
        .unwrap_or(Value::Null)
}

/// Wait until Athena no longer holds a statement under the pair `(name, work_group)`, which is
/// what a delete of the stack that prepared it owes. The condition is polled rather than timed,
/// with a deadline generous enough for a loaded host.
async fn wait_until_statement_is_gone(
    router: &MultiServiceRouter,
    region: &str,
    name: &str,
    work_group: &str,
    case: &str,
) {
    let mut last = Value::Null;
    for _ in 0..POLLS {
        let (status, answered) = athena(
            router,
            region,
            "GetPreparedStatement",
            &json!({ "StatementName": name, "WorkGroup": work_group }),
        )
        .await;
        if status != 200 {
            assert_eq!(
                status, 400,
                "case {case:?}: expected HTTP 400 from GetPreparedStatement for a statement \
                 Athena no longer holds, got {status} with body {answered}"
            );
            return;
        }
        last = answered;
        tokio::time::sleep(POLL_INTERVAL).await;
    }
    panic!("case {case:?}: Athena still holds the statement; last answer was {last}");
}

/// The statement names Athena reports for `work_group`, through its own `ListPreparedStatements`.
async fn listed_names(
    router: &MultiServiceRouter,
    region: &str,
    work_group: &str,
    case: &str,
) -> Vec<String> {
    let (status, listed) = athena(
        router,
        region,
        "ListPreparedStatements",
        &json!({ "WorkGroup": work_group }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from ListPreparedStatements on {work_group:?}, got \
         {status} with body {listed}"
    );
    listed
        .get("PreparedStatements")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|summary| {
            summary
                .get("StatementName")
                .and_then(Value::as_str)
                .map(ToString::to_string)
        })
        .collect()
}

/// One prepared statement a row's template declares, and what the rule says Athena must then
/// hold for it.
struct Statement {
    /// The logical id the template declares it under, which is also the output key the row reads
    /// its `Ref` from (`<logical>Ref`).
    logical_id: &'static str,
    /// The `StatementName` the declaration states, which is the first half of its identity.
    expected_name: &'static str,
    /// The `WorkGroup` it belongs to, which is the second half.
    expected_work_group: &'static str,
    /// The `QueryStatement` it states.
    expected_query_statement: &'static str,
    /// The `Description` it states, if any.
    expected_description: Option<&'static str>,
    /// Whether that workgroup OUTLIVES the stack: the account's default workgroup does, and one
    /// the same template declares is released with the stack — which is what decides whether the
    /// workgroup's own listing can still be read once the stack is deleted.
    work_group_outlives_the_stack: bool,
}

/// One row of the table: a template, and the statements it prepares.
struct Row {
    case: &'static str,
    /// The Region the row deploys in, which is the Region the statements are prepared in.
    region: &'static str,
    /// The stack name the row deploys under.
    stack: &'static str,
    /// The template body, in the language the row writes it in.
    template: &'static str,
    /// The parameters the row deploys the template with, as `(the name, the value)`.
    parameters: &'static [(&'static str, &'static str)],
    /// The statements it declares.
    statements: &'static [Statement],
}

const ROWS: &[Row] = &[
    Row {
        case: "one statement with a description, in a workgroup the same stack declares, in JSON",
        region: "us-east-1",
        stack: "athena-prepared-statement-json-stack",
        template: r#"{
          "AWSTemplateFormatVersion": "2010-09-09",
          "Resources": {
            "Analytics": {
              "Type": "AWS::Athena::WorkGroup",
              "Properties": {
                "Name": "orders-statements",
                "RecursiveDeleteOption": true
              }
            },
            "DailyRollup": {
              "Type": "AWS::Athena::PreparedStatement",
              "Properties": {
                "StatementName": "daily_rollup",
                "Description": "the orders of one day",
                "QueryStatement": "SELECT id FROM orders WHERE day = ?",
                "WorkGroup": {"Ref": "Analytics"}
              }
            }
          },
          "Outputs": {
            "DailyRollupRef": {"Value": {"Ref": "DailyRollup"}}
          }
        }"#,
        parameters: &[],
        statements: &[Statement {
            logical_id: "DailyRollup",
            expected_name: "daily_rollup",
            expected_work_group: "orders-statements",
            expected_query_statement: "SELECT id FROM orders WHERE day = ?",
            expected_description: Some("the orders of one day"),
            work_group_outlives_the_stack: false,
        }],
    },
    Row {
        case: "one statement whose name a parameter supplies, no description, the account's \
               default workgroup, in YAML",
        region: "eu-west-1",
        stack: "athena-prepared-statement-yaml-stack",
        template: concat!(
            "Parameters:\n",
            "  StatementName:\n",
            "    Type: String\n",
            "Resources:\n",
            "  Answer:\n",
            "    Type: AWS::Athena::PreparedStatement\n",
            "    Properties:\n",
            "      StatementName: !Ref StatementName\n",
            "      QueryStatement: SELECT ? AS answer\n",
            "      WorkGroup: primary\n",
            "Outputs:\n",
            "  AnswerRef:\n",
            "    Value: !Ref Answer\n",
        ),
        parameters: &[("StatementName", "parameterised_answer")],
        statements: &[Statement {
            logical_id: "Answer",
            expected_name: "parameterised_answer",
            expected_work_group: PRIMARY_WORK_GROUP,
            expected_query_statement: "SELECT ? AS answer",
            expected_description: None,
            work_group_outlives_the_stack: true,
        }],
    },
    Row {
        case: "two statements of one stack sharing a name in two workgroups, which only the pair \
               tells apart",
        region: "ap-southeast-1",
        stack: "athena-prepared-statement-pair-stack",
        template: r#"{
          "Resources": {
            "Sales": {
              "Type": "AWS::Athena::WorkGroup",
              "Properties": {"Name": "sales-reports", "RecursiveDeleteOption": true}
            },
            "SalesRollup": {
              "Type": "AWS::Athena::PreparedStatement",
              "Properties": {
                "StatementName": "shared_name",
                "QueryStatement": "SELECT sum(total) FROM sales WHERE region = ?",
                "WorkGroup": {"Ref": "Sales"}
              }
            },
            "PrimaryRollup": {
              "Type": "AWS::Athena::PreparedStatement",
              "Properties": {
                "StatementName": "shared_name",
                "Description": "the one in the default workgroup",
                "QueryStatement": "SELECT 1 WHERE ? IS NOT NULL",
                "WorkGroup": "primary"
              }
            }
          },
          "Outputs": {
            "SalesRollupRef": {"Value": {"Ref": "SalesRollup"}},
            "PrimaryRollupRef": {"Value": {"Ref": "PrimaryRollup"}}
          }
        }"#,
        parameters: &[],
        statements: &[
            Statement {
                logical_id: "SalesRollup",
                expected_name: "shared_name",
                expected_work_group: "sales-reports",
                expected_query_statement: "SELECT sum(total) FROM sales WHERE region = ?",
                expected_description: None,
                work_group_outlives_the_stack: false,
            },
            Statement {
                logical_id: "PrimaryRollup",
                expected_name: "shared_name",
                expected_work_group: PRIMARY_WORK_GROUP,
                expected_query_statement: "SELECT 1 WHERE ? IS NOT NULL",
                expected_description: Some("the one in the default workgroup"),
                work_group_outlives_the_stack: true,
            },
        ],
    },
];

/// Every row: the handle the stack publishes for each statement it declares is the pair that
/// identifies it, Athena resolves that pair to the statement the template declared, the
/// workgroup's own listing reports it, and deleting the stack takes it away there.
#[tokio::test]
async fn a_stack_prepares_the_statements_its_template_declares() {
    let router = build_router();

    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let region = row.region;
        let stack = format!("{}-{index}", row.stack);

        let mut members: Vec<(&str, &str)> =
            vec![("StackName", &stack), ("TemplateBody", row.template)];
        let parameter_keys: Vec<(String, String)> = row
            .parameters
            .iter()
            .enumerate()
            .flat_map(|(position, (name, value))| {
                let slot = position + 1;
                [
                    (
                        format!("Parameters.member.{slot}.ParameterKey"),
                        (*name).to_string(),
                    ),
                    (
                        format!("Parameters.member.{slot}.ParameterValue"),
                        (*value).to_string(),
                    ),
                ]
            })
            .collect();
        for (key, value) in &parameter_keys {
            members.push((key.as_str(), value.as_str()));
        }
        let (status, body) = cloudformation(&router, region, "CreateStack", &members).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from CreateStack, got {status} with body {body}"
        );

        let described = wait_for_stack_status(&router, region, &stack, "CREATE_COMPLETE").await;

        for statement in row.statements {
            let case = &format!("{case} / {}", statement.logical_id);
            let referenced = output(&described, &format!("{}Ref", statement.logical_id), case);
            let expected_handle = format!(
                "{}{COMPOSITE_SEPARATOR}{}",
                statement.expected_name, statement.expected_work_group
            );
            // The published handle is the type's own primary identifier: the pair, in the order
            // that type's schema states it, and not either half on its own.
            assert_eq!(
                referenced, expected_handle,
                "case {case:?}: expected Ref to resolve to {expected_handle:?}, got {referenced:?}"
            );
            // And the resource the stack reports carries that same handle: one resource has one
            // physical id, so the two cannot disagree.
            let reported =
                physical_id(&router, region, &stack, statement.logical_id, case).await;
            assert_eq!(
                reported, expected_handle,
                "case {case:?}: expected the reported physical id to be {expected_handle:?}, got \
                 {reported:?}"
            );

            // Athena itself resolves the pair to the statement the template declared.
            let held = prepared_statement(
                &router,
                region,
                statement.expected_name,
                statement.expected_work_group,
                case,
            )
            .await;
            let expected: &[(&str, &str, Option<&str>)] = &[
                (
                    "the declared name",
                    "StatementName",
                    Some(statement.expected_name),
                ),
                (
                    "the declared query statement",
                    "QueryStatement",
                    Some(statement.expected_query_statement),
                ),
                (
                    "the workgroup it belongs to",
                    "WorkGroupName",
                    Some(statement.expected_work_group),
                ),
                (
                    "the declared description",
                    "Description",
                    statement.expected_description,
                ),
            ];
            for (member_case, member, wanted) in expected {
                let actual = held.get(*member).and_then(Value::as_str);
                assert_eq!(
                    actual, *wanted,
                    "case {case:?}: expected {member_case} as {member} to be {wanted:?}, got \
                     {actual:?} in {held}"
                );
            }

            // And the workgroup's own listing reports it.
            let listed =
                listed_names(&router, region, statement.expected_work_group, case).await;
            assert!(
                listed.contains(&statement.expected_name.to_string()),
                "case {case:?}: expected the declared name in the listing of {:?}, got {listed:?}",
                statement.expected_work_group
            );
        }

        // Deleting the stack releases what Athena holds for it.
        let (status, body) =
            cloudformation(&router, region, "DeleteStack", &[("StackName", &stack)]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from DeleteStack, got {status} with body {body}"
        );
        for statement in row.statements {
            let case = &format!("{case} / {}", statement.logical_id);
            wait_until_statement_is_gone(
                &router,
                region,
                statement.expected_name,
                statement.expected_work_group,
                case,
            )
            .await;
            if statement.work_group_outlives_the_stack {
                // The workgroup is still this account's, and its listing no longer carries the
                // statement the stack prepared in it.
                let listed =
                    listed_names(&router, region, statement.expected_work_group, case).await;
                assert!(
                    !listed.contains(&statement.expected_name.to_string()),
                    "case {case:?}: expected the deleted statement to be out of the listing of \
                     {:?}, got {listed:?}",
                    statement.expected_work_group
                );
            }
        }
    }
}

/// A declaration this emulator cannot carry out does not report a statement nothing prepared:
/// the stack rolls back with the refusal recorded on the failed resource, and the account holds
/// nothing extra behind it.
///
/// The rows differ along WHAT is refused and WHO refuses it: a workgroup this account does not
/// hold and a name the addressed workgroup already holds a statement under are AMAZON ATHENA's
/// refusals, reported in the provider's own general-service words; a declaration stating none of
/// the query statement the type requires is refused by the PROVIDER's own model validation
/// before any call is made, and keeps the validator's sentence naming the missing member. The
/// second row also checks the statement the account already held is left exactly as it was.
#[tokio::test]
async fn a_prepared_statement_declaration_athena_refuses_fails_the_stack() {
    let router = build_router();
    let region = "us-east-2";

    // The statement the second row collides with is prepared through Athena's own API, so the
    // name is one the workgroup really holds rather than one this suite asserts about twice.
    let (status, answered) = athena(
        &router,
        region,
        "CreatePreparedStatement",
        &json!({
            "StatementName": "already_there",
            "WorkGroup": PRIMARY_WORK_GROUP,
            "QueryStatement": "SELECT ?",
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "expected HTTP 200 from CreatePreparedStatement, got {status} with body {answered}"
    );

    let rows: &[(&str, &str, &str, &str)] = &[
        (
            "a workgroup this account does not hold",
            r#"{"Resources": {"Orphan": {"Type": "AWS::Athena::PreparedStatement",
               "Properties": {"StatementName": "orphan", "QueryStatement": "SELECT ?",
               "WorkGroup": "no-such-workgroup"}}}}"#,
            PROVIDER_FAILURE,
            SERVICE_FAILED_CLASS,
        ),
        (
            "a name the addressed workgroup already holds a statement under",
            r#"{"Resources": {"Collision": {"Type": "AWS::Athena::PreparedStatement",
               "Properties": {"StatementName": "already_there", "QueryStatement": "SELECT 2",
               "WorkGroup": "primary"}}}}"#,
            PROVIDER_FAILURE,
            SERVICE_FAILED_CLASS,
        ),
        (
            "a declaration stating none of the query statement the type requires",
            r#"{"Resources": {"Silent": {"Type": "AWS::Athena::PreparedStatement",
               "Properties": {"StatementName": "silent", "WorkGroup": "primary"}}}}"#,
            MODEL_VALIDATION_FAILURE,
            INVALID_REQUEST_CLASS,
        ),
    ];

    let before = listed_names(&router, region, PRIMARY_WORK_GROUP, "before the refusals").await;
    for (index, (case, template, sentence, class)) in rows.iter().enumerate() {
        let stack = format!("athena-prepared-statement-refusal-{index}");
        let (status, body) = cloudformation(
            &router,
            region,
            "CreateStack",
            &[("StackName", &stack), ("TemplateBody", template)],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from CreateStack, got {status} with body {body}"
        );
        let (reported, described) = wait_for_terminal_status(&router, region, &stack).await;
        assert_eq!(
            reported, "ROLLBACK_COMPLETE",
            "case {case:?}: expected the stack to roll back on a declaration it cannot carry out, \
             got {reported:?} with answer {described}"
        );
        // What the failed resource carries is the report of whoever refused the declaration: the
        // provider's own general-service sentence for a call AMAZON ATHENA refused, and the
        // schema validator's own sentence naming the missing member where the provider refused
        // the document before calling anything at all.
        let reasons = failure_reasons(&router, region, &stack).await;
        assert!(
            reasons
                .iter()
                .any(|reason| reason.contains(sentence) && reason.contains(class)),
            "case {case:?}: expected a failure reason quoting {sentence:?} under {class:?}, got \
             {reasons:?}"
        );
        // And the refused declaration prepared nothing: the workgroup holds exactly what it held
        // before, and the statement the second row collided with is untouched.
        let listed = listed_names(&router, region, PRIMARY_WORK_GROUP, case).await;
        assert_eq!(
            listed, before,
            "case {case:?}: expected the refused declaration to prepare nothing, got {listed:?} \
             against {before:?}"
        );
        let held = prepared_statement(&router, region, "already_there", PRIMARY_WORK_GROUP, case)
            .await;
        assert_eq!(
            held.get("QueryStatement").and_then(Value::as_str),
            Some("SELECT ?"),
            "case {case:?}: expected the statement the account already held to be untouched, got \
             {held}"
        );
    }
}

/// A CHANGED declaration is carried out by Athena's own update where the statement keeps its
/// identity, and by a REPLACEMENT where it cannot: the query statement and the description are
/// applied in place under the same handle, while a changed statement NAME publishes a new pair
/// and leaves nothing behind under the old one.
#[tokio::test]
async fn a_changed_prepared_statement_declaration_is_applied_where_athena_takes_it() {
    let router = build_router();
    let region = "us-west-2";
    let stack = "athena-prepared-statement-change-stack";

    let template = |name: &str, query: &str, description: &str| {
        format!(
            r#"{{
              "Resources": {{
                "Rollup": {{
                  "Type": "AWS::Athena::PreparedStatement",
                  "Properties": {{
                    "StatementName": "{name}",
                    "Description": "{description}",
                    "QueryStatement": "{query}",
                    "WorkGroup": "primary"
                  }}
                }}
              }},
              "Outputs": {{
                "RollupRef": {{"Value": {{"Ref": "Rollup"}}}}
              }}
            }}"#
        )
    };

    let (status, body) = cloudformation(
        &router,
        region,
        "CreateStack",
        &[
            ("StackName", stack),
            (
                "TemplateBody",
                &template("rollup", "SELECT ? AS one", "the first form"),
            ),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "expected HTTP 200 from CreateStack, got {status} with body {body}"
    );
    let described = wait_for_stack_status(&router, region, stack, "CREATE_COMPLETE").await;
    let created = output(&described, "RollupRef", "the created statement");
    assert_eq!(
        created,
        format!("rollup{COMPOSITE_SEPARATOR}{PRIMARY_WORK_GROUP}"),
        "case \"the created statement\": expected the pair as the published handle, got \
         {created:?}"
    );

    // An IN-PLACE change: the SQL and the description are what `UpdatePreparedStatement` takes,
    // so the statement keeps its identity and Athena reports the declared values.
    let (status, body) = cloudformation(
        &router,
        region,
        "UpdateStack",
        &[
            ("StackName", stack),
            (
                "TemplateBody",
                &template("rollup", "SELECT ? AS two", "the second form"),
            ),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "expected HTTP 200 from UpdateStack, got {status} with body {body}"
    );
    let described = wait_for_stack_status(&router, region, stack, "UPDATE_COMPLETE").await;
    let updated = output(&described, "RollupRef", "the updated statement");
    assert_eq!(
        updated, created,
        "case \"a changed query statement\": expected the handle to be unchanged, got \
         {updated:?} against {created:?}"
    );
    let held = prepared_statement(
        &router,
        region,
        "rollup",
        PRIMARY_WORK_GROUP,
        "the updated statement",
    )
    .await;
    for (member, wanted) in [
        ("QueryStatement", "SELECT ? AS two"),
        ("Description", "the second form"),
    ] {
        let actual = held.get(member).and_then(Value::as_str);
        assert_eq!(
            actual,
            Some(wanted),
            "case \"a changed query statement\": expected {member} to be {wanted:?}, got \
             {actual:?} in {held}"
        );
    }

    // A changed NAME is a value the statement cannot take anew — it is half of the identity — so
    // the deployment REPLACES the resource: a new pair is published and the old statement is gone.
    let (status, body) = cloudformation(
        &router,
        region,
        "UpdateStack",
        &[
            ("StackName", stack),
            (
                "TemplateBody",
                &template("renamed_rollup", "SELECT ? AS two", "the second form"),
            ),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "expected HTTP 200 from UpdateStack, got {status} with body {body}"
    );
    let described = wait_for_stack_status(&router, region, stack, "UPDATE_COMPLETE").await;
    let replaced = output(&described, "RollupRef", "the replacing statement");
    assert_eq!(
        replaced,
        format!("renamed_rollup{COMPOSITE_SEPARATOR}{PRIMARY_WORK_GROUP}"),
        "case \"a changed statement name\": expected the new pair as the published handle, got \
         {replaced:?}"
    );
    let held = prepared_statement(
        &router,
        region,
        "renamed_rollup",
        PRIMARY_WORK_GROUP,
        "the replacing statement",
    )
    .await;
    assert_eq!(
        held.get("QueryStatement").and_then(Value::as_str),
        Some("SELECT ? AS two"),
        "case \"a changed statement name\": expected the replacement to carry the declared SQL, \
         got {held}"
    );
    wait_until_statement_is_gone(
        &router,
        region,
        "rollup",
        PRIMARY_WORK_GROUP,
        "the replaced statement",
    )
    .await;
}
