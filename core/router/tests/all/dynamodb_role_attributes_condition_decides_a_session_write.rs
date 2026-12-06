// SPDX-License-Identifier: CC0-1.0

//! An attribute-scoped grant in the ROLE's own inline policy, decided for a write made with
//! the credentials of a session of that role.
//!
//! RULE: a request signed with assumed-role session credentials is authorized against the
//! identity-based documents the assumed ROLE carries, with the request's own
//! `dynamodb:Attributes` values being the top-level attribute names the request states — the
//! whole item a put stores, or the key an in-place change addresses together with the
//! attributes its clauses name — so a `ForAllValues:StringEquals` clause over that key admits
//! a write naming only listed attributes and refuses one naming any unlisted attribute, with
//! `AccessDeniedException` naming the session principal and the addressed table.
//!
//! Three services have to agree for that to hold (IAM holds the role and its inline grant,
//! STS mints the session, DynamoDB derives the attribute set and makes the decision), so
//! this is the suite that can pin it.
//!
//! The rows span what the rule generalises over: the ACTION the grant is written about
//! (`dynamodb:PutItem`, `dynamodb:UpdateItem`), the member a change travels in
//! (`UpdateExpression`, the legacy `AttributeUpdates`), the clause kind (`SET`, `REMOVE`, an
//! operand that READS a location), whether the write names an attribute outside the listed
//! set, and WHICH unlisted attribute it names. A served write is then read back with a
//! consistent read, because a put replaces the whole item: an attribute the stored item
//! carried and the put did not name is gone.

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{element, form_encode};

/// The account every generated emulator presents (`engine::EMULATOR_ACCOUNT_ID`).
const ACCOUNT: &str = "000000000000";

/// The Region every request below signs for, which is where the table lives.
const REGION: &str = "us-east-1";

/// The table every row acts on.
const TABLE: &str = "AttributeScopedWrites";

/// The long-term key every emulator publishes, which is the account's own credential: the
/// setup and the read-backs are made with it.
const AMBIENT_KEY: &str = "AKIAIOSFODNN7EXAMPLE";

/// The table's one key attribute, and the one non-key attribute the grants list beside it.
const KEY_ATTRIBUTE: &str = "sku";
const LISTED_ATTRIBUTE: &str = "label";

/// Two attributes neither grant lists, so a write naming either is outside the envelope.
const UNLISTED_ATTRIBUTE: &str = "unit_cost";
const OTHER_UNLISTED_ATTRIBUTE: &str = "vendor";

/// The partition every row writes.
const ITEM_KEY: &str = "widget";

/// How often to look while waiting for work the clock owes — a created table reaching
/// `ACTIVE` — and how many looks to take. The span is the service's own, so no fixed sleep
/// names the instant it ends, and the deadline is generous so a loaded host cannot decide
/// the outcome.
const LOOK: Duration = Duration::from_millis(100);
const LOOKS: usize = 1_800;

/// The three services this rule spans, over ONE engine.
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // The signature is never checked here, as in every other suite of this crate; the
    // credential scope is where a service reads the calling principal and the Region.
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_sts_awssecuritytokenservicev20110615::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(
        service_com_amazonaws_dynamodb_dynamodb_20120810::EmulatedService::new(engine),
    );
    router
}

/// A SigV4 `Authorization` header whose credential scope names `signing_name` and whose
/// credential is `access_key_id` — the key a service reads the caller's identity from.
fn authorization(access_key_id: &str, signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential={access_key_id}/20260101/{REGION}/{signing_name}/\
         aws4_request, SignedHeaders=host, Signature=0000"
    )
}

/// One awsQuery call of `signing_name`, made as the account's own credential.
async fn query(
    router: &MultiServiceRouter,
    signing_name: &str,
    version: &str,
    action: &str,
    members: &[(&str, &str)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version={version}");
    for (name, value) in members {
        body.push('&');
        body.push_str(&form_encode(name));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization(AMBIENT_KEY, signing_name))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, String::from_utf8_lossy(response.body()).to_string())
}

/// One DynamoDB operation over its `awsJson1_0` wire, signed as `access_key_id`.
async fn ddb(
    router: &MultiServiceRouter,
    access_key_id: &str,
    operation: &str,
    body: &Value,
) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("dynamodb.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.0")
        .header("x-amz-target", format!("DynamoDB_20120810.{operation}"))
        .header("authorization", authorization(access_key_id, "dynamodb"))
        .body(Bytes::from(body.to_string()))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// The wire error code (`__type`) of a refusal.
fn error_code(body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or("<no __type>")
        .rsplit(['#', '/'])
        .next()
        .unwrap_or("<no __type>")
        .to_string()
}

/// The `message`/`Message` member of a refusal, whichever casing it carries.
fn message_of(body: &Value) -> String {
    body.get("message")
        .or_else(|| body.get("Message"))
        .and_then(Value::as_str)
        .unwrap_or("<no message>")
        .to_string()
}

/// The ARN of the table every statement names and every refusal reports.
fn table_arn() -> String {
    format!("arn:aws:dynamodb:{REGION}:{ACCOUNT}:table/{TABLE}")
}

/// Create the table the rows act on, wait until DynamoDB reports it `ACTIVE` ("you can
/// perform read and write operations only on an ACTIVE table"), and seed the item each row
/// overwrites — carrying one attribute the grants do NOT list.
async fn seed(router: &MultiServiceRouter) {
    let (status, created) = ddb(
        router,
        AMBIENT_KEY,
        "CreateTable",
        &json!({
            "TableName": TABLE,
            "KeySchema": [{"AttributeName": KEY_ATTRIBUTE, "KeyType": "HASH"}],
            "AttributeDefinitions": [{"AttributeName": KEY_ATTRIBUTE, "AttributeType": "S"}],
            "BillingMode": "PAY_PER_REQUEST",
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: CreateTable({TABLE:?}) must succeed, got {status} with {created}"
    );
    let mut described = Value::Null;
    for _ in 0..LOOKS {
        let (_, answered) =
            ddb(router, AMBIENT_KEY, "DescribeTable", &json!({"TableName": TABLE})).await;
        described = answered;
        if described["Table"]["TableStatus"].as_str() == Some("ACTIVE") {
            break;
        }
        tokio::time::sleep(LOOK).await;
    }
    assert_eq!(
        described["Table"]["TableStatus"].as_str(),
        Some("ACTIVE"),
        "setup: DynamoDB must report {TABLE:?} ACTIVE, got {described}"
    );
}

/// Store the seeded item again: the key, the listed attribute and one attribute no grant
/// lists, written with the account's own credential so the state every row starts from is the
/// same.
async fn reseed(router: &MultiServiceRouter) {
    let (status, put) = ddb(
        router,
        AMBIENT_KEY,
        "PutItem",
        &json!({
            "TableName": TABLE,
            "Item": {
                KEY_ATTRIBUTE: {"S": ITEM_KEY},
                LISTED_ATTRIBUTE: {"S": "v1"},
                UNLISTED_ATTRIBUTE: {"N": "42"},
            },
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: PutItem seeding {ITEM_KEY:?} must succeed, got {status} with {put}"
    );
}

/// Create a role trusted by the account root whose ONE inline statement grants `action` on
/// this table, conditioned on the attributes the call names. Answers the role's ARN.
async fn create_role(router: &MultiServiceRouter, name: &str, action: &str) -> String {
    let trust = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": {"AWS": format!("arn:aws:iam::{ACCOUNT}:root")},
            "Action": "sts:AssumeRole",
        }],
    })
    .to_string();
    let (status, created) = query(
        router,
        "iam",
        "2010-05-08",
        "CreateRole",
        &[("RoleName", name), ("AssumeRolePolicyDocument", &trust)],
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: CreateRole({name:?}) must succeed, got {status} with {created}"
    );
    let role_arn = element(&created, "Arn");
    let grant = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Action": action,
            "Resource": table_arn(),
            "Condition": {
                "ForAllValues:StringEquals": {
                    "dynamodb:Attributes": [KEY_ATTRIBUTE, LISTED_ATTRIBUTE],
                },
            },
        }],
    })
    .to_string();
    let (status, embedded) = query(
        router,
        "iam",
        "2010-05-08",
        "PutRolePolicy",
        &[
            ("RoleName", name),
            ("PolicyName", "attribute-scoped"),
            ("PolicyDocument", &grant),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: PutRolePolicy({name:?}) must succeed, got {status} with {embedded}"
    );
    role_arn
}

/// One session of that role: the access key id a call signs with, and the `AssumedRoleUser`
/// ARN STS reported for it, which is the principal a refusal names.
struct Session {
    access_key_id: String,
    principal_arn: String,
}

/// Assume `role_arn` under `session_name`, passing no session policy at all — so what decides
/// a write below is the role's own inline document.
async fn assume(router: &MultiServiceRouter, role_arn: &str, session_name: &str) -> Session {
    let (status, body) = query(
        router,
        "sts",
        "2011-06-15",
        "AssumeRole",
        &[
            ("RoleArn", role_arn),
            ("RoleSessionName", session_name),
            ("DurationSeconds", "900"),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: AssumeRole({role_arn:?}) must succeed, got {status} with {body}"
    );
    Session {
        access_key_id: element(&body, "AccessKeyId"),
        // The first `<Arn>` of the answer is the `AssumedRoleUser`'s, which is the identity
        // `sts:GetCallerIdentity` reports for this credential.
        principal_arn: element(&body, "Arn"),
    }
}

/// The sentence AWS refuses an unauthorized request with, for the session principal and the
/// table the request addressed.
fn not_authorized(principal_arn: &str, action: &str, resource: &str) -> String {
    format!(
        "User: {principal_arn} is not authorized to perform: {action} on resource: \
         {resource} because no identity-based policy allows the {action} action"
    )
}

/// One row: the write a session of the attribute-scoped role makes, and whether the clause
/// admits it.
struct Row {
    case: &'static str,
    /// `true` for the `PutItem` role, `false` for the `UpdateItem` one.
    put: bool,
    request: Value,
    /// The attribute names the stored item must carry afterwards, or `None` for a write the
    /// clause refuses — which must leave the seeded item untouched.
    stored: Option<&'static [&'static str]>,
}

/// The attribute names an item carries, in name order.
fn attribute_names(item: &Value) -> Vec<String> {
    let mut names: Vec<String> = item
        .as_object()
        .map(|members| members.keys().cloned().collect())
        .unwrap_or_default();
    names.sort();
    names
}

/// The same ordering over a row's expectation, so the two are compared as SETS of names.
fn sorted(names: &[&str]) -> Vec<String> {
    let mut sorted: Vec<String> = names.iter().map(|name| (*name).to_string()).collect();
    sorted.sort();
    sorted
}

/// RULE: see the module docs.
#[tokio::test]
async fn an_attribute_scoped_role_grant_decides_each_write_a_session_of_it_makes() {
    let router = build_router();
    seed(&router).await;
    let put_role = create_role(&router, "ddb-attr-put-role", "dynamodb:PutItem").await;
    let update_role = create_role(&router, "ddb-attr-update-role", "dynamodb:UpdateItem").await;
    let put_session = assume(&router, &put_role, "editor").await;
    let update_session = assume(&router, &update_role, "editor").await;

    /// Every attribute the seeded item carries, which is what an unchanged item reports.
    const SEEDED: &[&str] = &[KEY_ATTRIBUTE, LISTED_ATTRIBUTE, UNLISTED_ATTRIBUTE];
    /// The two attributes an admitted put leaves behind, the unlisted one erased by the
    /// replace.
    const REPLACED: &[&str] = &[KEY_ATTRIBUTE, LISTED_ATTRIBUTE];

    let rows: Vec<Row> = vec![
        Row {
            case: "a put naming only the listed attributes replaces the whole item",
            put: true,
            request: json!({
                "TableName": TABLE,
                "Item": {
                    KEY_ATTRIBUTE: {"S": ITEM_KEY},
                    LISTED_ATTRIBUTE: {"S": "v2"},
                },
            }),
            stored: Some(REPLACED),
        },
        Row {
            case: "a put naming only the key attribute is inside the envelope too",
            put: true,
            request: json!({
                "TableName": TABLE,
                "Item": {KEY_ATTRIBUTE: {"S": ITEM_KEY}},
            }),
            stored: Some(&[KEY_ATTRIBUTE]),
        },
        Row {
            case: "a put that also names the unlisted attribute is outside it",
            put: true,
            request: json!({
                "TableName": TABLE,
                "Item": {
                    KEY_ATTRIBUTE: {"S": ITEM_KEY},
                    LISTED_ATTRIBUTE: {"S": "v3"},
                    UNLISTED_ATTRIBUTE: {"N": "1"},
                },
            }),
            stored: None,
        },
        Row {
            case: "a put naming a different unlisted attribute is outside it as well",
            put: true,
            request: json!({
                "TableName": TABLE,
                "Item": {
                    KEY_ATTRIBUTE: {"S": ITEM_KEY},
                    OTHER_UNLISTED_ATTRIBUTE: {"S": "acme"},
                },
            }),
            stored: None,
        },
        Row {
            case: "an update of the listed attribute alone is inside the envelope",
            put: false,
            request: json!({
                "TableName": TABLE,
                "Key": {KEY_ATTRIBUTE: {"S": ITEM_KEY}},
                "AttributeUpdates": {
                    LISTED_ATTRIBUTE: {"Action": "PUT", "Value": {"S": "v4"}},
                },
            }),
            stored: Some(SEEDED),
        },
        Row {
            case: "an update of the unlisted attribute is outside it",
            put: false,
            request: json!({
                "TableName": TABLE,
                "Key": {KEY_ATTRIBUTE: {"S": ITEM_KEY}},
                "AttributeUpdates": {
                    UNLISTED_ATTRIBUTE: {"Action": "PUT", "Value": {"N": "7"}},
                },
            }),
            stored: None,
        },
        Row {
            case: "the same update stated as an expression is inside the envelope",
            put: false,
            request: json!({
                "TableName": TABLE,
                "Key": {KEY_ATTRIBUTE: {"S": ITEM_KEY}},
                "UpdateExpression": "SET #label = :v",
                "ExpressionAttributeNames": {"#label": LISTED_ATTRIBUTE},
                "ExpressionAttributeValues": {":v": {"S": "v5"}},
            }),
            stored: Some(SEEDED),
        },
        Row {
            case: "an expression removing the unlisted attribute is outside it",
            put: false,
            request: json!({
                "TableName": TABLE,
                "Key": {KEY_ATTRIBUTE: {"S": ITEM_KEY}},
                "UpdateExpression": format!("REMOVE {UNLISTED_ATTRIBUTE}"),
            }),
            stored: None,
        },
        Row {
            case: "an expression whose operand READS the unlisted attribute is outside it",
            put: false,
            request: json!({
                "TableName": TABLE,
                "Key": {KEY_ATTRIBUTE: {"S": ITEM_KEY}},
                "UpdateExpression": format!(
                    "SET #label = if_not_exists({UNLISTED_ATTRIBUTE}, :v)"
                ),
                "ExpressionAttributeNames": {"#label": LISTED_ATTRIBUTE},
                "ExpressionAttributeValues": {":v": {"S": "v6"}},
            }),
            stored: None,
        },
    ];

    for row in &rows {
        reseed(&router).await;
        let (session, operation, action) = if row.put {
            (&put_session, "PutItem", "dynamodb:PutItem")
        } else {
            (&update_session, "UpdateItem", "dynamodb:UpdateItem")
        };
        let (status, answer) = ddb(&router, &session.access_key_id, operation, &row.request).await;
        match row.stored {
            Some(expected) => {
                assert_eq!(
                    status, 200,
                    "case {:?}: the clause admits this write, got {status} with {answer}",
                    row.case
                );
                let (read_status, read) = ddb(
                    &router,
                    AMBIENT_KEY,
                    "GetItem",
                    &json!({
                        "TableName": TABLE,
                        "Key": {KEY_ATTRIBUTE: {"S": ITEM_KEY}},
                        "ConsistentRead": true,
                    }),
                )
                .await;
                assert_eq!(
                    read_status, 200,
                    "case {:?}: the read-back must succeed, got {read_status} with {read}",
                    row.case
                );
                assert_eq!(
                    attribute_names(&read["Item"]),
                    sorted(expected),
                    "case {:?}: expected the stored item to carry {expected:?}, got {read}",
                    row.case
                );
            }
            None => {
                assert_eq!(
                    status, 400,
                    "case {:?}: the clause refuses this write, got {status} with {answer}",
                    row.case
                );
                assert_eq!(
                    error_code(&answer),
                    "AccessDeniedException",
                    "case {:?}: expected AccessDeniedException, got {answer}",
                    row.case
                );
                assert_eq!(
                    message_of(&answer),
                    not_authorized(&session.principal_arn, action, &table_arn()),
                    "case {:?}: expected the refusal to name the session and the table, got \
                     {answer}",
                    row.case
                );
                let (read_status, read) = ddb(
                    &router,
                    AMBIENT_KEY,
                    "GetItem",
                    &json!({
                        "TableName": TABLE,
                        "Key": {KEY_ATTRIBUTE: {"S": ITEM_KEY}},
                        "ConsistentRead": true,
                    }),
                )
                .await;
                assert_eq!(
                    read_status, 200,
                    "case {:?}: the read-back must succeed, got {read_status} with {read}",
                    row.case
                );
                assert_eq!(
                    attribute_names(&read["Item"]),
                    sorted(SEEDED),
                    "case {:?}: a refused write leaves the seeded item untouched, got {read}",
                    row.case
                );
            }
        }
    }
}
