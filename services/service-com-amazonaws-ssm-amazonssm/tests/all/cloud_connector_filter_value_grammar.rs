// SPDX-License-Identifier: CC0-1.0

//! What a cloud connector listing holds a FILTER VALUE to, and the constraint set a clause
//! about a `cloudConnectorId` states.
//!
//! Two rules are pinned here, each over a table rather than over the one request a recorded
//! unit happened to send:
//!
//! 1. A `CloudConnectorFilter` searches for ONE property of a connector's configuration, so
//!    its value is held to the grammar the service publishes for the KEY it was submitted
//!    under — the identifier form of the property that key names, plus the keyword that asks
//!    for the connectors holding none of the targets it searches. A value outside it is
//!    refused 400 `ValidationException` with the clause naming that FILTER KEY as the member
//!    path, quoting the submitted value and that key's own expression; a value inside it
//!    narrows the listing and is never refused.
//! 2. A clause about a `cloudConnectorId` states the whole constraint set the shape carries,
//!    one clause per constraint the value broke, with the LENGTH bound stated before the
//!    expression — and the expression is the one the service publishes for that shape, the
//!    whole-value anchors included.
//!
//! Every case goes through the front door a client uses — the shared harness in
//! `all/parameter_store.rs` ([`router`], [`call_in_region`]) dispatches `POST /` with
//! `X-Amz-Target: AmazonSSM.<Operation>` through the multi-service router — so every
//! assertion is about the wire, and every listing follows the creates it must report.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::parameter_store::{call_in_region, error_code, error_message, router, ACCOUNT, REGION};

/// The expression the service publishes for the values of a `TenantId` filter: the
/// hyphenated lowercase-hex form of the tenant a configuration names
/// (`smithy_query(query="shape",shape="AzureTenantId")`), which is what
/// `crate::state::cloud_connectors` holds that key's values to.
const TENANT_ID_GRAMMAR: &str = "^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$";

/// The same for a `SubscriptionId` filter: the form of a subscription a configuration targets
/// (`smithy_query(query="shape",shape="AzureSubscriptionId")`), beside the keyword that asks
/// for the connectors targeting none of them ("To return only tenant-level connectors,
/// specify `NONE`", `smithy_query(query="shape",shape="CloudConnectorFilter")`).
const SUBSCRIPTION_ID_GRAMMAR: &str =
    "^([0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}|NONE)$";

/// The same for a `ProjectId` filter: the form of a GCP project a configuration targets
/// (`smithy_query(query="shape",shape="GcpProjectId")`), beside the same keyword.
const PROJECT_ID_GRAMMAR: &str = "^([a-z][a-z0-9-]{4,28}[a-z0-9]|NONE)$";

/// The same for an `OrganizationId` filter: the digits a GCP organization id is
/// (`smithy_query(query="shape",shape="GcpOrganizationId")`).
const ORGANIZATION_ID_GRAMMAR: &str = "^[1-9][0-9]{0,18}$";

/// The four `CloudConnectorFilterKey` values
/// (`smithy_query(query="shape",shape="CloudConnectorFilterKey")`).
const FILTER_KEY_TENANT_ID: &str = "TenantId";

/// See [`FILTER_KEY_TENANT_ID`].
const FILTER_KEY_SUBSCRIPTION_ID: &str = "SubscriptionId";

/// See [`FILTER_KEY_TENANT_ID`].
const FILTER_KEY_PROJECT_ID: &str = "ProjectId";

/// See [`FILTER_KEY_TENANT_ID`].
const FILTER_KEY_ORGANIZATION_ID: &str = "OrganizationId";

/// The keyword that asks for the connectors holding no target of the kind its key searches.
const NO_TARGET: &str = "NONE";

/// The published ceiling of one filter value
/// (`smithy_query(query="shape",shape="CloudConnectorFilterValue")`: `length 1..256`), which
/// the longest refused row is built to: a value AT the ceiling the boundary admits, so the
/// refusal is the grammar's and not the length's.
const FILTER_VALUE_MAX: usize = 256;

/// The expression the service publishes for `com.amazonaws.ssm#CloudConnectorId`, as the
/// model declares it (`smithy_query(query="shape",shape="CloudConnectorId")`).
const CLOUD_CONNECTOR_ID_GRAMMAR: &str =
    "^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$";

/// The fixed length that shape declares (same call: `length 36..36`).
const CLOUD_CONNECTOR_ID_LENGTH: usize = 36;

/// An Azure tenant id the configuration members admit
/// (`AzureConfiguration$TenantId`, a hex UUID).
const TENANT_ID: &str = "4a4f1b31-6c2d-4f0e-9a7b-2c3d4e5f6a7b";

/// `AzureConfiguration$ApplicationId`, the same shape.
const APPLICATION_ID: &str = "5b5f2c42-7d3e-4a1f-8b6c-3d4e5f6a7b8c";

/// `AzureSubscription$Id`, the same shape again.
const SUBSCRIPTION_ID: &str = "6c6f3d53-8e4f-4b2a-9c7d-4e5f6a7b8c9d";

/// A GCP organization id (`GcpConfiguration$OrganizationId`).
const ORGANIZATION_ID: &str = "123456789012";

/// A GCP project id (`GcpProject$ProjectId`).
const PROJECT_ID: &str = "systems-manager-project";

/// `GcpConfiguration$WorkloadIdentityPoolProvider`, in the form its expression names.
const POOL_PROVIDER: &str =
    "projects/123456789012/locations/global/workloadIdentityPools/ssm-pool/providers/ssm-provider";

/// `GcpConfiguration$ServiceAccountEmail`.
const SERVICE_ACCOUNT: &str = "ssm-connector@systems-manager-project.iam.gserviceaccount.com";

/// The IAM role a connector "uses to communicate with the third-party cloud environment".
fn role_arn() -> String {
    format!("arn:aws:iam::{ACCOUNT}:role/SsmCloudConnectorRole")
}

/// The Config connector ARN a create associates the connector with, in the form
/// `ConfigConnectorArn` models.
fn config_connector_arn() -> String {
    format!("arn:aws:config:{REGION}:{ACCOUNT}:connector/production")
}

/// An `AzureConfiguration` of [`TENANT_ID`] targeting `subscriptions` — none at all for a
/// tenant-level connector.
fn azure_configuration(subscriptions: &[&str]) -> Value {
    let mut azure = json!({ "TenantId": TENANT_ID, "ApplicationId": APPLICATION_ID });
    if !subscriptions.is_empty() {
        azure["Targets"] = json!({
            "Subscriptions": subscriptions
                .iter()
                .map(|id| json!({ "Id": id }))
                .collect::<Vec<Value>>(),
        });
    }
    json!({ "AzureConfiguration": azure })
}

/// A `GcpConfiguration` of [`ORGANIZATION_ID`] targeting `projects` — none at all for a
/// connector that targets the organization alone.
fn gcp_configuration(projects: &[&str]) -> Value {
    let mut gcp = json!({
        "OrganizationId": ORGANIZATION_ID,
        "WorkloadIdentityPoolProvider": POOL_PROVIDER,
        "ServiceAccountEmail": SERVICE_ACCOUNT,
    });
    if !projects.is_empty() {
        gcp["Targets"] = json!({
            "Projects": projects
                .iter()
                .map(|id| json!({ "ProjectId": id }))
                .collect::<Vec<Value>>(),
        });
    }
    json!({ "GcpConfiguration": gcp })
}

/// `CreateCloudConnector` of `configuration` under `display_name`, answering the
/// `CloudConnectorId` it minted.
async fn create_ok(router: &MultiServiceRouter, display_name: &str, configuration: Value) -> String {
    let body = json!({
        "DisplayName": display_name,
        "RoleArn": role_arn(),
        "ConfigConnectorArn": config_connector_arn(),
        "Configuration": configuration,
    });
    let (status, response) = call_in_region(router, REGION, "CreateCloudConnector", &body).await;
    assert_eq!(
        status, 200,
        "case {display_name:?}: CreateCloudConnector must succeed, got {status} {response}"
    );
    response["CloudConnectorId"]
        .as_str()
        .unwrap_or_else(|| {
            panic!("case {display_name:?}: a create reports a CloudConnectorId, got {response}")
        })
        .to_string()
}

/// `ListCloudConnectors` narrowed by the one filter `key`/`value`, as `(status, body)`.
async fn list_filtered(
    router: &MultiServiceRouter,
    key: &str,
    value: &str,
) -> (u16, Value) {
    let body = json!({ "Filters": [{ "FilterKey": key, "FilterValues": [value] }] });
    call_in_region(router, REGION, "ListCloudConnectors", &body).await
}

/// The `CloudConnectorId`s a listing reports, in the order it reports them.
fn listed_ids(case: &str, response: &Value) -> Vec<String> {
    response["CloudConnectors"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: a listing reports a list, got {response}"))
        .iter()
        .map(|summary| {
            summary["CloudConnectorId"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: every summary carries its id"))
                .to_string()
        })
        .collect()
}

/// One clause about `path`, quoting the value the request carried — the framework's own
/// spelling of one.
fn clause(value: &str, path: &str, requirement: &str) -> String {
    format!("Value '{value}' at '{path}' failed to satisfy constraint: {requirement}")
}

/// The requirement clause for a value outside its member's expression.
fn pattern(expression: &str) -> String {
    format!("Member must satisfy regular expression pattern: {expression}")
}

/// The requirement clause for a value shorter than its floor.
fn at_least(length: usize) -> String {
    format!("Member must have length greater than or equal to {length}")
}

/// The requirement clause for a value longer than its ceiling.
fn at_most(length: usize) -> String {
    format!("Member must have length less than or equal to {length}")
}

/// The envelope the boundary counts `clauses` in.
fn detected(clauses: &[String]) -> String {
    match clauses {
        [one] => format!("1 validation error detected: {one}"),
        many => format!(
            "{} validation errors detected: {}",
            many.len(),
            many.join("; ")
        ),
    }
}

/// The requirement a clause stated at a VALUES member nests: the element shape's whole set.
fn element_set(requirements: &[String]) -> String {
    format!(
        "Member must satisfy constraint: [{}]",
        requirements.join(", ")
    )
}

/// RULE 1's boundary half: a filter value outside the BAND the element shape declares is a
/// constraint of the model, so it is refused where every other collection of constrained
/// scalars is — once, at the values member that holds it, with the list quoted and the
/// element shape's whole band nested inside the clause — rather than by the grammar above.
///
/// The rows differ along which bound the value falls outside, which filter key carries it and
/// which position in `Filters` the offending filter sits at.
#[tokio::test]
async fn a_filter_value_outside_the_modelled_band_is_stated_at_the_values_member() {
    let router = router();

    /// The band `CloudConnectorFilterValue` declares
    /// (`smithy_query(query="shape",shape="CloudConnectorFilterValue")`: `length 1..256`).
    const FILTER_VALUE_MIN: usize = 1;

    let past_the_ceiling = "p".repeat(FILTER_VALUE_MAX + 1);
    let under_the_floor = String::new();
    let band = element_set(&[at_most(FILTER_VALUE_MAX), at_least(FILTER_VALUE_MIN)]);

    // (case, the Filters the request carries, the value the clause quotes, the position the
    // clause names)
    let cases: Vec<(&str, Value, String, usize)> = vec![
        (
            "one character past the ceiling",
            json!([{ "FilterKey": FILTER_KEY_PROJECT_ID, "FilterValues": [&past_the_ceiling] }]),
            past_the_ceiling.clone(),
            1,
        ),
        (
            "the same value under another key",
            json!([{ "FilterKey": FILTER_KEY_TENANT_ID, "FilterValues": [&past_the_ceiling] }]),
            past_the_ceiling.clone(),
            1,
        ),
        (
            "an empty value, which is under the floor",
            json!([{ "FilterKey": FILTER_KEY_TENANT_ID, "FilterValues": [&under_the_floor] }]),
            under_the_floor.clone(),
            1,
        ),
        (
            "the offending filter in the second position",
            json!([
                { "FilterKey": FILTER_KEY_TENANT_ID, "FilterValues": [TENANT_ID] },
                { "FilterKey": FILTER_KEY_SUBSCRIPTION_ID, "FilterValues": [&past_the_ceiling] },
            ]),
            past_the_ceiling.clone(),
            2,
        ),
    ];

    for (case, filters, value, position) in &cases {
        let (status, response) = call_in_region(
            &router,
            REGION,
            "ListCloudConnectors",
            &json!({ "Filters": filters }),
        )
        .await;
        assert_eq!(
            (status, error_code(&response).as_str()),
            (400, "ValidationException"),
            "case {case:?}: expected 400 ValidationException, got {status} {response}"
        );
        let expected = detected(&[clause(
            &format!("[{value}]"),
            &format!("filters.{position}.member.filterValues"),
            &band,
        )]);
        assert_eq!(
            error_message(&response),
            expected,
            "case {case:?}: expected the message {expected:?}, got {response}"
        );
    }
}

/// RULE 1, the refusing half: a filter value outside the grammar its KEY publishes is refused
/// with the clause that names the key, quotes the value whole and quotes that key's own
/// expression — over all four keys and every way a value can miss a grammar (case, length at
/// and past the published bounds, a separator, the keyword where the key admits none, and a
/// value another key's grammar admits).
#[tokio::test]
async fn a_filter_value_outside_its_keys_grammar_is_refused() {
    let router = router();
    // One connector is held throughout, so a refusal cannot be mistaken for an empty store.
    let held = create_ok(
        &router,
        "the held connector",
        azure_configuration(&[SUBSCRIPTION_ID]),
    )
    .await;

    // A value at the ceiling the boundary admits: the refusal is the grammar's.
    let longest_tenant = "t".repeat(FILTER_VALUE_MAX);
    let longest_project = "p".repeat(FILTER_VALUE_MAX);
    // One character past what each expression's own run admits.
    let project_too_short = "proj1".to_string();
    let project_too_long = format!("p{}", "r".repeat(30));
    let organization_too_long = "1".repeat(20);

    // (case, the filter key, the value it carries, the expression the clause quotes)
    let cases: Vec<(&str, &str, String, &str)> = vec![
        (
            "a tenant filter at the value ceiling",
            FILTER_KEY_TENANT_ID,
            longest_tenant.clone(),
            TENANT_ID_GRAMMAR,
        ),
        (
            "a tenant id the published grammar admits in lower case only",
            FILTER_KEY_TENANT_ID,
            TENANT_ID.to_uppercase(),
            TENANT_ID_GRAMMAR,
        ),
        (
            "a tenant id with its separators dropped",
            FILTER_KEY_TENANT_ID,
            TENANT_ID.replace('-', ""),
            TENANT_ID_GRAMMAR,
        ),
        (
            "a tenant id one character short",
            FILTER_KEY_TENANT_ID,
            TENANT_ID[..TENANT_ID.len() - 1].to_string(),
            TENANT_ID_GRAMMAR,
        ),
        (
            "the keyword, which the tenant filter does not admit",
            FILTER_KEY_TENANT_ID,
            NO_TARGET.to_string(),
            TENANT_ID_GRAMMAR,
        ),
        (
            "a project id in the tenant filter",
            FILTER_KEY_TENANT_ID,
            PROJECT_ID.to_string(),
            TENANT_ID_GRAMMAR,
        ),
        (
            "a subscription id that is not hexadecimal",
            FILTER_KEY_SUBSCRIPTION_ID,
            "zzzzzzzz-zzzz-zzzz-zzzz-zzzzzzzzzzzz".to_string(),
            SUBSCRIPTION_ID_GRAMMAR,
        ),
        (
            "the keyword in another case, which is another value",
            FILTER_KEY_SUBSCRIPTION_ID,
            NO_TARGET.to_lowercase(),
            SUBSCRIPTION_ID_GRAMMAR,
        ),
        (
            "an organization id in the subscription filter",
            FILTER_KEY_SUBSCRIPTION_ID,
            ORGANIZATION_ID.to_string(),
            SUBSCRIPTION_ID_GRAMMAR,
        ),
        (
            "a project filter at the value ceiling",
            FILTER_KEY_PROJECT_ID,
            longest_project.clone(),
            PROJECT_ID_GRAMMAR,
        ),
        (
            "a project id one character short of the run",
            FILTER_KEY_PROJECT_ID,
            project_too_short.clone(),
            PROJECT_ID_GRAMMAR,
        ),
        (
            "a project id one character past the run",
            FILTER_KEY_PROJECT_ID,
            project_too_long.clone(),
            PROJECT_ID_GRAMMAR,
        ),
        (
            "a project id in upper case",
            FILTER_KEY_PROJECT_ID,
            PROJECT_ID.to_uppercase(),
            PROJECT_ID_GRAMMAR,
        ),
        (
            "a project id ending in the separator",
            FILTER_KEY_PROJECT_ID,
            format!("{PROJECT_ID}-"),
            PROJECT_ID_GRAMMAR,
        ),
        (
            "a tenant id in the project filter",
            FILTER_KEY_PROJECT_ID,
            TENANT_ID.to_string(),
            PROJECT_ID_GRAMMAR,
        ),
        (
            "an organization id with a leading zero",
            FILTER_KEY_ORGANIZATION_ID,
            format!("0{ORGANIZATION_ID}"),
            ORGANIZATION_ID_GRAMMAR,
        ),
        (
            "an organization id one digit past the run",
            FILTER_KEY_ORGANIZATION_ID,
            organization_too_long.clone(),
            ORGANIZATION_ID_GRAMMAR,
        ),
        (
            "the keyword, which the organization filter does not admit",
            FILTER_KEY_ORGANIZATION_ID,
            NO_TARGET.to_string(),
            ORGANIZATION_ID_GRAMMAR,
        ),
        (
            "a project id in the organization filter",
            FILTER_KEY_ORGANIZATION_ID,
            PROJECT_ID.to_string(),
            ORGANIZATION_ID_GRAMMAR,
        ),
    ];

    for (case, key, value, expression) in &cases {
        let (status, response) = list_filtered(&router, key, value).await;
        assert_eq!(
            (status, error_code(&response).as_str()),
            (400, "ValidationException"),
            "case {case:?}: expected 400 ValidationException, got {status} {response}"
        );
        let expected = clause(value, key, &pattern(expression));
        assert_eq!(
            error_message(&response),
            expected,
            "case {case:?}: expected the message {expected:?}, got {response}"
        );
    }

    // Every refusal above left the store as it was: the connector held still lists.
    let (status, response) =
        call_in_region(&router, REGION, "ListCloudConnectors", &json!({})).await;
    assert_eq!(
        status, 200,
        "case after the refusals: the listing must succeed, got {status} {response}"
    );
    assert_eq!(
        listed_ids("after the refusals", &response),
        vec![held],
        "case after the refusals: the connector held still lists, got {response}"
    );
}

/// RULE 1, the serving half: every value a key's grammar ADMITS reaches the handler and
/// narrows the listing to the connectors whose configuration holds it — so holding a value to
/// its key's grammar never refuses a value the service accepts.
///
/// The rows walk each key, the keyword on both keys that admit one, the identifier forms the
/// four properties take, and the bounds each expression's own run reaches: a value the
/// grammar admits that no connector holds selects nothing and is still served.
#[tokio::test]
async fn every_value_a_keys_grammar_admits_narrows_the_listing() {
    let router = router();
    let azure_with_subscription = create_ok(
        &router,
        "azure, one subscription",
        azure_configuration(&[SUBSCRIPTION_ID]),
    )
    .await;
    let azure_tenant_level =
        create_ok(&router, "azure, tenant level", azure_configuration(&[])).await;
    let gcp_with_project =
        create_ok(&router, "gcp, one project", gcp_configuration(&[PROJECT_ID])).await;
    let gcp_organization_level =
        create_ok(&router, "gcp, organization level", gcp_configuration(&[])).await;

    /// A project id of exactly the shortest run the expression admits (6 characters), which
    /// no connector of the population targets.
    const SHORTEST_PROJECT: &str = "abcdef";

    // (case, the filter key, the value, the connectors it selects)
    let cases: Vec<(&str, &str, String, Vec<&String>)> = vec![
        (
            "the tenant both Azure connectors name",
            FILTER_KEY_TENANT_ID,
            TENANT_ID.to_string(),
            vec![&azure_with_subscription, &azure_tenant_level],
        ),
        (
            "the subscription one of them targets",
            FILTER_KEY_SUBSCRIPTION_ID,
            SUBSCRIPTION_ID.to_string(),
            vec![&azure_with_subscription],
        ),
        (
            "the keyword, which asks for the connectors targeting no subscription",
            FILTER_KEY_SUBSCRIPTION_ID,
            NO_TARGET.to_string(),
            vec![&azure_tenant_level],
        ),
        (
            "the project one GCP connector targets",
            FILTER_KEY_PROJECT_ID,
            PROJECT_ID.to_string(),
            vec![&gcp_with_project],
        ),
        (
            "the same keyword on the project filter, which asks for the connectors \
             targeting no project",
            FILTER_KEY_PROJECT_ID,
            NO_TARGET.to_string(),
            vec![&gcp_organization_level],
        ),
        (
            "the organization both GCP connectors name",
            FILTER_KEY_ORGANIZATION_ID,
            ORGANIZATION_ID.to_string(),
            vec![&gcp_with_project, &gcp_organization_level],
        ),
        (
            "a tenant the grammar admits that no connector names",
            FILTER_KEY_TENANT_ID,
            "ffffffff-eeee-dddd-cccc-bbbbbbbbbbbb".to_string(),
            Vec::new(),
        ),
        (
            "a project id at the shortest run the expression admits",
            FILTER_KEY_PROJECT_ID,
            SHORTEST_PROJECT.to_string(),
            Vec::new(),
        ),
        (
            "a project id at the longest run it admits",
            FILTER_KEY_PROJECT_ID,
            format!("p{}", "r".repeat(29)),
            Vec::new(),
        ),
        (
            "an organization id of one digit, the shortest the expression admits",
            FILTER_KEY_ORGANIZATION_ID,
            "1".to_string(),
            Vec::new(),
        ),
        (
            "an organization id of the longest run it admits",
            FILTER_KEY_ORGANIZATION_ID,
            format!("9{}", "0".repeat(18)),
            Vec::new(),
        ),
    ];

    for (case, key, value, selects) in &cases {
        let (status, response) = list_filtered(&router, key, value).await;
        assert_eq!(
            status, 200,
            "case {case:?}: a value the grammar admits is served, got {status} {response}"
        );
        let mut listed = listed_ids(case, &response);
        listed.sort();
        let mut expected: Vec<String> = selects.iter().map(|id| (*id).clone()).collect();
        expected.sort();
        assert_eq!(
            listed, expected,
            "case {case:?}: expected the connectors {expected:?}, got {listed:?}"
        );
    }
}

/// RULE 2: a value outside a `cloudConnectorId`'s constraint set draws one clause per
/// constraint it broke, the LENGTH bound before the expression, and the expression is quoted
/// with the whole-value anchors the service publishes it with.
///
/// The rows span the four operations that take the id, the length bound on either side of the
/// fixed length, and a value of exactly that length that breaks the expression alone — in
/// lower case and in upper, since the published expression admits the one and not the other.
#[tokio::test]
async fn a_connector_id_states_its_length_before_its_expression() {
    let router = router();

    // One character short, one past, and two of exactly the modelled length.
    let hexadecimal = "5e2f8a41-7b3c-4d9e-a0f1-2c6b8d4e0a9b";
    assert_eq!(
        hexadecimal.chars().count(),
        CLOUD_CONNECTOR_ID_LENGTH,
        "the row's id is of the modelled length, got {hexadecimal}"
    );
    let one_short = hexadecimal[..hexadecimal.len() - 1].to_string();
    let one_long = format!("{hexadecimal}c");
    let not_hexadecimal = "zzzzzzzz-zzzz-zzzz-zzzz-zzzzzzzzzzzz".to_string();
    let upper_case = hexadecimal.to_uppercase();

    // (case, the id the request carries, the clauses the refusal states, in order)
    let ids: Vec<(&str, String, Vec<String>)> = vec![
        (
            "one character short of the fixed length",
            one_short.clone(),
            vec![
                clause(&one_short, "cloudConnectorId", &at_least(CLOUD_CONNECTOR_ID_LENGTH)),
                clause(&one_short, "cloudConnectorId", &pattern(CLOUD_CONNECTOR_ID_GRAMMAR)),
            ],
        ),
        (
            "one character past it",
            one_long.clone(),
            vec![
                clause(&one_long, "cloudConnectorId", &at_most(CLOUD_CONNECTOR_ID_LENGTH)),
                clause(&one_long, "cloudConnectorId", &pattern(CLOUD_CONNECTOR_ID_GRAMMAR)),
            ],
        ),
        (
            "the modelled length, outside the expression",
            not_hexadecimal.clone(),
            vec![clause(
                &not_hexadecimal,
                "cloudConnectorId",
                &pattern(CLOUD_CONNECTOR_ID_GRAMMAR),
            )],
        ),
        (
            "the same id in upper case, which the published expression does not admit",
            upper_case.clone(),
            vec![clause(
                &upper_case,
                "cloudConnectorId",
                &pattern(CLOUD_CONNECTOR_ID_GRAMMAR),
            )],
        ),
    ];

    /// The body one of the operations below sends for the id `id`: every member beside the
    /// id is well-formed, so a refusal is about the id alone.
    type BodyOf = fn(&str) -> Value;

    // Every operation that takes the id, with the rest of its body well-formed.
    let operations: &[(&str, BodyOf)] = &[
        ("DeleteCloudConnector", |id| json!({ "CloudConnectorId": id })),
        ("GetCloudConnector", |id| json!({ "CloudConnectorId": id })),
        ("ValidateCloudConnector", |id| json!({ "CloudConnectorId": id })),
        ("UpdateCloudConnector", |id| {
            json!({ "CloudConnectorId": id, "DisplayName": "renamed" })
        }),
    ];

    for (operation, body_of) in operations {
        for (case, id, clauses) in &ids {
            let case = format!("{operation}, {case}");
            let (status, response) =
                call_in_region(&router, REGION, operation, &body_of(id)).await;
            assert_eq!(
                (status, error_code(&response).as_str()),
                (400, "ValidationException"),
                "case {case:?}: expected 400 ValidationException, got {status} {response}"
            );
            let expected = detected(clauses);
            assert_eq!(
                error_message(&response),
                expected,
                "case {case:?}: expected the message {expected:?}, got {response}"
            );
        }
    }

    // THE COUNTERWEIGHT: an id the whole set admits reaches the handler, which answers about
    // the connector rather than about the input — so stating the set never widened what the
    // boundary refuses. Each operation is given a connector of its own, since one of them
    // deletes the connector it is handed.
    for (operation, body_of) in operations {
        let admitted = create_ok(
            &router,
            "the held connector",
            azure_configuration(&[SUBSCRIPTION_ID]),
        )
        .await;
        let (status, response) =
            call_in_region(&router, REGION, operation, &body_of(&admitted)).await;
        assert_eq!(
            status, 200,
            "case {operation}: the id the set admits is served, got {status} {response}"
        );
    }
    // And an id of the same form the account holds no connector under is answered about the
    // RESOURCE, not the input.
    let absent = "00000000-0000-4000-8000-000000000000";
    let (status, response) = call_in_region(
        &router,
        REGION,
        "GetCloudConnector",
        &json!({ "CloudConnectorId": absent }),
    )
    .await;
    assert_eq!(
        (status, error_code(&response).as_str()),
        (400, "ResourceNotFoundException"),
        "case an absent id of the admitted form: expected the resource refusal, got {status} \
         {response}"
    );
}
