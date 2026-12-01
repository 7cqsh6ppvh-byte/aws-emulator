// SPDX-License-Identifier: CC0-1.0

//! The per-type provisioning arms of IoT SiteWise's own control plane: the asset model an
//! `AWS::IoTSiteWise::AssetModel` declares. One file of [`super`]'s per-type arms, dispatched
//! to by its `Provisioner`.
//!
//! An asset model is the standardized definition every asset of a kind is created from:
//! `CreateAssetModel` takes the model's name, the property definitions it exposes
//! (attributes, measurements, transforms and metrics), the hierarchies whose children are
//! assets of another model and the composite models it groups, takes no identifier of its own,
//! and answers the `assetModelId` that service drew (a `UUID`) with the `asset-model/<id>` ARN
//! built around it. That id is the value this type's `Ref` returns and the handle
//! `DescribeAssetModel`, `UpdateAssetModel` and `DeleteAssetModel` each address one by, so it
//! becomes the resource's physical id, replacing the stand-in the naming rules computed.
//!
//! ## The declaration, as the owning API takes it
//!
//! Each property of the type is a member of those calls under the same name once its initial
//! is lower-cased ([`camel_cased`] does the nested documents) — with two spellings that are
//! CloudFormation's own rather than that model's:
//!
//! * A property's, a hierarchy's and a composite model's `LogicalId` is a TEMPLATE-LOCAL
//!   handle: the owning API has no member for it, and a formula variable naming one
//!   (`PropertyLogicalId`, `HierarchyLogicalId`) is resolved HERE, against the declarations of
//!   the same resource, onto the member the API does take — the referenced property's or
//!   hierarchy's own NAME, which `VariableValue$propertyId` documents as a value it accepts
//!   ("You can use the property `name` if it's from the same asset model", and the hierarchy's
//!   name for `hierarchyId`). An `…ExternalId` reference travels as the `externalId:` form the
//!   same two members document.
//! * A property's `Type` names which of `PropertyType`'s four members it configures in its own
//!   `TypeName`, and carries that member's document under the matching sibling property — so
//!   `{"TypeName": "Metric", "Metric": {…}}` is that call's `{"metric": {…}}`, and a
//!   `{"TypeName": "Measurement"}` with no sibling is `{"measurement": {}}`.
//!
//! A declaration stating a property, or a member of one of those nested documents, that no arm
//! here carries onto the owning API is REFUSED rather than reported as created without it
//! ([`refuse_unmapped_properties`], [`unmapped_property`]).
//!
//! ## Lifecycle
//!
//! `CreateAssetModel` is asynchronous: it answers the model `CREATING`, a state in which no
//! asset can be created from it, so the resource's creation is held open until that service
//! reports it `ACTIVE` ([`asset_model_readiness`]) and FAILS on the `FAILED` that service
//! settles a definition it does not accept at. `UpdateAssetModel` takes the model's WHOLE
//! definition, so a changed declaration reaches the model in place; the ids that service minted
//! for the properties, hierarchies and composite models it already holds are carried onto that
//! call by NAME ([`held_identities`]), which is what keeps a property's identity — and the
//! assets and formulas that reference it — across a stack update. Its teardown is that
//! service's own `DeleteAssetModel`, and the deletion is finished once it reports the model
//! gone ([`asset_model_removal`]).

use super::*;

/// IoT SiteWise's signing name, from its model (`sigv4Name: iotsitewise`), which speaks
/// `restJson1` — so its calls ride on [`call_rest_json_named`], each on the URI its own
/// operation's `@http` binding declares, naming the operation so a refusal is reported the way
/// that service's own SDK raises it.
const IOTSITEWISE_SIGNING_NAME: &str = "iotsitewise";

/// The collection `CreateAssetModel` is bound to (`POST /asset-models`). ONE model is addressed
/// under it by the id that service minted (`GET`/`PUT`/`DELETE /asset-models/{assetModelId}`).
const ASSET_MODELS_URI: &str = "/asset-models";

/// The collection a resource's TAGS are addressed under, with the resource's ARN as the
/// `resourceArn` query parameter every one of those three calls takes it as.
const SITEWISE_TAGS_URI: &str = "/tags";

/// The operations this module calls, as IoT SiteWise's own model names them.
const CREATE_ASSET_MODEL: &str = "CreateAssetModel";
const UPDATE_ASSET_MODEL: &str = "UpdateAssetModel";
const DELETE_ASSET_MODEL: &str = "DeleteAssetModel";
const DESCRIBE_ASSET_MODEL: &str = "DescribeAssetModel";
const SITEWISE_LIST_TAGS: &str = "ListTagsForResource";
const SITEWISE_TAG_RESOURCE: &str = "TagResource";
const SITEWISE_UNTAG_RESOURCE: &str = "UntagResource";

/// The error code IoT SiteWise answers for a resource it does not hold
/// (`ResourceNotFoundException`, the modelled 404 of its reads, its writes and its tagging
/// calls alike).
const SITEWISE_RESOURCE_NOT_FOUND: &str = "ResourceNotFoundException";

/// Every property the type publishes, which is what a declaration may state.
const MAPPED_PROPERTIES: &[&str] = &[
    COMPOSITE_MODELS_PROPERTY,
    "AssetModelDescription",
    "AssetModelExternalId",
    HIERARCHIES_PROPERTY,
    "AssetModelName",
    PROPERTIES_PROPERTY,
    "AssetModelType",
    "Tags",
];

/// The SCALAR properties both `CreateAssetModel` and `UpdateAssetModel` take as the member of
/// the same name once its initial is lower-cased. `AssetModelType` is on the create alone —
/// that call fixes the kind of model — which is why a declaration restating it replaces the
/// resource ([`super::super::template::replacement_properties`]) and why the update drops it
/// ([`UPDATED_MEMBERS`]).
const ASSET_MODEL_MEMBERS: &[(&str, &str)] = &[
    ("AssetModelDescription", "assetModelDescription"),
    ("AssetModelExternalId", "assetModelExternalId"),
    ("AssetModelName", "assetModelName"),
    ("AssetModelType", "assetModelType"),
];

/// The same table less the one member `UpdateAssetModel` has no parameter for.
const UPDATED_MEMBERS: &[(&str, &str)] = &[
    ("AssetModelDescription", "assetModelDescription"),
    ("AssetModelExternalId", "assetModelExternalId"),
    ("AssetModelName", "assetModelName"),
];

/// The three LIST properties, and the members the owning calls take each as.
const PROPERTIES_PROPERTY: &str = "AssetModelProperties";
const PROPERTIES_MEMBER: &str = "assetModelProperties";
const HIERARCHIES_PROPERTY: &str = "AssetModelHierarchies";
const HIERARCHIES_MEMBER: &str = "assetModelHierarchies";
const COMPOSITE_MODELS_PROPERTY: &str = "AssetModelCompositeModels";
const COMPOSITE_MODELS_MEMBER: &str = "assetModelCompositeModels";

/// The properties a composite model states its own property definitions under, which that
/// call's definition shape takes as its `properties`.
const COMPOSITE_PROPERTIES_PROPERTY: &str = "CompositeModelProperties";
const COMPOSITE_PROPERTIES_MEMBER: &str = "properties";

/// The member the tag set travels as on the create, and on `TagResource`: a `TagMap`, which is
/// the one shape every tag member of that service takes.
const TAGS_MEMBER: &str = "tags";

/// The template-local handle a property, a hierarchy or a composite model is referenced by
/// inside its own resource declaration. The owning API has no member for it.
const LOGICAL_ID_PROPERTY: &str = "LogicalId";

/// The property a declaration names each item by, which is also the member every one of those
/// definition shapes takes it as, and the handle a `…LogicalId` reference is resolved onto.
const NAME_PROPERTY: &str = "Name";
const NAME_MEMBER: &str = "name";

/// The member an item's own identifier travels as, and the property a declaration may state it
/// in. An item a declaration states no id for takes the one that service already minted for the
/// item of that NAME, where this deployment is an update of a model that holds one.
const ID_PROPERTY: &str = "Id";
const ID_MEMBER: &str = "id";

/// An `AssetModelProperty`'s members, as `(property, member)` pairs the owning definition shape
/// spells each of them: everything but its `Type`, which is translated, and its `LogicalId`,
/// which is CloudFormation's own.
const PROPERTY_MEMBERS: &[(&str, &str)] = &[
    ("DataType", "dataType"),
    ("DataTypeSpec", "dataTypeSpec"),
    ("ExternalId", "externalId"),
    (ID_PROPERTY, ID_MEMBER),
    (NAME_PROPERTY, NAME_MEMBER),
    ("Unit", "unit"),
];

/// Every member of an `AssetModelProperty` this arm carries, so one outside the set is refused.
const MAPPED_PROPERTY_MEMBERS: &[&str] = &[
    "DataType",
    "DataTypeSpec",
    "ExternalId",
    ID_PROPERTY,
    LOGICAL_ID_PROPERTY,
    NAME_PROPERTY,
    TYPE_PROPERTY,
    "Unit",
];

/// An `AssetModelHierarchy`'s members, and every member of one this arm carries.
const HIERARCHY_MEMBERS: &[(&str, &str)] = &[
    ("ChildAssetModelId", "childAssetModelId"),
    ("ExternalId", "externalId"),
    (ID_PROPERTY, ID_MEMBER),
    (NAME_PROPERTY, NAME_MEMBER),
];
const MAPPED_HIERARCHY_MEMBERS: &[&str] = &[
    "ChildAssetModelId",
    "ExternalId",
    ID_PROPERTY,
    LOGICAL_ID_PROPERTY,
    NAME_PROPERTY,
];

/// An `AssetModelCompositeModel`'s members, and every member of one this arm carries.
///
/// A composite model COMPOSED from another asset model — the `ComposedAssetModelId`, the
/// `ParentAssetModelCompositeModelExternalId` and the `Path` a declaration can state for one —
/// is outside the set: `AssetModelCompositeModelDefinition` carries no member for any of them,
/// those being `CreateAssetModelCompositeModel`'s own, so a declaration stating one is refused
/// rather than reported as created without the composition it asked for.
const COMPOSITE_MEMBERS: &[(&str, &str)] = &[
    ("Description", "description"),
    ("ExternalId", "externalId"),
    (ID_PROPERTY, ID_MEMBER),
    (NAME_PROPERTY, NAME_MEMBER),
    (TYPE_PROPERTY, "type"),
];
const MAPPED_COMPOSITE_MEMBERS: &[&str] = &[
    COMPOSITE_PROPERTIES_PROPERTY,
    "Description",
    "ExternalId",
    ID_PROPERTY,
    LOGICAL_ID_PROPERTY,
    NAME_PROPERTY,
    TYPE_PROPERTY,
];

/// The property a property definition states its KIND in, and the member inside it that names
/// which of `PropertyType`'s four members the declaration configures.
const TYPE_PROPERTY: &str = "Type";
const TYPE_MEMBER: &str = "type";
const TYPE_NAME_PROPERTY: &str = "TypeName";

/// Each kind a `TypeName` names, against the `PropertyType` member it is. Source: that shape's
/// own members (`smithy_query(query="shape",shape="PropertyType")`) — "You can only specify one
/// type in a property definition" — under the names the AWS resource and property types
/// reference spells the type's `TypeName` with.
const PROPERTY_TYPE_NAMES: &[(&str, &str)] = &[
    ("Attribute", "attribute"),
    ("Measurement", "measurement"),
    ("Metric", "metric"),
    ("Transform", "transform"),
];

/// Every member of a property's `Type` this arm carries: the four kinds' own documents and the
/// name that selects one of them.
const MAPPED_TYPE_MEMBERS: &[&str] = &[
    "Attribute",
    "Measurement",
    "Metric",
    "Transform",
    TYPE_NAME_PROPERTY,
];

/// The list of formula variables inside a metric's or a transform's document, and the two
/// members of one: its friendly name and the asset property it stands for.
const VARIABLES_PROPERTY: &str = "Variables";
const VARIABLES_MEMBER: &str = "variables";
const VARIABLE_VALUE_PROPERTY: &str = "Value";
const VARIABLE_VALUE_MEMBER: &str = "value";
const MAPPED_VARIABLE_MEMBERS: &[&str] = &[NAME_PROPERTY, VARIABLE_VALUE_PROPERTY];

/// The two members a `VariableValue` identifies a property by, and the structured path inside
/// it that one reaches a nested property through.
const PROPERTY_ID_MEMBER: &str = "propertyId";
const HIERARCHY_ID_MEMBER: &str = "hierarchyId";
const PROPERTY_PATH_PROPERTY: &str = "PropertyPath";
const PROPERTY_PATH_MEMBER: &str = "propertyPath";

/// The three spellings a declaration may identify the referenced PROPERTY by, and the three it
/// may identify the HIERARCHY the reference reaches through by, each in the order they are read:
/// an id outright, an external id, and the template-local handle this arm resolves.
const PROPERTY_REFERENCES: &[(&str, Reference)] = &[
    ("PropertyId", Reference::Identifier),
    ("PropertyExternalId", Reference::ExternalId),
    ("PropertyLogicalId", Reference::LogicalId),
];
const HIERARCHY_REFERENCES: &[(&str, Reference)] = &[
    ("HierarchyId", Reference::Identifier),
    ("HierarchyExternalId", Reference::ExternalId),
    ("HierarchyLogicalId", Reference::LogicalId),
];

/// Every member of a `VariableValue` this arm carries.
const MAPPED_VARIABLE_VALUE_MEMBERS: &[&str] = &[
    "HierarchyExternalId",
    "HierarchyId",
    "HierarchyLogicalId",
    "PropertyExternalId",
    "PropertyId",
    "PropertyLogicalId",
    PROPERTY_PATH_PROPERTY,
];

/// The prefix a reference BY EXTERNAL ID carries, which is the form `propertyId` and
/// `hierarchyId` both document for one: "`externalId:` followed by the external ID".
const EXTERNAL_ID_PREFIX: &str = "externalId:";

/// How a declared reference names what it points at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reference {
    /// The identifier itself, carried onto the owning member as written.
    Identifier,
    /// An external id, carried onto it in the `externalId:` form that member documents.
    ExternalId,
    /// A template-local handle, resolved against this resource's own declarations onto the
    /// NAME of what it points at — the other value that member accepts.
    LogicalId,
}

/// The members a created or described asset model reports its identity in.
const ASSET_MODEL_ID_MEMBER: &str = "assetModelId";
const ASSET_MODEL_ARN_MEMBER: &str = "assetModelArn";

/// The member a model's lifecycle status travels in, and the state inside it.
const STATUS_MEMBER: &str = "assetModelStatus";
const STATE_MEMBER: &str = "state";

/// The nested members a FAILED status reports the diagnosis in.
const ERROR_MEMBER: &str = "error";
const MESSAGE_MEMBER: &str = "message";

/// The `AssetModelState`s this provider reads, from that enum
/// (`smithy_query(query="shape",shape="AssetModelState")`): the one a model that has been
/// written rests in, and the one a write that service did not accept settles at.
const ASSET_MODEL_STATE_ACTIVE: &str = "ACTIVE";
const ASSET_MODEL_STATE_FAILED: &str = "FAILED";

/// The `(attribute, member)` pairs this type's published return values are read off that
/// service's own answers by — the one table the create and the update hand to the shared
/// reading ([`reported_attributes`]).
const PUBLISHED_ATTRIBUTES: &[(&str, &str)] = &[
    (
        template::IOTSITEWISE_ASSET_MODEL_ARN_ATTRIBUTE,
        ASSET_MODEL_ARN_MEMBER,
    ),
    (
        template::IOTSITEWISE_ASSET_MODEL_ID_ATTRIBUTE,
        ASSET_MODEL_ID_MEMBER,
    ),
];

/// The SCALAR properties a described asset model reports, as `(property, member)` pairs: the
/// four members of its own read that the type declares as properties of its own. Its property,
/// hierarchy and composite-model LISTS are not among them — that read reports each item with the
/// identifiers that service minted for it, which no declaration states, so comparing them
/// against the declaration would report drift on every check, the position every non-scalar
/// property is in ([`super::drift`]).
const REPORTED_PROPERTIES: &[(&str, &str)] = &[
    ("AssetModelDescription", "assetModelDescription"),
    ("AssetModelExternalId", "assetModelExternalId"),
    ("AssetModelName", "assetModelName"),
    ("AssetModelType", "assetModelType"),
];

/// Create the asset model an `AWS::IoTSiteWise::AssetModel` declares, in IoT SiteWise — so a
/// client that deployed the stack reads the model back through that service's own
/// `DescribeAssetModel` for the id the stack published, finds it in `ListAssetModels`, and can
/// really create assets from it.
///
/// The model is recorded in the service that OWNS it, so everything the declaration states is
/// resolved by IoT SiteWise exactly as it is for a client's own call: a name another model
/// already holds, a formula that does not parse against its declared variables, a variable
/// naming no property of the model and a window outside the published limits are its refusals,
/// which fail the resource and roll the stack back rather than publishing an id for a model
/// nothing holds.
///
/// The identity is that service's: the `assetModelId` it drew becomes this resource's physical
/// id — the primary identifier of the type, and the handle every asset-model API takes — and it
/// is reported back beside the ARN that service built around it.
pub(super) async fn create_asset_model(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    propagated: &[(String, String)],
) -> Result<Created, Refusal> {
    refuse_unmapped_properties(resource, MAPPED_PROPERTIES)?;
    let mut request = asset_model_request(
        &resource.properties,
        &resource.resource_type,
        ASSET_MODEL_MEMBERS,
        &BTreeMap::new(),
    )?;
    let tags = tags_as_map(&applied_tags(&resource.properties, propagated));
    if !tags.is_empty() {
        request.insert(TAGS_MEMBER.to_string(), Value::Object(tags));
    }
    let answered = call_rest_json_named(
        ctx,
        IOTSITEWISE_SIGNING_NAME,
        region,
        CREATE_ASSET_MODEL,
        "POST",
        ASSET_MODELS_URI,
        Some(&Value::Object(request)),
    )
    .await?;
    let asset_model_id = reported_text(&answered, ASSET_MODEL_ID_MEMBER)
        .filter(|id| !id.is_empty())
        .ok_or_else(|| Refusal {
            // There would be no handle a client could call that service with, and nothing for
            // the stack to publish, so this is a failed create rather than a created resource.
            code: "InvalidRequest".to_string(),
            message: "the IoT SiteWise control plane answered a created asset model without an \
                      id"
            .to_string(),
        })?;
    let mut attributes = reported_attributes(&answered, PUBLISHED_ATTRIBUTES);
    attributes.insert(
        template::IOTSITEWISE_ASSET_MODEL_ID_ATTRIBUTE.to_string(),
        asset_model_id.clone(),
    );
    Ok(Created {
        physical_resource_id: Some(asset_model_id),
        attributes,
    })
}

/// Whether IoT SiteWise has finished writing the asset model a deployment asked for.
///
/// A written model is `CREATING`, `UPDATING` or `PROPAGATING` — that service is still applying
/// the definition, and no asset can be created from a model in the first of those — so
/// [`ASSET_MODEL_STATE_ACTIVE`] is the state the write is finished in. A definition that service
/// ACCEPTED but could not apply settles at [`ASSET_MODEL_STATE_FAILED`] carrying its own
/// diagnosis, which nothing is going to bring out of that state; a model it no longer holds is
/// in the same position, nothing being left to write.
pub(super) async fn asset_model_readiness(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<Readiness, Refusal> {
    let Some(described) = read_asset_model(ctx, region, physical_resource_id).await? else {
        return Ok(Readiness::Failed(format!(
            "IoT SiteWise holds no asset model {physical_resource_id}"
        )));
    };
    let state = reported_state(&described).unwrap_or_default();
    if state == ASSET_MODEL_STATE_ACTIVE {
        return Ok(Readiness::Ready);
    }
    if state == ASSET_MODEL_STATE_FAILED {
        return Ok(Readiness::Failed(reported_failure(&described, &state)));
    }
    Ok(Readiness::Pending(state))
}

/// Apply a changed declaration to the asset model the stack created, through
/// `UpdateAssetModel` — the one call that rewrites a model that exists.
///
/// That call takes the model's WHOLE definition, so every property of the type but the KIND of
/// model it is reaches the model in place and none of them replaces the resource; the tags
/// travel separately ([`retag_asset_model`]). The ids IoT SiteWise minted for the properties,
/// hierarchies and composite models it already holds are carried onto that call by NAME, so an
/// item the declaration keeps keeps its identity — and the assets and formulas that reference
/// it — while one it no longer states is dropped and a new one is added, which is exactly what
/// that call's own doc says of an item stated without an id.
pub(super) async fn update_asset_model(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    declared: &Value,
) -> Result<Created, Refusal> {
    // The same check the create makes, against the NEW declaration: a property no arm carries
    // onto the owning API would otherwise be reported as applied while being dropped.
    if let Some(property) = declared
        .as_object()
        .and_then(|properties| unmapped_property(properties, MAPPED_PROPERTIES))
    {
        return Err(Refusal {
            code: NOT_IMPLEMENTED.to_string(),
            message: format!(
                "this emulator does not apply the {property} property of {}",
                resource.resource_type
            ),
        });
    }
    let held = read_asset_model(ctx, region, &resource.physical_resource_id).await?;
    let identities = held.as_ref().map(held_identities).unwrap_or_default();
    let request = asset_model_request(
        declared,
        &resource.resource_type,
        UPDATED_MEMBERS,
        &identities,
    )?;
    call_rest_json_named(
        ctx,
        IOTSITEWISE_SIGNING_NAME,
        region,
        UPDATE_ASSET_MODEL,
        "PUT",
        &asset_model_uri(&resource.physical_resource_id),
        Some(&Value::Object(request)),
    )
    .await?;
    // What the resource publishes is unchanged by an update — the id and the ARN are the ones
    // that service minted — so they are reported off its own record of the model rather than
    // rebuilt here.
    let mut attributes = held
        .as_ref()
        .map(|model| reported_attributes(model, PUBLISHED_ATTRIBUTES))
        .unwrap_or_default();
    attributes.insert(
        template::IOTSITEWISE_ASSET_MODEL_ID_ATTRIBUTE.to_string(),
        resource.physical_resource_id.clone(),
    );
    Ok(Created::attributes(attributes))
}

/// Bring the tags of the asset model a resource record names to the ones this deployment gives
/// it, through that service's own `TagResource` and `UntagResource`.
///
/// The set is the declaration's own `Tags` beside the ones CloudFormation propagates
/// ([`tags_of`]) — the same set the CREATE applied — so a key outside it is one this deployment
/// no longer gives the resource and is removed, and one in it with another value is re-valued.
/// Where the two already agree nothing is called at all, which is what makes this safe to ask on
/// every deployment; a model that service no longer holds has no tags to reconcile.
///
/// Those calls address a resource by its ARN, which that service minted rather than something
/// rebuilt here — so it is read off the model itself.
pub(super) async fn retag_asset_model(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    declared: &Value,
    propagated: &[(String, String)],
) -> Result<(), Refusal> {
    let Some(arn) = read_asset_model(ctx, region, &resource.physical_resource_id)
        .await?
        .as_ref()
        .and_then(|model| reported_text(model, ASSET_MODEL_ARN_MEMBER))
    else {
        return Ok(());
    };
    let uri = format!(
        "{SITEWISE_TAGS_URI}?resourceArn={}",
        percent_encoded(&arn)
    );
    let answered = match call_rest_json_named(
        ctx,
        IOTSITEWISE_SIGNING_NAME,
        region,
        SITEWISE_LIST_TAGS,
        "GET",
        &uri,
        None,
    )
    .await
    {
        Ok(answered) => answered,
        Err(refusal) if refusal.code == SITEWISE_RESOURCE_NOT_FOUND => return Ok(()),
        Err(refusal) => return Err(refusal),
    };
    let held = reported_tag_map(&answered, TAGS_MEMBER);
    let desired = applied_tags(declared, propagated);
    let (added, removed) = tag_delta(&held, &desired);
    if !added.is_empty() {
        call_rest_json_named(
            ctx,
            IOTSITEWISE_SIGNING_NAME,
            region,
            SITEWISE_TAG_RESOURCE,
            "POST",
            &uri,
            Some(&Value::Object(
                [(TAGS_MEMBER.to_string(), Value::Object(tags_as_map(&added)))]
                    .into_iter()
                    .collect(),
            )),
        )
        .await?;
    }
    if !removed.is_empty() {
        // `tagKeys` is an `@httpQuery` LIST, which travels as the parameter repeated once per
        // key rather than as one joined value.
        let keys = removed
            .iter()
            .map(|key| format!("tagKeys={}", percent_encoded(key)))
            .collect::<Vec<String>>()
            .join("&");
        call_rest_json_named(
            ctx,
            IOTSITEWISE_SIGNING_NAME,
            region,
            SITEWISE_UNTAG_RESOURCE,
            "DELETE",
            &format!("{uri}&{keys}"),
            None,
        )
        .await?;
    }
    Ok(())
}

/// Delete the asset model a stack created, addressed by the id that service minted for it —
/// this resource's physical id. One it no longer holds (`ResourceNotFoundException`, judged on
/// the CODE and never on a message that carries the request's own values) is already in the
/// state the delete asks for.
pub(super) async fn delete_asset_model(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<(), Refusal> {
    match call_rest_json_named(
        ctx,
        IOTSITEWISE_SIGNING_NAME,
        region,
        DELETE_ASSET_MODEL,
        "DELETE",
        &asset_model_uri(physical_resource_id),
        None,
    )
    .await
    {
        Ok(_) => Ok(()),
        Err(refusal) if refusal.code == SITEWISE_RESOURCE_NOT_FOUND => Ok(()),
        Err(refusal) => Err(refusal),
    }
}

/// Whether IoT SiteWise has finished removing the asset model a stack deleted.
///
/// `DeleteAssetModel` answers the model `DELETING`, so the deletion is finished in a model that
/// service no longer reports at all — which is what keeps a stack from deleting the models a
/// hierarchy of this one still points at while this one is being taken away.
pub(super) async fn asset_model_removal(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<Removal, Refusal> {
    match read_asset_model(ctx, region, physical_resource_id).await? {
        None => Ok(Removal::Gone),
        Some(described) => Ok(Removal::Pending(
            reported_state(&described).unwrap_or_default(),
        )),
    }
}

/// The asset model's configuration as IoT SiteWise reports it, for drift detection: the scalar
/// members of its own read, under the properties the type declares them as
/// ([`REPORTED_PROPERTIES`]). A model that service no longer holds was deleted, which is what
/// `None` reports.
pub(super) async fn describe_asset_model(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<Option<Value>, Refusal> {
    Ok(read_asset_model(ctx, region, physical_resource_id)
        .await?
        .map(|described| reported_as_properties(&described, REPORTED_PROPERTIES)))
}

/// The tag set this provider applies to an asset model: the declaration's own `Tags` beside the
/// stack-level tags CloudFormation propagates ([`tags_of`]).
///
/// The three records CloudFormation keeps about a resource it provisioned
/// ([`is_cloudformation_tag`]) are NOT among them, exactly as an
/// `AWS::CloudFront::TrustStore`'s are not
/// ([`super::super::provisioning::cloudfront_resources`]): IoT SiteWise REFUSES a tag key in the
/// reserved `aws:` namespace from a caller — its own `TagKey` rule, which every tagging call of
/// that service and its creates enforce — so sending them would fail every asset model a stack
/// declares instead of tagging one.
fn applied_tags(properties: &Value, propagated: &[(String, String)]) -> Vec<(String, String)> {
    let applied: Vec<(String, String)> = propagated
        .iter()
        .filter(|(key, _)| !is_cloudformation_tag(key))
        .cloned()
        .collect();
    tags_of(properties, &applied)
}

/// The request body a create or an update carries: the declaration's scalar members under
/// `scalars`, and its three definition LISTS translated onto the members those calls take them
/// as.
///
/// `held` is what that service already minted ids for, keyed as [`held_identities`] keys it —
/// empty for a create, which mints every id.
fn asset_model_request(
    declared: &Value,
    resource_type: &str,
    scalars: &[(&str, &str)],
    held: &BTreeMap<String, String>,
) -> Result<Map<String, Value>, Refusal> {
    let Some(properties) = declared.as_object() else {
        return Ok(Map::new());
    };
    let mut request = Map::new();
    copy_members(properties, scalars, &mut request);
    let logical = logical_ids(properties);
    if let Some(Value::Array(declared_properties)) = properties.get(PROPERTIES_PROPERTY) {
        let mut definitions = Vec::with_capacity(declared_properties.len());
        for property in declared_properties {
            definitions.push(property_definition(
                property,
                resource_type,
                &logical,
                held,
                PROPERTIES_PROPERTY,
            )?);
        }
        request.insert(PROPERTIES_MEMBER.to_string(), Value::Array(definitions));
    }
    if let Some(Value::Array(declared_hierarchies)) = properties.get(HIERARCHIES_PROPERTY) {
        let mut definitions = Vec::with_capacity(declared_hierarchies.len());
        for hierarchy in declared_hierarchies {
            definitions.push(hierarchy_definition(hierarchy, resource_type, held)?);
        }
        request.insert(HIERARCHIES_MEMBER.to_string(), Value::Array(definitions));
    }
    if let Some(Value::Array(declared_composites)) = properties.get(COMPOSITE_MODELS_PROPERTY) {
        let mut definitions = Vec::with_capacity(declared_composites.len());
        for composite in declared_composites {
            definitions.push(composite_definition(
                composite,
                resource_type,
                &logical,
                held,
            )?);
        }
        request.insert(COMPOSITE_MODELS_MEMBER.to_string(), Value::Array(definitions));
    }
    Ok(request)
}

/// One declared property as the owning definition shape: its own members under the names that
/// shape spells them, its KIND translated, and the id that service already holds for the
/// property of this NAME where the declaration states none.
fn property_definition(
    declared: &Value,
    resource_type: &str,
    logical: &LogicalIds,
    held: &BTreeMap<String, String>,
    scope: &str,
) -> Result<Value, Refusal> {
    let members = declared_members(declared, resource_type, PROPERTIES_PROPERTY)?;
    refuse_unmapped_member(members, MAPPED_PROPERTY_MEMBERS, resource_type)?;
    let mut definition = Map::new();
    copy_members(members, PROPERTY_MEMBERS, &mut definition);
    carry_held_id(members, held, scope, &mut definition);
    if let Some(kind) = members.get(TYPE_PROPERTY) {
        definition.insert(
            TYPE_MEMBER.to_string(),
            property_type(kind, resource_type, logical)?,
        );
    }
    Ok(Value::Object(definition))
}

/// One declared hierarchy as the owning definition shape, the same way.
fn hierarchy_definition(
    declared: &Value,
    resource_type: &str,
    held: &BTreeMap<String, String>,
) -> Result<Value, Refusal> {
    let members = declared_members(declared, resource_type, HIERARCHIES_PROPERTY)?;
    refuse_unmapped_member(members, MAPPED_HIERARCHY_MEMBERS, resource_type)?;
    let mut definition = Map::new();
    copy_members(members, HIERARCHY_MEMBERS, &mut definition);
    carry_held_id(members, held, HIERARCHIES_PROPERTY, &mut definition);
    Ok(Value::Object(definition))
}

/// One declared composite model as the owning definition shape: its own members, the property
/// definitions it groups, and the ids that service already holds for the composite model and
/// for each of those properties.
fn composite_definition(
    declared: &Value,
    resource_type: &str,
    logical: &LogicalIds,
    held: &BTreeMap<String, String>,
) -> Result<Value, Refusal> {
    let members = declared_members(declared, resource_type, COMPOSITE_MODELS_PROPERTY)?;
    refuse_unmapped_member(members, MAPPED_COMPOSITE_MEMBERS, resource_type)?;
    let mut definition = Map::new();
    copy_members(members, COMPOSITE_MEMBERS, &mut definition);
    carry_held_id(members, held, COMPOSITE_MODELS_PROPERTY, &mut definition);
    if let Some(Value::Array(declared_properties)) = members.get(COMPOSITE_PROPERTIES_PROPERTY) {
        let scope = format!(
            "{COMPOSITE_MODELS_PROPERTY}/{}",
            declared_name(members).unwrap_or_default()
        );
        let mut properties = Vec::with_capacity(declared_properties.len());
        for property in declared_properties {
            properties.push(property_definition(
                property,
                resource_type,
                logical,
                held,
                &scope,
            )?);
        }
        definition.insert(
            COMPOSITE_PROPERTIES_MEMBER.to_string(),
            Value::Array(properties),
        );
    }
    Ok(Value::Object(definition))
}

/// A declared property's KIND as the owning `PropertyType`: the ONE member its `TypeName` names,
/// carrying the document the sibling property of that same name states.
///
/// A kind with no document of its own — a measurement that configures no processing — is that
/// member with an empty document rather than an absent member: `PropertyType` identifies the
/// kind BY which member is set, so leaving it out would send a property with no kind at all.
fn property_type(
    declared: &Value,
    resource_type: &str,
    logical: &LogicalIds,
) -> Result<Value, Refusal> {
    let members = declared_members(declared, resource_type, TYPE_PROPERTY)?;
    refuse_unmapped_member(members, MAPPED_TYPE_MEMBERS, resource_type)?;
    let Some(type_name) = members.get(TYPE_NAME_PROPERTY).and_then(scalar_text) else {
        return Err(Refusal {
            code: "InvalidRequest".to_string(),
            message: format!(
                "the {TYPE_PROPERTY} of a {PROPERTIES_PROPERTY} entry of {resource_type} states \
                 no {TYPE_NAME_PROPERTY}"
            ),
        });
    };
    let Some((_, member)) = PROPERTY_TYPE_NAMES
        .iter()
        .find(|(name, _)| *name == type_name.as_str())
    else {
        return Err(Refusal {
            code: "InvalidRequest".to_string(),
            message: format!("{type_name} is no property type of {resource_type}"),
        });
    };
    let configuration = match members.get(type_name.as_str()) {
        Some(stated) => property_configuration(stated, resource_type, logical)?,
        None => Value::Object(Map::new()),
    };
    Ok(Value::Object(
        [((*member).to_string(), configuration)].into_iter().collect(),
    ))
}

/// One kind's own document as the owning shape takes it: every member re-cased ([`camel_cased`])
/// and its formula VARIABLES translated, those naming an asset property in CloudFormation's own
/// spellings rather than in the members that shape carries.
fn property_configuration(
    declared: &Value,
    resource_type: &str,
    logical: &LogicalIds,
) -> Result<Value, Refusal> {
    let mut configuration = camel_cased(declared, 0)?;
    let Some(Value::Array(declared_variables)) = declared.get(VARIABLES_PROPERTY) else {
        return Ok(configuration);
    };
    let mut variables = Vec::with_capacity(declared_variables.len());
    for declared_variable in declared_variables {
        let members = declared_members(declared_variable, resource_type, VARIABLES_PROPERTY)?;
        refuse_unmapped_member(members, MAPPED_VARIABLE_MEMBERS, resource_type)?;
        let mut variable = Map::new();
        copy_members(members, &[(NAME_PROPERTY, NAME_MEMBER)], &mut variable);
        if let Some(value) = members.get(VARIABLE_VALUE_PROPERTY) {
            variable.insert(
                VARIABLE_VALUE_MEMBER.to_string(),
                variable_value(value, resource_type, logical)?,
            );
        }
        variables.push(Value::Object(variable));
    }
    if let Some(members) = configuration.as_object_mut() {
        members.insert(VARIABLES_MEMBER.to_string(), Value::Array(variables));
    }
    Ok(configuration)
}

/// One formula variable's target as the owning `VariableValue`: the property it names and, where
/// it reaches through one, the hierarchy it reaches through, each in the ONE member that shape
/// carries it in.
fn variable_value(
    declared: &Value,
    resource_type: &str,
    logical: &LogicalIds,
) -> Result<Value, Refusal> {
    let members = declared_members(declared, resource_type, VARIABLE_VALUE_PROPERTY)?;
    refuse_unmapped_member(members, MAPPED_VARIABLE_VALUE_MEMBERS, resource_type)?;
    let mut value = Map::new();
    if let Some(reference) = resolved_reference(
        members,
        PROPERTY_REFERENCES,
        &logical.properties,
        resource_type,
    )? {
        value.insert(PROPERTY_ID_MEMBER.to_string(), Value::String(reference));
    }
    if let Some(reference) = resolved_reference(
        members,
        HIERARCHY_REFERENCES,
        &logical.hierarchies,
        resource_type,
    )? {
        value.insert(HIERARCHY_ID_MEMBER.to_string(), Value::String(reference));
    }
    if let Some(path) = members.get(PROPERTY_PATH_PROPERTY) {
        value.insert(PROPERTY_PATH_MEMBER.to_string(), camel_cased(path, 0)?);
    }
    Ok(Value::Object(value))
}

/// What ONE half of a declared reference resolves to, in the member that shape carries it in:
/// an identifier as written, an external id in the `externalId:` form, or the NAME of what a
/// template-local handle points at. A reference stating none of the three resolves to nothing,
/// which is a variable the owning service refuses rather than one this arm invents a target for.
///
/// A handle naming nothing the same resource declares is refused HERE: it is CloudFormation's
/// own reference, so no call of the owning service could resolve it, and sending it as a name
/// would create a model whose formula points at a property that does not exist.
fn resolved_reference(
    members: &Map<String, Value>,
    references: &[(&str, Reference)],
    declared_by_logical_id: &BTreeMap<String, String>,
    resource_type: &str,
) -> Result<Option<String>, Refusal> {
    for (property, reference) in references {
        let Some(stated) = members.get(*property).and_then(scalar_text) else {
            continue;
        };
        return match reference {
            Reference::Identifier => Ok(Some(stated)),
            Reference::ExternalId => Ok(Some(format!("{EXTERNAL_ID_PREFIX}{stated}"))),
            Reference::LogicalId => match declared_by_logical_id.get(&stated) {
                Some(name) => Ok(Some(name.clone())),
                None => Err(Refusal {
                    code: "InvalidRequest".to_string(),
                    message: format!(
                        "the {property} {stated} names no {LOGICAL_ID_PROPERTY} this \
                         {resource_type} declares"
                    ),
                }),
            },
        };
    }
    Ok(None)
}

/// The template-local handles ONE declaration states, against the NAME each of them points at:
/// the handles of its properties — its composite models' own among them, which a formula of the
/// same model may reference — and the handles of its hierarchies.
#[derive(Debug, Default)]
struct LogicalIds {
    properties: BTreeMap<String, String>,
    hierarchies: BTreeMap<String, String>,
}

/// Read those handles off a declaration. An item stating no handle, or no name, contributes
/// none: there is nothing for a reference to name it by.
fn logical_ids(properties: &Map<String, Value>) -> LogicalIds {
    let mut logical = LogicalIds::default();
    collect_logical_ids(properties.get(PROPERTIES_PROPERTY), &mut logical.properties);
    collect_logical_ids(properties.get(HIERARCHIES_PROPERTY), &mut logical.hierarchies);
    if let Some(Value::Array(composites)) = properties.get(COMPOSITE_MODELS_PROPERTY) {
        for composite in composites {
            collect_logical_ids(
                composite.get(COMPOSITE_PROPERTIES_PROPERTY),
                &mut logical.properties,
            );
        }
    }
    logical
}

/// The `LogicalId` -> `Name` entries of one declared LIST, added to `into`.
fn collect_logical_ids(declared: Option<&Value>, into: &mut BTreeMap<String, String>) {
    let Some(Value::Array(items)) = declared else {
        return;
    };
    for item in items {
        let Some(members) = item.as_object() else {
            continue;
        };
        if let (Some(logical_id), Some(name)) = (
            members.get(LOGICAL_ID_PROPERTY).and_then(scalar_text),
            declared_name(members),
        ) {
            into.insert(logical_id, name);
        }
    }
}

/// The identifiers IoT SiteWise already minted for the items of ONE model it holds, keyed by the
/// LIST the item belongs to and its own NAME — and, for a composite model's property, by that
/// composite model's name between the two.
///
/// Which is what lets an UPDATE carry an item's identity across: the declaration states a name,
/// that service keyed the item by an id, and the two are matched on the only value both carry.
fn held_identities(described: &Value) -> BTreeMap<String, String> {
    let mut held = BTreeMap::new();
    collect_held_ids(
        described.get(PROPERTIES_MEMBER),
        PROPERTIES_PROPERTY,
        &mut held,
    );
    collect_held_ids(
        described.get(HIERARCHIES_MEMBER),
        HIERARCHIES_PROPERTY,
        &mut held,
    );
    if let Some(Value::Array(composites)) = described.get(COMPOSITE_MODELS_MEMBER) {
        for composite in composites {
            let Some(name) = reported_text(composite, NAME_MEMBER) else {
                continue;
            };
            if let Some(id) = reported_text(composite, ID_MEMBER) {
                held.insert(format!("{COMPOSITE_MODELS_PROPERTY}/{name}"), id);
            }
            collect_held_ids(
                composite.get(COMPOSITE_PROPERTIES_MEMBER),
                &format!("{COMPOSITE_MODELS_PROPERTY}/{name}"),
                &mut held,
            );
        }
    }
    held
}

/// The `<scope>/<name>` -> id entries of ONE reported list, added to `into`.
fn collect_held_ids(reported: Option<&Value>, scope: &str, into: &mut BTreeMap<String, String>) {
    let Some(Value::Array(items)) = reported else {
        return;
    };
    for item in items {
        if let (Some(name), Some(id)) = (
            reported_text(item, NAME_MEMBER),
            reported_text(item, ID_MEMBER),
        ) {
            into.insert(format!("{scope}/{name}"), id);
        }
    }
}

/// Give a definition the id that service already holds for the item of this name, where the
/// declaration states none of its own.
///
/// A declaration that DOES state an id keeps it: the type publishes the member for exactly that,
/// and the owning call takes it.
fn carry_held_id(
    members: &Map<String, Value>,
    held: &BTreeMap<String, String>,
    scope: &str,
    definition: &mut Map<String, Value>,
) {
    if definition.contains_key(ID_MEMBER) {
        return;
    }
    let Some(name) = declared_name(members) else {
        return;
    };
    if let Some(id) = held.get(&format!("{scope}/{name}")) {
        definition.insert(ID_MEMBER.to_string(), Value::String(id.clone()));
    }
}

/// The NAME one declared item states.
fn declared_name(members: &Map<String, Value>) -> Option<String> {
    members.get(NAME_PROPERTY).and_then(scalar_text)
}

/// The members of ONE declared structure, or the refusal for a declaration that states
/// something other than a structure where the type publishes one.
fn declared_members<'a>(
    declared: &'a Value,
    resource_type: &str,
    property: &str,
) -> Result<&'a Map<String, Value>, Refusal> {
    declared.as_object().ok_or_else(|| Refusal {
        code: "InvalidRequest".to_string(),
        message: format!("the {property} of {resource_type} is not a structure"),
    })
}

/// The refusal for a member of a nested declared document that no arm here carries onto the
/// owning API: the same rule [`refuse_unmapped_properties`] states for a top-level property,
/// over one nested structure.
fn refuse_unmapped_member(
    members: &Map<String, Value>,
    mapped: &[&str],
    resource_type: &str,
) -> Result<(), Refusal> {
    match unmapped_property(members, mapped) {
        Some(member) => Err(Refusal {
            code: NOT_IMPLEMENTED.to_string(),
            message: format!("this emulator does not apply the {member} property of {resource_type}"),
        }),
        None => Ok(()),
    }
}

/// The state IoT SiteWise reports a model's lifecycle in, off its own answer.
fn reported_state(described: &Value) -> Option<String> {
    described
        .get(STATUS_MEMBER)
        .and_then(|status| reported_text(status, STATE_MEMBER))
}

/// What that service says about a model whose write it could not apply: the diagnosis its own
/// status carries, or the state alone where it carries none.
fn reported_failure(described: &Value, state: &str) -> String {
    described
        .get(STATUS_MEMBER)
        .and_then(|status| status.get(ERROR_MEMBER))
        .and_then(|error| reported_text(error, MESSAGE_MEMBER))
        .unwrap_or_else(|| format!("IoT SiteWise reports the asset model in state {state}"))
}

/// The asset model record that service holds under `asset_model_id`, or `None` when it holds
/// none (`ResourceNotFoundException`, judged on the CODE and never on a message).
async fn read_asset_model(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    asset_model_id: &str,
) -> Result<Option<Value>, Refusal> {
    match call_rest_json_named(
        ctx,
        IOTSITEWISE_SIGNING_NAME,
        region,
        DESCRIBE_ASSET_MODEL,
        "GET",
        &asset_model_uri(asset_model_id),
        None,
    )
    .await
    {
        Ok(answered) => Ok(Some(answered)),
        Err(refusal) if refusal.code == SITEWISE_RESOURCE_NOT_FOUND => Ok(None),
        Err(refusal) => Err(refusal),
    }
}

/// The URI ONE asset model is addressed at: the collection and the `assetModelId` `@httpLabel`
/// escaped as a single path segment ([`percent_encoded`]), so a value outside that member's own
/// bounds is refused by that service's own validation rather than addressing another path.
fn asset_model_uri(asset_model_id: &str) -> String {
    format!("{ASSET_MODELS_URI}/{}", percent_encoded(asset_model_id))
}
