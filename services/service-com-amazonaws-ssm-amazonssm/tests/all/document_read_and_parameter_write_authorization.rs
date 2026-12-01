// SPDX-License-Identifier: CC0-1.0

//! WHO MAY READ one document and WRITE one parameter: both calls are decided against the
//! calling principal's policies, per `(action, resource)` pair, before this service resolves
//! or changes anything.
//!
//! RULE under test: **a call is authorized by matching the requested action against each
//! statement's action element and the resource it addresses against that statement's resource
//! element, in IAM's own order — an explicit `Deny` that matches refuses the call whatever any
//! grant says, and with the explicit-deny wording rather than the no-policy-allows one; a
//! grant written over an action PATTERN covers only the actions the pattern matches, so a
//! read-prefix grant does not authorize a write. A refused call is answered
//! `AccessDeniedException` (HTTP 400) naming the principal, the action, the resource the
//! request addressed and the rule that withheld the grant, and changes nothing.**
//!
//! Why it matters beyond the refusal itself: an explicit `Deny` is the only hard boundary an
//! identity policy has, so a client that quarantines a sensitive runbook by denying its ARN
//! must not have its contents served to every principal — and the explicit-deny wording is
//! how an operator tells a `Deny` from a missing `Allow`, which are fixed in opposite ways.
//! On the write side, a `Get*`-shaped least-privilege grant that authorized a write would
//! turn every read-only policy into a read-write one and let a principal AWS refuses mutate a
//! parameter's value and version history, which is not recoverable by retrying.
//!
//! Every case goes through the front door: `AmazonSSM.<Operation>` over `awsJson1_1`, signed
//! with the access key id of the principal under test, with the roles and their policies made
//! through IAM's own `awsQuery` operations and the sessions minted by STS's `AssumeRole`.
//!
//! The rows differ along what the rule generalises over: which document a statement names
//! against the one a request addresses, the SPELLING the request names it by (its name and its
//! ARN), whether the policy carries the `Deny` at all (twin policies differing only in it),
//! which ACTION PATTERN a grant is written over (a narrow read prefix, a broad read prefix,
//! the write's own action, every action of the service) and which of the five parameter calls
//! is made under it.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::identity_refusal::{not_authorized, Decided};
use crate::just_in_time_node_access::{assumed_role, call_as, emulator, Principal};
use crate::parameter_store::{call, error_code, error_message, ACCOUNT, DOCUMENT_CONTENT, REGION};

/// The two documents the deny rows address: the one a statement denies by ARN, and the one
/// beside it that the same statement leaves alone.
const DENIED_DOCUMENT: &str = "quarantined-runbook";
const OPEN_DOCUMENT: &str = "open-runbook";

/// The ARN of the document `name`: `arn:aws:ssm:<region>:<account>:document/<name>`.
fn document_arn(name: &str) -> String {
    format!("arn:aws:ssm:{REGION}:{ACCOUNT}:document/{name}")
}

/// The ARN of the parameter (or hierarchy) `name`: a hierarchical name keeps its whole path
/// after the `parameter/` prefix (`Parameter$ARN`).
fn parameter_arn(name: &str) -> String {
    format!("arn:aws:ssm:{REGION}:{ACCOUNT}:parameter{name}")
}

/// Register the two documents the deny rows address, with the account's own credential — the
/// caller the decision cannot bound, so the seeding says nothing about the rows.
async fn seed_documents(router: &MultiServiceRouter) {
    for name in [DENIED_DOCUMENT, OPEN_DOCUMENT] {
        let (status, body) = call(
            router,
            "CreateDocument",
            &json!({
                "Name": name,
                "DocumentType": "Command",
                "Content": DOCUMENT_CONTENT,
            }),
        )
        .await;
        assert_eq!(
            status, 200,
            "seeding {name:?}: expected CreateDocument to succeed, got {status} {body}"
        );
    }
}

/// The content the document `name` holds, read with the account's own credential: what the
/// document's owner still sees after a principal was refused it.
async fn held_document(router: &MultiServiceRouter, name: &str) -> Option<String> {
    let (status, body) = call(router, "GetDocument", &json!({ "Name": name })).await;
    (status == 200)
        .then(|| body["Content"].as_str().map(str::to_string))
        .flatten()
}

/// RULE: an explicit `Deny` on one document's ARN refuses that document's read, in either
/// spelling and with the explicit-deny wording, while the twin policy without the `Deny`
/// serves it — and neither the listing nor the document itself is touched.
#[tokio::test]
async fn an_explicit_deny_on_one_documents_arn_refuses_that_read_alone() {
    let router = emulator();
    seed_documents(&router).await;

    // Twin policies differing ONLY in the deny: the same grant of the two document reads on
    // every resource, with and without an explicit deny of ONE document's ARN.
    let allow_the_reads = r#"{"Version":"2012-10-17","Statement":[
        {"Effect":"Allow","Action":["ssm:GetDocument","ssm:ListDocuments"],"Resource":"*"}]}"#;
    let allow_but_deny_one = format!(
        r#"{{"Version":"2012-10-17","Statement":[
        {{"Effect":"Allow","Action":["ssm:GetDocument","ssm:ListDocuments"],"Resource":"*"}},
        {{"Effect":"Deny","Action":"ssm:GetDocument","Resource":"{}"}}]}}"#,
        document_arn(DENIED_DOCUMENT)
    );
    let quarantining = assumed_role(&router, "document-quarantine", Some(&allow_but_deny_one)).await;
    let twin = assumed_role(&router, "document-quarantine-twin", Some(allow_the_reads)).await;

    // (case, the principal, the document the read names, the spelling it names it by, what the
    // rule says about that read)
    let rows: Vec<(&str, &Principal, &str, String, Decided)> = vec![
        (
            "the denied document, by name",
            &quarantining,
            DENIED_DOCUMENT,
            DENIED_DOCUMENT.to_string(),
            Decided::IdentityDeny,
        ),
        (
            "the denied document, by ARN",
            &quarantining,
            DENIED_DOCUMENT,
            document_arn(DENIED_DOCUMENT),
            Decided::IdentityDeny,
        ),
        (
            "the document the deny does not name, by name",
            &quarantining,
            OPEN_DOCUMENT,
            OPEN_DOCUMENT.to_string(),
            Decided::Served,
        ),
        (
            "the document the deny does not name, by ARN",
            &quarantining,
            OPEN_DOCUMENT,
            document_arn(OPEN_DOCUMENT),
            Decided::Served,
        ),
        (
            "the same document under the twin policy carrying no deny",
            &twin,
            DENIED_DOCUMENT,
            DENIED_DOCUMENT.to_string(),
            Decided::Served,
        ),
        (
            "the same document under the twin policy, by ARN",
            &twin,
            DENIED_DOCUMENT,
            document_arn(DENIED_DOCUMENT),
            Decided::Served,
        ),
    ];

    for (case, principal, document, named, decided) in &rows {
        let (status, body) = call_as(
            &router,
            &principal.access_key_id,
            REGION,
            "GetDocument",
            &json!({ "Name": named }),
        )
        .await;
        if *decided == Decided::Served {
            assert_eq!(
                status, 200,
                "case {case:?}: expected the read to be served, got {status} {body}"
            );
            assert_eq!(
                body["Content"].as_str(),
                Some(DOCUMENT_CONTENT),
                "case {case:?}: expected the served read to carry the document's content, got \
                 {body}"
            );
            continue;
        }
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, "AccessDeniedException"),
            "case {case:?}: expected the read to be refused, got {status} {body}"
        );
        assert_eq!(
            error_message(&body),
            not_authorized(
                &principal.arn,
                "ssm:GetDocument",
                &document_arn(document),
                *decided
            ),
            "case {case:?}: expected the explicit-deny sentence naming the document's ARN, got \
             {body}"
        );
        assert!(
            !body.to_string().contains("schemaVersion"),
            "case {case:?}: expected the refusal to carry none of the content, got {body}"
        );
    }

    // The deny covers the document READ alone: the listing the same policy allows still shows
    // both documents, and the denied document is intact for its owner. Narrowed to the
    // account's OWN documents (`Owner=Self`), so the published catalogue does not crowd the
    // page the assertion reads.
    let (status, listed) = call_as(
        &router,
        &quarantining.access_key_id,
        REGION,
        "ListDocuments",
        &json!({
            "MaxResults": 50,
            "Filters": [{ "Key": "Owner", "Values": ["Self"] }],
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "expected the listing the policy allows to be served, got {status} {listed}"
    );
    let names: Vec<String> = listed["DocumentIdentifiers"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|identifier| identifier["Name"].as_str().unwrap_or_default().to_string())
        .collect();
    for document in [DENIED_DOCUMENT, OPEN_DOCUMENT] {
        assert!(
            names.iter().any(|name| name == document),
            "expected the listing to show {document:?}, got {names:?}"
        );
        assert_eq!(
            held_document(&router, document).await.as_deref(),
            Some(DOCUMENT_CONTENT),
            "expected {document:?} to be intact for its owner"
        );
    }
}

/// One parameter call under test: the operation, the body, the action it is performed under and
/// the resource the decision about it is taken on.
struct Call {
    case: &'static str,
    operation: &'static str,
    body: Value,
    action: String,
    resource: String,
}

/// The four reads and the one write of one parameter under the hierarchy `path`, whose own
/// entry is `name`.
fn parameter_calls(path: &str, name: &str) -> Vec<Call> {
    let action = |operation: &str| format!("ssm:{operation}");
    vec![
        Call {
            case: "the single read",
            operation: "GetParameter",
            body: json!({ "Name": name }),
            action: action("GetParameter"),
            resource: parameter_arn(name),
        },
        Call {
            case: "the batch read",
            operation: "GetParameters",
            body: json!({ "Names": [name] }),
            action: action("GetParameters"),
            resource: parameter_arn(name),
        },
        Call {
            case: "the history read",
            operation: "GetParameterHistory",
            body: json!({ "Name": name }),
            action: action("GetParameterHistory"),
            resource: parameter_arn(name),
        },
        Call {
            case: "the hierarchy read",
            operation: "GetParametersByPath",
            body: json!({ "Path": path, "Recursive": true }),
            action: action("GetParametersByPath"),
            resource: parameter_arn(path),
        },
        Call {
            case: "the write",
            operation: "PutParameter",
            body: json!({
                "Name": name,
                "Type": "String",
                "Value": "written under the grant",
                "Overwrite": true,
            }),
            action: action("PutParameter"),
            resource: parameter_arn(name),
        },
    ]
}

/// The value and version the parameter `name` holds, read with the account's own credential —
/// what a refused write must have left exactly as it was.
async fn held_parameter(router: &MultiServiceRouter, name: &str) -> (String, i64) {
    let (status, body) = call(router, "GetParameter", &json!({ "Name": name })).await;
    assert_eq!(
        status, 200,
        "expected the owner's read of {name:?} to succeed, got {status} {body}"
    );
    (
        body["Parameter"]["Value"]
            .as_str()
            .unwrap_or_default()
            .to_string(),
        body["Parameter"]["Version"].as_i64().unwrap_or_default(),
    )
}

/// RULE: a grant written over an action pattern covers exactly the actions the pattern
/// matches, so a read-prefix grant serves the four reads and refuses the write — and the
/// refused write leaves the parameter's value and version where they were.
#[tokio::test]
async fn a_grant_over_an_action_pattern_covers_only_the_actions_it_matches() {
    let router = emulator();

    // (why, the role, the action element its one statement carries, the operations it covers)
    let rows: Vec<(&str, &str, Value, &[&str])> = vec![
        (
            "a grant over the single read's own prefix",
            "pattern-getparameter-star",
            json!("ssm:GetParameter*"),
            &[
                "GetParameter",
                "GetParameters",
                "GetParameterHistory",
                "GetParametersByPath",
            ],
        ),
        (
            "a grant over every read-shaped action",
            "pattern-get-star",
            json!("ssm:Get*"),
            &[
                "GetParameter",
                "GetParameters",
                "GetParameterHistory",
                "GetParametersByPath",
            ],
        ),
        (
            "a grant naming the write's own action",
            "pattern-putparameter",
            json!("ssm:PutParameter"),
            &["PutParameter"],
        ),
        (
            "a grant over every action of this service",
            "pattern-every-action",
            json!("ssm:*"),
            &[
                "GetParameter",
                "GetParameters",
                "GetParameterHistory",
                "GetParametersByPath",
                "PutParameter",
            ],
        ),
    ];

    for (why, role, actions, covered) in &rows {
        // One hierarchy per row, so a write one row's grant covers cannot disturb another's.
        let path = format!("/patterns/{role}");
        let name = format!("{path}/entry");
        // Two versions, written by the account's own credential: the state a refused write
        // must leave untouched.
        for value in ["first", "second"] {
            let (status, body) = call(
                &router,
                "PutParameter",
                &json!({ "Name": name, "Type": "String", "Value": value, "Overwrite": true }),
            )
            .await;
            assert_eq!(
                status, 200,
                "seeding {name:?}: expected PutParameter to succeed, got {status} {body}"
            );
        }

        // The statement names the hierarchy AND the parameters under it, so the resource half
        // of the decision is satisfied for every call of the row and the ACTION is what
        // decides.
        let policy = format!(
            r#"{{"Version":"2012-10-17","Statement":[{{"Effect":"Allow",
            "Action":{actions},"Resource":["{}","{}/*"]}}]}}"#,
            parameter_arn(&path),
            parameter_arn(&path)
        );
        let principal = assumed_role(&router, role, Some(&policy)).await;

        for parameter_call in parameter_calls(&path, &name) {
            let case = format!("{why}, {}", parameter_call.case);
            let (status, body) = call_as(
                &router,
                &principal.access_key_id,
                REGION,
                parameter_call.operation,
                &parameter_call.body,
            )
            .await;
            if covered.contains(&parameter_call.operation) {
                assert_eq!(
                    status, 200,
                    "case {case:?}: expected the covered action to be served, got {status} \
                     {body}"
                );
                continue;
            }
            assert_eq!(
                (status, error_code(&body).as_str()),
                (400, "AccessDeniedException"),
                "case {case:?}: expected the uncovered action to be refused, got {status} {body}"
            );
            assert_eq!(
                error_message(&body),
                not_authorized(
                    &principal.arn,
                    &parameter_call.action,
                    &parameter_call.resource,
                    Decided::NoGrant
                ),
                "case {case:?}: expected the refusal to name the action and the resource the \
                 request addressed, got {body}"
            );
        }

        // What the row's write came to, in the store: a write the pattern covers advanced the
        // parameter, and one it does not left the two seeded versions exactly as they were.
        let (value, version) = held_parameter(&router, &name).await;
        let expected = if covered.contains(&"PutParameter") {
            ("written under the grant".to_string(), 3)
        } else {
            ("second".to_string(), 2)
        };
        assert_eq!(
            (value.clone(), version),
            expected,
            "case {why:?}: expected the parameter to hold {expected:?} after the write, got \
             {:?}",
            (value, version)
        );
    }
}
