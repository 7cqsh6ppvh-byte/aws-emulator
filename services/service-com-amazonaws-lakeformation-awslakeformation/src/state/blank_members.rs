// SPDX-License-Identifier: CC0-1.0

//! What a request member SUPPLIED with no content is held to.
//!
//! RULE: every identifier a Lake Formation request names a catalog, a database, a table, a
//! filter or a tag with targets a string shape the model bounds below by one character —
//! `CatalogIdString` and `NameString` are `@length(min: 1, max: 255)`
//! (`smithy_query(query="shape",shape="CatalogIdString")`) — so a value with no content is
//! no value such a member can hold: a member the request SUPPLIES that way is invalid
//! input, refused with the modelled `InvalidInputException` naming that member
//! ([`empty_member_refusal`]), while a member the request LEAVES OUT keeps whatever default
//! the model documents for it (a `CatalogId` the caller's own account id,
//! [`requested_catalog_id`]).
//!
//! AND WHERE THE MODEL DOCUMENTS NO DEFAULT, a member of a resource's IDENTITY has to be
//! stated outright: the catalog that holds the table a data cells filter is on is part of
//! that filter's identity — `DataCellsFilter$TableCatalogId` and
//! `GetDataCellsFilterRequest$TableCatalogId` are `@required`
//! (`smithy_query(query="shape",shape="DataCellsFilter")`) — so a call that names such a
//! table and no catalog for it is refused with the same sentence an emptied member draws
//! ([`stated_catalog_id`]), which is what the recorded service answers it.
//!
//! WHY it is applied here rather than left to the boundary validator: that validator holds
//! each member to its `@length`, so it already refuses the EMPTY string — but the same
//! shapes carry `@pattern "^[\u0020-\uD7FF\uE000-\uFFFD\uD800\uDC00-\uDBFF\uDFFF\t]*$"`,
//! which admits the space and the tab, so a value made only of those passes every
//! constraint the model can express and identifies nothing all the same. A listing served
//! for such a value is a silent false success: it is answered from the caller's own default
//! catalog, or from a catalog nothing is stored in, rather than from the one the request
//! asked for.
//!
//! WHERE IT IS APPLIED: every request-supplied identifier this store reads goes through the
//! helpers below — the `Table` a filter listing narrows by ([`super::listed_table_scope`]),
//! the `Resource` a grant, a revoke, a listing or an access analysis names
//! ([`validate_resource_identifiers`], reached from [`super::validate_resource`]), the
//! `TableData` a data cells filter is written from
//! ([`super::validate_data_cells_filter`]), the four members a filter read or delete names
//! one by ([`validate_filter_identity`]), the `CatalogId` an operation takes directly
//! ([`requested_catalog_id`]) and the one it has to be told outright
//! ([`stated_catalog_id`]). One rule, one wording, one place to widen it.

use super::*;

/// The name the model gives a Data Catalog identifier a request supplies — `CatalogId` on
/// `TableResource`, on `DatabaseResource` and on the operations that take one directly
/// (`smithy_query(query="shape",shape="TableResource")`).
///
/// The member name is the one variable part of the refusal below, and it is taken from the
/// request under validation rather than from any one run.
pub const CATALOG_ID_MEMBER: &str = "CatalogId";

/// The name the model gives the database a table-shaped member belongs to.
pub const DATABASE_NAME_MEMBER: &str = "DatabaseName";

/// The name the model gives the thing a resource-shaped member names: a table, a database,
/// a filter or a tag expression, depending on the shape that carries it.
pub const NAME_MEMBER: &str = "Name";

/// The refusal for a request member that has to carry a value and carries none: fixed text
/// whose one variable part is the offending member's own name.
///
/// Lake Formation words a member stated as null, absent or empty this way — the recorded
/// answer to a filter listing whose stated table names no Data Catalog — and the member
/// name comes from the request under validation, so the one site that has such a
/// member cannot word it differently from the next.
pub fn empty_member_refusal(member: &str) -> String {
    format!("{member} should not be null or empty")
}

/// The refusal `value` draws as `member`, or `None` when the request left the member out or
/// supplied it with content.
///
/// The rule this module states, as one predicate: a member is blank when it was SUPPLIED
/// and holds nothing but whitespace, which is the empty string and the values the modelled
/// `@pattern` lets past the boundary validator alike. An ABSENT member is not blank — it is
/// a member the request did not state, and its documented default applies.
pub fn blank_member_refusal(member: &str, value: Option<&str>) -> Option<String> {
    value
        .filter(|supplied| supplied.trim().is_empty())
        .map(|_| empty_member_refusal(member))
}

/// `Ok(())` when every member listed carries content or was left out, else the refusal
/// naming the FIRST that was supplied blank.
///
/// One member a refusal: the sentence names the member it is about, so a request carrying
/// several identifiers is told which one it has to fix.
pub fn reject_blank_members(members: &[(&str, Option<&str>)]) -> Result<(), String> {
    for (member, value) in members {
        if let Some(refusal) = blank_member_refusal(member, *value) {
            return Err(refusal);
        }
    }
    Ok(())
}

/// The Data Catalog a request addresses, refusing a `CatalogId` it supplied blank.
///
/// The fallible form of [`super::resolve_catalog_id`], and what every operation that takes
/// a `CatalogId` from its caller reads it through: a stated catalog is the one addressed, a
/// blank one is invalid input, and an absent one is the caller's own account — "The
/// identifier for the Data Catalog. By default, it is the account ID of the caller."
pub fn requested_catalog_id(requested: Option<&str>) -> Result<String, String> {
    reject_blank_members(&[(CATALOG_ID_MEMBER, requested)])?;
    Ok(resolve_catalog_id(requested))
}

/// The Data Catalog a request STATES, where no default applies.
///
/// A data cells filter is identified by the catalog that holds its table as much as by the
/// database, the table and its own name: `DataCellsFilter$TableCatalogId` and
/// `GetDataCellsFilterRequest$TableCatalogId` are both `@required`
/// (`smithy_query(query="shape",shape="DataCellsFilter")`), so no member of that identity
/// is defaulted. A request that names such a resource and states no catalog for it, or
/// states one with no content, names an identity no resource has, and is refused with the
/// one sentence [`empty_member_refusal`] words for a member that states nothing.
///
/// This is the counterpart of [`requested_catalog_id`], which is for the operations the
/// model DOES document a default for: there an absent member is the caller's own account.
///
/// WHY an ABSENT member is refused here, where `TableResource$CatalogId` documents the
/// account-id default: the recorded service answers a filter listing whose stated `Table`
/// carries a database and a table and NO catalog with HTTP 400 and this very sentence. The
/// other two readings were tried against that recording first — the empty string and a value
/// of whitespace are each refused by the rules above, and the recorded step was still
/// answered 200 — so what that recording finds missing is the member itself, not its content.
/// The documented default is what a request stating no `Table` AT ALL is served from, which
/// is the one place this operation applies it ([`super::listed_table_scope`]).
pub fn stated_catalog_id(stated: Option<&str>) -> Result<String, String> {
    match stated {
        Some(id) if !id.trim().is_empty() => Ok(id.to_string()),
        _ => Err(empty_member_refusal(CATALOG_ID_MEMBER)),
    }
}

/// The identifier members a `TableResource` carries, as the pairs the rule is applied to:
/// the catalog that holds the table, its database, and the table's own name.
///
/// `CatalogId` and `Name` are optional members of the shape and `DatabaseName` is required,
/// so what each pair carries is what the request STATED — the one home for that reading,
/// since a table reaches this store both on its own (a filter listing's `Table`) and inside
/// a `Resource`.
fn table_members(table: &TableResource) -> [(&'static str, Option<&str>); 3] {
    [
        (CATALOG_ID_MEMBER, table.catalog_id.as_deref()),
        (DATABASE_NAME_MEMBER, Some(table.database_name.as_str())),
        (NAME_MEMBER, table.name.as_deref()),
    ]
}

/// `Ok(())` when a request-supplied `TableResource` states its catalog, its database and its
/// table with content.
///
/// What is checked is what the request STATED: an absent `CatalogId` takes the account-id
/// default where the operation documents one, and an absent `Name` is a table named by the
/// wildcard instead.
pub fn validate_table_members(table: &TableResource) -> Result<(), String> {
    reject_blank_members(&table_members(table))
}

/// `Ok(())` when the four members that name ONE data cells filter — the shape the filter
/// readers and the delete take them as separate request members, and `TableData` carries
/// them together — each state something.
pub fn validate_filter_identity(
    table_catalog_id: Option<&str>,
    database_name: Option<&str>,
    table_name: Option<&str>,
    name: Option<&str>,
) -> Result<(), String> {
    reject_blank_members(&[
        ("TableCatalogId", table_catalog_id),
        (DATABASE_NAME_MEMBER, database_name),
        ("TableName", table_name),
        (NAME_MEMBER, name),
    ])
}

/// `Ok(())` when every identifier the `Resource` a request names states something.
///
/// `Resource` stands for a choice of twelve kinds of resource ([`super::validate_resource`],
/// which reaches this), and each kind names itself with identifier members of its own: the
/// catalog it is in, the database it belongs to, and the name of the thing itself. The rule
/// is the same for all of them, so they are enumerated here once — from the members the
/// model declares on each shape (`smithy_query(query="shape",shape="Resource")` and the
/// shapes it targets) — rather than checked at each site that reads one kind.
fn resource_identifier_members(resource: &Resource) -> Vec<(&'static str, Option<&str>)> {
    let mut members: Vec<(&'static str, Option<&str>)> = Vec::new();
    if let Some(any) = &resource.any_resource {
        members.push((CATALOG_ID_MEMBER, any.catalog_id.as_deref()));
        members.push(("ResourceType", Some(any.resource_type.as_str())));
    }
    if let Some(catalog) = &resource.catalog {
        members.push(("Id", catalog.id.as_deref()));
    }
    if let Some(database) = &resource.database {
        members.push((CATALOG_ID_MEMBER, database.catalog_id.as_deref()));
        members.push((NAME_MEMBER, Some(database.name.as_str())));
    }
    if let Some(table) = &resource.table {
        // The same reading a filter listing's own `Table` is held to.
        members.extend(table_members(table));
    }
    if let Some(table) = &resource.table_with_columns {
        members.push((CATALOG_ID_MEMBER, table.catalog_id.as_deref()));
        members.push((DATABASE_NAME_MEMBER, Some(table.database_name.as_str())));
        members.push((NAME_MEMBER, Some(table.name.as_str())));
    }
    if let Some(location) = &resource.data_location {
        members.push((CATALOG_ID_MEMBER, location.catalog_id.as_deref()));
        members.push(("ResourceArn", Some(location.resource_arn.as_str())));
    }
    if let Some(filter) = &resource.data_cells_filter {
        members.push(("TableCatalogId", filter.table_catalog_id.as_deref()));
        members.push((DATABASE_NAME_MEMBER, filter.database_name.as_deref()));
        members.push(("TableName", filter.table_name.as_deref()));
        members.push((NAME_MEMBER, filter.name.as_deref()));
    }
    if let Some(tag) = &resource.lf_tag {
        members.push((CATALOG_ID_MEMBER, tag.catalog_id.as_deref()));
        members.push(("TagKey", Some(tag.tag_key.as_str())));
    }
    if let Some(policy) = &resource.lf_tag_policy {
        members.push((CATALOG_ID_MEMBER, policy.catalog_id.as_deref()));
        members.push(("ResourceType", Some(policy.resource_type.as_str())));
        members.push(("ExpressionName", policy.expression_name.as_deref()));
    }
    if let Some(expression) = &resource.lf_tag_expression {
        members.push((CATALOG_ID_MEMBER, expression.catalog_id.as_deref()));
        members.push((NAME_MEMBER, Some(expression.name.as_str())));
    }
    if let Some(policy) = &resource.rls_policy {
        members.push((CATALOG_ID_MEMBER, policy.catalog_id.as_deref()));
        members.push((NAME_MEMBER, Some(policy.name.as_str())));
    }
    if let Some(function) = &resource.user_defined_function {
        members.push((CATALOG_ID_MEMBER, function.catalog_id.as_deref()));
        members.push((DATABASE_NAME_MEMBER, Some(function.database_name.as_str())));
        members.push((NAME_MEMBER, function.name.as_deref()));
    }
    members
}

/// `Ok(())` when no identifier of the resource `resource` names was supplied blank, else the
/// refusal naming the first that was.
pub fn validate_resource_identifiers(resource: &Resource) -> Result<(), String> {
    reject_blank_members(&resource_identifier_members(resource))
}
