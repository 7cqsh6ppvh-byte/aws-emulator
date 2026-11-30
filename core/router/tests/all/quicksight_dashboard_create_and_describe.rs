// SPDX-License-Identifier: CC0-1.0

//! QuickSight dashboards: the create that persists one and the read that reports it.
//!
//! RULE under test: **a QuickSight dashboard is identified by `(AwsAccountId, DashboardId)`;
//! `CreateDashboard` persists it with the contents the request submitted — the `Definition`
//! it was built from, or the `SourceEntity` it was copied from — as its first and published
//! version (`VersionNumber` 1), reporting the dashboard's ARN, that version's ARN and the
//! version's non-terminal creation status; and `DescribeDashboard` answers from that stored
//! record, reporting the version the request selects and the status the clock has made
//! due.** The members a read reports beside the stored contents — the data sets and topics
//! the version uses, the sheets it presents, the entity it was copied from — are derived
//! from those contents, so they are asserted against what each row submitted.
//!
//! The rows vary what the rule generalises over: which of the two contents the create
//! carries, how many dataset and topic declarations and sheets the definition holds (none,
//! one, several), which optional members the request carries (description, theme, link
//! entities, permissions, tags, folders), the id's form, and the account.
//!
//! It lives beside the router's suites because that is the target this crate adds a suite
//! to without touching a service crate's declaration list, and it drives the emulator as it
//! is ASSEMBLED, which is the wire path a client takes.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_quicksight_quicksight_20180401::state as qs_state;

/// The account most rows use. This is the canonical account id the emulator presents.
const ACCOUNT: &str = "000000000000";

/// A second, unrelated 12-digit account id, for the rows about account keying.
const OTHER_ACCOUNT: &str = "210987654321";

/// A third account that creates nothing, for the miss every row's refusal is read against.
const EMPTY_ACCOUNT: &str = "123456789012";

/// The Region the test client signs for; it is the Region in every ARN below.
const REGION: &str = "us-west-2";

/// The emulator as it is assembled, on one engine, and that engine — so a case can also
/// read and age the store the handlers wrote to.
fn emulator() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = aws_emulator_router::build_router(Arc::clone(&engine));
    // These cases are about the handlers, not about signature verification; the credential
    // scope is still what routes the request.
    router.set_request_authentication(false);
    (router, engine)
}

/// Dispatch one request signed for `quicksight` in [`REGION`], and answer its status and
/// parsed JSON body.
async fn call(
    router: &MultiServiceRouter,
    method: &str,
    path: &str,
    body: Option<&Value>,
) -> (u16, Value) {
    let mut builder = http::Request::builder()
        .method(method)
        .uri(format!("https://quicksight.{REGION}.amazonaws.com{path}"))
        .header("host", format!("quicksight.{REGION}.amazonaws.com"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDQUICKSIGHT/20260101/{REGION}/quicksight/\
                 aws4_request, SignedHeaders=host, Signature=0000"
            ),
        );
    let payload = match body {
        Some(value) => {
            builder = builder.header("content-type", "application/json");
            bytes::Bytes::from(serde_json::to_vec(value).expect("serialize the request body"))
        }
        None => bytes::Bytes::new(),
    };
    let request = builder.body(payload).expect("a well-formed test request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let raw = response.into_body();
    let parsed = if raw.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&raw)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&raw).to_string()))
    };
    (status, parsed)
}

/// The error shape a refusal body names.
fn error_code(body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .rsplit('#')
        .next()
        .unwrap_or_default()
        .to_string()
}

fn dashboard_arn(account: &str, dashboard_id: &str) -> String {
    format!("arn:aws:quicksight:{REGION}:{account}:dashboard/{dashboard_id}")
}

fn dashboard_version_arn(account: &str, dashboard_id: &str, version_number: i64) -> String {
    format!(
        "arn:aws:quicksight:{REGION}:{account}:dashboard/{dashboard_id}/version/{version_number}"
    )
}

fn data_set_arn(account: &str, data_set_id: &str) -> String {
    format!("arn:aws:quicksight:{REGION}:{account}:dataset/{data_set_id}")
}

fn topic_arn(account: &str, topic_id: &str) -> String {
    format!("arn:aws:quicksight:{REGION}:{account}:topic/{topic_id}")
}

async fn create_dashboard(
    router: &MultiServiceRouter,
    account: &str,
    dashboard_id: &str,
    body: &Value,
) -> (u16, Value) {
    call(
        router,
        "POST",
        &format!("/accounts/{account}/dashboards/{dashboard_id}"),
        Some(body),
    )
    .await
}

async fn describe_dashboard(
    router: &MultiServiceRouter,
    account: &str,
    dashboard_id: &str,
    query: &str,
) -> (u16, Value) {
    call(
        router,
        "GET",
        &format!("/accounts/{account}/dashboards/{dashboard_id}{query}"),
        None,
    )
    .await
}

/// Bring the creation transition the clock owes `version_number` forward, so a case can
/// observe the terminal status without waiting for the span to pass.
fn settle_creation(
    engine: &engine::InMemoryEngine,
    case: &str,
    account: &str,
    dashboard_id: &str,
    version_number: i64,
) {
    let state = qs_state::service_state(engine).expect("the QuickSight store");
    let mut store = state.lock();
    let record = store
        .dashboards
        .get_mut(&(account.to_string(), dashboard_id.to_string()))
        .unwrap_or_else(|| panic!("case {case:?}: the created dashboard is not stored"));
    let version = record
        .versions
        .iter_mut()
        .find(|version| version.version_number == version_number)
        .unwrap_or_else(|| panic!("case {case:?}: version {version_number} is not stored"));
    version.creation_settles_at = SystemTime::now() - Duration::from_millis(1);
}

/// What a row's create submitted, and what the read it owes must report.
struct Row {
    case: &'static str,
    account: &'static str,
    dashboard_id: &'static str,
    name: &'static str,
    /// The whole `CreateDashboard` request body this row submits.
    body: Value,
    /// The `DataSetArns` the version owes, derived from what the row submitted.
    data_set_arns: Vec<String>,
    /// The `TopicArns` the version owes, or `None` where it reads no topic.
    topic_arns: Option<Vec<String>>,
    /// The `Sheets` the version owes: `None` for a version copied from a template, whose
    /// sheets are the template's rather than its own contents.
    sheets: Option<Value>,
    source_entity_arn: Option<String>,
    theme_arn: Option<String>,
    description: Option<&'static str>,
    link_entities: Option<Vec<String>>,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a definition with one dataset and one sheet",
            account: ACCOUNT,
            dashboard_id: "sales-dashboard",
            name: "Sales",
            body: json!({
                "Name": "Sales",
                "Definition": {
                    "DataSetIdentifierDeclarations": [
                        { "Identifier": "orders", "DataSetArn": data_set_arn(ACCOUNT, "orders") },
                    ],
                    "Sheets": [{ "SheetId": "sheet-1", "Name": "Overview" }],
                },
            }),
            data_set_arns: vec![data_set_arn(ACCOUNT, "orders")],
            topic_arns: None,
            sheets: Some(json!([{ "SheetId": "sheet-1", "Name": "Overview" }])),
            source_entity_arn: None,
            theme_arn: None,
            description: None,
            link_entities: None,
        },
        Row {
            case: "a definition carrying every optional member",
            account: ACCOUNT,
            dashboard_id: "dashboard_with_underscores",
            name: "Finance review",
            body: json!({
                "Name": "Finance review",
                "VersionDescription": "the first cut",
                "ThemeArn": format!("arn:aws:quicksight:{REGION}:{ACCOUNT}:theme/midnight"),
                "Definition": {
                    "DataSetIdentifierDeclarations": [
                        { "Identifier": "orders", "DataSetArn": data_set_arn(ACCOUNT, "orders") },
                        { "Identifier": "costs", "DataSetArn": data_set_arn(ACCOUNT, "costs") },
                    ],
                    "TopicIdentifierDeclarations": [
                        { "Identifier": "revenue", "TopicArn": topic_arn(ACCOUNT, "revenue") },
                    ],
                    // The second sheet carries no `Name`: it is an optional member of
                    // `SheetDefinition`, so the sheet the read reports carries none either.
                    "Sheets": [
                        { "SheetId": "sheet-1", "Name": "Summary" },
                        { "SheetId": "sheet-2" },
                    ],
                },
                "DashboardPublishOptions": {
                    "AdHocFilteringOption": { "AvailabilityStatus": "DISABLED" },
                },
                "Permissions": [{
                    "Principal": format!("arn:aws:quicksight:{REGION}:{ACCOUNT}:user/default/analyst"),
                    "Actions": ["quicksight:DescribeDashboard"],
                }],
                "Tags": [{ "Key": "team", "Value": "finance" }],
                "LinkEntities": [format!("arn:aws:quicksight:{REGION}:{ACCOUNT}:analysis/review")],
                "FolderArns": [format!("arn:aws:quicksight:{REGION}:{ACCOUNT}:folder/reports")],
            }),
            data_set_arns: vec![
                data_set_arn(ACCOUNT, "orders"),
                data_set_arn(ACCOUNT, "costs"),
            ],
            topic_arns: Some(vec![topic_arn(ACCOUNT, "revenue")]),
            sheets: Some(json!([
                { "SheetId": "sheet-1", "Name": "Summary" },
                { "SheetId": "sheet-2" },
            ])),
            source_entity_arn: None,
            theme_arn: Some(format!("arn:aws:quicksight:{REGION}:{ACCOUNT}:theme/midnight")),
            description: Some("the first cut"),
            link_entities: Some(vec![format!(
                "arn:aws:quicksight:{REGION}:{ACCOUNT}:analysis/review"
            )]),
        },
        Row {
            case: "a definition declaring nothing at all, under the shortest id",
            account: ACCOUNT,
            // `ShortRestrictiveResourceId` admits one character, and
            // `DataSetIdentifierDeclarationList` and `SheetDefinitionList` both admit the
            // empty list (`smithy_query(query="shape",shape="DashboardVersionDefinition")`).
            dashboard_id: "d",
            name: "Empty",
            body: json!({
                "Name": "Empty",
                "Definition": { "DataSetIdentifierDeclarations": [], "Sheets": [] },
            }),
            data_set_arns: Vec::new(),
            topic_arns: None,
            sheets: Some(json!([])),
            source_entity_arn: None,
            theme_arn: None,
            description: None,
            link_entities: None,
        },
        Row {
            case: "a dashboard copied from a source template, in another account",
            account: OTHER_ACCOUNT,
            dashboard_id: "copied-dashboard",
            name: "Copied",
            body: json!({
                "Name": "Copied",
                "SourceEntity": {
                    "SourceTemplate": {
                        "Arn": format!("arn:aws:quicksight:{REGION}:{OTHER_ACCOUNT}:template/monthly"),
                        "DataSetReferences": [{
                            "DataSetPlaceholder": "orders",
                            "DataSetArn": data_set_arn(OTHER_ACCOUNT, "orders"),
                        }],
                    },
                },
            }),
            data_set_arns: vec![data_set_arn(OTHER_ACCOUNT, "orders")],
            topic_arns: None,
            sheets: None,
            source_entity_arn: Some(format!(
                "arn:aws:quicksight:{REGION}:{OTHER_ACCOUNT}:template/monthly"
            )),
            theme_arn: None,
            description: None,
            link_entities: None,
        },
    ]
}

#[tokio::test]
async fn create_dashboard_persists_version_one_and_describe_reports_it() {
    let (router, engine) = emulator();

    for row in rows() {
        let case = row.case;
        let (status, body) = create_dashboard(&router, row.account, row.dashboard_id, &row.body)
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: create expected 200, got {status} with body {body}"
        );
        assert_eq!(
            body["Arn"],
            json!(dashboard_arn(row.account, row.dashboard_id)),
            "case {case:?}: create reported the wrong Arn: {body}"
        );
        assert_eq!(
            body["VersionArn"],
            json!(dashboard_version_arn(row.account, row.dashboard_id, 1)),
            "case {case:?}: create reported the wrong VersionArn: {body}"
        );
        assert_eq!(
            body["DashboardId"],
            json!(row.dashboard_id),
            "case {case:?}: create reported the wrong DashboardId: {body}"
        );
        assert_eq!(
            body["CreationStatus"],
            json!("CREATION_IN_PROGRESS"),
            "case {case:?}: a version whose creation is still in flight reports \
             CREATION_IN_PROGRESS: {body}"
        );
        assert!(
            body["RequestId"]
                .as_str()
                .is_some_and(|request_id| !request_id.is_empty()),
            "case {case:?}: create reported no RequestId: {body}"
        );

        // The read answers from the stored record, while the creation is still in flight:
        // the status the create reported is the one a caller acting straight after it sees.
        let (status, body) = describe_dashboard(&router, row.account, row.dashboard_id, "").await;
        assert_eq!(
            status, 200,
            "case {case:?}: describe expected 200, got {status} with body {body}"
        );
        let dashboard = &body["Dashboard"];
        assert_eq!(
            dashboard["Arn"],
            json!(dashboard_arn(row.account, row.dashboard_id)),
            "case {case:?}: describe reported the wrong Arn: {body}"
        );
        assert_eq!(
            dashboard["DashboardId"],
            json!(row.dashboard_id),
            "case {case:?}: describe reported the wrong DashboardId: {body}"
        );
        assert_eq!(
            dashboard["Name"],
            json!(row.name),
            "case {case:?}: describe lost the submitted Name: {body}"
        );
        assert!(
            dashboard["CreatedTime"].is_number(),
            "case {case:?}: describe reported no CreatedTime: {body}"
        );
        assert!(
            dashboard["LastPublishedTime"].is_number(),
            "case {case:?}: a create publishes the version it mints, so the dashboard has a \
             LastPublishedTime: {body}"
        );
        assert_eq!(
            dashboard["LinkEntities"],
            match &row.link_entities {
                Some(entities) => json!(entities),
                None => Value::Null,
            },
            "case {case:?}: describe reported the wrong LinkEntities: {body}"
        );

        let version = &dashboard["Version"];
        assert_eq!(
            version["VersionNumber"],
            json!(1),
            "case {case:?}: a create mints version 1: {body}"
        );
        assert_eq!(
            version["Arn"],
            json!(dashboard_version_arn(row.account, row.dashboard_id, 1)),
            "case {case:?}: describe reported the wrong version Arn: {body}"
        );
        assert_eq!(
            version["Status"],
            json!("CREATION_IN_PROGRESS"),
            "case {case:?}: before the transition is due the version is still being \
             created: {body}"
        );
        assert_eq!(
            version["DataSetArns"],
            json!(row.data_set_arns),
            "case {case:?}: describe must report the data sets the version declares: {body}"
        );
        assert_eq!(
            version["TopicArns"],
            match &row.topic_arns {
                Some(arns) => json!(arns),
                None => Value::Null,
            },
            "case {case:?}: describe must report the topics the version declares: {body}"
        );
        assert_eq!(
            version["Sheets"],
            row.sheets.clone().unwrap_or(Value::Null),
            "case {case:?}: describe must report the sheets the definition declares: {body}"
        );
        assert_eq!(
            version["SourceEntityArn"],
            match &row.source_entity_arn {
                Some(arn) => json!(arn),
                None => Value::Null,
            },
            "case {case:?}: describe reported the wrong SourceEntityArn: {body}"
        );
        assert_eq!(
            version["ThemeArn"],
            match &row.theme_arn {
                Some(arn) => json!(arn),
                None => Value::Null,
            },
            "case {case:?}: describe lost the submitted ThemeArn: {body}"
        );
        assert_eq!(
            version["Description"],
            match row.description {
                Some(description) => json!(description),
                None => Value::Null,
            },
            "case {case:?}: describe reported the wrong version Description: {body}"
        );

        // Once the clock owes the transition, every read reports the terminal status.
        settle_creation(&engine, case, row.account, row.dashboard_id, 1);
        let (status, body) = describe_dashboard(&router, row.account, row.dashboard_id, "").await;
        assert_eq!(
            status, 200,
            "case {case:?}: describe after the span expected 200, got {status} with {body}"
        );
        assert_eq!(
            body["Dashboard"]["Version"]["Status"],
            json!("CREATION_SUCCESSFUL"),
            "case {case:?}: a settled version reports CREATION_SUCCESSFUL: {body}"
        );

        // A second create under the same identity is a conflict, whatever it submits.
        let (status, body) = create_dashboard(&router, row.account, row.dashboard_id, &row.body)
            .await;
        assert_eq!(
            status, 409,
            "case {case:?}: re-creating the same dashboard expected 409, got {status} with \
             {body}"
        );
        assert_eq!(
            error_code(&body),
            "ResourceExistsException",
            "case {case:?}: an id the account already holds is a ResourceExistsException: \
             {body}"
        );
        assert_eq!(
            body["Message"],
            json!(format!(
                "Dashboard {} already exists",
                dashboard_arn(row.account, row.dashboard_id)
            )),
            "case {case:?}: the conflict must name the dashboard by its ARN: {body}"
        );

        // An account that created nothing holds no dashboard under that id.
        let (status, body) =
            describe_dashboard(&router, EMPTY_ACCOUNT, row.dashboard_id, "").await;
        assert_eq!(
            status, 404,
            "case {case:?}: an account that created no dashboard has none to describe, got \
             {status} with {body}"
        );
        assert_eq!(
            body["Message"],
            json!(format!(
                "Dashboard {} is not found",
                dashboard_arn(EMPTY_ACCOUNT, row.dashboard_id)
            )),
            "case {case:?}: the miss must name the dashboard by its ARN: {body}"
        );
    }
}

#[tokio::test]
async fn a_create_that_names_neither_contents_nor_a_source_is_refused_and_stores_nothing() {
    let (router, _engine) = emulator();

    // The model documents the rule on both members: either a `SourceEntity` or a
    // `Definition` must be provided for the request to be valid
    // (`smithy_query(query="doc",shape="CreateDashboardRequest",member="Definition")`). The
    // rows differ in what else the request carries, so what is refused is the absence of
    // both contents rather than an otherwise thin request.
    let rows: [(&str, &str, Value); 2] = [
        (
            "only the required Name",
            "contents-less-dashboard",
            json!({ "Name": "No contents" }),
        ),
        (
            "every optional member but the contents",
            "contents-less-dashboard-2",
            json!({
                "Name": "No contents either",
                "VersionDescription": "nothing to publish",
                "Tags": [{ "Key": "team", "Value": "finance" }],
            }),
        ),
    ];

    for (case, dashboard_id, body) in rows {
        let (status, refusal) = create_dashboard(&router, ACCOUNT, dashboard_id, &body).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400, got {status} with {refusal}"
        );
        assert_eq!(
            error_code(&refusal),
            "InvalidParameterValueException",
            "case {case:?}: expected InvalidParameterValueException, got {refusal}"
        );
        assert_eq!(
            refusal["Message"],
            json!(
                "Either a SourceEntity or a Definition must be provided in order for the \
                 request to be valid."
            ),
            "case {case:?}: the refusal must state the rule it enforced: {refusal}"
        );

        // The refusal stored nothing: the dashboard the refused create named does not exist.
        let (status, refusal) = describe_dashboard(&router, ACCOUNT, dashboard_id, "").await;
        assert_eq!(
            status, 404,
            "case {case:?}: the refused dashboard must not exist, got {status} with {refusal}"
        );
    }
}

#[tokio::test]
async fn describe_dashboard_selects_the_version_the_request_names() {
    let (router, _engine) = emulator();
    let dashboard_id = "versioned-dashboard";
    let (status, body) = create_dashboard(
        &router,
        ACCOUNT,
        dashboard_id,
        &json!({
            "Name": "Versioned",
            "Definition": {
                "DataSetIdentifierDeclarations": [
                    { "Identifier": "orders", "DataSetArn": data_set_arn(ACCOUNT, "orders") },
                ],
                "Sheets": [{ "SheetId": "sheet-1", "Name": "Overview" }],
            },
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "the fixture create expected 200, got {status} with {body}"
    );

    // `VersionNumber` is a range 1.. member and `AliasName` admits `$LATEST` and
    // `$PUBLISHED` beside a minted name
    // (`smithy_query(query="operation",operation="DescribeDashboard")`), so 1 is the lowest
    // version a request can name and the only one this dashboard has; the next number past
    // it names none, and so does any alias, because the service mints none for a dashboard.
    for (case, query, expected_status) in [
        ("no-selector", "", 200u16),
        ("version-1", "?version-number=1", 200),
        ("version-2", "?version-number=2", 404),
        ("version-99", "?version-number=99", 404),
        ("alias-latest", "?alias-name=%24LATEST", 200),
        ("alias-published", "?alias-name=%24PUBLISHED", 200),
        ("alias-unminted", "?alias-name=prod", 404),
    ] {
        let (status, body) = describe_dashboard(&router, ACCOUNT, dashboard_id, query).await;
        assert_eq!(
            status, expected_status,
            "case {case:?}: expected {expected_status}, got {status} with {body}"
        );
        if status == 200 {
            assert_eq!(
                body["Dashboard"]["Version"]["VersionNumber"],
                json!(1),
                "case {case:?}: the dashboard's only version is 1: {body}"
            );
        } else {
            assert_eq!(
                error_code(&body),
                "ResourceNotFoundException",
                "case {case:?}: a selector naming no version is a miss: {body}"
            );
            assert!(
                body["Message"]
                    .as_str()
                    .is_some_and(|message| !message.is_empty()),
                "case {case:?}: a refusal must carry a message: {body}"
            );
        }
    }
}

#[tokio::test]
async fn dashboard_identity_is_the_account_and_the_dashboard_id() {
    let (router, _engine) = emulator();
    let shared_id = "shared-dashboard";

    for (case, account, name) in [
        ("first-account", ACCOUNT, "Owned by the first account"),
        ("second-account", OTHER_ACCOUNT, "Owned by the second account"),
    ] {
        let (status, body) = create_dashboard(
            &router,
            account,
            shared_id,
            &json!({
                "Name": name,
                "Definition": {
                    "DataSetIdentifierDeclarations": [
                        { "Identifier": "orders", "DataSetArn": data_set_arn(account, "orders") },
                    ],
                    "Sheets": [{ "SheetId": "sheet-1", "Name": "Overview" }],
                },
            }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: one dashboard id per account, so this create expected 200, got \
             {status} with {body}"
        );
        assert_eq!(
            body["Arn"],
            json!(dashboard_arn(account, shared_id)),
            "case {case:?}: the ARN must carry the owning account: {body}"
        );
    }

    // Each account's read reports its own dashboard, not the other account's.
    for (case, account, name) in [
        ("first-account", ACCOUNT, "Owned by the first account"),
        ("second-account", OTHER_ACCOUNT, "Owned by the second account"),
    ] {
        let (status, body) = describe_dashboard(&router, account, shared_id, "").await;
        assert_eq!(
            status, 200,
            "case {case:?}: describe expected 200, got {status} with {body}"
        );
        assert_eq!(
            body["Dashboard"]["Name"],
            json!(name),
            "case {case:?}: describe must report that account's own dashboard: {body}"
        );
    }
}

#[tokio::test]
async fn a_dashboard_reports_the_data_set_its_definition_declares() {
    let (router, _engine) = emulator();

    // The data set the definition declares is one this emulator really holds: it is
    // created through QuickSight's own data-source and data-set creates first, and the ARN
    // the dashboard declares is the ARN that create reported.
    let (status, body) = call(
        &router,
        "POST",
        &format!("/accounts/{ACCOUNT}/data-sources"),
        Some(&json!({
            "DataSourceId": "warehouse",
            "Name": "warehouse",
            "Type": "ATHENA",
        })),
    )
    .await;
    assert_eq!(
        status, 202,
        "the fixture data source create expected 202, got {status} with {body}"
    );
    let source_arn = body["Arn"]
        .as_str()
        .unwrap_or_else(|| panic!("the fixture data source create reported no Arn: {body}"))
        .to_string();

    let (status, body) = call(
        &router,
        "POST",
        &format!("/accounts/{ACCOUNT}/data-sets"),
        Some(&json!({
            "DataSetId": "orders",
            "Name": "orders",
            "ImportMode": "DIRECT_QUERY",
            "PhysicalTableMap": {
                "orders-table": {
                    "RelationalTable": {
                        "DataSourceArn": source_arn,
                        "Schema": "public",
                        "Name": "orders",
                        "InputColumns": [{ "Name": "order_id", "Type": "INTEGER" }],
                    }
                }
            },
        })),
    )
    .await;
    assert_eq!(
        status, 200,
        "the fixture data set create expected 200, got {status} with {body}"
    );
    let declared_arn = body["Arn"]
        .as_str()
        .unwrap_or_else(|| panic!("the fixture data set create reported no Arn: {body}"))
        .to_string();

    let dashboard_id = "backed-dashboard";
    let (status, body) = create_dashboard(
        &router,
        ACCOUNT,
        dashboard_id,
        &json!({
            "Name": "Backed by a real data set",
            "Definition": {
                "DataSetIdentifierDeclarations": [
                    { "Identifier": "orders", "DataSetArn": declared_arn },
                ],
                "Sheets": [{ "SheetId": "sheet-1", "Name": "Orders" }],
            },
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "the dashboard create expected 200, got {status} with {body}"
    );

    let (status, body) = describe_dashboard(&router, ACCOUNT, dashboard_id, "").await;
    assert_eq!(
        status, 200,
        "the dashboard describe expected 200, got {status} with {body}"
    );
    assert_eq!(
        body["Dashboard"]["Version"]["DataSetArns"],
        json!([declared_arn]),
        "the version must report the data set its definition declares: {body}"
    );

    // The data set that ARN names is one the owning service reports from its own read.
    let (status, data_set) = call(
        &router,
        "GET",
        &format!("/accounts/{ACCOUNT}/data-sets/orders"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "the declared data set must exist, got {status} with {data_set}"
    );
    assert_eq!(
        data_set["DataSet"]["Arn"],
        json!(declared_arn),
        "the declared ARN must be the data set's own: {data_set}"
    );
}
