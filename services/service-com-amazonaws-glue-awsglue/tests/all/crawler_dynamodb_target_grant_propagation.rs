// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for WHICH documents, and as of WHEN, `CreateCrawler` decides a
//! `DynamoDBTarget` against.
//!
//! The rule under test: the create resolves the crawl's reads of a target table against the
//! permissions in force on the crawl session AT CALL TIME — the role's identity-based documents
//! (its inline policies and the documents of the managed policies attached to it) together with
//! the TABLE's own resource-based policy, in IAM's order, where an explicit `Deny` in either
//! refuses and, within one account, an `Allow` from either is enough — and then settles: the
//! operation's modelled `InvalidInputException` carrying the table service's own answer to the
//! read when the permission is absent, with nothing stored, and a created crawler when it is
//! present. Nothing is re-derived from the role as it stood when an earlier call was refused,
//! so the IDENTICAL request repeated once a grant has landed is admitted — which is what the
//! documented provisioning pattern depends on: create the role, attach the permission, repeat
//! the create while the grant settles.
//!
//! Glue, IAM and Amazon DynamoDB are mounted on ONE engine the way `core/router/src/lib.rs`
//! mounts them, and every grant is written through the OWNING service's own API — `CreateRole`,
//! `AttachRolePolicy`, `CreatePolicy` and `PutRolePolicy` for the role's half, `CreateTable` and
//! `PutResourcePolicy` for the table's — so what each create is judged against is what those
//! services persisted and never anything this suite handed Glue. The table a target names is
//! created and filled through that store's own API as well, so the crawl that follows an
//! admitted create reads the items a client wrote.
//!
//! The rows differ along what the rule generalises over: WHERE the grant lives (an inline role
//! policy, a customer-managed policy attached to the role, the table's own resource policy),
//! WHEN it lands (before the create, or after a refusal), WHICH half withholds the read (the
//! role's documents, or an explicit deny in the table's policy), WHICH of the two reads a crawl
//! makes is the one withheld, and the Region the whole exchange is served in.
//!
//! Nothing here sleeps for a span: every wait is for the CONDITION it is about — the table's
//! status, the create's answer once a grant has settled — looked at again until it holds or a
//! generous deadline passes. The finish the clock owes a started crawl is made due through the
//! store ([`crate::crawler_runs::set_due_instant`]).

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use aws_sdk_dynamodb::types::{
    AttributeDefinition, AttributeValue, BillingMode, KeySchemaElement, KeyType,
    ScalarAttributeType,
};
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::catalog_identity_authorization::{query, xml_element};
use crate::crawler_runs::{already_past, set_due_instant};
use crate::wire::{call_in_region, error_code, error_message, ACCOUNT_ID};

/// The database every crawler here writes its output into.
const DATABASE: &str = "crawler_grant_db";

/// The IAM API version an `awsQuery` call to that service carries.
const IAM_API_VERSION: &str = "2010-05-08";

/// The managed policy a Glue crawler's role is routinely created with: it grants the crawler
/// the catalog and logging calls it makes and nothing about another service's data, so a role
/// holding it alone is a role the account's records SHOW nothing about the target table.
///
/// Source: the AWS-managed policy `AWSGlueServiceRole`, in the `/service-role/` path of AWS's
/// own policy namespace.
const GLUE_SERVICE_ROLE_POLICY: &str = "arn:aws:iam::aws:policy/service-role/AWSGlueServiceRole";

/// The two reads a crawl of a DynamoDB target makes on the table it names, in the order it
/// makes them — so the first of them a decision withholds is the call the answer names.
///
/// Source: `DynamoDBTarget$Path` is "the name of the DynamoDB table to crawl", and the calls a
/// crawl of one makes on that table are published as `dynamodb:DescribeTable` and
/// `dynamodb:Scan` (IAM Service Authorization Reference, Amazon DynamoDB).
const TABLE_READS: [&str; 2] = ["dynamodb:DescribeTable", "dynamodb:Scan"];

/// The `classification` a crawl of such a target records on the table it writes.
const CLASSIFICATION_DYNAMODB: &str = "dynamodb";

/// The state a DynamoDB table serves its data plane in, and the state a crawl can read it in.
const TABLE_ACTIVE: &str = "ACTIVE";

/// How long a wait for a CONDITION here may take before the test gives up: generous, because
/// what is waited for is a change the emulator's own clock owes and never a fixed span, so a
/// loaded host only looks again a few more times.
const CONDITION_DEADLINE: Duration = Duration::from_secs(120);

/// How long one look at a condition waits before the next, inside such a loop.
const LOOK_AGAIN_AFTER: Duration = Duration::from_millis(50);

/// An emulator carrying Glue, IAM and Amazon DynamoDB on one shared engine, answering the
/// engine so a test can make an owed crawl finish due without sleeping.
fn emulator() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(service_com_amazonaws_glue_awsglue::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_dynamodb_dynamodb_20120810::EmulatedService::new(Arc::clone(&engine)),
    );
    (router, engine)
}

/// An Amazon DynamoDB client over this emulator's own in-process callback, addressed to
/// `region` — the seam a crawl of a `DynamoDBTarget` reads through, so what a test writes here
/// is what the create decides about and the crawl reads.
fn dynamodb(router: &MultiServiceRouter, region: &str) -> aws_sdk_dynamodb::Client {
    let callback = smithy_server_runtime::EmbeddedEmulator::from_router(router.clone());
    let config = aws_sdk_dynamodb::Config::builder()
        .behavior_version(aws_sdk_dynamodb::config::BehaviorVersion::latest())
        .region(aws_sdk_dynamodb::config::Region::new(region.to_string()))
        .endpoint_url(format!("https://dynamodb.{region}.amazonaws.com"))
        .credentials_provider(callback.aws_credentials_provider())
        .http_client(callback.http_client())
        .retry_config(aws_sdk_dynamodb::config::retry::RetryConfig::disabled())
        .timeout_config(aws_sdk_dynamodb::config::timeout::TimeoutConfig::disabled())
        .identity_cache(aws_sdk_dynamodb::config::IdentityCache::no_cache())
        .stalled_stream_protection(
            aws_sdk_dynamodb::config::StalledStreamProtectionConfig::disabled(),
        )
        .build();
    aws_sdk_dynamodb::Client::from_conf(config)
}

/// One Glue call in `region`, and what it answered.
async fn glue(
    router: &MultiServiceRouter,
    region: &str,
    operation: &str,
    body: &Value,
) -> (u16, Value) {
    call_in_region(router, region, operation, body).await
}

/// One Glue call in `region` that must be served, and its body.
async fn glue_ok(
    router: &MultiServiceRouter,
    region: &str,
    operation: &str,
    body: &Value,
) -> Value {
    let (status, parsed) = glue(router, region, operation, body).await;
    assert_eq!(
        status, 200,
        "{operation} must answer 200, got {status} with {parsed}"
    );
    parsed
}

/// Create the DynamoDB table `name` in `region`, with `policy` as the resource-based policy it
/// is born carrying (a policy a create attaches is in force from the create itself), one string
/// hash key and one item in it — and answer the `TableArn` that service reported for it, which
/// is the value a client writes a grant for.
async fn given_table(
    client: &aws_sdk_dynamodb::Client,
    name: &str,
    policy: Option<&Value>,
) -> String {
    let mut request = client
        .create_table()
        .table_name(name)
        .billing_mode(BillingMode::PayPerRequest)
        .key_schema(
            KeySchemaElement::builder()
                .attribute_name("itemId")
                .key_type(KeyType::Hash)
                .build()
                .expect("the key schema element is complete"),
        )
        .attribute_definitions(
            AttributeDefinition::builder()
                .attribute_name("itemId")
                .attribute_type(ScalarAttributeType::S)
                .build()
                .expect("the attribute definition is complete"),
        );
    if let Some(policy) = policy {
        request = request.resource_policy(policy.to_string());
    }
    let created = request
        .send()
        .await
        .unwrap_or_else(|error| panic!("the table {name} must be created, got {error:?}"));
    let arn = created
        .table_description()
        .and_then(|description| description.table_arn())
        .unwrap_or_else(|| panic!("the create of {name} must report the table's ARN"))
        .to_string();

    // The data plane serves a write once the table reports ACTIVE: the wait is for THAT
    // condition, looked at again until it holds.
    let deadline = Instant::now() + CONDITION_DEADLINE;
    loop {
        let described = client
            .describe_table()
            .table_name(name)
            .send()
            .await
            .unwrap_or_else(|error| panic!("the table {name} must be described, got {error:?}"));
        let status = described
            .table()
            .and_then(|table| table.table_status())
            .map(|status| status.as_str().to_string())
            .unwrap_or_default();
        if status == TABLE_ACTIVE {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the table {name} must reach {TABLE_ACTIVE}, last reported {status:?}"
        );
        ::tokio::time::sleep(LOOK_AGAIN_AFTER).await;
    }

    let mut item: HashMap<String, AttributeValue> = HashMap::new();
    item.insert("itemId".to_string(), AttributeValue::S("item-1".to_string()));
    item.insert("label".to_string(), AttributeValue::S("first".to_string()));
    client
        .put_item()
        .table_name(name)
        .set_item(Some(item))
        .send()
        .await
        .unwrap_or_else(|error| panic!("the item of {name} must be written, got {error:?}"));
    arn
}

/// Attach `policy` to the table `table_arn` through that store's own `PutResourcePolicy` — the
/// grant a client writes on the resource rather than on the role.
async fn put_table_policy(client: &aws_sdk_dynamodb::Client, table_arn: &str, policy: &Value) {
    client
        .put_resource_policy()
        .resource_arn(table_arn)
        .policy(policy.to_string())
        .send()
        .await
        .unwrap_or_else(|error| {
            panic!("the policy of {table_arn} must be attached, got {error:?}")
        });
}

/// Create, through IAM's own API, the role `name` trusting the Glue service principal, and
/// answer the ARN IAM minted for it.
async fn given_role(router: &MultiServiceRouter, name: &str) -> String {
    let trust = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": "glue.amazonaws.com" },
            "Action": "sts:AssumeRole",
        }],
    })
    .to_string();
    let created = query(
        router,
        "iam",
        IAM_API_VERSION,
        "CreateRole",
        &[
            ("RoleName", name.to_string()),
            ("AssumeRolePolicyDocument", trust),
        ],
    )
    .await;
    xml_element(&created, "Arn")
        .unwrap_or_else(|| panic!("CreateRole must answer the role's Arn, got {created}"))
}

/// Attach the managed policy `arn` to the role `name`, through IAM's own API.
async fn attach_policy(router: &MultiServiceRouter, name: &str, arn: &str) {
    query(
        router,
        "iam",
        IAM_API_VERSION,
        "AttachRolePolicy",
        &[
            ("RoleName", name.to_string()),
            ("PolicyArn", arn.to_string()),
        ],
    )
    .await;
}

/// Write `document` as an inline policy of the role `name`, through IAM's own API.
async fn put_role_policy(router: &MultiServiceRouter, name: &str, document: &Value) {
    query(
        router,
        "iam",
        IAM_API_VERSION,
        "PutRolePolicy",
        &[
            ("RoleName", name.to_string()),
            ("PolicyName", "reads-the-table".to_string()),
            ("PolicyDocument", document.to_string()),
        ],
    )
    .await;
}

/// Create the customer-managed policy `name` carrying `document`, through IAM's own API, and
/// answer the ARN it minted for it.
async fn create_policy(router: &MultiServiceRouter, name: &str, document: &Value) -> String {
    let created = query(
        router,
        "iam",
        IAM_API_VERSION,
        "CreatePolicy",
        &[
            ("PolicyName", name.to_string()),
            ("PolicyDocument", document.to_string()),
        ],
    )
    .await;
    xml_element(&created, "Arn")
        .unwrap_or_else(|| panic!("CreatePolicy must answer the policy's Arn, got {created}"))
}

/// An identity policy document allowing `actions` on `resource`.
fn allow(actions: &[&str], resource: &str) -> Value {
    json!({
        "Version": "2012-10-17",
        "Statement": [{ "Effect": "Allow", "Action": actions, "Resource": resource }],
    })
}

/// A table's own policy with `effect` on `actions` for the principal `role_arn`: the document
/// shape a resource-based policy takes, naming the principal it decides about.
fn table_policy(effect: &str, actions: &[&str], role_arn: &str) -> Value {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": effect,
            "Principal": { "AWS": role_arn },
            "Action": actions,
            "Resource": "*",
        }],
    })
}

/// The `CreateCrawler` body naming `table` as its one DynamoDB target, run as `role`.
fn crawler_body(name: &str, role: &str, table: &str) -> Value {
    json!({
        "Name": name,
        "Role": role,
        "DatabaseName": DATABASE,
        "Targets": { "DynamoDBTargets": [{ "Path": table }] },
    })
}

/// The whole message the refusal of such a create carries: the table service's own answer to
/// the read the create made — the session it was refused for, the call that was denied, the
/// table ARN it was denied on and which of IAM's rules withheld it — inside the clause the
/// relaying SDK states around a caught service exception, which names THAT service, the status
/// and code IT answered under and the id of ITS own request.
///
/// Written out here rather than taken from the crate, so a wrong constant in the implementation
/// cannot make this suite pass. The per-call request id is left as the placeholder
/// [`without_request_id`] puts in its place.
fn relayed_denial(role_name: &str, action: &str, table_arn: &str, reason: &str) -> String {
    format!(
        "User: arn:aws:sts::{ACCOUNT_ID}:assumed-role/{role_name}/AWS-Crawler is not authorized \
         to perform: {action} on resource: {table_arn} {reason} (Service: AmazonDynamoDBv2; \
         Status Code: 400; Error Code: AccessDeniedException; Request ID: <id>; Proxy: null)"
    )
}

/// The reason clause for a call nothing in force on the role grants: IAM's default deny, which
/// names the call that was not granted.
fn no_policy_allows(action: &str) -> String {
    format!("because no identity-based policy allows the {action} action")
}

/// The reason clause for a call an explicit `Deny` in the resource's OWN policy refuses, which
/// names the document class that refused rather than the call.
const RESOURCE_EXPLICIT_DENY: &str = "with an explicit deny in a resource-based policy";

/// `message` with the clause's per-run request id replaced by `<id>`, so a refusal is compared
/// on the text that is the requirement rather than on one run's id.
fn without_request_id(case: &str, message: &str) -> String {
    let (head, tail) = message.split_once("Request ID: ").unwrap_or_else(|| {
        panic!("case {case:?}: the answer must name the request it refused, got {message:?}")
    });
    let (_, rest) = tail.split_once(';').unwrap_or_else(|| {
        panic!("case {case:?}: the request id closes its clause, got {message:?}")
    });
    format!("{head}Request ID: <id>;{rest}")
}

/// The id the clause names the relayed request by, asserted to be in the form the table service
/// spells its own: one unbroken run of uppercase letters and digits, never the hyphenated
/// lowercase UUID most services report, which a client parsing that service's ids would not
/// recognise.
///
/// Source: every sample response in the Amazon DynamoDB API reference names the request by a
/// single uppercase-alphanumeric token, which is the value an SDK hands the caller as
/// `ResponseMetadata.RequestId`.
fn embedded_request_id(case: &str, message: &str) -> String {
    let id = message
        .split_once("Request ID: ")
        .and_then(|(_, tail)| tail.split_once(';'))
        .map(|(id, _)| id.to_string())
        .unwrap_or_else(|| {
            panic!("case {case:?}: the answer must name the request it refused, got {message:?}")
        });
    assert!(
        !id.is_empty()
            && id
                .bytes()
                .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit()),
        "case {case:?}: expected one unbroken run of uppercase letters and digits, got {id:?}"
    );
    id
}

/// Where the grant a row writes after its refused create lives.
#[derive(Clone, Copy, Debug)]
enum GrantLanding {
    /// An inline policy of the role, as `PutRolePolicy` writes one.
    RoleInline,
    /// A customer-managed policy created and then attached to the role.
    RoleAttached,
    /// The table's own resource-based policy, as `PutResourcePolicy` writes one. The store
    /// applies such a write eventually, so the create is repeated until it is admitted.
    TableResource,
}

/// One row of the propagation table: what the case is, where the exchange is served, the table
/// the target names, the read the first create's answer must name, and where the grant lands.
struct Row {
    case: &'static str,
    region: &'static str,
    table: &'static str,
    /// What the role is granted on the table BEFORE the grant lands, if anything — so a row can
    /// be about the SECOND read a crawl makes rather than the first.
    granted_first: Option<&'static str>,
    /// The read the first create's refusal must name.
    refused_read: &'static str,
    landing: GrantLanding,
}

/// Assert that the catalog holds no crawler and no table under the names a refused create would
/// have brought into being.
async fn assert_nothing_stored(
    router: &MultiServiceRouter,
    region: &str,
    case: &str,
    crawler: &str,
    catalog_table: &str,
) {
    let (status, body) = glue(router, region, "GetCrawler", &json!({ "Name": crawler })).await;
    assert_eq!(
        status, 400,
        "case {case:?}: a refused create stores no crawler, got {status} with {body}"
    );
    assert!(
        error_code(&body).ends_with("EntityNotFoundException"),
        "case {case:?}: expected the crawler to be absent, got {body}"
    );
    let (status, body) = glue(
        router,
        region,
        "GetTable",
        &json!({ "DatabaseName": DATABASE, "Name": catalog_table }),
    )
    .await;
    assert_eq!(
        status, 400,
        "case {case:?}: a refused create writes no catalog table, got {status} with {body}"
    );
    assert!(
        error_code(&body).ends_with("EntityNotFoundException"),
        "case {case:?}: expected the catalog table to be absent, got {body}"
    );
    assert_eq!(
        error_message(&body),
        "Entity Not Found",
        "case {case:?}: expected the catalog's own miss wording, got {:?}",
        error_message(&body)
    );
}

/// The name the catalog holds a crawled table under: lowercased, with what it does not hold a
/// name in replaced by an underscore.
fn catalog_table_name(table: &str) -> String {
    table
        .to_lowercase()
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || character == '_' {
                character
            } else {
                '_'
            }
        })
        .collect()
}

/// A create refused because the permissions in force withheld a read is admitted when the
/// IDENTICAL request is repeated once the grant has landed — wherever that grant lives — and
/// the crawler it then creates is readable back, crawls its target and leaves the catalog table
/// the items classify as. The refused create stores nothing at all.
#[tokio::test]
async fn the_identical_create_is_admitted_once_the_grant_is_in_force() {
    let rows = [
        Row {
            // The recorded case: the role holds the managed Glue policy and nothing about the
            // table, and the grant that lands is written on the role.
            case: "a grant written as an inline role policy",
            region: "us-west-2",
            table: "grant-orders",
            granted_first: None,
            refused_read: TABLE_READS[0],
            landing: GrantLanding::RoleInline,
        },
        Row {
            case: "a grant written as a customer-managed policy attached to the role",
            region: "us-east-1",
            table: "grant_attached",
            granted_first: None,
            refused_read: TABLE_READS[0],
            landing: GrantLanding::RoleAttached,
        },
        Row {
            case: "a grant written on the table itself, for a role granted nothing",
            region: "eu-central-1",
            table: "GrantOnTheTable",
            granted_first: None,
            refused_read: TABLE_READS[0],
            landing: GrantLanding::TableResource,
        },
        Row {
            case: "a role already holding the definition read, missing only the scan",
            region: "us-west-2",
            table: "grant_scan_only",
            granted_first: Some(TABLE_READS[0]),
            refused_read: TABLE_READS[1],
            landing: GrantLanding::RoleInline,
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let region = row.region;
        let (router, engine) = emulator();
        let client = dynamodb(&router, region);
        let table_arn = given_table(&client, row.table, None).await;
        glue_ok(
            &router,
            region,
            "CreateDatabase",
            &json!({ "DatabaseInput": { "Name": DATABASE } }),
        )
        .await;

        let role_name = format!("grant-role-{index}");
        let role = given_role(&router, &role_name).await;
        attach_policy(&router, &role_name, GLUE_SERVICE_ROLE_POLICY).await;
        if let Some(granted) = row.granted_first {
            put_role_policy(&router, &role_name, &allow(&[granted], &table_arn)).await;
        }
        let crawler = format!("grant-crawler-{index}");
        let request = crawler_body(&crawler, &role, row.table);

        // Before the grant: the create is SETTLED on its first attempt, refused with the table
        // service's own answer to the read the create made.
        let (status, body) = glue(&router, region, "CreateCrawler", &request).await;
        assert_eq!(
            status, 400,
            "case {case:?}: a role that may not read the table backs no crawler, got {status} \
             with {body}"
        );
        assert!(
            error_code(&body).ends_with("InvalidInputException"),
            "case {case:?}: expected the operation's modelled InvalidInputException, got {}",
            error_code(&body)
        );
        let message = error_message(&body);
        assert_eq!(
            without_request_id(case, &message),
            relayed_denial(
                &role_name,
                row.refused_read,
                &table_arn,
                &no_policy_allows(row.refused_read)
            ),
            "case {case:?}: expected the table service's own answer to the read the create \
             made, got {message:?}"
        );
        embedded_request_id(case, &message);
        let catalog_table = catalog_table_name(row.table);
        assert_nothing_stored(&router, region, case, &crawler, &catalog_table).await;

        // The grant a client writes while it repeats the create.
        let reads_the_table = allow(&TABLE_READS, &table_arn);
        match row.landing {
            GrantLanding::RoleInline => {
                put_role_policy(&router, &role_name, &reads_the_table).await;
            }
            GrantLanding::RoleAttached => {
                let policy_arn =
                    create_policy(&router, &format!("reads-the-table-{index}"), &reads_the_table)
                        .await;
                attach_policy(&router, &role_name, &policy_arn).await;
            }
            GrantLanding::TableResource => {
                put_table_policy(
                    &client,
                    &table_arn,
                    &table_policy("Allow", &TABLE_READS, &role),
                )
                .await;
            }
        }

        // The IDENTICAL request, judged against the documents as they stand NOW. A grant whose
        // owning store applies it eventually is waited for by repeating the create until it is
        // admitted — the documented provisioning pattern — never by sleeping a span.
        let deadline = Instant::now() + CONDITION_DEADLINE;
        let mut answered = glue(&router, region, "CreateCrawler", &request).await;
        while answered.0 != 200 && Instant::now() < deadline {
            ::tokio::time::sleep(LOOK_AGAIN_AFTER).await;
            answered = glue(&router, region, "CreateCrawler", &request).await;
        }
        let (status, body) = answered;
        assert_eq!(
            status, 200,
            "case {case:?}: the identical create must be admitted once the grant is in force, \
             got {status} with {body}"
        );

        let read = glue_ok(&router, region, "GetCrawler", &json!({ "Name": crawler })).await;
        assert_eq!(
            read.pointer("/Crawler/Targets/DynamoDBTargets/0/Path")
                .and_then(Value::as_str),
            Some(row.table),
            "case {case:?}: the stored crawler must carry the target the create named, got {read}"
        );

        // And the crawler the admitted create stored CRAWLS: the crawl reads the table as the
        // session it may now, comes to rest having succeeded, and leaves the catalog table the
        // items classify as.
        let started = glue_ok(&router, region, "StartCrawler", &json!({ "Name": crawler })).await;
        assert_eq!(
            started,
            json!({}),
            "case {case:?}: StartCrawler reports no member of its own, got {started}"
        );
        set_due_instant(&engine, already_past());
        let finished = glue_ok(&router, region, "GetCrawler", &json!({ "Name": crawler })).await;
        assert_eq!(
            finished.pointer("/Crawler/State").and_then(Value::as_str),
            Some("READY"),
            "case {case:?}: the owed finish brings the crawler back to READY, got {finished}"
        );
        assert_eq!(
            finished
                .pointer("/Crawler/LastCrawl/Status")
                .and_then(Value::as_str),
            Some("SUCCEEDED"),
            "case {case:?}: the crawl read the target it was granted, got {finished}"
        );

        let table = glue_ok(
            &router,
            region,
            "GetTable",
            &json!({ "DatabaseName": DATABASE, "Name": catalog_table }),
        )
        .await;
        assert_eq!(
            table
                .pointer("/Table/Parameters/classification")
                .and_then(Value::as_str),
            Some(CLASSIFICATION_DYNAMODB),
            "case {case:?}: expected the crawled data classified as {CLASSIFICATION_DYNAMODB}, \
             got {table}"
        );
    }
}

/// The table's OWN policy is in force on the create as much as the role's documents are: a
/// create whose role is granted nothing is admitted when the table's policy grants the reads,
/// and one whose role is granted nothing is still refused when that policy covers only part of
/// the crawl — with the answer naming the first read nothing in force grants.
#[tokio::test]
async fn the_tables_own_policy_decides_the_create_beside_the_roles_documents() {
    /// One row: the case, the table, what the table's own policy ALLOWS the role, whether the
    /// role itself is granted both reads, and the read the create must be refused for (`None`
    /// for a create the permissions in force admit).
    struct PolicyRow {
        case: &'static str,
        table: &'static str,
        allowed_by_table: Vec<&'static str>,
        grants_role: bool,
        refused_read: Option<&'static str>,
    }

    let rows = vec![
        PolicyRow {
            case: "a table policy granting the whole crawl to a role granted nothing",
            table: "policy_grants_all",
            allowed_by_table: TABLE_READS.to_vec(),
            grants_role: false,
            refused_read: None,
        },
        PolicyRow {
            case: "a table policy granting only the definition read",
            table: "policy_grants_describe",
            allowed_by_table: vec![TABLE_READS[0]],
            grants_role: false,
            refused_read: Some(TABLE_READS[1]),
        },
        PolicyRow {
            case: "a table policy about another call, beside a role granted both reads",
            table: "policy_grants_a_write",
            allowed_by_table: vec!["dynamodb:PutItem"],
            grants_role: true,
            refused_read: None,
        },
        PolicyRow {
            case: "a table policy about another call, for a role granted nothing",
            table: "policy_grants_nothing_read",
            allowed_by_table: vec!["dynamodb:PutItem"],
            grants_role: false,
            refused_read: Some(TABLE_READS[0]),
        },
    ];

    let region = "us-west-2";
    for (index, row) in rows.into_iter().enumerate() {
        let case = row.case;
        let (router, _engine) = emulator();
        let client = dynamodb(&router, region);
        let role_name = format!("table-policy-role-{index}");
        let role = given_role(&router, &role_name).await;
        attach_policy(&router, &role_name, GLUE_SERVICE_ROLE_POLICY).await;
        // The policy is written for THIS role and attached by the create itself, which is the
        // one write that puts a table policy in force at once.
        let table_arn = given_table(
            &client,
            row.table,
            Some(&table_policy("Allow", &row.allowed_by_table, &role)),
        )
        .await;
        glue_ok(
            &router,
            region,
            "CreateDatabase",
            &json!({ "DatabaseInput": { "Name": DATABASE } }),
        )
        .await;
        if row.grants_role {
            put_role_policy(&router, &role_name, &allow(&TABLE_READS, &table_arn)).await;
        }

        let crawler = format!("table-policy-crawler-{index}");
        let (status, body) = glue(
            &router,
            region,
            "CreateCrawler",
            &crawler_body(&crawler, &role, row.table),
        )
        .await;
        match row.refused_read {
            None => {
                assert_eq!(
                    status, 200,
                    "case {case:?}: the permissions in force admit the crawl, got {status} with \
                     {body}"
                );
                let read =
                    glue_ok(&router, region, "GetCrawler", &json!({ "Name": crawler })).await;
                assert_eq!(
                    read.pointer("/Crawler/Targets/DynamoDBTargets/0/Path")
                        .and_then(Value::as_str),
                    Some(row.table),
                    "case {case:?}: the stored crawler carries the target the create named, got \
                     {read}"
                );
            }
            Some(action) => {
                assert_eq!(
                    status, 400,
                    "case {case:?}: a withheld read backs no crawler, got {status} with {body}"
                );
                assert!(
                    error_code(&body).ends_with("InvalidInputException"),
                    "case {case:?}: expected InvalidInputException, got {}",
                    error_code(&body)
                );
                let message = error_message(&body);
                assert_eq!(
                    without_request_id(case, &message),
                    relayed_denial(&role_name, action, &table_arn, &no_policy_allows(action)),
                    "case {case:?}: expected the table service's own answer, got {message:?}"
                );
                assert_nothing_stored(
                    &router,
                    region,
                    case,
                    &crawler,
                    &catalog_table_name(row.table),
                )
                .await;
            }
        }
    }
}

/// An explicit `Deny` in the table's own policy refuses the create whatever the role is granted
/// — the half of IAM's order a grant cannot override — and the answer names THAT document class
/// rather than the role's own.
#[tokio::test]
async fn an_explicit_deny_in_the_tables_policy_refuses_a_granted_role() {
    let region = "us-west-2";
    // The rows differ along WHICH of the two reads the table's policy denies, so the answer
    // names the first call of the crawl that was withheld.
    for (index, (case, table_name, denied)) in [
        (
            "the definition read denied on the table",
            "deny_describe_items",
            TABLE_READS[0],
        ),
        ("the scan denied on the table", "deny_scan_items", TABLE_READS[1]),
    ]
    .into_iter()
    .enumerate()
    {
        let (router, _engine) = emulator();
        let client = dynamodb(&router, region);
        let role_name = format!("denied-role-{index}");
        let role = given_role(&router, &role_name).await;
        attach_policy(&router, &role_name, GLUE_SERVICE_ROLE_POLICY).await;
        let table_arn = given_table(
            &client,
            table_name,
            Some(&table_policy("Deny", &[denied], &role)),
        )
        .await;
        glue_ok(
            &router,
            region,
            "CreateDatabase",
            &json!({ "DatabaseInput": { "Name": DATABASE } }),
        )
        .await;
        // The role itself is granted BOTH reads, so the only thing left that withholds one is
        // the table's own deny.
        put_role_policy(&router, &role_name, &allow(&TABLE_READS, &table_arn)).await;

        let crawler = format!("denied-crawler-{index}");
        let (status, body) = glue(
            &router,
            region,
            "CreateCrawler",
            &crawler_body(&crawler, &role, table_name),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: an explicit deny on the table backs no crawler, got {status} with \
             {body}"
        );
        assert!(
            error_code(&body).ends_with("InvalidInputException"),
            "case {case:?}: expected InvalidInputException, got {}",
            error_code(&body)
        );
        let message = error_message(&body);
        assert_eq!(
            without_request_id(case, &message),
            relayed_denial(&role_name, denied, &table_arn, RESOURCE_EXPLICIT_DENY),
            "case {case:?}: expected the answer to name the document class that refused, got \
             {message:?}"
        );
        assert_nothing_stored(
            &router,
            region,
            case,
            &crawler,
            &catalog_table_name(table_name),
        )
        .await;
    }
}
