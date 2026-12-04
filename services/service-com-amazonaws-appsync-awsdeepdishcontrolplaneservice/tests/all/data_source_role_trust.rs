// SPDX-License-Identifier: CC0-1.0

//! What the TRUST POLICY of a data source's service role decides about the call a resolver step
//! makes, driven over the API's own published `GRAPHQL` endpoint with IAM and Amazon DynamoDB
//! mounted on the same engine — so the document the decision is taken on is IAM's own and what a
//! served call wrote is read back where a client reads it.
//!
//! The rule these cases assert, one level above the recorded case (one `AMAZON_DYNAMODB` data
//! source whose role does not name this service in its trust policy):
//!
//! > A step reaches its data source by ASSUMING the role that data source names ("the system
//! > assumes this role when accessing the data source"), so the call is made only where that
//! > role's own trust policy grants this service's principal `sts:AssumeRole` — IAM's rule over
//! > a trust document, an explicit deny winning and a wildcard action covering the assume.
//! > Where this account's IAM HOLDS the role, its stored document is the authority on who may
//! > take the role on: a document that withholds the assume from this service makes NO call at
//! > all, whatever the permissions on that role allow, and the step is an error OF THE FIELD —
//! > `200` with the field `null` and IAM's own sentence for a resource-based policy that grants
//! > the principal nothing, naming the service principal, `sts:AssumeRole` and the role. Where
//! > IAM holds no role under the value the data source names, nothing is known about the assume
//! > — a service role is routinely provisioned out of band — so the call is made. The reading is
//! > one for every data-source type AppSync reaches by assuming the role, not one per type.
//!
//! The rows span what the rule generalises over: how the document names the principal and the
//! action (each as a string and in a list, under a wildcard action, in another casing), the
//! effect (an allow, an allow a deny overrides), which principal and which action it names, and
//! what IAM holds about the role at all (a role of this account, a value it holds no role under,
//! and a role of another account) — and the second case drives the same rule through a data
//! source of ANOTHER type.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};
use service_com_amazonaws_appsync_awsdeepdishcontrolplaneservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

use crate::event_api_data_plane::appsync;
use crate::graphql_api_mapping_template_resolvers::{
    install_schema, try_post_answer, GRAPHQL_PATH,
};
use crate::identity_authorization::{form_encode, xml_element};

/// The Region every call of this suite is signed for, which is the Region the table is created
/// in and the one the data sources name it in.
const REGION: &str = "us-west-2";

/// The table every `AMAZON_DYNAMODB` data source of this suite resolves against, and the
/// attribute it is keyed on.
const TABLE: &str = "trustGuardedItems";
const KEY_ATTRIBUTE: &str = "id";

/// The service principal a trust policy names to let AppSync take a role on. The service's own
/// copy is `service::graphql_api::data_source_role::SERVICE_PRINCIPAL`.
const SERVICE_PRINCIPAL: &str = "appsync.amazonaws.com";

/// The action a trust-policy statement grants that principal for the role to be assumable. The
/// shared copy is `::service_common::iam_trust_policy::ASSUME_ROLE_ACTION`.
const ASSUME_ROLE_ACTION: &str = "sts:AssumeRole";

/// The `errorType` a step reports for a call AppSync could not take the data source's role on
/// for: no call was made, so no called service classified the refusal and AppSync reports its own
/// class, whatever the type of the data source. The service's own copy is
/// `service::graphql_api::data_source_role::UNAUTHORIZED_ERROR_TYPE`.
const UNAUTHORIZED_ERROR_TYPE: &str = "Unauthorized";

/// How long a case waits for the clock to make a table or a schema creation due, and how often it
/// looks again. Generous: what is under test is what the endpoint answers, never how fast the
/// host runs.
const SETTLE_DEADLINE: Duration = Duration::from_secs(60);
const POLL_SPACING: Duration = Duration::from_millis(100);

/// The request half every resolver of the table case is defined by: the `PutItem` request object
/// a mapping template of the documented version returns, addressing the item by the key the
/// table is keyed on.
const PUT_REQUEST: &str = r#"{
  "version": "2018-05-29",
  "operation": "PutItem",
  "key": {"id": $util.dynamodb.toDynamoDBJson($ctx.args.id)},
  "attributeValues": $util.dynamodb.toMapValuesJson({"note": "written"})
}"#;

/// The request half the lambda case's resolvers are defined by: the request object an
/// `AWS_LAMBDA` data source is called with (`{version, operation, payload}`), invoking the
/// function once with the field's own arguments.
const INVOKE_REQUEST: &str = r#"{
  "version": "2018-05-29",
  "operation": "Invoke",
  "payload": $util.toJson($ctx.args)
}"#;

/// The response half of every resolver of this suite: what the call answered, as the field's
/// value — and the refusal a call AppSync could not make is reported as the field's own error,
/// which a response half has to RAISE for the client to see it (a half that answers a value of
/// its own instead has handled the failure).
const RESULT_RESPONSE: &str = "#if($ctx.error)\n\
                               $util.error($ctx.error.message, $ctx.error.type)\n\
                               #end\n\
                               $util.toJson($ctx.result)";

/// The note every served write stores, which is what proves the call was made.
const NOTE: &str = "written";

/// The permissions document every role created by this suite carries: the role may make the call
/// its data source performs, so the TRUST policy is the only thing a row varies.
fn permissions() -> String {
    "{\"Version\":\"2012-10-17\",\"Statement\":[\
     {\"Effect\":\"Allow\",\"Action\":\"*\",\"Resource\":\"*\"}]}"
        .to_string()
}

/// One row: the trust document the role carries, and whether AppSync may take the role on and so
/// make the call.
struct Row {
    /// What the row exercises, named in every assertion of it.
    case: &'static str,
    /// The suffix of the role's name, which also names the row's data source and field.
    role: &'static str,
    /// The trust document the role is created with, `None` for a row that names a value instead
    /// of creating a role.
    trust: Option<String>,
    /// A value to name INSTEAD of creating a role: the case about a role IAM holds nothing under,
    /// and the one about a role of another account.
    named_instead: Option<String>,
    /// Whether the assume is admitted, and so whether the item is written.
    served: bool,
}

/// The rows, over the trust documents a role may carry.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a trust policy admitting this service",
            role: "trusted",
            trust: Some(trust("Allow", json!(SERVICE_PRINCIPAL), json!(ASSUME_ROLE_ACTION))),
            named_instead: None,
            served: true,
        },
        Row {
            case: "the principal and the action each named in a list",
            role: "listed",
            trust: Some(trust(
                "Allow",
                json!(["ec2.amazonaws.com", SERVICE_PRINCIPAL]),
                json!(["sts:TagSession", ASSUME_ROLE_ACTION]),
            )),
            named_instead: None,
            served: true,
        },
        Row {
            case: "a wildcard action covering the assume",
            role: "wildcard",
            trust: Some(trust("Allow", json!(SERVICE_PRINCIPAL), json!("sts:*"))),
            named_instead: None,
            served: true,
        },
        Row {
            // A service principal is a DNS-style name and IAM compares an action without regard
            // to case, so another spelling of the same grant is the same grant.
            case: "the principal and the action in another casing",
            role: "cased",
            trust: Some(trust(
                "Allow",
                json!("APPSYNC.amazonaws.com"),
                json!("STS:ASSUMEROLE"),
            )),
            named_instead: None,
            served: true,
        },
        Row {
            case: "a trust policy admitting another service only",
            role: "elsewhere",
            trust: Some(trust(
                "Allow",
                json!("ec2.amazonaws.com"),
                json!(ASSUME_ROLE_ACTION),
            )),
            named_instead: None,
            served: false,
        },
        Row {
            case: "a trust policy admitting this service another STS action only",
            role: "tagging",
            trust: Some(trust(
                "Allow",
                json!(SERVICE_PRINCIPAL),
                json!("sts:TagSession"),
            )),
            named_instead: None,
            served: false,
        },
        Row {
            // An explicit deny wins over any allow, wherever either sits in the document.
            case: "a trust policy denying this service beside an allow",
            role: "denied",
            trust: Some(format!(
                "{{\"Version\":\"2012-10-17\",\"Statement\":[\
                 {{\"Effect\":\"Allow\",\"Principal\":{{\"Service\":\"{SERVICE_PRINCIPAL}\"}},\
                 \"Action\":\"{ASSUME_ROLE_ACTION}\"}},\
                 {{\"Effect\":\"Deny\",\"Principal\":{{\"Service\":\"{SERVICE_PRINCIPAL}\"}},\
                 \"Action\":\"{ASSUME_ROLE_ACTION}\"}}]}}"
            )),
            named_instead: None,
            served: false,
        },
        Row {
            // Nothing is known about the assume of a role IAM holds nothing under: such a role is
            // routinely provisioned out of band, so its absence from this store is no answer.
            case: "a value this account's IAM holds no role under",
            role: "absent",
            trust: None,
            named_instead: Some(format!(
                "arn:aws:iam::{}:role/appsync-trust-never-created",
                ::engine::emulator_account_id()
            )),
            served: true,
        },
        Row {
            // Another account's IAM is not this emulator's to ask, so a value naming one of its
            // roles establishes nothing either.
            case: "a value naming a role of another account",
            role: "foreign",
            trust: None,
            named_instead: Some(
                "arn:aws:iam::210987654321:role/appsync-trust-another-account".to_string(),
            ),
            served: true,
        },
    ]
}

/// One trust-policy statement, as a client sends it: `effect` on `action` for `principal`, each
/// of the two written in whichever of its forms the row names it by.
fn trust(effect: &str, principal: Value, action: Value) -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": effect,
            "Principal": {"Service": principal},
            "Action": action,
        }],
    })
    .to_string()
}

/// The sentence a call whose role AppSync may not take on is refused with: AppSync's own wording
/// for a role it could not assume, naming the role the data source configured. The service's own
/// copy is `service::graphql_api::data_source_role::assume_refusal`.
fn assume_refusal(role_arn: &str) -> String {
    format!("{UNABLE_TO_ASSUME_ROLE} {role_arn}")
}

/// The fixed text of that sentence; the service's own copy is
/// `service::graphql_api::data_source_role::UNABLE_TO_ASSUME_ROLE`.
const UNABLE_TO_ASSUME_ROLE: &str = "Unable to assume role";

/// A router with AppSync, IAM and Amazon DynamoDB over ONE engine: the role and its documents
/// belong to IAM, and the table every call addresses to DynamoDB.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // What a case pins is what the endpoint ANSWERS; signature verification is the emulator's
    // own front door, not a service's.
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(Arc::clone(&engine)));
    router.register_service(
        service_com_amazonaws_dynamodb_dynamodb_20120810::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(engine),
    );
    router
}

#[tokio::test]
async fn the_trust_policy_of_a_data_sources_role_decides_the_call_it_makes() {
    let router = emulator();
    given_table(&router).await;
    let rows = rows();
    let api = create_api(&router, &rows).await;

    for row in &rows {
        let case = row.case;
        let id = format!("item-{}", row.role);
        let field = field_of(row);
        let answered = write(case, &api, &field, &id).await;

        if row.served {
            assert_eq!(
                answered.get("errors"),
                None,
                "case {case:?}: expected the call to be made with no error reported, got \
                 {answered}"
            );
            assert_eq!(
                answered["data"][&field],
                json!({"id": id, "note": NOTE}),
                "case {case:?}: expected the written item as the field's value, got {answered}"
            );
            let stored = stored_item(&router, &id).await;
            assert_eq!(
                stored,
                Some(json!({"id": {"S": id}, "note": {"S": NOTE}})),
                "case {case:?}: expected the item in the table DynamoDB holds, got {stored:?}"
            );
            continue;
        }

        assert_eq!(
            answered["data"][&field],
            Value::Null,
            "case {case:?}: a field whose role AppSync may not assume carries no value, got \
             {answered}"
        );
        let error = &answered["errors"][0];
        assert_eq!(
            error["errorType"].as_str(),
            Some(UNAUTHORIZED_ERROR_TYPE),
            "case {case:?}: expected the error class of a refused call, got {answered}"
        );
        let expected = assume_refusal(&role_arn_of(&api, row));
        assert_eq!(
            error["message"].as_str(),
            Some(expected.as_str()),
            "case {case:?}: expected the refusal {expected:?}, got {answered}"
        );
        let stored = stored_item(&router, &id).await;
        assert!(
            stored.is_none(),
            "case {case:?}: a refused call writes nothing, got {stored:?}"
        );
    }
}

/// The same rule through a data source of ANOTHER type: an `AWS_LAMBDA` data source is reached by
/// assuming the very same role, so a trust policy that withholds the assume invokes nothing and
/// a trust policy that grants it gets PAST the assume — the step then fails on the invocation
/// itself rather than on the role.
#[tokio::test]
async fn the_assume_decides_a_data_source_of_another_type_alike() {
    let router = emulator();
    let api = create_lambda_api(&router).await;

    for (case, field, refused) in [
        (
            "a trust policy admitting this service",
            LAMBDA_TRUSTED_FIELD,
            false,
        ),
        (
            "a trust policy admitting another service only",
            LAMBDA_UNTRUSTED_FIELD,
            true,
        ),
    ] {
        let answered = invoke(case, &api, field).await;
        assert_eq!(
            answered["data"][field],
            Value::Null,
            "case {case:?}: no function answered, so the field carries no value, got {answered}"
        );
        let message = answered["errors"][0]["message"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let role_arn = api
            .role_arns
            .iter()
            .find(|(named, _)| *named == field)
            .map(|(_, arn)| arn.clone())
            .unwrap_or_else(|| panic!("case {case:?}: the suite created a role for every field"));
        if refused {
            let expected = assume_refusal(&role_arn);
            assert_eq!(
                message, expected,
                "case {case:?}: expected the assume refusal {expected:?}, got {answered}"
            );
            assert_eq!(
                answered["errors"][0]["errorType"].as_str(),
                Some(UNAUTHORIZED_ERROR_TYPE),
                "case {case:?}: an assume this service may not make is reported under one class \
                 whatever the data source's type, got {answered}"
            );
            continue;
        }
        // The step got PAST the assume: what it then failed on is the invocation itself, which
        // reaches no function in an emulator mounting no AWS Lambda.
        assert!(
            !message.contains(UNABLE_TO_ASSUME_ROLE),
            "case {case:?}: a role this service may assume is not refused the assume, got \
             {answered}"
        );
    }
}

/// The mutation field the row's own resolver is attached to.
fn field_of(row: &Row) -> String {
    format!("put_{}", row.role.replace('-', "_"))
}

/// The role ARN the row's data source names, as the API was created with it.
fn role_arn_of(api: &Api, row: &Row) -> String {
    api.role_arns
        .iter()
        .find(|(role, _)| *role == row.role)
        .map(|(_, arn)| arn.clone())
        .unwrap_or_else(|| panic!("case {:?}: the suite created a role for every row", row.case))
}

/// POST the row's write to the address the API publishes, as a client does, and answer the
/// document it was served.
async fn write(case: &str, api: &Api, field: &str, id: &str) -> Value {
    let document = json!({
        "query": format!("mutation Write($id: ID!) {{ {field}(id: $id) {{ id note }} }}"),
        "variables": {"id": id},
    });
    served(case, api, &document).await
}

/// POST the invocation the lambda case drives, and answer the document it was served.
async fn invoke(case: &str, api: &Api, field: &str) -> Value {
    let document = json!({"query": format!("query Invoke {{ {field} }}")});
    served(case, api, &document).await
}

/// One GraphQL request on the API's own published endpoint, having insisted it was answered.
async fn served(case: &str, api: &Api, document: &Value) -> Value {
    let (status, _, answered) = try_post_answer(
        case,
        &api.graphql,
        GRAPHQL_PATH,
        "POST",
        document,
        &[("x-api-key", api.api_key.as_str())],
    )
    .await
    .unwrap_or_else(|| {
        panic!(
            "case {case:?}: the published GraphQL endpoint {:?} must answer this request",
            api.graphql
        )
    });
    assert_eq!(
        status, 200,
        "case {case:?}: a GraphQL request is answered 200, got {status} and {answered}"
    );
    answered
}

/// The item the table holds under `id`, as DynamoDB's own reader answers it, or `None` for a key
/// it holds nothing under.
async fn stored_item(router: &MultiServiceRouter, id: &str) -> Option<Value> {
    let read = dynamodb(
        router,
        "GetItem",
        json!({"TableName": TABLE, "Key": {KEY_ATTRIBUTE: {"S": id}}, "ConsistentRead": true}),
    )
    .await;
    read.get("Item").filter(|item| !item.is_null()).cloned()
}

/// One created GraphQL API of this suite: the address its `GRAPHQL` endpoint is served on, a live
/// API key to present to it, and the roles its data sources name.
struct Api {
    graphql: String,
    api_key: String,
    /// `(what the row or the field is named by, the ARN its data source names)`, one per data
    /// source the case created.
    role_arns: Vec<(&'static str, String)>,
}

/// Create the API every row drives: one `AMAZON_DYNAMODB` data source per row, under the role
/// that row names, and one template-defined `UNIT` resolver per row on its own field.
async fn create_api(router: &MultiServiceRouter, rows: &[Row]) -> Api {
    let (api_id, mut api) = given_api(router, "data-source-role-trust", &schema(rows)).await;
    for row in rows {
        let role_arn = match &row.named_instead {
            Some(named) => named.clone(),
            None => {
                given_role(
                    router,
                    &format!("appsync-trust-{}", row.role),
                    row.trust.as_deref().unwrap_or_default(),
                )
                .await
            }
        };
        api.role_arns.push((row.role, role_arn.clone()));
        let source = format!("source_{}", row.role.replace('-', "_"));
        given_data_source(
            router,
            &api_id,
            json!({
                "name": source,
                "type": "AMAZON_DYNAMODB",
                "serviceRoleArn": role_arn,
                "dynamodbConfig": {"tableName": TABLE, "awsRegion": REGION},
            }),
        )
        .await;
        given_resolver(
            router,
            &api_id,
            "Mutation",
            &field_of(row),
            &source,
            PUT_REQUEST,
        )
        .await;
    }
    api
}

/// The fields the lambda case drives: one resolved through a role this service may assume, one
/// through a role that admits another service only.
const LAMBDA_TRUSTED_FIELD: &str = "ran";
const LAMBDA_UNTRUSTED_FIELD: &str = "untrusted";

/// Create the API the lambda case drives: two `AWS_LAMBDA` data sources naming the same function,
/// one under a role this service may assume and one under a role that admits another service.
async fn create_lambda_api(router: &MultiServiceRouter) -> Api {
    let schema = format!(
        "schema {{ query: Query }}\n\n\
         type Query {{\n  {LAMBDA_TRUSTED_FIELD}: String\n  {LAMBDA_UNTRUSTED_FIELD}: String\n}}\n"
    );
    let (api_id, mut api) = given_api(router, "data-source-role-trust-lambda", &schema).await;
    let function_arn = format!(
        "arn:aws:lambda:{REGION}:{}:function:resolverTarget",
        ::engine::emulator_account_id()
    );
    for (field, role, principal) in [
        (LAMBDA_TRUSTED_FIELD, "lambda-trusted", SERVICE_PRINCIPAL),
        (
            LAMBDA_UNTRUSTED_FIELD,
            "lambda-untrusted",
            "ec2.amazonaws.com",
        ),
    ] {
        let role_arn = given_role(
            router,
            &format!("appsync-trust-{role}"),
            &trust("Allow", json!(principal), json!(ASSUME_ROLE_ACTION)),
        )
        .await;
        api.role_arns.push((field, role_arn.clone()));
        let source = role.replace('-', "_");
        given_data_source(
            router,
            &api_id,
            json!({
                "name": source,
                "type": "AWS_LAMBDA",
                "serviceRoleArn": role_arn,
                "lambdaConfig": {"lambdaFunctionArn": function_arn},
            }),
        )
        .await;
        given_resolver(router, &api_id, "Query", field, &source, INVOKE_REQUEST).await;
    }
    api
}

/// Create one GraphQL API with a live API key and `document` as its schema, answering its id and
/// the handle its cases drive it by.
async fn given_api(router: &MultiServiceRouter, name: &str, document: &str) -> (String, Api) {
    let (status, created) = appsync(
        router,
        "POST",
        "/v1/apis",
        Some(json!({"name": name, "authenticationType": "API_KEY"})),
    )
    .await;
    assert_eq!(status, 200, "CreateGraphqlApi must answer 200, got {created}");
    let api = &created["graphqlApi"];
    let api_id = api["apiId"].as_str().unwrap_or_default().to_string();
    let graphql = crate::graphql_api_endpoint_dns_records::published_authority(api, "GRAPHQL");
    assert!(
        !graphql.is_empty(),
        "setup: the API must publish the address its GRAPHQL endpoint is served on, got {created}"
    );
    let (status, key) = appsync(
        router,
        "POST",
        &format!("/v1/apis/{api_id}/apikeys"),
        Some(json!({"description": "the suite's key"})),
    )
    .await;
    assert_eq!(status, 200, "CreateApiKey must answer 200, got {key}");
    install_schema(router, &api_id, document).await;
    (
        api_id,
        Api {
            graphql,
            api_key: key["apiKey"]["id"].as_str().unwrap_or_default().to_string(),
            role_arns: Vec::new(),
        },
    )
}

/// Create one data source from `body`, having insisted the create was served.
async fn given_data_source(router: &MultiServiceRouter, api_id: &str, body: Value) {
    let (status, created) = appsync(
        router,
        "POST",
        &format!("/v1/apis/{api_id}/datasources"),
        Some(body.clone()),
    )
    .await;
    assert_eq!(
        status, 200,
        "CreateDataSource {body} must answer 200, got {created}"
    );
}

/// Attach one template-defined `UNIT` resolver on `field` of `type_name` to `source`, whose
/// request half is `request` and whose response half is the result of the call.
async fn given_resolver(
    router: &MultiServiceRouter,
    api_id: &str,
    type_name: &str,
    field: &str,
    source: &str,
    request: &str,
) {
    let (status, created) = appsync(
        router,
        "POST",
        &format!("/v1/apis/{api_id}/types/{type_name}/resolvers"),
        Some(json!({
            "fieldName": field,
            "kind": "UNIT",
            "dataSourceName": source,
            "requestMappingTemplate": request,
            "responseMappingTemplate": RESULT_RESPONSE,
        })),
    )
    .await;
    assert_eq!(
        status, 200,
        "CreateResolver for {field} must answer 200, got {created}"
    );
}

/// The schema the table case's API is created with: the item the writes answer, and one mutation
/// field per row, so every row is driven through one installed schema.
fn schema(rows: &[Row]) -> String {
    let fields: String = rows
        .iter()
        .map(|row| format!("  {}(id: ID!): Item\n", field_of(row)))
        .collect();
    format!(
        "schema {{ query: Query mutation: Mutation }}\n\n\
         type Item {{\n  id: ID!\n  note: String\n}}\n\n\
         type Query {{\n  ping: String\n}}\n\n\
         type Mutation {{\n{fields}}}\n"
    )
}

/// Create the table every `AMAZON_DYNAMODB` data source of this suite names, through DynamoDB's
/// own API, and wait until that service first reports it `ACTIVE`.
async fn given_table(router: &MultiServiceRouter) {
    let created = dynamodb(
        router,
        "CreateTable",
        json!({
            "TableName": TABLE,
            "KeySchema": [{"AttributeName": KEY_ATTRIBUTE, "KeyType": "HASH"}],
            "AttributeDefinitions": [{"AttributeName": KEY_ATTRIBUTE, "AttributeType": "S"}],
            "BillingMode": "PAY_PER_REQUEST",
        }),
    )
    .await;
    assert!(
        !created["TableDescription"]["TableArn"]
            .as_str()
            .unwrap_or_default()
            .is_empty(),
        "setup: CreateTable must report the ARN the table is held under, got {created}"
    );
    // The wait is on the CONDITION that service itself reports, so nothing here depends on how
    // fast the host runs.
    let deadline = tokio::time::Instant::now() + SETTLE_DEADLINE;
    loop {
        let described = dynamodb(router, "DescribeTable", json!({"TableName": TABLE})).await;
        if described["Table"]["TableStatus"].as_str() == Some("ACTIVE") {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "setup: the table must become ACTIVE, last read {described}"
        );
        tokio::time::sleep(POLL_SPACING).await;
    }
}

/// Create an IAM role called `role_name` carrying `trust` as its trust policy and a permissions
/// document that allows the call its data source makes, through IAM's OWN operations; answer its
/// ARN.
async fn given_role(router: &MultiServiceRouter, role_name: &str, trust: &str) -> String {
    let created = iam(
        router,
        "CreateRole",
        &[
            ("RoleName", role_name.to_string()),
            ("AssumeRolePolicyDocument", trust.to_string()),
        ],
    )
    .await;
    let arn = xml_element(&created, "Arn")
        .unwrap_or_else(|| panic!("CreateRole answers the role's Arn, got {created}"));
    iam(
        router,
        "PutRolePolicy",
        &[
            ("RoleName", role_name.to_string()),
            ("PolicyName", "inline".to_string()),
            ("PolicyDocument", permissions()),
        ],
    )
    .await;
    arn
}

/// One Amazon DynamoDB call over its own wire (`awsJson1_0`, `POST /` with `X-Amz-Target`),
/// having insisted it was served.
async fn dynamodb(router: &MultiServiceRouter, operation: &str, body: Value) -> Value {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("dynamodb.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.0")
        .header("x-amz-target", format!("DynamoDB_20120810.{operation}"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIAEMULATOR/20260101/{REGION}/dynamodb/\
                 aws4_request, SignedHeaders=host, Signature=0000"
            ),
        )
        .body(bytes::Bytes::from(body.to_string()))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let answered: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    assert_eq!(
        status, 200,
        "setup: DynamoDB {operation} must answer 200, got {status} and {answered}"
    );
    answered
}

/// One awsQuery call to IAM, answering the XML body it was served and having insisted the call
/// succeeded.
async fn iam(router: &MultiServiceRouter, action: &str, params: &[(&str, String)]) -> String {
    let mut body = format!("Action={action}&Version=2010-05-08");
    for (name, value) in params {
        body.push('&');
        body.push_str(name);
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("https://iam.amazonaws.com/")
        .header("content-type", "application/x-www-form-urlencoded")
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIAEMULATOR/20260101/{REGION}/iam/aws4_request, \
                 SignedHeaders=host, Signature=0000"
            ),
        )
        .body(bytes::Bytes::from(body))
        .expect("a well-formed awsQuery request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let text = String::from_utf8_lossy(response.body()).to_string();
    assert_eq!(
        status, 200,
        "the IAM {action} call of this suite must succeed, got {status} with {text}"
    );
    text
}
