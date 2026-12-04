// SPDX-License-Identifier: CC0-1.0

//! What a principal EFFECTIVELY holds on one resource, and what CONTRIBUTED to it.
//!
//! `AnalyzeAccess` "returns the effective access of a principal on a resource, and the Lake
//! Formation permissions and row-level security policies that contributed to it", so the
//! answer is COMPUTED from the records this store already holds rather than read out of a
//! store of its own: the explicit grants `GrantPermissions` wrote, the grants a Data Catalog
//! resource was created carrying ([`super::default_database_grants`] and
//! [`super::created_table_grants`]), and the implicit access a catalog's administrators hold
//! ([`super::is_data_lake_administrator`]).
//!
//! The same records a listing reports, read the same way: a grant is part of what the
//! principal holds when it is held by the principal itself or by a group it belongs to
//! ([`super::effective_principal_holds`]), and the resource relations are the ones
//! [`super::resource_filter_matches`] already fixes, widened by the one a grant's own table
//! WILDCARD fixes ([`grant_applies_to`]). Nothing here writes: an analysis is a report.
//!
//! The `SELECT` part of the answer is the narrowing the records themselves carry — the
//! columns a column-level grant admits and the rows a data cells filter admits — so
//! `SelectActionDetails` is reported only where a record LIMITS the access, exactly as its
//! members document ("Present only when access is limited to some columns" /
//! "… to some rows" / "… when different row filters apply to different columns").

use super::*;

use crate::ops::types::{AccessContribution, AccessDecision, CellFilter, SelectActionDetails};

/// `AccessContribution$IssuingSource` for a permission a grant record hands the principal:
/// "How the permission applies to the principal, for example `Explicitly Granted` or `Data
/// Lake Administrator`" (`smithy_query(query="shape",shape="AccessContribution")`) — the
/// first of the two sources the model names.
pub const EXPLICITLY_GRANTED: &str = "Explicitly Granted";

/// `AccessContribution$IssuingSource` for the access a Data Catalog's administrators hold
/// without any grant: the second source the model names.
pub const DATA_LAKE_ADMINISTRATOR: &str = "Data Lake Administrator";

/// The permission whose access this analysis reports the column and row narrowing of: a
/// value of the `Permission` enum (`crate::ops::types::PERMISSION_VALUES`), and the one
/// `AccessDecision$SelectActionDetails` is about.
pub const SELECT_PERMISSION: &str = "SELECT";

/// What one analysis is about, with the state that has to be read OUTSIDE this store's lock
/// already read.
///
/// The two renderings of what a Data Catalog resource was created carrying, and the columns
/// of the analysed table, come from GLUE's store, so a handler reads them before it locks
/// this one — the lock discipline every reader of both stores follows
/// ([`super::missing_grant_entity`]).
#[derive(Debug)]
pub struct AnalyzedAccessRequest {
    /// `AnalyzeAccess$Principal` — the principal whose access is analysed.
    pub principal: String,
    /// The identities whose grants count BESIDE the principal's own: "for an IAM Identity
    /// Center principal, the Amazon Resource Name (ARN) of the Identity and Access
    /// Management (IAM) role that its session uses" (`AnalyzeAccess$Groups`). Empty where
    /// the catalog's IdP settings exclude them ([`super::use_iam_role_grants`]).
    pub session_roles: Vec<String>,
    /// The Data Catalog the analysis is made in.
    pub catalog_id: String,
    /// The resource, validated and normalised ([`super::normalize_resource`]).
    pub resource: Resource,
    /// The grants the addressed resource was CREATED carrying, keyed by [`super::grant_key`]
    /// so a revoked one is recognised.
    pub created_grants: Vec<(String, PermissionGrant)>,
    /// The columns the Data Catalog holds for the analysed table, in the order it holds
    /// them; empty when the resource names no table or the catalog records no columns for
    /// it.
    pub table_columns: Vec<String>,
}

/// The access `request`'s principal holds, as `AnalyzeAccess` answers it.
///
/// `AuthorizedActions` is the union of what every contributing record hands the principal,
/// in the order the `Permission` enum declares its values
/// ([`super::reported_permissions`]) — the records were granted independently of each
/// other, so no one grant's order is the set's. One `ContributingGrants` entry per record,
/// naming the principal the record was granted to, the resource it was granted on and how it
/// applies; `ContributingRLSPolicies` is empty while nothing in this emulator attaches a
/// row-level security policy to a principal.
///
/// Reporting only: it derives a response from the store and writes nothing.
///
/// What bounds the walk: the three stores it reads, none of which a request can grow past
/// its ceiling — [`super::MAX_PERMISSION_GRANTS`] explicit records,
/// [`super::MAX_IMPLICIT_TABLE_GRANTS`] for the grants the addressed resource was created
/// carrying, and the Data Catalog's own per-catalog database ceiling behind the database
/// defaults — together with the columns the catalog holds for one table. Nothing here is
/// sized from the request: its own lists are modelled `len 1..1` (`Groups`) and
/// `len 0..50` (`ContextAttributes`).
pub fn analyzed_access(
    store: &ComAmazonawsLakeformationAwslakeformationState,
    request: &AnalyzedAccessRequest,
) -> AccessDecision {
    let holders: Vec<&str> = std::iter::once(request.principal.as_str())
        .chain(request.session_roles.iter().map(String::as_str))
        .collect();

    // Whether a record is part of what the analysed principal holds on the resource: the
    // catalog the analysis is made in, a holder the record's grantee covers, and a resource
    // the grant reaches.
    let selects = |grant: &PermissionGrant| {
        grant.catalog_id == request.catalog_id
            && holders
                .iter()
                .any(|holder| effective_principal_holds(holder, &grant.principal))
            && grant_applies_to(&request.resource, &grant.resource)
    };

    // The contributing records, keyed by the order a read reports them in
    // ([`super::reported_grant_order_key`]), so the contributions come in an order a caller
    // can predict from the values they carry. Keyed by the record's own identity, so two
    // records reported as one entry — the same grantee, resource and condition — contribute
    // once, carrying both their permission sets.
    let mut contributing: BTreeMap<String, PermissionGrant> = BTreeMap::new();
    for grant in store.permission_grants.values().filter(|grant| selects(grant)) {
        merge_reported_grant(&mut contributing, grant, None);
    }
    for (key, grant) in &request.created_grants {
        // A grant a revoke took away is gone: nothing was recorded for it, so this memory
        // of the revoke is what answers for it.
        if store.revoked_default_grants.contains(key) || !selects(grant) {
            continue;
        }
        merge_reported_grant(&mut contributing, grant, None);
    }

    let mut authorized: Vec<String> = Vec::new();
    let mut contributions: Vec<AccessContribution> = Vec::new();

    // An administrator of the catalog holds every permission its resources can hold, with no
    // grant behind it, so that access is its own contribution — narrowed to the permissions
    // the analysed kind of resource can hold ([`super::permissions_of_resource_kind`]).
    let mut administered = false;
    for holder in &holders {
        if !is_data_lake_administrator(store, &request.catalog_id, holder) {
            continue;
        }
        let Some(applicable) = permissions_of_resource_kind(&request.resource) else {
            continue;
        };
        let actions: Vec<String> = applicable
            .iter()
            .map(|permission| (*permission).to_string())
            .collect();
        merge_permissions(&mut authorized, &actions);
        contributions.push(AccessContribution {
            principal: Some(named_principal(holder)),
            resource: Some(request.resource.clone()),
            actions: Some(reported_permissions(&actions)),
            issuing_source: Some(DATA_LAKE_ADMINISTRATOR.to_string()),
            // The access is held by the administrator role itself, under no condition.
            condition: None,
        });
        administered = true;
    }

    for grant in contributing.values() {
        let actions = reported_permissions(&granted_actions(grant));
        merge_permissions(&mut authorized, &actions);
        contributions.push(AccessContribution {
            // "The principal that the permission was granted TO", which for a grant the
            // principal holds through a group is that group.
            principal: Some(named_principal(&grant.principal)),
            resource: Some(grant.resource.clone()),
            actions: Some(actions),
            issuing_source: Some(EXPLICITLY_GRANTED.to_string()),
            condition: grant
                .condition_expression
                .clone()
                .map(|expression| Condition {
                    expression: Some(expression),
                }),
        });
    }

    AccessDecision {
        principal: Some(named_principal(&request.principal)),
        authorized_actions: Some(reported_permissions(&authorized)),
        select_action_details: select_action_details(store, request, &contributing, administered),
        // A list rather than an absent member, for the same reason a listing that matches
        // nothing answers an empty list: neither list carries a length constraint, so "no
        // contribution" is a list of none a client can iterate.
        contributing_grants: Some(contributions),
        // Nothing in this emulator attaches a row-level security policy to a principal
        // (`AttachRLSPolicy` is unimplemented), so no policy filters these rows: the empty
        // list is what the store says, not a claim about a policy nothing holds.
        contributing_rls_policies: Some(Vec::new()),
    }
}

/// `identifier` as the wire shape every member of the answer names a principal by.
pub fn named_principal(identifier: &str) -> DataLakePrincipal {
    DataLakePrincipal {
        data_lake_principal_identifier: Some(identifier.to_string()),
    }
}

/// The permissions one record hands its holder: both of its sets as one, since a permission
/// held WITH the grant option is held.
pub fn granted_actions(grant: &PermissionGrant) -> Vec<String> {
    dedup_values(
        grant
            .permissions
            .iter()
            .chain(grant.permissions_with_grant_option.iter()),
    )
}

/// Whether a grant held on `granted` is part of the access a principal has on `analyzed`.
///
/// The relations a read of permissions already fixes ([`super::resource_filter_matches`])
/// — the resource itself, the column-scoped record of the same table ("call this operation
/// on the table, and the operation returns the table and the table w columns") and the data
/// cells filters on it ("show the cell filters on a table resource") — plus the one a
/// grant's own wildcard fixes: a grant on "a wildcard object representing every table under
/// a database" (`smithy_query(query="doc",shape="TableResource",member="TableWildcard")`) is
/// held on every table of that database, so it is part of the access on one of them.
pub fn grant_applies_to(analyzed: &Resource, granted: &Resource) -> bool {
    if resource_filter_matches(analyzed, granted, true) {
        return true;
    }
    let Some(table) = analyzed_table(analyzed) else {
        return false;
    };
    granted.table.as_ref().is_some_and(|wildcard| {
        wildcard.table_wildcard.is_some()
            && resource_catalog(wildcard.catalog_id.as_deref(), &table.catalog_id)
                == table.catalog_id
            && glue_state::fold_name(&wildcard.database_name) == table.database_name
    })
}

/// The Data Catalog table an analysed resource names: the one addressed by `Table` with a
/// name, or by `TableWithColumns`. `None` for every other resource — and for a
/// `TableWildcard`, which names every table of a database rather than one.
///
/// The names are the resource's own, which a handler has already normalised
/// ([`super::normalize_resource`]), so they are the ones the Data Catalog stores.
pub fn analyzed_table(resource: &Resource) -> Option<AnalyzedTable> {
    let (catalog_id, database_name, name) = if let Some(table) = &resource.table {
        let name = table.name.clone().filter(|name| !name.is_empty())?;
        (table.catalog_id.clone(), table.database_name.clone(), name)
    } else if let Some(table) = &resource.table_with_columns {
        (
            table.catalog_id.clone(),
            table.database_name.clone(),
            table.name.clone(),
        )
    } else {
        return None;
    };
    Some(AnalyzedTable {
        catalog_id: catalog_id.unwrap_or_default(),
        database_name,
        name,
    })
}

/// The Data Catalog table one analysis is about.
#[derive(Debug, Clone)]
pub struct AnalyzedTable {
    /// The catalog it belongs to.
    pub catalog_id: String,
    /// The database that holds it, as the catalog stores the name.
    pub database_name: String,
    /// Its own name, as the catalog stores it.
    pub name: String,
}

/// The columns the Data Catalog holds for the table an analysed resource names, in the order
/// the catalog holds them — empty when the resource names no table, the catalog does not
/// hold it, or it was stored with no column list at all.
///
/// The columns belong to GLUE, which owns the table definition, so they are read from its
/// store in the shared engine. Call this BEFORE locking this service's store: it takes
/// Glue's lock itself, and never holds the two at the same time.
pub fn catalog_table_columns<Eng: Send + Sync + 'static>(
    engine: &Eng,
    region: &str,
    resource: &Resource,
) -> Vec<String> {
    let Some(table) = analyzed_table(resource) else {
        return Vec::new();
    };
    let Some(catalog) = glue_state::service_state(engine) else {
        return Vec::new();
    };
    let catalog = catalog.lock();
    let Some(database) = catalog.database(region, &table.catalog_id, &table.database_name) else {
        return Vec::new();
    };
    let Some(stored) = database.tables.get(&glue_state::fold_name(&table.name)) else {
        return Vec::new();
    };
    stored
        .storage_descriptor
        .as_ref()
        .and_then(|descriptor| descriptor.columns.as_ref())
        .map(|columns| {
            columns
                .iter()
                .map(|column| column.name.clone())
                .collect::<Vec<String>>()
        })
        .unwrap_or_default()
}

/// What a column SELECTION admits of a table's columns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdmittedColumns {
    /// Every column of the table — a wildcard with nothing excluded.
    Every,
    /// Exactly these columns, in the order the selection names them.
    Named(Vec<String>),
    /// A selection the Data Catalog's own column list cannot name: an exclusion of a table
    /// it records no columns for.
    Unnameable,
}

/// The columns a `ColumnNames` / `ColumnWildcard` pair admits of `table_columns`.
///
/// The pair is the "exactly one of the two" choice both shapes that carry it state
/// ([`super::validate_column_choice`]): a list names the columns it admits, and a wildcard
/// admits every column the table has except the ones it excludes — which can be named only
/// where the Data Catalog records the table's columns, since the excluded names alone do not
/// say what is left.
pub fn admitted_columns(
    column_names: Option<&[String]>,
    column_wildcard: Option<&ColumnWildcard>,
    table_columns: &[String],
) -> AdmittedColumns {
    if let Some(named) = column_names {
        return AdmittedColumns::Named(named.to_vec());
    }
    let excluded = column_wildcard
        .and_then(|wildcard| wildcard.excluded_column_names.as_deref())
        .unwrap_or_default();
    if excluded.is_empty() {
        return AdmittedColumns::Every;
    }
    if table_columns.is_empty() {
        return AdmittedColumns::Unnameable;
    }
    AdmittedColumns::Named(
        table_columns
            .iter()
            .filter(|column| !excluded.iter().any(|name| name == *column))
            .cloned()
            .collect(),
    )
}

/// Whether a record hands its holder `SELECT` on what it is held on: the value itself, or
/// the `ALL` that is every permission on the resource.
fn carries_select(grant: &PermissionGrant) -> bool {
    grant
        .permissions
        .iter()
        .chain(grant.permissions_with_grant_option.iter())
        .any(|held| held == SELECT_PERMISSION || held == SUPER_PERMISSION)
}

/// Whether a record hands its holder `SELECT` over the WHOLE table — every column and every
/// row — so that nothing about the access is limited.
///
/// Two records do: one held on the table itself, and one held over every one of its columns
/// with none excluded, which is the column-scoped record a table grant is split into
/// ([`super::scoped_grant_records`]).
fn selects_whole_table(grant: &PermissionGrant) -> bool {
    if grant.resource.table.is_some() {
        return true;
    }
    grant.resource.table_with_columns.as_ref().is_some_and(|table| {
        admitted_columns(
            table.column_names.as_deref(),
            table.column_wildcard.as_ref(),
            &[],
        ) == AdmittedColumns::Every
    })
}

/// The row predicate a filter RESTRICTS rows with — `None` when it admits every row, which
/// is no restriction at all ([`super::selects_all_rows`]).
fn restricting_row_filter(row_filter: Option<&RowFilter>) -> Option<String> {
    let row_filter = row_filter?;
    if row_filter.all_rows_wildcard.is_some()
        || selects_all_rows(row_filter.filter_expression.as_deref())
    {
        return None;
    }
    row_filter.filter_expression.clone()
}

/// The data cells filters this store holds on `table`, keyed by the filter's own name.
///
/// The filter store is keyed by the names a create supplied, while a GRANT on a filter
/// carries them folded the way the Data Catalog stores a database and a table name
/// ([`super::normalize_resource`]), so the two are matched on the folded names here rather
/// than by rendering a key.
fn filters_on_table<'a>(
    store: &'a ComAmazonawsLakeformationAwslakeformationState,
    table: &AnalyzedTable,
) -> BTreeMap<&'a str, &'a DataCellsFilter> {
    store
        .data_cells_filters
        .values()
        .filter(|filter| {
            resource_catalog(Some(&filter.table_catalog_id), &table.catalog_id) == table.catalog_id
                && glue_state::fold_name(&filter.database_name) == table.database_name
                && glue_state::fold_name(&filter.table_name) == table.name
        })
        .map(|filter| (filter.name.as_str(), filter))
        .collect()
}

/// One narrowing of a principal's `SELECT` access that a contributing record carries.
#[derive(Debug)]
struct Narrowing {
    /// The columns the record admits.
    columns: AdmittedColumns,
    /// The predicate it restricts the rows to, when it restricts them.
    row_filter: Option<String>,
}

/// "Details about the principal's `SELECT` access on the table" — `None` where there is
/// nothing to detail.
///
/// There is nothing to detail in three cases, each of which the members of the structure
/// state themselves: the resource is not a table (nothing else has columns and rows), the
/// principal holds no `SELECT` on it at all, or it holds `SELECT` over the whole table — as
/// an administrator or through a record held on the table itself — so the access is not
/// "limited to some columns" or "to some rows".
///
/// Otherwise every contributing record that carries `SELECT` narrows the access: a
/// column-level grant by the columns it admits, and a grant on a data cells filter by the
/// columns and the rows the STORED filter admits ([`filters_on_table`]). The union of those
/// narrowings is what the principal can reach, so a column any record admits is authorized,
/// and the row predicates are reported as one `RowFilter` when a single one applies to the
/// access and as `CellFilters` when "different row filters apply to different columns".
fn select_action_details(
    store: &ComAmazonawsLakeformationAwslakeformationState,
    request: &AnalyzedAccessRequest,
    contributing: &BTreeMap<String, PermissionGrant>,
    administered: bool,
) -> Option<SelectActionDetails> {
    let table = analyzed_table(&request.resource)?;
    let selecting: Vec<&PermissionGrant> = contributing
        .values()
        .filter(|grant| carries_select(grant))
        .collect();
    if administered || selecting.iter().copied().any(selects_whole_table) {
        return None;
    }
    if selecting.is_empty() {
        return None;
    }

    let filters = filters_on_table(store, &table);
    let mut narrowings: Vec<Narrowing> = Vec::new();
    for grant in selecting {
        if let Some(columns) = &grant.resource.table_with_columns {
            narrowings.push(Narrowing {
                columns: admitted_columns(
                    columns.column_names.as_deref(),
                    columns.column_wildcard.as_ref(),
                    &request.table_columns,
                ),
                row_filter: None,
            });
            continue;
        }
        // A grant on a data cells filter admits what the FILTER admits, which is state this
        // store holds: a filter it does not hold says nothing, so nothing is claimed for it.
        let Some(named) = grant
            .resource
            .data_cells_filter
            .as_ref()
            .and_then(|resource| resource.name.as_deref())
        else {
            continue;
        };
        let Some(filter) = filters.get(named) else {
            continue;
        };
        narrowings.push(Narrowing {
            columns: admitted_columns(
                filter.column_names.as_deref(),
                filter.column_wildcard.as_ref(),
                &request.table_columns,
            ),
            row_filter: restricting_row_filter(filter.row_filter.as_ref()),
        });
    }
    if narrowings.is_empty() {
        return None;
    }

    // The columns the principal can reach: the union of what the narrowings admit. A
    // narrowing that admits every column, and one whose admitted columns cannot be named at
    // all, leave the access unlimited as far as this store can say, so no column list is
    // reported for it rather than one that would under-report what is reachable.
    let column_limited = narrowings
        .iter()
        .all(|narrowing| matches!(narrowing.columns, AdmittedColumns::Named(_)));
    let authorized_columns = column_limited.then(|| {
        let named: Vec<&String> = narrowings
            .iter()
            .filter_map(|narrowing| match &narrowing.columns {
                AdmittedColumns::Named(columns) => Some(columns),
                _ => None,
            })
            .flatten()
            .collect();
        dedup_values(named)
    });

    // Which predicate restricts which column: a narrowing that admits a column with no row
    // predicate admits every row of it, which the all-rows predicate names
    // ([`super::ALL_ROWS_PREDICATE`]), so a column several narrowings reach can carry both.
    let mut per_column: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    let mut table_wide: BTreeSet<&str> = BTreeSet::new();
    for narrowing in &narrowings {
        let predicate = narrowing.row_filter.as_deref().unwrap_or(ALL_ROWS_PREDICATE);
        match &narrowing.columns {
            AdmittedColumns::Named(columns) => {
                for column in columns {
                    per_column
                        .entry(column.as_str())
                        .or_default()
                        .insert(predicate);
                }
            }
            // A narrowing whose columns cannot be named still restricts the rows it
            // restricts; the restriction is simply not attributable to one column.
            _ => {
                table_wide.insert(predicate);
            }
        }
    }
    let distinct: BTreeSet<&str> = per_column
        .values()
        .flatten()
        .copied()
        .chain(table_wide.iter().copied())
        .collect();

    // One predicate over the whole access is a `RowFilter`; several, applying to different
    // columns, are `CellFilters`. A predicate that admits every row is no restriction, so an
    // access that carries only that one is not "limited to some rows".
    let mut row_filter = None;
    let mut cell_filters = None;
    match distinct.len() {
        0 => {}
        1 => {
            let only = distinct.iter().next().copied().unwrap_or(ALL_ROWS_PREDICATE);
            if only != ALL_ROWS_PREDICATE {
                row_filter = reported_row_filter(Some(RowFilter {
                    filter_expression: Some(only.to_string()),
                    all_rows_wildcard: None,
                }));
            }
        }
        _ => {
            let mut filters: Vec<CellFilter> = Vec::new();
            for (column, predicates) in &per_column {
                for predicate in predicates {
                    filters.push(CellFilter {
                        column_name: Some((*column).to_string()),
                        row_filter_expression: Some((*predicate).to_string()),
                    });
                }
            }
            // A restriction no column could be named for is reported without one:
            // `CellFilter$ColumnName` is an optional member.
            for predicate in &table_wide {
                filters.push(CellFilter {
                    column_name: None,
                    row_filter_expression: Some((*predicate).to_string()),
                });
            }
            cell_filters = Some(filters);
        }
    }

    let details = SelectActionDetails {
        authorized_columns,
        row_filter,
        cell_filters,
    };
    let reports_something = details.authorized_columns.is_some()
        || details.row_filter.is_some()
        || details.cell_filters.is_some();
    reports_something.then_some(details)
}
