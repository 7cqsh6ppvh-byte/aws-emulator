// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the message `CreateCrawler` refuses a `DynamoDBTarget` with when the
//! crawler's `Role` may not read the table it names.
//!
//! The rule under test: a refusal a service answers because a call it made to ANOTHER service
//! on the caller's behalf came back denied carries THAT service's answer and nothing of its
//! own wording — the answering service's authorization sentence (the session the call was made
//! as, the call that was denied, the resource ARN it was denied on, and which of IAM's rules
//! withheld it) followed by the clause the relaying SDK states around a caught service
//! exception, which names the ANSWERING service, the status and the error code IT answered
//! under and the id of ITS own request, spelled in that service's own request-id form. The
//! refusing service stamps neither its own service name, nor its own error code, nor an id of
//! its own form into that clause.
//!
//! Glue resolves a `DynamoDBTarget` by reading the table as a session of the crawler's role —
//! its definition first, then the scan of its items — so a create whose role may not make one
//! of those reads is refused with the table service's answer to the read it made. Every call
//! here goes over the wire through the shared [`crate::wire`] harness, and the IAM records the
//! read is decided against are seeded into the SAME shared engine the service reads them from.
//!
//! The rows span what the rule generalises over: WHICH call of the crawl was withheld, WHICH
//! of IAM's rules withheld it, the FORM the request named the role in (its ARN and its bare
//! name, which name the same session), the role itself, and the table the target named. The
//! facts that are the same for every one of them — whose service name, status, code and
//! request-id form the clause carries — are asserted on every row.

use std::sync::Arc;

use serde_json::{json, Value};

use crate::crawler_event_queue::{
    dynamodb_crawler, seed_role, without_request_id, RELAYED_REQUEST_ID_WIDTH,
};
use crate::wire::{call, emulator_on, error_code, error_message, ok, ACCOUNT_ID, REGION};

/// The two reads a crawl of a DynamoDB target makes on the table, in the order it makes them:
/// the definition read first, then the scan of the items. Spelled out here so this suite pins
/// the order the answer's `action` follows rather than reading it from the crate.
///
/// Source: `DynamoDBTarget$Path` is "the name of the DynamoDB table to crawl", and the two
/// calls a crawl of one makes on that table are published as `dynamodb:DescribeTable` and
/// `dynamodb:Scan` (IAM Service Authorization Reference, Amazon DynamoDB).
const TABLE_READS: [&str; 2] = ["dynamodb:DescribeTable", "dynamodb:Scan"];

/// The resource the answer names the table by, as the service that OWNS the table addresses
/// one: `arn:aws:dynamodb:<region>:<account>:table/<name>`. Written out here rather than built
/// from the crate's own helper, so the form this suite pins is the test's.
fn table_arn(table: &str) -> String {
    format!("arn:aws:dynamodb:{REGION}:{ACCOUNT_ID}:table/{table}")
}

/// The identity the crawl would have read the table as: a session of the crawler's role, under
/// the ONE session name Glue opens a crawler's session with. Written out here for the same
/// reason [`table_arn`] is.
fn crawl_session(role_name: &str) -> String {
    format!("arn:aws:sts::{ACCOUNT_ID}:assumed-role/{role_name}/AWS-Crawler")
}

/// The whole message such a refusal carries, with the clause's per-run request id replaced by
/// the placeholder [`without_request_id`] leaves behind.
fn relayed_denial(role_name: &str, action: &str, table: &str, reason: &str) -> String {
    format!(
        "User: {} is not authorized to perform: {action} on resource: {} {reason} (Service: \
         AmazonDynamoDBv2; Status Code: 400; Error Code: AccessDeniedException; Request ID: \
         <id>; Proxy: null)",
        crawl_session(role_name),
        table_arn(table)
    )
}

/// The reason clause for a call nothing in force on the role grants: IAM's default deny, which
/// names the call that was not granted.
fn no_policy_allows(action: &str) -> String {
    format!("because no identity-based policy allows the {action} action")
}

/// The reason clause for a call an explicit `Deny` refuses, which names the document class
/// that refused rather than the call.
const EXPLICIT_DENY: &str = "with an explicit deny in an identity-based policy";

/// An identity policy document with one statement: `effect` on `actions` over `resource`.
fn statement(effect: &str, actions: &[&str], resource: &str) -> Value {
    json!({
        "Version": "2012-10-17",
        "Statement": [{ "Effect": effect, "Action": actions, "Resource": resource }],
    })
}

/// How the request named the crawler's role: by the ARN that addresses it, or by the bare
/// name IAM holds it under — both of which `CreateCrawler$Role` admits ("the IAM role or
/// Amazon Resource Name (ARN) of an IAM role").
#[derive(Clone, Copy, Debug)]
enum RoleForm {
    /// The role's ARN, as `CreateRole` answered it.
    Arn,
    /// The bare role name.
    Name,
}

/// One row: what the case is, the table the target names, the documents the role carries, how
/// the request named the role, and the call and reason the answer must state.
struct Row {
    case: &'static str,
    table: &'static str,
    documents: Vec<Value>,
    role_form: RoleForm,
    action: &'static str,
    reason: String,
}

/// Every refused row's message is the table service's own answer to the read the crawl made,
/// and no row carries anything Glue worded.
#[tokio::test]
async fn a_withheld_table_read_is_refused_with_the_table_services_own_answer() {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let router = emulator_on(engine.clone());
    let [describe, scan] = TABLE_READS;

    let rows = [
        Row {
            case: "a role granted nothing at all about the table",
            table: "ddb-denied-items",
            documents: vec![statement("Allow", &["s3:GetObject"], "*")],
            role_form: RoleForm::Arn,
            // The definition read is the FIRST call the crawl makes, so it is the one that
            // came back denied.
            action: describe,
            reason: no_policy_allows(describe),
        },
        Row {
            case: "a role granted the definition read but not the scan",
            table: "describe-only-items",
            documents: vec![statement(
                "Allow",
                &[describe],
                &table_arn("describe-only-items"),
            )],
            role_form: RoleForm::Arn,
            // The crawl gets past the definition read, so the answer is the SCAN's.
            action: scan,
            reason: no_policy_allows(scan),
        },
        Row {
            case: "a role whose grant of both reads carries an explicit deny of the scan",
            table: "denied-scan-items",
            documents: vec![
                statement("Allow", &TABLE_READS, &table_arn("denied-scan-items")),
                statement("Deny", &[scan], &table_arn("denied-scan-items")),
            ],
            role_form: RoleForm::Arn,
            action: scan,
            reason: EXPLICIT_DENY.to_string(),
        },
        Row {
            case: "a role whose grant carries an explicit deny of the definition read",
            table: "denied-describe-items",
            documents: vec![
                statement("Allow", &TABLE_READS, &table_arn("denied-describe-items")),
                statement("Deny", &[describe], &table_arn("denied-describe-items")),
            ],
            role_form: RoleForm::Arn,
            action: describe,
            reason: EXPLICIT_DENY.to_string(),
        },
        Row {
            case: "a request naming the role by its bare name rather than its ARN",
            table: "bare-name-items",
            documents: vec![statement("Allow", &["dynamodb:PutItem"], "*")],
            role_form: RoleForm::Name,
            action: describe,
            reason: no_policy_allows(describe),
        },
        Row {
            case: "a table whose name is nothing like the others",
            table: "Orders.2026-01_archive",
            documents: vec![statement("Allow", &TABLE_READS, &table_arn("some-other"))],
            role_form: RoleForm::Arn,
            action: describe,
            reason: no_policy_allows(describe),
        },
    ];

    let mut seen_request_ids: Vec<String> = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let role_name = format!("relay-role-{index}");
        let role_arn = seed_role(&engine, &role_name, &row.documents);
        let role = match row.role_form {
            RoleForm::Arn => role_arn,
            RoleForm::Name => role_name.clone(),
        };
        let crawler = format!("relay-crawler-{index}");
        let (status, body) = call(
            &router,
            "CreateCrawler",
            &dynamodb_crawler(&crawler, &role, row.table),
        )
        .await;

        assert_eq!(
            status, 400,
            "case {case:?}: a role that may not read the table backs no crawler, got {status} \
             with {body}"
        );
        assert!(
            error_code(&body).contains("InvalidInputException"),
            "case {case:?}: expected the operation's modelled InvalidInputException, got {}",
            error_code(&body)
        );
        let message = error_message(&body);
        assert_eq!(
            without_request_id(case, &message),
            relayed_denial(&role_name, row.action, row.table, &row.reason),
            "case {case:?}: expected the table service's own answer to the read the crawl \
             made, got {message:?}"
        );
        // The clause describes ANOTHER service's answer, so none of this service's own
        // identity may appear in it: not its name, not the code it answers its own refusals
        // under, and not the hyphenated-UUID form its own responses name a request by.
        for stamped in ["Service: glue", "Error Code: InvalidInputException", "AWSGlue"] {
            assert!(
                !message.contains(stamped),
                "case {case:?}: a relayed answer carries none of the relaying service's own \
                 identity, but it carries {stamped:?}: got {message:?}"
            );
        }
        seen_request_ids.push(embedded_request_id(case, &message));
    }

    // The id belongs to the ANSWER, so each refusal names its own request: no two of these
    // calls were answered under one id.
    for (index, id) in seen_request_ids.iter().enumerate() {
        assert!(
            seen_request_ids
                .iter()
                .enumerate()
                .all(|(other, seen)| other == index || seen != id),
            "case {:?}: every answer names its OWN request, and {id} was reported twice",
            rows[index].case
        );
    }
}

/// The id the clause names the relayed request by, asserted to be in the form the table
/// service spells its own: ONE unbroken run of uppercase letters and digits, of the fixed
/// width every one of its answers reports ([`RELAYED_REQUEST_ID_WIDTH`]) — never the
/// hyphenated lowercase UUID most services report, which a client parsing that service's ids
/// would not recognise.
///
/// Source: every sample response in the Amazon DynamoDB API reference names the request by a
/// single fixed-width uppercase-alphanumeric token, which is the value an SDK hands the caller
/// as `ResponseMetadata.RequestId`.
fn embedded_request_id(case: &str, message: &str) -> String {
    let id = message
        .split_once("Request ID: ")
        .and_then(|(_, tail)| tail.split_once(';'))
        .map(|(id, _)| id.to_string())
        .unwrap_or_else(|| {
            panic!("case {case:?}: the answer must name the request it refused, got {message:?}")
        });
    assert_eq!(
        id.len(),
        RELAYED_REQUEST_ID_WIDTH,
        "case {case:?}: expected {RELAYED_REQUEST_ID_WIDTH} characters, got {id:?}"
    );
    assert!(
        !id.is_empty()
            && id
                .bytes()
                .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit()),
        "case {case:?}: expected one unbroken run of uppercase letters and digits, got {id:?}"
    );
    assert!(
        !id.contains('-'),
        "case {case:?}: the relayed id is no hyphenated UUID, got {id:?}"
    );
    id
}

/// The same table, the same request and the role holding BOTH reads: nothing is refused and
/// the crawler is readable back — so the rows above are refused for the withheld read and not
/// for naming a DynamoDB target at all.
#[tokio::test]
async fn a_role_holding_both_table_reads_backs_the_crawler() {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let router = emulator_on(engine.clone());
    let table = "granted-items";
    let role = seed_role(
        &engine,
        "granted-relay-role",
        &[statement("Allow", &TABLE_READS, &table_arn(table))],
    );

    let (status, body) = call(
        &router,
        "CreateCrawler",
        &dynamodb_crawler("granted-crawler", &role, table),
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"the role holds both table reads\": expected the create to be admitted, got \
         {status} with {body}"
    );
    let read = ok(&router, "GetCrawler", &json!({ "Name": "granted-crawler" })).await;
    assert_eq!(
        read["Crawler"]["Targets"]["DynamoDBTargets"][0]["Path"].as_str(),
        Some(table),
        "case \"the role holds both table reads\": the stored crawler must carry the target \
         the create named, got {read}"
    );
}
