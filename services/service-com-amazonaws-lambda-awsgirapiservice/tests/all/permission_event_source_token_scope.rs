// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for WHICH of a grant's narrowing members `AddPermission` admits TOGETHER.
//!
//! RULE: `AddPermission`'s `EventSourceToken` is "For Alexa Smart Home functions, a token that
//! the invoker must supply" — the invocation is admitted on what the CALLER presents — while
//! `SourceArn` is "the ARN of the Amazon Web Services resource that invokes the function" and
//! `SourceAccount` "the ID of the Amazon Web Services account that owns the resource" — the
//! invocation is admitted on where it COMES FROM
//! (`smithy_query(query="operation", operation="AddPermission")`). The two narrow the same
//! thing in incompatible ways, so a request stating a token beside either of them describes no
//! grant at all and is refused with the modelled `InvalidParameterValueException` (HTTP 400,
//! `$.Type` `User`) before anything is stored: the statement is never appended, so the policy
//! the refused call would have created is not there for `GetPolicy` to report, and a policy
//! that does exist carries exactly the statements the ACCEPTED calls added.
//!
//! The rows differ along what the rule generalises over: WHICH of the two source members is
//! stated beside the token, both at once, each of the three members on its own and none at
//! all, the FORM of the principal the grant is made to (an Alexa service principal, another
//! service's, an account id, every principal), and the action granted. Every row drives real
//! HTTP requests through the router and reads the policy back through `GetPolicy`, so a
//! statement that was refused but nevertheless stored — and one that was accepted but never
//! stored — fails here.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_lambda_awsgirapiservice::state::{
    EVENT_SOURCE_TOKEN_WITH_SOURCE_MESSAGE, NO_RESOURCE_POLICY_MESSAGE,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::event_source_mappings::{call, create_function, refusal_message, router_on, Answer};

/// The modelled error a request whose narrowings cannot hold together is refused with.
const INVALID_PARAMETER: &str = "InvalidParameterValueException";

/// The modelled error a read of a policy nothing holds is refused with.
const NOT_FOUND: &str = "ResourceNotFoundException";

/// The class AWS marks a refusal of the caller's own request with, in the `Type` member of the
/// error body.
const USER_FAULT: &str = "User";

/// A token the invoker must supply, in the shape an Alexa skill id takes — inside the member's
/// own bounds (`EventSourceToken`, `@length(0, 256)`, `@pattern("^[a-zA-Z0-9._\\-]+$")`).
const TOKEN: &str = "amzn1.ask.skill.00000000-1111-2222-3333-444444444444";

/// The resource a grant may be narrowed to, and the account that owns it: inside `SourceArn`'s
/// and `SourceOwner`'s own bounds.
const SOURCE_ARN: &str = "arn:aws:s3:::order-uploads";
/// See [`SOURCE_ARN`].
const SOURCE_ACCOUNT: &str = "444455556666";

/// Lambda alone: the rule is about what the control plane refuses, so nothing the values name
/// has to exist.
fn emulator() -> MultiServiceRouter {
    router_on(&Arc::new(engine::InMemoryEngine::new()))
}

/// Where the policy of the function `function` is bound.
fn policy_uri(function: &str) -> String {
    format!("/2015-03-31/functions/{function}/policy")
}

/// `AddPermission` on `function`.
async fn add_permission(router: &MultiServiceRouter, function: &str, body: &Value) -> Answer {
    call(router, "POST", &policy_uri(function), body).await
}

/// `GetPolicy` on `function`.
async fn get_policy(router: &MultiServiceRouter, function: &str) -> Answer {
    call(router, "GET", &policy_uri(function), &Value::Null).await
}

/// One row: the grant a request states, and whether the pair of narrowings in it holds
/// together.
struct Row {
    case: &'static str,
    principal: &'static str,
    action: &'static str,
    /// Whether the request states the event source token.
    token: bool,
    /// Whether it states the source ARN.
    source_arn: bool,
    /// Whether it states the source account.
    source_account: bool,
    refused: bool,
}

impl Row {
    /// The `AddPermission` body this row states, under the statement id `statement_id`.
    fn body(&self, statement_id: &str) -> Value {
        let mut body = json!({
            "StatementId": statement_id,
            "Action": self.action,
            "Principal": self.principal,
        });
        if self.token {
            body["EventSourceToken"] = json!(TOKEN);
        }
        if self.source_arn {
            body["SourceArn"] = json!(SOURCE_ARN);
        }
        if self.source_account {
            body["SourceAccount"] = json!(SOURCE_ACCOUNT);
        }
        body
    }
}

/// The rows: see the module docs.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a token beside a source account, on an Alexa service principal",
            principal: "alexa-connectedhome.amazonaws.com",
            action: "lambda:InvokeFunction",
            token: true,
            source_arn: false,
            source_account: true,
            refused: true,
        },
        Row {
            case: "a token beside a source ARN, on another service's principal",
            principal: "s3.amazonaws.com",
            action: "lambda:InvokeFunction",
            token: true,
            source_arn: true,
            source_account: false,
            refused: true,
        },
        Row {
            case: "a token beside both source members, on an account",
            principal: "444455556666",
            action: "lambda:GetFunction",
            token: true,
            source_arn: true,
            source_account: true,
            refused: true,
        },
        Row {
            case: "a token beside a source ARN, on every principal",
            principal: "*",
            action: "*",
            token: true,
            source_arn: true,
            source_account: false,
            refused: true,
        },
        Row {
            case: "a token alone, which narrows on what the caller presents",
            principal: "alexa-appkit.amazon.com",
            action: "lambda:InvokeFunction",
            token: true,
            source_arn: false,
            source_account: false,
            refused: false,
        },
        Row {
            case: "a source ARN alone, which narrows on where the call comes from",
            principal: "s3.amazonaws.com",
            action: "lambda:InvokeFunction",
            token: false,
            source_arn: true,
            source_account: false,
            refused: false,
        },
        Row {
            case: "a source account alone",
            principal: "sns.amazonaws.com",
            action: "lambda:InvokeFunction",
            token: false,
            source_arn: false,
            source_account: true,
            refused: false,
        },
        Row {
            case: "a source ARN beside a source account, which narrow the same way",
            principal: "s3.amazonaws.com",
            action: "lambda:InvokeFunction",
            token: false,
            source_arn: true,
            source_account: true,
            refused: false,
        },
        Row {
            case: "neither narrowing at all",
            principal: "apigateway.amazonaws.com",
            action: "lambda:InvokeFunction",
            token: false,
            source_arn: false,
            source_account: false,
            refused: false,
        },
    ]
}

/// RULE: an `AddPermission` stating an event source token beside a source ARN or a source
/// account answers the modelled 400 with the one sentence this pair is refused with and
/// appends no statement — so the function is left with NO policy at all, which `GetPolicy`
/// reports as the resource that does not exist; every other combination is accepted and
/// readable back.
#[tokio::test]
async fn a_token_and_a_source_may_not_narrow_one_grant() {
    let router = emulator();
    for (index, row) in rows().iter().enumerate() {
        let case = row.case;
        // One function per row, so what each row's `GetPolicy` reports is that row's own
        // outcome and nothing another row left behind.
        let function = format!("token-scope-{index}");
        create_function(&router, &function).await;

        let statement_id = format!("grant-{index}");
        let answer = add_permission(&router, &function, &row.body(&statement_id)).await;
        let read = get_policy(&router, &function).await;

        if !row.refused {
            assert_eq!(
                answer.status,
                201,
                "case {case:?}: the narrowings hold together, so the grant must be written, got \
                 {} {}",
                answer.status,
                answer.text()
            );
            assert_eq!(
                read.status,
                200,
                "case {case:?}: the written grant must be readable back, got {} {}",
                read.status,
                read.text()
            );
            let sids = statement_ids(case, &read);
            assert_eq!(
                sids,
                vec![statement_id.clone()],
                "case {case:?}: the policy must hold exactly the statement the accepted call \
                 added, got {} in {}",
                sids.len(),
                read.text()
            );
            continue;
        }

        assert_eq!(
            answer.status,
            400,
            "case {case:?}: a token beside a source narrows nothing coherently, so the grant \
             must be refused, got {} {}",
            answer.status,
            answer.text()
        );
        let code = answer.error_code();
        assert!(
            code.contains(INVALID_PARAMETER),
            "case {case:?}: the refusal must be {INVALID_PARAMETER}, got {code:?}"
        );
        let message = refusal_message(&answer).unwrap_or_default();
        assert_eq!(
            message, EVENT_SOURCE_TOKEN_WITH_SOURCE_MESSAGE,
            "case {case:?}: expected the refusal {EVENT_SOURCE_TOKEN_WITH_SOURCE_MESSAGE:?}, \
             got {message:?}"
        );
        assert_eq!(
            answer.string("Type").as_deref(),
            Some(USER_FAULT),
            "case {case:?}: the refusal must be marked as the caller's own fault, got {}",
            answer.text()
        );

        // The cascade: the refused call stored nothing, so the function holds no policy and
        // the read is the modelled not-found rather than a document the refusal created.
        assert_eq!(
            read.status,
            404,
            "case {case:?}: a refused grant must leave the function with no policy, got {} {}",
            read.status,
            read.text()
        );
        let read_code = read.error_code();
        assert!(
            read_code.contains(NOT_FOUND),
            "case {case:?}: the read must be refused {NOT_FOUND}, got {read_code:?}"
        );
        let read_message = refusal_message(&read).unwrap_or_default();
        assert_eq!(
            read_message, NO_RESOURCE_POLICY_MESSAGE,
            "case {case:?}: expected the read to be refused {NO_RESOURCE_POLICY_MESSAGE:?}, got \
             {read_message:?}"
        );
    }
}

/// RULE, where the accumulation shows: a policy holds exactly the statements the ACCEPTED
/// calls added, in the order they were added, so a refused call before, between or after them
/// leaves no trace in the document a client reads back and evaluates.
#[tokio::test]
async fn a_refused_grant_leaves_no_statement_in_the_document() {
    let router = emulator();
    let function = "token-scope-document";
    create_function(&router, function).await;

    // (case, the grant, whether it is written)
    let sequence: &[(&str, Value, bool)] = &[
        (
            "a refused grant before any policy exists",
            json!({
                "StatementId": "token-scoped",
                "Action": "lambda:InvokeFunction",
                "Principal": "alexa-connectedhome.amazonaws.com",
                "EventSourceToken": TOKEN,
                "SourceAccount": SOURCE_ACCOUNT,
            }),
            false,
        ),
        (
            "an accepted grant narrowed by the token alone",
            json!({
                "StatementId": "token-max",
                "Action": "lambda:InvokeFunction",
                "Principal": "000000000000",
                "EventSourceToken": TOKEN,
            }),
            true,
        ),
        (
            "a refused grant on a policy that already holds one statement",
            json!({
                "StatementId": "token-and-source",
                "Action": "lambda:InvokeFunction",
                "Principal": "s3.amazonaws.com",
                "EventSourceToken": TOKEN,
                "SourceArn": SOURCE_ARN,
            }),
            false,
        ),
        (
            "an accepted grant narrowed by a source ARN alone",
            json!({
                "StatementId": "source-scoped",
                "Action": "lambda:InvokeFunction",
                "Principal": "s3.amazonaws.com",
                "SourceArn": SOURCE_ARN,
            }),
            true,
        ),
    ];

    let mut written: Vec<String> = Vec::new();
    for (case, grant, accepted) in sequence {
        let answer = add_permission(&router, function, grant).await;
        let expected_status = if *accepted { 201 } else { 400 };
        assert_eq!(
            answer.status,
            expected_status,
            "case {case:?}: expected {expected_status}, got {} {}",
            answer.status,
            answer.text()
        );
        if *accepted {
            written.push(
                grant["StatementId"]
                    .as_str()
                    .expect("every grant states a statement id")
                    .to_string(),
            );
        }
        // Read back after every call, so a statement the refusal appended shows up at once —
        // and a function no accepted grant has reached holds no policy to read at all.
        let read = get_policy(&router, function).await;
        if written.is_empty() {
            assert_eq!(
                read.status,
                404,
                "case {case:?}: a refused grant must leave the function with no policy, got {} \
                 {}",
                read.status,
                read.text()
            );
            continue;
        }
        assert_eq!(
            read.status,
            200,
            "case {case:?}: the policy the accepted grants made must be readable, got {} {}",
            read.status,
            read.text()
        );
        let sids = statement_ids(case, &read);
        assert_eq!(
            sids, written,
            "case {case:?}: the policy must hold exactly the accepted statements, got {sids:?} \
             in {}",
            read.text()
        );
    }
}

/// The `Sid` of every statement the policy `answer` reports, in the order the document lists
/// them.
fn statement_ids(case: &str, answer: &Answer) -> Vec<String> {
    let document = answer
        .string("Policy")
        .unwrap_or_else(|| panic!("case {case:?}: no Policy member in {}", answer.text()));
    let policy: Value = serde_json::from_str(&document)
        .unwrap_or_else(|error| panic!("case {case:?}: Policy is not JSON ({error}): {document}"));
    policy["Statement"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: no Statement array in {document}"))
        .iter()
        .map(|statement| {
            statement["Sid"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: a statement with no Sid in {document}"))
                .to_string()
        })
        .collect()
}
