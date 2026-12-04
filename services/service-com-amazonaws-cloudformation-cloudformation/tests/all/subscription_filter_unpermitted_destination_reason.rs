// SPDX-License-Identifier: CC0-1.0

//! What an `AWS::Logs::SubscriptionFilter` whose LAMBDA destination may not be invoked reports
//! on its `CREATE_FAILED` event, end to end with CloudWatch Logs, AWS Lambda and IAM mounted
//! beside CloudFormation on one engine.
//!
//! RULE under test: **a resource whose owning service refused the provider's call reports that
//! refusal in the resource-handler envelope — the plugin's invalid-request exception naming the
//! TYPE the handler manages, then the owning service's own sentence, then that service's SDK
//! diagnostic of the call (the service as its SDK names it, the HTTP status it answered and the
//! id of the call) — under the `HandlerErrorCode` class the refusal falls in.**
//!
//! Why it matters: a client diagnosing a rolled-back deployment parses the failed resource's
//! `ResourceStatusReason` to attribute the failure to a downstream API call — which resource
//! class failed, which service refused it and with what status. A reason carrying only the bare
//! sentence matches nothing and names neither the resource class nor the service that refused
//! it, so deploy tooling, CI log scrapers and support escalations cannot tell where the failure
//! came from.
//!
//! The rows differ along what the rule generalises over: WHY the destination function admits
//! nothing (no resource-based policy at all, a grant to another service's principal, a grant to
//! this service scoped to another log group) and what the filter itself declares (its name and
//! its pattern) — each of which is a refusal of the same class and must therefore report the
//! same envelope. The recorded instance that led here is the first row; the others are ones it
//! did not cite.
//!
//! The POSITIVE CONTROL deploys the same estate with the grant the wiring needs — unscoped, and
//! scoped to the subscribed group — and reads the filter back through CloudWatch Logs's own
//! wire: the wording above is what a REFUSAL reports, not something every deployment of this
//! type now carries.

use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_cloudformation_cloudformation::state::{resource_status, status};

use crate::harness::{assert_sdk_diagnostic, failed_resource_reason, quoted_and_class};
use crate::logs_group_children_resources::logs;
use crate::stack_declared_function_identity::{inline_source, trust_policy, MANAGED_POLICY_ARN};
use crate::stack_lifecycle::{
    acknowledging_iam, create_stack, output_value, router, settled_stack, xml_text, ACCOUNT_ID,
    REGION,
};

/// The type whose provider raises the exception these rows read, which the plugin's
/// invalid-request wording names.
const FILTER_TYPE: &str = "AWS::Logs::SubscriptionFilter";

/// The name Amazon CloudWatch Logs's SDK states for the service in the diagnostic it appends to
/// the exception it raises for a refused call.
const LOGS_SERVICE: &str = "CloudWatchLogs";

/// The HTTP status that service answers a refused request with, from the `httpError` its model
/// declares for `InvalidParameterException`
/// (`smithy_query(query="operation",operation="PutSubscriptionFilter")`).
const REFUSED_REQUEST_STATUS: u16 = 400;

/// The `HandlerErrorCode` class a refusal of the REQUEST is reported under — a value of the
/// model's own `HandlerErrorCode` enum.
const INVALID_REQUEST: &str = "InvalidRequest";

/// The sentence CloudWatch Logs words for a Lambda destination it was not permitted to invoke.
///
/// Source: that service's refusal of `PutSubscriptionFilter` for such a destination — fixed text
/// for the class, naming neither the function nor the log group.
const NOT_PERMITTED_SENTENCE: &str =
    "Could not execute the lambda function. Make sure you have given CloudWatch Logs permission \
     to execute your function.";

/// The IAM action an invocation performs, which is what a grant for this service has to name
/// ("Actions defined by AWS Lambda", IAM Service Authorization Reference).
const INVOKE_ACTION: &str = "lambda:InvokeFunction";

/// The service principal CloudWatch Logs invokes a subscription destination as.
const LOGS_PRINCIPAL: &str = "logs.amazonaws.com";

/// The runtime and handler every row's destination function is declared with: the delivery is
/// beside the point of every row, so one shape serves them all.
const RUNTIME: &str = "python3.13";
const HANDLER: &str = "index.handler";

/// The logical ids every template below declares its resources under.
const GROUP_LOGICAL_ID: &str = "SrcGroup";
const ROLE_LOGICAL_ID: &str = "ExecutionRole";
const FUNCTION_LOGICAL_ID: &str = "Function";
const PERMISSION_LOGICAL_ID: &str = "InvokePermission";
const FILTER_LOGICAL_ID: &str = "Filter";

/// The output key every template publishes the destination function's ARN under.
const FUNCTION_ARN_OUTPUT: &str = "FunctionArn";

/// What the row's declaration grants on the destination function.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Grant {
    /// No `AWS::Lambda::Permission` at all: the function reports no resource-based policy, so
    /// nothing admits the invocation. This is the recorded instance's shape.
    None,
    /// `lambda:InvokeFunction` to ANOTHER service's principal, unscoped.
    OtherPrincipal(&'static str),
    /// `lambda:InvokeFunction` to this service's principal, scoped by `SourceArn` to the log
    /// group of the name given — which is a group other than the one being subscribed.
    LogsScopedElsewhere(&'static str),
    /// `lambda:InvokeFunction` to this service's principal with no `SourceArn` at all.
    LogsUnscoped,
    /// The same grant scoped by `SourceArn` to the subscribed group's own ARN, as the type
    /// publishes it.
    LogsScopedHere,
}

/// One row: the estate to deploy, and what the filter's create must end in.
struct Row {
    case: &'static str,
    stack: &'static str,
    group: &'static str,
    function: &'static str,
    /// The `FilterName` the declaration states, which is the filter's physical id.
    filter: &'static str,
    /// The `FilterPattern` the declaration states.
    pattern: &'static str,
    grant: Grant,
}

/// The rows whose filter the owning service REFUSES.
const REFUSED: &[Row] = &[
    Row {
        case: "a destination function with no resource-based policy at all",
        stack: "filter-destination-ungranted",
        group: "filter-destination-ungranted-group",
        function: "filter-destination-ungranted-fn",
        filter: "ungranted",
        pattern: "MARKER",
        grant: Grant::None,
    },
    Row {
        case: "a destination function granting the invocation to another service's principal",
        stack: "filter-destination-other-principal",
        group: "filter-destination-other-principal-group",
        function: "filter-destination-other-principal-fn",
        filter: "other-principal",
        pattern: "ERROR",
        grant: Grant::OtherPrincipal("events.amazonaws.com"),
    },
    Row {
        case: "a destination function granting this service the invocation for another log group",
        stack: "filter-destination-other-group",
        group: "filter-destination-other-group-group",
        function: "filter-destination-other-group-fn",
        filter: "other-group",
        pattern: "{ $.level = \"ERROR\" }",
        grant: Grant::LogsScopedElsewhere("filter-destination-elsewhere-group"),
    },
];

/// The rows whose filter the owning service ACCEPTS.
const PERMITTED: &[Row] = &[
    Row {
        case: "a destination function granting this service the invocation unscoped",
        stack: "filter-destination-unscoped",
        group: "filter-destination-unscoped-group",
        function: "filter-destination-unscoped-fn",
        filter: "unscoped",
        pattern: "MARKER",
        grant: Grant::LogsUnscoped,
    },
    Row {
        case: "a destination function granting this service the invocation for this log group",
        stack: "filter-destination-scoped",
        group: "filter-destination-scoped-group",
        function: "filter-destination-scoped-fn",
        filter: "scoped",
        // "" is a pattern — the one that matches every log event — so a declaration may state
        // it, and what the refusal reports cannot depend on it.
        pattern: "",
        grant: Grant::LogsScopedHere,
    },
];

/// The `AWS::Lambda::Permission` properties the row's grant declares, or `None` for a row that
/// declares no permission at all.
fn permission_properties(grant: Grant) -> Option<Value> {
    let (principal, source_arn) = match grant {
        Grant::None => return None,
        Grant::OtherPrincipal(principal) => (principal, None),
        Grant::LogsScopedElsewhere(group) => (
            LOGS_PRINCIPAL,
            Some(json!(format!(
                "arn:aws:logs:{REGION}:{ACCOUNT_ID}:log-group:{group}:*"
            ))),
        ),
        Grant::LogsUnscoped => (LOGS_PRINCIPAL, None),
        Grant::LogsScopedHere => (
            LOGS_PRINCIPAL,
            Some(json!({"Fn::GetAtt": [GROUP_LOGICAL_ID, "Arn"]})),
        ),
    };
    let mut properties = json!({
        "FunctionName": {"Fn::GetAtt": [FUNCTION_LOGICAL_ID, "Arn"]},
        "Action": INVOKE_ACTION,
        "Principal": principal,
    });
    if let Some(source_arn) = source_arn {
        properties["SourceArn"] = source_arn;
    }
    Some(properties)
}

/// The template a row deploys: the log group whose events are forwarded, the execution role and
/// the destination function, the grant the row declares (where it declares one), and the
/// subscription filter that wires the group to the function.
fn template(row: &Row) -> String {
    let mut resources = Map::new();
    resources.insert(
        GROUP_LOGICAL_ID.to_string(),
        json!({
            "Type": "AWS::Logs::LogGroup",
            "Properties": {"LogGroupName": row.group, "RetentionInDays": 1},
        }),
    );
    resources.insert(
        ROLE_LOGICAL_ID.to_string(),
        json!({
            "Type": "AWS::IAM::Role",
            "Properties": {
                "AssumeRolePolicyDocument": trust_policy(),
                "ManagedPolicyArns": [MANAGED_POLICY_ARN],
            },
        }),
    );
    resources.insert(
        FUNCTION_LOGICAL_ID.to_string(),
        json!({
            "Type": "AWS::Lambda::Function",
            "Properties": {
                "FunctionName": row.function,
                "Runtime": RUNTIME,
                "Handler": HANDLER,
                "Role": {"Fn::GetAtt": [ROLE_LOGICAL_ID, "Arn"]},
                "Code": {"ZipFile": inline_source(RUNTIME)},
            },
        }),
    );
    // The filter is put only once the function it names exists — and, where the row declares
    // one, once the grant on it has been added, so the row's refusal is about the grant it
    // declared rather than about the order the resources were created in.
    let mut depends_on = vec![json!(FUNCTION_LOGICAL_ID)];
    if let Some(properties) = permission_properties(row.grant) {
        resources.insert(
            PERMISSION_LOGICAL_ID.to_string(),
            json!({"Type": "AWS::Lambda::Permission", "Properties": properties}),
        );
        depends_on.push(json!(PERMISSION_LOGICAL_ID));
    }
    resources.insert(
        FILTER_LOGICAL_ID.to_string(),
        json!({
            "Type": FILTER_TYPE,
            "DependsOn": depends_on,
            "Properties": {
                "LogGroupName": {"Ref": GROUP_LOGICAL_ID},
                "FilterName": row.filter,
                "FilterPattern": row.pattern,
                "DestinationArn": {"Fn::GetAtt": [FUNCTION_LOGICAL_ID, "Arn"]},
            },
        }),
    );
    json!({
        "Resources": Value::Object(resources),
        "Outputs": {
            FUNCTION_ARN_OUTPUT: {"Value": {"Fn::GetAtt": [FUNCTION_LOGICAL_ID, "Arn"]}},
        },
    })
    .to_string()
}

/// The subscription filters CloudWatch Logs holds on `group`, as `DescribeSubscriptionFilters`
/// reports them — empty where that service holds no such group at all, which is what a
/// rolled-back deployment leaves behind.
async fn filters_on(router: &MultiServiceRouter, group: &str) -> Vec<Value> {
    let (code, document) = logs(
        router,
        "DescribeSubscriptionFilters",
        &json!({"logGroupName": group}),
    )
    .await;
    if code != 200 {
        return Vec::new();
    }
    document
        .get("subscriptionFilters")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// Deploy one row's estate and answer the settled stack's `DescribeStacks` body.
async fn deployed(router: &MultiServiceRouter, row: &Row) -> String {
    let (code, created) =
        create_stack(router, row.stack, &template(row), &acknowledging_iam(&[])).await;
    assert_eq!(
        code, 200,
        "case {:?}: CreateStack must answer 200, got {code}: {created}",
        row.case
    );
    settled_stack(router, row.case, row.stack).await
}

#[tokio::test]
async fn a_filter_whose_lambda_destination_admits_nothing_reports_the_handler_exception() {
    for row in REFUSED {
        let case = row.case;
        let router = router();
        let body = deployed(&router, row).await;
        assert_eq!(
            xml_text(&body, "StackStatus").as_deref(),
            Some(status::ROLLBACK_COMPLETE),
            "case {case:?}: expected the refused create to be rolled back, got {body}"
        );

        let reason = failed_resource_reason(
            case,
            &router,
            REGION,
            row.stack,
            FILTER_LOGICAL_ID,
            resource_status::CREATE_FAILED,
        )
        .await;
        let (quoted, class) = quoted_and_class(case, &reason);
        assert_eq!(
            class, INVALID_REQUEST,
            "case {case:?}: expected the {INVALID_REQUEST} class, got {class:?} in {reason:?}"
        );
        let opener = format!("Invalid request provided: {FILTER_TYPE}. ");
        let exception = quoted.strip_prefix(&opener).unwrap_or_else(|| {
            panic!("case {case:?}: expected the message to open with {opener:?}, got {quoted:?}")
        });
        assert!(
            exception.starts_with(NOT_PERMITTED_SENTENCE),
            "case {case:?}: expected the owning service's own sentence \
             {NOT_PERMITTED_SENTENCE:?}, got {exception:?}"
        );
        assert_sdk_diagnostic(case, exception, LOGS_SERVICE, REFUSED_REQUEST_STATUS);

        // Nothing was stored for the filter the reason reports as not created: the refusal is
        // backed by the owning service holding no such filter.
        let held = filters_on(&router, row.group).await;
        assert!(
            held.is_empty(),
            "case {case:?}: expected no subscription filter on {:?} after the rollback, got \
             {held:?}",
            row.group
        );
    }
}

/// The control: the same estate with a grant that admits the invocation reaches the owning
/// service and completes, with the filter really put on the group.
#[tokio::test]
async fn a_filter_whose_lambda_destination_admits_the_invocation_is_really_put() {
    for row in PERMITTED {
        let case = row.case;
        let router = router();
        let body = deployed(&router, row).await;
        assert_eq!(
            xml_text(&body, "StackStatus").as_deref(),
            Some(status::CREATE_COMPLETE),
            "case {case:?}: expected the permitted declaration to complete, got {body}"
        );
        let function_arn = output_value(&body, FUNCTION_ARN_OUTPUT).unwrap_or_else(|| {
            panic!("case {case:?}: the stack must publish the function's ARN, got {body}")
        });

        let held = filters_on(&router, row.group).await;
        let reported: Vec<(&str, &str, &str)> = held
            .iter()
            .map(|filter| {
                (
                    filter.get("filterName").and_then(Value::as_str).unwrap_or_default(),
                    filter.get("filterPattern").and_then(Value::as_str).unwrap_or_default(),
                    filter
                        .get("destinationArn")
                        .and_then(Value::as_str)
                        .unwrap_or_default(),
                )
            })
            .collect();
        assert_eq!(
            reported,
            vec![(row.filter, row.pattern, function_arn.as_str())],
            "case {case:?}: expected the declared filter on {:?} with the declared pattern and \
             the published destination, got {held:?}",
            row.group
        );
    }
}
