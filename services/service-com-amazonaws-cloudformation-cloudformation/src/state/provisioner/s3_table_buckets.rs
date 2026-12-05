// SPDX-License-Identifier: CC0-1.0

//! The per-type provisioning arms of Amazon S3 Tables: the `AWS::S3Tables::TableBucket` a
//! stack creates there, the `AWS::S3Tables::Namespace` it creates INSIDE one, the
//! `AWS::S3Tables::Table` it creates inside that namespace, and the two RESOURCE POLICIES it
//! attaches to a bucket and to a table (`AWS::S3Tables::TableBucketPolicy`,
//! `AWS::S3Tables::TablePolicy`). One file of [`super`]'s per-type arms, dispatched to by its
//! `Provisioner`.
//!
//! This is the THIRD bucket variant, beside Amazon S3's own bucket
//! ([`super::data_and_storage`]) and the Amazon S3 Vectors vector bucket
//! ([`super::network_and_delivery`]), and the three differ in exactly one thing that matters
//! to a client reading one out of a stack: the identifier their owning service accepts. S3
//! takes a bucket NAME, while S3 Tables and S3 Vectors each key their bucket by its own ARN
//! — which is why this type's `Ref` and physical resource id are that ARN
//! ([`super::template::return_values`]) and why every call below addresses the bucket with
//! it.

use std::collections::BTreeSet;

use super::*;

/// Amazon S3 Tables' signing name, from its model (`sigv4Name: s3tables`, service shape
/// `S3TableBuckets`), which speaks `restJson1` — so its calls ride on [`call_rest_json`],
/// each on the URI its own operation's `@http` binding declares.
pub(super) const S3TABLES_SIGNING_NAME: &str = "s3tables";

/// The URI `CreateTableBucket` is bound to (`PUT /buckets`), from that model's `@http`
/// trait.
pub(super) const S3TABLES_BUCKETS_URI: &str = "/buckets";

/// The error code S3 Tables answers for a table bucket it does not hold
/// (`NotFoundException`, the modelled 404 of its reads and its deletes).
pub(super) const S3TABLES_NOT_FOUND: &str = "NotFoundException";

/// Every property `AWS::S3Tables::TableBucket` publishes that this arm carries to Amazon S3
/// Tables: the bucket's name, which is `CreateTableBucket`'s own `name` member, the
/// encryption settings that call's `encryptionConfiguration` takes, the tag list its `tags`
/// map takes, and the unreferenced-file-removal maintenance settings, which are no member of
/// that create at all but a `PutTableBucketMaintenanceConfiguration` of their own
/// ([`put_unreferenced_file_removal`]).
///
/// A declaration naming anything else is REFUSED ([`refuse_unmapped_properties`]) rather than
/// deployed with the property dropped, so a stack never reports a table bucket configured
/// differently from its declaration.
pub(super) const S3TABLES_TABLE_BUCKET_PROPERTIES: &[&str] = &[
    "TableBucketName",
    "EncryptionConfiguration",
    "Tags",
    S3TABLES_UNREFERENCED_FILE_REMOVAL,
];

/// The property `AWS::S3Tables::TableBucket` publishes a table bucket's unreferenced-file
/// removal settings under, which is the one property of the type that reaches Amazon S3
/// Tables through a call of its OWN rather than through the create's members.
pub(super) const S3TABLES_UNREFERENCED_FILE_REMOVAL: &str = "UnreferencedFileRemoval";

/// The maintenance TASK those settings configure, as `TableBucketMaintenanceType` spells its
/// one value — the `{type}` label of `PutTableBucketMaintenanceConfiguration`'s URI
/// (`PUT /buckets/{tableBucketARN}/maintenance/{type}`) and the key the read answers the
/// task's configuration under.
const S3TABLES_UNREFERENCED_FILE_REMOVAL_TYPE: &str = "icebergUnreferencedFileRemoval";

/// The segment that put's URI carries between the bucket and the task.
const S3TABLES_MAINTENANCE_SEGMENT: &str = "maintenance";

/// The operation that call is, as Amazon S3 Tables' own model names it.
const S3TABLES_PUT_MAINTENANCE_CONFIGURATION: &str = "PutTableBucketMaintenanceConfiguration";

/// The two day counts of that property against the members
/// `IcebergUnreferencedFileRemovalSettings` spells them with: CloudFormation publishes
/// `UnreferencedDays` and `NoncurrentDays`, while that structure's own members are
/// `unreferencedDays` and `nonCurrentDays`
/// (`smithy_query(query="shape", shape="IcebergUnreferencedFileRemovalSettings")` on that
/// service's model).
const S3TABLES_UNREFERENCED_FILE_REMOVAL_DAYS: &[(&str, &str)] = &[
    ("UnreferencedDays", "unreferencedDays"),
    ("NoncurrentDays", "nonCurrentDays"),
];

/// The property that declaration states the task's switch as, and the member
/// `TableBucketMaintenanceConfigurationValue` takes it as, beside the member that structure's
/// settings travel in.
const S3TABLES_MAINTENANCE_STATUS: &str = "Status";
const S3TABLES_MAINTENANCE_STATUS_MEMBER: &str = "status";
const S3TABLES_MAINTENANCE_SETTINGS_MEMBER: &str = "settings";

/// The member that put takes the whole configuration as (`value`, `@required`).
const S3TABLES_MAINTENANCE_VALUE_MEMBER: &str = "value";

/// The values `MaintenanceStatus` takes on the wire, from that model's own enum
/// (`smithy_query(query="shape", shape="MaintenanceStatus")`: `enabled`, `disabled`).
///
/// `AWS::S3Tables::TableBucket` publishes the same switch with the upper-case initial
/// CloudFormation spells an enum value with, so a declared status is carried as the value the
/// OWNING model names ([`maintenance_status`]).
const S3TABLES_MAINTENANCE_STATUS_VALUES: &[&str] = &["enabled", "disabled"];

/// The members of an `AWS::S3Tables::TableBucket`'s `EncryptionConfiguration` as
/// `CreateTableBucket` spells them: that type publishes the algorithm and the key with the
/// upper-case initial and acronym CloudFormation spells members with, while the API's own
/// `EncryptionConfiguration` has `sseAlgorithm` and `kmsKeyArn`
/// (`smithy_query(query="shape", shape="EncryptionConfiguration")` on that service's model).
pub(super) const S3TABLES_ENCRYPTION_MEMBERS: &[(&str, &str)] = &[
    ("SSEAlgorithm", "sseAlgorithm"),
    ("KMSKeyArn", "kmsKeyArn"),
];

/// Create the table bucket an `AWS::S3Tables::TableBucket` declares, so a client that
/// deployed the stack and then calls `s3tables GetTableBucket` with the ARN the stack
/// publishes reads the bucket back rather than a refusal.
///
/// `Ref` of this type returns the bucket's ARN, which is this resource's physical id, and
/// such an ARN is a total function of the Region and the bucket's NAME — so the bucket is
/// created under the name CloudFormation decided ([`table_bucket_name`]) and the ARN S3
/// Tables answers with is the one the stack already computed. It is reported back as the
/// resource's `TableBucketARN` attribute all the same, so the handle the stack publishes is
/// the one that service really minted.
///
/// The type's remaining properties are that create's own members: the
/// `EncryptionConfiguration`, whose two members S3 Tables spells in lower camel case
/// ([`S3TABLES_ENCRYPTION_MEMBERS`]), and the tags — the ones the declaration asks for plus
/// the ones CloudFormation gives the resource ([`tags_of`]), as the MAP that request takes,
/// so `s3tables ListTagsForResource` on the ARN the stack publishes answers with the
/// stack's own tags.
///
/// The one property that create takes no member for is the `UnreferencedFileRemoval`
/// maintenance block, which S3 Tables writes through a put of its own
/// ([`put_unreferenced_file_removal`]) — made right after the create, so the bucket a
/// completed stack publishes runs the unreferenced file removal its declaration asked for.
pub(super) async fn create_table_bucket(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    propagated: &[(String, String)],
) -> Result<Created, Refusal> {
    refuse_unmapped_properties(resource, S3TABLES_TABLE_BUCKET_PROPERTIES)?;
    let mut request = Map::new();
    request.insert(
        "name".to_string(),
        Value::String(table_bucket_name(resource)),
    );
    if let Some(configuration) = resource.properties.get("EncryptionConfiguration") {
        request.insert(
            "encryptionConfiguration".to_string(),
            mapped_members(configuration, S3TABLES_ENCRYPTION_MEMBERS),
        );
    }
    let tags = tags_as_map(&tags_of(&resource.properties, propagated));
    if !tags.is_empty() {
        request.insert("tags".to_string(), Value::Object(tags));
    }
    let answered = call_rest_json_named(
        ctx,
        S3TABLES_SIGNING_NAME,
        region,
        "CreateTableBucket",
        "PUT",
        S3TABLES_BUCKETS_URI,
        Some(&Value::Object(request)),
    )
    .await?;
    let arn = answered
        .get("arn")
        .and_then(Value::as_str)
        .filter(|arn| !arn.is_empty())
        .ok_or_else(|| Refusal {
            code: "InternalFailure".to_string(),
            message: "Amazon S3 Tables answered CreateTableBucket without an arn".to_string(),
        })?;
    if let Some(declared) = resource.properties.get(S3TABLES_UNREFERENCED_FILE_REMOVAL) {
        put_unreferenced_file_removal(ctx, region, arn, declared).await?;
    }
    let mut attributes = BTreeMap::new();
    attributes.insert(
        S3TABLES_TABLE_BUCKET_ARN_ATTRIBUTE.to_string(),
        arn.to_string(),
    );
    Ok(Created::attributes(attributes))
}

/// Apply a CHANGED `AWS::S3Tables::TableBucket` declaration to the table bucket the stack
/// already has, through the one call Amazon S3 Tables publishes for a property of a bucket
/// that exists.
///
/// `PutTableBucketMaintenanceConfiguration` "creates a new maintenance configuration or
/// replaces an existing maintenance configuration for a table bucket", so a changed
/// `UnreferencedFileRemoval` — another status, another day count — is applied to the bucket
/// the stack created rather than replacing it: the resource keeps the ARN that is its physical
/// id and the bucket keeps everything it holds.
///
/// The bucket's NAME is its identity, which a change to replaces the resource before this is
/// reached. A declaration that states any OTHER property differently, or that drops the
/// maintenance block S3 Tables publishes no call to remove, is reported as a change that was
/// NOT applied rather than as a success that dropped it.
pub(super) async fn update_table_bucket(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    declared: &Value,
) -> Result<Option<Created>, Refusal> {
    if table_bucket_fixed_properties(&resource.properties)
        != table_bucket_fixed_properties(declared)
    {
        return Ok(None);
    }
    let held = resource.properties.get(S3TABLES_UNREFERENCED_FILE_REMOVAL);
    let now = declared.get(S3TABLES_UNREFERENCED_FILE_REMOVAL);
    if held == now {
        return Ok(Some(Created::default()));
    }
    let Some(now) = now else {
        return Ok(None);
    };
    put_unreferenced_file_removal(ctx, region, &resource.physical_resource_id, now).await?;
    Ok(Some(Created::default()))
}

/// One table bucket declaration less the properties a call of its own carries: the half of it
/// no Amazon S3 Tables call can change on a bucket that already exists, so a declaration that
/// states one of these differently is reported as not applied.
///
/// Two properties are left out, because each has a call of its own on a bucket that exists:
/// the maintenance block ([`put_unreferenced_file_removal`]) and the bucket's `Tags`, which
/// reach that service through its own tagging calls ([`retag_s3tables_resource`], which every
/// carried-forward resource goes through) — so a declaration that restates either is applied
/// to the bucket the stack created rather than replacing it.
fn table_bucket_fixed_properties(properties: &Value) -> Map<String, Value> {
    match properties {
        Value::Object(object) => object
            .iter()
            .filter(|(property, _)| {
                ![S3TABLES_UNREFERENCED_FILE_REMOVAL, S3TABLES_TAGS_PROPERTY]
                    .contains(&property.as_str())
            })
            .map(|(property, value)| (property.clone(), value.clone()))
            .collect(),
        _ => Map::new(),
    }
}

// ---------------------------------------------------------------------------
// Amazon S3 Tables: the tags of a resource a stack already has
// ---------------------------------------------------------------------------

/// The property a table bucket's own tag set is declared under, which is the name the shared
/// reader of a declared tag set looks for ([`tags_of`]).
const S3TABLES_TAGS_PROPERTY: &str = "Tags";

/// The URI all three tagging operations of Amazon S3 Tables are bound to
/// (`/tag/{resourceArn}`), from that model's `@http` traits: `ListTagsForResource` reads the
/// tags of the resource it addresses, `TagResource` writes them and `UntagResource` drops the
/// keys its `tagKeys` query names.
const S3TABLES_TAGS_URI: &str = "/tag";

/// Those operations, as that model names them.
const S3TABLES_LIST_TAGS_FOR_RESOURCE: &str = "ListTagsForResource";
const S3TABLES_TAG_RESOURCE: &str = "TagResource";
const S3TABLES_UNTAG_RESOURCE: &str = "UntagResource";

/// The member the read answers a tag set under, and the one `TagResource` takes it as: both
/// spell it `tags`, the MAP of tag key to value.
const S3TABLES_TAGS_MEMBER: &str = "tags";

/// The `@httpQuery` parameter `UntagResource` takes the keys to drop as (`tagKeys`, a LIST, so
/// it travels as the parameter repeated once per key).
const S3TABLES_TAG_KEYS_QUERY: &str = "tagKeys";

/// Bring the tags of one Amazon S3 Tables resource a stack already has — the table bucket, or
/// the table inside it — to the ones this deployment gives it, through that service's own
/// `TagResource` and `UntagResource`.
///
/// Each create's `tags` map applies to the resource that call creates and to no resource that
/// already exists — and a resource the stack ADOPTED was created by no call of this
/// deployment's at all — so this is where the set a carried-forward resource must end up
/// carrying is reconciled: for a deployment that changed the resource's own declared `Tags`
/// ([`table_bucket_fixed_properties`]) as much as for one that changed only the stack's, and
/// for the adoption that first brings a resource under this stack's management. The three
/// records CloudFormation keeps about a resource it manages
/// ([`super::provisioning::is_stack_provenance_tag`]) are part of that set, and this service
/// takes a key in the reserved namespace on the in-process path a provisioning call reaches it
/// over — so an adopted resource is stamped with them here and `ListTagsForResource` on its ARN
/// answers with them.
///
/// ONE reconciliation for both types, because that tagging surface addresses every resource it
/// tags by ARN and that ARN is each of those resources' physical id
/// ([`table_bucket_name`]'s own handle, and the one `CreateTable` minted): the only thing
/// either caller contributes is the resource, so neither can come to reconcile the same set
/// differently. Which type is being re-tagged is the caller's statement
/// ([`super::provisioning::Owner::retag`]).
///
/// What the resource must end up carrying is the declaration's own tag set beside the ones
/// CloudFormation propagates ([`tags_of`]) — the same set the create applied — so a key in it
/// the resource does not carry, or carries with another value, is written, and a key it carries
/// that the set no longer states is dropped. Only a key CLOUDFORMATION itself gave the resource
/// before this deployment (`applied_before`) is dropped: every other key was put on the
/// resource through that service's own `TagResource`, and none of those is a deployment's to
/// take away. Where the two sides already agree nothing is called at all, which is what makes
/// this safe to ask on every deployment.
///
/// A resource Amazon S3 Tables no longer holds (`NotFoundException`, judged on the CODE) has no
/// tags to reconcile, and neither has a record whose create answered no identity.
pub(in crate::state) async fn retag_s3tables_resource(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    declared: &Value,
    propagated: &[(String, String)],
    applied_before: &BTreeSet<String>,
) -> Result<(), Refusal> {
    let resource_arn = resource.physical_resource_id.as_str();
    if resource_arn.is_empty() {
        return Ok(());
    }
    let uri = format!("{S3TABLES_TAGS_URI}/{}", percent_encoded(resource_arn));
    let answered = match call_rest_json_named(
        ctx,
        S3TABLES_SIGNING_NAME,
        region,
        S3TABLES_LIST_TAGS_FOR_RESOURCE,
        "GET",
        &uri,
        None,
    )
    .await
    {
        Ok(answered) => answered,
        Err(refusal) if refusal.code == S3TABLES_NOT_FOUND => return Ok(()),
        Err(refusal) => return Err(refusal),
    };
    let held = reported_tag_map(&answered, S3TABLES_TAGS_MEMBER);
    let (added, removed) = tag_delta(&held, &tags_of(declared, propagated));
    if !added.is_empty() {
        call_rest_json_named(
            ctx,
            S3TABLES_SIGNING_NAME,
            region,
            S3TABLES_TAG_RESOURCE,
            "POST",
            &uri,
            Some(&serde_json::json!({
                S3TABLES_TAGS_MEMBER: Value::Object(tags_as_map(&added)),
            })),
        )
        .await?;
    }
    let dropped: Vec<&String> = removed
        .iter()
        .filter(|key| applied_before.contains(*key))
        .collect();
    if !dropped.is_empty() {
        let keys = dropped
            .iter()
            .map(|key| format!("{S3TABLES_TAG_KEYS_QUERY}={}", percent_encoded(key)))
            .collect::<Vec<String>>()
            .join("&");
        call_rest_json_named(
            ctx,
            S3TABLES_SIGNING_NAME,
            region,
            S3TABLES_UNTAG_RESOURCE,
            "DELETE",
            &format!("{uri}?{keys}"),
            None,
        )
        .await?;
    }
    Ok(())
}

/// Write the unreferenced-file-removal maintenance configuration a declaration states onto the
/// table bucket of `table_bucket_arn`, through the put Amazon S3 Tables publishes for it.
///
/// That one call "creates a new maintenance configuration or replaces an existing maintenance
/// configuration for a table bucket", so it is this property's path at CREATE and at UPDATE
/// alike — and the configuration a later `GetTableBucketMaintenanceConfiguration` reports for
/// the task is exactly what the declaration asked for.
async fn put_unreferenced_file_removal(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    table_bucket_arn: &str,
    declared: &Value,
) -> Result<(), Refusal> {
    let value = unreferenced_file_removal_value(declared)?;
    let uri = format!(
        "{}/{S3TABLES_MAINTENANCE_SEGMENT}/{S3TABLES_UNREFERENCED_FILE_REMOVAL_TYPE}",
        table_bucket_uri(table_bucket_arn)
    );
    call_rest_json_named(
        ctx,
        S3TABLES_SIGNING_NAME,
        region,
        S3TABLES_PUT_MAINTENANCE_CONFIGURATION,
        "PUT",
        &uri,
        Some(&serde_json::json!({ S3TABLES_MAINTENANCE_VALUE_MEMBER: value })),
    )
    .await
    .map(|_answered| ())
}

/// The `TableBucketMaintenanceConfigurationValue` an `UnreferencedFileRemoval` declaration
/// states: the task's `status`, and its `settings` — the `TableBucketMaintenanceSettings`
/// union, whose one member is the task itself and carries the two day counts the declaration
/// spells with an upper-case initial.
///
/// A member the declaration leaves out is not sent, so the task runs it under the setting S3
/// Tables itself decides; a declaration that is no structure at all states no configuration
/// this property can carry and is refused rather than deployed as an empty one.
fn unreferenced_file_removal_value(declared: &Value) -> Result<Value, Refusal> {
    let Some(members) = declared.as_object() else {
        return Err(Refusal {
            code: "ValidationException".to_string(),
            message: format!(
                "the {property} property of {resource_type} states a {status}, an {unreferenced} \
                 and a {non_current}",
                property = S3TABLES_UNREFERENCED_FILE_REMOVAL,
                resource_type = S3TABLES_TABLE_BUCKET,
                status = S3TABLES_MAINTENANCE_STATUS,
                unreferenced = S3TABLES_UNREFERENCED_FILE_REMOVAL_DAYS[0].0,
                non_current = S3TABLES_UNREFERENCED_FILE_REMOVAL_DAYS[1].0,
            ),
        });
    };
    let mut settings = Map::new();
    for (property, member) in S3TABLES_UNREFERENCED_FILE_REMOVAL_DAYS {
        if let Some(days) = members.get(*property) {
            // Each day count is an INTEGER member of that settings structure, so a template
            // that states one as the text a parameter reference resolves to carries the number
            // itself; a value that is no number travels as written, and that service's own
            // refusal of it is what the stack reports.
            settings.insert(
                (*member).to_string(),
                declared_number(days).unwrap_or_else(|| days.clone()),
            );
        }
    }
    let mut value = Map::new();
    if let Some(status) = members.get(S3TABLES_MAINTENANCE_STATUS) {
        value.insert(
            S3TABLES_MAINTENANCE_STATUS_MEMBER.to_string(),
            Value::String(maintenance_status(&attribute_text(status))),
        );
    }
    if !settings.is_empty() {
        value.insert(
            S3TABLES_MAINTENANCE_SETTINGS_MEMBER.to_string(),
            serde_json::json!({
                S3TABLES_UNREFERENCED_FILE_REMOVAL_TYPE: Value::Object(settings),
            }),
        );
    }
    Ok(Value::Object(value))
}

/// A declared maintenance status as the OWNING service's model spells it: that enum's values
/// and the ones `AWS::S3Tables::TableBucket` publishes differ in their CASE alone (`Enabled`
/// against `enabled`), so a declaration naming one of them is carried as the value the model
/// names ([`S3TABLES_MAINTENANCE_STATUS_VALUES`]).
///
/// A declaration naming anything else travels as written rather than as a value invented here,
/// so what the stack reports is Amazon S3 Tables' own refusal of the status the template really
/// asked for.
fn maintenance_status(declared: &str) -> String {
    S3TABLES_MAINTENANCE_STATUS_VALUES
        .iter()
        .find(|value| value.eq_ignore_ascii_case(declared))
        .map_or_else(|| declared.to_string(), |value| (*value).to_string())
}

/// Delete the table bucket a stack created, addressed by its ARN — this resource's physical
/// id, which is what `Ref` returns for the type. A bucket S3 Tables no longer holds
/// (`NotFoundException`, judged on the CODE and never on a message that carries the
/// request's own name) is already in the state the delete asks for; one that still holds
/// namespaces is NOT deleted (`ConflictException`), and that refusal is what the stack
/// reports.
pub(super) async fn delete_table_bucket(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<(), Refusal> {
    match call_rest_json(
        ctx,
        S3TABLES_SIGNING_NAME,
        region,
        "DELETE",
        &table_bucket_uri(physical_resource_id),
        None,
    )
    .await
    {
        Ok(_) => Ok(()),
        Err(refusal) if refusal.code == S3TABLES_NOT_FOUND => Ok(()),
        Err(refusal) => Err(refusal),
    }
}

/// The table bucket's configuration as Amazon S3 Tables reports it, for drift detection:
/// `GetTableBucket`'s own record, read by the ARN that is this resource's physical id. One
/// it no longer holds (`NotFoundException`) was deleted.
///
/// The one property its read reports under the name this type declares is the bucket's
/// `TableBucketName` — that read answers the bucket's `name` — and a property the read does
/// not report is not evidence of anything ([`super::drift`]).
pub(super) async fn describe_table_bucket(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<Option<Value>, Refusal> {
    match call_rest_json(
        ctx,
        S3TABLES_SIGNING_NAME,
        region,
        "GET",
        &table_bucket_uri(physical_resource_id),
        None,
    )
    .await
    {
        Ok(answer) => Ok(Some(reported_as_properties(
            &answer,
            &[("TableBucketName", "name")],
        ))),
        Err(refusal) if refusal.code == S3TABLES_NOT_FOUND => Ok(None),
        Err(refusal) => Err(refusal),
    }
}

/// The URI an operation on ONE table bucket is bound to (`/buckets/{tableBucketARN}`), with
/// the ARN written as the single path segment that `@httpLabel` is: its `:` and `/` travel
/// percent-encoded ([`percent_encoded`]), or the request would address a different route.
fn table_bucket_uri(table_bucket_arn: &str) -> String {
    format!(
        "{S3TABLES_BUCKETS_URI}/{}",
        percent_encoded(table_bucket_arn)
    )
}

/// The NAME of the table bucket a resource record describes: the segment its own ARN
/// carries, which is this type's physical id and how S3 Tables keys a table bucket.
///
/// A record whose physical id is NOT such an ARN is left naming itself, so what the stack
/// reports is S3 Tables' own refusal of the name the declaration really asked for rather
/// than one invented here.
pub(super) fn table_bucket_name(resource: &StoredResource) -> String {
    arn_bucket_of(&resource.physical_resource_id, S3TABLES_BUCKET_SEGMENT)
        .unwrap_or_else(|| resource.physical_resource_id.clone())
}

// ---------------------------------------------------------------------------
// Amazon S3 Tables: AWS::S3Tables::Namespace
// ---------------------------------------------------------------------------

/// The URI `CreateNamespace` is bound to (`PUT /namespaces/{tableBucketARN}`), from that
/// model's `@http` trait — the same URI `ListNamespaces` reads the bucket's namespaces off.
const S3TABLES_NAMESPACES_URI: &str = "/namespaces";

/// The operation that create is, as Amazon S3 Tables' own model names it.
const S3TABLES_CREATE_NAMESPACE: &str = "CreateNamespace";

/// The member `CreateNamespace` takes the namespace's name as: a `NamespaceList`
/// (`@length(min: 1, max: 1)`), so one name travels as a one-element list — and the same
/// member is what `GetNamespace` answers it under.
const S3TABLES_NAMESPACE_MEMBER: &str = "namespace";

/// Create the namespace an `AWS::S3Tables::Namespace` declares, in the table bucket its
/// `TableBucketARN` names — so a client that deployed the stack and then calls
/// `s3tables ListNamespaces` on that bucket, or `CreateTable` in that namespace, reaches the
/// namespace the stack reported created rather than a `NotFoundException` for one nothing
/// made.
///
/// Both of the type's properties ARE its identity ([`S3TABLES_NAMESPACE_IDENTITY`]): the
/// bucket's ARN, which is what that service keys a table bucket by, and the namespace's own
/// name, which `CreateNamespace` takes as the one-element `NamespaceList` its model declares.
/// The type publishes no attribute of its own and its physical id is that pair
/// ([`super::template::composite_identity_properties`]), so the create reports neither back.
///
/// A declaration naming any other property is REFUSED ([`refuse_unmapped_properties`]) rather
/// than deployed with the property dropped.
pub(super) async fn create_namespace(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
) -> Result<Created, Refusal> {
    refuse_unmapped_properties(resource, S3TABLES_NAMESPACE_IDENTITY)?;
    let (table_bucket_arn, namespace) = namespace_identity(resource)?;
    let answered = call_rest_json_named(
        ctx,
        S3TABLES_SIGNING_NAME,
        region,
        S3TABLES_CREATE_NAMESPACE,
        "PUT",
        &namespaces_uri(&table_bucket_arn),
        Some(&serde_json::json!({
            S3TABLES_NAMESPACE_MEMBER: [namespace.clone()],
        })),
    )
    .await?;
    // That create echoes the namespace it made. A resource is reported created only when the
    // owning service really made THAT namespace, so an answer carrying another one — or none
    // — is a failure rather than a success the stack records.
    if answered_namespace(&answered).as_deref() != Some(namespace.as_str()) {
        return Err(Refusal {
            code: "InternalFailure".to_string(),
            message: format!(
                "Amazon S3 Tables answered {S3TABLES_CREATE_NAMESPACE} without the namespace \
                 {namespace}"
            ),
        });
    }
    Ok(Created::default())
}

/// Delete the namespace a stack created, addressed by the pair Amazon S3 Tables keys one by:
/// the table bucket it lives in and its own name, which together are this resource's physical
/// id.
///
/// A namespace that service no longer holds — and a table bucket it no longer holds, which
/// took the namespace with it — answers `NotFoundException`, judged on the CODE and never on
/// a message that carries the request's own name, and is already in the state the delete asks
/// for. A namespace that still holds tables is NOT deleted (`ConflictException`), and that
/// refusal is what the stack reports.
pub(super) async fn delete_namespace(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
) -> Result<(), Refusal> {
    let (table_bucket_arn, namespace) = namespace_identity(resource)?;
    match call_rest_json(
        ctx,
        S3TABLES_SIGNING_NAME,
        region,
        "DELETE",
        &namespace_uri(&table_bucket_arn, &namespace),
        None,
    )
    .await
    {
        Ok(_) => Ok(()),
        Err(refusal) if refusal.code == S3TABLES_NOT_FOUND => Ok(()),
        Err(refusal) => Err(refusal),
    }
}

/// The namespace's configuration as Amazon S3 Tables reports it, for drift detection:
/// `GetNamespace`'s own record, read by the same pair the delete uses. One it no longer holds
/// (`NotFoundException`) was deleted.
///
/// The one property its read reports under a name this type declares is the namespace's own
/// (`namespace`, answered as the one-element list the model declares, so the name itself is
/// what is reported); the bucket is the handle the read was ADDRESSED by rather than
/// something the answer carries, and a property the read does not report is not evidence of
/// anything ([`super::drift`]).
pub(super) async fn describe_namespace(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
) -> Result<Option<Value>, Refusal> {
    let (table_bucket_arn, namespace) = namespace_identity(resource)?;
    match call_rest_json(
        ctx,
        S3TABLES_SIGNING_NAME,
        region,
        "GET",
        &namespace_uri(&table_bucket_arn, &namespace),
        None,
    )
    .await
    {
        Ok(answer) => {
            let mut reported = Map::new();
            if let Some(name) = answered_namespace(&answer) {
                reported.insert(
                    S3TABLES_NAMESPACE_PROPERTY.to_string(),
                    Value::String(name),
                );
            }
            Ok(Some(Value::Object(reported)))
        }
        Err(refusal) if refusal.code == S3TABLES_NOT_FOUND => Ok(None),
        Err(refusal) => Err(refusal),
    }
}

/// The namespace an answer of that service carries: the single element of the `NamespaceList`
/// both `CreateNamespace` and `GetNamespace` answer it as, or `None` for an answer that
/// carries no one namespace.
fn answered_namespace(answered: &Value) -> Option<String> {
    match answered.get(S3TABLES_NAMESPACE_MEMBER)?.as_array()?.as_slice() {
        [only] => only.as_str().map(ToString::to_string),
        _ => None,
    }
}

/// The pair that identifies one namespace: the table bucket holding it and its own name, both
/// of them required properties of the type and both read off the resource's own declaration.
///
/// A declaration missing either names no namespace that could be created or addressed, so it
/// is refused here rather than with a request Amazon S3 Tables would reject.
fn namespace_identity(resource: &StoredResource) -> Result<(String, String), Refusal> {
    Ok((
        required_property(resource, S3TABLES_TABLE_BUCKET_ARN_ATTRIBUTE)?,
        required_property(resource, S3TABLES_NAMESPACE_PROPERTY)?,
    ))
}

/// The URI the namespaces OF one table bucket are bound to
/// (`/namespaces/{tableBucketARN}`), with the ARN written as the single path segment that
/// `@httpLabel` is ([`percent_encoded`]).
fn namespaces_uri(table_bucket_arn: &str) -> String {
    format!(
        "{S3TABLES_NAMESPACES_URI}/{}",
        percent_encoded(table_bucket_arn)
    )
}

/// The URI that addresses ONE namespace (`/namespaces/{tableBucketARN}/{namespace}`): the two
/// `@httpLabel`s of every operation on one, each percent-encoded, as a non-greedy label is
/// sent — a table bucket ARN carries both `:` and `/`, so it reaches that service as one
/// value rather than as extra URI structure.
fn namespace_uri(table_bucket_arn: &str, namespace: &str) -> String {
    format!(
        "{}/{}",
        namespaces_uri(table_bucket_arn),
        percent_encoded(namespace)
    )
}

// ---------------------------------------------------------------------------
// Amazon S3 Tables: AWS::S3Tables::Table
// ---------------------------------------------------------------------------

/// The URI the tables OF one table bucket are bound to (`/tables/{tableBucketARN}`), from
/// that model's `@http` traits: `CreateTable` is `PUT /tables/{tableBucketARN}/{namespace}`,
/// `DeleteTable` and `PutTableMaintenanceConfiguration` address one table under it, and
/// `ListTables` reads the bucket's tables off it.
const S3TABLES_TABLES_URI: &str = "/tables";

/// The URI `GetTable` is bound to (`GET /get-table`), which is no path under the bucket at
/// all: that read takes every member as a QUERY parameter, so a table is read by the ARN
/// Amazon S3 Tables minted for it through [`S3TABLES_TABLE_ARN_QUERY`].
const S3TABLES_GET_TABLE_URI: &str = "/get-table";

/// The query parameter `GetTable` binds a table's own ARN as (`tableArn`, the spelling that
/// operation's input uses).
const S3TABLES_TABLE_ARN_QUERY: &str = "tableArn";

/// The operations this type's arms call, as Amazon S3 Tables' own model names them.
const S3TABLES_CREATE_TABLE: &str = "CreateTable";
const S3TABLES_GET_TABLE: &str = "GetTable";
const S3TABLES_PUT_TABLE_MAINTENANCE_CONFIGURATION: &str = "PutTableMaintenanceConfiguration";

/// Every property `AWS::S3Tables::Table` publishes that these arms carry to Amazon S3
/// Tables: the bucket and the namespace that locate the table, which are two of
/// `CreateTable`'s `@httpLabel`s, its own name and open table format, which are that create's
/// `name` and `format` members, the Iceberg metadata the create writes as the table's first
/// metadata file — or the switch that asks for a table without any — and the two maintenance
/// tasks, which are no member of that create at all but a
/// `PutTableMaintenanceConfiguration` each ([`S3TABLES_TABLE_MAINTENANCE`]).
///
/// A declaration naming anything else is REFUSED ([`refuse_unmapped_properties`]) rather than
/// deployed with the property dropped, so a stack never reports a table configured
/// differently from its declaration.
const S3TABLES_TABLE_PROPERTIES: &[&str] = &[
    S3TABLES_TABLE_BUCKET_ARN_ATTRIBUTE,
    S3TABLES_NAMESPACE_PROPERTY,
    S3TABLES_TABLE_NAME_PROPERTY,
    S3TABLES_OPEN_TABLE_FORMAT,
    S3TABLES_ICEBERG_METADATA,
    S3TABLES_WITHOUT_METADATA,
    S3TABLES_COMPACTION,
    S3TABLES_SNAPSHOT_MANAGEMENT,
];

/// The property that type states the table's open table format as, which `CreateTable` takes
/// as its `format` member (`OpenTableFormat`, `@required`).
pub(in crate::state) const S3TABLES_OPEN_TABLE_FORMAT: &str = "OpenTableFormat";

/// The property that type states the table's Iceberg metadata as, which `CreateTable` takes
/// as the `iceberg` member of its `TableMetadata` union.
pub(in crate::state) const S3TABLES_ICEBERG_METADATA: &str = "IcebergMetadata";

/// The property that type asks for a table with NO metadata file with, which carries no
/// member of that create: a create that sends no `metadata` is exactly the table without one
/// ("a table carries a metadata file only once one exists for it"), so what this property
/// does is leave the member out.
pub(in crate::state) const S3TABLES_WITHOUT_METADATA: &str = "WithoutMetadata";

/// The value that switch is stated as, which is the only one it takes.
const S3TABLES_WITHOUT_METADATA_YES: &str = "Yes";

/// The members the metadata declaration nests the table's columns under: that type publishes
/// the schema under `IcebergSchema` and its columns under `SchemaFieldList`, while
/// `IcebergMetadata`'s own members are `schema` and `fields`
/// (`smithy_query(query="shape", shape="IcebergMetadata,IcebergSchema")` on that service's
/// model).
const S3TABLES_ICEBERG_SCHEMA: &str = "IcebergSchema";
const S3TABLES_SCHEMA_FIELD_LIST: &str = "SchemaFieldList";
const S3TABLES_ICEBERG_METADATA_MEMBER: &str = "iceberg";
const S3TABLES_SCHEMA_MEMBER: &str = "schema";
const S3TABLES_FIELDS_MEMBER: &str = "fields";

/// One declared column against the members `SchemaField` spells them with: that type
/// publishes the name and the type with the upper-case initial CloudFormation spells members
/// with, while that structure's own members are `name` and `type`
/// (`smithy_query(query="shape", shape="SchemaField")`).
const S3TABLES_SCHEMA_FIELD_MEMBERS: &[(&str, &str)] = &[("Name", "name"), ("Type", "type")];

/// The remaining member of that structure, which is a BOOLEAN rather than text
/// (`SchemaField$required`, "whether values are required for each row in this field").
const S3TABLES_SCHEMA_FIELD_REQUIRED: &str = "Required";
const S3TABLES_SCHEMA_FIELD_REQUIRED_MEMBER: &str = "required";

/// One maintenance task `AWS::S3Tables::Table` publishes a property for, and how it reaches
/// Amazon S3 Tables.
#[derive(Clone, Copy, Debug)]
struct MaintenanceTask {
    /// The property that type states the task under.
    property: &'static str,
    /// The `TableMaintenanceType` that applies it, which is both the `{type}` label of
    /// `PutTableMaintenanceConfiguration`'s URI and the member of the
    /// `TableMaintenanceSettings` union the task's settings travel in.
    maintenance_type: &'static str,
    /// The counts the property states, against the members the task's own settings structure
    /// spells them with (`smithy_query(query="shape",
    /// shape="IcebergCompactionSettings,IcebergSnapshotManagementSettings")`).
    counts: &'static [(&'static str, &'static str)],
}

/// The two maintenance tasks that type publishes, each as the put that applies it.
const S3TABLES_TABLE_MAINTENANCE: &[MaintenanceTask] = &[
    MaintenanceTask {
        property: S3TABLES_COMPACTION,
        maintenance_type: "icebergCompaction",
        counts: &[("TargetFileSizeMB", "targetFileSizeMB")],
    },
    MaintenanceTask {
        property: S3TABLES_SNAPSHOT_MANAGEMENT,
        maintenance_type: "icebergSnapshotManagement",
        counts: &[
            ("MinSnapshotsToKeep", "minSnapshotsToKeep"),
            ("MaxSnapshotAgeHours", "maxSnapshotAgeHours"),
        ],
    },
];

/// The two properties those tasks are declared under.
const S3TABLES_COMPACTION: &str = "Compaction";
const S3TABLES_SNAPSHOT_MANAGEMENT: &str = "SnapshotManagement";

/// Create the table an `AWS::S3Tables::Table` declares, in the namespace of the table bucket
/// its declaration names — so a client that deployed the stack and then calls
/// `s3tables GetTable` with the ARN the stack publishes, or `ListTables` on that bucket,
/// reads the table the stack reported created rather than a `NotFoundException` for one
/// nothing made.
///
/// `CreateTable` "creates a new table associated with the given namespace in a table bucket",
/// and Amazon S3 Tables MINTS the table's ARN: its `table/<id>` segment carries an id of that
/// service's own, so the ARN cannot be computed from the declaration. It is this resource's
/// physical id and its published `TableARN` alike, both taken from that create's own answer
/// — and the two values the type publishes beside it, the version token and the warehouse
/// location, are read back off that service's own record of the table, so every value the
/// stack reports for it is one Amazon S3 Tables really holds.
///
/// The two maintenance tasks the declaration states reach that service through the put it
/// publishes for them ([`put_table_maintenance`]), made right after the create, so the table
/// a completed stack publishes runs the compaction and the snapshot management its
/// declaration asked for.
///
/// The tags CloudFormation gives the resource travel on that create, which takes a tag MAP of
/// its own (`CreateTable$tags`, "a map of user-defined tags that you would like to apply to
/// the table that you are creating") — merged through the ONE reading of the declared and the
/// propagated halves this provisioner has ([`tags_of`]), exactly as the table bucket's create
/// above does it — so `s3tables ListTagsForResource` on the ARN the stack publishes answers
/// with the stack's own tags.
pub(super) async fn create_table(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    propagated: &[(String, String)],
) -> Result<Created, Refusal> {
    refuse_unmapped_properties(resource, S3TABLES_TABLE_PROPERTIES)?;
    let (table_bucket_arn, namespace, name) = table_place(resource)?;
    let mut request = Map::new();
    request.insert("name".to_string(), Value::String(name.clone()));
    request.insert(
        "format".to_string(),
        Value::String(required_property(resource, S3TABLES_OPEN_TABLE_FORMAT)?),
    );
    if let Some(metadata) = declared_table_metadata(resource)? {
        request.insert("metadata".to_string(), metadata);
    }
    let tags = tags_as_map(&tags_of(&resource.properties, propagated));
    if !tags.is_empty() {
        request.insert("tags".to_string(), Value::Object(tags));
    }
    let answered = call_rest_json_named(
        ctx,
        S3TABLES_SIGNING_NAME,
        region,
        S3TABLES_CREATE_TABLE,
        "PUT",
        &namespace_tables_uri(&table_bucket_arn, &namespace),
        Some(&Value::Object(request)),
    )
    .await?;
    let table_arn = answered
        .get("tableARN")
        .and_then(Value::as_str)
        .filter(|arn| !arn.is_empty())
        .ok_or_else(|| Refusal {
            code: "InternalFailure".to_string(),
            message: format!(
                "Amazon S3 Tables answered {S3TABLES_CREATE_TABLE} without a tableARN"
            ),
        })?
        .to_string();
    // The table EXISTS from here on, so a step that fails after the create takes it back
    // out: a create that failed reports no resource, and a table left behind in the
    // namespace would also keep the stack's own rollback from deleting that namespace. The
    // compensating delete is best effort — what the stack reports is the refusal that failed
    // the create, not whatever the cleanup answered.
    match configured_table(ctx, region, resource, (&table_bucket_arn, &namespace, &name), &table_arn)
        .await
    {
        Ok(attributes) => Ok(Created {
            physical_resource_id: Some(table_arn),
            attributes,
        }),
        Err(refusal) => {
            let _ = delete_table(ctx, region, resource).await;
            Err(refusal)
        }
    }
}

/// Finish the table the create just made: write the maintenance configurations its
/// declaration states, and report the attributes the type publishes for it.
///
/// Everything here is about a table that EXISTS, which is why it is one step: its caller
/// takes the table back out if any of it fails.
///
/// The two values the type publishes beside the ARN are Amazon S3 Tables' own
/// (`GetTable$versionToken` and `GetTable$warehouseLocation`, both `@required`), so they are
/// read off that service's own record of the table rather than computed here — and a table its
/// read does not answer is a table nothing created, which is a failure rather than a resource
/// the stack reports.
async fn configured_table(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    place: (&str, &str, &str),
    table_arn: &str,
) -> Result<BTreeMap<String, String>, Refusal> {
    for task in S3TABLES_TABLE_MAINTENANCE {
        if let Some(declared) = resource.properties.get(task.property) {
            put_table_maintenance(ctx, region, place, task, declared).await?;
        }
    }
    let record = read_table(ctx, region, table_arn).await?.ok_or_else(|| Refusal {
        code: "InternalFailure".to_string(),
        message: format!("Amazon S3 Tables answered {S3TABLES_GET_TABLE} with no table"),
    })?;
    let mut attributes: BTreeMap<String, String> =
        super::template::arn_attributes(&resource.resource_type, table_arn)
            .into_iter()
            .collect();
    for (attribute, member) in [
        (S3TABLES_TABLE_VERSION_TOKEN_ATTRIBUTE, "versionToken"),
        (
            S3TABLES_TABLE_WAREHOUSE_LOCATION_ATTRIBUTE,
            "warehouseLocation",
        ),
    ] {
        let reported = record
            .get(member)
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| Refusal {
                code: "InternalFailure".to_string(),
                message: format!(
                    "Amazon S3 Tables answered {S3TABLES_GET_TABLE} without a {member}"
                ),
            })?;
        attributes.insert(attribute.to_string(), reported.to_string());
    }
    Ok(attributes)
}

/// Apply a CHANGED `AWS::S3Tables::Table` declaration to the table the stack already has,
/// through the one call Amazon S3 Tables publishes for a property of a table that exists.
///
/// `PutTableMaintenanceConfiguration` "creates a new maintenance configuration or replaces an
/// existing maintenance configuration for a table", so a changed `Compaction` or
/// `SnapshotManagement` — another status, another target file size, another snapshot bound —
/// is applied to the table the stack created rather than replacing it: the resource keeps the
/// ARN that is its physical id and the table keeps its data.
///
/// Everything else about a table is fixed when it is created
/// ([`super::template::replacement_properties`]), which a change to replaces the resource
/// before this is reached. A declaration that DROPS a maintenance block S3 Tables publishes
/// no call to remove is reported as a change that was NOT applied rather than as a success
/// that dropped it.
pub(super) async fn update_table(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    declared: &Value,
) -> Result<Option<Created>, Refusal> {
    if table_fixed_properties(&resource.properties) != table_fixed_properties(declared) {
        return Ok(None);
    }
    let (table_bucket_arn, namespace, name) = table_place(resource)?;
    for task in S3TABLES_TABLE_MAINTENANCE {
        let held = resource.properties.get(task.property);
        let now = declared.get(task.property);
        if held == now {
            continue;
        }
        let Some(now) = now else {
            return Ok(None);
        };
        put_table_maintenance(
            ctx,
            region,
            (&table_bucket_arn, &namespace, &name),
            task,
            now,
        )
        .await?;
    }
    Ok(Some(Created::default()))
}

/// One table declaration less the properties a call of their own carries: the half of it no
/// Amazon S3 Tables call can change on a table that already exists, so a declaration that
/// states one of these differently is reported as not applied.
fn table_fixed_properties(properties: &Value) -> Map<String, Value> {
    match properties {
        Value::Object(object) => object
            .iter()
            .filter(|(property, _)| {
                !S3TABLES_TABLE_MAINTENANCE
                    .iter()
                    .any(|task| task.property == property.as_str())
            })
            .map(|(property, value)| (property.clone(), value.clone()))
            .collect(),
        _ => Map::new(),
    }
}

/// Delete the table a stack created, addressed by the three labels every Amazon S3 Tables
/// call on one by place takes: the table bucket, the namespace and the table's own name,
/// which the resource's own declaration carries.
///
/// A table that service no longer holds — and a bucket or a namespace it no longer holds,
/// which took the table with it — answers `NotFoundException`, judged on the CODE and never
/// on a message that carries the request's own name, and is already in the state the delete
/// asks for.
pub(super) async fn delete_table(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
) -> Result<(), Refusal> {
    let (table_bucket_arn, namespace, name) = table_place(resource)?;
    match call_rest_json(
        ctx,
        S3TABLES_SIGNING_NAME,
        region,
        "DELETE",
        &table_uri(&table_bucket_arn, &namespace, &name),
        None,
    )
    .await
    {
        Ok(_) => Ok(()),
        Err(refusal) if refusal.code == S3TABLES_NOT_FOUND => Ok(()),
        Err(refusal) => Err(refusal),
    }
}

/// The table's configuration as Amazon S3 Tables reports it, for drift detection:
/// `GetTable`'s own record, read by the ARN that service minted — this resource's physical
/// id. One it no longer holds (`NotFoundException`) was deleted.
///
/// The properties its read reports under the names this type declares are the table's own
/// name and the namespace holding it (answered as the one-element list the model declares, so
/// the name itself is what is reported); the bucket is the ARN the table's own nests inside
/// rather than something the answer carries, and a property the read does not report is not
/// evidence of anything ([`super::drift`]).
pub(super) async fn describe_table(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<Option<Value>, Refusal> {
    let Some(record) = read_table(ctx, region, physical_resource_id).await? else {
        return Ok(None);
    };
    let mut reported = Map::new();
    if let Some(name) = record.get("name") {
        reported.insert(S3TABLES_TABLE_NAME_PROPERTY.to_string(), name.clone());
    }
    if let Some(namespace) = answered_namespace(&record) {
        reported.insert(
            S3TABLES_NAMESPACE_PROPERTY.to_string(),
            Value::String(namespace),
        );
    }
    Ok(Some(Value::Object(reported)))
}

/// Amazon S3 Tables' own record of the table of `table_arn`, through the read that addresses
/// one by its ARN (`GetTable`, which takes every member as a query parameter). `None` for a
/// table that service does not hold (`NotFoundException`).
async fn read_table(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    table_arn: &str,
) -> Result<Option<Value>, Refusal> {
    let uri = format!(
        "{S3TABLES_GET_TABLE_URI}?{S3TABLES_TABLE_ARN_QUERY}={}",
        percent_encoded(table_arn)
    );
    match call_rest_json_named(
        ctx,
        S3TABLES_SIGNING_NAME,
        region,
        S3TABLES_GET_TABLE,
        "GET",
        &uri,
        None,
    )
    .await
    {
        Ok(record) => Ok(Some(record)),
        Err(refusal) if refusal.code == S3TABLES_NOT_FOUND => Ok(None),
        Err(refusal) => Err(refusal),
    }
}

/// Write one maintenance configuration a declaration states onto the table `place` locates,
/// through the put Amazon S3 Tables publishes for a table's maintenance.
///
/// That one call "creates a new maintenance configuration or replaces an existing maintenance
/// configuration for a table", so it is each of these properties' path at CREATE and at
/// UPDATE alike — and the configuration a later `GetTableMaintenanceConfiguration` reports
/// for the task is exactly what the declaration asked for.
async fn put_table_maintenance(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    place: (&str, &str, &str),
    task: &MaintenanceTask,
    declared: &Value,
) -> Result<(), Refusal> {
    let (table_bucket_arn, namespace, name) = place;
    let value = table_maintenance_value(task, declared)?;
    let uri = format!(
        "{}/{S3TABLES_MAINTENANCE_SEGMENT}/{}",
        table_uri(table_bucket_arn, namespace, name),
        task.maintenance_type
    );
    call_rest_json_named(
        ctx,
        S3TABLES_SIGNING_NAME,
        region,
        S3TABLES_PUT_TABLE_MAINTENANCE_CONFIGURATION,
        "PUT",
        &uri,
        Some(&serde_json::json!({ S3TABLES_MAINTENANCE_VALUE_MEMBER: value })),
    )
    .await
    .map(|_answered| ())
}

/// The `TableMaintenanceConfigurationValue` one maintenance declaration states: the task's
/// `status`, and its `settings` — the `TableMaintenanceSettings` union, whose member is the
/// task itself and carries the counts the declaration spells with an upper-case initial.
///
/// A member the declaration leaves out is not sent, so the task runs it under the setting
/// Amazon S3 Tables itself decides; a declaration that is no structure at all states no
/// configuration this property can carry and is refused rather than deployed as an empty one.
fn table_maintenance_value(task: &MaintenanceTask, declared: &Value) -> Result<Value, Refusal> {
    let Some(stated) = declared.as_object() else {
        return Err(Refusal {
            code: "ValidationException".to_string(),
            message: format!(
                "the {property} property of {S3TABLES_TABLE} states a \
                 {S3TABLES_MAINTENANCE_STATUS} and the settings of the task",
                property = task.property,
            ),
        });
    };
    let mut settings = Map::new();
    let maintenance_type = task.maintenance_type;
    for (stated_property, member) in task.counts {
        if let Some(count) = stated.get(*stated_property) {
            // Each count is an INTEGER member of that settings structure, so a template that
            // states one as the text a parameter reference resolves to carries the number
            // itself; a value that is no number travels as written, and that service's own
            // refusal of it is what the stack reports.
            settings.insert(
                (*member).to_string(),
                declared_number(count).unwrap_or_else(|| count.clone()),
            );
        }
    }
    let mut value = Map::new();
    if let Some(status) = stated.get(S3TABLES_MAINTENANCE_STATUS) {
        value.insert(
            S3TABLES_MAINTENANCE_STATUS_MEMBER.to_string(),
            Value::String(maintenance_status(&attribute_text(status))),
        );
    }
    if !settings.is_empty() {
        value.insert(
            S3TABLES_MAINTENANCE_SETTINGS_MEMBER.to_string(),
            serde_json::json!({ maintenance_type: Value::Object(settings) }),
        );
    }
    Ok(Value::Object(value))
}

/// The `TableMetadata` an `AWS::S3Tables::Table` declaration states, or `None` for one that
/// asks for a table WITHOUT a metadata file — the create then sends no `metadata` member,
/// which is exactly the table that has none.
///
/// The declaration nests its columns one level deeper than that union does
/// ([`S3TABLES_ICEBERG_SCHEMA`]), and spells each column's members with the upper-case
/// initial CloudFormation spells members with, so the document is carried onto the members
/// `IcebergMetadata` and `SchemaField` really declare. A declaration that states the metadata
/// as something other than a schema of columns states no metadata this property can carry and
/// is refused rather than deployed as an empty one.
///
/// The two properties state the SAME thing two ways, so a declaration that states both is
/// refused rather than deployed with one of them dropped — and so is one whose
/// `WithoutMetadata` is any value but the single one that property admits.
fn declared_table_metadata(resource: &StoredResource) -> Result<Option<Value>, Refusal> {
    let declared = resource.properties.get(S3TABLES_ICEBERG_METADATA);
    let without_metadata = match resource.properties.get(S3TABLES_WITHOUT_METADATA) {
        None => false,
        Some(stated) if attribute_text(stated).eq_ignore_ascii_case(S3TABLES_WITHOUT_METADATA_YES) => {
            true
        }
        Some(_) => {
            return Err(Refusal {
                code: "ValidationException".to_string(),
                message: format!(
                    "the {S3TABLES_WITHOUT_METADATA} property of {S3TABLES_TABLE} states \
                     {S3TABLES_WITHOUT_METADATA_YES}"
                ),
            })
        }
    };
    if without_metadata && declared.is_some() {
        return Err(Refusal {
            code: "ValidationException".to_string(),
            message: format!(
                "{S3TABLES_TABLE} states the {S3TABLES_ICEBERG_METADATA} property or the \
                 {S3TABLES_WITHOUT_METADATA} property, not both"
            ),
        });
    }
    let Some(declared) = declared else {
        return Ok(None);
    };
    let fields = declared
        .get(S3TABLES_ICEBERG_SCHEMA)
        .and_then(|schema| schema.get(S3TABLES_SCHEMA_FIELD_LIST))
        .and_then(Value::as_array)
        .ok_or_else(|| Refusal {
            code: "ValidationException".to_string(),
            message: format!(
                "the {S3TABLES_ICEBERG_METADATA} property of {S3TABLES_TABLE} states an \
                 {S3TABLES_ICEBERG_SCHEMA} whose {S3TABLES_SCHEMA_FIELD_LIST} are the \
                 table's columns"
            ),
        })?;
    let columns: Vec<Value> = fields.iter().map(schema_field).collect();
    Ok(Some(serde_json::json!({
        S3TABLES_ICEBERG_METADATA_MEMBER: {
            S3TABLES_SCHEMA_MEMBER: { S3TABLES_FIELDS_MEMBER: columns },
        },
    })))
}

/// One declared column as the `SchemaField` that create takes: its name and its type under
/// the members that structure spells them with, and the flag that says whether the column
/// admits null values.
fn schema_field(declared: &Value) -> Value {
    let mut field = Map::new();
    if let Some(stated) = declared.as_object() {
        copy_members(stated, S3TABLES_SCHEMA_FIELD_MEMBERS, &mut field);
        if let Some(required) = stated.get(S3TABLES_SCHEMA_FIELD_REQUIRED) {
            // That member is a BOOLEAN, so a template that states the flag as the text a
            // parameter reference resolves to carries the flag itself; a value that is no
            // boolean travels as written, and that service's own refusal of it is what the
            // stack reports.
            field.insert(
                S3TABLES_SCHEMA_FIELD_REQUIRED_MEMBER.to_string(),
                declared_flag(stated, S3TABLES_SCHEMA_FIELD_REQUIRED)
                    .map_or_else(|| required.clone(), Value::Bool),
            );
        }
    }
    Value::Object(field)
}

/// The triple that locates one table: the table bucket holding it, the namespace inside that
/// bucket, and its own name — the three `@httpLabel`s every Amazon S3 Tables operation that
/// addresses a table by place binds, and three required properties of the type.
///
/// A declaration missing one of them names no table that could be created or addressed, so it
/// is refused here rather than with a request Amazon S3 Tables would reject.
fn table_place(resource: &StoredResource) -> Result<(String, String, String), Refusal> {
    Ok((
        required_property(resource, S3TABLES_TABLE_BUCKET_ARN_ATTRIBUTE)?,
        required_property(resource, S3TABLES_NAMESPACE_PROPERTY)?,
        required_property(resource, S3TABLES_TABLE_NAME_PROPERTY)?,
    ))
}

/// The URI the tables of ONE namespace are bound to
/// (`/tables/{tableBucketARN}/{namespace}`), with each `@httpLabel` written as the single
/// path segment one is ([`percent_encoded`]).
fn namespace_tables_uri(table_bucket_arn: &str, namespace: &str) -> String {
    format!(
        "{S3TABLES_TABLES_URI}/{}/{}",
        percent_encoded(table_bucket_arn),
        percent_encoded(namespace)
    )
}

/// The URI that addresses ONE table (`/tables/{tableBucketARN}/{namespace}/{name}`): the
/// three `@httpLabel`s of every operation that addresses a table by place, each
/// percent-encoded, as a non-greedy label is sent — a table bucket ARN carries both `:` and
/// `/`, so it reaches that service as one value rather than as extra URI structure.
fn table_uri(table_bucket_arn: &str, namespace: &str, name: &str) -> String {
    format!(
        "{}/{}",
        namespace_tables_uri(table_bucket_arn, namespace),
        percent_encoded(name)
    )
}

// ---------------------------------------------------------------------------
// Amazon S3 Tables: AWS::S3Tables::TableBucketPolicy and AWS::S3Tables::TablePolicy
// ---------------------------------------------------------------------------

/// The segment the resource policy of a table bucket or of a table hangs off, which is the
/// last segment of every URI Amazon S3 Tables binds a policy call to
/// (`/buckets/{tableBucketARN}/policy`, `/tables/{tableBucketARN}/{namespace}/{name}/policy`).
const S3TABLES_POLICY_SEGMENT: &str = "policy";

/// The member each of those puts takes the document as (`resourcePolicy`, `@required`), and
/// the one each of the reads answers it under.
const S3TABLES_RESOURCE_POLICY_MEMBER: &str = "resourcePolicy";

/// The operations these arms call, as Amazon S3 Tables' own model names them.
const S3TABLES_PUT_TABLE_BUCKET_POLICY: &str = "PutTableBucketPolicy";
const S3TABLES_PUT_TABLE_POLICY: &str = "PutTablePolicy";

/// Every property `AWS::S3Tables::TableBucketPolicy` publishes: the table bucket whose policy
/// the resource IS — which is its own identity ([`super::template::composite_identity_properties`])
/// and the `tableBucketARN` label the put is bound to — and the document itself.
const S3TABLES_TABLE_BUCKET_POLICY_PROPERTIES: &[&str] = &[
    S3TABLES_TABLE_BUCKET_ARN_ATTRIBUTE,
    S3TABLES_RESOURCE_POLICY_PROPERTY,
];

/// Every property `AWS::S3Tables::TablePolicy` publishes, which is that pair for a TABLE: the
/// ARN of the table whose policy it is, and the document.
const S3TABLES_TABLE_POLICY_PROPERTIES: &[&str] =
    &[S3TABLES_TABLE_ARN_ATTRIBUTE, S3TABLES_RESOURCE_POLICY_PROPERTY];

/// Attach the policy an `AWS::S3Tables::TableBucketPolicy` declares to the table bucket its
/// `TableBucketARN` names, so a client that deployed the stack reads the document the template
/// declared out of `GetTableBucketPolicy` rather than a bucket carrying no policy at all.
///
/// The resource IS that bucket's policy: `PutTableBucketPolicy` "creates a new maintenance
/// configuration or replaces" nothing of the sort — it "attaches a resource-based policy
/// document" to the bucket the call addresses — so the bucket's ARN is what identifies the
/// resource ([`super::template::composite_identity_properties`]) and what every call of this
/// arm takes.
pub(super) async fn put_table_bucket_policy(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
) -> Result<Created, Refusal> {
    refuse_unmapped_properties(resource, S3TABLES_TABLE_BUCKET_POLICY_PROPERTIES)?;
    set_table_bucket_policy(ctx, region, &resource.properties).await
}

/// `PutTableBucketPolicy` with the bucket and the document `properties` declares — the call
/// behind both this type's create and its update: the put replaces whatever policy the bucket
/// already carries, which is exactly what a changed declaration asks for.
pub(super) async fn set_table_bucket_policy(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    properties: &Value,
) -> Result<Created, Refusal> {
    let table_bucket_arn = declared_policy_target(properties, S3TABLES_TABLE_BUCKET_ARN_ATTRIBUTE)?;
    let document = declared_resource_policy(properties)?;
    call_rest_json_named(
        ctx,
        S3TABLES_SIGNING_NAME,
        region,
        S3TABLES_PUT_TABLE_BUCKET_POLICY,
        "PUT",
        &table_bucket_policy_uri(&table_bucket_arn),
        Some(&serde_json::json!({ S3TABLES_RESOURCE_POLICY_MEMBER: document })),
    )
    .await?;
    Ok(Created::default())
}

/// Remove the policy a stack attached from the table bucket it named. A bucket that carries no
/// policy, and a bucket Amazon S3 Tables no longer holds, are both already in the state the
/// delete asks for (`NotFoundException`, judged on the CODE).
pub(super) async fn delete_table_bucket_policy(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
) -> Result<(), Refusal> {
    let table_bucket_arn =
        declared_policy_target(&resource.properties, S3TABLES_TABLE_BUCKET_ARN_ATTRIBUTE)?;
    match call_rest_json(
        ctx,
        S3TABLES_SIGNING_NAME,
        region,
        "DELETE",
        &table_bucket_policy_uri(&table_bucket_arn),
        None,
    )
    .await
    {
        Ok(_) => Ok(()),
        Err(refusal) if refusal.code == S3TABLES_NOT_FOUND => Ok(()),
        Err(refusal) => Err(refusal),
    }
}

/// The policy the table bucket carries NOW, for drift detection: the document
/// `GetTableBucketPolicy` answers, reported under the property name this type spells it with.
/// A bucket that carries no policy, or that Amazon S3 Tables no longer holds, is a resource
/// that is gone.
pub(super) async fn describe_table_bucket_policy(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
) -> Result<Option<Value>, Refusal> {
    let table_bucket_arn =
        declared_policy_target(&resource.properties, S3TABLES_TABLE_BUCKET_ARN_ATTRIBUTE)?;
    let answered = match call_rest_json(
        ctx,
        S3TABLES_SIGNING_NAME,
        region,
        "GET",
        &table_bucket_policy_uri(&table_bucket_arn),
        None,
    )
    .await
    {
        Ok(answer) => answer,
        Err(refusal) if refusal.code == S3TABLES_NOT_FOUND => return Ok(None),
        Err(refusal) => return Err(refusal),
    };
    Ok(Some(reported_policy(
        S3TABLES_TABLE_BUCKET_ARN_ATTRIBUTE,
        &table_bucket_arn,
        &answered,
    )))
}

/// Attach the policy an `AWS::S3Tables::TablePolicy` declares to the table its `TableARN`
/// names, so a client that deployed the stack reads the document the template declared out of
/// `GetTablePolicy`.
///
/// `PutTablePolicy` addresses a table by PLACE — the three `@httpLabel`s of its URI — while
/// this type names the table by the ARN that service minted for it, which is the resource's own
/// identity. So the place is read off the table itself ([`table_policy_place`]): the bucket its
/// ARN nests inside, and the namespace and name `GetTable` reports for it.
pub(super) async fn put_table_policy(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
) -> Result<Created, Refusal> {
    refuse_unmapped_properties(resource, S3TABLES_TABLE_POLICY_PROPERTIES)?;
    set_table_policy(ctx, region, &resource.properties).await
}

/// `PutTablePolicy` with the table and the document `properties` declares — the call behind
/// both this type's create and its update, which replaces whatever policy the table already
/// carries.
///
/// A table Amazon S3 Tables does not hold is the refusal that service answers a policy call on
/// one with, rather than a success: a resource is reported created only where the policy really
/// landed on a table.
pub(super) async fn set_table_policy(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    properties: &Value,
) -> Result<Created, Refusal> {
    let document = declared_resource_policy(properties)?;
    let table_arn = declared_policy_target(properties, S3TABLES_TABLE_ARN_ATTRIBUTE)?;
    let (table_bucket_arn, namespace, name) = table_policy_place(ctx, region, &table_arn)
        .await?
        .ok_or_else(|| Refusal {
            code: S3TABLES_NOT_FOUND.to_string(),
            message: S3TABLES_TABLE_POLICY_NO_TABLE.to_string(),
        })?;
    call_rest_json_named(
        ctx,
        S3TABLES_SIGNING_NAME,
        region,
        S3TABLES_PUT_TABLE_POLICY,
        "PUT",
        &table_policy_uri(&table_bucket_arn, &namespace, &name),
        Some(&serde_json::json!({ S3TABLES_RESOURCE_POLICY_MEMBER: document })),
    )
    .await?;
    Ok(Created::default())
}

/// How this provisioner states a table policy whose table Amazon S3 Tables does not hold: the
/// resource is that table's policy, so there is nothing to attach it to. The sentence carries
/// nothing of the request.
const S3TABLES_TABLE_POLICY_NO_TABLE: &str =
    "Amazon S3 Tables holds no table for the TableARN this policy is declared on";

/// Remove the policy a stack attached from the table it named. A table that carries no policy,
/// and a table — or a bucket — Amazon S3 Tables no longer holds, are each already in the state
/// the delete asks for.
pub(super) async fn delete_table_policy(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
) -> Result<(), Refusal> {
    let table_arn = declared_policy_target(&resource.properties, S3TABLES_TABLE_ARN_ATTRIBUTE)?;
    let Some((table_bucket_arn, namespace, name)) =
        table_policy_place(ctx, region, &table_arn).await?
    else {
        return Ok(());
    };
    match call_rest_json(
        ctx,
        S3TABLES_SIGNING_NAME,
        region,
        "DELETE",
        &table_policy_uri(&table_bucket_arn, &namespace, &name),
        None,
    )
    .await
    {
        Ok(_) => Ok(()),
        Err(refusal) if refusal.code == S3TABLES_NOT_FOUND => Ok(()),
        Err(refusal) => Err(refusal),
    }
}

/// The policy the table carries NOW, for drift detection: the document `GetTablePolicy`
/// answers. A table that carries no policy, or that Amazon S3 Tables no longer holds, is a
/// resource that is gone.
pub(super) async fn describe_table_policy(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
) -> Result<Option<Value>, Refusal> {
    let table_arn = declared_policy_target(&resource.properties, S3TABLES_TABLE_ARN_ATTRIBUTE)?;
    let Some((table_bucket_arn, namespace, name)) =
        table_policy_place(ctx, region, &table_arn).await?
    else {
        return Ok(None);
    };
    let answered = match call_rest_json(
        ctx,
        S3TABLES_SIGNING_NAME,
        region,
        "GET",
        &table_policy_uri(&table_bucket_arn, &namespace, &name),
        None,
    )
    .await
    {
        Ok(answer) => answer,
        Err(refusal) if refusal.code == S3TABLES_NOT_FOUND => return Ok(None),
        Err(refusal) => return Err(refusal),
    };
    Ok(Some(reported_policy(
        S3TABLES_TABLE_ARN_ATTRIBUTE,
        &table_arn,
        &answered,
    )))
}

/// The place Amazon S3 Tables addresses the table of `table_arn` by: the ARN of the bucket that
/// ARN nests inside ([`table_bucket_arn_of`]), and the namespace and the name `GetTable`
/// reports for the table.
///
/// `None` for a table that service does not hold, and for a value that is no table ARN at all —
/// neither names a table a policy call could address.
async fn table_policy_place(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    table_arn: &str,
) -> Result<Option<(String, String, String)>, Refusal> {
    let Some(table_bucket_arn) = table_bucket_arn_of(table_arn) else {
        return Ok(None);
    };
    let Some(record) = read_table(ctx, region, table_arn).await? else {
        return Ok(None);
    };
    let (Some(namespace), Some(name)) = (
        answered_namespace(&record),
        record.get("name").and_then(Value::as_str),
    ) else {
        return Err(Refusal {
            code: "InternalFailure".to_string(),
            message: format!(
                "Amazon S3 Tables answered {S3TABLES_GET_TABLE} without the table's place"
            ),
        });
    };
    Ok(Some((
        table_bucket_arn.to_string(),
        namespace,
        name.to_string(),
    )))
}

/// The ARN of the table bucket a table's own ARN nests inside: a table ARN is
/// `…:bucket/<bucket>/table/<id>`, so the bucket's ARN is that ARN up to the table segment —
/// which is the `tableBucketARN` every call that addresses the table by place takes.
///
/// `None` for a value that carries no such segment, which is no table ARN.
fn table_bucket_arn_of(table_arn: &str) -> Option<&str> {
    let (bucket, _) = table_arn.rsplit_once(S3TABLES_TABLE_SEGMENT)?;
    bucket.strip_suffix('/')
}

/// The document a declared policy carries, as the TEXT its put takes: a template states a
/// policy either as the document itself or as the text of one, and that member is a string
/// ([`document_text`]).
///
/// A declaration carrying none states no policy to attach, so there is no resource to write and
/// it is refused here rather than with a request Amazon S3 Tables would reject.
fn declared_resource_policy(properties: &Value) -> Result<String, Refusal> {
    properties
        .get(S3TABLES_RESOURCE_POLICY_PROPERTY)
        .and_then(document_text)
        .filter(|document| !document.is_empty())
        .ok_or_else(|| Refusal {
            code: MISSING_PROPERTY_CODE.to_string(),
            message: format!(
                "an Amazon S3 Tables policy resource declares the \
                 {S3TABLES_RESOURCE_POLICY_PROPERTY} the resource is to carry."
            ),
        })
}

/// The resource a declared policy belongs to, read off the one property that names it: the
/// policy IS that resource's, so a declaration naming none describes no policy at all.
fn declared_policy_target(properties: &Value, property: &str) -> Result<String, Refusal> {
    properties
        .get(property)
        .and_then(scalar_text)
        .filter(|handle| !handle.is_empty())
        .ok_or_else(|| Refusal {
            code: MISSING_PROPERTY_CODE.to_string(),
            message: format!(
                "an Amazon S3 Tables policy resource declares the {property} whose policy it is."
            ),
        })
}

/// One policy read as the property document its type declares: the handle the read was
/// addressed by, and the document the service answered — as the document itself where it is
/// JSON, which is how a template states it.
fn reported_policy(property: &str, handle: &str, answered: &Value) -> Value {
    let document = answered
        .get(S3TABLES_RESOURCE_POLICY_MEMBER)
        .and_then(Value::as_str)
        .and_then(|text| serde_json::from_str(text).ok())
        .unwrap_or(Value::Null);
    serde_json::json!({
        property: handle,
        S3TABLES_RESOURCE_POLICY_PROPERTY: document,
    })
}

/// The URI a table bucket's POLICY is bound to (`/buckets/{tableBucketARN}/policy`).
fn table_bucket_policy_uri(table_bucket_arn: &str) -> String {
    format!(
        "{}/{S3TABLES_POLICY_SEGMENT}",
        table_bucket_uri(table_bucket_arn)
    )
}

/// The URI a table's POLICY is bound to
/// (`/tables/{tableBucketARN}/{namespace}/{name}/policy`).
fn table_policy_uri(table_bucket_arn: &str, namespace: &str, name: &str) -> String {
    format!(
        "{}/{S3TABLES_POLICY_SEGMENT}",
        table_uri(table_bucket_arn, namespace, name)
    )
}
