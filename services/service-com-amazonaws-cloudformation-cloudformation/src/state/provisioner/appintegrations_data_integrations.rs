// SPDX-License-Identifier: CC0-1.0

//! The per-type provisioning arms of Amazon AppIntegrations' own control plane: the data
//! integration an `AWS::AppIntegrations::DataIntegration` declares. One file of [`super`]'s
//! per-type arms, dispatched to by its `Provisioner`.
//!
//! A data integration is the record that service's own `CreateDataIntegration` makes — "creates
//! and persists a DataIntegration resource" — out of the name the declaration states, the KMS
//! key its data is encrypted with and the `SourceURI` of the data source it pulls from.
//! `UpdateDataIntegration` renames and re-describes one, `GetDataIntegration` reads it back and
//! `DeleteDataIntegration` removes it.
//!
//! The identity is that SERVICE's rather than anything a naming rule could compute: the create
//! takes no identifier at all and answers the `Id` it minted (a `UUID`) with the `Arn` built
//! around it — `arn:aws:app-integrations:<region>:<account>:data-integration/<id>`. That `Id` is
//! the type's primary identifier and what its `Ref` returns, and it is one of the two forms the
//! `Identifier` of every later call on the integration takes (the ARN being the other). So the
//! `Id` the create answered becomes this resource's physical id
//! ([`super::template::identity_is_service_assigned`] names the type), replacing the stand-in the
//! naming rules computed, and the ARN built around it is reached through the type's published
//! `DataIntegrationArn` attribute.
//!
//! The resource is finished when the create answers: that service records the integration
//! synchronously and reports no provisioning status for one, so there is no readiness wait.

use super::*;

/// Amazon AppIntegrations' signing name, from its own model (`sigv4Name: app-integrations`,
/// which is also its `awsService.arnNamespace`). It speaks `restJson1`, so its calls ride on
/// [`call_rest_json_named`], each on the URI its own operation's `@http` binding declares,
/// naming the operation so a refusal is reported the way that service's own SDK raises it.
const APPINTEGRATIONS_SIGNING_NAME: &str = "app-integrations";

/// The `AWS::<Namespace>::<Resource>` type of an Amazon AppIntegrations DATA INTEGRATION, as
/// the "AWS resource and property types reference" publishes it.
pub(crate) const APPINTEGRATIONS_DATA_INTEGRATION: &str = "AWS::AppIntegrations::DataIntegration";

/// The operations this module calls, as that service's own model names them.
const CREATE_DATA_INTEGRATION: &str = "CreateDataIntegration";
const UPDATE_DATA_INTEGRATION: &str = "UpdateDataIntegration";
const GET_DATA_INTEGRATION: &str = "GetDataIntegration";
const DELETE_DATA_INTEGRATION: &str = "DeleteDataIntegration";
const TAG_RESOURCE: &str = "TagResource";
const UNTAG_RESOURCE: &str = "UntagResource";
const LIST_TAGS_FOR_RESOURCE: &str = "ListTagsForResource";

/// The collection a data integration is created in and addressed under
/// (`POST /dataIntegrations`, with the `Identifier` `@httpLabel` of the read, the update and
/// the delete beneath it), and the collection the three tagging calls address a resource's tags
/// at (`/tags/{resourceArn}`).
const DATA_INTEGRATIONS_URI: &str = "/dataIntegrations";
const TAGS_URI: &str = "/tags";

/// The error code that service answers for a data integration it does not hold
/// (`ResourceNotFoundException`, the modelled 404 of the read, the update, the delete and the
/// tagging calls). Judged on the CODE and never on a message, which carries the request's own
/// identifier.
const APPINTEGRATIONS_NOT_FOUND: &str = "ResourceNotFoundException";

/// The members the create answers the identity it minted in: the `Id` it assigned and the `Arn`
/// it built around that id.
const ARN_MEMBER: &str = "Arn";
const ID_MEMBER: &str = "Id";

/// The member `CreateDataIntegration` takes the tag set as (a `TagMap`, so the set travels as
/// the MAP of key to value that member takes rather than as a list of pairs), and the member
/// the generic tagging calls spell the same shape with — that service's own
/// `TagResource$tags` / `ListTagsForResourceResponse$tags` are lower-cased where the create's
/// `Tags` is not.
const CREATE_TAGS_MEMBER: &str = "Tags";
const TAGS_MEMBER: &str = "tags";

/// The query parameter `UntagResource` takes the keys to drop in (`tagKeys`, an `@httpQuery`
/// list, so one parameter per key).
const TAG_KEYS_QUERY: &str = "tagKeys";

/// The properties of the type that are members of `CreateDataIntegration`'s request BODY, each
/// under the member of the same name: `restJson1` carries a member under its own name unless
/// the model renames it, and this operation renames none.
///
/// Every one is text or a document the declaration states whole — the schedule, the file
/// configuration and the object configuration are structures of strings and lists of strings
/// (`smithy_query(query="shape",
/// shape="ScheduleConfiguration,FileConfiguration,ObjectConfiguration")` on that service's
/// model) — so no member needs converting out of a template's own spelling of a number or a
/// flag.
const DATA_INTEGRATION_MEMBERS: &[(&str, &str)] = &[
    ("Description", "Description"),
    ("FileConfiguration", "FileConfiguration"),
    ("KmsKey", "KmsKey"),
    ("Name", "Name"),
    ("ObjectConfiguration", "ObjectConfiguration"),
    ("ScheduleConfig", "ScheduleConfig"),
    ("SourceURI", "SourceURI"),
];

/// The members `UpdateDataIntegration` takes of those: that call carries a new name and a new
/// description, addressed by the `Identifier` of the integration
/// (`smithy_query(query="operation", operation="UpdateDataIntegration")`). The key, the source
/// and the three configurations are members of the CREATE alone, which is why a declaration
/// restating one replaces the resource ([`super::template::replacement_properties`]) instead of
/// reaching the update.
const DATA_INTEGRATION_UPDATABLE_MEMBERS: &[(&str, &str)] = &[
    ("Description", "Description"),
    ("Name", "Name"),
];

/// Every property of the type this arm carries onto the owning API, so a declaration stating
/// one outside the set is REFUSED rather than reported as created without it
/// ([`refuse_unmapped_properties`]): the body members above and the tag set.
const DATA_INTEGRATION_MAPPED_PROPERTIES: &[&str] = &[
    "Description",
    "FileConfiguration",
    "KmsKey",
    "Name",
    "ObjectConfiguration",
    "ScheduleConfig",
    "SourceURI",
    "Tags",
];

/// Every `Fn::GetAtt` attribute an [`APPINTEGRATIONS_DATA_INTEGRATION`] publishes, with the
/// member of that service's own answer each is read off.
///
/// Source: the type's own "Return values" section — the ARN that service minted for the
/// integration and the id that ARN is built around, which is also the resource's physical id.
/// Both are its to produce, so each is a STAND-IN until
/// [`create_appintegrations_data_integration`] has reported what the create really answered.
const DATA_INTEGRATION_ATTRIBUTES: &[(&str, &str)] =
    &[("DataIntegrationArn", ARN_MEMBER), ("Id", ID_MEMBER)];

/// The attribute NAMES the type publishes, which is the other half of the catalogue above —
/// what the stand-in table reads ([`super::template::published_attribute_names`]).
///
/// Stated in the SORTED order a resource's own attribute map holds them in, because that is the
/// order the stand-in table computes them in.
pub(crate) const DATA_INTEGRATION_ATTRIBUTE_NAMES: &[&str] = &["DataIntegrationArn", "Id"];

/// The attribute carrying the ARN that service built around the id it minted, which is how a
/// client reaches that ARN: the resource's physical id is the `Id` itself.
pub(crate) const DATA_INTEGRATION_ARN_ATTRIBUTE: &str = "DataIntegrationArn";

/// The attribute carrying the `Id` that service minted, which is this resource's physical id —
/// the one value the create cannot be reported without.
pub(crate) const DATA_INTEGRATION_ID_ATTRIBUTE: &str = ID_MEMBER;

/// The scalar properties `GetDataIntegration` reports back under the names the type declares,
/// for drift detection: the name the integration is held under, its description, the key its
/// data is encrypted with and the source it pulls from. A property that is a STRUCTURE or a MAP
/// on the wire (the schedule, the file configuration, the object configuration) is left out,
/// which is the position every arm whose property is not a scalar is in and what [`drift`]
/// documents.
const DATA_INTEGRATION_REPORTED_PROPERTIES: &[(&str, &str)] = &[
    ("Description", "Description"),
    ("KmsKey", "KmsKey"),
    ("Name", "Name"),
    ("SourceURI", "SourceURI"),
];

/// Create the data integration an `AWS::AppIntegrations::DataIntegration` declares, in Amazon
/// AppIntegrations itself — so a client that deployed the stack reads the integration back
/// through that service's own `GetDataIntegration` and `ListDataIntegrations` for the identity
/// the stack published, and can associate it with an application, rather than getting a
/// `ResourceNotFoundException` for an integration nothing created.
///
/// The declaration IS the request ([`DATA_INTEGRATION_MEMBERS`]), with the declared tags beside
/// the ones CloudFormation gives the resource ([`tags_of`]) as the `TagMap` that call's own
/// `Tags` member takes.
///
/// Everything about the integration is the owning service's to decide: the key it resolves
/// against KMS before it persists anything, the source URI it accepts, and the name it already
/// holds an integration under are all its own refusals, which fail the resource and roll the
/// stack back rather than publishing an identity for an integration nothing holds.
///
/// What comes back is the `Id` that service minted and the ARN it built around that id, neither
/// of which a naming rule could compute: the `Id` is this resource's physical id — what `Ref`
/// returns — and both are attributes the type publishes, so each is reported off the create's
/// own answer.
pub(super) async fn create_appintegrations_data_integration(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    propagated: &[(String, String)],
) -> Result<Created, Refusal> {
    refuse_unmapped_properties(resource, DATA_INTEGRATION_MAPPED_PROPERTIES)?;
    let properties = resource
        .properties
        .as_object()
        .cloned()
        .unwrap_or_else(Map::new);
    let mut request = Map::new();
    copy_members(&properties, DATA_INTEGRATION_MEMBERS, &mut request);
    let tags = tags_as_map(&tags_of(&resource.properties, propagated));
    if !tags.is_empty() {
        request.insert(CREATE_TAGS_MEMBER.to_string(), Value::Object(tags));
    }
    let answered = call_rest_json_named(
        ctx,
        APPINTEGRATIONS_SIGNING_NAME,
        region,
        CREATE_DATA_INTEGRATION,
        "POST",
        DATA_INTEGRATIONS_URI,
        Some(&Value::Object(request)),
    )
    .await?;
    // The two values the create answers the identity it minted in, neither of which anything
    // here could invent: the `Id` that becomes this resource's physical id, and the `Arn` built
    // around it that every ARN-named attribute of the resource is re-pointed at. A 2xx answer
    // missing either is reported as a FAILURE rather than recorded as a resource addressed by an
    // identity nothing minted or left publishing the stand-in ARN the naming rules computed.
    let Some(id) = reported_text(&answered, ID_MEMBER) else {
        return Err(answered_no_identity(ID_MEMBER));
    };
    let Some(arn) = reported_text(&answered, ARN_MEMBER) else {
        return Err(answered_no_identity(ARN_MEMBER));
    };
    let mut attributes = BTreeMap::new();
    // The ARN that service minted, under every spelling the uniform convention answers a
    // resource's ARN under ([`template::arn_attributes`]) beside the one this type publishes, so
    // none of them is left holding the stand-in the naming rules computed.
    attributes.extend(template::arn_attributes(
        APPINTEGRATIONS_DATA_INTEGRATION,
        &arn,
    ));
    for (attribute, member) in DATA_INTEGRATION_ATTRIBUTES {
        if let Some(value) = reported_text(&answered, member) {
            attributes.insert((*attribute).to_string(), value);
        }
    }
    Ok(Created {
        physical_resource_id: Some(id),
        attributes,
    })
}

/// The failure a create that answered 2xx WITHOUT one of the two values it models the identity in
/// is reported as ([`create_appintegrations_data_integration`]): neither the id a later call
/// addresses the integration by nor the ARN its tagging calls take is this module's to invent, so
/// the resource fails rather than being recorded with a value nothing minted.
fn answered_no_identity(member: &str) -> Refusal {
    Refusal {
        code: UNIDENTIFIED_FAILURE.to_string(),
        message: format!("{CREATE_DATA_INTEGRATION} answered no {member}"),
    }
}

/// Apply a changed declaration to the data integration the stack created, through
/// `UpdateDataIntegration` — the one call that changes an integration that exists.
///
/// That call takes a new `Name` and a new `Description` and nothing else, addressed by the
/// `Identifier` of the integration, which is this resource's physical id. Every other property
/// is fixed when the integration is made, so a declaration restating one replaces the resource
/// before this arm is reached ([`super::template::replacement_properties`]).
///
/// The tag set is NOT among them: it is reconciled through that service's own tagging calls
/// ([`retag_appintegrations_data_integration`]), exactly as every other type whose tags change
/// independently of its declaration does it.
///
/// What the resource reports is read off that service's own answer for the integration, so the
/// published identity cannot differ by which call last looked at it.
pub(super) async fn update_appintegrations_data_integration(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    declared: &Value,
) -> Result<Created, Refusal> {
    let properties = declared.as_object().cloned().unwrap_or_else(Map::new);
    let mut request = Map::new();
    copy_members(&properties, DATA_INTEGRATION_UPDATABLE_MEMBERS, &mut request);
    call_rest_json_named(
        ctx,
        APPINTEGRATIONS_SIGNING_NAME,
        region,
        UPDATE_DATA_INTEGRATION,
        "PATCH",
        &data_integration_uri(&resource.physical_resource_id),
        Some(&Value::Object(request)),
    )
    .await?;
    let reported =
        read_appintegrations_data_integration(ctx, region, &resource.physical_resource_id).await?;
    let mut attributes = BTreeMap::new();
    if let Some(reported) = reported.as_ref() {
        if let Some(arn) = reported_text(reported, ARN_MEMBER) {
            attributes.extend(template::arn_attributes(
                APPINTEGRATIONS_DATA_INTEGRATION,
                &arn,
            ));
        }
        for (attribute, member) in DATA_INTEGRATION_ATTRIBUTES {
            if let Some(value) = reported_text(reported, member) {
                attributes.insert((*attribute).to_string(), value);
            }
        }
    }
    Ok(Created::attributes(attributes))
}

/// Bring the tags of the data integration a resource record names to the ones this deployment
/// gives it, through that service's own `TagResource` and `UntagResource`.
///
/// `CreateDataIntegration`'s `Tags` map applies to the integration that call creates and to no
/// integration that already exists, and `UpdateDataIntegration` carries no tags at all, so this
/// is where the set an integration is to end up carrying is reconciled: a key outside it is one
/// this deployment no longer gives the resource and is removed, and one in it with another value
/// is re-valued. Where the two already agree nothing is called, which is what makes this safe to
/// ask on every deployment; an integration that service no longer holds has no tags to
/// reconcile.
///
/// Those calls address the resource by its ARN, which is not this resource's physical id (that
/// is the `Id` the integration's `Ref` returns), so the ARN is read back off the integration
/// itself rather than rebuilt here. A record carrying no ARN has no tags to reconcile.
pub(super) async fn retag_appintegrations_data_integration(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    declared: &Value,
    propagated: &[(String, String)],
) -> Result<(), Refusal> {
    let reported =
        read_appintegrations_data_integration(ctx, region, &resource.physical_resource_id).await?;
    let Some(arn) = reported
        .as_ref()
        .and_then(|reported| reported_text(reported, ARN_MEMBER))
    else {
        return Ok(());
    };
    let answered = match call_rest_json_named(
        ctx,
        APPINTEGRATIONS_SIGNING_NAME,
        region,
        LIST_TAGS_FOR_RESOURCE,
        "GET",
        &tags_uri(&arn),
        None,
    )
    .await
    {
        Ok(answered) => answered,
        Err(refusal) if refusal.code == APPINTEGRATIONS_NOT_FOUND => return Ok(()),
        Err(refusal) => return Err(refusal),
    };
    // That service answers a resource's tags as the MAP its own `TagMap` is, which is one of the
    // two spellings a declaration's `Tags` property is written in, so one reader serves both
    // sides.
    let held = reported_tag_map(&answered, TAGS_MEMBER);
    let desired = tags_of(declared, propagated);
    let (added, removed) = tag_delta(&held, &desired);
    if !added.is_empty() {
        let request = Value::Object(
            [(TAGS_MEMBER.to_string(), Value::Object(tags_as_map(&added)))]
                .into_iter()
                .collect(),
        );
        call_rest_json_named(
            ctx,
            APPINTEGRATIONS_SIGNING_NAME,
            region,
            TAG_RESOURCE,
            "POST",
            &tags_uri(&arn),
            Some(&request),
        )
        .await?;
    }
    if !removed.is_empty() {
        call_rest_json_named(
            ctx,
            APPINTEGRATIONS_SIGNING_NAME,
            region,
            UNTAG_RESOURCE,
            "DELETE",
            &untag_uri(&arn, &removed),
            None,
        )
        .await?;
    }
    Ok(())
}

/// Delete the data integration a stack created, addressed by the identity it was created under —
/// this resource's physical id. One that service no longer holds (its modelled 404) is already
/// in the state the delete asks for.
pub(super) async fn delete_appintegrations_data_integration(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<(), Refusal> {
    match call_rest_json_named(
        ctx,
        APPINTEGRATIONS_SIGNING_NAME,
        region,
        DELETE_DATA_INTEGRATION,
        "DELETE",
        &data_integration_uri(physical_resource_id),
        None,
    )
    .await
    {
        Ok(_) => Ok(()),
        Err(refusal) if refusal.code == APPINTEGRATIONS_NOT_FOUND => Ok(()),
        Err(refusal) => Err(refusal),
    }
}

/// The integration's configuration as Amazon AppIntegrations reports it, for drift detection:
/// `GetDataIntegration`'s own record, read by the identity the stack published. One that
/// service no longer holds was deleted.
pub(super) async fn describe_appintegrations_data_integration(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<Option<Value>, Refusal> {
    Ok(
        read_appintegrations_data_integration(ctx, region, physical_resource_id)
            .await?
            .map(|integration| {
                reported_as_properties(&integration, DATA_INTEGRATION_REPORTED_PROPERTIES)
            }),
    )
}

/// The data integration that service holds under `identifier`, or `None` when it holds none
/// (`ResourceNotFoundException`, judged on the CODE and never on a message).
async fn read_appintegrations_data_integration(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    identifier: &str,
) -> Result<Option<Value>, Refusal> {
    match call_rest_json_named(
        ctx,
        APPINTEGRATIONS_SIGNING_NAME,
        region,
        GET_DATA_INTEGRATION,
        "GET",
        &data_integration_uri(identifier),
        None,
    )
    .await
    {
        Ok(answered) => Ok(Some(answered)),
        Err(refusal) if refusal.code == APPINTEGRATIONS_NOT_FOUND => Ok(None),
        Err(refusal) => Err(refusal),
    }
}

/// The URI one data integration is addressed at: the collection and the `Identifier`
/// `@httpLabel` escaped as a single path segment ([`percent_encoded`]), so the ARN's own `:` and
/// `/` address one integration rather than another path.
fn data_integration_uri(identifier: &str) -> String {
    format!("{DATA_INTEGRATIONS_URI}/{}", percent_encoded(identifier))
}

/// The URI the tagging calls address a resource at (`/tags/{resourceArn}`), with the ARN escaped
/// the same way.
fn tags_uri(arn: &str) -> String {
    format!("{TAGS_URI}/{}", percent_encoded(arn))
}

/// That URI with the keys `UntagResource` is to drop as its `tagKeys` `@httpQuery` list — one
/// parameter per key, which is how a list bound to a query string travels.
fn untag_uri(arn: &str, keys: &[String]) -> String {
    let parameters = keys
        .iter()
        .map(|key| format!("{TAG_KEYS_QUERY}={}", percent_encoded(key)))
        .collect::<Vec<_>>()
        .join("&");
    format!("{}?{parameters}", tags_uri(arn))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The two halves of the attribute catalogue cannot drift apart: the names the stand-in
    /// table reads are exactly the attributes the create reports off that service's answer.
    #[test]
    fn the_published_names_are_the_catalogued_attributes() {
        let catalogued = DATA_INTEGRATION_ATTRIBUTES
            .iter()
            .map(|(attribute, _)| *attribute)
            .collect::<Vec<_>>();
        assert_eq!(
            catalogued, DATA_INTEGRATION_ATTRIBUTE_NAMES,
            "case {APPINTEGRATIONS_DATA_INTEGRATION:?}: expected the published names to be the \
             catalogued attributes, got {catalogued:?}"
        );
        assert!(
            DATA_INTEGRATION_ATTRIBUTE_NAMES.contains(&DATA_INTEGRATION_ARN_ATTRIBUTE),
            "case {APPINTEGRATIONS_DATA_INTEGRATION:?}: expected the ARN attribute among the \
             published names, got {DATA_INTEGRATION_ATTRIBUTE_NAMES:?}"
        );
        assert!(
            DATA_INTEGRATION_ATTRIBUTE_NAMES.contains(&DATA_INTEGRATION_ID_ATTRIBUTE),
            "case {APPINTEGRATIONS_DATA_INTEGRATION:?}: expected the id attribute among the \
             published names, got {DATA_INTEGRATION_ATTRIBUTE_NAMES:?}"
        );
        assert_ne!(
            DATA_INTEGRATION_ID_ATTRIBUTE, DATA_INTEGRATION_ARN_ATTRIBUTE,
            "case {APPINTEGRATIONS_DATA_INTEGRATION:?}: expected the published identity and the \
             published ARN to be distinct attributes, got {DATA_INTEGRATION_ID_ATTRIBUTE:?}"
        );
    }

    /// Every member either call carries, and every property either reads, is a property the
    /// type publishes — so no arm sends a member for a property a declaration cannot state.
    #[test]
    fn every_carried_member_is_a_mapped_property() {
        for (property, _) in DATA_INTEGRATION_MEMBERS
            .iter()
            .chain(DATA_INTEGRATION_UPDATABLE_MEMBERS)
            .chain(DATA_INTEGRATION_REPORTED_PROPERTIES)
        {
            assert!(
                DATA_INTEGRATION_MAPPED_PROPERTIES.contains(property),
                "case {property:?}: expected a property of \
                 {APPINTEGRATIONS_DATA_INTEGRATION:?}, which carries \
                 {DATA_INTEGRATION_MAPPED_PROPERTIES:?}"
            );
        }
    }
}
