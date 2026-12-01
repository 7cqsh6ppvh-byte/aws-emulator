// SPDX-License-Identifier: CC0-1.0

//! End-to-end suite for `AnalyzeAccess`: the EFFECTIVE access a principal has on a
//! resource, and the records that contributed to it.
//!
//! Every call goes over the wire the way an SDK client does — a `restJson1` `POST` of a
//! JSON body through the router that claims `lakeformation`, with Glue mounted beside it
//! over the same engine — so an answer can only be what the handler computed from the
//! shared store.
//!
//! Four rules are pinned here, each over a TABLE of inputs rather than one request:
//!
//! * `AuthorizedActions` is the union of what the records the principal holds hand it, in
//!   the order the `Permission` enum declares its values, with one `ContributingGrants`
//!   entry per record naming the principal it was granted to, the resource it was granted
//!   on and how it applies;
//! * `SelectActionDetails` reports the narrowing those records carry — the columns a
//!   column-level grant or a data cells filter admits, and the rows a filter admits — and
//!   is reported only where the access IS limited;
//! * what the session's IAM role holds (`Groups`) counts unless the catalog's IdP settings
//!   exclude it;
//! * a request naming a principal, a resource or a Data Catalog entity the service cannot
//!   resolve is refused, with the error class and the sentence that class carries.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The one copy of the harness every Lake Formation suite shares: the Glue+LakeFormation
// emulator, the Glue catalog writers and the `restJson1` wire path.
use crate::glue_catalog::{
    account_catalog, create_table_with_input, emulator_with_catalog, error_code,
    invalid_arn_message, lake_formation as call, revoke_default_database_grant,
    revoke_table_default_grants,
};

/// One expected contribution: the principal the record was granted to, how it applies, the
/// `Resource` member it is held on, the actions it hands over and the condition it is
/// scoped by.
type Contribution = (String, String, String, Vec<String>, Option<String>);

/// One row of the `SelectActionDetails` table: the columns the principal may read, the one
/// row predicate that applies to its access, and the per-column predicates.
type SelectDetails = (Vec<String>, Option<String>, Vec<(String, String)>);

/// One expected contribution as a row names it, borrowed from the row's own values.
type ExpectedContribution<'a> = (&'a str, &'a str, &'a str, Vec<&'a str>, Option<&'a str>);

/// How `AccessContribution$IssuingSource` words a permission a grant record hands over:
/// "How the permission applies to the principal, for example `Explicitly Granted` or `Data
/// Lake Administrator`" (`AccessContribution$IssuingSource`).
const EXPLICITLY_GRANTED: &str = "Explicitly Granted";

/// How it words the access a Data Catalog's administrators hold with no grant behind it.
const DATA_LAKE_ADMINISTRATOR: &str = "Data Lake Administrator";

/// The group that stands for every principal IAM itself allows, spelled as Lake Formation
/// spells it on the wire.
const IAM_ALLOWED_PRINCIPALS: &str = "IAM_ALLOWED_PRINCIPALS";

/// An IAM role ARN in the emulator's account.
fn role(name: &str) -> String {
    format!("arn:aws:iam::{}:role/{name}", account_catalog())
}

/// A `DataLakePrincipal` naming `identifier`.
fn principal(identifier: &str) -> Value {
    json!({ "DataLakePrincipalIdentifier": identifier })
}

/// The `sales` database with its `orders` and `returns` tables, with every grant their
/// creation made revoked — this suite measures the grants its own rows make, and those
/// creation-time grants are the `creator_table_grants.rs` and `table_default_grants.rs`
/// suites' own.
async fn seeded() -> MultiServiceRouter {
    let router = emulator_with_catalog(&[("sales", &["orders", "returns"])]).await;
    for table in ["orders", "returns"] {
        revoke_table_default_grants(&router, "sales", table).await;
    }
    revoke_default_database_grant(&router, "sales").await;
    router
}

/// `PutDataLakeSettings` for the account's own catalog, asserting it was accepted.
async fn put_settings(router: &MultiServiceRouter, case: &str, settings: &Value) {
    let (status, payload) =
        call(router, "PutDataLakeSettings", &json!({ "DataLakeSettings": settings })).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected PutDataLakeSettings 200, got {status} {payload:?}"
    );
}

/// `GrantPermissions`, asserting it was accepted.
async fn grant(
    router: &MultiServiceRouter,
    case: &str,
    grantee: &str,
    resource: &Value,
    permissions: &[&str],
    condition: Option<&str>,
) {
    let mut body = json!({
        "Principal": principal(grantee),
        "Resource": resource,
        "Permissions": permissions,
    });
    if let Some(expression) = condition {
        body["Condition"] = json!({ "Expression": expression });
    }
    let (status, payload) = call(router, "GrantPermissions", &body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected GrantPermissions 200 for {body:?}, got {status} {payload:?}"
    );
}

/// `AnalyzeAccess`' `AccessDecision`, asserting it answered 200 and carried the member.
async fn analyze(
    router: &MultiServiceRouter,
    case: &str,
    analyzed: &str,
    resource: &Value,
    groups: Option<&[&str]>,
) -> Value {
    let mut body = json!({ "Principal": principal(analyzed), "Resource": resource });
    if let Some(groups) = groups {
        body["Groups"] = json!(groups);
    }
    let (status, payload) = call(router, "AnalyzeAccess", &body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected AnalyzeAccess 200, got {status} {payload:?}"
    );
    let decision = payload.get("AccessDecision").cloned().unwrap_or_else(|| {
        panic!("case {case:?}: expected an AccessDecision, got {payload:?}")
    });
    assert_eq!(
        decision
            .get("Principal")
            .and_then(|principal| principal.get("DataLakePrincipalIdentifier"))
            .and_then(Value::as_str),
        Some(analyzed),
        "case {case:?}: expected the decision to be about {analyzed:?}, got {decision:?}"
    );
    // Nothing attaches a row-level security policy to a principal, so the member is the
    // empty list a client can iterate rather than absent.
    assert_eq!(
        decision.get("ContributingRLSPolicies"),
        Some(&json!([])),
        "case {case:?}: expected no contributing RLS policy, got {decision:?}"
    );
    decision
}

/// The string list `member` of `value`, empty when the member carries none.
fn strings(value: &Value, member: &str) -> Vec<String> {
    value
        .get(member)
        .and_then(Value::as_array)
        .map(|values| {
            values
                .iter()
                .map(|value| value.as_str().unwrap_or_default().to_string())
                .collect()
        })
        .unwrap_or_default()
}

/// The decision's `AuthorizedActions`, in the order it reported them.
fn authorized_actions(decision: &Value) -> Vec<String> {
    strings(decision, "AuthorizedActions")
}

/// The decision's contributions, sorted so a comparison does not depend on the order the
/// service enumerated them in.
fn contributions(decision: &Value) -> Vec<Contribution> {
    let mut reported: Vec<Contribution> = decision
        .get("ContributingGrants")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|entry| {
            let resource = entry
                .get("Resource")
                .and_then(Value::as_object)
                .map(|members| members.keys().cloned().collect::<Vec<String>>())
                .unwrap_or_default()
                .join("+");
            (
                entry
                    .get("Principal")
                    .and_then(|principal| principal.get("DataLakePrincipalIdentifier"))
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                entry
                    .get("IssuingSource")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                resource,
                strings(entry, "Actions"),
                entry
                    .get("Condition")
                    .and_then(|condition| condition.get("Expression"))
                    .and_then(Value::as_str)
                    .map(ToString::to_string),
            )
        })
        .collect();
    reported.sort();
    reported
}

/// The expected contributions of a row, sorted the same way.
fn expected_contributions(expected: &[ExpectedContribution<'_>]) -> Vec<Contribution> {
    let mut expected: Vec<Contribution> = expected
        .iter()
        .map(|(principal, source, resource, actions, condition)| {
            (
                (*principal).to_string(),
                (*source).to_string(),
                (*resource).to_string(),
                actions.iter().map(|action| (*action).to_string()).collect(),
                condition.map(ToString::to_string),
            )
        })
        .collect();
    expected.sort();
    expected
}

/// The decision's `SelectActionDetails`, with every list sorted so a comparison does not
/// depend on the order the service enumerated them in.
fn select_details(decision: &Value) -> Option<SelectDetails> {
    let details = decision.get("SelectActionDetails")?;
    let mut columns = strings(details, "AuthorizedColumns");
    columns.sort();
    let row_filter = details
        .get("RowFilter")
        .and_then(|filter| filter.get("FilterExpression"))
        .and_then(Value::as_str)
        .map(ToString::to_string);
    let mut cells: Vec<(String, String)> = details
        .get("CellFilters")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|cell| {
            (
                cell.get("ColumnName")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                cell.get("RowFilterExpression")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
            )
        })
        .collect();
    cells.sort();
    Some((columns, row_filter, cells))
}

#[tokio::test]
async fn authorized_actions_are_the_union_of_what_the_records_hand_the_principal() {
    // RULE: the access a principal has on a resource is what the records the store holds
    // hand it — its own grants, the grants of the groups it belongs to, and the implicit
    // access of a catalog's administrators — reported as the union of their permissions in
    // the order the `Permission` enum declares its values, with one contribution per
    // record.
    //
    // Rows differ along what the rule generalises over: the kind of resource analysed, how
    // many records contribute and at which scopes, whether the record is held in the
    // principal's own name or by a group, whether it comes from a grant or from
    // administration, whether it is scoped by a condition, and whether anything contributes
    // at all.
    let account = account_catalog();
    let on_orders = json!({ "Table": { "DatabaseName": "sales", "Name": "orders" } });
    let on_sales = json!({ "Database": { "Name": "sales" } });
    let analyst = role("analyst");
    let auditor = role("auditor");
    let administrator = role("lake-admin");

    let cases = vec![
        (
            "nothing granted at all",
            None,
            Vec::new(),
            analyst.as_str(),
            on_orders.clone(),
            Vec::new(),
            Vec::new(),
        ),
        (
            "SELECT on a table, which is held at column scope",
            None,
            vec![(analyst.as_str(), on_orders.clone(), vec!["SELECT"], None)],
            analyst.as_str(),
            on_orders.clone(),
            vec!["SELECT"],
            vec![(
                analyst.as_str(),
                EXPLICITLY_GRANTED,
                "TableWithColumns",
                vec!["SELECT"],
                None,
            )],
        ),
        (
            "two permissions on a table, which land at two scopes",
            None,
            vec![(
                analyst.as_str(),
                on_orders.clone(),
                vec!["SELECT", "DESCRIBE"],
                None,
            )],
            analyst.as_str(),
            on_orders.clone(),
            // The enum's own succession: SELECT before DESCRIBE.
            vec!["SELECT", "DESCRIBE"],
            vec![
                (
                    analyst.as_str(),
                    EXPLICITLY_GRANTED,
                    "Table",
                    vec!["DESCRIBE"],
                    None,
                ),
                (
                    analyst.as_str(),
                    EXPLICITLY_GRANTED,
                    "TableWithColumns",
                    vec!["SELECT"],
                    None,
                ),
            ],
        ),
        (
            "a database grant",
            None,
            vec![(
                analyst.as_str(),
                on_sales.clone(),
                vec!["CREATE_TABLE", "DESCRIBE"],
                None,
            )],
            analyst.as_str(),
            on_sales.clone(),
            vec!["DESCRIBE", "CREATE_TABLE"],
            vec![(
                analyst.as_str(),
                EXPLICITLY_GRANTED,
                "Database",
                vec!["DESCRIBE", "CREATE_TABLE"],
                None,
            )],
        ),
        (
            "a catalog grant",
            None,
            vec![(
                analyst.as_str(),
                json!({ "Catalog": {} }),
                vec!["CREATE_DATABASE"],
                None,
            )],
            analyst.as_str(),
            json!({ "Catalog": {} }),
            vec!["CREATE_DATABASE"],
            vec![(
                analyst.as_str(),
                EXPLICITLY_GRANTED,
                "Catalog",
                vec!["CREATE_DATABASE"],
                None,
            )],
        ),
        (
            "an LF-tag grant",
            None,
            vec![(
                analyst.as_str(),
                json!({ "LFTag": { "TagKey": "department", "TagValues": ["sales"] } }),
                vec!["ASSOCIATE", "DESCRIBE"],
                None,
            )],
            analyst.as_str(),
            json!({ "LFTag": { "TagKey": "department", "TagValues": ["sales"] } }),
            vec!["DESCRIBE", "ASSOCIATE"],
            vec![(
                analyst.as_str(),
                EXPLICITLY_GRANTED,
                "LFTag",
                vec!["DESCRIBE", "ASSOCIATE"],
                None,
            )],
        ),
        (
            // "A wildcard object representing every table under a database", so the grant
            // is held on the analysed table too.
            "a table-wildcard grant reaches one table of the database",
            None,
            vec![(
                analyst.as_str(),
                json!({ "Table": { "DatabaseName": "sales", "TableWildcard": {} } }),
                vec!["DESCRIBE"],
                None,
            )],
            analyst.as_str(),
            on_orders.clone(),
            vec!["DESCRIBE"],
            vec![(
                analyst.as_str(),
                EXPLICITLY_GRANTED,
                "Table",
                vec!["DESCRIBE"],
                None,
            )],
        ),
        (
            "what the group an IAM principal belongs to holds",
            None,
            vec![(
                IAM_ALLOWED_PRINCIPALS,
                on_sales.clone(),
                vec!["ALL"],
                None,
            )],
            analyst.as_str(),
            on_sales.clone(),
            vec!["ALL"],
            vec![(
                IAM_ALLOWED_PRINCIPALS,
                EXPLICITLY_GRANTED,
                "Database",
                vec!["ALL"],
                None,
            )],
        ),
        (
            "its own grant beside the group's",
            None,
            vec![
                (analyst.as_str(), on_sales.clone(), vec!["DESCRIBE"], None),
                (IAM_ALLOWED_PRINCIPALS, on_sales.clone(), vec!["ALL"], None),
            ],
            analyst.as_str(),
            on_sales.clone(),
            vec!["ALL", "DESCRIBE"],
            vec![
                (
                    analyst.as_str(),
                    EXPLICITLY_GRANTED,
                    "Database",
                    vec!["DESCRIBE"],
                    None,
                ),
                (
                    IAM_ALLOWED_PRINCIPALS,
                    EXPLICITLY_GRANTED,
                    "Database",
                    vec!["ALL"],
                    None,
                ),
            ],
        ),
        (
            "a grant scoped by a condition reports the condition",
            None,
            vec![(
                analyst.as_str(),
                on_sales.clone(),
                vec!["DESCRIBE"],
                Some("lftag:department = 'sales'"),
            )],
            analyst.as_str(),
            on_sales.clone(),
            vec!["DESCRIBE"],
            vec![(
                analyst.as_str(),
                EXPLICITLY_GRANTED,
                "Database",
                vec!["DESCRIBE"],
                Some("lftag:department = 'sales'"),
            )],
        ),
        (
            "another principal's grant contributes nothing",
            None,
            vec![(auditor.as_str(), on_orders.clone(), vec!["SELECT"], None)],
            analyst.as_str(),
            on_orders.clone(),
            Vec::new(),
            Vec::new(),
        ),
        (
            "a grant on another table of the same database contributes nothing",
            None,
            vec![(
                analyst.as_str(),
                json!({ "Table": { "DatabaseName": "sales", "Name": "returns" } }),
                vec!["SELECT"],
                None,
            )],
            analyst.as_str(),
            on_orders.clone(),
            Vec::new(),
            Vec::new(),
        ),
        (
            // An administrator holds every permission the kind of resource can hold, with
            // no grant behind it.
            "a data lake administrator",
            Some(json!({ "DataLakeAdmins": [principal(&administrator)] })),
            Vec::new(),
            administrator.as_str(),
            on_orders.clone(),
            vec![
                "ALL", "SELECT", "ALTER", "DROP", "DELETE", "INSERT", "DESCRIBE",
            ],
            vec![(
                administrator.as_str(),
                DATA_LAKE_ADMINISTRATOR,
                "Table",
                vec!["ALL", "SELECT", "ALTER", "DROP", "DELETE", "INSERT", "DESCRIBE"],
                None,
            )],
        ),
        (
            "a read-only administrator of the catalog, analysed on a database",
            Some(json!({ "ReadOnlyAdmins": [principal(&administrator)] })),
            Vec::new(),
            administrator.as_str(),
            on_sales.clone(),
            vec!["ALL", "ALTER", "DROP", "DESCRIBE", "CREATE_TABLE"],
            vec![(
                administrator.as_str(),
                DATA_LAKE_ADMINISTRATOR,
                "Database",
                vec!["ALL", "ALTER", "DROP", "DESCRIBE", "CREATE_TABLE"],
                None,
            )],
        ),
        (
            "a data cells filter grant on the table it narrows",
            None,
            vec![(
                analyst.as_str(),
                json!({
                    "DataCellsFilter": {
                        "TableCatalogId": account.as_str(),
                        "DatabaseName": "sales",
                        "TableName": "orders",
                        "Name": "east",
                    },
                }),
                vec!["SELECT"],
                None,
            )],
            analyst.as_str(),
            on_orders.clone(),
            vec!["SELECT"],
            vec![(
                analyst.as_str(),
                EXPLICITLY_GRANTED,
                "DataCellsFilter",
                vec!["SELECT"],
                None,
            )],
        ),
    ];

    for (case, settings, grants, analyzed, resource, expected_actions, expected) in &cases {
        // A fresh emulator per row, so the answer can only be about this row's own writes.
        let router = seeded().await;
        if let Some(settings) = settings {
            put_settings(&router, case, settings).await;
        }
        for (grantee, granted_on, permissions, condition) in grants {
            grant(&router, case, grantee, granted_on, permissions, *condition).await;
        }

        let decision = analyze(&router, case, analyzed, resource, None).await;
        let actions = authorized_actions(&decision);
        let expected_actions: Vec<String> = expected_actions
            .iter()
            .map(|action| (*action).to_string())
            .collect();
        assert_eq!(
            actions, expected_actions,
            "case {case:?}: expected AuthorizedActions {expected_actions:?}, got {actions:?} \
             in {decision:?}"
        );
        let reported = contributions(&decision);
        let expected = expected_contributions(expected);
        assert_eq!(
            reported, expected,
            "case {case:?}: expected the contributions {expected:?}, got {reported:?}"
        );

        // A report must not change what a later caller sees: the same analysis answers the
        // same decision.
        let again = analyze(&router, case, analyzed, resource, None).await;
        assert_eq!(
            again, decision,
            "case {case:?}: a report must not change state — expected {decision:?}, got \
             {again:?}"
        );
    }
}

#[tokio::test]
async fn select_action_details_report_the_narrowing_the_records_carry() {
    // RULE: a record that hands a principal `SELECT` on part of a table narrows the access
    // to the columns it admits and the rows its filter admits, and the answer reports that
    // narrowing only where the access IS limited — one `RowFilter` when a single predicate
    // applies to the access, `CellFilters` when different predicates apply to different
    // columns.
    //
    // Rows differ along what the rule generalises over: how the columns are named (a list,
    // a wildcard, a wildcard with exclusions), whether the catalog records the table's
    // columns at all, how many records contribute, whether their predicates agree, and
    // whether anything limits the access.
    let account = account_catalog();
    let on_orders = json!({ "Table": { "DatabaseName": "sales", "Name": "orders" } });
    let analyst = role("analyst");
    let columns = json!([
        { "Name": "order_id", "Type": "string" },
        { "Name": "customer", "Type": "string" },
        { "Name": "ssn", "Type": "string" },
    ]);

    // Each row's filters are named as (the filter's name, its columns member, its row
    // filter), which the rows below carry inline.
    let cases = vec![
        (
            "a column list limits the columns and nothing else",
            true,
            Vec::new(),
            vec![(
                json!({
                    "TableWithColumns": {
                        "DatabaseName": "sales",
                        "Name": "orders",
                        "ColumnNames": ["order_id", "customer"],
                    },
                }),
                vec!["SELECT"],
            )],
            Some((
                vec!["customer".to_string(), "order_id".to_string()],
                None,
                Vec::new(),
            )),
        ),
        (
            "an exclusion resolves against the columns the catalog records",
            true,
            Vec::new(),
            vec![(
                json!({
                    "TableWithColumns": {
                        "DatabaseName": "sales",
                        "Name": "orders",
                        "ColumnWildcard": { "ExcludedColumnNames": ["ssn"] },
                    },
                }),
                vec!["SELECT"],
            )],
            Some((
                vec!["customer".to_string(), "order_id".to_string()],
                None,
                Vec::new(),
            )),
        ),
        (
            // Nothing in either store says what the columns of a table stored with no
            // column list are, so no column limit is reported for one.
            "an exclusion on a table the catalog records no columns for",
            false,
            Vec::new(),
            vec![(
                json!({
                    "TableWithColumns": {
                        "DatabaseName": "sales",
                        "Name": "orders",
                        "ColumnWildcard": { "ExcludedColumnNames": ["ssn"] },
                    },
                }),
                vec!["SELECT"],
            )],
            None,
        ),
        (
            "a grant on the table itself limits nothing",
            true,
            Vec::new(),
            vec![(on_orders.clone(), vec!["SELECT"])],
            None,
        ),
        (
            "a data cells filter over every column limits the rows",
            true,
            vec![(
                "east",
                json!({ "ColumnWildcard": {} }),
                json!({ "FilterExpression": "region = 'east'" }),
            )],
            vec![(
                json!({
                    "DataCellsFilter": {
                        "TableCatalogId": account.as_str(),
                        "DatabaseName": "sales",
                        "TableName": "orders",
                        "Name": "east",
                    },
                }),
                vec!["SELECT"],
            )],
            Some((
                Vec::new(),
                Some("region = 'east'".to_string()),
                Vec::new(),
            )),
        ),
        (
            "a data cells filter limits both the columns and the rows",
            true,
            vec![(
                "east",
                json!({ "ColumnNames": ["order_id"] }),
                json!({ "FilterExpression": "region = 'east'" }),
            )],
            vec![(
                json!({
                    "DataCellsFilter": {
                        "TableCatalogId": account.as_str(),
                        "DatabaseName": "sales",
                        "TableName": "orders",
                        "Name": "east",
                    },
                }),
                vec!["SELECT"],
            )],
            Some((
                vec!["order_id".to_string()],
                Some("region = 'east'".to_string()),
                Vec::new(),
            )),
        ),
        (
            // "The row filter that applies to each column. Present only when different row
            // filters apply to different columns."
            "two filters whose predicates differ are reported per column",
            true,
            vec![
                (
                    "east",
                    json!({ "ColumnNames": ["order_id"] }),
                    json!({ "FilterExpression": "region = 'east'" }),
                ),
                (
                    "west",
                    json!({ "ColumnNames": ["customer"] }),
                    json!({ "FilterExpression": "region = 'west'" }),
                ),
            ],
            vec![
                (
                    json!({
                        "DataCellsFilter": {
                            "TableCatalogId": account.as_str(),
                            "DatabaseName": "sales",
                            "TableName": "orders",
                            "Name": "east",
                        },
                    }),
                    vec!["SELECT"],
                ),
                (
                    json!({
                        "DataCellsFilter": {
                            "TableCatalogId": account.as_str(),
                            "DatabaseName": "sales",
                            "TableName": "orders",
                            "Name": "west",
                        },
                    }),
                    vec!["SELECT"],
                ),
            ],
            Some((
                vec!["customer".to_string(), "order_id".to_string()],
                None,
                vec![
                    ("customer".to_string(), "region = 'west'".to_string()),
                    ("order_id".to_string(), "region = 'east'".to_string()),
                ],
            )),
        ),
        (
            // A filter that admits every row is no restriction, so an access that carries
            // only that one is not limited to some rows.
            "a filter that admits every row limits only the columns",
            true,
            vec![(
                "all-rows",
                json!({ "ColumnNames": ["order_id"] }),
                json!({ "AllRowsWildcard": {} }),
            )],
            vec![(
                json!({
                    "DataCellsFilter": {
                        "TableCatalogId": account.as_str(),
                        "DatabaseName": "sales",
                        "TableName": "orders",
                        "Name": "all-rows",
                    },
                }),
                vec!["SELECT"],
            )],
            Some((vec!["order_id".to_string()], None, Vec::new())),
        ),
        (
            // A grant that carries no SELECT at all has no SELECT access to detail.
            "a grant that carries no SELECT",
            true,
            Vec::new(),
            vec![(on_orders.clone(), vec!["DESCRIBE"])],
            None,
        ),
    ];

    for (case, with_columns, filters, grants, expected) in &cases {
        // A fresh emulator per row, with the `orders` table created either carrying the
        // three columns above or carrying no column list at all.
        let router = emulator_with_catalog(&[("sales", &[])]).await;
        let mut table_input = json!({ "Name": "orders" });
        if *with_columns {
            table_input["StorageDescriptor"] = json!({ "Columns": columns.clone() });
        }
        create_table_with_input(&router, "sales", &table_input).await;
        revoke_table_default_grants(&router, "sales", "orders").await;
        revoke_default_database_grant(&router, "sales").await;

        for (name, columns_member, row_filter) in filters {
            let mut table_data = json!({
                "TableCatalogId": account.as_str(),
                "DatabaseName": "sales",
                "TableName": "orders",
                "Name": name,
                "RowFilter": row_filter,
            });
            if let Some(members) = columns_member.as_object() {
                for (member, value) in members {
                    table_data[member] = value.clone();
                }
            }
            let (status, payload) = call(
                &router,
                "CreateDataCellsFilter",
                &json!({ "TableData": table_data }),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected CreateDataCellsFilter 200 for {table_data:?}, got \
                 {status} {payload:?}"
            );
        }
        for (resource, permissions) in grants {
            grant(&router, case, &analyst, resource, permissions, None).await;
        }

        let decision = analyze(&router, case, &analyst, &on_orders, None).await;
        let details = select_details(&decision);
        assert_eq!(
            &details, expected,
            "case {case:?}: expected SelectActionDetails {expected:?}, got {details:?} in \
             {decision:?}"
        );
    }
}

#[tokio::test]
async fn what_the_sessions_iam_role_holds_counts_unless_the_idp_settings_exclude_it() {
    // RULE: `Groups` names "the Amazon Resource Name (ARN) of the Identity and Access
    // Management (IAM) role that [an IAM Identity Center principal's] session uses", and
    // the catalog's IdP settings decide whether that role's permissions are weighed:
    // `UseIAMRoleGrants` `true` (the default, and what a catalog with no stored IdP settings
    // is under) "combines applicable permissions for the session's IAM role with permissions
    // applicable to the propagated identity", `false` "excludes the IAM role permissions".
    // A field the write omits keeps its stored value.
    //
    // The steps walk one catalog's settings through those values, with the analysis read
    // after each.
    let session_role = role("identity-center-session");
    let identity = "arn:aws:identitystore:::user/94481148-1a2b-4c3d-9e8f-abcdefabcdef";
    let on_orders = json!({ "Table": { "DatabaseName": "sales", "Name": "orders" } });

    let steps: Vec<(&str, Option<Value>, Vec<&str>)> = vec![
        ("before any settings are written", None, vec!["SELECT"]),
        (
            "the IAM role grants turned off",
            Some(json!({ "IdpSettings": { "UseIAMRoleGrants": false } })),
            Vec::new(),
        ),
        (
            // The scope replaces the stored scope and the flag it does not name keeps its
            // stored value, so the role's grants stay excluded.
            "a write that names only the scope",
            Some(json!({ "IdpSettings": { "Scope": [principal("210987654321")] } })),
            Vec::new(),
        ),
        (
            "the IAM role grants turned on again",
            Some(json!({ "IdpSettings": { "UseIAMRoleGrants": true } })),
            vec!["SELECT"],
        ),
        (
            // A write that names no IdP settings at all preserves the stored ones.
            "a write that names no IdP settings",
            Some(json!({ "DataLakeAdmins": [] })),
            vec!["SELECT"],
        ),
    ];

    let router = seeded().await;
    grant(
        &router,
        "the session role's grant",
        &session_role,
        &on_orders,
        &["SELECT"],
        None,
    )
    .await;

    for (case, settings, expected) in &steps {
        if let Some(settings) = settings {
            put_settings(&router, case, settings).await;
        }
        let decision = analyze(
            &router,
            case,
            identity,
            &on_orders,
            Some(&[session_role.as_str()]),
        )
        .await;
        let actions = authorized_actions(&decision);
        let expected: Vec<String> = expected
            .iter()
            .map(|action| (*action).to_string())
            .collect();
        assert_eq!(
            actions, expected,
            "case {case:?}: expected AuthorizedActions {expected:?}, got {actions:?} in \
             {decision:?}"
        );

        // The identity itself holds nothing, so every action reported comes from the
        // session's role.
        let held_by: Vec<String> = contributions(&decision)
            .into_iter()
            .map(|(principal, _, _, _, _)| principal)
            .collect();
        let expected_holders: Vec<String> = if expected.is_empty() {
            Vec::new()
        } else {
            vec![session_role.clone()]
        };
        assert_eq!(
            held_by, expected_holders,
            "case {case:?}: expected the contributions to come from {expected_holders:?}, \
             got {held_by:?}"
        );
    }
}

#[tokio::test]
async fn a_request_naming_what_the_service_cannot_resolve_is_refused() {
    // RULE: `AnalyzeAccess` reads a principal exactly as a write path reads a grantee and a
    // resource exactly as a grant's, so a value that identifies no principal and a
    // `Resource` that names no resource are the modelled `InvalidInputException`, while a
    // Data Catalog entity the catalog does not hold is the modelled
    // `EntityNotFoundException` — "a specified entity does not exist".
    //
    // Rows differ along what the rule generalises over: which member carries the
    // unresolvable value, how it fails to name a principal, how a resource fails to name
    // one, and which kind of Data Catalog entity is missing.
    let analyst = role("analyst");
    let cases: Vec<(&str, Value, u16, &str, String)> = vec![
        (
            "a principal that is not an ARN",
            json!({ "Principal": principal("analyst"), "Resource": { "Catalog": {} } }),
            400,
            "InvalidInputException",
            invalid_arn_message("analyst"),
        ),
        (
            "a principal naming no identifier",
            json!({ "Principal": {}, "Resource": { "Catalog": {} } }),
            400,
            "InvalidInputException",
            "DataLakePrincipalIdentifier should not be null or empty".to_string(),
        ),
        (
            "a group entry that is not an ARN",
            json!({
                "Principal": principal(&analyst),
                "Groups": ["session-role"],
                "Resource": { "Catalog": {} },
            }),
            400,
            "InvalidInputException",
            invalid_arn_message("session-role"),
        ),
        (
            "a resource naming no resource type",
            json!({ "Principal": principal(&analyst), "Resource": {} }),
            400,
            "InvalidInputException",
            "Resource must name exactly one resource type, but none was provided".to_string(),
        ),
        (
            "a resource naming two resource types",
            json!({
                "Principal": principal(&analyst),
                "Resource": {
                    "Catalog": {},
                    "Database": { "Name": "sales" },
                },
            }),
            400,
            "InvalidInputException",
            "Resource must name exactly one resource type, but 2 were provided: Catalog, \
             Database"
                .to_string(),
        ),
        (
            "a database the Data Catalog does not hold",
            json!({
                "Principal": principal(&analyst),
                "Resource": { "Database": { "Name": "marketing" } },
            }),
            400,
            "EntityNotFoundException",
            "Database not found.".to_string(),
        ),
        (
            "a table the database does not hold",
            json!({
                "Principal": principal(&analyst),
                "Resource": { "Table": { "DatabaseName": "sales", "Name": "shipments" } },
            }),
            400,
            "EntityNotFoundException",
            "Table not found.".to_string(),
        ),
        (
            "a table named by both a name and the wildcard",
            json!({
                "Principal": principal(&analyst),
                "Resource": {
                    "Table": {
                        "DatabaseName": "sales",
                        "Name": "orders",
                        "TableWildcard": {},
                    },
                },
            }),
            400,
            "InvalidInputException",
            "Table name and table wildcard cannot both be present.".to_string(),
        ),
    ];

    let router = seeded().await;
    for (case, body, status_expected, code, message) in &cases {
        let (status, payload) = call(&router, "AnalyzeAccess", body).await;
        assert_eq!(
            status, *status_expected,
            "case {case:?}: expected {status_expected}, got {status} {payload:?}"
        );
        assert_eq!(
            error_code(&payload),
            *code,
            "case {case:?}: expected {code}, got {payload:?}"
        );
        assert_eq!(
            payload.get("Message").and_then(Value::as_str),
            Some(message.as_str()),
            "case {case:?}: expected the message {message:?}, got {payload:?}"
        );
    }
}
