// SPDX-License-Identifier: CC0-1.0

//! The CONNECTOR behind one connection: what the data source that connection points at
//! holds, which is what this service's entity reads report.
//!
//! `ListEntities` "[r]eturns the available entities supported by the connection type", so an
//! entity is an object of the SOURCE — a SaaS object, a stream, a table — and never a record
//! of this service's own. What can be reported about one is therefore decided by whether that
//! source is served HERE:
//!
//! * a connection whose source is another service of this same emulator is read through that
//!   service's OWN listing, over the in-process callback, exactly as a crawl of a
//!   `DynamoDBTarget` reads the table behind it ([`super::dynamodb_crawl_source`]) — so the
//!   entities reported are the objects that service answers for, and nothing else; and
//! * a connection whose source is outside this emulator — a SaaS tenant, a database host, a
//!   record stream — has no connector here at all, so the read reports the federation failure
//!   it is rather than entities nothing enumerated. This is the same reason a connection TEST
//!   reaches no data source ([`super::connection_tests`]).
//!
//! The objects are read ONE PAGE at a time ([`ENTITIES_PER_PAGE`]), resuming from the
//! position the previous page stopped at: the source's own listing carries that position, so
//! one page of an entity read costs one page of its listing and none of the source is
//! buffered here.
//!
//! ONE of those objects is described by the DATA MODEL the source publishes for it
//! ([`read_entity_fields`]): `DescribeEntity` answers "a description of the data model for
//! each field in the selected entity", so a field is an attribute of the object AS THE SOURCE
//! DECLARES IT — its type, the part it plays in addressing the object, and what a read or a
//! write of it may do — and never a column this service inferred from data. That is why a
//! CRAWL of the same source has to read its items ([`super::dynamodb_crawl_source`]) while
//! this read does not: a crawl writes a Hive table for the data behind a target, and this
//! reports the model the source itself publishes.

use ::aws_smithy_types::error::display::DisplayErrorContext;

use super::*;
use crate::ops::types::{Entity, Field};

/// How many entities ONE page of an entity read reports.
///
/// CHOSEN: `ListEntities` models no `MaxResults`, so how much of a source one segment
/// carries is the service's own choice. It is also the largest page Amazon DynamoDB's own
/// table listing serves (`ListTables$Limit`, range 1..100), so one page of an entity read is
/// one page of the source's listing.
pub const ENTITIES_PER_PAGE: i32 = 100;

/// How many fields ONE SEGMENT of an entity's data model reports.
///
/// CHOSEN: `DescribeEntity` models no `MaxResults`, so how much of a data model one segment
/// carries is the service's own choice. It bounds one answer whatever the source declares,
/// and is wider than the data model of an object the sources served here hold, so a complete
/// model is reported in one segment and only a wider one is split.
pub const FIELDS_PER_PAGE: usize = 25;

/// The `Category` of an entity that is a TABLE of its source: "[t]he type of entities that
/// are present in the response. This value depends on the source connection. For example
/// this is `SObjects` for Salesforce and `databases` or `schemas` or `tables` for sources
/// like Amazon Redshift" (`Entity$Category`).
pub const ENTITY_CATEGORY_TABLES: &str = "tables";

/// The `FederationSourceErrorCode` of a connection whose source this emulator serves no
/// connector for: there is no entity read of that source to make here, which is what this
/// value of the modelled enum
/// ([`crate::ops::types::FEDERATION_SOURCE_ERROR_CODE_VALUES`]) states.
pub const FEDERATION_SOURCE_OPERATION_NOT_SUPPORTED: &str = "OperationNotSupportedException";

/// The `FederationSourceErrorCode` of a source that IS served here and answered something
/// other than its objects: the value of the same modelled enum that states the source's
/// answer was not one the connector could read.
pub const FEDERATION_SOURCE_INVALID_RESPONSE: &str = "InvalidResponseException";

/// The data source a connection's connector reads — one variant per connection type whose
/// source this emulator serves itself ([`ENTITY_SOURCES`]).
///
/// None of them is reached through a SaaS API, which is what decides how
/// `ListEntitiesRequest$DataStoreApiVersion` is read: see
/// [`reached_through_a_saas_api`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntitySource {
    /// Amazon DynamoDB, whose entities are the TABLES the account holds in the Region the
    /// request is served in.
    DynamoDbTables,
}

/// One row per connection type whose data source this emulator serves, so that a connection
/// of that type has a connector here to read entities through. Every other modelled
/// `ConnectionType` reaches a source outside this emulator.
const ENTITY_SOURCES: &[(&str, EntitySource)] = &[("DYNAMODB", EntitySource::DynamoDbTables)];

/// The source a connection of `connection_type` is read through, or `None` when this
/// emulator serves no connector for that type.
pub fn entity_source(connection_type: &str) -> Option<EntitySource> {
    ENTITY_SOURCES
        .iter()
        .find_map(|(declared, source)| (*declared == connection_type).then_some(*source))
}

/// Whether `source` is reached through a SaaS API — the kind of source
/// `ListEntitiesRequest$DataStoreApiVersion` names a version of ("The API version of the
/// SaaS connector").
///
/// `false` for every source served here: Amazon DynamoDB is reached through its own data
/// plane, not through a SaaS application's API, so there is no SaaS connector version for
/// that member to select between and a read of such a source reports the same objects
/// whatever it carries. A connector that IS a SaaS one would publish the version it calls,
/// and the member would then select against it.
pub fn reached_through_a_saas_api(source: EntitySource) -> bool {
    match source {
        EntitySource::DynamoDbTables => false,
    }
}

/// Why the entities behind a connection could not be read. Both are federation failures —
/// the read is of another system — and they are told apart because they are about different
/// things: one is about the connection's SOURCE, the other about the answer it gave.
#[derive(Debug)]
pub enum EntitySourceRefusal {
    /// The connection's source is outside this emulator, so nothing here can enumerate what
    /// it holds.
    NoConnectorHere,
    /// The source is served here and answered something other than its objects. The detail
    /// is for this service's own log, never for the client.
    SourceNotReached(String),
}

/// ONE page of the entities a source holds.
#[derive(Debug, Default)]
pub struct EntityPage {
    /// The entities of this page, in the order the source listed them.
    pub entities: Vec<Entity>,
    /// Where the NEXT page resumes, as the source itself named that position, or `None` when
    /// this page is the last one.
    pub resume_from: Option<String>,
}

/// The page of entities that follows `after` — the position a previous page stopped at, or
/// the start of the listing for `None`.
pub async fn read_entity_page(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    source: EntitySource,
    after: Option<&str>,
) -> Result<EntityPage, EntitySourceRefusal> {
    match source {
        EntitySource::DynamoDbTables => read_dynamodb_tables(ctx, region, after).await,
    }
}

/// Whether the source holds an entity called `entity_name`, as the source's own read of that
/// one object answers.
pub async fn source_holds_entity(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    source: EntitySource,
    entity_name: &str,
) -> Result<bool, EntitySourceRefusal> {
    match source {
        EntitySource::DynamoDbTables => holds_dynamodb_table(ctx, region, entity_name).await,
    }
}

/// The page of Amazon DynamoDB TABLES that follows `after`.
///
/// One page of that store's own table listing is one page of this read: `ListTables` is
/// cursor-based over the table names it serves, so the position the next page resumes from is
/// the one it reports (`LastEvaluatedTableName`) and nothing of the store is buffered here.
async fn read_dynamodb_tables(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    after: Option<&str>,
) -> Result<EntityPage, EntitySourceRefusal> {
    let client = dynamodb_client(ctx, region);
    let listed = client
        .list_tables()
        .limit(ENTITIES_PER_PAGE)
        .set_exclusive_start_table_name(after.map(str::to_string))
        .send()
        .await
        .map_err(|error| {
            EntitySourceRefusal::SourceNotReached(format!(
                "the table store answered {} to the listing",
                DisplayErrorContext(&error)
            ))
        })?;
    Ok(EntityPage {
        entities: listed
            .table_names
            .unwrap_or_default()
            .into_iter()
            .map(table_entity)
            .collect(),
        resume_from: listed.last_evaluated_table_name,
    })
}

/// Whether Amazon DynamoDB holds the table `name`, decided by that store's own read of it:
/// the description it serves for a table it holds, and the miss it answers for one it does
/// not. Any other answer is a source this read could not reach.
async fn holds_dynamodb_table(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    name: &str,
) -> Result<bool, EntitySourceRefusal> {
    let client = dynamodb_client(ctx, region);
    match client.describe_table().table_name(name).send().await {
        Ok(_) => Ok(true),
        Err(error) => {
            if error.as_service_error().is_some_and(
                ::aws_sdk_dynamodb::operation::describe_table::DescribeTableError::is_resource_not_found_exception,
            ) {
                return Ok(false);
            }
            Err(EntitySourceRefusal::SourceNotReached(format!(
                "the table store answered {} to the description",
                DisplayErrorContext(&error)
            )))
        }
    }
}

/// The entity ONE Amazon DynamoDB table is.
///
/// The table's own name is both the name the entity is addressed by and the `Label` it is
/// shown under — the store publishes no other name for a table. A table is one object with
/// nothing listed beneath it, so it is no parent entity, and its category is the one its
/// kind of object has ([`ENTITY_CATEGORY_TABLES`]). The store publishes neither a
/// description of a table nor any further property of one, so this connector returns none:
/// `Entity$CustomProperties` is "an optional map of keys which may be returned for an entity
/// by a connector".
fn table_entity(table: String) -> Entity {
    Entity {
        label: Some(table.clone()),
        entity_name: Some(table),
        is_parent_entity: Some(false),
        description: None,
        category: Some(ENTITY_CATEGORY_TABLES.to_string()),
        custom_properties: None,
    }
}

/// The `FieldDataType` of a field holding TEXT, one value of the modelled enum
/// ([`crate::ops::types::FIELD_DATA_TYPE_VALUES`]).
const FIELD_TYPE_STRING: &str = "STRING";

/// The `FieldDataType` of a field holding a NUMBER of arbitrary precision, which is the
/// modelled type that carries a number whose scale is the value's own rather than a fixed
/// width.
const FIELD_TYPE_DECIMAL: &str = "DECIMAL";

/// The `FieldDataType` of a field holding BYTES.
const FIELD_TYPE_BINARY: &str = "BINARY";

/// The comparisons a filter may make on ANY declared attribute of an Amazon DynamoDB table:
/// its condition expressions compare a scalar attribute for equality, inequality, either
/// ordering, either ordering-or-equality, and against a range. Values of the modelled
/// `FieldFilterOperator` enum ([`crate::ops::types::FIELD_FILTER_OPERATOR_VALUES`]), in one
/// fixed order so two reads of one entity report a field the same way.
const SCALAR_FILTER_OPERATORS: &[&str] = &[
    "EQUAL_TO",
    "NOT_EQUAL_TO",
    "LESS_THAN",
    "LESS_THAN_OR_EQUAL_TO",
    "GREATER_THAN",
    "GREATER_THAN_OR_EQUAL_TO",
    "BETWEEN",
];

/// The filter operator a SUBSTRING test is, which that store's condition expressions make on
/// a text attribute alone (`contains` holds "if a is a String that contains ..."), so a
/// numeric or binary attribute does not carry it.
const SUBSTRING_FILTER_OPERATOR: &str = "CONTAINS";

/// The filter operator an ORDERED read is: a query of that store walks the items of one
/// partition in the order of the SORT key, so the attribute a key schema sorts by is the one
/// a read can be ordered on.
const ORDERING_FILTER_OPERATOR: &str = "ORDER_BY";

/// The `AttributeValue` type code of a TEXT attribute, as the store's own definition of one
/// spells it (`ScalarAttributeType`), which is also what `Field$NativeDataType` reports: "the
/// data type returned by the SaaS API".
const NATIVE_TEXT: &str = "S";

/// The `ScalarAttributeType` code of a NUMBER attribute.
const NATIVE_NUMBER: &str = "N";

/// The `ScalarAttributeType` code of a BINARY attribute.
const NATIVE_BINARY: &str = "B";

/// The `KeyType` of the key an item's partition is chosen by.
const PARTITION_KEY_TYPE: &str = "HASH";

/// The `KeyType` of the key the items of one partition are sorted by.
const SORT_KEY_TYPE: &str = "RANGE";

/// The DATA MODEL of ONE entity the source holds — one [`Field`] per attribute of the object,
/// in field-name order — or `None` when the source holds no entity under that name, as the
/// source's own read of that one object answers.
///
/// The order is the fields' own names, and every field reported carries its name: the
/// attributes of an object carry no order of their own (the part each plays in addressing the
/// object travels in the field rather than in its position), so naming the order here is what
/// lets one segment of a data model follow another deterministically and lets a segment
/// boundary be named by the field it stopped at.
pub async fn read_entity_fields(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    source: EntitySource,
    entity_name: &str,
) -> Result<Option<Vec<Field>>, EntitySourceRefusal> {
    match source {
        EntitySource::DynamoDbTables => dynamodb_table_fields(ctx, region, entity_name).await,
    }
}

/// The data model Amazon DynamoDB publishes for the table `name`, read with that table's own
/// `DescribeTable` — the same read that decides whether the table is there at all, so a name
/// the store serves no table under is the miss it answers and any other answer is a source
/// this read could not reach.
async fn dynamodb_table_fields(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    name: &str,
) -> Result<Option<Vec<Field>>, EntitySourceRefusal> {
    let client = dynamodb_client(ctx, region);
    let described = match client.describe_table().table_name(name).send().await {
        Ok(described) => described,
        Err(error) => {
            if error.as_service_error().is_some_and(
                ::aws_sdk_dynamodb::operation::describe_table::DescribeTableError::is_resource_not_found_exception,
            ) {
                return Ok(None);
            }
            return Err(EntitySourceRefusal::SourceNotReached(format!(
                "the table store answered {} to the description",
                DisplayErrorContext(&error)
            )));
        }
    };
    let Some(description) = described.table() else {
        return Err(EntitySourceRefusal::SourceNotReached(
            "the table store answered a description carrying no table".to_string(),
        ));
    };
    Ok(Some(table_fields(description)))
}

/// The fields of the entity ONE Amazon DynamoDB table is: one per attribute its definition
/// DECLARES, which is the data model that store publishes for a table — its items are
/// schemaless, so an attribute the definition does not declare is an attribute of an item and
/// not of the table.
///
/// What is reported about one of them is read off the SAME definition: the attribute's own
/// type, and the part it plays in the table's primary key and in the key schema of each
/// secondary index.
fn table_fields(description: &::aws_sdk_dynamodb::types::TableDescription) -> Vec<Field> {
    let key_schemas = ::std::iter::once(description.key_schema())
        .chain(
            description
                .global_secondary_indexes()
                .iter()
                .map(|index| index.key_schema()),
        )
        .chain(
            description
                .local_secondary_indexes()
                .iter()
                .map(|index| index.key_schema()),
        );
    // Which attributes a read of this table can be PARTITIONED and ORDERED by: the partition
    // and sort keys of the table itself and of every secondary index over it, because a query
    // may address any of those key schemas.
    let mut partition_keys: HashSet<&str> = HashSet::new();
    let mut sort_keys: HashSet<&str> = HashSet::new();
    for schema in key_schemas {
        for element in schema {
            match element.key_type().as_str() {
                PARTITION_KEY_TYPE => {
                    partition_keys.insert(element.attribute_name());
                }
                SORT_KEY_TYPE => {
                    sort_keys.insert(element.attribute_name());
                }
                // A key part this build of the store's model does not name plays neither
                // part, so it adds nothing to either set.
                _ => {}
            }
        }
    }
    // The attributes of the table's own PRIMARY key, which is what addresses one item.
    let primary_key: HashSet<&str> = description
        .key_schema()
        .iter()
        .map(::aws_sdk_dynamodb::types::KeySchemaElement::attribute_name)
        .collect();

    // Name order, and one field per attribute NAME: two definitions of one name describe one
    // attribute, and the first of them is the one that typed it.
    let mut declared: BTreeMap<&str, &str> = BTreeMap::new();
    for definition in description.attribute_definitions() {
        declared
            .entry(definition.attribute_name())
            .or_insert_with(|| definition.attribute_type().as_str());
    }
    declared
        .into_iter()
        .map(|(name, attribute_type)| {
            attribute_field(
                name,
                attribute_type,
                &AttributeRoles {
                    primary_key: primary_key.contains(name),
                    partition_key: partition_keys.contains(name),
                    sort_key: sort_keys.contains(name),
                },
            )
        })
        .collect()
}

/// The parts ONE declared attribute of an Amazon DynamoDB table plays in reaching its items.
struct AttributeRoles {
    /// The attribute is part of the TABLE's primary key, so every item carries it and no
    /// update of an item may change it.
    primary_key: bool,
    /// The attribute is the partition key of the table or of one of its secondary indexes, so
    /// a read can be partitioned by it.
    partition_key: bool,
    /// The attribute is the sort key of the table or of one of its secondary indexes, so a
    /// read can be ordered by it.
    sort_key: bool,
}

/// The [`Field`] one declared attribute is, by the store's own rules for the attributes of a
/// table:
///
/// * its NAME is both the identifier the field is addressed by and the label it is shown
///   under — the store publishes no other name for an attribute, and no description of one;
/// * its TYPE is the modelled type the declared `ScalarAttributeType` holds, reported beside
///   that declared code itself (`Field$NativeDataType`), and a code this build reads no
///   modelled type from leaves the modelled type unreported rather than guessed;
/// * an attribute of the table's primary key is what addresses an item, so every item carries
///   it (not nullable) and an update may not change it, while any other declared attribute may
///   be absent from an item and may be updated;
/// * every declared attribute can be read back and compared in a condition expression, and a
///   write of an item may set any of them — a write by key being an upsert of that item;
/// * the store populates no attribute of its own, so none is defaulted on create; and
/// * it publishes neither a value list for an attribute nor any further property of one, and
///   a declared attribute is a scalar with nothing nested above it, so neither the supported
///   values, the parent field nor the custom properties are reported.
fn attribute_field(name: &str, attribute_type: &str, roles: &AttributeRoles) -> Field {
    let field_type = match attribute_type {
        NATIVE_TEXT => Some(FIELD_TYPE_STRING),
        NATIVE_NUMBER => Some(FIELD_TYPE_DECIMAL),
        NATIVE_BINARY => Some(FIELD_TYPE_BINARY),
        _ => None,
    };
    let mut operators: Vec<String> = SCALAR_FILTER_OPERATORS
        .iter()
        .map(|operator| (*operator).to_string())
        .collect();
    if attribute_type == NATIVE_TEXT {
        operators.push(SUBSTRING_FILTER_OPERATOR.to_string());
    }
    if roles.sort_key {
        operators.push(ORDERING_FILTER_OPERATOR.to_string());
    }
    Field {
        field_name: Some(name.to_string()),
        label: Some(name.to_string()),
        description: None,
        field_type: field_type.map(str::to_string),
        is_primary_key: Some(roles.primary_key),
        is_nullable: Some(!roles.primary_key),
        is_retrievable: Some(true),
        is_filterable: Some(true),
        is_partitionable: Some(roles.partition_key),
        is_createable: Some(true),
        is_updateable: Some(!roles.primary_key),
        is_upsertable: Some(true),
        is_default_on_create: Some(false),
        supported_values: None,
        supported_filter_operators: Some(operators),
        parent_field: None,
        native_data_type: Some(attribute_type.to_string()),
        custom_properties: None,
    }
}
